//! The engine's own keyboard+mouse device, attached to the input mapper
//! (build 1.0.2.1, RVAs
//! from the preferred base `0x140000000`). Off by default:
//! `LARP_NATIVE_KBM=1`. Also the per-frame "tick" in the mapper's update.
//!
//! Read from the 1.0.2.1 binary for this module:
//! - The device (static object `0x9ab1bc0`, vtable `0x65f2100`, made on first
//!   use by `0x1e04520` and put in the device list `0x9ab14c8` by
//!   `0x5c18600`) is updated every frame: `0xa1c260` (under the input lock
//!   `0x7451410`, from `0x22347d0`/`0x21d0c40`) polls the keyboards
//!   (`0x43a1c30`: the GameInput keyboards of the list `[0x9ab1b90]`, their
//!   keys into a 256-byte table, double buffered at `0x9ab17e8`, half
//!   `[0x9ab1ae8]`) and calls the device's update, vtable slot 2 =
//!   `0x5457890(device, 0)`. That update sends `0x43a1890(device, key,
//!   down)` for each of the keys 0..0xfe whose two halves differ, then
//!   `0xa75a50(device, &stored, param, &3, value)` (sent only when the value
//!   changed) for `CURSOR_X/Y` (`0 * [0xa9e8890]`, `0 * [0xa9e8894]`),
//!   `MOUSE_X/Y` (`0x100a/0x100b`, 0), `MOUSE_WHEEL_UP` (0) and
//!   `MOUSE_WHEEL_DOWN` (-0.0): the console build's mouse is constants,
//!   written into the update itself (it does not call `0x5239a60`, which is
//!   only reached from the value function `0x52399b0`). No mouse button is
//!   ever sent by the update.
//! - Both senders build `{param << 8 | device index, flags, 0, value}`
//!   (`0x54579f0` = the device's place in the list; flags 3, |4 pressed, |8
//!   released) and call every listener node `{context, function, next, prev,
//!   owner}` of the device's list (`device + 8`, count `+ 0x18`).
//! - `0x41c9310(device index)` (the call `0x2232bb0` makes for the user's
//!   pad, under the input lock and `0xab77b38`) takes the mapper lock
//!   `0xab77b98`, returns if the device is already in one of the mapper's 8
//!   slots (`0xab7a0c0 + i * 0x30`, device byte `+0x28`, 0xff = free),
//!   else fills the first free slot: device byte, listener function
//!   `0x41c94d0` (through `0x5f04d60`), context = the mapper `0xab77b90`,
//!   and `0x5bd9c70(device, slot)` links the node into the device's list
//!   and sends one snapshot (vtable `+0x40` lists the keys down, `+0x48` =
//!   `0x52399b0` gives each value). Nothing is detached: `0x2232bb0` only
//!   detaches the pad it attached itself (`0x41c9760`). The mapper uses
//!   every attached device byte (`0x74a3b0`, `0x1913ee0` copy all 8): a 2nd
//!   device beside the pad is the engine's own layout.
//! - `0x41c94d0` queues the event (count u16 at `mapper + 0x26b8`) unless
//!   its source type (`param & 0xf000`) is in a per-frame set at `mapper +
//!   0x26c0` (cleared by `0x41cb9e0`); the queue is applied in the mapper's
//!   update `0x41cb8e0` (only caller `0x2232ff0`, under the input lock).
//! - The last input used, `{param << 8 | device}`, is `[0x9ab14c0]`, copied
//!   each frame to `[0xab7b114]` (`0x2232ff0`); `0x85ea30` follows its
//!   device byte ("controller" event `0xcebcfd68` when it changes) and
//!   `0x85ece0` names a keyboard+mouse device `0x3573ba69`
//!   ("mouse_and_keyboard"). So keys from this device can switch the
//!   title's "device in use" (the console build has pad icons only):
//!   logged, and `LARP_NATIVE_KBM_AS_PAD=1` stamps our events with the
//!   pad's device index instead.
//!
//! What this module does:
//! 1. A detour on the mapper's update `0x41cb8e0` (the "tick"; it runs under
//!    the input lock that the device updates and the title's own attach run
//!    under). Once the user's pad is in the mapper's slot 0, it calls
//!    `0x41c9310` with the keyboard+mouse device's index (the title's path,
//!    as for the pad), finds the slot it got and puts a counting function of
//!    ours in that node (it forwards every event to `0x41c94d0` unchanged).
//!    The pad's node gets a counting function too (logs only), so the
//!    summary says whether a key reached the mapper by both paths (the
//!    device's `KEY_*` and the virtual pad's `PAD_*` of the control the key
//!    is bound to in `controls.ini`). With `LARP_NATIVE_KEYMAP=1`
//!    (`crate::keymap`, N3 + N5) the keys act by action in the mapper and the
//!    virtual pad's binds are off: Esc is sent as the pause's key 0xE8 while
//!    no menu context is on, keys without a binding are counted, and the
//!    summary must show `both_paths=0`.
//! 2. A detour on the device's update `0x5457890`: counts the calls; with
//!    `LARP_NATIVE_KBM_MOUSE=1` it does the update itself: the same key loop
//!    (`0x43a1890` per changed key), then the real mouse through the title's
//!    senders: `CURSOR_X/Y` (share of the client area, the units
//!    `crate::menumappings` sends), `MOUSE_X/Y` (raw counts times `1 /
//!    width`, `1 / height`: units [I]), `MOUSE_LEFT..EXTRABTN2` and the wheel
//!    as presses. `crate::menumappings` then sends no mouse events of its own
//!    (no duplicate). Without it the device sends no mouse at all (its
//!    constants do not change), so the menu mappings' mouse stays.
//!
//! Hook patterns as `crate::menumappings` (the code bytes of build 1.0.2.1
//! are compared before anything is written or called; another build gets no
//! hook and a warning), whose mouse handling is ported from Darner (GPL-3.0,
//! TrustNo1, git.gtahub.st/trustno1/Darner, release v2026.12.04.01); this
//! module is under the same licence.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Instant;

use crate::inputnames::param_label;
use crate::menucursor;

const PREFERRED: usize = 0x1_4000_0000;

/// The mapper's update (no arguments), detoured: the tick.
const TICK: usize = 0x041c_b8e0;
/// `push rsi; sub rsp, 0x20` (the next instruction is RIP-relative).
const TICK_PROLOGUE: [u8; 5] = [0x56, 0x48, 0x83, 0xec, 0x20];
const TICK_CODE: [u8; 0x20] = [
    0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x0d, 0xac, 0xc2, 0x9a, 0x06, 0xe8, 0x4f, 0x92, 0xe3,
    0xfb, 0xe8, 0x7a, 0x99, 0x23, 0xfd, 0xe8, 0xe5, 0x85, 0x74, 0xfd, 0xe8, 0x30, 0xfa, 0xff, 0xff,
];
/// The title's lock and unlock (`rcx` = the lock; recursive).
const LOCK: usize = 0x0000_4b40;
const LOCK_CODE: [u8; 0x10] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x8b, 0x69, 0x1c, 0x48,
];
const UNLOCK: usize = 0x04d9_dab0;
const UNLOCK_CODE: [u8; 0x10] = [
    0x48, 0x8b, 0x01, 0xff, 0x49, 0x10, 0x75, 0x2a, 0x49, 0xb8, 0x00, 0x00, 0x00, 0x00, 0xff, 0xff,
];
/// The mapper's lock (what `0x41c9310`, `0x19cfa60` and `0x41cb8e0` take).
pub(crate) const MAPPER_LOCK: usize = 0x0ab7_7b98;

/// Attaches a device to the mapper (`cl` = device index).
const ATTACH: usize = 0x041c_9310;
const ATTACH_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x80, 0xf9, 0x1f, 0x0f, 0x87, 0xa3, 0x01, 0x00, 0x00,
    0x0f, 0xb6, 0xc1, 0x48, 0x8d, 0x15, 0x9e, 0x81, 0x8e, 0x05, 0x89, 0xcb, 0x48, 0x83, 0x3c, 0xc2,
];
/// A device's place in the device list (`rcx` = device; 0xff = none).
const DEVICE_INDEX: usize = 0x0545_79f0;
const DEVICE_INDEX_CODE: [u8; 0x10] = [
    0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x89, 0xce, 0x48, 0x8d, 0x0d, 0xc9, 0x9b, 0x65, 0x04, 0xe8,
];
/// The mapper's listener (`rcx` = mapper, `rdx` = event), the mapper, its queue's count.
const QUEUE_EVENT: usize = 0x041c_94d0;
const QUEUE_EVENT_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x71, 0x08, 0x48, 0x89, 0xcb, 0x48, 0x89,
    0xd7, 0x48, 0x89, 0xf1, 0xe8, 0x57, 0xb6, 0xe3, 0xfb, 0x8b, 0x83, 0xc0, 0x26, 0x00, 0x00, 0x85,
];
const MAPPER: usize = 0x0ab7_7b90;
const QUEUE_COUNT: usize = MAPPER + 0x26b8;
/// The mapper's 8 device slots (listener nodes).
const SLOTS: usize = 0x0ab7_a0c0;
const SLOT_SIZE: usize = 0x30;
const SLOT_DEVICE: usize = 0x28;
/// The device list (32 pointers) and the keyboard+mouse device.
const DEVICES: usize = 0x09ab_14c8;
const KBM_DEVICE: usize = 0x09ab_1bc0;
const KBM_VTABLE: usize = 0x065f_2100;

/// The device's update (`rcx` = device, `rdx` = 0), detoured.
const KBM_UPDATE: usize = 0x0545_7890;
/// `push rsi; push rdi; push rbx; sub rsp, 0x40`.
const KBM_UPDATE_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40];
const KBM_UPDATE_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40, 0xc5, 0xf8, 0x29, 0x74, 0x24, 0x30, 0x48, 0x89, 0xcf,
    0x31, 0xf6, 0x48, 0x8d, 0x1d, 0x3f, 0x9f, 0x65, 0x04, 0x0f, 0x1f, 0x80, 0x00, 0x00, 0x00, 0x00,
];
/// Its two senders: a key or button (`rcx` = device, `edx` = param, `r8b` =
/// down) and a value (`rcx` = device, `rdx` = stored value, `r8d` = param,
/// `r9` = flags, 5th = value).
const KEY_EVENT: usize = 0x043a_1890;
/// 15 bytes: the 16th (`0x65`) starts a `gs:[0x58]` TLS read the loader rewrites at load time.
const KEY_EVENT_CODE: [u8; 0xf] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x60, 0x89, 0xd7, 0x8b, 0x05, 0x8d, 0x72, 0xa6, 0x02,
];
const VALUE_EVENT: usize = 0x00a7_5a50;
const VALUE_EVENT_CODE: [u8; 0x10] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x70, 0xc5, 0xf8, 0x29, 0x74, 0x24, 0x60, 0xc5, 0xfa, 0x10,
];
/// The keyboards connected (takes the keyboard lock `0x9ab1b68`).
const KEYBOARD_COUNT: usize = 0x043a_16f0;
const KEYBOARD_COUNT_CODE: [u8; 0x10] = [
    0x56, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x0d, 0x6c, 0x04, 0x71, 0x05, 0xe8, 0x3f, 0x34, 0xc6,
];
/// The key table (two halves of 0x100) and the half in use.
const KEY_TABLE: usize = 0x09ab_17e8;
const KEY_HALF: usize = 0x09ab_1ae8;
/// The cursor's scale (`1 / width`, `1 / height`).
const CURSOR_SCALE_X: usize = 0x0a9e_8890;
const CURSOR_SCALE_Y: usize = 0x0a9e_8894;
/// The last input used (`{param << 8 | device}`) and its copy of this frame.
const LAST_INPUT: usize = 0x09ab_14c0;
const LAST_INPUT_FRAME: usize = 0x0ab7_b114;

