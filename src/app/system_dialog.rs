// Modified for IronSandbox (2026-12-17) — GPLv3-only
//! The system's own dialogs, for what the game window cannot show: a startup
//! that never got a working window or renderer, a panic, a graphics device
//! lost at startup or while playing, and a start on the system's software renderer, whose
//! window stays blank for minutes. A Windows
//! release build has no console and the app bundle and AppImage none either,
//! so without these the game would vanish with only the log knowing why. The
//! first-launch game folder questions (`app_bundle`) use the same macOS alert
//! and Linux dialog tool.
//!
//! Windows shows `MessageBoxW`, macOS an `NSAlert` and Linux `zenity` or
//! `kdialog`, whichever is installed; without either, stderr is all there is.
//!
//! Their words come from VERA's language files (`crate::i18n`), in the
//! language `app::initialize` chose; a failure before that reads in English.

use std::any::Any;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread::ThreadId;

pub use crate::app::strings::{FATAL_ISOLATION_NOTICE_BILINGUAL, with_fatal_isolation_notice};

/// Whether a fatal failure may wait on a click; see [`enable_fatal_messages`].
static FATAL_MESSAGES: AtomicBool = AtomicBool::new(false);
/// Set by the first fatal message, so a panic that brings down a second thread
/// does not stack another box over it.
static FATAL_MESSAGE_SHOWN: AtomicBool = AtomicBool::new(false);
/// The thread that turned fatal messages on: the game's main thread, whose
/// panic always ends the game. A worker's panic may not (the random map
/// dialog recovers from its generator's death), so it gets no box unless the
/// main thread re-raises it ([`report_reraised_panic`]).
static MAIN_THREAD: OnceLock<ThreadId> = OnceLock::new();

/// Let fatal failures, and the software renderer's warning, show a message
/// box. Only a launch a player is watching turns this on; captures, `-SPAWN`
/// test runs and tests leave it off so that nothing unattended waits on a
/// click.
/// Call it from the main thread.
pub fn enable_fatal_messages() {
    let _ = MAIN_THREAD.set(std::thread::current().id());
    FATAL_MESSAGES.store(true, Ordering::Release);
}

/// What the last worker thread's panic said, kept for the box the main
/// thread shows if that panic is re-raised there.
///
/// This and the flags above are process-wide statics because the panic hook
/// ([`report_panic`]) has no receiver and runs on whichever thread panicked;
/// the lock and atomics are for that thread boundary.
static WORKER_PANIC: Mutex<Option<String>> = Mutex::new(None);

/// The panic hook's notifier (`util::logging::install_panic_hook`). It runs
/// after the log and `except.txt` are written, and must not panic itself.
pub fn report_panic(info: &std::panic::PanicHookInfo<'_>) {
    let on_main = MAIN_THREAD.get() == Some(&std::thread::current().id());
    if on_main {
        // The game ends here; the network must not answer for it while the
        // box waits. A worker's panic may not end it, so it stops nothing.
        crate::net::udp::stop_io_after_crash();
    }
    if let Some(what) = note_panic(on_main, info.to_string(), &WORKER_PANIC) {
        show_crash(what);
    }
}

/// The main thread is about to re-raise a panic it caught
/// (`entry::run_app`). `resume_unwind` does not run the panic hook, so a
/// panic that began on a worker (pooled sim work, the frame hand-off thread)
/// would end the game with no box; show it here. A panic that began on the
/// main thread already showed its box, and [`show_fatal`] shows only one.
pub fn report_reraised_panic(payload: &(dyn Any + Send)) {
    crate::net::udp::stop_io_after_crash();
    show_crash(reraised_panic_text(payload, &WORKER_PANIC));
}

/// A panic the hook saw: the text for a box now, on the main thread, or
/// `None` on a worker, whose text is kept in case the main thread re-raises
/// it. A worker's panic alone shows nothing: it may not end the game.
fn note_panic(on_main: bool, what: String, worker: &Mutex<Option<String>>) -> Option<String> {
    if on_main {
        return Some(what);
    }
    *worker.lock().unwrap_or_else(PoisonError::into_inner) = Some(what);
    None
}

