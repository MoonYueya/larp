//! A probe: one GPU capture taken by the layer itself through PIX's event runtime.
//!
//! `LARP_PIX_CAPTURE=<path.wpix>` asks for it once, `LARP_PIX_CAPTURE_AT=<seconds>`
//! says how long to wait first (default 60, so the world is up and the frame is a
//! heavy one). The runtime (`WinPixEventRuntime.dll`, beside `larp.exe`) captures
//! the next frame to that path; PIX opens the file for counters and the event list.
//! Nothing happens without the variable: this is a capture switch, not a behaviour.

use std::os::windows::ffi::OsStrExt;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

static DONE: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
static START: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// `PIX_CAPTURE_GPU`: the capture PIX takes itself, of the frames presented.
const PIX_CAPTURE_GPU: u32 = 1 << 1;

fn path_env() -> Option<String> {
    std::env::var("LARP_PIX_CAPTURE").ok().filter(|s| !s.trim().is_empty())
}

fn wait_secs() -> u64 {
    std::env::var("LARP_PIX_CAPTURE_AT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(60)
}

/// Loads PIX's GPU capturer, which the runtime's capture asks for; the newest
/// installed copy under Program Files is the one PIX itself would load.
fn load_capturer() {
    let root = std::path::Path::new("C:\\Program Files\\Microsoft PIX");
    let Ok(dirs) = std::fs::read_dir(root) else { return };
    let mut found: Option<std::path::PathBuf> = None;
    for entry in dirs.flatten() {
        let candidate = entry.path().join("WinPixGpuCapturer.dll");
        if candidate.is_file() {
            found = Some(candidate);
        }
    }
    let Some(path) = found else {
        tracing::warn!("pix capture: no WinPixGpuCapturer.dll under Program Files\\Microsoft PIX");
        return;
    };
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    // SAFETY: the path is NUL-terminated and names the capturer PIX installed.
    let module = unsafe { LoadLibraryW(wide.as_ptr()) };
    if module.is_null() {
        tracing::warn!(path = %path.display(), "pix capture: WinPixGpuCapturer.dll did not load");
    }
}

/// Loads the event runtime once and answers the two entry points the capture uses.
fn entries() -> Option<(unsafe extern "system" fn(u32, *const core::ffi::c_void) -> i32, unsafe extern "system" fn(i32) -> i32)> {
    use std::sync::OnceLock;
    static FNS: OnceLock<Option<(unsafe extern "system" fn(u32, *const core::ffi::c_void) -> i32, unsafe extern "system" fn(i32) -> i32)>> =
        OnceLock::new();
    *FNS.get_or_init(|| {
        load_capturer();
        let wide: Vec<u16> = "WinPixEventRuntime.dll\0".encode_utf16().collect();
        // SAFETY: the name is NUL-terminated; the entry points, where found, have the
        // signatures the runtime documents for PIXBeginCapture2 and PIXEndCapture.
        unsafe {
            let module = LoadLibraryW(wide.as_ptr());
            if module.is_null() {
                tracing::warn!("pix capture: WinPixEventRuntime.dll did not load");
                return None;
            }
            let begin = GetProcAddress(module, c"PIXBeginCapture2".as_ptr().cast())?;
            let end = GetProcAddress(module, c"PIXEndCapture".as_ptr().cast())?;
            Some((std::mem::transmute(begin), std::mem::transmute(end)))
        }
    })
}

/// Called once a line: starts the capture when the switch asks and the wait has passed.
pub(crate) fn probe_line() {
    if path_env().is_none() || DONE.load(Ordering::Relaxed) || STARTED.load(Ordering::Relaxed) {
        return;
    }
    let start = *START.get_or_init(std::time::Instant::now);
    if start.elapsed().as_secs() < wait_secs() {
        return;
    }
    let Some((begin, _)) = entries() else { return };
    // SAFETY: the entry point is the runtime's; no parameters are handed to a GPU capture.
    let status = unsafe { begin(PIX_CAPTURE_GPU, core::ptr::null()) };
    STARTED.store(true, Ordering::Relaxed);
    tracing::info!(status = format!("{status:#x}"), "pix capture: begun, ends at the next present");
}

/// Called once a present: ends the capture on the frame after it began.
pub(crate) fn probe_frame() {
    if !STARTED.load(Ordering::Relaxed) || DONE.swap(true, Ordering::Relaxed) {
        return;
    }
    let Some((_, end)) = entries() else { return };
    // SAFETY: the entry point is the runtime's; nothing is discarded.
    let status = unsafe { end(0) };
    tracing::info!(path = ?path_env(), status = format!("{status:#x}"), "pix capture: ended");
}

