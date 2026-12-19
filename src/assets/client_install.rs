//! Read portable CnCNet client catalogs without running their launcher.
//!
//! Source: https://github.com/CnCNet/xna-cncnet-client/tree/develop/DXMainClient/Domain/Multiplayer
//! MapLoader.cs (LoadMultiMapsAsync/LoadGameModes), GameMode.cs (Initialize/
//! GetMapRulesIniFiles), Map.cs, and GameModeMapBase.cs. These UTF-8 client metadata
//! files are not gamemd INIs; their plural GameModes and relative paths are
//! interpreted here, before the existing game readers consume selected files.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::util::{case_insensitive_path, file_system};

mod campaigns;
pub use campaigns::ClientCampaign;

const MAX_INI_BYTES: usize = 4 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 4096;
const MAX_ENTRIES: usize = 65_536;

/// Which top-level DLL names the client's Windows launcher asks Syringe to
/// consider, and the game executable named in that launch.
#[derive(Debug)]
pub enum ResourceDlls {
    None,
    All,
    Include(Vec<String>),
}

impl ResourceDlls {
    // ClientConfiguration.GetGameExecutableName and GameProcessLogic.StartGameProcess:
    // https://github.com/CnCNet/xna-cncnet-client/blob/6bc55d45/ClientGUI/GameProcessLogic.cs#L74-L89
    // With a separate launcher, the quoted game name comes before any extra
    // arguments. Syringe reads include flags only before that first quote:
    // https://github.com/CnCNet/Syringe/blob/9559f7df/Support.h#L24-L46
    // https://github.com/CnCNet/Syringe/blob/9559f7df/SyringeDebugger.h#L28-L50
    fn from_launch(ini: &ClientIni) -> Self {
        let game = ini.value("Settings", "GameExecutableNames");
        let wrapper = ini.value("Settings", "GameLauncherExecutableName");
        let extra = ini.value("Settings", "ExtraCommandLineParams");
        let game = game
            .unwrap_or("Game.exe")
            .split(',')
            .map(str::trim)
            .find(|s| !s.is_empty())
            .unwrap_or_default();
        let wrapper = wrapper.unwrap_or_default();
        let (target, flags) = if wrapper.eq_ignore_ascii_case("Syringe.exe") {
            (game, "")
        } else if wrapper.is_empty() && game.eq_ignore_ascii_case("Syringe.exe") {
            let mut arguments = extra.unwrap_or_default().splitn(3, '"');
            match (arguments.next(), arguments.next(), arguments.next()) {
                (Some(flags), Some(target), Some(_)) => (target.trim_matches(' '), flags),
                _ => return Self::None,
            }
        } else {
            return Self::None;
        };
        // The stock filename slots are established for this host.
        if !target.eq_ignore_ascii_case("gamemd.exe") {
            return Self::None;
        }
        let filters: Vec<_> = flags
            .split(' ')
            .filter_map(|flag| {
                let (_, pattern) = flag.split_once("-i=")?;
                Some(pattern.to_owned())
            })
            .collect();
        if filters.is_empty() {
            Self::All
        } else {
            Self::Include(filters)
        }
    }

    pub fn host_for(&self, dll_basename: &str) -> Option<&'static str> {
        let allowed = match self {
            Self::None => false,
            Self::All => true,
            Self::Include(patterns) => patterns
                .iter()
                .any(|pattern| matches_dll_name(pattern, dll_basename)),
        };
        allowed.then_some("gamemd.exe")
    }
}