/// The text for a re-raised panic: the worker's own report (it has the
/// source location) when it is this panic's, else the payload's message.
fn reraised_panic_text(payload: &(dyn Any + Send), worker: &Mutex<Option<String>>) -> String {
    let message = payload
        .downcast_ref::<&str>()
        .copied()
        .or_else(|| payload.downcast_ref::<String>().map(String::as_str))
        .unwrap_or("");
    worker
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take()
        .filter(|what| !message.is_empty() && what.contains(message))
        .unwrap_or_else(|| message.to_owned())
}

fn show_crash(what: String) {
    #[cfg(not(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown")))]
    let (lost_device, retry) = {
        let lost = crate::render::gpu::lost_device();
        let retry = lost.and_then(|_| crate::app::persistence::startup_backend::record_loss());
        if lost.is_none() {
            // A panic on a working device is not the graphics API's fault.
            crate::app::persistence::startup_backend::forget_start();
        }
        (lost, retry)
    };
    #[cfg(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown"))]
    let (lost_device, retry) = (None, None);
    let (title, text) = crash_message(what, lost_device, retry);
    show_fatal(&title, &text);
}

/// The box for a panic. After the graphics device was lost (`lost_device`
/// is what the driver said), a panic is the loss's consequence: wgpu panics
/// on the first buffer it maps on the dead device, which at startup comes
/// before the frame loop could close the game (`App::close_after_graphics_loss`).
/// The player then reads about the driver, not about an internal error, and
/// which API the next start draws through when the loss came before startup
/// finished (`retry`); the log keeps the panic.
fn crash_message(
    mut what: String,
    lost_device: Option<&str>,
    retry: Option<wgpu::Backend>,
) -> (String, String) {
    if let Some(error) = lost_device {
        return graphics_lost_message(&GraphicsLost {
            error: error.to_owned(),
            saved: None,
            retry,
        });
    }
    if let Some((end, _)) = what.char_indices().nth(600) {
        what.truncate(end);
        what.push('…');
    }
    let body = crate::i18n::tr_fill("VERA:CrashText", &[("panic", &what), ("log", &log_note())]);
    (
        crate::i18n::tr("VERA:CrashTitle"),
        with_fatal_isolation_notice(&body),
    )
}

/// Tell the player why startup failed, before the process exits.
pub fn report_startup_failure(error: &anyhow::Error) {
    if error
        .downcast_ref::<crate::render::gpu::GraphicsUnavailable>()
        .is_some()
    {
        show_fatal(
            &crate::i18n::tr("VERA:GraphicsFailedTitle"),
            &crate::i18n::tr_fill(
                "VERA:GraphicsFailedText",
                &[
                    ("advice", &crate::i18n::tr(GRAPHICS_ADVICE)),
                    ("log", &log_note()),
                    ("error", &format!("{error:#}")),
                ],
            ),
        );
    } else {
        // Not the graphics API's failure: the next start keeps it.
        #[cfg(not(all(feature = "wasm", target_arch = "wasm32", target_os = "unknown")))]
        crate::app::persistence::startup_backend::forget_start();
        show_fatal(
            &crate::i18n::tr("VERA:StartFailedTitle"),
            &format!("{error:#}\n\n{}", log_note()),
        );
    }
}

/// Tell the player that the game draws with the processor, on the system's
/// software renderer `adapter` (`GpuContext::software_renderer`), and what to
/// do about it. The start goes on while the box shows.
pub fn report_software_renderer(adapter: &str) {
    if FATAL_MESSAGES.load(Ordering::Acquire) {
        let (title, message) = software_renderer_message(adapter);
        show_warning_beside(title, message);
    }
}

fn software_renderer_message(adapter: &str) -> (String, String) {
    (
        crate::i18n::tr("VERA:SoftwareRendererTitle"),
        crate::i18n::tr_fill(
            "VERA:SoftwareRendererText",
            &[
                ("adapter", &adapter),
                ("advice", &crate::i18n::tr(GRAPHICS_ADVICE)),
            ],
        ),
    )
}

/// Tell the player that the graphics API `[VERA] GraphicsAPI=` names
/// (`named`) found no adapter or could not start here, that the game draws
/// through `used` instead, and which line to remove. The start goes on while
/// the box shows.
pub fn report_graphics_api_refused(named: wgpu::Backend, used: wgpu::Backend) {
    if FATAL_MESSAGES.load(Ordering::Acquire) {
        let (title, message) = graphics_api_refused_message(named, used);
        show_warning_beside(title, message);
    }
}

