//! The title's mouse and cursor input sources (build 1.0.2.1; RVAs from the
//! preferred base `0x140000000`). Two switches, both off by default:
//!
//! - `LARP_CURSOR_PROBE=1` (measurement, log only): a detour on
//!   `0x52399b0`, the function that gives the value of one keyboard/mouse
//!   source of the input mapper (`this` in `rcx`, unused; the source id in
//!   `edx`; `r8` points at the source's edge flags, set to 0 first; the value
//!   in `xmm0`). Ids below `0x1000` are keys (a double buffer at
//!   `0x9ab17e8`, current half `[0x9ab1ae8]`); `MOUSE_*` `0x1000..0x100b` and
//!   `CURSOR_X/Y/ACCEPT/VALID` `0x2000..0x2003` go on (`jmp 0x5239a60` at
//!   `0x5239a2e`) to the routine below. Every call is counted by id; the
//!   first few of each id and a summary every ~5 s are logged, with the
//!   frame number and the cursor scale `[0x14a9e8890]`/`[0x14a9e8894]`. The
//!   title's own function runs and its value is returned unchanged.
//! - `LARP_MENU_CURSOR=1` ("path A"): `0x5239a60`, which on this console
//!   build answers every mouse/cursor source with a constant, is replaced by
//!   [`mouse_source_value`]. While the mouse is let go (not captured for the
//!   camera), the window has the focus, the world map is not open and the F10
//!   menu is closed, `CURSOR_X/Y` are the Windows cursor over the client area,
//!   `CURSOR_ACCEPT` and `MOUSE_LEFT` the left button, `MOUSE_RIGHT` the right
//!   one (what `INPUT_CURSOR_CANCEL` can read: there is no cursor cancel
//!   source), `CURSOR_VALID` 1.0; everything else, and everything while the
//!   mouse is captured or the map is open (`crate::mapmouse` owns the map),
//!   is what the title's routine gives. The Windows arrow is shown over the
//!   client area while the mouse is let go.
//!
//! - `LARP_MENU_CURSOR_DRAW` (on by default with `LARP_MENU_CURSOR=1`): the
//!   layer draws an arrow of its own where the mouse is
//!   (`larp_gpu::overlay::set_pointer_source`) while it is let go over the
//!   `F10` menu or a menu of the title ([`free_reason`]); with the mapper
//!   hook in (`crate::menumappings`) such a menu also lets the mouse go and
//!   takes it back when it closes ([`watch_state`], on the window's thread
//!   through `gameinput::mouse::request_sync`).
//!
//! Read from the 1.0.2.1 binary (checked again for this module):
//! - `0x5239a60(ecx = source, rdx = flags) -> xmm0`, tables `0x6766fa0` /
//!   `0x6766fd0`: `MOUSE_LEFT..EXTRABTN5` and `CURSOR_ACCEPT` clear the edge
//!   bits (`and byte [rdx], 0xf3`, `0x3ac700`) and give 0.0; `MOUSE_WHEEL_UP`,
//!   `MOUSE_X/Y` 0.0; `MOUSE_WHEEL_DOWN` -0.0; `CURSOR_X` `0.0 * [0xa9e8890]`;
//!   `CURSOR_Y` `0.0 * [0xa9e8894]`; `CURSOR_VALID` 1.0; any other id 0.0. Its
//!   only reference is the `jmp` at `0x5239a2e`.
//! - The scale: `0x1f77f70` stores `1.0 / (float)[0xa9438cc]` (or
//!   `[0xa9438ec]`) in `[0xa9e8890]` and `1.0 / (float)[0xa9438d0]` (or
//!   `[0xa9438f0]`) in `[0xa9e8894]`: one over a width and a height in
//!   pixels. So the cursor source is a pixel position and the value the title
//!   reads is that position over the size: 0..1 across the screen. We give
//!   the client-area share directly (the same thing when the picture fills
//!   the client area); the probe logs the scale and the size it implies.
//! - The edge bits, from the key path (`0x52399d7..0x5239a11`): bit `0x4`
//!   when the source changed between the two halves and is down now (just
//!   pressed), bit `0x8` when it changed and was down before (just let go);
//!   the value is 1.0 while down. The mouse buttons are given the same way,
//!   a half per frame of ours (`larp_gpu::frame::current`), a press shorter
//!   than a frame still seen down for one.
//! - Ids from the parameter table at `0x65f04b4..0x65f0568` (joaat of the
//!   names, 16-byte records): `MOUSE_LEFT` 0x1000, `MOUSE_RIGHT` 0x1001,
//!   `MOUSE_MIDDLE` 0x1002, `MOUSE_EXTRABTN1..5` 0x1003..0x1007,
//!   `MOUSE_WHEEL_UP/DOWN` 0x1008/0x1009, `MOUSE_X/Y` 0x100a/0x100b,
//!   `CURSOR_X/Y/ACCEPT/VALID` 0x2000..0x2003.
//!
//! Hook patterns as `crate::mapmouse` (the code bytes of build 1.0.2.1 are
//! compared before anything is written; another build gets no hook and a log
//! line), whose mouse handling is ported from Darner (GPL-3.0, TrustNo1,
//! git.gtahub.st/trustno1/Darner, release v2026.12.04.01); this module is
//! under the same licence.

use std::sync::atomic::{
    AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering,
};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use windows_sys::Win32::Foundation::{HWND, RECT};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

const PREFERRED: usize = 0x1_4000_0000;

/// The mapper's "value of a keyboard/mouse source" (`this`, id, flags) -> f32.
const SOURCE_VALUE: usize = 0x0523_99b0;
/// `push rbx; mov eax, edx; mov dword [r8], 0`: whole instructions, no
/// branch or RIP-relative operand, no branch into them.
const SOURCE_VALUE_PROLOGUE: [u8; 10] =
    [0x53, 0x89, 0xd0, 0x41, 0xc7, 0x00, 0x00, 0x00, 0x00, 0x00];
