// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! Unauthenticated public HTTPS reads from the configured online lobby
//! (`/v1/stats`, the online map library catalog/downloads, and optional gallery
//! category metadata). Blocking: call from worker threads only.

#[cfg(not(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown")))]
use anyhow::Context;
use anyhow::Result;

// The deployment sets this at build time; a runtime override supports staging.
pub const PUBLIC_LOBBY_URL: &str = "";
pub const DEFAULT_LOBBY_URL: &str = match option_env!("VERA20K_LOBBY_URL") {
    Some(value) => value,
    None => PUBLIC_LOBBY_URL,
};
pub const CLIENT_VERSION: &str = env!("VERA20K_VERSION");
pub const USER_AGENT: &str = "IronSandbox/1.1.0";
pub const PROBE_USER_AGENT: &str = "IronSandbox/1.1.0 probe";

/// Canonicalize a DNS hostname (repeatedly percent-decoding ASCII `%XX` octets,
/// normalizing UTS#46 IDNA fullwidth dot separators to `.`, stripping format chars,
/// IPv6 brackets, and all terminal DNS root dots `.`, and lowercasing) before
/// checking whether it resolves to upstream VERA20K infrastructure.
fn is_blocked_canonical_host(raw_host: &str) -> bool {
    let mut decoded = raw_host.trim().to_owned();
    for _ in 0..3 {
        let next = percent_decode_ascii_host(&decoded);
        if next == decoded {
            break;
        }
        decoded = next;
    }
    let normalized: String = decoded
        .chars()
        .filter(|&c| !matches!(c, '\u{00AD}' | '\u{200B}'..='\u{200D}' | '\u{FEFF}'))
        .map(|c| match c {
            '\u{3002}' | '\u{FF0E}' | '\u{FF61}' => '.',
            other => other,
        })
        .collect();
    let host = normalized
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    host == "vera20k.org"
        || host.ends_with(".vera20k.org")
        || host == "vera20k.com"
        || host.ends_with(".vera20k.com")
}