pub const MO_STARTUP_WARNING_TITLE: &str =
    "【用户须知 / User Notice — IronSandbox】";

pub const MO_STARTUP_WARNING_BODY: &str = "\
欢迎使用 IronSandbox（钢铁沙盒）！\n\
检测到当前加载目录为《心灵终结》(Mental Omega) 本地目录（仅作物理只读加载，不会修改您原目录中的任何文件）。\n\n\
在开始游玩前，温馨提示以下几点：\n\
1. IronSandbox 是基于 VERA20K 开源引擎的非官方纯单机衍生分支，并非原版 gamemd.exe / Syringe 引擎，与 Speeder & Mentalmeisters（《心灵终结》官方制作组，https://mentalomega.com）、VERA20K 官方团队及 EA 均无隶属、合作、授权或背书关系。\n\
2. 为避免给原作者团队带来困扰，游玩中如遇到任何闪退、触发器异常、AI 行为或存档问题，请勿向《心灵终结》官方制作组 / 社区或 VERA20K 上游反馈。\n\
3. 欢迎随时在本项目仓库提交反馈或建议：\n\
   https://github.com/Yanami-manba/iron-sandbox/issues\n\n\
----------------------------------------------------------------------\n\
Welcome to IronSandbox!\n\
A local Mental Omega directory was detected (loaded strictly read-only; zero files in your original directory are modified).\n\n\
A friendly notice before you play:\n\
1. IronSandbox is an unofficial single-player fork of VERA20K (not original gamemd.exe / Syringe), and is not affiliated with, authorized by, or endorsed by Speeder & Mentalmeisters (https://mentalomega.com), VERA20K official, or Electronic Arts (EA).\n\
2. To avoid troubling the original teams, please do not report crashes, trigger glitches, AI quirks, or save issues encountered here to the Mental Omega team / community or VERA20K upstream.\n\
3. Feel free to report any issues or feedback at our repository:\n\
   https://github.com/Yanami-manba/iron-sandbox/issues";

/// Detects whether `dir` is a local Mental Omega installation (`rulesmo.ini` or
/// `expandmo*.mix` present at top level, case-insensitive).
pub fn is_mental_omega_directory(dir: &std::path::Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        // If directory listing is denied (e.g. execute-only permissions), still
        // probe canonical marker filenames directly so the isolation gate cannot
        // be silently bypassed.
        if ["rulesmo.ini", "RULESMO.INI", "RulesMO.ini", "Rulesmo.ini"]
            .iter()
            .any(|name| dir.join(name).is_file())
        {
            return true;
        }
        return (1..=99u8).any(|n| {
            let lower = format!("expandmo{n:02}.mix");
            let upper = format!("EXPANDMO{n:02}.MIX");
            dir.join(lower).is_file() || dir.join(upper).is_file()
        });
    };
    for entry in entries.flatten() {
        // Follow symlinks (`path().is_file()`) so a symlinked marker file still
        // triggers the friendly bilingual User Notice.
        if !entry.path().is_file() {
            continue;
        }
        let name = entry.file_name();
        let lower = name.to_string_lossy().to_ascii_lowercase();
        if lower == "rulesmo.ini" || (lower.starts_with("expandmo") && lower.ends_with(".mix")) {
            return true;
        }
    }
    false
}

/// Evaluates whether the native fallback Mental Omega confirmation dialog is
/// required (`(needs_confirmation, already_confirmed_by_launcher)`).
///
/// `IRONSANDBOX_MO_WARNED=1` ONLY covers `ra2_dir` when `ra2_dir` itself is a
/// Mental Omega directory (the exact path `_launcher_helper.ps1` validated and
/// popped up for). If `mod_dir` is a distinct Mental Omega folder (e.g. an
/// active `Mods/` subfolder selected on top of vanilla YR), confirmation is
/// still required!
pub fn evaluate_mental_omega_confirmation_need(
    ra2_dir: Option<&std::path::Path>,
    mod_dir: Option<&std::path::Path>,
    launcher_warned_env: bool,
) -> bool {
    let ra2_is_mo = ra2_dir.is_some_and(is_mental_omega_directory);
    let distinct_mod_is_mo = mod_dir.is_some_and(|m| {
        ra2_dir.is_none_or(|r| r != m) && is_mental_omega_directory(m)
    });
    if distinct_mod_is_mo {
        return true;
    }
    ra2_is_mo && !launcher_warned_env
}