/// `jmp 0x5239a60` in `SOURCE_VALUE`, the mouse routine's only reference.
const SOURCE_VALUE_TAIL: usize = 0x0523_9a2e;
const SOURCE_VALUE_TAIL_BYTES: [u8; 5] = [0xe9, 0x2d, 0x00, 0x00, 0x00];
/// The mouse/cursor routine (id, flags) -> f32, constants on this build.
const MOUSE_VALUE: usize = 0x0523_9a60;
/// Its whole code (`0x5239a60..0x5239adb`): what [`title_mouse_value`] does.
const MOUSE_VALUE_CODE: [u8; 0x7b] = [
    0x48, 0x83, 0xec, 0x28, 0x8d, 0x81, 0x00, 0xf0, 0xff, 0xff, 0x83, 0xf8, 0x0b, 0x77, 0x21, 0x48,
    0x8d, 0x0d, 0x2a, 0xd5, 0x52, 0x01, 0x48, 0x63, 0x04, 0x81, 0x48, 0x01, 0xc8, 0xff, 0xe0, 0x48,
    0x89, 0xd1, 0xe8, 0x79, 0x2c, 0x17, 0xfb, 0xc5, 0xf8, 0x57, 0xc0, 0x48, 0x83, 0xc4, 0x28, 0xc3,
    0x81, 0xc1, 0x00, 0xe0, 0xff, 0xff, 0x83, 0xf9, 0x03, 0x77, 0xec, 0x48, 0x8d, 0x05, 0x2e, 0xd5,
    0x52, 0x01, 0x48, 0x63, 0x0c, 0x88, 0x48, 0x01, 0xc1, 0xff, 0xe1, 0xc5, 0xf8, 0x57, 0xc0, 0xc5,
    0xfa, 0x59, 0x05, 0xd9, 0xed, 0x7a, 0x05, 0xeb, 0xd2, 0xc5, 0xf8, 0x57, 0xc0, 0xc5, 0xfa, 0x59,
    0x05, 0xcf, 0xed, 0x7a, 0x05, 0xeb, 0xc4, 0xc5, 0xfa, 0x10, 0x05, 0x41, 0xd4, 0xd8, 0x00, 0xeb,
    0xba, 0xc5, 0xfa, 0x10, 0x05, 0xff, 0xd3, 0xd8, 0x00, 0xeb, 0xb0,
];
/// The first instructions the replacement's jump covers (`sub rsp, 0x28;
/// lea eax, [rcx - 0x1000]`).
const MOUSE_VALUE_ENTRY: [u8; 10] = [0x48, 0x83, 0xec, 0x28, 0x8d, 0x81, 0x00, 0xf0, 0xff, 0xff];
/// Its jump tables: `MOUSE_*` (12 entries) and `CURSOR_*` (4), offsets from each table.
const MOUSE_TABLE: usize = 0x0676_6fa0;
const CURSOR_TABLE: usize = 0x0676_6fd0;
/// To 0x5239a7f (flags, 0.0) x8, 0x5239a87 (0.0), 0x5239ac7 (-0.0), 0x5239a87 x2.
const MOUSE_TABLE_OFFSETS: [i32; 12] = [
    0x5239a7f - 0x6766fa0,
    0x5239a7f - 0x6766fa0,
    0x5239a7f - 0x6766fa0,
    0x5239a7f - 0x6766fa0,
    0x5239a7f - 0x6766fa0,
    0x5239a7f - 0x6766fa0,
    0x5239a7f - 0x6766fa0,
    0x5239a7f - 0x6766fa0,
    0x5239a87 - 0x6766fa0,
    0x5239ac7 - 0x6766fa0,
    0x5239a87 - 0x6766fa0,
    0x5239a87 - 0x6766fa0,
];
/// To 0x5239aab (X), 0x5239ab9 (Y), 0x5239a7f (accept: flags, 0.0), 0x5239ad1 (1.0).
const CURSOR_TABLE_OFFSETS: [i32; 4] = [
    0x5239aab - 0x6766fd0,
    0x5239ab9 - 0x6766fd0,
    0x5239a7f - 0x6766fd0,
    0x5239ad1 - 0x6766fd0,
];
/// The cursor's scale (one over the width / height), written by `0x1f77f70`.
const CURSOR_SCALE_X: usize = 0x0a9e_8890;
const CURSOR_SCALE_Y: usize = 0x0a9e_8894;
/// Which half of the key double buffer is current (0 or 1).
const KEY_BUFFER_HALF: usize = 0x09ab_1ae8;

const MOUSE_LEFT: u32 = 0x1000;
const MOUSE_RIGHT: u32 = 0x1001;
const MOUSE_WHEEL_DOWN: u32 = 0x1009;
const MOUSE_LAST: u32 = 0x100b;
const CURSOR_X: u32 = 0x2000;
const CURSOR_Y: u32 = 0x2001;
const CURSOR_ACCEPT: u32 = 0x2002;
const CURSOR_VALID: u32 = 0x2003;

/// The edge bits of a source's flags (cleared by the title's routine).
const JUST_PRESSED: u8 = 0x4;
const JUST_RELEASED: u8 = 0x8;
const EDGE_BITS: u8 = JUST_PRESSED | JUST_RELEASED;

pub(crate) const BUTTON_LEFT: u8 = 1 << 0;
pub(crate) const BUTTON_RIGHT: u8 = 1 << 1;
pub(crate) const BUTTON_MIDDLE: u8 = 1 << 2;
pub(crate) const BUTTON_X1: u8 = 1 << 3;
pub(crate) const BUTTON_X2: u8 = 1 << 4;
/// One wheel notch (`WHEEL_DELTA`).
const WHEEL_NOTCH: i32 = 120;

/// Counters: keys 0..0xff, then `MOUSE_*`, `CURSOR_*`, then everything else.
const KEY_SLOTS: usize = 0x100;
const MOUSE_SLOT: usize = KEY_SLOTS;
const CURSOR_SLOT: usize = MOUSE_SLOT + 12;
const OTHER_SLOT: usize = CURSOR_SLOT + 4;
const SLOTS: usize = OTHER_SLOT + 1;
/// Lines logged for the first calls of each mouse/cursor id, and of each other id.
const FIRST_MOUSE_LINES: u64 = 4;
const FIRST_OTHER_LINES: u64 = 1;
const SUMMARY_EVERY_US: u64 = 5_000_000;
/// The title counts as reading the cursor while it did this recently.
const CURSOR_READ_FRESH_US: u64 = 300_000;

fn var_is(name: &str, value: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v.trim() == value)
}