/// The device's stored values (`device + ...`), as the title's update uses them.
const STORED_CURSOR_X: usize = 0x28;
const STORED_CURSOR_Y: usize = 0x2c;
const STORED_MOUSE_X: usize = 0x30;
const STORED_MOUSE_Y: usize = 0x34;

const MOUSE_LEFT: u32 = 0x1000;
const MOUSE_WHEEL_UP: u32 = 0x1008;
const MOUSE_WHEEL_DOWN: u32 = 0x1009;
const MOUSE_X: u32 = 0x100a;
const MOUSE_Y: u32 = 0x100b;
const CURSOR_X: u32 = 0x2000;
const CURSOR_Y: u32 = 0x2001;
const PAD_FIRST: u32 = 0x3000;
const PAD_COUNT: u32 = 0x14;

const SUMMARY_EVERY_US: u64 = 5_000_000;
/// Key events logged one by one at first.
const FIRST_KEY_LINES: u64 = 12;
/// Lines for "both paths" at most.
const DUAL_LINES: u64 = 12;
/// A key press and a pad event this close are the same press by both paths.
const DUAL_WINDOW_US: u64 = 100_000;

/// `LARP_NATIVE_KBM=1` (`crate::input_gates`).
static NATIVE_ON: LazyLock<bool> = LazyLock::new(|| crate::input_gates::gates().kbm);
/// `LARP_NATIVE_KBM_MOUSE=1`, with `LARP_NATIVE_KBM=1`; unset, on with
/// `LARP_NATIVE_KEYMAP=1` (the mouse buttons and the wheel are sources of
/// the actions, as the keys: `crate::keymap`) (`crate::input_gates`).
static MOUSE_ON: LazyLock<bool> = LazyLock::new(|| crate::input_gates::gates().kbm_mouse);
static AS_PAD: LazyLock<bool> = LazyLock::new(|| {
    *NATIVE_ON && std::env::var("LARP_NATIVE_KBM_AS_PAD").is_ok_and(|v| v.trim() == "1")
});

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_TICK: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_UPDATE: AtomicUsize = AtomicUsize::new(0);
static TICK_IN: AtomicBool = AtomicBool::new(false);
/// The device is attached and our counting function is in its node.
static ATTACHED: AtomicBool = AtomicBool::new(false);
/// The device's update is ours (`LARP_NATIVE_KBM_MOUSE`).
static UPDATE_OURS: AtomicBool = AtomicBool::new(false);
static KBM_INDEX: AtomicU32 = AtomicU32::new(0xff);
static KBM_SLOT: AtomicU32 = AtomicU32::new(0xff);

fn now_us() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_micros() as u64
}

fn base() -> usize {
    BASE.load(Ordering::Acquire)
}

fn read_u8(rva: usize) -> u8 {
    // SAFETY: an RVA inside the mapped image (checked against its size at install).
    unsafe { ((base() + rva) as *const u8).read() }
}

fn read_u32(rva: usize) -> u32 {
    // SAFETY: as above.
    unsafe { ((base() + rva) as *const u32).read_unaligned() }
}

fn read_f32(rva: usize) -> f32 {
    f32::from_bits(read_u32(rva))
}

/// `LARP_NATIVE_KBM=1` was asked for.
pub fn requested() -> bool {
    *NATIVE_ON
}

/// `LARP_NATIVE_KBM_MOUSE=1` (with `LARP_NATIVE_KBM=1`) was asked for.
pub(crate) fn mouse_requested() -> bool {
    *MOUSE_ON
}

/// The title's "device in use" (the device byte of the last input,
/// `[0xab7b114]`, what `0x85ea30` follows) is the engine's keyboard+mouse
/// device attached by this module (`crate::mousesens`: the settings rows'
/// condition 5).
pub(crate) fn keyboard_mouse_in_use() -> bool {
    if !ATTACHED.load(Ordering::Relaxed) || base() == 0 {
        return false;
    }
    let kbm = KBM_INDEX.load(Ordering::Relaxed);
    kbm != 0xff && read_u32(LAST_INPUT_FRAME) & 0xff == kbm
}

/// The mapper's updates so far (the tick's count).
static MAPPER_UPDATES: AtomicU64 = AtomicU64::new(0);

/// How many times the mapper's update ran (`crate::mouselook` takes one
/// update's mouse once per camera node).
pub(crate) fn mapper_updates() -> u64 {
    MAPPER_UPDATES.load(Ordering::Relaxed)
}

/// The device delivers the mouse to the mapper itself
/// (`LARP_NATIVE_KBM_MOUSE`, attached): `crate::menumappings` sends none.
pub(crate) fn delivers_mouse() -> bool {
    UPDATE_OURS.load(Ordering::Relaxed) && ATTACHED.load(Ordering::Relaxed)
}

/// The keyboard+mouse device is in one of the mapper's slots (its keys
/// reach the mapper: `crate::keymap`).
pub(crate) fn keyboard_attached() -> bool {
    ATTACHED.load(Ordering::Relaxed)
}

/// Raw mouse motion (`WM_INPUT`, while the mouse is captured) for
/// `MOUSE_X/Y` (`LARP_NATIVE_KBM_MOUSE` only).
static MOTION_X: AtomicI32 = AtomicI32::new(0);
static MOTION_Y: AtomicI32 = AtomicI32::new(0);

// ---------------------------------------------------------------------------
// Physical keys, from the window's own input (Raw Input / WM_KEY*), against
// the title's key table.
// ---------------------------------------------------------------------------
//
// The title's console UI writes keys of its own into its keyboard device's
// table: with the pad in use it turns Start into Escape and the left stick
// into the arrow keys (the help/frontend code wants keyboard navigation).
// Our device update reads that table and forwards every change to the
// mapper, so a stick up became `KEY_UP` — the keyboard binding of
// `INPUT_PHONE` — and opened the phone. A key the player pressed comes
// through the window's input (Raw Input `WM_INPUT` or `WM_KEY*`) and is seen
// here before the title's own WndProc; a key the title made itself is not,
// and must not reach the mapper.

/// Keys the window's input says are down now, and when each was last down.
static RAW_DOWN: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];
/// Keys the window's `WM_KEY*` messages reported as down. A posted message
/// never reaches `GetAsyncKeyState`, so with `LARP_POSTED_KEYS=1` the HLE
/// keyboard's held keys also come from here (`modules::gameinput`).
static WINDOW_DOWN: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];
static RAW_SEEN_US: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];
/// When the low-level hook last saw each key from real hardware.
static LL_SEEN_US: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];
/// When Raw Input last reported each key (not injected).
static RAW_INPUT_US: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];
/// When the low-level hook saw each key come from an injection
/// (`SendInput`/`keybd_event`, `LLKHF_INJECTED`): such a key is the title's
/// or another program's, never the player's.
static INJECTED_US: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];
/// Whether the window's input has been seen at all: until it has, every key
/// is forwarded (no filter can tell).
static RAW_LIVE: AtomicBool = AtomicBool::new(false);
/// The low-level keyboard hook is in (`SetWindowsHookExW(WH_KEYBOARD_LL)`).
static LL_ACTIVE: AtomicBool = AtomicBool::new(false);
/// Keys the title made itself and were not forwarded.
static SYNTHETIC_SKIPPED: AtomicU64 = AtomicU64::new(0);
/// `WM_KEY*` messages with no scan code (a `PostMessage`, not a key).
static POSTED_REJECTED: AtomicU64 = AtomicU64::new(0);
/// Injected keys the low-level hook named.
static INJECTED_REJECTED: AtomicU64 = AtomicU64::new(0);
/// Keys whose press reached the mapper (so a release can follow it).
static FORWARDED_KEYS: [AtomicBool; 256] = [const { AtomicBool::new(false) }; 256];
/// How long a key stays "the player's" after its last down event (Raw Input
/// and the table change are on different threads; the window's message is
/// handled first, but a slow thread must not lose a real key).
const RAW_HOLD_US: u64 = 250_000;

/// The window's input is live (any raw input or key message): from now on a
/// key the window never saw is the title's own.
pub(crate) fn note_raw_seen() {
    RAW_LIVE.store(true, Ordering::Relaxed);
}

/// The window's input saw `vk` go down (`down`) or up.
pub(crate) fn note_raw_key(vk: u32, down: bool) {
    let vk = (vk & 0xff) as usize;
    if vk == 0 || vk == 0xff {
        return;
    }
    RAW_LIVE.store(true, Ordering::Relaxed);
    if down {
        RAW_DOWN[vk].store(true, Ordering::Relaxed);
        RAW_SEEN_US[vk].store(now_us().max(1), Ordering::Relaxed);
    } else {
        RAW_DOWN[vk].store(false, Ordering::Relaxed);
    }
}

/// Whether `vk` was pressed by the player: `None` until the window's input
/// has been seen (then it must be forwarded).
pub(crate) fn key_is_physical(vk: u32) -> Option<bool> {
    if !RAW_LIVE.load(Ordering::Relaxed) || vk > 0xff {
        return None;
    }
    let vk = vk as usize;
    let seen = RAW_SEEN_US[vk].load(Ordering::Relaxed);
    Some(RAW_DOWN[vk].load(Ordering::Relaxed) || (seen != 0 && now_us().saturating_sub(seen) <= RAW_HOLD_US))
}

/// Whether the low-level hook saw `vk` come from an injection just now (the
/// title's UI, another program's `SendInput`): not the player's key.
pub(crate) fn key_was_injected(vk: u32) -> bool {
    if vk > 0xff {
        return false;
    }
    let at = INJECTED_US[vk as usize].load(Ordering::Relaxed);
    at != 0 && now_us().saturating_sub(at) <= 100_000
}

/// Whether a `WM_KEY*` message looks posted rather than a key: no scan code
/// (`lParam` 0/1 or bits 16-23 zero). A real key's message carries the
/// keyboard's scan code there.
fn key_message_is_posted(lparam: isize) -> bool {
    lparam == 0 || lparam == 1 || ((lparam as usize >> 16) & 0xff) == 0
}

/// `LARP_POSTED_KEYS=1`: trust the scan code of a `WM_KEY*` message even when
/// the low-level hook and Raw Input did not see the key. Development only: the
/// hands-off measurement harness (`run-measure.ps1`) gets the game past its
/// screens by posting Enter to the game's own window, and a `PostMessage`
/// never reaches the hook. Read once; unset for normal play.
fn posted_keys_trusted() -> bool {
    static TRUST: OnceLock<bool> = OnceLock::new();
    *TRUST.get_or_init(|| matches!(std::env::var("LARP_POSTED_KEYS").as_deref(), Ok("1")))
}

/// `LARP_POSTED_KEYS=1`: whether a key the window's `WM_KEY*` messages
/// reported is down now. The HLE keyboard's source is `GetAsyncKeyState`,
/// which a `PostMessage` never changes, so the measurement harness's posted
/// Enter has to be added from here (`modules::gameinput`).
pub(crate) fn posted_key_down(vk: u32) -> bool {
    vk <= 0xff && posted_keys_trusted() && WINDOW_DOWN[vk as usize].load(Ordering::Relaxed)
}

/// Whether a `WM_KEY*` message is a real key's: it carries the scan code and
/// the low-level hook or Raw Input saw the same key from hardware just now.
/// A `PostMessage` from the title's UI has neither a scan code nor a hardware
/// report, even when it fills a plausible `lParam`.
fn key_message_is_hardware(vk: u32, lparam: isize) -> bool {
    key_message_is_hardware_with(
        posted_keys_trusted(),
        LL_ACTIVE.load(Ordering::Relaxed),
        vk,
        lparam,
    )
}