/// Friendly bilingual User Notice shown when a player launches `IronSandbox.exe`
/// directly on a Mental Omega `GameDir` (without `_launcher_helper.ps1`) or
/// activates a Mental Omega `Mods/` folder. Always proceeds after display
/// (informational notice, never forces mandatory consent).
pub fn confirm_mental_omega_isolation_or_abort(
    ra2_dir: Option<&std::path::Path>,
    mod_dir: Option<&std::path::Path>,
) -> bool {
    let launcher_warned = std::env::var_os("IRONSANDBOX_MO_WARNED").is_some_and(|v| v == "1");
    if !evaluate_mental_omega_confirmation_need(ra2_dir, mod_dir, launcher_warned) {
        return true;
    }
    log::info!("{MO_STARTUP_WARNING_TITLE}\n{MO_STARTUP_WARNING_BODY}");
    let _ = std::io::Write::write_fmt(
        &mut std::io::stderr(),
        format_args!(
            "\x1b[36m======================================================================\n\
             {MO_STARTUP_WARNING_TITLE}\n\
             {MO_STARTUP_WARNING_BODY}\n\
             ======================================================================\x1b[0m\n"
        ),
    );
    if !FATAL_MESSAGES.load(Ordering::Acquire) {
        return true;
    }
    show_user_notice_ok(MO_STARTUP_WARNING_TITLE, MO_STARTUP_WARNING_BODY);
    true
}

fn graphics_api_refused_message(named: wgpu::Backend, used: wgpu::Backend) -> (String, String) {
    use crate::app::persistence::startup_backend::api_name;
    let named = api_name(named);
    (
        crate::i18n::tr_fill("VERA:GraphicsApiRefusedTitle", &[("api", &named)]),
        crate::i18n::tr_fill(
            "VERA:GraphicsApiRefusedText",
            &[
                ("api", &named),
                ("used", &api_name(used)),
                ("log", &log_note()),
            ],
        ),
    )
}

/// Why the game closed after its graphics device was lost
/// (`App::close_after_graphics_loss`).
pub struct GraphicsLost {
    /// What the driver said (`GpuContext::device_lost`).
    pub error: String,
    /// The description the single-player match was saved under.
    pub saved: Option<String>,
    /// The API the next start draws through instead, when the loss came
    /// before startup finished (`persistence::startup_backend::record_loss`).
    pub retry: Option<wgpu::Backend>,
}

/// Tell the player that the graphics driver stopped, what was saved and
/// where the log is. The game has left the screen by then.
pub fn report_graphics_lost(lost: &GraphicsLost) {
    let (title, message) = graphics_lost_message(lost);
    show_fatal(&title, &message);
}

fn graphics_lost_message(lost: &GraphicsLost) -> (String, String) {
    let mut text = vec![crate::i18n::tr("VERA:GraphicsLostText")];
    if let Some(name) = &lost.saved {
        text.push(crate::i18n::tr_fill(
            "VERA:GraphicsLostSaved",
            &[("name", name)],
        ));
    }
    if let Some(api) = lost.retry {
        let api = crate::app::persistence::startup_backend::api_name(api);
        text.push(crate::i18n::tr_fill(
            "VERA:GraphicsLostRetry",
            &[("api", &api)],
        ));
    }
    text.push(log_note());
    text.push(crate::i18n::tr_fill(
        "VERA:GraphicsLostDetails",
        &[("error", &lost.error)],
    ));
    (crate::i18n::tr("VERA:GraphicsLostTitle"), text.join("\n\n"))
}

/// What the graphics failure advises on this system, as its text's label.
#[cfg(target_os = "windows")]
const GRAPHICS_ADVICE: &str = "VERA:GraphicsAdviceWindows";
#[cfg(target_os = "macos")]
const GRAPHICS_ADVICE: &str = "VERA:GraphicsAdviceMac";
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const GRAPHICS_ADVICE: &str = "VERA:GraphicsAdviceLinux";

fn log_note() -> String {
    match crate::util::logging::log_file() {
        Some(path) => crate::i18n::tr_fill("VERA:LogFileDetails", &[("path", &path.display())]),
        None => crate::i18n::tr("VERA:NoLogFile"),
    }
}