static PROBE_ON: LazyLock<bool> = LazyLock::new(|| var_is("LARP_CURSOR_PROBE", "1"));
static MENU_ON: LazyLock<bool> = LazyLock::new(|| var_is("LARP_MENU_CURSOR", "1"));
/// `LARP_MENU_CURSOR_DRAW`: the layer draws an arrow of its own over the
/// picture (`larp_gpu::overlay`) where the mouse is, while it is let go and
/// the `F10` menu or a screen with the cursor actions is open. On by
/// default with `LARP_MENU_CURSOR=1`; `0` / `1` say otherwise.
static DRAW_ON: LazyLock<bool> = LazyLock::new(|| match std::env::var("LARP_MENU_CURSOR_DRAW") {
    Ok(v) if v.trim() == "1" => true,
    Ok(v) if v.trim() == "0" => false,
    _ => *MENU_ON,
});
/// The title's window (its messages come through `on_message`), 0 before.
static TITLE_WINDOW: AtomicUsize = AtomicUsize::new(0);
/// What [`watch_state`] saw last: the mouse is wanted let go (menu / `F10`).
static WANT_FREE: AtomicBool = AtomicBool::new(false);

/// The image, once a hook of this module is in (0: none).
static BASE: AtomicUsize = AtomicUsize::new(0);
/// The probe's way to the title's `SOURCE_VALUE` (the detour's copy).
static ORIGINAL_SOURCE_VALUE: AtomicUsize = AtomicUsize::new(0);
/// The replacement of `MOUSE_VALUE` is in.
static MENU_LIVE: AtomicBool = AtomicBool::new(false);
/// The window's mouse is kept for this module or `crate::menumappings`.
static TRACKING: AtomicBool = AtomicBool::new(false);

static TOTAL: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static WINDOW: [AtomicU64; SLOTS] = [const { AtomicU64::new(0) }; SLOTS];
static NEXT_PROBE_SUMMARY_US: AtomicU64 = AtomicU64::new(0);

/// The Windows cursor over the client area, as a share of it.
static CURSOR_NX: AtomicU32 = AtomicU32::new(0x3f00_0000);
static CURSOR_NY: AtomicU32 = AtomicU32::new(0x3f00_0000);
static HAVE_POSITION: AtomicBool = AtomicBool::new(false);
static FOCUSED: AtomicBool = AtomicBool::new(true);
/// Buttons down now, and buttons that went down since the last frame's look.
static BUTTONS_DOWN: AtomicU8 = AtomicU8::new(0);
static BUTTONS_PRESSED: AtomicU8 = AtomicU8::new(0);
/// The same, for `crate::menumappings` (its own look per mapper update).
static BUTTONS_PRESSED_MAPPINGS: AtomicU8 = AtomicU8::new(0);
/// Wheel notches not handed out yet (`crate::menumappings`), and the rest of a partial notch.
static WHEEL_UP: AtomicU32 = AtomicU32::new(0);
static WHEEL_DOWN: AtomicU32 = AtomicU32::new(0);
static WHEEL_REST: AtomicI32 = AtomicI32::new(0);
static FRAMES: Mutex<ButtonFrames> = Mutex::new(ButtonFrames {
    frame: u64::MAX,
    now: 0,
    before: 0,
});
static LAST_CURSOR_READ_US: AtomicU64 = AtomicU64::new(0);
/// The replacement's reads since its last summary: given ours / left the title's.
static READS_OURS: AtomicU64 = AtomicU64::new(0);
static READS_KEPT: AtomicU64 = AtomicU64::new(0);
static LAST_KEPT_WHY: AtomicU8 = AtomicU8::new(0);
static NEXT_MENU_SUMMARY_US: AtomicU64 = AtomicU64::new(0);
static LOGGED_FIRST_OURS: AtomicBool = AtomicBool::new(false);
static LOGGED_CLICK_KEPT: AtomicBool = AtomicBool::new(false);

/// The mouse buttons as two frames see them (`now`, `before`).
struct ButtonFrames {
    frame: u64,
    now: u8,
    before: u8,
}

fn now_us() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_micros() as u64
}

fn image_size(base: usize) -> usize {
    // SAFETY: a mapped image keeps its headers.
    unsafe {
        let nt = base + ((base + 0x3c) as *const u32).read_unaligned() as usize;
        ((nt + 0x50) as *const u32).read_unaligned() as usize
    }
}

fn bytes_match(base: usize, rva: usize, expected: &[u8]) -> bool {
    if rva.saturating_add(expected.len()) > image_size(base) {
        return false;
    }
    // SAFETY: inside the mapped image, whose headers gave its size.
    unsafe { std::slice::from_raw_parts((base + rva) as *const u8, expected.len()) == expected }
}

fn table_matches(base: usize, rva: usize, offsets: &[i32]) -> bool {
    let bytes: Vec<u8> = offsets.iter().flat_map(|o| o.to_le_bytes()).collect();
    bytes_match(base, rva, &bytes)
}

/// A dword of the title's data (inside the image: checked at install).
fn read_u32(rva: usize) -> u32 {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return 0;
    }
    // SAFETY: an RVA inside the mapped image (checked against its size at install).
    unsafe { ((base + rva) as *const u32).read_unaligned() }
}

fn scale() -> (f32, f32) {
    (
        f32::from_bits(read_u32(CURSOR_SCALE_X)),
        f32::from_bits(read_u32(CURSOR_SCALE_Y)),
    )
}

/// The size a scale stands for (one over it), or 0 when it says nothing.
fn size_of_scale(s: f32) -> f32 {
    if s.is_finite() && s > 0.0 {
        1.0 / s
    } else {
        0.0
    }
}

fn slot(source: u32) -> usize {
    match source {
        0..0x100 => source as usize,
        0x1000..=MOUSE_LAST => MOUSE_SLOT + (source - 0x1000) as usize,
        CURSOR_X..=CURSOR_VALID => CURSOR_SLOT + (source - CURSOR_X) as usize,
        _ => OTHER_SLOT,
    }
}