/// Match the ordinary long-filename `*` and `?` patterns used by FindFirstFile.
/// Comparisons use only the long basename from the selected directory. At
/// a period or end of name, Win32 advances past any remaining question marks.
/// https://github.com/dotnet/runtime/blob/main/src/libraries/System.Private.CoreLib/src/System/IO/Enumeration/FileSystemName.cs
fn matches_dll_name(pattern: &str, name: &str) -> bool {
    let mut tokens = pattern.chars();
    let mut letters = name.chars();
    let mut star = None;
    while let Some(letter) = letters.clone().next() {
        match tokens.next() {
            Some('*') => star = Some((tokens.clone(), letters.clone())),
            Some('?') if letter == '.' => (),
            Some(token) if token == '?' || token.eq_ignore_ascii_case(&letter) => {
                letters.next();
            }
            _ => {
                let Some((after, skipped)) = star.as_mut() else {
                    return false;
                };
                if skipped.next().is_none() {
                    return false;
                }
                tokens = after.clone();
                letters = skipped.clone();
            }
        }
    }
    tokens.all(|token| matches!(token, '*' | '?'))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientInstall {
    pub maps: Vec<ClientMap>,
    pub modes: Vec<ClientMode>,
    /// None leaves the game's BATTLEMD list in charge. An authored selector
    /// with no usable missions keeps its own empty list.
    pub campaigns: Option<Vec<ClientCampaign>>,
    pub theme: ClientTheme,
    /// Canonical root folder this client catalog was discovered from (used to
    /// resolve loose campaign missions even when `mod_folder` is `None`).
    pub root: PathBuf,
    /// Whether this client catalog is authoritative for Skirmish modes, map
    /// rosters, RMG gating, and client map-code injection. True for explicitly
    /// selected client packages; false for auto-probed standalone suffix roots
    /// that only borrow campaign/theme discovery.
    pub owns_skirmish: bool,
}

/// Optional launcher artwork for equivalent VERA screens.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClientTheme {
    pub startup_splash: Option<PathBuf>,
    pub skirmish_background: Option<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientMap {
    /// Actual spelling relative to the selected folder, with `/` separators.
    pub file_name: String,
    pub display_name: Option<String>,
    pub game_modes: Vec<String>,
    pub min_players: Option<u8>,
    pub max_players: Option<u8>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientMode {
    pub name: String,
    pub map_code: Option<PathBuf>,
}

impl ClientInstall {
    /// True when this client catalog owns Skirmish mode filtering, map
    /// enumeration, RMG suppression, and map-code injection.
    pub fn skirmish_authoritative(&self) -> bool {
        self.owns_skirmish
    }

    /// Validated root folder containing this client catalog's loose campaign
    /// files, if known.
    pub fn campaign_root(&self) -> Option<&Path> {
        (!self.root.as_os_str().is_empty()).then_some(self.root.as_path())
    }

    /// None means there is no recognized launcher catalog in the folder.
    pub fn read(root: &Path) -> Result<Option<Self>, String> {
        Ok(Self::read_with_resource_dlls(root)?.0)
    }

    pub fn read_with_resource_dlls(root: &Path) -> Result<(Option<Self>, ResourceDlls), String> {
        let root = canonical(root)?;
        let Some(definitions) = resolve_file(&root, "Resources/ClientDefinitions.ini")? else {
            // Even without `Resources/ClientDefinitions.ini`, allow standalone authored
            // `INI/BattleClient.ini` / `INI/Battle.ini` / `CampaignStory.ini` discovery
            // (plus any companion loose `Missions/` / `Custom_Missions/`) while keeping
            // Skirmish non-authoritative. A vanilla/classic folder with only loose
            // `Missions/` and no authored client catalog returns `None` so native
            // `battle*.ini` and classic RA2 probing remain untouched.
            let empty_defs = ClientIni(BTreeMap::new());
            let campaigns = campaigns::read(&root, &empty_defs, None, false).unwrap_or_else(
                |error| {
                    log::warn!("Skipping standalone campaign catalog: {error}");
                    None
                },
            );
            return match campaigns {
                Some(rows) => Ok((
                    Some(Self {
                        maps: Vec::new(),
                        modes: Vec::new(),
                        campaigns: Some(rows),
                        theme: ClientTheme::default(),
                        root,
                        owns_skirmish: false,
                    }),
                    ResourceDlls::All,
                )),
                None => Ok((None, ResourceDlls::All)),
            };
        };
        let definitions = ClientIni::read(&definitions)?;
        let resource_dlls = ResourceDlls::from_launch(&definitions);
        let theme_dir = selected_theme_dir(&root, &definitions);
        let mut client = Self {
            maps: Vec::new(),
            modes: Vec::new(),
            campaigns: campaigns::read(&root, &definitions, theme_dir, true).unwrap_or_else(
                |error| {
                    log::warn!("Skipping the client's campaign catalog: {error}");
                    None
                },
            ),
            theme: read_theme(&root, theme_dir),
            root: root.clone(),
            owns_skirmish: true,
        };
        match client.read_multiplayer(&root, &definitions) {
            Ok(false) if client.campaigns.is_none() => return Ok((None, resource_dlls)),
            Err(error) => {
                log::warn!("Skipping the client's multiplayer catalog: {error}");
            }
            Ok(_) => (),
        }
        Ok((Some(client), resource_dlls))
    }

    fn read_multiplayer(&mut self, root: &Path, definitions: &ClientIni) -> Result<bool, String> {
        let catalog_name = definitions
            .value("Settings", "MPMapsPath")
            .filter(|name| !name.is_empty());
        let Some(catalog) = resolve_file(root, catalog_name.unwrap_or("INI/MPMaps.ini"))? else {
            return match catalog_name {
                Some(name) => Err(format!("Client map catalog is unavailable: {name}")),
                None => Ok(false),
            };
        };
        let catalog = ClientIni::read(&catalog)?;
        let extension = definitions
            .value("Settings", "MapFileExtension")
            .unwrap_or("map");
        if extension.is_empty() || !extension.bytes().all(|c| c.is_ascii_alphanumeric()) {
            return Err("[Settings] MapFileExtension must be a plain file extension".into());
        }

        let mut modes = Vec::new();
        let mut mode_names = BTreeSet::new();
        for (_, name) in catalog.entries("GameModes") {
            if name.is_empty()
                || unsupported(&catalog, name, true)
                || !mode_names.insert(name.to_ascii_lowercase())
            {
                continue;
            }
            let mode = match read_mode(root, &catalog, name) {
                Ok(Some(mode)) => mode,
                Ok(None) => continue,
                Err(error) => {
                    log::warn!("Skipping invalid client game mode {name}: {error}");
                    continue;
                }
            };
            modes.push(mode);
        }
        let mode_names: BTreeMap<_, _> = modes
            .iter()
            .map(|mode| (mode.name.to_ascii_lowercase(), mode.name.as_str()))
            .collect();
        let mut maps = Vec::new();
        for (_, name) in catalog.entries("MultiMaps") {
            if name.is_empty() || unsupported(&catalog, name, false) {
                continue;
            }
            let map_path = match resolve_file(root, &format!("{name}.{extension}")) {
                Ok(Some(path)) => path,
                Ok(None) => continue,
                Err(error) => {
                    log::warn!("Skipping invalid client map path {name}: {error}");
                    continue;
                }
            };
            let memberships = catalog.value(name, "GameModes").unwrap_or("Default");
            let game_modes: Vec<String> = memberships
                .split(',')
                .map(str::trim)
                .flat_map(|name| {
                    catalog
                        .value("GameModeAliases", name)
                        .unwrap_or(name)
                        .split(',')
                })
                .filter_map(|name| mode_names.get(&name.trim().to_ascii_lowercase()))
                .map(|name| (*name).to_owned())
                .collect();
            if game_modes.is_empty() {
                continue;
            }
            let (Ok(min_players), Ok(max_players)) = (
                player_count(
                    &catalog,
                    name,
                    &["ClientMinPlayer", "MinPlayers", "MinPlayer"],
                ),
                player_count(
                    &catalog,
                    name,
                    &["ClientMaxPlayer", "MaxPlayers", "MaxPlayer"],
                ),
            ) else {
                continue;
            };
            if min_players
                .zip(max_players)
                .is_some_and(|(min, max)| min > max)
                || catalog.enabled(name, "EnforceMinPlayers")
                    && min_players.is_none_or(|min| min > 2)
            {
                continue;
            }
            let file_name = match relative_file_name(root, &map_path) {
                Ok(file_name) => file_name,
                Err(error) => {
                    log::warn!("Skipping invalid relative client map path {name}: {error}");
                    continue;
                }
            };
            maps.push(ClientMap {
                file_name,
                display_name: catalog
                    .value(name, "Description")
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned),
                game_modes,
                min_players,
                max_players,
            });
        }
        self.maps = maps;
        self.modes = modes;
        Ok(true)
    }
}

fn theme_entry(value: &str) -> Option<(&str, &str)> {
    let (name, path) = value.split_once(',')?;
    let name = name.trim();
    (!name.is_empty()).then_some((name, path.trim()))
}

fn selected_theme_dir<'a>(root: &Path, definitions: &'a ClientIni) -> Option<&'a str> {
    // CnCNet ClientConfiguration.cs and UserINISettings.cs: [Themes] lists
    // name,directory pairs. The user's Theme defaults to entry 0.
    // https://github.com/CnCNet/xna-cncnet-client/tree/0ebe0d60/ClientCore
    let settings_file = definitions
        .value("Settings", "SettingsFile")
        .unwrap_or("Settings.ini");
    let settings = resolve_file(root, settings_file)
        .ok()
        .flatten()
        .and_then(|path| ClientIni::read(&path).ok());
    let selected = settings
        .as_ref()
        .and_then(|ini| ini.value("MultiPlayer", "Theme"))
        .and_then(|selection| {
            definitions
                .entries("Themes")
                .iter()
                .filter_map(|(_, value)| theme_entry(value))
                .find(|(name, _)| *name == selection)
                // Older packages store the numbered entry in Theme.
                .or_else(|| {
                    let index = selection.parse::<u32>().ok()?;
                    theme_entry(definitions.value("Themes", &index.to_string())?)
                })
        });
    selected
        .or_else(|| definitions.value("Themes", "0").and_then(theme_entry))
        .map(|(_, directory)| directory)
        .filter(|directory| !directory.is_empty())
}

