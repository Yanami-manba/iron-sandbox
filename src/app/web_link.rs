// Modified for IronSandbox (2026-12-18) — GPLv3-only
//! Web pages the game opens in the player's own browser and folders in the
//! system's file manager. Online ranked profile links are disabled in this
//! offline single-player fork.

/// IronSandbox project homepage.
pub const WEBSITE: &str = "https://github.com/Yanami-manba/iron-sandbox/";

/// Where update texts point for IronSandbox releases.
pub const DOWNLOAD_PAGE: &str = "https://github.com/Yanami-manba/iron-sandbox/releases";

/// Ranked lobby profile URLs are disabled in IronSandbox (offline single-player
/// derivative with no player profile web service).
pub fn profile_url(name: &str) -> Option<String> {
    profile_url_in(&crate::i18n::selected_language(), name)
}

fn profile_url_in(_language: &str, _name: &str) -> Option<String> {
    None
}

/// Show `folder` in the system's file manager. False where none could be
/// started: the browser build has none.
pub fn open_folder(folder: &std::path::Path) -> bool {
    let folder = folder.to_string_lossy();
    // Explorer takes a path with `/` in it for no path and shows Documents.
    #[cfg(target_os = "windows")]
    let folder = folder.replace('/', "\\");
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    return open_with_system(&folder);
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        log::warn!("Cannot open {folder}");
        false
    }
}

/// Hand `target`, a web address or a folder, to the system's opener. False
/// when the opener could not be started.
#[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
fn open_with_system(target: &str) -> bool {
    use std::process::{Command, Stdio};
    let opener = if cfg!(target_os = "windows") {
        "explorer"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    let opened = Command::new(opener)
        .arg(target)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    match opened {
        Ok(mut child) => {
            log::info!("Opening {target}");
            // xdg-open may run the browser itself: reap it when it ends.
            let _ = std::thread::Builder::new()
                .name("vera-web-link".into())
                .spawn(move || child.wait());
            true
        }
        Err(error) => {
            log::warn!("Cannot open {target}: {error}");
            false
        }
    }
}

/// Open `url` in the player's browser: the system's opener on the desktop, a
/// new tab in the browser build. Hard-blocks upstream VERA20K domains.
pub fn open_in_browser(url: &str) {
    let trimmed = url.trim();
    let valid_safe_https = trimmed
        .get(..8)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("https://"))
        && trimmed.is_ascii()
        && !trimmed[8..].chars().any(|c| matches!(c, '@' | '\\'))
        && !trimmed[8..]
            .split(['/', '?', '#'])
            .next()
            .unwrap_or("")
            .is_empty();
    if !valid_safe_https || crate::app::lobby_http::is_blocked_upstream_host(trimmed) {
        log::warn!("IronSandbox blocked browser navigation to disallowed/upstream URL: {url}");
        return;
    }
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    open_with_system(trimmed);
    #[cfg(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown"))]
    if web_sys::window()
        .and_then(|window| window.open_with_url_and_target(trimmed, "_blank").ok())
        .is_none()
    {
        log::warn!("Cannot open {trimmed}");
    }
    #[cfg(all(not(feature = "wasm"), target_arch = "wasm32", target_os = "unknown"))]
    log::warn!("Cannot open {trimmed}");
}

#[cfg(all(test, tests_app_leaf))]
mod tests {
    use super::*;

    #[test]
    fn offline_fork_disables_online_profile_urls() {
        assert_eq!(profile_url_in("zh-CN", "Tanya"), None);
        assert_eq!(profile_url_in("pt-BR", "Tanya"), None);
        assert_eq!(profile_url_in("fr", "Tanya"), None);
        assert_eq!(profile_url_in("en", "Tanya"), None);
    }
}