fn source_name(source: u32) -> Option<&'static str> {
    const MOUSE: [&str; 12] = [
        "MOUSE_LEFT",
        "MOUSE_RIGHT",
        "MOUSE_MIDDLE",
        "MOUSE_EXTRABTN1",
        "MOUSE_EXTRABTN2",
        "MOUSE_EXTRABTN3",
        "MOUSE_EXTRABTN4",
        "MOUSE_EXTRABTN5",
        "MOUSE_WHEEL_UP",
        "MOUSE_WHEEL_DOWN",
        "MOUSE_X",
        "MOUSE_Y",
    ];
    const CURSOR: [&str; 4] = ["CURSOR_X", "CURSOR_Y", "CURSOR_ACCEPT", "CURSOR_VALID"];
    match source {
        0x1000..=MOUSE_LAST => Some(MOUSE[(source - 0x1000) as usize]),
        CURSOR_X..=CURSOR_VALID => Some(CURSOR[(source - CURSOR_X) as usize]),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// LARP_CURSOR_PROBE: the detour on the mapper's source function.
// ---------------------------------------------------------------------------

type SourceValueFn = unsafe extern "C" fn(u64, u32, *mut u32) -> f32;

/// In place of `SOURCE_VALUE`: the title's function, counted.
unsafe extern "C" fn probe_source_value(this: u64, source: u32, flags: *mut u32) -> f32 {
    let original = ORIGINAL_SOURCE_VALUE.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the arguments are the title's own.
    let value =
        unsafe { std::mem::transmute::<usize, SourceValueFn>(original)(this, source, flags) };
    // SAFETY: the title's flags pointer, which its function just wrote.
    let flags_now = if flags.is_null() {
        0
    } else {
        unsafe { flags.read() }
    };
    note_source(this, source, value, flags_now);
    value
}

fn note_source(this: u64, source: u32, value: f32, flags: u32) {
    let at = slot(source);
    WINDOW[at].fetch_add(1, Ordering::Relaxed);
    let seen = TOTAL[at].fetch_add(1, Ordering::Relaxed);
    let mouse_or_cursor = matches!(at, MOUSE_SLOT..OTHER_SLOT);
    let first_lines = if mouse_or_cursor {
        FIRST_MOUSE_LINES
    } else {
        FIRST_OTHER_LINES
    };
    if seen < first_lines {
        let (sx, sy) = scale();
        tracing::info!(
            source = format_args!("{source:#x}"),
            name = source_name(source).unwrap_or(if source < 0x1000 { "key" } else { "other" }),
            call = seen + 1,
            value,
            flags = format_args!("{flags:#x}"),
            this = format_args!("{this:#x}"),
            frame = larp_gpu::frame::current(),
            scale_x = sx,
            scale_y = sy,
            "cursor probe: source read"
        );
    }
    let now = now_us();
    let next = NEXT_PROBE_SUMMARY_US.load(Ordering::Relaxed);
    if next == 0 {
        let _ = NEXT_PROBE_SUMMARY_US.compare_exchange(
            0,
            now + SUMMARY_EVERY_US,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
    } else if now >= next
        && NEXT_PROBE_SUMMARY_US
            .compare_exchange(
                next,
                now + SUMMARY_EVERY_US,
                Ordering::Relaxed,
                Ordering::Relaxed,
            )
            .is_ok()
    {
        probe_summary();
    }
}

fn probe_summary() {
    let counts: Vec<u64> = WINDOW
        .iter()
        .map(|c| c.swap(0, Ordering::Relaxed))
        .collect();
    let keys = &counts[..KEY_SLOTS];
    let key_reads: u64 = keys.iter().sum();
    let key_ids = keys.iter().filter(|&&c| c != 0).count();
    let mut mouse = String::new();
    for (i, &c) in counts[MOUSE_SLOT..OTHER_SLOT].iter().enumerate() {
        if c != 0 {
            let id = if i < 12 {
                0x1000 + i as u32
            } else {
                CURSOR_X + (i - 12) as u32
            };
            if !mouse.is_empty() {
                mouse.push(' ');
            }
            mouse.push_str(&format!("{}={c}", source_name(id).unwrap_or("?")));
        }
    }
    if mouse.is_empty() {
        mouse.push_str("none");
    }
    let (sx, sy) = scale();
    let [nx, ny] = cursor_norm();
    tracing::info!(
        frame = larp_gpu::frame::current(),
        key_reads,
        key_ids,
        mouse_cursor_reads = %mouse,
        other_reads = counts[OTHER_SLOT],
        scale_x = sx,
        scale_y = sy,
        size_w = size_of_scale(sx),
        size_h = size_of_scale(sy),
        key_half = read_u32(KEY_BUFFER_HALF),
        menu_cursor = MENU_LIVE.load(Ordering::Relaxed),
        mouse_captured = crate::modules::gameinput::mouse::mouse_captured(),
        map_open = crate::mapmouse::is_map_active(),
        windows_cursor_x = nx,
        windows_cursor_y = ny,
        "cursor probe: reads in the last ~5 s"
    );
}

// ---------------------------------------------------------------------------
// LARP_MENU_CURSOR: the mouse routine.
// ---------------------------------------------------------------------------

/// What the title's `MOUSE_VALUE` gives (its code was compared at install).
///
/// # Safety
/// `flags` is the title's flags pointer for this read (or null).
unsafe fn title_mouse_value(source: u32, flags: *mut u32) -> f32 {
    let clear_edges = || {
        if !flags.is_null() {
            // SAFETY: the caller's pointer; `and byte [rdx], 0xf3` (`0x3ac700`).
            unsafe { *flags.cast::<u8>() &= !EDGE_BITS };
        }
    };
    match source {
        0x1000..=0x1007 | CURSOR_ACCEPT => {
            clear_edges();
            0.0
        }
        MOUSE_WHEEL_DOWN => -0.0,
        CURSOR_X => 0.0 * scale().0,
        CURSOR_Y => 0.0 * scale().1,
        CURSOR_VALID => 1.0,
        _ => 0.0,
    }
}

/// Why the title's values were kept for a read (logged in the summary).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Kept {
    NotKept = 0,
    Captured = 1,
    MapOpen = 2,
    F10Menu = 3,
    NoFocus = 4,
    NoPosition = 5,
}

impl Kept {
    fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::Captured,
            2 => Self::MapOpen,
            3 => Self::F10Menu,
            4 => Self::NoFocus,
            5 => Self::NoPosition,
            _ => Self::NotKept,
        }
    }
}

/// Whether the mouse's own values go to the title now, or why not.
fn ours_now() -> Result<(), Kept> {
    if crate::modules::gameinput::mouse::mouse_captured() {
        return Err(Kept::Captured);
    }
    if crate::mapmouse::is_map_active() {
        return Err(Kept::MapOpen);
    }
    if crate::settings::is_open() {
        return Err(Kept::F10Menu);
    }
    if !FOCUSED.load(Ordering::Relaxed) {
        return Err(Kept::NoFocus);
    }
    if !HAVE_POSITION.load(Ordering::Relaxed) {
        return Err(Kept::NoPosition);
    }
    Ok(())
}