fn theme_file(root: &Path, directory: Option<&str>, name: &str) -> Result<Option<PathBuf>, String> {
    // Startup.cs and GameClass.cs search the chosen resource directory
    // before the base Resources. Theme directories can end in a separator.
    path_parts(name)?;
    if let Some(directory) = directory {
        let directory = directory.trim_end_matches(['/', '\\']);
        if let Some(path) = resolve_file(root, &format!("Resources/{directory}/{name}"))? {
            return Ok(Some(path));
        }
    }
    resolve_file(root, &format!("Resources/{name}"))
}

fn read_theme(root: &Path, directory: Option<&str>) -> ClientTheme {
    let resource = |name: &str| theme_file(root, directory, name).ok().flatten();
    // GameLobbyBase.Initialize loads gamelobbybg.png before loading the
    // window's INI. INItializableWindow reads the named theme INI first.
    let skirmish = resource("SkirmishLobby.ini").and_then(|path| ClientIni::read(&path).ok());
    let background = skirmish
        .as_ref()
        .and_then(|ini| ini.value("SkirmishLobby", "BackgroundTexture"))
        .unwrap_or("gamelobbybg.png");
    ClientTheme {
        startup_splash: resource("splashScreen.png"),
        skirmish_background: resource(background),
    }
}

// Missing explicitly named code omits the mode. A missing implicit default
// remains None, as the client's IniFile constructor reads it as an empty file.
fn read_mode(root: &Path, ini: &ClientIni, name: &str) -> Result<Option<ClientMode>, String> {
    let map_code = if let Some(legacy) = ini
        .value(name, "CustomIniPath")
        .filter(|value| !value.is_empty())
    {
        match resolve_file(root, legacy)? {
            Some(path) => Some(path),
            None => {
                let parts = path_parts(legacy)?;
                if parts.len() != 2 || !parts[0].eq_ignore_ascii_case("INI") {
                    return Ok(None);
                }
                let Some(path) = resolve_file(root, &format!("INI/Map Code/{}", parts[1]))? else {
                    return Ok(None);
                };
                Some(path)
            }
        }
    } else {
        let explicit = ini
            .value(name, "MapCodeIniName")
            .filter(|value| !value.is_empty());
        let default = format!("{name}.ini");
        let code_name = explicit.unwrap_or(&default);
        // Validate before prefixing, so an absolute path cannot become relative.
        path_parts(code_name)?;
        let code = resolve_file(root, &format!("INI/Map Code/{code_name}"))?;
        if explicit.is_some() && code.is_none() {
            return Ok(None);
        }
        code
    };
    Ok(Some(ClientMode {
        name: name.to_owned(),
        map_code,
    }))
}

fn unsupported(ini: &ClientIni, section: &str, mode: bool) -> bool {
    let has = |key| {
        ini.value(section, key)
            .is_some_and(|value| !value.is_empty())
    };
    if [
        "ForcedOptions",
        "ForcedSpawnIniOptions",
        "BaseSection",
        "AllowedStartingLocations",
        "DisallowedPlayerSides",
        "DisallowedHumanPlayerSides",
        "DisallowedComputerPlayerSides",
        "RandomizedMapCodeIniNames",
        "ExtraIniName",
        "MinPlayersOverride",
        "MaxPlayersOverride",
        "CoopDifficultyLevel",
        "Bases",
    ]
    .iter()
    .any(|key| has(key))
        || [
            "MultiplayerOnly",
            "ClientMultiplayerOnly",
            "HumanPlayersOnly",
            "IsCoopMission",
            "ForceRandomStartLocations",
            "ForceNoTeams",
            "UseDifficultyDropDown",
        ]
        .iter()
        .any(|key| ini.enabled(section, key))
        || ["Credits", "UnitCount", "NeutralColor", "SpecialColor"]
            .iter()
            .any(|key| {
                ini.value(section, key)
                    .is_some_and(|value| !value.is_empty() && value != "-1")
            })
    {
        return true;
    }
    if !mode && has("CustomIniPath") {
        return true;
    }
    mode && (ini.enabled(section, "EnforceMinPlayers")
        || !ini
            .entries(&format!("{section}ForcedSpawnIniOptions"))
            .is_empty())
}

