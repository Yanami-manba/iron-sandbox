// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Pre-map snapshot of base rules (`rules*.ini` / `rulesmd.ini`) tech-tree metadata.
//!
//! Campaign `.map` files routinely lock tech by overriding `TechLevel=-1/11`,
//! `BuildLimit=0`, `Owner=`, or `ForbiddenHouses=` on top of the base rules.
//! Capturing this lightweight manifest directly from `selected_rules_root` before
//! map overrides are merged lets the offline Campaign Entertainment Trainer
//! restore clean faction tech trees and bypass map tech locks **without ever
//! editing any `.map` file**.

use std::collections::HashMap;

use crate::rules::ini_parser::IniFile;
use crate::rules::object_type::ObjectCategory;

/// Base-rules tech metadata for a single buildable TechnoType (Building/Infantry/Vehicle/Aircraft).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BaseTechEntry {
    /// Original `TechLevel=` in base rules (`-1` if unbuildable even in base rules).
    pub tech_level: i32,
    /// Original `BuildLimit=` in base rules (`i32::MAX` if unlimited).
    pub build_limit: i32,
    /// Bitmask of sides (`0..=3`: bit 0=Allied/GDI, bit 1=Soviet/Nod, bit 2=ThirdSide, bit 3=FourthSide)
    /// derived from `Owner=` and `[Sides]` in base rules.
    pub owner_sides_mask: u8,
    /// Bitmask of sides that `RequiredHouses=` allows (`0x0F` if unrestricted).
    pub required_sides_mask: u8,
    /// Whether `Owner=` was explicitly non-empty in base rules.
    pub has_explicit_owner: bool,
    /// Whether this entry is a BuildingType with a `SuperWeapon=` in base rules.
    pub has_superweapon: bool,
    /// Original `SuperWeapon=` ID if present.
    pub super_weapon: Option<String>,
    /// Original `SuperWeapon2=` ID if present.
    pub super_weapon2: Option<String>,
    /// Bitmask of sides (`0..=3`) inferred from faction-specific `Prerequisite=` building tokens
    /// (`GA*`/`ALL*`→0, `NA*`/`SOV*`→1, `YA*`/`YUR*`→2, `FA*`/`S4*`→3 excluding generic `FACTORY`).
    pub prerequisite_sides_mask: u8,
    /// True when base rules mark this type as AI-only / internal / do-not-use
    /// (e.g. `Prerequisite=` contains `AILOCK`, or `Name=` has `(Do Not Use)` /
    /// `(AI)` / `(No Attack)` / `(No Back)` / `Addon -`). Human sidebar must
    /// never admit these via tech-lock bypass or faction presets.
    pub has_ai_lock: bool,
    pub category: ObjectCategory,
}

/// Classify a building/prerequisite/type ID token into a 4-side bitmask
/// (`bit 0=Allied, bit 1=Soviet, bit 2=ThirdSide, bit 3=FourthSide`), honoring
/// 4-side Ares-compatible / RA2 cross-prefix exceptions before prefix heuristics.
pub fn token_side_bit(up_tok: &str) -> u8 {
    match up_tok {
        // Allied defenses whose legacy IDs do not start with `GA`:
        // NASAM = Patriot Missiles (Allied), ATESLA = Prism Tower, GTGCAN = Grand Cannon.
        "NASAM" | "ATESLA" | "GTGCAN" => return 1_u8 << 0,
        // Soviet defense whose ID does not start with `NA`:
        "TESLA" => return 1_u8 << 1,
        // Third-side structure whose legacy ID starts with `NA`:
        // NACLON = Cloning Vats.
        "NACLON" => return 1_u8 << 2,
        _ => {}
    }
    if (up_tok.starts_with("GA") && !up_tok.starts_with("GALITE")) || up_tok.starts_with("ALL") {
        1_u8 << 0
    } else if (up_tok.starts_with("NA") && !up_tok.starts_with("NALITE"))
        || up_tok.starts_with("SOV")
    {
        1_u8 << 1
    } else if up_tok.starts_with("YA") || up_tok.starts_with("YUR") {
        1_u8 << 2
    } else if up_tok.starts_with("S4") || (up_tok.starts_with("FA") && up_tok != "FACTORY") {
        1_u8 << 3
    } else {
        0
    }
}