fn cursor_norm() -> [f32; 2] {
    [
        f32::from_bits(CURSOR_NX.load(Ordering::Relaxed)),
        f32::from_bits(CURSOR_NY.load(Ordering::Relaxed)),
    ]
}

/// The buttons this frame and the frame before; the first look in a frame
/// moves them on.
fn button_frames(frame: u64) -> (u8, u8) {
    let mut f = FRAMES.lock().unwrap_or_else(|e| e.into_inner());
    if f.frame != frame {
        f.before = f.now;
        f.now = BUTTONS_DOWN.load(Ordering::Relaxed) | BUTTONS_PRESSED.swap(0, Ordering::Relaxed);
        f.frame = frame;
    }
    (f.now, f.before)
}

/// A button source as the key path gives keys: 1.0 while down, the edge bits.
fn button_value(now: u8, before: u8, button: u8) -> (f32, u8) {
    let down = now & button != 0;
    let was = before & button != 0;
    let edges = match (down, was) {
        (true, false) => JUST_PRESSED,
        (false, true) => JUST_RELEASED,
        _ => 0,
    };
    (if down { 1.0 } else { 0.0 }, edges)
}

/// In place of `MOUSE_VALUE` (reached by the `jmp` at `0x5239a2e`, with the
/// title's `ecx`/`rdx` and its caller's return address).
unsafe extern "C" fn mouse_source_value(source: u32, flags: *mut u32) -> f32 {
    let cursor_read = matches!(source, CURSOR_X..=CURSOR_ACCEPT);
    let now_us = now_us();
    if cursor_read {
        LAST_CURSOR_READ_US.store(now_us, Ordering::Relaxed);
    }
    let handled = matches!(source, MOUSE_LEFT | MOUSE_RIGHT | CURSOR_X..=CURSOR_VALID);
    let value = match (handled, ours_now()) {
        (false, _) => {
            // SAFETY: the title's own arguments.
            unsafe { title_mouse_value(source, flags) }
        }
        (true, Err(why)) => {
            READS_KEPT.fetch_add(1, Ordering::Relaxed);
            LAST_KEPT_WHY.store(why as u8, Ordering::Relaxed);
            // SAFETY: as above.
            unsafe { title_mouse_value(source, flags) }
        }
        (true, Ok(())) => {
            READS_OURS.fetch_add(1, Ordering::Relaxed);
            let [nx, ny] = cursor_norm();
            let value = match source {
                CURSOR_X => nx,
                CURSOR_Y => ny,
                CURSOR_VALID => 1.0,
                _ => {
                    let (now, before) = button_frames(larp_gpu::frame::current());
                    let button = if source == MOUSE_RIGHT {
                        BUTTON_RIGHT
                    } else {
                        BUTTON_LEFT
                    };
                    let (value, edges) = button_value(now, before, button);
                    if !flags.is_null() {
                        // SAFETY: the title's flags pointer for this read.
                        unsafe {
                            let low = flags.cast::<u8>();
                            *low = (*low & !EDGE_BITS) | edges;
                        }
                    }
                    value
                }
            };
            if !LOGGED_FIRST_OURS.swap(true, Ordering::Relaxed) {
                let (sx, sy) = scale();
                tracing::info!(
                    source = format_args!("{source:#x}"),
                    name = source_name(source).unwrap_or("?"),
                    value,
                    x = nx,
                    y = ny,
                    frame = larp_gpu::frame::current(),
                    scale_x = sx,
                    scale_y = sy,
                    "menu cursor: first mouse value given to the title"
                );
            }
            value
        }
    };
    menu_summary(now_us);
    value
}

fn menu_summary(now: u64) {
    let next = NEXT_MENU_SUMMARY_US.load(Ordering::Relaxed);
    if next == 0 {
        let _ = NEXT_MENU_SUMMARY_US.compare_exchange(
            0,
            now + SUMMARY_EVERY_US,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
        return;
    }
    if now < next
        || NEXT_MENU_SUMMARY_US
            .compare_exchange(
                next,
                now + SUMMARY_EVERY_US,
                Ordering::Relaxed,
                Ordering::Relaxed,
            )
            .is_err()
    {
        return;
    }
    let ours = READS_OURS.swap(0, Ordering::Relaxed);
    let kept = READS_KEPT.swap(0, Ordering::Relaxed);
    if ours == 0 && kept == 0 {
        return;
    }
    let [nx, ny] = cursor_norm();
    let (sx, sy) = scale();
    let down = BUTTONS_DOWN.load(Ordering::Relaxed);
    tracing::info!(
        frame = larp_gpu::frame::current(),
        reads_ours = ours,
        reads_kept = kept,
        kept_why = ?Kept::from_u8(LAST_KEPT_WHY.swap(0, Ordering::Relaxed)),
        x = nx,
        y = ny,
        left = down & BUTTON_LEFT != 0,
        right = down & BUTTON_RIGHT != 0,
        scale_x = sx,
        scale_y = sy,
        "menu cursor: cursor reads in the last ~5 s"
    );
}

/// The mouse as `crate::menumappings` sends it to the title's mapper.
#[derive(Clone, Copy, Debug)]
pub(crate) struct MouseNow {
    /// The Windows cursor over the client area, as a share of it.
    pub position: [f32; 2],
    /// Buttons down now, and buttons that went down since the last look.
    pub down: u8,
    pub pressed: u8,
    /// `None`: the mouse is the title's now (let go, focus, no map, no `F10` menu).
    pub why_not: Option<Kept>,
}

/// The mouse now, for `crate::menumappings` (takes its presses since its last look).
pub(crate) fn mouse_now() -> MouseNow {
    MouseNow {
        position: cursor_norm(),
        down: BUTTONS_DOWN.load(Ordering::Relaxed),
        pressed: BUTTONS_PRESSED_MAPPINGS.swap(0, Ordering::Relaxed),
        why_not: ours_now().err(),
    }
}

/// Takes one wheel notch up (or down), if any is waiting.
pub(crate) fn take_notch(up: bool) -> bool {
    let counter = if up { &WHEEL_UP } else { &WHEEL_DOWN };
    counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
        .is_ok()
}

/// Drops the waiting wheel notches (the mouse is not the title's now).
pub(crate) fn clear_notches() {
    WHEEL_UP.store(0, Ordering::Relaxed);
    WHEEL_DOWN.store(0, Ordering::Relaxed);
    WHEEL_REST.store(0, Ordering::Relaxed);
}

/// Keeps the window's mouse (position, buttons, wheel) for
/// `crate::menumappings`, and shows the Windows arrow while it is let go.
pub(crate) fn track_mouse(base: usize) {
    let _ = BASE.compare_exchange(0, base, Ordering::AcqRel, Ordering::Acquire);
    TRACKING.store(true, Ordering::Release);
    register_pointer();
}

/// The window's mouse is kept here ([`track_mouse`] or `LARP_MENU_CURSOR`):
/// one of the native input switches is on. Off, `gameinput::mouse` does
/// exactly what it did before this module.
pub(crate) fn tracking() -> bool {
    TRACKING.load(Ordering::Relaxed)
}

/// The title read `CURSOR_X/Y/ACCEPT` lately (only known with
/// `LARP_MENU_CURSOR`), or the mappings of `crate::menumappings` are live
/// and the title asked for a context with the cursor actions lately: a left
/// click on the let-go mouse is the cursor's, not a "capture the mouse"
/// click (`gameinput::mouse`).
pub(crate) fn wants_clicks() -> bool {
    if crate::menumappings::wants_clicks() {
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            tracing::info!(
                "menu mappings: the title asks for a cursor context: a left click goes to it, not to capturing the mouse"
            );
        }
        return true;
    }
    if !MENU_LIVE.load(Ordering::Relaxed) {
        return false;
    }
    let last = LAST_CURSOR_READ_US.load(Ordering::Relaxed);
    let fresh = last != 0 && now_us().saturating_sub(last) <= CURSOR_READ_FRESH_US;
    if fresh && !LOGGED_CLICK_KEPT.swap(true, Ordering::Relaxed) {
        tracing::info!(
            "menu cursor: the title reads the cursor: a left click goes to it, not to capturing the mouse"
        );
    }
    fresh
}