/// The decision itself, with the development switch and the hook's state given
/// (what the unit test drives).
fn key_message_is_hardware_with(
    trust_posted: bool,
    hook_active: bool,
    vk: u32,
    lparam: isize,
) -> bool {
    if key_message_is_posted(lparam) {
        return false;
    }
    if trust_posted {
        // Development switch: the message carries the scan code, and the
        // harness's `PostMessage` never reaches the hook.
        return true;
    }
    if !hook_active {
        // No hook to ask: the scan code is the best there is.
        return true;
    }
    let recent = |at: &AtomicU64| {
        let t = at.load(Ordering::Relaxed);
        t != 0 && now_us().saturating_sub(t) <= 200_000
    };
    let vk = (vk & 0xff) as usize;
    recent(&LL_SEEN_US[vk]) || recent(&RAW_INPUT_US[vk])
}

/// A key the window's message reported: marked physical only when the message
/// is a real key's and the low-level hook did not name it injected. `true`
/// when it was the player's (a real key or its release).
pub(crate) fn note_window_key(vk: u32, down: bool, lparam: isize) -> bool {
    if !key_message_is_hardware(vk, lparam) {
        let seen = POSTED_REJECTED.fetch_add(1, Ordering::Relaxed) + 1;
        if seen <= 8 {
            tracing::info!(
                key = %param_label(vk),
                lparam = format_args!("{lparam:#x}"),
                "native kbm: a WM_KEY message with no hardware behind it (posted by the title's UI, not a key): not the player's"
            );
        }
        return false;
    }
    if key_was_injected(vk) {
        INJECTED_REJECTED.fetch_add(1, Ordering::Relaxed);
        return false;
    }
    let vk8 = (vk & 0xff) as usize;
    if vk8 != 0 && vk8 != 0xff {
        WINDOW_DOWN[vk8].store(down, Ordering::Relaxed);
    }
    note_raw_key(vk, down);
    true
}

/// Raw Input saw `vk` from hardware: a `WM_KEY*` message for it may follow.
pub(crate) fn note_raw_input_key(vk: u32, down: bool) {
    if vk <= 0xff {
        RAW_INPUT_US[vk as usize].store(now_us().max(1), Ordering::Relaxed);
    }
    note_raw_key(vk, down);
}

/// The low-level keyboard hook: hardware keys are the player's; injected
/// ones (`LLKHF_INJECTED`, the title's or another program's `SendInput`) are
/// only marked so the window's raw report of them is refused too.
#[cfg(windows)]
unsafe extern "system" fn keyboard_hook(code: i32, wparam: usize, lparam: isize) -> isize {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, KBDLLHOOKSTRUCT, WM_KEYDOWN, WM_SYSKEYDOWN,
    };
    if code >= 0 && lparam != 0 {
        // SAFETY: `code >= 0` promises the hook structure at `lparam`.
        let key = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let injected = key.flags & 0x10 != 0 || key.flags & 0x02 != 0;
        let down = wparam as u32 == WM_KEYDOWN || wparam as u32 == WM_SYSKEYDOWN;
        let vk = key.vkCode & 0xff;
        if injected {
            INJECTED_US[vk as usize].store(now_us().max(1), Ordering::Relaxed);
            INJECTED_REJECTED.fetch_add(1, Ordering::Relaxed);
        } else {
            LL_SEEN_US[vk as usize].store(now_us().max(1), Ordering::Relaxed);
            note_raw_key(vk, down);
        }
    }
    // SAFETY: the next hook in the chain; a null hook is the system's own.
    unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
}

/// Installs the low-level keyboard hook once, on the window's thread (which
/// has the message loop the hook calls back on). Called when the mouse's raw
/// input is registered.
#[cfg(windows)]
pub(crate) fn install_key_hook() {
    use std::sync::Once;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowsHookExW, WH_KEYBOARD_LL};
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        // SAFETY: null asks for the process's module; a plain Win32 call.
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        // SAFETY: our callback lives for the process; thread 0 = every thread
        // of this desktop, called back on this thread's message loop.
        let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), module, 0) };
        if hook.is_null() {
            tracing::warn!(
                error = %std::io::Error::last_os_error(),
                "native kbm: the low-level keyboard hook was not installed: an injected key can pass for the keyboard's"
            );
        } else {
            LL_ACTIVE.store(true, Ordering::Release);
            tracing::info!(
                "native kbm: low-level keyboard hook in: injected keys (SendInput/keybd_event) are not the player's"
            );
        }
    });
}

#[cfg(not(windows))]
pub(crate) fn install_key_hook() {}

/// Whether a key-table change is forwarded to the mapper: a press the
/// window's input never saw is the title's own key (its UI turns the pad into
/// keys: Start -> Escape, the stick -> the arrows, the cutscene's skip keys),
/// and a release is forwarded only when the press was (so the mapper never
/// gets a lone key-up). The phone's `KEY_UP` from the left stick is one of
/// them.
fn forward_key_decision(pressed: bool, physical: Option<bool>, was_forwarded: bool) -> bool {
    if pressed { physical != Some(false) } else { was_forwarded }
}

fn forward_key(key: usize, pressed: bool, forwarded: &[AtomicBool; 256]) -> bool {
    forward_key_decision(pressed, key_is_physical(key as u32), forwarded[key].load(Ordering::Relaxed))
}

