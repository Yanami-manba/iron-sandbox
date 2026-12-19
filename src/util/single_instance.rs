//! Single-instance startup gate isolated per IronSandbox settings directory.
//!
//! Native `WinMain` creates a named mutex before it creates a window. When the
//! name is already taken it raises and restores the window the first copy owns,
//! closes its own handle, logs, and returns without ever creating a second
//! window. Two live copies sharing one `VERA.INI` would otherwise both write it
//! on quit — the coherent `[Options]`/`[Video]`/`[Audio]` profile and the
//! `[Skirmish]` snapshot are whole-key overwrites, so the copy that quits second
//! silently discards everything the first one saved.
//!
//! IronSandbox scopes the mutex name (`IRONSANDBOX-SINGLE-INSTANCE-<hash>`) to
//! the active settings directory so upstream `VERA20K` (and separate portable
//! IronSandbox copies) never collide, and probes both `[Phobos]` and
//! non-`[Phobos]` window titles when waking an existing instance.
//!
//! ## Dependency rules
//! - Part of util/ — no dependencies on game modules.

use std::path::Path;

/// Prefix of IronSandbox's per-settings-directory Win32 mutex name.
pub const INSTANCE_MUTEX_PREFIX: &str = "IRONSANDBOX-SINGLE-INSTANCE";

/// Suffix appended to `WINDOW_TITLE` when compiled with Phobos support.
const PHOBOS_TITLE_SUFFIX: &str = " [Phobos]";

/// `ERROR_ALREADY_EXISTS` — the only status native treats as "another copy owns
/// the gate". Every other failure falls through into a normal launch.
#[cfg(any(windows, test))]
const ERROR_ALREADY_EXISTS: u32 = 0xb7;

/// `SW_RESTORE` — un-minimises the existing window without changing its size.
#[cfg(windows)]
const SW_RESTORE: i32 = 9;

/// `MB_OK | MB_ICONINFORMATION | MB_SETFOREGROUND` for fallback wakeup notice.
#[cfg(windows)]
const MB_ALREADY_RUNNING_FLAGS: u32 = 0x0000_0040 | 0x0001_0000;

/// Outcome of the startup gate.
#[derive(Debug)]
pub enum SingleInstance {
    /// This process owns the gate. The guard must live as long as the process:
    /// dropping it releases the name and lets a second copy through.
    Acquired(InstanceGuard),
    /// Another copy already owns the gate and has been raised to the
    /// foreground (or reported to the user if its window is not visible yet).
    /// The caller must return without creating a window.
    AlreadyRunning,
}

/// Holds the gate open for the lifetime of the process.
#[derive(Debug)]
pub struct InstanceGuard {
    #[cfg(windows)]
    handle: *mut core::ffi::c_void,
}

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        #[cfg(windows)]
        if !self.handle.is_null() {
            // SAFETY: `handle` came from a successful CreateMutexW in
            // `acquire_for_dir`, is closed exactly once here, and is never duplicated.
            unsafe { CloseHandle(self.handle) };
        }
    }
}

/// Whether `GetLastError` after the create call means another copy owns the
/// gate. Native compares against `ERROR_ALREADY_EXISTS` alone — any other
/// status, including an outright create failure, proceeds into a normal launch.
#[cfg(any(windows, test))]
fn another_copy_owns_gate(last_error: u32) -> bool {
    last_error == ERROR_ALREADY_EXISTS
}