fn client_norm(hwnd: HWND, x: i32, y: i32) -> Option<[f32; 2]> {
    let mut rect = RECT::default();
    // SAFETY: a plain query on a live window.
    if unsafe { wm::GetClientRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    (w > 0 && h > 0).then(|| {
        [
            (x as f32 / w as f32).clamp(0.0, 1.0),
            (y as f32 / h as f32).clamp(0.0, 1.0),
        ]
    })
}

/// Shows the Windows arrow (the title's window class has no cursor). On
/// the window's thread only: the show count `ShowCursor` keeps belongs to
/// the thread (its input queue) that calls it.
fn show_arrow() {
    // SAFETY: plain cursor calls on the window's thread.
    unsafe {
        let mut info = wm::CURSORINFO {
            cbSize: size_of::<wm::CURSORINFO>() as u32,
            ..std::mem::zeroed()
        };
        if wm::GetCursorInfo(&mut info) != 0 && info.flags & wm::CURSOR_SHOWING == 0 {
            while wm::ShowCursor(1) < 0 {}
        }
        wm::SetCursor(wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW));
    }
}

/// The Windows cursor as this thread sees it, for the logs: whether it
/// shows, this thread's show count, the cursor's handle.
pub(crate) fn cursor_report() -> (bool, i32, usize) {
    // SAFETY: plain cursor calls; the count goes up one and back down one.
    unsafe {
        let mut info = wm::CURSORINFO {
            cbSize: size_of::<wm::CURSORINFO>() as u32,
            ..std::mem::zeroed()
        };
        let got = wm::GetCursorInfo(&mut info) != 0;
        let count = wm::ShowCursor(1) - 1;
        wm::ShowCursor(0);
        (
            got && info.flags & wm::CURSOR_SHOWING != 0,
            count,
            info.hCursor as usize,
        )
    }
}

/// The Windows cursor in `hwnd`'s client area, as a share of it (none when
/// it is outside). Any thread.
fn cursor_in_client(hwnd: HWND) -> Option<[f32; 2]> {
    let mut at = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
    let mut rect = RECT::default();
    // SAFETY: plain queries on a live window of this process.
    let ok = unsafe {
        wm::GetCursorPos(&mut at) != 0
            && windows_sys::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut at) != 0
            && wm::GetClientRect(hwnd, &mut rect) != 0
    };
    let (w, h) = (rect.right - rect.left, rect.bottom - rect.top);
    (ok && w > 0 && h > 0 && (0..w).contains(&at.x) && (0..h).contains(&at.y))
        .then(|| [at.x as f32 / w as f32, at.y as f32 / h as f32])
}

/// After `gameinput::mouse` let the mouse go or took it (the window's
/// thread): the Windows arrow is set again if the cursor is over the client
/// area and the mouse is let go (no `WM_SETCURSOR` comes until it moves).
pub(crate) fn refresh_arrow(hwnd: HWND) {
    if (MENU_LIVE.load(Ordering::Relaxed) || crate::menumappings::live())
        && !crate::modules::gameinput::mouse::mouse_captured()
        && cursor_in_client(hwnd).is_some()
    {
        show_arrow();
    }
}

/// Why the mouse is to be let go now: the `F10` menu, or a menu context of
/// the title on (`crate::contextprobe::cursor_context_listed`: on top of a
/// slot at the mapper's tick, a script menu or a UI menu input context, or
/// in the title's list of active contexts; needs `LARP_MENU_MAPPINGS`), only
/// while the mouse goes to the title's mapper or its sources are ours
/// (`LARP_MENU_CURSOR`).
///
/// Takes no lock (the present asks it).
pub(crate) fn free_reason() -> Option<&'static str> {
    if crate::settings::is_open() {
        return Some("F10 menu");
    }
    let ours = MENU_LIVE.load(Ordering::Relaxed) || crate::menumappings::live();
    if !ours {
        return None;
    }
    // Hysteresis: switching tabs/screens drops the cursor context for a few
    // frames; the mouse stays let go until it has been gone for 300 ms.
    static LAST_LISTED_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    // A menu context on top of a slot at the mapper's tick (rules (a) and
    // (b), `crate::contextprobe::tick`) or in the title's list.
    if crate::contextprobe::cursor_context_listed() == Some(true) {
        LAST_LISTED_MS.store(now_ms, Ordering::Relaxed);
        return Some(crate::contextprobe::menu_context_reason().unwrap_or("menu (cursor context)"));
    }
    let last = LAST_LISTED_MS.load(Ordering::Relaxed);
    (last != 0 && now_ms.saturating_sub(last) < 300).then_some("menu (cursor context, held 300 ms)")
}