/// Snapshot of pre-map base rules tech tree data keyed by uppercase type ID.
#[derive(Debug, Clone, Default)]
pub struct BaseTechManifest {
    entries: HashMap<String, BaseTechEntry>,
    /// Uppercase country ID -> side index (0..=3 for playable sides).
    country_to_side: HashMap<String, u8>,
}

impl BaseTechManifest {
    /// Build a manifest from the unmodified root rules INI (`rules*.ini` / `rulesmd.ini`).
    pub fn from_base_ini(ini: &IniFile) -> Self {
        let mut country_to_side: HashMap<String, u8> = HashMap::new();
        if let Some(sides_sec) = ini.section("Sides") {
            let mut side_idx: u8 = 0;
            for (_side_name, countries_raw) in sides_sec.raw_entries() {
                if side_idx < 4 {
                    for token in countries_raw.split(',') {
                        let c = token.trim();
                        if !c.is_empty() {
                            country_to_side.insert(c.to_ascii_uppercase(), side_idx);
                        }
                    }
                }
                side_idx = side_idx.saturating_add(1);
            }
        }
        // Fallback mappings for standard retail YR country names if `[Sides]` was minimal.
        for &(country, side) in &[
            ("AMERICANS", 0_u8),
            ("ALLIANCE", 0),
            ("FRENCH", 0),
            ("GERMANS", 0),
            ("BRITISH", 0),
            ("RUSSIANS", 1),
            ("CONFEDERATION", 1),
            ("AFRICANS", 1),
            ("ARABS", 1),
            ("YURICOUNTRY", 2),
        ] {
            country_to_side.entry(country.to_owned()).or_insert(side);
        }

        let parse_side_mask = |raw: &str| -> u8 {
            let mut mask = 0_u8;
            for token in raw.split(',') {
                let key = token.trim().to_ascii_uppercase();
                if let Some(&side) = country_to_side.get(&key)
                    && side < 4
                {
                    mask |= 1_u8 << side;
                }
            }
            mask
        };

        let mut entries = HashMap::new();
        for &(reg_sec, category) in &[
            ("BuildingTypes", ObjectCategory::Building),
            ("InfantryTypes", ObjectCategory::Infantry),
            ("VehicleTypes", ObjectCategory::Vehicle),
            ("AircraftTypes", ObjectCategory::Aircraft),
        ] {
            let Some(reg) = ini.section(reg_sec) else {
                continue;
            };
            for (_k, id_raw) in reg.raw_entries() {
                let id = id_raw.trim();
                if id.is_empty() {
                    continue;
                }
                let upper = id.to_ascii_uppercase();
                let Some(sec) = ini.section(id) else {
                    continue;
                };
                let tech_level = sec
                    .peek_value("TechLevel")
                    .and_then(|v| v.trim().parse::<i32>().ok())
                    .unwrap_or(-1);
                let build_limit = sec
                    .peek_value("BuildLimit")
                    .and_then(|v| v.trim().parse::<i32>().ok())
                    .unwrap_or(i32::MAX);
                let owner_raw = sec.peek_value("Owner").unwrap_or("").trim();
                let has_explicit_owner = !owner_raw.is_empty();
                let mut owner_sides_mask = parse_side_mask(owner_raw);
                let req_raw = sec.peek_value("RequiredHouses").unwrap_or("").trim();
                let required_sides_mask = if req_raw.is_empty() {
                    0x0F
                } else {
                    // Non-empty `RequiredHouses=` matching no playable side (e.g. `Neutral`)
                    // must remain `0` (blocked for all playable sides), never `0x0F`.
                    parse_side_mask(req_raw)
                };
                // If `Owner=` lists countries across multiple sides (common when captured
                // factories can produce shared structures/units), narrow side ownership
                // when `RequiredHouses=` cleanly designates a specific faction.
                if required_sides_mask != 0x0F {
                    owner_sides_mask &= required_sides_mask;
                }
                let super_weapon = sec
                    .peek_value("SuperWeapon")
                    .map(|v| v.trim())
                    .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("none"))
                    .map(str::to_owned);
                let super_weapon2 = sec
                    .peek_value("SuperWeapon2")
                    .map(|v| v.trim())
                    .filter(|v| !v.is_empty() && !v.eq_ignore_ascii_case("none"))
                    .map(str::to_owned);
                let has_superweapon = super_weapon.is_some() || super_weapon2.is_some();
                let prereq_raw = sec.peek_value("Prerequisite").unwrap_or("");
                let mut prerequisite_sides_mask = 0_u8;
                for token in prereq_raw.split(',') {
                    let up_tok = token.trim().to_ascii_uppercase();
                    if !up_tok.is_empty() {
                        prerequisite_sides_mask |= token_side_bit(&up_tok);
                    }
                }
                let name_raw = sec.peek_value("Name").unwrap_or("");
                let name_upper = name_raw.to_ascii_uppercase();
                let has_ai_lock = prereq_raw
                    .split(',')
                    .any(|p| p.trim().eq_ignore_ascii_case("AILOCK"))
                    || name_upper.contains("(DO NOT USE)")
                    || name_upper.contains("(AI)")
                    || name_upper.contains("(NO ATTACK)")
                    || name_upper.contains("(NO BACK)")
                    || name_upper.starts_with("ADDON -");

                entries.insert(
                    upper,
                    BaseTechEntry {
                        tech_level,
                        build_limit,
                        owner_sides_mask,
                        required_sides_mask,
                        has_explicit_owner,
                        has_superweapon,
                        super_weapon,
                        super_weapon2,
                        prerequisite_sides_mask,
                        has_ai_lock,
                        category,
                    },
                );
            }
        }