fn show_fatal(title: &str, message: &str) {
    if !FATAL_MESSAGES.load(Ordering::Acquire) || FATAL_MESSAGE_SHOWN.swap(true, Ordering::AcqRel) {
        return;
    }
    let full_message = with_fatal_isolation_notice(message);
    show_error(title, &full_message);
}

/// Show an error box and wait until the player closes it.
#[cfg(target_os = "windows")]
fn show_error(title: &str, message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        ClipCursor, MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW, ShowCursor,
    };

    let wide = |text: &str| {
        text.chars()
            .map(|c| if c == '\0' { ' ' } else { c })
            .collect::<String>()
            .encode_utf16()
            .chain([0])
            .collect::<Vec<u16>>()
    };
    let (message, title) = (wide(message), wide(title));
    // SAFETY: both strings are NUL-terminated UTF-16 that outlive the calls; a
    // null rectangle and a null owner are documented arguments.
    unsafe {
        // The game may hold the pointer inside its window and hidden there
        // (`input::cursor`); the box needs it free and visible.
        ClipCursor(std::ptr::null());
        for _ in 0..64 {
            if ShowCursor(1) >= 0 {
                break;
            }
        }
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONERROR | MB_TOPMOST | MB_SETFOREGROUND,
        );
    }
}

/// Show an error box and wait until the player closes it. AppKit runs it on
/// the main thread only; elsewhere the log and stderr have to do.
#[cfg(target_os = "macos")]
fn show_error(title: &str, message: &str) {
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        alert(
            mtm,
            objc2_app_kit::NSAlertStyle::Critical,
            title,
            message,
            &[],
        );
    }
}

/// Run an alert modally and return the button the player chose; no
/// `buttons` gives AppKit's own OK.
#[cfg(target_os = "macos")]
pub fn alert(
    mtm: objc2::MainThreadMarker,
    style: objc2_app_kit::NSAlertStyle,
    title: &str,
    message: &str,
    buttons: &[&str],
) -> objc2_app_kit::NSModalResponse {
    use objc2_app_kit::NSAlert;
    use objc2_foundation::NSString;

    let alert = NSAlert::new(mtm);
    alert.setAlertStyle(style);
    alert.setMessageText(&NSString::from_str(title));
    alert.setInformativeText(&NSString::from_str(message));
    for button in buttons {
        alert.addButtonWithTitle(&NSString::from_str(button));
    }
    alert.runModal()
}