/// `gameinput::mouse` hands every raw mouse motion here.
pub(crate) fn add_motion(dx: i32, dy: i32) {
    if *MOUSE_ON {
        MOTION_X.fetch_add(dx, Ordering::Relaxed);
        MOTION_Y.fetch_add(dy, Ordering::Relaxed);
        DELIVERY.raw_in.fetch_add(u64::from(dx.unsigned_abs() + dy.unsigned_abs()), Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// Exactly once: each physical key and button against what reached the mapper.
// ---------------------------------------------------------------------------
//
// A physical key is a change of the title's key table between its two
// halves (the device's update sends one event per change, `0x5457890`'s loop
// or ours); what reached the mapper is the device's `KEY_*` events our
// listener forwarded and the mapper queued (`forward`). Per key, more events
// than changes are duplicates, fewer are lost. The legacy path is the virtual
// pad pressing a bound pad source within 100 ms of the key (`dual`). The
// releases of a focus loss or the exit are counted apart (`injected`).

struct Delivery {
    physical: [AtomicU32; 256],
    mapper: [AtomicU32; 256],
    injected: AtomicU64,
    buttons_physical: AtomicU64,
    buttons_mapper: AtomicU64,
    raw_in: AtomicU64,
    raw_out: AtomicU64,
    /// Raw counts a focus loss or the exit threw away (not delivered).
    raw_released: AtomicU64,
}
static DELIVERY: Delivery = Delivery {
    physical: [const { AtomicU32::new(0) }; 256],
    mapper: [const { AtomicU32::new(0) }; 256],
    injected: AtomicU64::new(0),
    buttons_physical: AtomicU64::new(0),
    buttons_mapper: AtomicU64::new(0),
    raw_in: AtomicU64::new(0),
    raw_out: AtomicU64::new(0),
    raw_released: AtomicU64::new(0),
};
/// The raw counts not yet sent when the last window closed.
static RAW_PENDING: AtomicU64 = AtomicU64::new(0);

/// What a window's raw counts leave unexplained: `raw_in` is what came in,
/// `raw_out` what was sent, `released` what a release threw away, and the
/// counts still waiting at the window's start and end (0 = balanced).
fn raw_residual(raw_in: u64, raw_out: u64, released: u64, pending_before: u64, pending_after: u64) -> i128 {
    i128::from(raw_in) + i128::from(pending_before) - i128::from(raw_out) - i128::from(released) - i128::from(pending_after)
}

/// The raw counts waiting to be sent now.
fn raw_pending() -> u64 {
    u64::from(MOTION_X.load(Ordering::Relaxed).unsigned_abs() + MOTION_Y.load(Ordering::Relaxed).unsigned_abs())
}
/// The device's update is sending our releases (not physical input).
static INJECTING: AtomicBool = AtomicBool::new(false);
/// The keys the mapper has down from this device (by virtual key), as the
/// events forwarded left them.
static HELD: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];

/// A mouse button went down or up in the window (`crate::menucursor`).
pub(crate) fn note_physical_button() {
    DELIVERY.buttons_physical.fetch_add(1, Ordering::Relaxed);
}

/// Counts the key table's changes the device's update is about to send.
fn count_physical_keys() {
    let table = base() + KEY_TABLE;
    for key in 0..0xffusize {
        // SAFETY: the 0x200-byte key table inside the image.
        let (a, b) = unsafe { (((table + key) as *const u8).read_volatile(), ((table + 0x100 + key) as *const u8).read_volatile()) };
        if a != b {
            DELIVERY.physical[key].fetch_add(1, Ordering::Relaxed);
        }
    }
}

/// `(physical, mapper, duplicates, lost)` of the window, the counters reset.
fn take_delivery() -> (u64, u64, u64, u64) {
    let (mut physical, mut mapper, mut duplicates, mut lost) = (0u64, 0u64, 0u64, 0u64);
    for key in 0..256 {
        let p = u64::from(DELIVERY.physical[key].swap(0, Ordering::Relaxed));
        let m = u64::from(DELIVERY.mapper[key].swap(0, Ordering::Relaxed));
        physical += p;
        mapper += m;
        duplicates += m.saturating_sub(p);
        lost += p.saturating_sub(m);
    }
    (physical, mapper, duplicates, lost)
}

// ---------------------------------------------------------------------------
// Focus loss and exit: nothing stays held in the mapper.
// ---------------------------------------------------------------------------

const RELEASE_NONE: u8 = 0;
const RELEASE_FOCUS: u8 = 1;
const RELEASE_EXIT: u8 = 2;
/// A release asked of the device's next update (on its thread, under the
/// input lock, where the title sends its own key events).
static RELEASE: AtomicU8 = AtomicU8::new(RELEASE_NONE);

/// The window lost the focus (`WM_KILLFOCUS`, `WM_ACTIVATE` off,
/// `WM_ACTIVATEAPP` off): the device's next update sends key-up for every key
/// and button the mapper has down and zeroes the mouse's motion.
pub(crate) fn focus_lost() {
    if *NATIVE_ON {
        let _ = RELEASE.compare_exchange(RELEASE_NONE, RELEASE_FOCUS, Ordering::AcqRel, Ordering::Acquire);
        // A key held while the window goes away never sends its up message:
        // forget every physical key, or a later title-made key of the same
        // VK would pass for the player's.
        clear_physical();
    }
}

/// The title is ending (`crate::modules::lifecycle::end_title`): the same
/// release, asked of the device's next update; logged now with what is held.
pub(crate) fn exiting() {
    if !*NATIVE_ON {
        return;
    }
    RELEASE.store(RELEASE_EXIT, Ordering::Release);
    clear_physical();
    let held = keys_of(std::array::from_fn(|i| HELD[i].load(Ordering::Relaxed)));
    tracing::info!(
        keys_held = held.len(),
        keys = %held.iter().map(|&vk| param_label(vk as u32)).collect::<Vec<_>>().join(","),
        buttons_held = MOUSE_SENT.lock().unwrap_or_else(|e| e.into_inner()).buttons.count_ones(),
        "native kbm: exit: the release of every key and button held is asked of the device's next update"
    );
}

/// Forget every physical key and every forwarded press (focus loss / exit).
fn clear_physical() {
    for down in &RAW_DOWN {
        down.store(false, Ordering::Relaxed);
    }
    for down in &WINDOW_DOWN {
        down.store(false, Ordering::Relaxed);
    }
    for forwarded in &FORWARDED_KEYS {
        forwarded.store(false, Ordering::Relaxed);
    }
}

/// In the device's update: the release asked for, if any.
fn release_if_asked(device: usize) {
    let why = RELEASE.swap(RELEASE_NONE, Ordering::AcqRel);
    if why == RELEASE_NONE || !ATTACHED.load(Ordering::Relaxed) {
        return;
    }
    let base = base();
    // SAFETY: the title's senders (bytes compared at install).
    let (key_event, value_event) = unsafe {
        (
            std::mem::transmute::<usize, KeyEventFn>(base + KEY_EVENT),
            std::mem::transmute::<usize, ValueEventFn>(base + VALUE_EVENT),
        )
    };
    INJECTING.store(true, Ordering::Relaxed);
    let keys = keys_of(std::array::from_fn(|i| HELD[i].load(Ordering::Relaxed)));
    for &vk in &keys {
        // SAFETY: the title's sender with its device, in the device's update.
        unsafe { key_event(device, vk as u32, 0) };
    }
    let mut buttons = 0u32;
    if *MOUSE_ON {
        let mut sent = MOUSE_SENT.lock().unwrap_or_else(|e| e.into_inner());
        for i in 0..5u32 {
            if sent.buttons & (1 << i) != 0 {
                // SAFETY: as above.
                unsafe { key_event(device, MOUSE_LEFT + i, 0) };
                buttons += 1;
            }
        }
        sent.buttons = 0;
        let s = &mut *sent;
        for (is_down, param) in [(&mut s.wheel_up, MOUSE_WHEEL_UP), (&mut s.wheel_down, MOUSE_WHEEL_DOWN)] {
            if *is_down {
                // SAFETY: as above.
                unsafe { key_event(device, param, 0) };
                *is_down = false;
                buttons += 1;
            }
        }
        drop(sent);
        menucursor::clear_notches();
        // The motion (and the centred stick) back to rest: one 0 each.
        let (x, y) = (MOTION_X.swap(0, Ordering::Relaxed), MOTION_Y.swap(0, Ordering::Relaxed));
        DELIVERY.raw_released.fetch_add(u64::from(x.unsigned_abs() + y.unsigned_abs()), Ordering::Relaxed);
        {
            let mut stick = STICK.lock().unwrap_or_else(|e| e.into_inner());
            stick.at = [0.0; 2];
        }
        let flags: u32 = 3;
        for (stored, param) in [(STORED_MOUSE_X, MOUSE_X), (STORED_MOUSE_Y, MOUSE_Y)] {
            // SAFETY: the title's sender with the device's own stored value.
            unsafe { value_event(device, device + stored, param, &flags, 0.0) };
        }
    }
    INJECTING.store(false, Ordering::Relaxed);
    let still: usize = HELD.iter().map(|w| w.load(Ordering::Relaxed).count_ones() as usize).sum();
    tracing::info!(
        released = keys.len() + buttons as usize,
        keys = %keys.iter().map(|&vk| param_label(vk as u32)).collect::<Vec<_>>().join(","),
        buttons,
        mouse_motion_zeroed = *MOUSE_ON,
        still_held = still,
        frame = larp_gpu::frame::current(),
        "native kbm: {}: released {} keys/buttons (key-up to the mapper by the device's own sender)",
        if why == RELEASE_EXIT { "exit" } else { "focus lost" },
        keys.len() + buttons as usize
    );
}

// ---------------------------------------------------------------------------
// The title's functions.
// ---------------------------------------------------------------------------

type VoidFn = unsafe extern "C" fn();
type LockFn = unsafe extern "C" fn(usize);
type AttachFn = unsafe extern "C" fn(u32);
type DeviceIndexFn = unsafe extern "C" fn(usize) -> u32;
type CountFn = unsafe extern "C" fn() -> u32;
type UpdateFn = unsafe extern "C" fn(usize, usize);
type KeyEventFn = unsafe extern "C" fn(usize, u32, u32);
type ValueEventFn = unsafe extern "C" fn(usize, usize, u32, *const u32, f32);

/// A device event as the title's devices build it.
#[repr(C)]
#[derive(Clone, Copy)]
pub(crate) struct Event {
    pub id: u32,
    pub flags: u32,
    pub zero: u32,
    pub value: f32,
}
type ListenerFn = unsafe extern "C" fn(usize, *const Event);

/// Runs `f` with the mapper's lock held (the title's lock functions; the
/// lock is recursive, and the tick runs where the title takes it next).
pub(crate) fn with_mapper_lock<R>(f: impl FnOnce() -> R) -> R {
    let base = base();
    // SAFETY: the title's lock functions (bytes compared at install).
    let (lock, unlock) = unsafe {
        (
            std::mem::transmute::<usize, LockFn>(base + LOCK),
            std::mem::transmute::<usize, LockFn>(base + UNLOCK),
        )
    };
    // SAFETY: the title's mapper lock, taken and given back on this thread.
    unsafe { lock(base + MAPPER_LOCK) };
    let r = f();
    // SAFETY: as above.
    unsafe { unlock(base + MAPPER_LOCK) };
    r
}

// ---------------------------------------------------------------------------
// The tick (the mapper's update).
// ---------------------------------------------------------------------------

/// In place of `TICK`: ours, then the title's update.
unsafe extern "C" fn tick_hook() {
    MAPPER_UPDATES.fetch_add(1, Ordering::Relaxed);
    // The slots' tops before the update (menus, stick minigames): first, so
    // the mouse look below and the mouse's capture follow this frame's.
    crate::contextprobe::tick();
    if *NATIVE_ON {
        native_tick();
        crate::mouselook::tick();
    }
    let original = ORIGINAL_TICK.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached.
    unsafe { std::mem::transmute::<usize, VoidFn>(original)() };
}

/// Places the tick once.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub(crate) unsafe fn install_tick(base: usize) -> bool {
    if TICK_IN.load(Ordering::Acquire) {
        return true;
    }
    let checks: [(&str, usize, &[u8]); 3] = [
        ("41cb8e0 (mapper update)", TICK, &TICK_CODE),
        ("4b40 (lock)", LOCK, &LOCK_CODE),
        ("4d9dab0 (unlock)", UNLOCK, &UNLOCK_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "native kbm: not build 1.0.2.1's code: no tick in the mapper's update"
        );
        return false;
    }
    if MAPPER_LOCK + 0x20 > image_size(base) {
        tracing::warn!("native kbm: the image is too small for build 1.0.2.1: no tick");
        return false;
    }
    let _ = BASE.compare_exchange(0, base, Ordering::AcqRel, Ordering::Acquire);
    // SAFETY: the caller's promise; whole instructions without branches or
    // RIP-relative operands, at the function's entry.
    match unsafe {
        larp_loader::detour(
            base + TICK,
            &TICK_PROLOGUE,
            &[],
            tick_hook as *const () as usize,
            &ORIGINAL_TICK,
        )
    } {
        Ok(()) => {
            TICK_IN.store(true, Ordering::Release);
            tracing::info!(
                at = format_args!("{:#x}", PREFERRED + TICK),
                "native kbm: tick placed in the input mapper's update"
            );
            true
        }
        Err(e) => {
            tracing::warn!(error = %e, "native kbm: tick not placed in the mapper's update");
            false
        }
    }
}

fn slot_device(i: usize) -> u8 {
    read_u8(SLOTS + i * SLOT_SIZE + SLOT_DEVICE)
}

fn slot_of(device: u8) -> Option<usize> {
    (0..8).find(|&i| slot_device(i) == device)
}

fn native_tick() {
    let base = base();
    if !ATTACHED.load(Ordering::Relaxed) {
        // Every tick tries again: a failed attempt is never permanent (the
        // mapper's slots change when a pad is attached or detached).
        try_attach(base);
    } else {
        let index = KBM_INDEX.load(Ordering::Relaxed) as u8;
        if slot_of(index).is_none() {
            ATTACHED.store(false, Ordering::Relaxed);
            tracing::warn!(
                device = index,
                frame = larp_gpu::frame::current(),
                "native kbm: the keyboard+mouse device is no longer in the mapper's slots: attaching again"
            );
        }
    }
    wrap_pad(base);
    if crate::mouselook::active() {
        send_look_motion(base);
    }
    summary(base);
}

/// `LARP_MINIGAME_MOUSE_GAIN` (default 1, kept in 0.1..=50): the factor on
/// `MOUSE_X/Y` while a stick minigame whose right-stick axes take the mouse
/// is in the title's list of active contexts (`crate::contextprobe`). Those
/// contexts switch the camera off (`INPUT_LOOK_LR/UD` disallowed), so the
/// camera never sees the factor. One count is `crate::mouselook::UNIT`
/// (1/127, set for the camera): a slow mouse gives 0.01-0.15 a frame,
/// far from a stick pushed all the way; the probe of `0x8CA2E22A`/`0xBBA2A415`
/// measures what the minigame needs.
pub(crate) fn minigame_mouse_gain() -> f32 {
    static GAIN: std::sync::LazyLock<f32> = std::sync::LazyLock::new(|| {
        std::env::var("LARP_MINIGAME_MOUSE_GAIN")
            .ok()
            .and_then(|v| v.trim().parse::<f32>().ok())
            .filter(|g| g.is_finite())
            .map_or(1.0, |g| g.clamp(0.1, 50.0))
    });
    *GAIN
}

/// The centred axis (the PC RAGE's `IOMS_MOUSE_CENTEREDAXIS`, which the
/// title has neither in data nor in code): while a stick minigame that reads the stick's POSITION is on (the
/// Slim Jim `0xF4FDC93B`, the two-stick lockpick `0xD8F9E406`: `0x36f1e10`
/// reads the value clamped to [-1, 1] every frame and sums nothing), the
/// mouse's counts move a point that starts at the centre, kept in the unit
/// disc (pushed past the edge it slides round it: only the angle changes,
/// what the lockpick uses), and that point is `MOUSE_X/Y`. The mapper's
/// source record keeps it while the mouse is still. On leaving, one 0 (the
/// record is sticky: without it the camera would turn on).
struct Stick {
    /// The position context on (0: none).
    context: u32,
    at: [f32; 2],
    next_log_us: u64,
}

static STICK: Mutex<Stick> = Mutex::new(Stick {
    context: 0,
    at: [0.0; 2],
    next_log_us: 0,
});

/// Keeps `p` inside the unit disc (on its edge, same angle).
fn clamp_unit_disc(p: [f32; 2]) -> [f32; 2] {
    let r = (p[0] * p[0] + p[1] * p[1]).sqrt();
    if r > 1.0 { [p[0] / r, p[1] / r] } else { p }
}

/// The values to send as `MOUSE_X/Y` for a position context (`Some`), or
/// `None`: the motion of this update as usual. One count is
/// `crate::mouselook::UNIT` times `LARP_MINIGAME_MOUSE_GAIN` of the radius.
fn centred_axis(dx: i32, dy: i32, context: u32) -> Option<[f32; 2]> {
    let mut stick = STICK.lock().unwrap_or_else(|e| e.into_inner());
    let frame = larp_gpu::frame::current();
    if context == 0 {
        if stick.context == 0 {
            return None;
        }
        tracing::info!(
            context = %crate::contextprobe::context_label(stick.context),
            last_x = stick.at[0],
            last_y = stick.at[1],
            frame,
            "native kbm: stick minigame (position) left: one 0 sent as MOUSE_X/Y (the source record is sticky: the camera stays still)"
        );
        stick.context = 0;
        stick.at = [0.0; 2];
        return Some([0.0; 2]);
    }
    if stick.context != context {
        stick.context = context;
        stick.at = [0.0; 2];
        tracing::info!(
            context = %crate::contextprobe::context_label(context),
            gain = minigame_mouse_gain(),
            counts_for_radius_1 = 1.0 / (crate::mouselook::UNIT * minigame_mouse_gain()),
            frame,
            "native kbm: stick minigame (position, keymap_mouse_axes.tsv): the mouse moves a centred stick kept in the unit disc; MOUSE_X/Y = its position, not the motion"
        );
    }
    let unit = crate::mouselook::UNIT * minigame_mouse_gain();
    stick.at = clamp_unit_disc([stick.at[0] + dx as f32 * unit, stick.at[1] + dy as f32 * unit]);
    let now = now_us();
    if (dx != 0 || dy != 0) && now >= stick.next_log_us {
        stick.next_log_us = now + 1_000_000;
        tracing::info!(
            context = %crate::contextprobe::context_label(context),
            x = stick.at[0],
            y = stick.at[1],
            radius = (stick.at[0] * stick.at[0] + stick.at[1] * stick.at[1]).sqrt(),
            frame,
            "native kbm: stick minigame (position): MOUSE_X/Y sent as the stick's position (at most one line a second)"
        );
    }
    Some(stick.at)
}

/// `LARP_NATIVE_MOUSE_LOOK`: the raw counts since the last mapper update,
/// summed, as one `MOUSE_X` and one `MOUSE_Y` (`crate::mouselook::UNIT`
/// each) by the device's own sender, which sends a value only when it
/// changed (so one 0 at the first update without motion, as the source
/// records keep their last value). Runs in the tick, before the title's
/// update applies the queue: the events count in this update.
fn send_look_motion(base: usize) {
    if !ATTACHED.load(Ordering::Relaxed) || !UPDATE_OURS.load(Ordering::Relaxed) {
        return;
    }
    let device = base + KBM_DEVICE;
    // SAFETY: the title's sender (bytes compared at install).
    let value_event = unsafe { std::mem::transmute::<usize, ValueEventFn>(base + VALUE_EVENT) };
    // The pad's right stick owns the look channel this poll
    // (`crate::modules::gameinput::mouse::arbitrate_look`): the counts are
    // dropped, so the camera or the scope sees the stick alone and does not
    // take a straggling `MOUSE_X/Y` on top of it (the scope felt wrong
    // because both wrote `INPUT_LOOK_LR/UD`).
    if crate::modules::gameinput::mouse::pad_owns_look() {
        MOTION_X.store(0, Ordering::Relaxed);
        MOTION_Y.store(0, Ordering::Relaxed);
        return;
    }
    let dx = MOTION_X.swap(0, Ordering::Relaxed);
    let dy = MOTION_Y.swap(0, Ordering::Relaxed);
    DELIVERY.raw_out.fetch_add(u64::from(dx.unsigned_abs() + dy.unsigned_abs()), Ordering::Relaxed);
    let flags: u32 = 3;
    let mut events = 0u32;
    let mut zero = false;
    let gain = if minigame_mouse_gain() != 1.0 && crate::contextprobe::mouse_axis_context_listed() == Some(true) {
        minigame_mouse_gain()
    } else {
        1.0
    };
    // A stick minigame that reads the stick's POSITION (keymap_mouse_axes.tsv
    // `posicao`): the centred axis, else the motion of this update.
    let values = centred_axis(dx, dy, crate::contextprobe::position_axis_context());
    for (i, (stored, param, counts)) in [(STORED_MOUSE_X, MOUSE_X, dx), (STORED_MOUSE_Y, MOUSE_Y, dy)].into_iter().enumerate() {
        let v = values.map_or(counts as f32 * crate::mouselook::UNIT * gain, |p| p[i]);
        // SAFETY: the device's stored value (inside the static device object).
        let before = unsafe { ((device + stored) as *const f32).read_volatile() };
        if before != v {
            events += 1;
            zero |= v == 0.0;
        }
        // SAFETY: the title's sender with the device's own stored value, on
        // the mapper's thread under the input lock (as the device's update).
        unsafe { value_event(device, device + stored, param, &flags, v) };
    }
    crate::mouselook::note_sent(dx, dy, events, zero);
}

/// Logs a waiting reason once per reason.
fn waiting(reason: &'static str) {
    static LAST: Mutex<&str> = Mutex::new("");
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if *last != reason {
        *last = reason;
        tracing::info!(reason, frame = larp_gpu::frame::current(), "native kbm: not attached yet");
    }
}

/// This attempt found no place for the keyboard+mouse device (the title's
/// attach gave no slot, or the slot's node is not the mapper's): the next
/// tick tries again, since the mapper's slots change when a pad is attached
/// or detached. Logged once per reason, with a count for the repeats.
fn give_up(why: &'static str) {
    static LAST: Mutex<(&'static str, u64)> = Mutex::new(("", 0));
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.0 != why {
        *last = (why, 1);
        tracing::warn!(why, frame = larp_gpu::frame::current(), "native kbm: the keyboard+mouse device is not attached this tick (trying again)");
    } else {
        last.1 += 1;
    }
}

/// What this attempt does, decided before anything is written (unit-tested).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AttachDecision {
    /// No pad in the mapper's slot 0 yet: the keyboard+mouse device waits
    /// beside it. The next tick tries again — a pad attach or detach changes
    /// the slots, so a wait is never permanent.
    Wait,
    /// The keyboard+mouse device itself is in the mapper's slot 0 (the title
    /// attached it as the user's device with no pad, or the pad left and the
    /// title re-slotted): its node is taken over where it stands, and the
    /// title's attach is not called.
    Wrap,
    /// A pad is in slot 0 and the keyboard+mouse device is elsewhere or
    /// nowhere: the title's attach runs, then the node is taken over.
    Attach,
}

/// The decision, pure: `pad_in_slot0` is the device byte in the mapper's
/// slot 0 (`0xff`: none) and `kbm_index` the keyboard+mouse device's index.
fn attach_decision(pad_in_slot0: u8, kbm_index: u8) -> AttachDecision {
    if pad_in_slot0 == 0xff {
        AttachDecision::Wait
    } else if pad_in_slot0 == kbm_index {
        AttachDecision::Wrap
    } else {
        AttachDecision::Attach
    }
}

fn try_attach(base: usize) {
    let device = base + KBM_DEVICE;
    // SAFETY: the static device object inside the image.
    let vtable = unsafe { (device as *const usize).read() };
    if vtable != base + KBM_VTABLE {
        waiting("the device object is not made yet (vtable 0x65f2100)");
        return;
    }
    // SAFETY: the title's function (bytes compared at install).
    let index = unsafe { std::mem::transmute::<usize, DeviceIndexFn>(base + DEVICE_INDEX)(device) } & 0xff;
    if index >= 0x20 {
        waiting("the device is not in the device list 0x9ab14c8 yet");
        return;
    }
    let index = index as u8;
    match attach_decision(slot_device(0), index) {
        AttachDecision::Wait => {
            waiting("the user's pad is not in the mapper's slot 0 yet (0x2232bb0)");
            return;
        }
        AttachDecision::Wrap => {
            static LOGGED: AtomicBool = AtomicBool::new(false);
            if !LOGGED.swap(true, Ordering::Relaxed) {
                tracing::warn!(
                    device = index,
                    frame = larp_gpu::frame::current(),
                    "native kbm: the mapper's slot 0 holds the keyboard+mouse device itself (no pad): its node is taken over without the title's attach"
                );
            }
            // The device is in slot 0 already; the shared wrap below finds it
            // there (`slot_of(index)` is `Some`) and no attach call is made.
        }
        AttachDecision::Attach => {}
    }
    let already = slot_of(index);
    if already.is_none() {
        // SAFETY: the title's function (bytes compared at install), on the
        // thread and under the locks the title's own attach runs with.
        unsafe { std::mem::transmute::<usize, AttachFn>(base + ATTACH)(u32::from(index)) };
    }
    let Some(slot) = slot_of(index) else {
        give_up("0x41c9310 gave the device no slot (all 8 taken?)");
        return;
    };
    let node = base + SLOTS + slot * SLOT_SIZE;
    // SAFETY: the slot's node (context, function) inside the image.
    let (context, function) = unsafe { ((node as *const usize).read(), ((node + 8) as *const usize).read()) };
    let ours = kbm_listener as *const () as usize;
    if context != base + MAPPER || (function != base + QUEUE_EVENT && function != ours) {
        give_up("the slot's listener is not the mapper's 0x41c94d0");
        return;
    }
    // SAFETY: one aligned pointer of the node; the title calls the old or
    // the new one, both forward to the same listener.
    unsafe { (*((node + 8) as *const AtomicUsize)).store(ours, Ordering::Release) };
    KBM_INDEX.store(u32::from(index), Ordering::Relaxed);
    KBM_SLOT.store(slot as u32, Ordering::Relaxed);
    ATTACHED.store(true, Ordering::Release);
    let _ = vk_pads();
    // SAFETY: the device's listener count and the slots' bytes.
    let listeners = unsafe { ((device + 0x18) as *const u64).read() };
    let slots: Vec<String> = (0..8).map(|i| format!("{:#04x}", slot_device(i))).collect();
    tracing::info!(
        slot,
        device = index,
        pad_device = slot_device(0),
        attached_by = if already.is_some() { "already there" } else { "0x41c9310 (the title's attach)" },
        node = format_args!("{:#x}", PREFERRED + SLOTS + slot * SLOT_SIZE),
        device_listeners = listeners,
        slots = %slots.join(","),
        keyboards = keyboard_count(base),
        as_pad = *AS_PAD,
        mouse = *MOUSE_ON,
        frame = larp_gpu::frame::current(),
        "native kbm: keyboard+mouse device attached to the input mapper beside the pad (events counted, then 0x41c94d0)"
    );
}

fn keyboard_count(base: usize) -> u32 {
    // SAFETY: the title's function (bytes compared at install); it takes the keyboard lock.
    unsafe { std::mem::transmute::<usize, CountFn>(base + KEYBOARD_COUNT)() }
}

// ---------------------------------------------------------------------------
// The listeners of ours.
// ---------------------------------------------------------------------------

struct Counts {
    key: AtomicU64,
    key_presses: AtomicU64,
    mouse: AtomicU64,
    cursor: AtomicU64,
    other: AtomicU64,
    dropped: AtomicU64,
    pad: AtomicU64,
    dual: AtomicU64,
    updates: AtomicU64,
}
static COUNTS: Counts = Counts {
    key: AtomicU64::new(0),
    key_presses: AtomicU64::new(0),
    mouse: AtomicU64::new(0),
    cursor: AtomicU64::new(0),
    other: AtomicU64::new(0),
    dropped: AtomicU64::new(0),
    pad: AtomicU64::new(0),
    dual: AtomicU64::new(0),
    updates: AtomicU64::new(0),
};
static KEY_LINES: AtomicU64 = AtomicU64::new(0);
static DUAL_LINES_DONE: AtomicU64 = AtomicU64::new(0);
static LOGGED_DROP: AtomicBool = AtomicBool::new(false);
/// `KEY_*` seen in this window, and in the whole run (bit per virtual key).
static KEYS_SEEN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static KEYS_EVER: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
/// When each key was last pressed and each pad source last moved.
static KEY_PRESS_US: [AtomicU64; 256] = [const { AtomicU64::new(0) }; 256];
static PAD_EVENT_US: [AtomicU64; PAD_COUNT as usize] = [const { AtomicU64::new(0) }; PAD_COUNT as usize];

/// The virtual pad's binds: for each virtual key, the pad sources (bits of
/// `param - 0x3000`) the key presses (`gameinput::mouse::bound_keys`).
fn vk_pads() -> &'static [u32; 256] {
    static MAP: OnceLock<[u32; 256]> = OnceLock::new();
    MAP.get_or_init(|| {
        use larp_core::pad::PadControl as C;
        let mut map = [0u32; 256];
        for (control, keys) in crate::modules::gameinput::mouse::bound_keys() {
            let param = match control {
                C::Up => 0x0,
                C::Right => 0x1,
                C::Down => 0x2,
                C::Left => 0x3,
                C::Y => 0x4,
                C::B => 0x5,
                C::A => 0x6,
                C::X => 0x7,
                C::LeftShoulder => 0x8,
                C::LeftTrigger => 0x9,
                C::LeftStick => 0xa,
                C::RightShoulder => 0xb,
                C::RightTrigger => 0xc,
                C::RightStick => 0xd,
                C::View => 0xe,
                C::Menu => 0xf,
                C::LeftStickLeft | C::LeftStickRight => 0x10,
                C::LeftStickUp | C::LeftStickDown => 0x11,
                C::RightStickLeft | C::RightStickRight => 0x12,
                C::RightStickUp | C::RightStickDown => 0x13,
            };
            for vk in keys {
                map[usize::from(vk)] |= 1 << param;
            }
        }
        map
    })
}