fn player_count(ini: &ClientIni, section: &str, keys: &[&str]) -> Result<Option<u8>, ()> {
    keys.iter()
        .find_map(|key| ini.value(section, key))
        .map(|value| value.parse::<u8>().map_err(|_| ()))
        .transpose()
}

fn path_parts(name: &str) -> Result<Vec<&str>, String> {
    let parts: Vec<_> = name.split(['/', '\\']).collect();
    if name.len() > MAX_LINE_BYTES
        || parts.iter().any(|part| {
            part.is_empty()
                || matches!(*part, "." | "..")
                || part.contains(':')
                || part.chars().any(char::is_control)
        })
    {
        return Err(format!(
            "Client path must stay inside the selected folder: {name:?}"
        ));
    }
    Ok(parts)
}

fn relative_file_name(root: &Path, path: &Path) -> Result<String, String> {
    let relative = path
        .strip_prefix(root)
        .map_err(|_| "Map is outside the selected folder")?;
    relative
        .components()
        .map(|part| {
            part.as_os_str()
                .to_str()
                .ok_or("Client map path is not UTF-8")
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|parts| parts.join("/"))
        .map_err(str::to_owned)
}

/// Resolve a launcher's relative file, preserving its caller's root spelling.
pub fn resolve_client_file(root: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    let base = canonical(root)?;
    let Some(path) = resolve_file(&base, name)? else {
        return Ok(None);
    };
    Ok(Some(root.join(relative_file_name(&base, &path)?)))
}

impl ClientInstall {
    pub fn loose_campaign(&self, name: &str) -> Option<&ClientCampaign> {
        let name = name.replace('\\', "/").to_lowercase();
        self.campaigns
            .as_ref()?
            .iter()
            .find(|row| row.loose_scenario && row.scenario.to_lowercase() == name)
    }
}

impl ClientCampaign {
    pub fn loose_path(&self, root: &Path) -> Result<PathBuf, String> {
        let normalized = self.scenario.replace('\\', "/");
        let base = canonical(root)?;
        match resolve_file(&base, &normalized)? {
            Some(resolved) => {
                let rel = relative_file_name(&base, &resolved)?;
                if rel.to_lowercase() == normalized.to_lowercase() {
                    Ok(root.join(rel))
                } else {
                    Err(format!(
                        "Launcher mission map {} has moved or is missing from the mod",
                        self.scenario
                    ))
                }
            }
            None => Err(format!(
                "Launcher mission map {} has moved or is missing from the mod",
                self.scenario
            )),
        }
    }
}

/// Resolve every component case-insensitively, checking symlinks before
/// descending. The returned spelling is the actual file, not the request.
fn resolve_file(root: &Path, name: &str) -> Result<Option<PathBuf>, String> {
    let mut path = root.to_owned();
    for part in path_parts(name)? {
        let Some(found) = case_insensitive_path::find(&path, part) else {
            return Ok(None);
        };
        path = canonical(&found)?;
        if !path.starts_with(root) {
            return Err(format!(
                "Client path resolves outside the selected folder: {name}"
            ));
        }
    }
    Ok(file_system::is_file(&path).then_some(path))
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    #[cfg(not(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown")))]
    {
        file_system::canonicalize(path)
            .map_err(|error| format!("Cannot resolve {}: {error}", path.display()))
    }
    // The browser's in-memory filesystem has no symlinks. All child segments
    // have already been validated; this also builds without wasm-net.
    #[cfg(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown"))]
    {
        Ok(path.to_path_buf())
    }
}

/// A bounded reader for the client's metadata syntax. Row order is retained;
/// repeated keys replace their value without changing that order.
#[derive(Default)]
struct ClientIni(BTreeMap<String, ClientSection>);

#[derive(Default)]
struct ClientSection {
    entries: Vec<(String, String)>,
    positions: BTreeMap<String, usize>,
}

impl ClientIni {
    fn read(path: &Path) -> Result<Self, String> {
        #[cfg(not(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown")))]
        let bytes = {
            use std::io::Read;
            let mut bytes = Vec::new();
            file_system::File::open(path)
                .and_then(|file| {
                    file.take((MAX_INI_BYTES + 1) as u64)
                        .read_to_end(&mut bytes)
                })
                .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
            bytes
        };
        #[cfg(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown"))]
        // At most a byte past the limit, as on the desktop, and not a whole
        // file the page keeps.
        let bytes = file_system::read_range(path, 0, MAX_INI_BYTES + 1)
            .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
        if bytes.len() > MAX_INI_BYTES {
            return Err(format!("Client catalog exceeds 4 MiB: {}", path.display()));
        }
        let text = String::from_utf8_lossy(&bytes);
        let mut ini = Self::default();
        let mut section = String::new();
        let mut count = 0;
        for line in text.trim_start_matches('\u{feff}').lines() {
            if line.len() > MAX_LINE_BYTES {
                return Err(format!(
                    "Client catalog line exceeds 4096 bytes: {}",
                    path.display()
                ));
            }
            let line = line.split(';').next().unwrap_or_default().trim();
            if let Some(header) = line
                .strip_prefix('[')
                .and_then(|line| line.strip_suffix(']'))
            {
                section = header.trim().to_ascii_lowercase();
                if ini.0.len() >= MAX_ENTRIES && !ini.0.contains_key(&section) {
                    return Err(format!(
                        "Client catalog has too many sections: {}",
                        path.display()
                    ));
                }
                ini.0.entry(section.clone()).or_default();
            } else if line.starts_with('[') {
                // Malformed section header (`[Broken`): drop active section so subsequent keys
                // cannot silently overwrite keys in the preceding valid section.
                section.clear();
            } else if let Some((key, value)) = line.split_once('=') {
                if section.is_empty() {
                    continue;
                }
                count += 1;
                if count > MAX_ENTRIES {
                    return Err(format!(
                        "Client catalog has too many entries: {}",
                        path.display()
                    ));
                }
                let section = ini.0.entry(section.clone()).or_default();
                let key = key.trim();
                let value = value.trim().to_owned();
                let lookup = key.to_ascii_lowercase();
                if let Some(index) = section.positions.get(&lookup).copied() {
                    section.entries[index].1 = value;
                } else {
                    section.positions.insert(lookup, section.entries.len());
                    section.entries.push((key.to_owned(), value));
                }
            }
        }
        Ok(ini)
    }

    fn section(&self, name: &str) -> Option<&ClientSection> {
        self.0.get(&name.to_ascii_lowercase())
    }

    fn entries(&self, section: &str) -> &[(String, String)] {
        self.section(section)
            .map(|section| section.entries.as_slice())
            .unwrap_or_default()
    }

    fn value(&self, section: &str, key: &str) -> Option<&str> {
        let section = self.section(section)?;
        let position = *section.positions.get(&key.to_ascii_lowercase())?;
        Some(&section.entries[position].1)
    }

    fn enabled(&self, section: &str, key: &str) -> bool {
        self.value(section, key).is_some_and(|value| {
            !matches!(
                value.to_ascii_lowercase().as_str(),
                "" | "no" | "false" | "0"
            )
        })
    }
}

#[cfg(all(test, tests_assets))]
mod tests {
    use super::*;
    use crate::assets::asset_manager::test_support::TestDirectory;

    #[test]
    fn campaign_buttons_keep_battle_order_headers_and_nested_map_spelling_without_skirmish() {
        let dir = TestDirectory::new("client-campaign-buttons");
        for name in ["Resources/Blue", "INI", "Maps/Story"] {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        let write = |path, text| std::fs::write(dir.path().join(path), text).unwrap();
        write(
            "Resources/ClientDefinitions.ini",
            "[Settings]\nMPMapsPath=missing.ini\nBattleFSFileName2=Bonus.ini\nBattleFSFileName=First.ini\n[Themes]\n0=Default,Blue/\n",
        );
        write(
            "Resources/Blue/MainMenu.ini",
            "[btnNewCampaign]\nText=Story\n[btnNewCampaign2]\nText=Extras\n",
        );
        write(
            "INI/First.ini",
            "[Battles]\nA=Heading\nB=Zeta\nC=Alpha\n[Heading]\nDescription=First group\n[Zeta]\nDescription=Café\nScenario=maps\\story\\first.map\nCD=2\nFinalMovie=ENDING\nBuildOffAlly=yes\n[Alpha]\nScenario=PACKED.MAP\n[Unlisted]\nScenario=other.map\n",
        );
        write("Maps/Story/First.MAP", "[Basic]\n");
        write(
            "INI/Bonus.ini",
            "[Battles]\n0=Zeta\n[Zeta]\nDescription=Bonus\nScenario=BONUS.MAP\n",
        );
        let install = ClientInstall::read(dir.path()).unwrap().unwrap();
        assert!(install.maps.is_empty());
        let rows = install.campaigns.unwrap();
        assert_eq!(
            rows.iter()
                .map(|row| (row.id.as_str(), row.chapter.as_str(), row.group.as_str()))
                .collect::<Vec<_>>(),
            [
                ("Zeta", "Story", "First group"),
                ("Alpha", "Story", "First group"),
                ("Zeta", "Extras", "")
            ]
        );
        assert_eq!(rows[0].description, "Café");
        assert_eq!(rows[0].scenario, "Maps/Story/First.MAP");
        assert_eq!(rows[0].cd, 2);
        assert_eq!(rows[0].final_movie, "ENDING");
        assert!(rows[0].enabled && rows[0].build_off_ally);
        assert_eq!(rows[1].scenario, "PACKED.MAP");
    }

    #[test]
    fn chapter_buttons_read_only_the_selected_lists_and_keep_unavailable_missions_disabled() {
        let dir = TestDirectory::new("client-story-chapters");
        for name in ["Resources", "Menus"] {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        let write = |path, text| std::fs::write(dir.path().join(path), text).unwrap();
        write(
            "Resources/ClientDefinitions.ini",
            "[Settings]\nBattleFSFileName=\n",
        );
        write(
            "Resources/CampaignStory.ini",
            "[ChapterButtons]\n0=Introduction,menus/one.ini,map.png\n1= ,menus/two.ini\n[CampaignGroups]\n0=T,Training,icon.png\n",
        );
        write(
            "Resources/CampaignStory-ignored-example.ini",
            "[ChapterButtons]\n0=Unused,menus/stale.ini\n",
        );
        write(
            "Menus/One.ini",
            "[Battles]\n0=Learn\n[Learn]\nScenario=LEARN.MAP\nGroup=T\nNoDifficulty=yes\n",
        );
        write(
            "Menus/Two.ini",
            "[Battles]\n0=Locked\n1=Escape\n2=Missing\n[Locked]\nScenario=OFF.MAP\nEnabled=no\nGroup=Other\n[Escape]\nScenario=../outside.map\n[Missing]\nScenario=maps/missing.map\n",
        );
        let rows = ClientInstall::read(dir.path())
            .unwrap()
            .unwrap()
            .campaigns
            .unwrap();
        assert_eq!(rows[0].chapter, "Introduction");
        assert_eq!(rows[0].group, "Training");
        assert!(rows[0].enabled && rows[0].no_difficulty);
        assert_eq!(rows[1].chapter, "Chapter 2");
        assert_eq!(rows[1].group, "Other");
        assert!(!rows[1].enabled);
        assert!(rows.iter().skip(2).all(|row| !row.enabled));
        assert!(rows.iter().all(|row| !row.scenario.contains("..")));
        write("Resources/CampaignStory.ini", "[ChapterButtons]\n");
        assert_eq!(
            ClientInstall::read(dir.path()).unwrap().unwrap().campaigns,
            Some(vec![])
        );
    }

    #[test]
    fn resource_dlls_follow_the_selected_launcher_arguments_without_a_map_catalog() {
        let dir = TestDirectory::new("resource-dll-launcher");
        let resources = dir.path().join("Resources");
        std::fs::create_dir(&resources).unwrap();
        let selected = |settings| {
            std::fs::write(resources.join("ClientDefinitions.ini"), settings).unwrap();
            ClientInstall::read_with_resource_dlls(dir.path())
                .unwrap()
                .1
        };
        let direct = selected(
            "[Settings]\nGameExecutableNames=Syringe.exe\nExtraCommandLineParams=-i=pl*y?.dll -i=second.dll \"gamemd.exe\" -i=unused.dll\n",
        );
        assert_eq!(direct.host_for("PLAY1.DLL"), Some("gamemd.exe"));
        assert_eq!(direct.host_for("play.dll"), Some("gamemd.exe"));
        assert_eq!(direct.host_for("second.dll"), Some("gamemd.exe"));
        assert_eq!(direct.host_for("unused.dll"), None);
        let wrapped = selected(
            "[Settings]\nGameLauncherExecutableName=Syringe.exe\nGameExecutableNames=gamemd.exe\nExtraCommandLineParams=-i=unused.dll\n",
        );
        assert_eq!(wrapped.host_for("other.dll"), Some("gamemd.exe"));
    }

    #[test]
    fn a_direct_or_unrelated_launcher_skips_the_loose_folders_dlls() {
        let dir = TestDirectory::new("resource-dll-unrelated-launcher");
        let read = || {
            ClientInstall::read_with_resource_dlls(dir.path())
                .unwrap()
                .1
        };
        assert_eq!(read().host_for("part.dll"), Some("gamemd.exe"));
        let resources = dir.path().join("Resources");
        std::fs::create_dir(&resources).unwrap();
        let definitions = resources.join("ClientDefinitions.ini");
        std::fs::write(&definitions, "[Settings]\nMapFileExtension=map\n").unwrap();
        assert_eq!(read().host_for("part.dll"), None);
        std::fs::write(
            &definitions,
            "[Settings]\nGameLauncherExecutableName=other.exe\nGameExecutableNames=gamemd.exe\n",
        )
        .unwrap();
        assert_eq!(read().host_for("part.dll"), None);
        std::fs::write(
            &definitions,
            "[Settings]\nGameLauncherExecutableName=Syringe.exe\nGameExecutableNames=other.exe\n",
        )
        .unwrap();
        assert_eq!(read().host_for("part.dll"), None);
    }

    #[test]
    fn invalid_theme_background_does_not_reject_a_valid_map() {
        let dir = TestDirectory::new("client-theme-invalid");
        let resources = dir.path().join("Resources");
        std::fs::create_dir_all(&resources).unwrap();
        std::fs::create_dir_all(dir.path().join("INI")).unwrap();
        std::fs::write(
            resources.join("ClientDefinitions.ini"),
            "[Themes]\n0=Default,\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("INI/MPMaps.ini"),
            "[GameModes]\n0=Default\n[MultiMaps]\n0=Arena\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("Arena.map"), []).unwrap();
        std::fs::write(dir.path().join("outside.png"), []).unwrap();
        std::fs::write(
            resources.join("SkirmishLobby.ini"),
            "[SkirmishLobby]\nBackgroundTexture=../outside.png\n",
        )
        .unwrap();

        let install = ClientInstall::read(dir.path()).unwrap().unwrap();
        assert_eq!(install.theme.skirmish_background, None);
        assert_eq!(install.maps[0].file_name, "Arena.map");
    }

    #[test]
    fn client_metadata_resolves_real_spelling_and_plain_modes() {
        let dir = TestDirectory::new("client-install");
        for name in ["rEsOuRcEs", "INI/Map Code", "Maps/Sub"] {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        std::fs::write(
            dir.path().join("rEsOuRcEs/ClientDefinitions.INI"),
            "[Settings]\nMPMapsPath=ini/maps.ini\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("INI/Maps.ini"), "[GameModes]\n0=Plain\n1=Modern\n2=Locked\n3=Online\n4=Literal\n[Plain]\nCustomIniPath=INI\\Plain.ini\n[Modern]\nMapCodeIniName=modern.ini\n[Literal]\nCustomIniPath=INI\\Literal.ini\n[Locked]\nForcedOptions=Locks\n[Online]\nMultiplayerOnly=yes\n[MultiMaps]\n0=maps\\sub\\alpha\n1=maps\\sub\\locked\n2=maps\\sub\\missing\n[maps\\sub\\alpha]\nDescription=Alpha\nGameModes=Plain,Modern,Locked,Online\nMinPlayers=1\nMaxPlayers=4\n[maps\\sub\\locked]\nGameModes=Plain\nForcedOptions=Locks\n").unwrap();
        for name in [
            "INI/Map Code/Plain.ini",
            "INI/Map Code/Modern.ini",
            "INI/Literal.ini",
            "INI/Map Code/Literal.ini",
            "Maps/Sub/Alpha.MAP",
            "Maps/Sub/Locked.map",
        ] {
            std::fs::write(dir.path().join(name), "[General]\n").unwrap();
        }
        let install = ClientInstall::read(dir.path()).unwrap().unwrap();
        assert_eq!(
            install
                .modes
                .iter()
                .map(|mode| mode.name.as_str())
                .collect::<Vec<_>>(),
            ["Plain", "Modern", "Literal"]
        );
        assert_eq!(
            install.modes[0].map_code,
            Some(canonical(&dir.path().join("INI/Map Code/Plain.ini")).unwrap())
        );
        assert_eq!(
            install.modes[1].map_code,
            Some(canonical(&dir.path().join("INI/Map Code/Modern.ini")).unwrap())
        );
        assert_eq!(
            install.modes[2].map_code,
            Some(canonical(&dir.path().join("INI/Literal.ini")).unwrap())
        );
        assert_eq!(
            install.maps,
            [ClientMap {
                file_name: "Maps/Sub/Alpha.MAP".into(),
                display_name: Some("Alpha".into()),
                game_modes: vec!["Plain".into(), "Modern".into()],
                min_players: Some(1),
                max_players: Some(4)
            }]
        );
        assert!(install.skirmish_authoritative());
        assert!(install.campaign_root().is_some());
    }

    #[test]
    fn standalone_battle_client_fallback_and_non_authoritative_skirmish_flag() {
        let dir = TestDirectory::new("client-battle-client");
        for name in ["Resources", "INI", "Missions"] {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("Resources/ClientDefinitions.ini"), "[Settings]\n").unwrap();
        std::fs::write(
            dir.path().join("INI/BattleClient.ini"),
            "[Battles]\n0=M1\n[M1]\nScenario=Missions\\solo.map\nDescription=Solo Op\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("Missions/solo.map"), "[Basic]\nName=Solo\n").unwrap();
        let mut install = ClientInstall::read(dir.path()).unwrap().unwrap();
        let campaigns = install.campaigns.as_ref().expect("BattleClient fallback campaigns");
        assert_eq!(campaigns.len(), 1);
        assert_eq!(campaigns[0].scenario, "Missions/solo.map");
        assert!(install.loose_campaign("Missions/solo.map").is_some());
        install.owns_skirmish = false;
        assert!(!install.skirmish_authoritative());
        assert_eq!(install.campaign_root(), Some(canonical(dir.path()).unwrap().as_path()));
    }

    #[test]
    fn phase3_client_install_edge_cases_standalone_bom_subfolders_and_case_rename() {
        // 1. Standalone INI/BattleClient.ini WITHOUT Resources/ClientDefinitions.ini works (non-authoritative skirmish).
        let dir = TestDirectory::new("client-standalone-no-defs");
        for name in ["INI", "Missions/Allies", "Missions/Soviets"] {
            std::fs::create_dir_all(dir.path().join(name)).unwrap();
        }
        std::fs::write(
            dir.path().join("INI/BattleClient.ini"),
            "[Battles]\n0=M1\n[M1]\nScenario=Missions\\Solo.map\nDescription=Primary Op\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("Missions/Solo.map"), "[Basic]\nPlayer=Americans\n[Map]\n").unwrap();
        // Two distinct loose maps sharing basename `01.map`, one with UTF-8 BOM + leading space!
        std::fs::write(
            dir.path().join("Missions/Allies/01.map"),
            "\u{feff}  [Basic]\nName=Allies 01\nPlayer=Americans\n[Map]\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("Missions/Soviets/01.map"),
            "[Basic]\nName=Soviets 01\nPlayer=Russians\n[Map]\n",
        )
        .unwrap();
        // Empty replacement `Player=` must disqualify a loose map.
        std::fs::write(
            dir.path().join("Missions/Soviets/empty_player.map"),
            "[Basic]\nName=Bad\nPlayer=Russians\nPlayer=\n[Map]\n",
        )
        .unwrap();

        let install = ClientInstall::read(dir.path()).unwrap().expect("standalone install");
        assert!(!install.skirmish_authoritative());
        let rows = install.campaigns.as_ref().unwrap();
        assert!(rows.iter().any(|r| r.description == "Primary Op"));
        assert!(rows.iter().any(|r| r.scenario.eq_ignore_ascii_case("Missions/Allies/01.map")));
        assert!(rows.iter().any(|r| r.scenario.eq_ignore_ascii_case("Missions/Soviets/01.map")));
        assert!(!rows.iter().any(|r| r.scenario.to_ascii_lowercase().contains("empty_player")));

        // 2. Numbered bonus button must NOT suppress standalone BattleClient.ini primary campaign.
        let dir2 = TestDirectory::new("client-bonus-plus-battleclient");
        for name in ["Resources", "INI", "Missions"] {
            std::fs::create_dir_all(dir2.path().join(name)).unwrap();
        }
        std::fs::write(
            dir2.path().join("Resources/ClientDefinitions.ini"),
            "[Settings]\nBattleFSFileName2=Bonus.ini\n",
        )
        .unwrap();
        std::fs::write(
            dir2.path().join("INI/Bonus.ini"),
            "[Battles]\n0=B1\n[B1]\nScenario=Missions\\bonus.map\nDescription=Bonus Op\n",
        )
        .unwrap();
        std::fs::write(
            dir2.path().join("INI/BattleClient.ini"),
            "[Battles]\n0=P1\n[P1]\nScenario=Missions\\primary.map\nDescription=Main Op\n",
        )
        .unwrap();
        std::fs::write(dir2.path().join("Missions/bonus.map"), "[Basic]\nName=B\n").unwrap();
        std::fs::write(dir2.path().join("Missions/primary.map"), "[Basic]\nName=P\n").unwrap();
        let install2 = ClientInstall::read(dir2.path()).unwrap().unwrap();
        let rows2 = install2.campaigns.as_ref().unwrap();
        assert!(rows2.iter().any(|r| r.description == "Bonus Op"));
        assert!(rows2.iter().any(|r| r.description == "Main Op"));

        // 3. Case-only rename still resolves via `loose_path`.
        let p1 = rows2.iter().find(|r| r.description == "Main Op").unwrap();
        std::fs::rename(
            dir2.path().join("Missions/primary.map"),
            dir2.path().join("Missions/PRIMARY.map"),
        )
        .unwrap();
        assert!(p1.loose_path(dir2.path()).is_ok());
    }

    #[test]
    fn unavailable_and_escaping_client_files_are_not_imported() {
        let dir = TestDirectory::new("client-invalid");
        assert_eq!(ClientInstall::read(dir.path()).unwrap(), None);
        std::fs::create_dir_all(dir.path().join("Resources")).unwrap();
        let definitions = dir.path().join("Resources/ClientDefinitions.ini");
        let assert_no_catalog = || {
            let client = ClientInstall::read(dir.path()).unwrap().unwrap();
            assert!(client.maps.is_empty() && client.modes.is_empty());
            assert!(client.campaigns.is_none());
        };
        std::fs::write(&definitions, "[Settings]\nMPMapsPath=missing.ini\n").unwrap();
        assert_no_catalog();
        std::fs::write(&definitions, "[Settings]\nMPMapsPath=../outside.ini\n").unwrap();
        assert_no_catalog();
        #[cfg(unix)]
        {
            let outside = TestDirectory::new("client-outside");
            std::fs::write(outside.path().join("maps.ini"), "[GameModes]\n0=External\n").unwrap();
            std::os::unix::fs::symlink(
                outside.path().join("maps.ini"),
                dir.path().join("escape.ini"),
            )
            .unwrap();
            std::fs::write(&definitions, "[Settings]\nMPMapsPath=escape.ini\n").unwrap();
            assert_no_catalog();
        }
    }

    #[test]
    fn phase3_r6_malformed_section_bad_map_entry_and_unicode_case_rename() {
        let dir = TestDirectory::new("client-r6-fixes");
        std::fs::create_dir_all(dir.path().join("Resources")).unwrap();
        std::fs::create_dir_all(dir.path().join("INI")).unwrap();
        std::fs::create_dir_all(dir.path().join("Maps")).unwrap();
        std::fs::create_dir_all(dir.path().join("Missions")).unwrap();

        // 1. Malformed `[Broken` section header must NOT let subsequent keys overwrite [Settings].
        std::fs::write(
            dir.path().join("Resources/ClientDefinitions.ini"),
            "[Settings]\nMPMapsPath=INI/MPMaps.ini\n[Broken\nMPMapsPath=INI/missing.ini\n",
        )
        .unwrap();
        // 2. One malformed escaping mode/map entry must NOT discard valid modes and maps.
        std::fs::write(
            dir.path().join("INI/MPMaps.ini"),
            "[GameModes]\n0=Standard\n1=BadMode\n[Standard]\nUIName=Standard\nINIFiles=\n\
             [BadMode]\nUIName=BadMode\nINIFiles=../outside.ini\n\
             [MultiMaps]\n0=Maps/good\n1=../escape\n[Maps/good]\nDescription=Good Map\nGameModes=Standard\n\
             [../escape]\nDescription=Bad Map\nGameModes=Standard\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("Maps/good.map"), "[Basic]\nName=Good\n").unwrap();
        // 3. Unicode case-only loose mission rename resolves cleanly.
        std::fs::write(
            dir.path().join("INI/BattleClient.ini"),
            "[Battles]\n0=U1\n[U1]\nScenario=Missions/École.map\nDescription=Unicode Op\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("Missions/école.map"), "[Basic]\nName=U\n").unwrap();

        let install = ClientInstall::read(dir.path())
            .expect("client read ok")
            .expect("client present");
        assert_eq!(install.maps.len(), 1, "valid map must survive sibling invalid map entry");
        assert_eq!(install.maps[0].display_name.as_deref(), Some("Good Map"));
        let u1 = install
            .loose_campaign("Missions/ÉCOLE.map")
            .expect("unicode case-insensitive loose_campaign lookup");
        assert!(
            u1.loose_path(dir.path()).is_ok(),
            "unicode case-only loose_path must resolve"
        );
    }

    #[test]
    fn phase4_lookback_unauthored_loose_missions_do_not_hijack_vanilla_install() {
        let dir = TestDirectory::new("client-unauthored-loose");
        std::fs::create_dir_all(dir.path().join("Missions")).unwrap();
        std::fs::write(
            dir.path().join("Missions/extra.map"),
            "[Basic]\nName=Loose Extra\nPlayer=Americans\n[Map]\n",
        )
        .unwrap();
        assert_eq!(
            ClientInstall::read(dir.path()).unwrap(),
            None,
            "folder with only loose Missions/ and no ClientDefinitions.ini or authored BattleClient.ini must not override vanilla battle*.ini"
        );

        // Malformed `[Broken` header in a loose map must leave [Basic] so keys after it
        // cannot inject `Player=`.
        let dir2 = TestDirectory::new("client-malformed-loose-header");
        std::fs::create_dir_all(dir2.path().join("INI")).unwrap();
        std::fs::create_dir_all(dir2.path().join("Missions")).unwrap();
        std::fs::write(
            dir2.path().join("INI/BattleClient.ini"),
            "[Battles]\n0=M1\n[M1]\nScenario=Missions/ok.map\nDescription=Ok\n",
        )
        .unwrap();
        std::fs::write(dir2.path().join("Missions/ok.map"), "[Basic]\nPlayer=Americans\n[Map]\n")
            .unwrap();
        std::fs::write(
            dir2.path().join("Missions/broken.map"),
            "[Basic]\nName=Broken\n[Malformed\nPlayer=Americans\n[Map]\n",
        )
        .unwrap();
        let install = ClientInstall::read(dir2.path()).unwrap().unwrap();
        let rows = install.campaigns.as_ref().unwrap();
        assert!(
            !rows
                .iter()
                .any(|r| r.scenario.to_ascii_lowercase().contains("broken")),
            "keys following a malformed `[Malformed` header must not bleed into [Basic]"
        );
    }
}