fn percent_decode_ascii_host(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (
                (bytes[i + 1] as char).to_digit(16),
                (bytes[i + 2] as char).to_digit(16),
            )
        {
            out.push(((hi << 4) | lo) as u8);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Single-player patch build disables upstream online lobby connections by default.
pub fn is_blocked_upstream_host(url: &str) -> bool {
    let trimmed = url.trim();
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    if let Ok(uri) = ureq::http::Uri::try_from(trimmed)
        && let Some(uri_host) = uri.host()
        && is_blocked_canonical_host(uri_host)
    {
        return true;
    }
    let lower = trimmed.to_ascii_lowercase();
    let after_scheme = lower
        .split_once("://")
        .map_or(lower.as_str(), |(_, rest)| rest);
    let authority = after_scheme.split(['/', '\\', '?', '#']).next().unwrap_or("");
    let host_port = authority
        .rsplit_once('@')
        .map_or(authority, |(_, h)| h);
    let host = if let Some(bracketed) = host_port.strip_prefix('[') {
        bracketed.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    is_blocked_canonical_host(host)
}

/// Validate a candidate HTTPS lobby base URL using the HTTP client's URI parser
/// semantics and reject upstream official domains (including absolute DNS root-dot
/// spellings and percent-encoded hostnames).
pub fn validate_lobby_base_url(raw: &str) -> Result<String> {
    let base = raw.trim();
    anyhow::ensure!(
        !base.is_empty()
            && base.starts_with("https://")
            && !base[8..].chars().any(|ch| matches!(ch, '@' | '?' | '#' | '\\')),
        "IronSandbox 非官方单机衍生版已禁用上游官方在线大厅连接"
    );
    #[cfg(not(all(target_arch = "wasm32", target_os = "unknown")))]
    {
        let uri = ureq::http::Uri::try_from(base)
            .ok()
            .filter(|u| u.scheme_str() == Some("https"));
        let Some(uri) = uri else {
            anyhow::bail!("IronSandbox 非官方单机衍生版仅支持有效 HTTPS 自定义大厅地址");
        };
        let Some(host) = uri.host() else {
            anyhow::bail!("IronSandbox 非官方单机衍生版仅支持有效 HTTPS 自定义大厅地址");
        };
        anyhow::ensure!(
            !host.is_empty()
                && !host.contains('%')
                && uri.path_and_query().is_none_or(|pq| pq.query().is_none())
                && !is_blocked_canonical_host(host)
                && !is_blocked_upstream_host(base),
            "IronSandbox 非官方单机衍生版已禁用上游官方在线大厅连接"
        );
    }
    #[cfg(all(target_arch = "wasm32", target_os = "unknown"))]
    {
        let authority = base[8..].split('/').next().unwrap_or("");
        let host = if let Some(bracketed) = authority.strip_prefix('[') {
            bracketed.split(']').next().unwrap_or("")
        } else {
            authority.split(':').next().unwrap_or("")
        };
        anyhow::ensure!(
            !host.is_empty()
                && host.is_ascii()
                && !host.contains('%')
                && !is_blocked_canonical_host(host)
                && !is_blocked_upstream_host(base),
            "IronSandbox 非官方单机衍生版已禁用上游官方在线大厅连接"
        );
    }
    Ok(base.to_owned())
}

pub fn lobby_base_url() -> Result<String> {
    let base = std::env::var("VERA20K_LOBBY_URL").unwrap_or_else(|_| DEFAULT_LOBBY_URL.to_owned());
    validate_lobby_base_url(&base)
}

/// The configured lobby's answer to a public read ([`lobby_get`]).
pub struct LobbyAnswer {
    pub status: u16,
    pub etag: Option<String>,
    pub body: Box<dyn std::io::Read>,
}

/// `GET <path>` from the configured lobby, for the reads that need no
/// session (`/v1/stats`, the map library), with `If-None-Match` when
/// `if_none_match` is given. Blocking: worker threads only. Its timeouts are
/// per read, not the session agent's 12 s in all, so a library map still
/// arrives on a slow line.
#[cfg(not(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown")))]
pub fn lobby_get(path: &str, if_none_match: Option<&str>) -> Result<LobbyAnswer> {
    anyhow::ensure!(
        path.starts_with('/') && !path.starts_with("//") && !path.contains('\\'),
        "invalid lobby path {path}"
    );
    let url = format!("{}{path}", lobby_base_url()?.trim_end_matches('/'));
    public_get(&url, if_none_match)
}

#[cfg(not(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown")))]
fn public_get(url: &str, if_none_match: Option<&str>) -> Result<LobbyAnswer> {
    anyhow::ensure!(
        !is_blocked_upstream_host(url),
        "IronSandbox 非官方单机衍生版已禁用上游官方在线大厅连接"
    );
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .proxy(None)
        .https_only(true)
        .max_redirects(0)
        .http_status_as_error(false)
        .timeout_connect(Some(std::time::Duration::from_secs(15)))
        .timeout_recv_response(Some(std::time::Duration::from_secs(30)))
        .timeout_per_read(Some(std::time::Duration::from_secs(30)))
        .build()
        .into();
    let mut request = agent.get(url).header("User-Agent", USER_AGENT);
    if let Some(tag) = if_none_match {
        request = request.header("If-None-Match", tag);
    }
    let response = request
        .call()
        .with_context(|| format!("cannot reach {url}"))?;
    Ok(LobbyAnswer {
        status: response.status().as_u16(),
        etag: response
            .headers()
            .get("ETag")
            .and_then(|tag| tag.to_str().ok())
            .map(str::to_owned),
        body: Box::new(response.into_body().into_reader()),
    })
}

/// The browser build starts no worker thread for these reads
/// ([`crate::app::worker::THREADS`]).
#[cfg(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown"))]
pub fn lobby_get(_path: &str, _if_none_match: Option<&str>) -> Result<LobbyAnswer> {
    anyhow::bail!("the browser build reads the lobby only through its session")
}

/// Optional gallery metadata is disabled in this offline single-player derivative.
pub fn gallery_categories_get() -> Result<Option<LobbyAnswer>> {
    Ok(None)
}

#[cfg(all(test, tests_app_leaf))]
mod tests {
    use super::{is_blocked_upstream_host, validate_lobby_base_url};

    #[test]
    fn blocks_both_upstream_domains_and_subdomains_with_or_without_root_dot() {
        let blocked = [
            "https://vera20k.org",
            "https://vera20k.org.",
            "https://vera20k.org..",
            "https://vera20k.org.:443/",
            "https://VERA20K.ORG.",
            "https://lobby.vera20k.org",
            "https://lobby.vera20k.org.",
            "https://lobby.vera20k.org.:443/v1",
            "https://downloads.vera20k.org.",
            "https://vera20k.com",
            "https://vera20k.com.",
            "https://vera20k.com.:443/v1",
            "https://api.vera20k.com",
            "https://api.vera20k.com.",
            "https://api.vera20k.com.:8443/v1",
            "https://%76era20k.org",
            "https://%2576era20k.org",
            "https://lobby.vera20k.%6frg.",
            "https://vera20k\u{3002}org",
            "https://lobby\u{ff0e}vera20k\u{ff61}com\u{3002}",
            "wss://lobby.vera20k.org.:443/ws",
            "vera20k.org.",
            "sub.vera20k.com.",
        ];
        for url in blocked {
            assert!(
                is_blocked_upstream_host(url),
                "expected upstream host predicate to block {url}"
            );
            if url.starts_with("https://") {
                assert!(
                    validate_lobby_base_url(url).is_err(),
                    "expected validate_lobby_base_url to reject {url}"
                );
            }
        }
    }

    #[test]
    fn permits_unrelated_https_hosts_and_rejects_non_https_or_malformed_bases() {
        let allowed = [
            "https://lobby.example.org",
            "https://lobby.example.org.:8443",
            "https://127.0.0.1:8443",
            "https://notvera20k.org",
            "https://my-vera20k.com.example.net",
        ];
        for url in allowed {
            assert!(
                !is_blocked_upstream_host(url),
                "expected unrelated host {url} not to match upstream denylist"
            );
            assert_eq!(
                validate_lobby_base_url(url).expect("valid custom HTTPS base"),
                url
            );
        }

        for invalid in [
            "",
            "http://lobby.example.org",
            "https://user@lobby.example.org",
            "https://lobby.example.org?x=1",
            "https://lobby.example.org#frag",
            "https://%6cobby.example.org",
        ] {
            assert!(
                validate_lobby_base_url(invalid).is_err(),
                "expected validate_lobby_base_url to reject invalid base {invalid}"
            );
        }
    }
}