fn pads_label(bits: u32) -> String {
    (0..PAD_COUNT)
        .filter(|b| bits & (1 << b) != 0)
        .map(|b| param_label(PAD_FIRST + b))
        .collect::<Vec<_>>()
        .join("+")
}

fn set_bit(set: &[AtomicU64; 4], vk: usize) {
    set[vk / 64].fetch_or(1 << (vk % 64), Ordering::Relaxed);
}

fn keys_of(bits: [u64; 4]) -> Vec<usize> {
    (0..256).filter(|&vk| bits[vk / 64] & (1 << (vk % 64)) != 0).collect()
}

fn queue_len() -> u16 {
    // SAFETY: the mapper's queue count inside the image.
    unsafe { ((base() + QUEUE_COUNT) as *const u16).read_volatile() }
}

/// Forwards to the mapper's listener, counting the events it drops; whether
/// the mapper queued it.
fn forward(context: usize, event: &Event) -> bool {
    let base = base();
    let before = queue_len();
    // SAFETY: the title's listener (bytes compared at install), with the
    // node's context, on the device's thread (under the input lock).
    unsafe { std::mem::transmute::<usize, ListenerFn>(base + QUEUE_EVENT)(context, event) };
    let queued = queue_len() != before;
    if !queued {
        COUNTS.dropped.fetch_add(1, Ordering::Relaxed);
        if !LOGGED_DROP.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                source = %param_label(event.id >> 8),
                id = format_args!("{:#x}", event.id),
                frame = larp_gpu::frame::current(),
                "native kbm: the mapper dropped an event of the keyboard+mouse device (its type is in the per-frame set at mapper + 0x26c0)"
            );
        }
    }
    queued
}