/// Called often from the title's threads (the mapper's update) and the
/// present (the drawn arrow): when the mouse goes from "for the game" to
/// "for a menu" or back, the window's thread is asked to let it go or take
/// it back (`gameinput::mouse::request_sync`). Cursor calls stay on the
/// window's thread.
pub(crate) fn watch_state() {
    let free = free_reason().is_some();
    if WANT_FREE.swap(free, Ordering::Relaxed) != free {
        crate::modules::gameinput::mouse::request_sync();
    }
}

/// The arrow the layer draws (`larp_gpu::overlay`, `LARP_MENU_CURSOR_DRAW`):
/// where the Windows cursor is over the client area, while the mouse is let
/// go, the window has the focus and the `F10` menu or a menu of the title
/// is open (not on the world map, which draws its own cursor).
fn overlay_pointer() -> Option<[f32; 2]> {
    watch_state();
    let hwnd = TITLE_WINDOW.load(Ordering::Relaxed);
    if hwnd == 0
        || crate::modules::gameinput::mouse::mouse_captured()
        || !FOCUSED.load(Ordering::Relaxed)
    {
        return None;
    }
    let why = free_reason()?;
    if why != "F10 menu" && crate::mapmouse::is_map_open_now() {
        return None;
    }
    let at = cursor_in_client(hwnd as HWND)?;
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        tracing::info!(
            why,
            x = at[0],
            y = at[1],
            frame = larp_gpu::frame::current(),
            "menu cursor: the layer draws its arrow where the mouse is (LARP_MENU_CURSOR_DRAW)"
        );
    }
    Some(at)
}

/// Hands [`overlay_pointer`] to the overlay once, if `LARP_MENU_CURSOR_DRAW` is on.
fn register_pointer() {
    static DONE: AtomicBool = AtomicBool::new(false);
    if *DRAW_ON && !DONE.swap(true, Ordering::Relaxed) {
        larp_gpu::overlay::set_pointer_source(overlay_pointer);
        tracing::info!("menu cursor: the layer will draw an arrow over menus where the mouse is (LARP_MENU_CURSOR_DRAW=1)");
    }
}