        Self {
            entries,
            country_to_side,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&BaseTechEntry> {
        self.entries.get(&id.to_ascii_uppercase())
    }

    pub fn side_for_country(&self, country_id: &str) -> Option<u8> {
        self.country_to_side
            .get(&country_id.to_ascii_uppercase())
            .copied()
    }
}

#[cfg(all(test, tests_rules_a_n))]
mod tests {
    use super::*;

    #[test]
    fn required_houses_neutral_blocks_all_playable_sides() {
        let ini = IniFile::from_str(
            "[Sides]\n\
             GDI=FactionA1,FactionA2,FactionA3\n\
             Nod=FactionB1,FactionB2,FactionB3\n\
             ThirdSide=FactionC1,FactionC2,FactionC3\n\
             FourthSide=FactionD1,FactionD2,FactionD3\n\
             Neutral=Neutral\n\
             [VehicleTypes]\n\
             0=NEUTVEH\n\
             1=MTNK\n\
             [InfantryTypes]\n\
             0=ADOG\n\
             [NEUTVEH]\n\
             Owner=FactionA1,FactionB1,FactionC1,FactionD1\n\
             RequiredHouses=Neutral\n\
             Prerequisite=FACTORY,CIVLAB\n\
             TechLevel=10\n\
             [MTNK]\n\
             Owner=FactionA1,FactionA2,FactionA3\n\
             TechLevel=2\n\
             [ADOG]\n\
             Owner=FactionA1,FactionB1,FactionC1,FactionD1\n\
             Prerequisite=GAPILE\n\
             TechLevel=2\n",
        );
        let manifest = BaseTechManifest::from_base_ini(&ini);
        assert_eq!(manifest.side_for_country("FactionA2"), Some(0));
        assert_eq!(manifest.side_for_country("FactionB3"), Some(1));
        assert_eq!(manifest.side_for_country("FactionD1"), Some(3));
        let neut = manifest.get("NEUTVEH").expect("NEUTVEH entry");
        assert_eq!(neut.required_sides_mask, 0);
        assert_eq!(neut.owner_sides_mask, 0);
        assert_eq!(
            neut.prerequisite_sides_mask, 0,
            "generic FACTORY must not be misclassified as fourth-side FA*"
        );

        let mtnk = manifest.get("MTNK").expect("MTNK entry");
        assert_eq!(mtnk.required_sides_mask, 0x0F);
        assert_eq!(mtnk.owner_sides_mask, 1 << 0);

        let adog = manifest.get("ADOG").expect("ADOG entry");
        assert_eq!(adog.prerequisite_sides_mask, 1 << 0);
    }
}