/// The keyboard+mouse device's node calls this in place of `0x41c94d0`.
unsafe extern "C" fn kbm_listener(context: usize, event: *const Event) {
    if event.is_null() {
        return;
    }
    // SAFETY: the device's event, valid for the call.
    let mut e = unsafe { event.read() };
    let param = e.id >> 8;
    let pressed = e.flags & 4 != 0;
    match param & 0xf000 {
        0 => {
            COUNTS.key.fetch_add(1, Ordering::Relaxed);
            let vk = (param & 0xff) as usize;
            set_bit(&KEYS_SEEN, vk);
            set_bit(&KEYS_EVER, vk);
            if pressed {
                COUNTS.key_presses.fetch_add(1, Ordering::Relaxed);
                let now = now_us();
                KEY_PRESS_US[vk].store(now, Ordering::Relaxed);
                let pads = vk_pads()[vk];
                for b in 0..PAD_COUNT as usize {
                    if pads & (1 << b) != 0 {
                        let at = PAD_EVENT_US[b].load(Ordering::Relaxed);
                        if at != 0 && now.saturating_sub(at) <= DUAL_WINDOW_US {
                            dual(vk, b as u32, now - at, "pad first");
                        }
                    }
                }
            }
            if crate::keymap::live() {
                keymap_key(&mut e, vk as u32, pressed);
            }
            if KEY_LINES.fetch_add(1, Ordering::Relaxed) < FIRST_KEY_LINES {
                tracing::info!(
                    key = %param_label(param),
                    vk = format_args!("{vk:#04x}"),
                    flags = format_args!("{:#x}", e.flags),
                    value = e.value,
                    device = e.id & 0xff,
                    virtual_pad_bind = %pads_label(vk_pads()[vk]),
                    frame = larp_gpu::frame::current(),
                    "native kbm: KEY_* event from the keyboard+mouse device to the mapper"
                );
            }
        }
        0x1000 => {
            COUNTS.mouse.fetch_add(1, Ordering::Relaxed);
        }
        0x2000 => {
            COUNTS.cursor.fetch_add(1, Ordering::Relaxed);
        }
        _ => {
            COUNTS.other.fetch_add(1, Ordering::Relaxed);
        }
    }
    if *AS_PAD {
        let pad = slot_device(0);
        if pad != 0xff {
            e.id = (e.id & !0xff) | u32::from(pad);
        }
    }
    let queued = forward(context, &e);
    // Exactly once: by the device's own key (before Esc's route) or button.
    let injected = INJECTING.load(Ordering::Relaxed);
    if param < 0x100 {
        let vk = param as usize;
        if pressed {
            HELD[vk / 64].fetch_or(1 << (vk % 64), Ordering::Relaxed);
        } else {
            HELD[vk / 64].fetch_and(!(1 << (vk % 64)), Ordering::Relaxed);
        }
        if injected {
            DELIVERY.injected.fetch_add(1, Ordering::Relaxed);
        } else if queued {
            DELIVERY.mapper[vk].fetch_add(1, Ordering::Relaxed);
        }
    } else if (0x1000..0x1005).contains(&param) && !injected && queued {
        DELIVERY.buttons_mapper.fetch_add(1, Ordering::Relaxed);
    }
}

// ---------------------------------------------------------------------------
// The keys by action (`crate::keymap`, `LARP_NATIVE_KEYMAP=1`).
// ---------------------------------------------------------------------------

/// Where the Esc held now went: `KEY_ESCAPE` (a menu: back one screen) or
/// `KEY_ESC_GAME` (the game: the pause), chosen when it was pressed.
static ESC_ROUTE: AtomicU32 = AtomicU32::new(crate::keymap::KEY_ESCAPE);
static ESC_TO_MENU: AtomicU64 = AtomicU64::new(0);
static ESC_TO_GAME: AtomicU64 = AtomicU64::new(0);
/// Keys pressed that no binding has, this window and lines so far.
static UNBOUND_SEEN: [AtomicU64; 4] = [const { AtomicU64::new(0) }; 4];
static UNBOUND_LINES: AtomicU64 = AtomicU64::new(0);
const UNBOUND_LINES_MAX: u64 = 12;

/// `LARP_ESC_ROUTE`: `data` (default; rule R2, `crate::contextprobe::esc_route_now`)
/// or `cursor` (the old rule: Esc is a "back" only in the cursor contexts).
static ESC_BY_CURSOR: LazyLock<bool> =
    LazyLock::new(|| std::env::var("LARP_ESC_ROUTE").is_ok_and(|v| v.trim().eq_ignore_ascii_case("cursor")));

/// Where Esc goes now (`KEY_ESCAPE` = a screen's "back", `KEY_ESC_GAME` =
/// the pause) and why. Rule R2 from the title's data and the contexts on
/// (`crate::contextprobe`); while those are not read (no mapper hook) or
/// with `LARP_ESC_ROUTE=cursor`, the cursor contexts.
pub(crate) fn esc_route() -> (u32, String) {
    use crate::keymap::{KEY_ESCAPE, KEY_ESC_GAME};
    if !*ESC_BY_CURSOR
        && let Some(route) = crate::contextprobe::esc_route_now()
    {
        let param = if route.is_some() { KEY_ESCAPE } else { KEY_ESC_GAME };
        return (param, format!("rule R2 (data): {}", crate::contextprobe::esc_route_text(Some(route))));
    }
    let menu = crate::contextprobe::cursor_context_active();
    (
        if menu { KEY_ESCAPE } else { KEY_ESC_GAME },
        format!(
            "cursor contexts ({}): {}",
            crate::contextprobe::cursor_context_source(),
            if menu { "a menu with the cursor is on" } else { "no menu with the cursor" }
        ),
    )
}

/// The parameter a key pressed now reaches the mapper as (only Esc has a
/// route): what `crate::prompticons` checks a prompt's key against.
pub(crate) fn route_key(vk: u32) -> u32 {
    if vk == crate::keymap::KEY_ESCAPE { esc_route().0 } else { vk }
}

/// A key of the device on its way to the mapper: Esc goes where
/// [`esc_route`] says (a line per press); a key with no binding is counted.
fn keymap_key(e: &mut Event, vk: u32, pressed: bool) {
    use crate::keymap::KEY_ESCAPE;
    let mut param = vk;
    if vk == KEY_ESCAPE {
        let route = if pressed {
            let (route, why) = esc_route();
            ESC_ROUTE.store(route, Ordering::Relaxed);
            let menu = route == KEY_ESCAPE;
            if menu {
                ESC_TO_MENU.fetch_add(1, Ordering::Relaxed);
            } else {
                ESC_TO_GAME.fetch_add(1, Ordering::Relaxed);
            }
            tracing::info!(
                why = %why,
                sent_as = %crate::keymap::key_name(route),
                actions = %crate::keymap::bindings_on(route).join(","),
                frame = larp_gpu::frame::current(),
                "keymap: Esc pressed: {}",
                if menu { "a screen's back (its cancel)" } else { "the pause" }
            );
            route
        } else {
            ESC_ROUTE.load(Ordering::Relaxed)
        };
        param = route;
        e.id = (route << 8) | (e.id & 0xff);
    }
    if pressed && !crate::keymap::has_binding(param) {
        set_bit(&UNBOUND_SEEN, param as usize & 0xff);
        if UNBOUND_LINES.fetch_add(1, Ordering::Relaxed) < UNBOUND_LINES_MAX {
            tracing::info!(
                key = %crate::keymap::key_name(param),
                frame = larp_gpu::frame::current(),
                "keymap: key with no action in the table (it reaches the mapper; no mapping of ours names it)"
            );
        }
    }
}

/// The pad's node calls this in place of `0x41c94d0` (counting only).
unsafe extern "C" fn pad_listener(context: usize, event: *const Event) {
    if event.is_null() {
        return;
    }
    // SAFETY: the device's event, valid for the call.
    let e = unsafe { event.read() };
    let param = e.id >> 8;
    COUNTS.pad.fetch_add(1, Ordering::Relaxed);
    if (0x3010..=0x3011).contains(&param) && e.value.abs() > 0.9 {
        static STICK_LINES: AtomicU64 = AtomicU64::new(0);
        if STICK_LINES.fetch_add(1, Ordering::Relaxed) < 4 {
            tracing::info!(
                source = %param_label(param),
                value = e.value,
                frame = larp_gpu::frame::current(),
                "native kbm: left stick event of the pad (the keymap takes +1 = right / down: W must give PAD_LY -1)"
            );
        }
    }
    if (PAD_FIRST..PAD_FIRST + PAD_COUNT).contains(&param) && (e.flags & 4 != 0 || e.value.abs() > 0.5) {
        let b = (param - PAD_FIRST) as usize;
        let now = now_us();
        PAD_EVENT_US[b].store(now, Ordering::Relaxed);
        if ATTACHED.load(Ordering::Relaxed) {
            let map = vk_pads();
            for vk in 0..256 {
                if map[vk] & (1 << b) != 0 {
                    let at = KEY_PRESS_US[vk].load(Ordering::Relaxed);
                    if at != 0 && now.saturating_sub(at) <= DUAL_WINDOW_US {
                        dual(vk, b as u32, now - at, "key first");
                    }
                }
            }
        }
    }
    // SAFETY: the title's listener with the node's context (bytes compared at install).
    unsafe { std::mem::transmute::<usize, ListenerFn>(base() + QUEUE_EVENT)(context, &e) };
}