/// Build the deterministic Win32 mutex name `IRONSANDBOX-SINGLE-INSTANCE-<16hex>`
/// scoped to `settings_dir`, completely isolated from upstream `VERA20K-SINGLE-INSTANCE`.
pub fn mutex_name_for_settings_dir(settings_dir: &Path) -> String {
    let resolved = std::fs::canonicalize(settings_dir)
        .or_else(|_| std::path::absolute(settings_dir))
        .unwrap_or_else(|_| settings_dir.to_path_buf());
    let raw = resolved.to_string_lossy();
    let stripped = raw
        .strip_prefix(r"\\?\UNC\")
        .map(|s| format!(r"\\{s}"))
        .or_else(|| raw.strip_prefix(r"\\?\").map(str::to_owned))
        .unwrap_or_else(|| raw.into_owned());
    let normalized = if cfg!(windows) {
        stripped
            .replace('/', "\\")
            .trim_end_matches(['\\', '/'])
            .to_lowercase()
    } else {
        stripped.trim_end_matches('/').to_owned()
    };
    let digest = crate::util::sha256::sha256_hex(normalized.as_bytes());
    format!("{INSTANCE_MUTEX_PREFIX}-{}", &digest[..16])
}

/// Candidate window titles to probe with `FindWindowW`: tries `window_title`
/// first, followed by its paired with/without `[Phobos]` variant so `[Phobos]`
/// and non-`[Phobos]` builds sharing a directory wake each other cleanly.
pub fn candidate_window_titles(window_title: &str) -> Vec<String> {
    let mut titles = Vec::with_capacity(2);
    titles.push(window_title.to_owned());
    let alt = if let Some(base) = window_title.strip_suffix(PHOBOS_TITLE_SUFFIX) {
        base.to_owned()
    } else {
        format!("{window_title}{PHOBOS_TITLE_SUFFIX}")
    };
    if !titles.iter().any(|t| t == &alt) {
        titles.push(alt);
    }
    titles
}

/// Encode a NUL-terminated UTF-16 string for the wide Win32 entry points.
#[cfg(windows)]
fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain(std::iter::once(0)).collect()
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateMutexW(
        attributes: *const core::ffi::c_void,
        initial_owner: i32,
        name: *const u16,
    ) -> *mut core::ffi::c_void;
    fn GetLastError() -> u32;
    fn CloseHandle(object: *mut core::ffi::c_void) -> i32;
}

#[cfg(windows)]
#[link(name = "user32")]
unsafe extern "system" {
    fn FindWindowW(class_name: *const u16, window_name: *const u16) -> *mut core::ffi::c_void;
    fn SetForegroundWindow(window: *mut core::ffi::c_void) -> i32;
    fn ShowWindow(window: *mut core::ffi::c_void, command: i32) -> i32;
    fn MessageBoxW(
        hwnd: *mut core::ffi::c_void,
        text: *const u16,
        caption: *const u16,
        utype: u32,
    ) -> i32;
}

/// Claim the startup gate for the active runtime settings directory.
pub fn acquire(window_title: &str) -> SingleInstance {
    acquire_for_dir(
        window_title,
        &crate::util::config::active_settings_dir_for_runtime(),
        false,
    )
}

/// Claim the startup gate scoped to `settings_dir`. When another IronSandbox
/// instance owns the same directory's gate, tries waking both `[Phobos]` and
/// non-`[Phobos]` window titles; if neither window is found yet and
/// `notify_if_unfound` is true (interactive desktop launch), pops an explicit
/// notice instead of exiting silently.
#[cfg(windows)]
pub fn acquire_for_dir(
    window_title: &str,
    settings_dir: &Path,
    notify_if_unfound: bool,
) -> SingleInstance {
    let mutex_name = mutex_name_for_settings_dir(settings_dir);
    let name = wide(&mutex_name);
    // SAFETY: a null security descriptor and a non-owning create are the
    // documented no-argument form; `name` outlives the call and is
    // NUL-terminated. GetLastError is read immediately, before any other call
    // on this thread can overwrite it — the same ordering native relies on.
    let (handle, last_error) = unsafe {
        let handle = CreateMutexW(std::ptr::null(), 0, name.as_ptr());
        (handle, GetLastError())
    };
    if !another_copy_owns_gate(last_error) {
        return SingleInstance::Acquired(InstanceGuard { handle });
    }

    let mut raised = false;
    for candidate in candidate_window_titles(window_title) {
        let title = wide(&candidate);
        // SAFETY: a null class name matches any class; `title` is NUL-terminated
        // and outlives the call.
        let existing = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
        if !existing.is_null() {
            unsafe {
                SetForegroundWindow(existing);
                ShowWindow(existing, SW_RESTORE);
            }
            raised = true;
            break;
        }
    }
    unsafe {
        if !handle.is_null() {
            CloseHandle(handle);
        }
    }
    if !raised && notify_if_unfound {
        let caption = wide("IronSandbox 钢铁沙盒");
        let body = wide(
            "检测到当前目录的 IronSandbox（钢铁沙盒）实例已在运行或正在保存配置退出，请稍候再试。\n\n\
             An IronSandbox instance for this directory is already running or shutting down.",
        );
        // SAFETY: both UTF-16 buffers are NUL-terminated and outlive MessageBoxW.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                body.as_ptr(),
                caption.as_ptr(),
                MB_ALREADY_RUNNING_FLAGS,
            );
        }
    }
    SingleInstance::AlreadyRunning
}

/// Non-Windows hosts have no gate: the native mechanism is a Win32 named mutex
/// and retail ships only for Windows. Development builds on other targets are
/// deliberately ungated.
#[cfg(not(windows))]
pub fn acquire_for_dir(
    _window_title: &str,
    _settings_dir: &Path,
    _notify_if_unfound: bool,
) -> SingleInstance {
    SingleInstance::Acquired(InstanceGuard {})
}

#[cfg(all(test, tests_util))]
mod tests {
    use super::*;

    #[test]
    fn only_error_already_exists_reports_a_running_copy() {
        assert!(another_copy_owns_gate(ERROR_ALREADY_EXISTS));
        // Success, and every failure native does not test for, launch normally.
        assert!(!another_copy_owns_gate(0));
        assert!(!another_copy_owns_gate(5)); // ERROR_ACCESS_DENIED
        assert!(!another_copy_owns_gate(0xb6)); // adjacent status, not the gate
        assert!(!another_copy_owns_gate(0xb8));
    }

    #[test]
    fn mutex_name_isolates_upstream_vera20k_and_hashes_settings_dir() {
        let dir_a = std::env::temp_dir().join("ironsandbox_mutex_test_a");
        let dir_b = std::env::temp_dir().join("ironsandbox_mutex_test_b");
        let name_a = mutex_name_for_settings_dir(&dir_a);
        let name_b = mutex_name_for_settings_dir(&dir_b);
        assert!(name_a.starts_with("IRONSANDBOX-SINGLE-INSTANCE-"));
        assert_ne!(name_a, "VERA20K-SINGLE-INSTANCE");
        assert!(!name_a.contains('\\') && !name_a.contains('/'));
        assert_eq!(name_a.len(), "IRONSANDBOX-SINGLE-INSTANCE-".len() + 16);
        assert_ne!(name_a, name_b);
        assert_eq!(name_a, mutex_name_for_settings_dir(&dir_a));
    }

    #[test]
    fn candidate_window_titles_cover_both_phobos_and_non_phobos_variants() {
        let base = "IronSandbox 钢铁沙盒 (基于 VERA20K 非官方单机衍生版)";
        let phobos = "IronSandbox 钢铁沙盒 (基于 VERA20K 非官方单机衍生版) [Phobos]";
        assert_eq!(
            candidate_window_titles(base),
            vec![base.to_owned(), phobos.to_owned()]
        );
        assert_eq!(
            candidate_window_titles(phobos),
            vec![phobos.to_owned(), base.to_owned()]
        );
    }
}