/// Show an error box and wait until the player closes it.
#[cfg(target_os = "linux")]
fn show_error(title: &str, message: &str) {
    use std::process::Command;

    let clean_title = title.replace('\0', " ");
    let clean_message = message.replace('\0', " ");
    let shown = match DialogTool::installed() {
        Some(DialogTool::Zenity) => Command::new("zenity")
            .args(["--error", "--no-markup", "--title=IronSandbox"])
            .arg(format!("--text={clean_title}\n\n{clean_message}"))
            .status()
            .is_ok_and(|s| s.success()),
        Some(DialogTool::Kdialog) => Command::new("kdialog")
            .args(["--title", "IronSandbox", "--error"])
            .arg(format!("{clean_title}\n\n{clean_message}"))
            .status()
            .is_ok_and(|s| s.success()),
        None => false,
    };
    if !shown {
        let _ = std::io::Write::write_fmt(
            &mut std::io::stderr(),
            format_args!("{title}\n\n{message}\n"),
        );
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn show_error(title: &str, message: &str) {
    let _ = std::io::Write::write_fmt(
        &mut std::io::stderr(),
        format_args!("{title}\n\n{message}\n"),
    );
}

/// Show a warning box on a thread of its own and return at once. It has no
/// owner window: one on the main thread, busy starting the game, would freeze
/// it. Unlike `show_error` it leaves the pointer alone: the game clips it only
/// once it has started (`input::cursor`), and hides it only over its own
/// window.
#[cfg(target_os = "windows")]
fn show_warning_beside(title: String, message: String) {
    let shown = std::thread::Builder::new()
        .name("warning box".to_owned())
        .spawn(move || {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                MB_ICONWARNING, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
            };

            let wide = |text: &str| {
        text.chars()
            .map(|c| if c == '\0' { ' ' } else { c })
            .collect::<String>()
            .encode_utf16()
            .chain([0])
            .collect::<Vec<u16>>()
    };
            let (message, title) = (wide(&message), wide(&title));
            // SAFETY: both strings are NUL-terminated UTF-16 that outlive the
            // call; a null owner is a documented argument.
            unsafe {
                MessageBoxW(
                    std::ptr::null_mut(),
                    message.as_ptr(),
                    title.as_ptr(),
                    MB_OK | MB_ICONWARNING | MB_TOPMOST | MB_SETFOREGROUND,
                );
            }
        });
    if let Err(error) = shown {
        log::warn!("Could not show the warning box: {error}");
    }
}

/// Show a warning box and return at once; a thread of its own waits for the
/// dialog program. The program gets no output of the game's, so whatever
/// waits on that output does not wait on the box too.
#[cfg(target_os = "linux")]
fn show_warning_beside(title: String, message: String) {
    use std::process::{Command, Stdio};

    let clean_title = title.replace('\0', " ");
    let clean_message = message.replace('\0', " ");
    let mut command = match DialogTool::installed() {
        Some(DialogTool::Zenity) => {
            let mut command = Command::new("zenity");
            command
                .args(["--warning", "--no-markup", "--title=IronSandbox"])
                .arg(format!("--text={clean_title}\n\n{clean_message}"));
            command
        }
        Some(DialogTool::Kdialog) => {
            let mut command = Command::new("kdialog");
            command
                .args(["--title", "IronSandbox", "--sorry"])
                .arg(format!("{clean_title}\n\n{clean_message}"));
            command
        }
        None => {
            let _ = std::io::Write::write_fmt(
                &mut std::io::stderr(),
                format_args!("{clean_title}\n\n{clean_message}\n"),
            );
            return;
        }
    };
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    let shown = std::thread::Builder::new()
        .name("warning box".to_owned())
        .spawn(move || {
            let _ = command.status();
        });
    if let Err(error) = shown {
        log::warn!("Could not show the warning box: {error}");
    }
}

/// AppKit shows an alert on the main thread only, which is busy starting the
/// game (Metal never offers a software renderer anyway); elsewhere stderr is
/// all there is.
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn show_warning_beside(title: String, message: String) {
    let _ = std::io::Write::write_fmt(
        &mut std::io::stderr(),
        format_args!("{title}\n\n{message}\n"),
    );
}

/// Friendly informational User Notice box (`OK` only, never blocks/aborts).
#[cfg(target_os = "windows")]
fn show_user_notice_ok(title: &str, message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        MB_ICONINFORMATION, MB_OK, MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW,
    };
    let wide = |text: &str| {
        text.chars()
            .map(|c| if c == '\0' { ' ' } else { c })
            .collect::<String>()
            .encode_utf16()
            .chain([0])
            .collect::<Vec<u16>>()
    };
    let (message, title) = (wide(message), wide(title));
    // SAFETY: NUL-terminated UTF-16 buffers outlive the modal call; null owner is valid.
    let _ = unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            message.as_ptr(),
            title.as_ptr(),
            MB_OK | MB_ICONINFORMATION | MB_TOPMOST | MB_SETFOREGROUND,
        )
    };
}

#[cfg(target_os = "macos")]
fn show_user_notice_ok(title: &str, message: &str) {
    let Some(mtm) = objc2::MainThreadMarker::new() else {
        return;
    };
    let _ = alert(
        mtm,
        objc2_app_kit::NSAlertStyle::Informational,
        title,
        message,
        &["OK"],
    );
}