fn dual(vk: usize, pad_bit: u32, apart_us: u64, order: &str) {
    COUNTS.dual.fetch_add(1, Ordering::Relaxed);
    if DUAL_LINES_DONE.fetch_add(1, Ordering::Relaxed) < DUAL_LINES {
        tracing::info!(
            key = %param_label(vk as u32),
            pad = %param_label(PAD_FIRST + pad_bit),
            apart_ms = apart_us as f64 / 1000.0,
            order,
            frame = larp_gpu::frame::current(),
            "native kbm: the same key reached the mapper by both paths (the device's KEY_* and the virtual pad's PAD_*)"
        );
    }
}

/// Puts the counting function in the pad's node (slot 0) while it holds
/// the mapper's listener (again after the title attaches a pad anew).
fn wrap_pad(base: usize) {
    if slot_device(0) == 0xff || !ATTACHED.load(Ordering::Relaxed) {
        return;
    }
    let node = base + SLOTS;
    // SAFETY: the node's two first pointers inside the image.
    let (context, function) = unsafe { ((node as *const usize).read(), ((node + 8) as *const usize).read()) };
    if context == base + MAPPER && function == base + QUEUE_EVENT {
        // SAFETY: one aligned pointer of the node (both functions forward alike).
        unsafe { (*((node + 8) as *const AtomicUsize)).store(pad_listener as *const () as usize, Ordering::Release) };
        tracing::info!(
            pad_device = slot_device(0),
            "native kbm: the pad's events are counted too (slot 0; still the mapper's 0x41c94d0)"
        );
    }
}

// ---------------------------------------------------------------------------
// The device's update.
// ---------------------------------------------------------------------------

/// What our update last sent of the mouse.
struct MouseSent {
    buttons: u8,
    wheel_up: bool,
    wheel_down: bool,
}
static MOUSE_SENT: Mutex<MouseSent> = Mutex::new(MouseSent {
    buttons: 0,
    wheel_up: false,
    wheel_down: false,
});
static MOUSE_EVENTS: AtomicU64 = AtomicU64::new(0);

/// In place of the device's update `0x5457890`.
unsafe extern "C" fn kbm_update_hook(device: usize, arg: usize) {
    COUNTS.updates.fetch_add(1, Ordering::Relaxed);
    if device == base() + KBM_DEVICE && ATTACHED.load(Ordering::Relaxed) {
        release_if_asked(device);
        count_physical_keys();
    }
    if !*MOUSE_ON || !ATTACHED.load(Ordering::Relaxed) || device != base() + KBM_DEVICE {
        let original = ORIGINAL_UPDATE.load(Ordering::Acquire);
        // SAFETY: the detour stored the copy before the hook could be reached.
        unsafe { std::mem::transmute::<usize, UpdateFn>(original)(device, arg) };
        return;
    }
    UPDATE_OURS.store(true, Ordering::Relaxed);
    let base = base();
    // SAFETY: the title's senders (bytes compared at install).
    let (key_event, value_event) = unsafe {
        (
            std::mem::transmute::<usize, KeyEventFn>(base + KEY_EVENT),
            std::mem::transmute::<usize, ValueEventFn>(base + VALUE_EVENT),
        )
    };
    // The keys, as the title's loop: keys 0..0xfe whose halves differ.
    let table = base + KEY_TABLE;
    let half = (read_u32(KEY_HALF) & 1) as usize;
    for key in 0..0xffusize {
        // SAFETY: the 0x200-byte key table inside the image.
        let (a, b, now) = unsafe {
            (
                ((table + key) as *const u8).read_volatile(),
                ((table + 0x100 + key) as *const u8).read_volatile(),
                ((table + half * 0x100 + key) as *const u8).read_volatile(),
            )
        };
        if a != b {
            let pressed = now != 0;
            if forward_key(key, pressed, &FORWARDED_KEYS) {
                // SAFETY: the title's sender with its device.
                unsafe { key_event(device, key as u32, u32::from(pressed)) };
                FORWARDED_KEYS[key].store(pressed, Ordering::Relaxed);
            } else {
                FORWARDED_KEYS[key].store(false, Ordering::Relaxed);
                let seen = SYNTHETIC_SKIPPED.fetch_add(1, Ordering::Relaxed) + 1;
                if seen <= 8 {
                    tracing::info!(
                        key = %param_label(key as u32),
                        frame = larp_gpu::frame::current(),
                        "native kbm: a key the title made itself (its UI turns the pad into keys; the window's input never saw it): not forwarded to the mapper"
                    );
                }
            }
        }
    }
    // The mouse.
    let mouse = menucursor::mouse_now();
    let focus_ours = matches!(mouse.why_not, None | Some(menucursor::Kept::Captured));
    let mut sent = MOUSE_SENT.lock().unwrap_or_else(|e| e.into_inner());
    let mut count = 0u64;
    let want = if focus_ours { mouse.down | mouse.pressed } else { 0 };
    const BUTTONS: [u8; 5] = [
        menucursor::BUTTON_LEFT,
        menucursor::BUTTON_RIGHT,
        menucursor::BUTTON_MIDDLE,
        menucursor::BUTTON_X1,
        menucursor::BUTTON_X2,
    ];
    for (i, bit) in BUTTONS.into_iter().enumerate() {
        let down = want & bit != 0;
        if down != (sent.buttons & bit != 0) {
            // SAFETY: as above.
            unsafe { key_event(device, MOUSE_LEFT + i as u32, u32::from(down)) };
            sent.buttons ^= bit;
            count += 1;
        }
    }
    let s = &mut *sent;
    for (is_down, up, param) in [
        (&mut s.wheel_up, true, MOUSE_WHEEL_UP),
        (&mut s.wheel_down, false, MOUSE_WHEEL_DOWN),
    ] {
        if *is_down {
            // SAFETY: as above.
            unsafe { key_event(device, param, 0) };
            *is_down = false;
            count += 1;
        } else if focus_ours && menucursor::take_notch(up) {
            // SAFETY: as above.
            unsafe { key_event(device, param, 1) };
            *is_down = true;
            count += 1;
        }
    }
    if !focus_ours {
        menucursor::clear_notches();
    }
    drop(sent);
    let flags: u32 = 3;
    let value = |stored: usize, param: u32, v: f32| {
        // SAFETY: the title's sender with the device's own stored value.
        unsafe { value_event(device, device + stored, param, &flags, v) };
    };
    if mouse.why_not.is_none() {
        value(STORED_CURSOR_X, CURSOR_X, mouse.position[0]);
        value(STORED_CURSOR_Y, CURSOR_Y, mouse.position[1]);
    }
    if !crate::mouselook::active() {
        // With `LARP_NATIVE_MOUSE_LOOK` the tick sends `MOUSE_X/Y` once per
        // mapper update (`send_look_motion`).
        let dx = MOTION_X.swap(0, Ordering::Relaxed);
        let dy = MOTION_Y.swap(0, Ordering::Relaxed);
        DELIVERY.raw_out.fetch_add(u64::from(dx.unsigned_abs() + dy.unsigned_abs()), Ordering::Relaxed);
        value(STORED_MOUSE_X, MOUSE_X, dx as f32 * read_f32(CURSOR_SCALE_X));
        value(STORED_MOUSE_Y, MOUSE_Y, dy as f32 * read_f32(CURSOR_SCALE_Y));
    }
    MOUSE_EVENTS.fetch_add(count, Ordering::Relaxed);
    static LOGGED: AtomicBool = AtomicBool::new(false);
    if !LOGGED.swap(true, Ordering::Relaxed) {
        tracing::info!(
            frame = larp_gpu::frame::current(),
            scale_x = read_f32(CURSOR_SCALE_X),
            scale_y = read_f32(CURSOR_SCALE_Y),
            "native kbm: the device's update is ours: keys as the title's loop, the real mouse (CURSOR_X/Y, MOUSE_X/Y, buttons, wheel)"
        );
    }
}

// ---------------------------------------------------------------------------
// The summary.
// ---------------------------------------------------------------------------

static NEXT_SUMMARY_US: AtomicU64 = AtomicU64::new(0);
static LAST_IN_USE: AtomicU32 = AtomicU32::new(0xffff_ffff);

fn device_kind(device: u8) -> &'static str {
    let kbm = KBM_INDEX.load(Ordering::Relaxed);
    if device == 0xff {
        "none"
    } else if u32::from(device) == kbm {
        "keyboard+mouse"
    } else if device == slot_device(0) {
        "pad (mapper slot 0)"
    } else {
        "other"
    }
}

fn summary(base: usize) {
    // The device in use, at once when it changes.
    let last = read_u32(LAST_INPUT_FRAME);
    let in_use = last & 0xff;
    if LAST_IN_USE.swap(in_use, Ordering::Relaxed) != in_use && ATTACHED.load(Ordering::Relaxed) {
        tracing::info!(
            device = in_use,
            kind = device_kind(in_use as u8),
            last_input = format_args!("{last:#010x}"),
            source = %param_label(last >> 8),
            frame = larp_gpu::frame::current(),
            "native kbm: the title's device in use changed ([0xab7b114], what 0x85ea30 follows for the icons)"
        );
    }
    let now = now_us();
    let next = NEXT_SUMMARY_US.load(Ordering::Relaxed);
    if next == 0 {
        NEXT_SUMMARY_US.store(now + SUMMARY_EVERY_US, Ordering::Relaxed);
        return;
    }
    if now < next {
        return;
    }
    NEXT_SUMMARY_US.store(now + SUMMARY_EVERY_US, Ordering::Relaxed);
    let seen: [u64; 4] = std::array::from_fn(|i| KEYS_SEEN[i].swap(0, Ordering::Relaxed));
    let keys = keys_of(seen);
    let map = vk_pads();
    let names = |list: &[usize]| list.iter().map(|&vk| param_label(vk as u32)).collect::<Vec<_>>().join(",");
    let also_pad: Vec<usize> = keys.iter().copied().filter(|&vk| map[vk] != 0).collect();
    // The keys down now (bytes of the key table; a torn read only miscounts).
    let half = (read_u32(KEY_HALF) & 1) as usize;
    let down = (0..0x100)
        .filter(|&k| read_u8(KEY_TABLE + half * 0x100 + k) != 0)
        .map(|k| param_label(k as u32))
        .collect::<Vec<_>>();
    let unbound: [u64; 4] = std::array::from_fn(|i| UNBOUND_SEEN[i].swap(0, Ordering::Relaxed));
    if crate::keymap::requested() {
        tracing::info!(
            frame = larp_gpu::frame::current(),
            keymap_live = crate::keymap::live(),
            pad_keys_off = crate::keymap::pad_keys_off(),
            legacy_pad_keys = crate::keymap::legacy_pad_keys(),
            esc_to_menu = ESC_TO_MENU.swap(0, Ordering::Relaxed),
            esc_to_game = ESC_TO_GAME.swap(0, Ordering::Relaxed),
            keys_without_action = %names(&keys_of(unbound)),
            "keymap: the last ~5 s (Esc routes: menu = back, game = pause; both_paths in the line below must be 0)"
        );
    }
    let (physical, mapper, duplicates, lost) = take_delivery();
    let legacy_pad = COUNTS.dual.load(Ordering::Relaxed);
    let (buttons_physical, buttons_mapper) =
        (DELIVERY.buttons_physical.swap(0, Ordering::Relaxed), DELIVERY.buttons_mapper.swap(0, Ordering::Relaxed));
    let (raw_in, raw_out) = (DELIVERY.raw_in.swap(0, Ordering::Relaxed), DELIVERY.raw_out.swap(0, Ordering::Relaxed));
    let raw_released = DELIVERY.raw_released.swap(0, Ordering::Relaxed);
    let pending = raw_pending();
    let pending_before = RAW_PENDING.swap(pending, Ordering::Relaxed);
    let injected = DELIVERY.injected.swap(0, Ordering::Relaxed);
    if physical + mapper + buttons_physical + buttons_mapper + raw_in + raw_out + raw_released + legacy_pad + injected != 0 {
        let host_pad = crate::modules::gameinput::xinput_pad_present() || crate::modules::gameinput::playstation_pad_present();
        tracing::info!(
            physical,
            mapper,
            legacy_pad,
            duplicates,
            lost,
            injected_releases = injected,
            buttons_physical,
            buttons_mapper,
            raw_in,
            raw_out,
            raw_pending = pending,
            raw_released,
            raw_residual = raw_residual(raw_in, raw_out, raw_released, pending_before, pending),
            host_pad = if host_pad { "attached" } else { "none" },
            mapper_pad = device_kind(slot_device(0)),
            pad_keys_off = crate::keymap::pad_keys_off(),
            frame = larp_gpu::frame::current(),
            "native kbm: delivery check (the last ~5 s; physical = key table changes, mapper = KEY_* the mapper queued: exactly once is mapper = physical, duplicates = lost = 0 and legacy_pad = 0 with pad_keys_off; raw_in + the last raw_pending = raw_out + raw_released + raw_pending, raw_residual = 0)"
        );
    }
    tracing::info!(
        frame = larp_gpu::frame::current(),
        attached = ATTACHED.load(Ordering::Relaxed),
        slot = KBM_SLOT.load(Ordering::Relaxed),
        device = KBM_INDEX.load(Ordering::Relaxed),
        device_updates = COUNTS.updates.swap(0, Ordering::Relaxed),
        key_events = COUNTS.key.swap(0, Ordering::Relaxed),
        key_presses = COUNTS.key_presses.swap(0, Ordering::Relaxed),
        mouse_events = COUNTS.mouse.swap(0, Ordering::Relaxed),
        cursor_events = COUNTS.cursor.swap(0, Ordering::Relaxed),
        other_events = COUNTS.other.swap(0, Ordering::Relaxed),
        dropped = COUNTS.dropped.swap(0, Ordering::Relaxed),
        pad_events = COUNTS.pad.swap(0, Ordering::Relaxed),
        both_paths = COUNTS.dual.swap(0, Ordering::Relaxed),
        synthetic_keys_ignored = SYNTHETIC_SKIPPED.swap(0, Ordering::Relaxed),
        pad_echo_ignored = crate::lastinput::take_pad_echoes(),
        raw_keys_posted_rejected = POSTED_REJECTED.swap(0, Ordering::Relaxed),
        raw_keys_injected_rejected = INJECTED_REJECTED.swap(0, Ordering::Relaxed),
        ll_key_hook = if LL_ACTIVE.load(Ordering::Relaxed) { "on" } else { "off" },
        raw_keys = if RAW_LIVE.load(Ordering::Relaxed) { "seen" } else { "none" },
        keys_seen = %names(&keys),
        keys_also_virtual_pad = %names(&also_pad),
        keys_down_now = %down.join(","),
        keyboards = keyboard_count(base),
        in_use = device_kind(in_use as u8),
        last_input = format_args!("{:#010x}", read_u32(LAST_INPUT)),
        update_ours = UPDATE_OURS.load(Ordering::Relaxed),
        mouse_sent = MOUSE_EVENTS.swap(0, Ordering::Relaxed),
        "native kbm: the last ~5 s (events per source type the device gave the mapper)"
    );
}