/// The window's messages (its thread), before `gameinput::mouse` sees them
/// (the position and buttons are kept once a hook of this module is in).
/// True: handled here, not passed on (only `WM_SETCURSOR` over the client
/// area while the mouse is let go, with `LARP_MENU_CURSOR`).
pub(crate) fn on_message(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> bool {
    if !TRACKING.load(Ordering::Relaxed) {
        return false;
    }
    TITLE_WINDOW.store(hwnd as usize, Ordering::Relaxed);
    let (x, y) = (
        (lparam & 0xffff) as i16 as i32,
        ((lparam >> 16) & 0xffff) as i16 as i32,
    );
    let press = |button: u8| {
        crate::nativekbm::note_physical_button();
        BUTTONS_DOWN.fetch_or(button, Ordering::Relaxed);
        BUTTONS_PRESSED.fetch_or(button, Ordering::Relaxed);
        BUTTONS_PRESSED_MAPPINGS.fetch_or(button, Ordering::Relaxed);
    };
    let release = |button: u8| {
        crate::nativekbm::note_physical_button();
        BUTTONS_DOWN.fetch_and(!button, Ordering::Relaxed);
    };
    match message {
        wm::WM_SETCURSOR => {
            if (MENU_LIVE.load(Ordering::Relaxed) || crate::menumappings::live())
                && (lparam & 0xffff) as u32 == wm::HTCLIENT
                && !crate::modules::gameinput::mouse::mouse_captured()
            {
                show_arrow();
                return true;
            }
        }
        wm::WM_MOUSEMOVE
        | wm::WM_LBUTTONDOWN
        | wm::WM_LBUTTONUP
        | wm::WM_RBUTTONDOWN
        | wm::WM_RBUTTONUP
        | wm::WM_MBUTTONDOWN
        | wm::WM_MBUTTONUP
        | wm::WM_XBUTTONDOWN
        | wm::WM_XBUTTONUP => {
            if let Some([nx, ny]) = client_norm(hwnd, x, y) {
                CURSOR_NX.store(nx.to_bits(), Ordering::Relaxed);
                CURSOR_NY.store(ny.to_bits(), Ordering::Relaxed);
                HAVE_POSITION.store(true, Ordering::Relaxed);
            }
            FOCUSED.store(true, Ordering::Relaxed);
            match message {
                wm::WM_LBUTTONDOWN => press(BUTTON_LEFT),
                wm::WM_LBUTTONUP => release(BUTTON_LEFT),
                wm::WM_RBUTTONDOWN => press(BUTTON_RIGHT),
                wm::WM_RBUTTONUP => release(BUTTON_RIGHT),
                wm::WM_MBUTTONDOWN => press(BUTTON_MIDDLE),
                wm::WM_MBUTTONUP => release(BUTTON_MIDDLE),
                wm::WM_XBUTTONDOWN | wm::WM_XBUTTONUP => {
                    let button = match (wparam >> 16) & 0xffff {
                        1 => BUTTON_X1,
                        2 => BUTTON_X2,
                        _ => 0,
                    };
                    if button != 0 {
                        if message == wm::WM_XBUTTONDOWN {
                            press(button);
                        } else {
                            release(button);
                        }
                    }
                }
                _ => {}
            }
        }
        wm::WM_MOUSEWHEEL => {
            // `lparam` is in screen coordinates here: the position is not taken.
            let delta = i32::from(((wparam >> 16) & 0xffff) as u16 as i16);
            let total = WHEEL_REST.fetch_add(delta, Ordering::Relaxed) + delta;
            let notches = total / WHEEL_NOTCH;
            if notches != 0 {
                WHEEL_REST.fetch_sub(notches * WHEEL_NOTCH, Ordering::Relaxed);
                let counter = if notches > 0 { &WHEEL_UP } else { &WHEEL_DOWN };
                counter.fetch_add(notches.unsigned_abs().min(8), Ordering::Relaxed);
            }
        }
        wm::WM_SETFOCUS => FOCUSED.store(true, Ordering::Relaxed),
        wm::WM_KILLFOCUS => lost_focus(),
        wm::WM_ACTIVATE => {
            if wparam & 0xffff == 0 {
                lost_focus();
            } else {
                FOCUSED.store(true, Ordering::Relaxed);
            }
        }
        _ => {}
    }
    false
}

/// No button-up messages are coming.
fn lost_focus() {
    FOCUSED.store(false, Ordering::Relaxed);
    BUTTONS_DOWN.store(0, Ordering::Relaxed);
    BUTTONS_PRESSED.store(0, Ordering::Relaxed);
    BUTTONS_PRESSED_MAPPINGS.store(0, Ordering::Relaxed);
    clear_notches();
}

// ---------------------------------------------------------------------------
// Install.
// ---------------------------------------------------------------------------

/// Places the hooks asked for (`LARP_CURSOR_PROBE=1`, `LARP_MENU_CURSOR=1`)
/// when the image is build 1.0.2.1.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet. The bytes
/// of every hooked function (and the replaced one's jump tables) are
/// compared with build 1.0.2.1's first, so another build gets no hook.
pub unsafe fn install(base: usize) {
    let (probe, menu) = (*PROBE_ON, *MENU_ON);
    if !probe && !menu {
        return;
    }
    let size = image_size(base);
    if [CURSOR_SCALE_X, CURSOR_SCALE_Y, KEY_BUFFER_HALF]
        .iter()
        .any(|&rva| rva + 4 > size)
        || !bytes_match(base, SOURCE_VALUE, &SOURCE_VALUE_PROLOGUE)
        || !bytes_match(base, SOURCE_VALUE_TAIL, &SOURCE_VALUE_TAIL_BYTES)
    {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + SOURCE_VALUE),
            "cursor: not build 1.0.2.1's input source function: no cursor probe, no menu cursor"
        );
        return;
    }
    BASE.store(base, Ordering::Release);
    TRACKING.store(true, Ordering::Release);
    register_pointer();

    if menu {
        let same = bytes_match(base, MOUSE_VALUE, &MOUSE_VALUE_CODE)
            && table_matches(base, MOUSE_TABLE, &MOUSE_TABLE_OFFSETS)
            && table_matches(base, CURSOR_TABLE, &CURSOR_TABLE_OFFSETS);
        if !same {
            tracing::warn!(
                at = format_args!("{:#x}", PREFERRED + MOUSE_VALUE),
                "menu cursor: the mouse source routine is not build 1.0.2.1's: not replaced"
            );
        } else {
            // SAFETY: the caller's promise; the routine's whole code and tables
            // matched, and `mouse_source_value` does what it did for every id.
            match unsafe {
                larp_loader::replace(
                    base + MOUSE_VALUE,
                    &MOUSE_VALUE_ENTRY,
                    mouse_source_value as *const () as usize,
                )
            } {
                Ok(()) => {
                    MENU_LIVE.store(true, Ordering::Release);
                    tracing::info!(
                        at = format_args!("{:#x}", PREFERRED + MOUSE_VALUE),
                        "menu cursor: mouse/cursor sources replaced (CURSOR_X/Y = Windows cursor over the client area, \
                         CURSOR_ACCEPT/MOUSE_LEFT = left button, MOUSE_RIGHT = right button, CURSOR_VALID = 1) \
                         while the mouse is let go; the title's constants otherwise"
                    );
                }
                Err(e) => {
                    tracing::warn!(error = %e, "menu cursor: the mouse source routine was not replaced")
                }
            }
        }
    }

    if probe {
        // SAFETY: the caller's promise; the prologue is whole instructions
        // without branches or RIP-relative operands, and no branch of the
        // function lands inside it.
        match unsafe {
            larp_loader::detour(
                base + SOURCE_VALUE,
                &SOURCE_VALUE_PROLOGUE,
                &[],
                probe_source_value as *const () as usize,
                &ORIGINAL_SOURCE_VALUE,
            )
        } {
            Ok(()) => {
                let (sx, sy) = scale();
                tracing::info!(
                    at = format_args!("{:#x}", PREFERRED + SOURCE_VALUE),
                    scale_x = sx,
                    scale_y = sy,
                    "cursor probe: counting the input mapper's source reads (keys < 0x1000, MOUSE_* 0x1000.., CURSOR_* 0x2000..)"
                );
            }
            Err(e) => tracing::warn!(error = %e, "cursor probe: hook not placed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_edges_follow_the_key_path() {
        assert_eq!(
            button_value(BUTTON_LEFT, 0, BUTTON_LEFT),
            (1.0, JUST_PRESSED)
        );
        assert_eq!(
            button_value(BUTTON_LEFT, BUTTON_LEFT, BUTTON_LEFT),
            (1.0, 0)
        );
        assert_eq!(
            button_value(0, BUTTON_LEFT, BUTTON_LEFT),
            (0.0, JUST_RELEASED)
        );
        assert_eq!(button_value(BUTTON_RIGHT, 0, BUTTON_LEFT), (0.0, 0));
    }

    #[test]
    fn sources_get_their_own_counter() {
        assert_eq!(slot(0x41), 0x41);
        assert_eq!(slot(MOUSE_LEFT), MOUSE_SLOT);
        assert_eq!(slot(MOUSE_LAST), MOUSE_SLOT + 11);
        assert_eq!(slot(CURSOR_VALID), CURSOR_SLOT + 3);
        assert_eq!(slot(0x3000), OTHER_SLOT);
        assert_eq!(source_name(CURSOR_ACCEPT), Some("CURSOR_ACCEPT"));
    }

    #[test]
    fn the_title_routine_is_reproduced() {
        let mut flags: u32 = 0xff;
        // SAFETY: our own flags word.
        unsafe {
            assert_eq!(title_mouse_value(MOUSE_LEFT, &mut flags), 0.0);
            assert_eq!(flags, 0xf3);
            assert!(title_mouse_value(MOUSE_WHEEL_DOWN, &mut flags).is_sign_negative());
            assert_eq!(title_mouse_value(CURSOR_VALID, &mut flags), 1.0);
            assert_eq!(title_mouse_value(0x2004, std::ptr::null_mut()), 0.0);
        }
    }
}