#[cfg(target_os = "linux")]
fn show_user_notice_ok(title: &str, message: &str) {
    use std::process::Command;
    match DialogTool::installed() {
        Some(DialogTool::Zenity) => {
            let _ = Command::new("zenity")
                .args([
                    "--info",
                    "--no-markup",
                    "--icon-name=dialog-information",
                    "--title=IronSandbox",
                    "--ok-label=OK",
                ])
                .arg(format!("--text={title}\n\n{message}"))
                .status();
        }
        Some(DialogTool::Kdialog) => {
            let _ = Command::new("kdialog")
                .args(["--title", "IronSandbox", "--msgbox"])
                .arg(format!("{title}\n\n{message}"))
                .status();
        }
        None => {}
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn show_user_notice_ok(_title: &str, _message: &str) {}

/// The desktop's dialog program: zenity (GNOME and most desktops) or kdialog
/// (KDE), run as a child process.
#[cfg(target_os = "linux")]
#[derive(Clone, Copy)]
pub enum DialogTool {
    Zenity,
    Kdialog,
}

#[cfg(target_os = "linux")]
impl DialogTool {
    /// The installed tool that suits this desktop: kdialog on KDE, else
    /// zenity, else kdialog.
    pub fn installed() -> Option<Self> {
        let installed = |program: &str| {
            std::env::var_os("PATH").is_some_and(|path| {
                std::env::split_paths(&path).any(|folder| folder.join(program).is_file())
            })
        };
        let kde = std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|desktops| desktops.split(':').any(|desktop| desktop == "KDE"));
        if kde && installed("kdialog") {
            Some(Self::Kdialog)
        } else if installed("zenity") {
            Some(Self::Zenity)
        } else if installed("kdialog") {
            Some(Self::Kdialog)
        } else {
            None
        }
    }
}

#[cfg(all(test, tests_app_leaf))]
mod tests {
    use super::*;

    #[test]
    fn a_worker_panic_shows_its_box_only_when_the_main_thread_re_raises_it() {
        let worker = Mutex::new(None);
        let report = "panicked at src/sim/parallel.rs:13:5:\nzone build failed".to_owned();
        // On the worker: no box (the random-map generator's death is survived).
        assert_eq!(note_panic(false, report.clone(), &worker), None);
        // Re-raised on main with the same payload: the worker's full report.
        let payload: Box<dyn Any + Send> = Box::new("zone build failed".to_owned());
        assert_eq!(reraised_panic_text(&*payload, &worker), report);
        // A survived worker death is not shown for a later, different panic.
        assert_eq!(
            note_panic(false, "panicked: generator died".into(), &worker),
            None
        );
        let other: Box<dyn Any + Send> = Box::new("frame hand-off failed");
        assert_eq!(
            reraised_panic_text(&*other, &worker),
            "frame hand-off failed"
        );
        // A main-thread panic still shows at once.
        assert_eq!(note_panic(true, report.clone(), &worker), Some(report));
    }

    #[test]
    fn the_software_renderer_warning_names_the_renderer_and_what_to_do() {
        let (title, text) = software_renderer_message("Microsoft Basic Render Driver");
        assert!(!title.is_empty() && !title.contains("MISSING"), "{title}");
        assert!(text.contains("(Microsoft Basic Render Driver)"), "{text}");
        assert!(text.ends_with(&crate::i18n::tr(GRAPHICS_ADVICE)), "{text}");
    }

    #[test]
    fn the_refused_graphics_api_box_names_both_apis_and_the_line_to_remove() {
        let (title, text) = graphics_api_refused_message(wgpu::Backend::Gl, wgpu::Backend::Dx12);
        assert!(
            title.contains("OpenGL") && !title.contains("MISSING"),
            "{title}"
        );
        assert!(
            text.contains("OpenGL") && text.contains("DirectX 12"),
            "{text}"
        );
        assert!(
            text.contains("GraphicsAPI") && !text.contains('{'),
            "{text}"
        );
    }

    #[test]
    fn a_panic_after_the_device_was_lost_tells_about_the_driver() {
        let panic = "panicked at wgpu/src/util/device.rs:72:18:\nFailed to get mapped range \
                     for buffer created with mapped_at_creation"
            .to_owned();
        let (title, text) = crash_message(panic.clone(), None, None);
        assert_eq!(title, crate::i18n::tr("VERA:CrashTitle"));
        assert!(text.contains(&panic), "{text}");
        let driver = "Unexpected error variant (driver implementation is at fault)";
        let (title, text) = crash_message(panic.clone(), Some(driver), None);
        assert_eq!(title, crate::i18n::tr("VERA:GraphicsLostTitle"));
        assert!(text.ends_with(driver), "{text}");
        assert!(!text.contains("mapped_at_creation"), "{text}");
        assert!(!text.contains("DirectX 12"), "{text}");
        // Lost before startup finished on Vulkan: the next start's API is named.
        let (_, text) = crash_message(panic, Some(driver), Some(wgpu::Backend::Dx12));
        assert!(text.contains("DirectX 12"), "{text}");
    }

    #[test]
    fn the_graphics_lost_message_names_the_save_only_when_there() {
        let lost = GraphicsLost {
            error: "Device is lost".to_owned(),
            saved: Some("Skirmish Game".to_owned()),
            retry: None,
        };
        let (title, text) = graphics_lost_message(&lost);
        assert!(!title.is_empty() && !title.contains("MISSING"), "{title}");
        assert!(text.contains("\"Skirmish Game\""), "{text}");
        assert!(text.ends_with("Device is lost"), "{text}");
        let (_, text) = graphics_lost_message(&GraphicsLost {
            saved: None,
            ..lost
        });
        assert!(!text.contains("Skirmish Game"), "{text}");
    }

    #[test]
    fn fatal_dialogs_include_bilingual_mo_and_upstream_isolation_notice() {
        let (_, crash_txt) = crash_message("panicked: synthetic crash".to_owned(), None, None);
        assert!(crash_txt.contains("mentalomega.com"), "{crash_txt}");
        assert!(crash_txt.contains("心灵终结"), "{crash_txt}");
        assert!(crash_txt.contains("do not report bugs"), "{crash_txt}");
        assert!(
            crash_txt.contains("https://github.com/Yanami-manba/iron-sandbox/issues"),
            "{crash_txt}"
        );

        let (_, gl_txt) = graphics_lost_message(&GraphicsLost {
            error: "Device is lost".to_owned(),
            saved: None,
            retry: None,
        });
        let full_gl = with_fatal_isolation_notice(&gl_txt);
        assert!(full_gl.contains("mentalomega.com"), "{full_gl}");
        assert!(full_gl.contains("do not report bugs"), "{full_gl}");
        // Idempotent when called twice.
        assert_eq!(with_fatal_isolation_notice(&crash_txt), crash_txt);
    }

    #[test]
    fn mental_omega_directory_detection_and_bilingual_warning_popup_contract() {
        let tmp = std::env::temp_dir().join(format!(
            "ironsandbox_mo_detect_test_{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        assert!(!is_mental_omega_directory(&tmp));

        let rules_mo = tmp.join("RulesMO.INI");
        std::fs::write(&rules_mo, b"[General]\n").unwrap();
        assert!(is_mental_omega_directory(&tmp));
        std::fs::remove_file(&rules_mo).unwrap();
        assert!(!is_mental_omega_directory(&tmp));

        let expand_mo = tmp.join("EXPANDMO99.MIX");
        std::fs::write(&expand_mo, b"stub").unwrap();
        assert!(is_mental_omega_directory(&tmp));

        let vanilla = tmp.join("vanilla_yr");
        std::fs::create_dir_all(&vanilla).unwrap();
        assert!(!is_mental_omega_directory(&vanilla));

        // Scope tests for IRONSANDBOX_MO_WARNED:
        // 1) Vanilla ra2_dir + MO mod_dir MUST require confirmation even when launcher_warned=true!
        assert!(evaluate_mental_omega_confirmation_need(
            Some(&vanilla),
            Some(&tmp),
            true,
        ));
        // 2) MO ra2_dir with launcher_warned=false MUST require confirmation!
        assert!(evaluate_mental_omega_confirmation_need(
            Some(&tmp),
            None,
            false,
        ));
        // 3) MO ra2_dir already confirmed by launcher (and no distinct MO mod_dir) skips duplicate popup.
        assert!(!evaluate_mental_omega_confirmation_need(
            Some(&tmp),
            None,
            true,
        ));
        let _ = std::fs::remove_dir_all(&tmp);

        assert!(MO_STARTUP_WARNING_TITLE.contains("用户须知"));
        assert!(MO_STARTUP_WARNING_TITLE.contains("User Notice"));
        assert!(MO_STARTUP_WARNING_BODY.contains("Speeder & Mentalmeisters"));
        assert!(MO_STARTUP_WARNING_BODY.contains("https://mentalomega.com"));
        assert!(MO_STARTUP_WARNING_BODY.contains("请勿向《心灵终结》"));
        assert!(MO_STARTUP_WARNING_BODY.contains("please do not report"));
        assert!(MO_STARTUP_WARNING_BODY.contains("https://github.com/Yanami-manba/iron-sandbox/issues"));
    }
}