// ---------------------------------------------------------------------------
// Install.
// ---------------------------------------------------------------------------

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

/// Places the tick and the update detour when `LARP_NATIVE_KBM=1` and every
/// function and reference used is build 1.0.2.1's.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !*NATIVE_ON {
        return;
    }
    let checks: [(&str, usize, &[u8]); 6] = [
        ("41c9310 (attach a device)", ATTACH, &ATTACH_CODE),
        ("54579f0 (device index)", DEVICE_INDEX, &DEVICE_INDEX_CODE),
        ("41c94d0 (mapper listener)", QUEUE_EVENT, &QUEUE_EVENT_CODE),
        ("5457890 (keyboard+mouse update)", KBM_UPDATE, &KBM_UPDATE_CODE),
        ("43a1890 (key sender)", KEY_EVENT, &KEY_EVENT_CODE),
        ("a75a50 (value sender)", VALUE_EVENT, &VALUE_EVENT_CODE),
    ];
    let more: [(&str, usize, &[u8]); 1] = [("43a16f0 (keyboards)", KEYBOARD_COUNT, &KEYBOARD_COUNT_CODE)];
    if let Some(&(what, rva, _)) = checks
        .iter()
        .chain(more.iter())
        .find(|&&(_, rva, code)| !bytes_match(base, rva, code))
    {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "native kbm: not build 1.0.2.1's code: the keyboard+mouse device is not attached (LARP_NATIVE_KBM ignored)"
        );
        return;
    }
    let size = image_size(base);
    // The device's vtable slot 2 must be its update.
    // SAFETY: inside the image (checked just below before reading).
    let slot2 = (KBM_VTABLE + 0x18 <= size).then(|| unsafe { ((base + KBM_VTABLE + 0x10) as *const usize).read() });
    if [SLOTS + 8 * SLOT_SIZE, DEVICES + 32 * 8, KBM_DEVICE + 0x40, KEY_TABLE + 0x200, LAST_INPUT_FRAME + 4, QUEUE_COUNT + 2]
        .iter()
        .any(|&end| end > size)
        || slot2 != Some(base + KBM_UPDATE)
    {
        tracing::warn!(
            vtable_slot2 = ?slot2.map(|p| format!("{:#x}", p.wrapping_sub(base) + PREFERRED)),
            "native kbm: the image is not laid out as build 1.0.2.1: no hooks"
        );
        return;
    }
    let _ = BASE.compare_exchange(0, base, Ordering::AcqRel, Ordering::Acquire);
    // SAFETY: the caller's promise.
    if !unsafe { install_tick(base) } {
        return;
    }
    if *MOUSE_ON {
        menucursor::track_mouse(base);
    }
    // SAFETY: the caller's promise; whole instructions without branches or
    // RIP-relative operands, at the function's entry.
    match unsafe {
        larp_loader::detour(
            base + KBM_UPDATE,
            &KBM_UPDATE_PROLOGUE,
            &[],
            kbm_update_hook as *const () as usize,
            &ORIGINAL_UPDATE,
        )
    } {
        Ok(()) => tracing::info!(
            at = format_args!("{:#x}", PREFERRED + KBM_UPDATE),
            mouse = *MOUSE_ON,
            as_pad = *AS_PAD,
            "native kbm: hooks placed (LARP_NATIVE_KBM=1): the keyboard+mouse device 0x9ab1bc0 goes to the mapper by 0x41c9310 once the pad is attached; its update {}",
            if *MOUSE_ON { "is ours (real mouse, LARP_NATIVE_KBM_MOUSE=1)" } else { "is the title's, counted" }
        ),
        Err(e) => {
            tracing::warn!(error = %e, "native kbm: update hook not placed (attach still done; no update count, no real mouse)")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        forward_key_decision, key_message_is_hardware_with, key_message_is_posted, raw_residual,
        AttachDecision, attach_decision,
    };

    /// The attach decision never ends in a permanent give-up: no pad in slot 0
    /// waits beside it and the next tick tries again; the keyboard+mouse
    /// device in slot 0 itself is taken over without the title's attach; a pad
    /// in slot 0 runs the title's attach.
    #[test]
    fn the_attach_decision_recovers_instead_of_giving_up() {
        // The pad left the mapper's slots (a read failed, a reconnect): wait
        // — recoverable, the pad's re-attach brings the regular path back.
        assert_eq!(attach_decision(0xff, 0x11), AttachDecision::Wait);
        // The title put the keyboard+mouse device itself in slot 0 (no pad):
        // its node is taken over where it stands, no attach call.
        assert_eq!(attach_decision(0x11, 0x11), AttachDecision::Wrap);
        // A pad is in slot 0 and the device is nowhere: the title's attach
        // runs, then the node is taken over.
        assert_eq!(attach_decision(0x07, 0x11), AttachDecision::Attach);
        assert_eq!(attach_decision(0x07, 0x07), AttachDecision::Wrap);
    }

    /// A key message without a scan code is a `PostMessage`, not a key: the
    /// title's UI writes its own keys that way (the stick as the arrows, Start
    /// as Escape). A real key's message carries the scan code.
    #[test]
    fn a_key_message_without_a_scan_code_is_posted() {
        assert!(key_message_is_posted(0));
        assert!(key_message_is_posted(1));
        assert!(key_message_is_posted(2));
        assert!(key_message_is_posted(0x4000_0000)); // auto-repeat bit, no scan
        assert!(!key_message_is_posted(0x0048_0001)); // Up arrow: scan 0x48
        assert!(!key_message_is_posted(0x4001_0001)); // auto-repeat, scan 0x01
        assert!(!key_message_is_posted(0x001E_0001)); // W: scan 0x1E
    }

    /// A key the window's input never saw is the title's own (its UI turns
    /// the pad into keys: Start -> Escape, the stick -> KEY_UP, the cutscene
    /// keys) and is not forwarded. Real keys are; a release follows a
    /// forwarded press.
    #[test]
    fn a_key_the_window_never_saw_is_not_forwarded() {
        // The player's own keys (including the real Up arrow): forwarded.
        assert!(forward_key_decision(true, Some(true), false));
        // The title made it from the pad (Start -> Escape, the stick ->
        // KEY_UP, the cutscene keys): not the player's input.
        assert!(!forward_key_decision(true, Some(false), false));
        // No window input seen yet: forward (the filter cannot tell).
        assert!(forward_key_decision(true, None, false));
        // Releases only follow a forwarded press.
        assert!(forward_key_decision(false, Some(false), true));
        assert!(!forward_key_decision(false, Some(false), false));
    }

    /// The raw counts balance across windows: what comes in is sent, thrown
    /// away by a release, or still waiting (carried to the next window).
    #[test]
    fn raw_counts_balance_across_windows() {
        // Frame 5375 of a test run: 2 counts came in after the window's swap.
        assert_eq!(raw_residual(1292, 1290, 0, 0, 2), 0);
        // The next window sends them with nothing new.
        assert_eq!(raw_residual(0, 2, 0, 2, 0), 0);
        // A focus loss throws away what was waiting.
        assert_eq!(raw_residual(10, 4, 6, 0, 0), 0);
        // A count that went nowhere shows.
        assert_eq!(raw_residual(5, 3, 0, 0, 0), 2);
    }

    /// `LARP_POSTED_KEYS=1` (development): a `WM_KEY*` message that carries the
    /// scan code is a real key even when the low-level hook never saw it (the
    /// measurement harness posts Enter to the game's window). Without the
    /// switch the hook's report is still required, and a message without a scan
    /// code is refused either way.
    #[test]
    fn a_posted_key_is_trusted_only_with_the_development_switch() {
        // Enter (scan 0x1C), posted as a real key's lParam: trusted with the
        // switch, whether or not the hook is on.
        assert!(key_message_is_hardware_with(true, true, 0x0D, 0x001C_0001));
        assert!(key_message_is_hardware_with(true, false, 0x0D, 0x001C_0001));
        // No scan code: never a key, switch or not.
        assert!(!key_message_is_hardware_with(true, true, 0x0D, 0x0001));
        assert!(!key_message_is_hardware_with(false, true, 0x0D, 0x0001));
        // Switch off, hook on, nothing seen from hardware: refused as before
        // (the reported `raw_keys_posted_rejected`).
        assert!(!key_message_is_hardware_with(false, true, 0x0D, 0x001C_0001));
        // Switch off, no hook: unchanged (the scan code is all there is).
        assert!(key_message_is_hardware_with(false, false, 0x0D, 0x001C_0001));
    }
}
