//! The mouse branch of the camera's look input, put back where the console
//! build lost it
//! (build 1.0.2.1, RVAs from the preferred base
//! `0x140000000`). Off by default: `LARP_NATIVE_MOUSE_LOOK=1`, with
//! `LARP_MENU_MAPPINGS=1`, `LARP_NATIVE_KBM=1` and `LARP_NATIVE_KBM_MOUSE=1`.
//!
//! Read from the 1.0.2.1 binary:
//! - The camera's look block (`look_pull` `0xe4e3d0`, both look cameras)
//!   turns its look vector into `(heading, pitch)` radians in one node,
//!   `0xa050a0(node)` (only caller `0xe4e680`): input vector `[node + 0x38]`
//!   (the block's `+0x10`, the look channels), output `[node + 0x40]` (the
//!   block's `+0x00`), state `+0x50..+0x5f` (last input), `+0x80` (its
//!   length), `+0x84/+0x88` (acceleration), `+0x8c`, all zero when made
//!   (`0x585cb70`). It damps direction changes (`0xa055f0`), runs the stick
//!   curve or acceleration with the frame time (`0xa05220`) and multiplies
//!   by `0.0174533` and the camera's per-axis setting: the stick's path.
//!   Nothing in it (nor in the whole title) asks where the input came from.
//! - The action `INPUT_LOOK_LR`/`_UD` (handles `0xab7a338`/`0xab7a33c`, `{u16
//!   index, u8 user}`; actions `[0xab77bd8]`, 0x160 bytes each, user
//!   `[0xab7a315]`; state `action + 0xd0` when `[action + 0x158] & 2`) keeps
//!   per frame `{param << 8 | device, value}` of the source that won: the
//!   first pair of entry 0 (`[state + 8]`, count `[state + 4]`). The title's
//!   reader is `0x4db8640(state, 0, [0xa9b3f50])` (the context's disabling
//!   and the action's scale applied), which `0x501bc80` cuts to [-1, 1].
//!
//! What this module puts back:
//! - `crate::menumappings` adds `INPUT_LOOK_LR` <- `MOUSE_X` and
//!   `INPUT_LOOK_UD` <- `MOUSE_Y` with the flags of the active stick mapping
//!   (full axis, inverted or not: the title's own invert setting).
//! - `crate::nativekbm` sends `MOUSE_X/Y` once per mapper update with the
//!   sum of the raw counts since the last one ([`UNIT`] each), by the
//!   keyboard+mouse device's own sender (`0xa75a50`, sent when it changes:
//!   one 0 at the first update without motion).
//! - A detour on `0xa050a0`: when the winning source of `INPUT_LOOK_LR` or
//!   `INPUT_LOOK_UD` is of the keyboard, mouse or cursor class (the PC reference's
//!   `0x4162b0`: `key & 0x0ff00000` in {0, 0x100000, 0x200000}), the node's
//!   output is the PC reference's mouse branch `0x395e18` ([`angles`]) of the uncut
//!   values (no dead zone, curve, acceleration, damping or frame time) and
//!   the node's stick state is zeroed; each node takes one mapper update's
//!   value once. Otherwise the title's code runs. The title's multipliers after the node (`[block + 0x20]`, the
//!   zoom `[block + 0x30]`) and the context's disabling stay.
//!   The node's input length `+0x80` gets `sqrt(LR² + UD²)`, as the PC reference's
//!   `0x3f87a4` writes `this+0x60` around its mouse branch: `look_pull`
//!   turns that length into the block's "last look input" time `[+0x90]`
//!   and "looked now" flag `[+0x94]`, which the follow camera's auto-center
//!   reads (a zero there made the camera recenter behind a walking player).
//! - The follow camera's auto-center (`0xb69900` -> `0xb69a10`, on foot and
//!   in vehicles) asks `0xb69ce0(block, cfg)` whether the player is looking
//!   (`[block + 0x94]`, `[block + 0x8c]` or the ped's look actions, by
//!   `cfg + 0x40/+0x41`); while it says yes the title pushes its own
//!   "recenter after" time forward. The PC reference's follow camera has a mouse
//!   branch there that the console build lost: `0x3fbda0` stamps
//!   `cam+0x384` each update the look source is keyboard/mouse
//!   (`0x4162b0`), and `0x3b6aac` keeps the auto-heading off while
//!   `now - cam+0x384 < meta+0x1d4` (1500 ms; `0x416268` when 0). A detour
//!   on `0xb69ce0` puts that back: the title's answer first; if no, "yes"
//!   while the look source is the mouse class and [`HOLD_MS`] after it.
//! - The sensitivity `t` is the title's own setting (`crate::mousesens`):
//!   `mouse{Horizontal,Vertical}LookSensitivity`, or
//!   `mouseAim{Horizontal,Vertical}Sensitivity` while the title's camera
//!   applies its aim pair (`0x9f10b0`; `INPUT_AIM` as a fallback),
//!   of `thirdPerson` or (view mode 2) `firstPerson`, `t = value / 20`.
//!
//! Every code byte used is compared with build 1.0.2.1's before anything is
//! written or called; another build gets no hook and a warning.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use crate::inputnames::param_label;

const PREFERRED: usize = 0x1_4000_0000;

/// The look node's update (`rcx` = node), detoured.
const NODE_UPDATE: usize = 0x00a0_50a0;
/// `push rsi; push rdi; sub rsp, 0x58`: whole instructions, no branch or
/// RIP-relative operand, the function's entry.
const NODE_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x58];
/// `0xa050a0..0xa050c0` (no `gs:` access in it).
const NODE_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x58, 0x8b, 0x79, 0x0c, 0x48, 0x89, 0xce, 0x89, 0xf9, 0xe8, 0xbd,
    0x10, 0x60, 0xff, 0x84, 0xc0, 0x74, 0x5d, 0x48, 0x8b, 0x46, 0x38, 0xc5, 0xf8, 0x28, 0x4e, 0x50,
];
/// The title's value reader (`rcx` = state, `edx` = entry, `r8d` = options).
const ACTION_VALUE: usize = 0x04db_8640;
const ACTION_VALUE_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x48, 0x89, 0xcf, 0x44, 0x89, 0xc6, 0x41, 0x89, 0xd0, 0x8b,
    0x49, 0x04, 0x48, 0x8b, 0x57, 0x08, 0xe8, 0x25, 0x00, 0x00, 0x00, 0xc5, 0xfa, 0x10, 0x48, 0x04,
];
/// A reader of two actions (`0x3000fc0`): `movzx r9d, [handle]; mov al,
/// [handle + 2]; mov rcx, [0xab77bd8]; mov dl, [0xab7a315]; ...; call
/// 0x501bda0; ...; mov esi, [0xa9b3f50]; call 0x501bc50; ...`: the actions,
/// the user and the read options of 1.0.2.1.
const READER_REF: usize = 0x0300_0fd4;
const READER_REF_CODE: [u8; 0x3f] = [
    0x44, 0x0f, 0xb7, 0x0d, 0x48, 0x94, 0xb7, 0x07, 0x8a, 0x05, 0x44, 0x94, 0xb7, 0x07, 0x48, 0x8b,
    0x0d, 0xef, 0x6b, 0xb7, 0x07, 0x8a, 0x15, 0x26, 0x93, 0xb7, 0x07, 0x48, 0x8d, 0x7c, 0x24, 0x30,
    0x49, 0x89, 0xf8, 0x88, 0x44, 0x24, 0x20, 0xe8, 0xa0, 0xad, 0x01, 0x02, 0x48, 0x8b, 0x0f, 0x8b,
    0x35, 0x47, 0x2f, 0x9b, 0x07, 0xe8, 0x42, 0xac, 0x01, 0x02, 0x48, 0x89, 0xc1, 0x89, 0xf2,
];
/// `0x36ac1b0` takes the two look handles (`movzx eax, [0xab7a338]; mov cl,
/// [0xab7a33a]` ... `[0xab7a33c]`) to switch the look actions off.
const LOOK_REF: usize = 0x036a_c1b0;
const LOOK_REF_CODE: [u8; 0x13] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x0f, 0xb7, 0x05, 0x7b, 0xe1, 0x4c, 0x07, 0x8a, 0x0d, 0x77,
    0xe1, 0x4c, 0x07,
];
const ACTIONS: usize = 0x0ab7_7bd8;
const USER: usize = 0x0ab7_a315;
const READ_OPTIONS: usize = 0x0a9b_3f50;
const LOOK_LR_HANDLE: usize = 0x0ab7_a338;
const LOOK_UD_HANDLE: usize = 0x0ab7_a33c;
const ACTION_SIZE: usize = 0x160;
const ACTION_STATE: usize = 0xd0;
const ACTION_BITS: usize = 0x158;

/// The node's fields.
const NODE_DEPS: usize = 0x0c;
const NODE_INPUT: usize = 0x38;
const NODE_OUTPUT: usize = 0x40;
const NODE_LAST_INPUT: usize = 0x50;
const NODE_LENGTH: usize = 0x80;
/// The look node's class (`0x585cb70` writes this vtable) and size (the
/// next node of the block starts 0x90 bytes later, `0x585c770`).
const NODE_VTABLE: usize = 0x065b_6550;
const NODE_SIZE: usize = 0x90;
/// Where the node sits in its look block (`0x585c770`: node `+0x340`,
/// output `+0x00`, input `+0x10`).
const NODE_IN_BLOCK: usize = 0x340;
const BLOCK_INPUT: usize = 0x10;
/// The block's fields `look_pull` (`0xe4e3d0`) derives from the node's
/// length: `[+0x8c]` = |input|², `[+0x90]` = time of the last look input
/// (`[0xabbef40]`, set when `[+0x3c0]` = node `+0x80` > 1e-6), `[+0x94]` =
/// looked now.
const BLOCK_LENGTH_SQ: usize = 0x8c;
const BLOCK_LOOK_TIME: usize = 0x90;
const BLOCK_LOOKED: usize = 0x94;

/// The follow camera's "is the player looking" test, `0xb69ce0(block,
/// cfg) -> al` (only caller the auto-center timer `0xb69a10`).
const LOOK_TEST: usize = 0x00b6_9ce0;
/// `push rsi; push rdi; sub rsp, 0x68`: whole instructions, no branch or
/// RIP-relative operand, the function's entry.
const LOOK_TEST_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x68];
/// `0xb69ce0..0xb69d08`: the prologue, `cmp byte [rdx+0x41], 1`, `cmp byte
/// [rdx+0x40], 0`, `mov al, [rcx+0x94]` (no `gs:` access in it).
const LOOK_TEST_CODE: [u8; 0x28] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x68, 0xc5, 0xf8, 0x29, 0x7c, 0x24, 0x50, 0xc5, 0xf8, 0x29, 0x74, 0x24, 0x40, 0x80,
    0x7a, 0x41, 0x01, 0x74, 0x23, 0x80, 0x7a, 0x40, 0x00, 0x0f, 0x85, 0xe4, 0x00, 0x00, 0x00, 0x8a, 0x81, 0x94, 0x00,
    0x00, 0x00,
];
/// Its call in `0xb69a10`: `mov rcx, [rsi+0x38]` (the look block); `mov
/// rdx, rbx` (the camera's settings); `call 0xb69ce0`; `test bpl, 2; jne`;
/// `test al, al; jne` (looking: the "recenter after" time moves forward).
const LOOK_TEST_CALL: usize = 0x00b6_9ab0;
const LOOK_TEST_CALL_CODE: [u8; 0x1e] = [
    0x48, 0x8b, 0x4e, 0x38, 0x48, 0x89, 0xda, 0xe8, 0x24, 0x02, 0x00, 0x00, 0x40, 0xf6, 0xc5, 0x02, 0x0f, 0x85, 0x1e,
    0x01, 0x00, 0x00, 0x84, 0xc0, 0x0f, 0x85, 0x16, 0x01, 0x00, 0x00,
];
/// The settings' mode bytes `0xb69ce0` reads.
const CFG_READS_ACTIONS: usize = 0x41;
const CFG_READS_LENGTH: usize = 0x40;

/// The auto-center timer `0xb69a10(follow)` (only caller `0xb69900`, the
/// follow camera's auto-center update; `crate::vehicle` hooks that call).
/// After its "looking" test it writes the follow weight `[follow + 0x17c]`
/// (1.0 = the camera stays where the player left it, 0 = full recenter;
/// `0xb69e10` scales both follow speeds by `1 - [+0x17c]` and `0xb6a4f0`
/// holds the heading when it is >= 0.999999) and the "recenter after" time
/// `[+0x180]`. Its own "auto-center off" branch (bit 2 of a component flag
/// at `+0x24`) writes 1.0: what the PC reference's suppression (`sil` in `0x3fd0f4`,
/// both follow springs to 0) does.
const TIMER: usize = 0x00b6_9a10;
/// `push r15; push r14; push rsi; push rdi; push rbp; push rbx`: whole
/// instructions, no branch or RIP-relative operand, the function's entry.
const TIMER_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
/// `0xb69a10..0xb69a30` (the prologue, `sub rsp, 0x48`, the xmm saves,
/// `mov rsi, rcx; mov ecx, 1`).
const TIMER_CODE: [u8; 0x20] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x48, 0xc5, 0xf8, 0x29, 0x7c, 0x24, 0x30, 0xc5,
    0xf8, 0x29, 0x74, 0x24, 0x20, 0x48, 0x89, 0xce, 0xb9, 0x01, 0x00, 0x00, 0x00,
];
/// The follow helper's class (`0x585d930` writes this vtable), its look
/// block pointer, its fields and how far they go.
const FOLLOW_VTABLE: usize = 0x065b_6630;
const FOLLOW_BLOCK: usize = 0x38;
const FOLLOW_WEIGHT: usize = 0x17c;
const FOLLOW_RECENTER_AT: usize = 0x180;
const FOLLOW_SIZE: usize = 0x188;
/// The title's "stay" weight (the value of its own auto-center-off branch).
const FOLLOW_FREE: f32 = 1.0;

/// The PC reference's mouse window after the look source stops being the mouse
/// (`0x3b6aac`: `now - cam+0x384 < meta+0x1d4`, parser default 1500 ms in
/// the metadata whose `+0x1d0` is 1000 ms; descriptor `0x39450b8` of the
/// dump, name hash `0xa9e63c96`). `LARP_MOUSE_LOOK_HOLD_MS` (0..60000)
/// overrides.
const HOLD_MS: u64 = 1500;
const HOLD_MS_MAX: u64 = 60_000;

/// What one raw count is sent as in `MOUSE_X/Y`: the PC reference's keyboard+mouse
/// update `0x263b7b8` sends the frame's Raw Input counts times `1/127`
/// (`0x330f3a8` = `0x3c010204`).
pub(crate) const UNIT: f32 = 1.0 / 127.0;

const SUMMARY_EVERY_US: u64 = 5_000_000;
/// Summaries with counts sent and the source never the mouse before the warning.
const NEVER_MOUSE_AFTER: u64 = 2;

static WANTED: LazyLock<bool> =
    LazyLock::new(|| std::env::var("LARP_NATIVE_MOUSE_LOOK").is_ok_and(|v| v.trim() == "1"));

fn env_f32(name: &str) -> Option<f32> {
    std::env::var(name)
        .ok()
        .and_then(|v| v.trim().parse::<f32>().ok())
        .filter(|v| v.is_finite() && (0.0..=SLIDER_MAX).contains(v))
}

fn env_on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v.trim() == "1")
}

/// Debug override of the title's own setting (`crate::mousesens`):
/// `LARP_MOUSE_LOOK_SENS` (both axes, look and aim) and
/// `LARP_MOUSE_LOOK_SENS_Y` (vertical; the horizontal one when unset), a
/// slider 0..20 (`t = slider * 0.05`, the PC reference's `0x3adea8`). Unset: the
/// title's `mouse*Sensitivity` members of its settings block.
static SENS: LazyLock<Option<(f32, f32)>> = LazyLock::new(|| {
    let x = env_f32("LARP_MOUSE_LOOK_SENS")?;
    Some((x, env_f32("LARP_MOUSE_LOOK_SENS_Y").unwrap_or(x)))
});
/// `LARP_MOUSE_LOOK_INVERT_Y` / `_X`: flip on top of the title's own setting.
static INVERT: LazyLock<(bool, bool)> =
    LazyLock::new(|| (env_on("LARP_MOUSE_LOOK_INVERT_X"), env_on("LARP_MOUSE_LOOK_INVERT_Y")));

static HOLD_US: LazyLock<u64> = LazyLock::new(|| {
    std::env::var("LARP_MOUSE_LOOK_HOLD_MS")
        .ok()
        .and_then(|v| v.trim().parse::<u64>().ok())
        .filter(|v| *v <= HOLD_MS_MAX)
        .unwrap_or(HOLD_MS)
        * 1000
});

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_NODE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_LOOK_TEST: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_TIMER: AtomicUsize = AtomicUsize::new(0);
/// Both follow-camera hooks are in.
static FOLLOW_LIVE: AtomicBool = AtomicBool::new(false);
static LIVE: AtomicBool = AtomicBool::new(false);

fn now_us() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_micros() as u64
}

/// `LARP_NATIVE_MOUSE_LOOK=1` was asked for.
pub fn requested() -> bool {
    *WANTED
}

/// The mouse branch is in: the mouse goes to the mapper as `MOUSE_X/Y`, not
/// to the virtual pad's right stick.
pub fn active() -> bool {
    LIVE.load(Ordering::Relaxed)
}

// ---------------------------------------------------------------------------
// Reading the look actions.
// ---------------------------------------------------------------------------

/// `{source key, value}` of one look action this frame (value uncut).
#[derive(Clone, Copy, Debug, Default)]
struct Look {
    key: u32,
    value: f32,
}

impl Look {
    fn param(self) -> u32 {
        self.key >> 8
    }
}

type ValueFn = unsafe extern "C" fn(usize, u32, u32) -> f32;

/// `[at, at + len)` is committed memory of one region, readable (and
/// writable when `write`), not a guard page (`crate::memcheck`: its kept
/// answers, a view asked again; a write only to read-write memory).
fn mapped(at: usize, len: usize, write: bool) -> bool {
    if at == 0 || len == 0 {
        return false;
    }
    if write { crate::memcheck::writable(at, len) } else { crate::memcheck::readable(at, len) }
}

/// The action behind a handle and its state, as `0x501bdd0`/`0x501bc50` find them.
fn read_look(base: usize, handle: usize) -> Option<Look> {
    if base == 0 {
        return None;
    }
    // SAFETY: globals of the image (layout checked at install by the
    // title's own readers' bytes); the action array and the frame entries
    // are the title's heap, read whole through `crate::memcheck` (checked,
    // the copy survives a page gone) before the title's reader is called on
    // the action, the way its own readers do.
    unsafe {
        let index = ((base + handle) as *const u16).read_unaligned();
        let user = ((base + handle + 2) as *const u8).read();
        let current = ((base + USER) as *const u8).read();
        if index == 0 || user == 0 || user != current {
            return None;
        }
        let actions = ((base + ACTIONS) as *const usize).read();
        if actions == 0 {
            return None;
        }
        let action = actions + usize::from(index) * ACTION_SIZE;
        let bytes: [u8; ACTION_SIZE] = crate::memcheck::read(action)?;
        if bytes[ACTION_BITS] & 2 == 0 {
            return None;
        }
        let state = action + ACTION_STATE;
        let count = u32::from_le_bytes(bytes[ACTION_STATE + 4..ACTION_STATE + 8].try_into().expect("four bytes"));
        let entries = usize::from_le_bytes(bytes[ACTION_STATE + 8..ACTION_STATE + 16].try_into().expect("eight bytes"));
        let key = if count > 0 && entries != 0 { crate::memcheck::read::<u32>(entries)? } else { 0xf000 << 8 };
        let options = ((base + READ_OPTIONS) as *const u32).read();
        let value = std::mem::transmute::<usize, ValueFn>(base + ACTION_VALUE)(state, 0, options);
        Some(Look { key, value })
    }
}

// ---------------------------------------------------------------------------
// The formula.
// ---------------------------------------------------------------------------

/// The PC reference's look-around metadata defaults (its
/// parser): mouse heading / pitch speed in degrees a second at `t` = 0 and 1.
const MOUSE_HEADING_SPEED_MIN: f32 = 250.0;
const MOUSE_HEADING_SPEED_MAX: f32 = 1080.6;
const MOUSE_PITCH_SPEED_MIN: f32 = 190.0;
const MOUSE_PITCH_SPEED_MAX: f32 = 820.0;
/// Degrees to radians (`0x3311368`) and the fixed 1/60 (`[0x39806bc]`, not
/// the frame time: "per frame at 60 Hz", so a count is a fixed angle).
const DEG_TO_RAD: f32 = 0.017_453_3;
const PER_FRAME: f32 = 1.0 / 60.0;
/// The slider: `t = clamp(slider * 0.05, 0, 1)` (`0x330f3b8` = 0.05).
const SLIDER_STEP: f32 = 0.05;
const SLIDER_MAX: f32 = 20.0;

/// Radians per raw count for `t` (0..1), horizontal and vertical.
fn rad_per_count(tx: f32, ty: f32) -> (f32, f32) {
    let h = MOUSE_HEADING_SPEED_MIN + (MOUSE_HEADING_SPEED_MAX - MOUSE_HEADING_SPEED_MIN) * tx;
    let p = MOUSE_PITCH_SPEED_MIN + (MOUSE_PITCH_SPEED_MAX - MOUSE_PITCH_SPEED_MIN) * ty;
    let k = UNIT * DEG_TO_RAD * PER_FRAME;
    (h * k, p * k)
}

/// `(heading, pitch)` in radians for one mapper update's `INPUT_LOOK_LR/UD`
/// values, as the PC reference's `0x395e18`: `x_in = -LR`, `y_in = -UD` (`0x39fb48`),
/// `delta = in * (speed_min + (speed_max - speed_min) * t) * deg_to_rad *
/// 1/60`, per axis, nothing else, with `t` per axis ([`sensitivity`]). The
/// inversion is the mapping's flag (the title's option);
/// `LARP_MOUSE_LOOK_INVERT_X/Y` flip on top.
fn angles(vx: f32, vy: f32, tx: f32, ty: f32) -> (f32, f32) {
    let (ix, iy) = *INVERT;
    let flip = |v: f32, on: bool| if on { -v } else { v };
    let speed_h = MOUSE_HEADING_SPEED_MIN + (MOUSE_HEADING_SPEED_MAX - MOUSE_HEADING_SPEED_MIN) * tx;
    let speed_p = MOUSE_PITCH_SPEED_MIN + (MOUSE_PITCH_SPEED_MAX - MOUSE_PITCH_SPEED_MIN) * ty;
    let h = -flip(vx, ix) * speed_h * DEG_TO_RAD * PER_FRAME;
    let p = -flip(vy, iy) * speed_p * DEG_TO_RAD * PER_FRAME;
    (h, p)
}

// ---------------------------------------------------------------------------
// The sensitivity: the title's settings, look or aim, third or first person.
// ---------------------------------------------------------------------------

/// `INPUT_AIM`'s handle (`0xab7a320 + 4 * 52`, the table of
/// `INPUT_LOOK_LR`/`UD`): read by `0x1b3dfc0` (`movzx eax, [0xab7a3f0]; mov
/// dl, [0xab7a3f2]`).
const AIM_HANDLE: usize = 0x0ab7_a3f0;
const AIM_REF: usize = 0x01b3_dfc0;
const AIM_REF_CODE: [u8; 0x11] = [
    0x48, 0x83, 0xec, 0x28, 0x0f, 0xb7, 0x05, 0x25, 0xc4, 0x03, 0x09, 0x8a, 0x15, 0x21, 0xc4, 0x03, 0x09,
];
/// Fallback only, while the title's camera step (`crate::mousesens`,
/// `0x9f10b0`) was not seen lately: the action held past half.
const AIM_HELD: f32 = 0.5;
/// The title's view state accessor (`larp_game::hooks::FirstPerson`): the
/// view mode at `+0x98`, 2 = first person (the title's own test).
const VIEW_STATE: usize = 0x0507_3c20;
const VIEW_STATE_CODE: [u8; 0x1d] = [
    0x48, 0x83, 0xec, 0x28, 0xe8, 0xa7, 0x00, 0x00, 0x00, 0x84, 0xc0, 0x74, 0x09, 0x48, 0x83, 0xc4, 0x28, 0xe9, 0x0a,
    0x00, 0x00, 0x00, 0x31, 0xc0, 0x48, 0x83, 0xc4, 0x28, 0xc3,
];
const VIEW_MODE_AT: usize = 0x98;
const VIEW_FIRST_PERSON: u32 = 2;
/// The aim action and the view state were found in this build.
static AIM_OK: AtomicBool = AtomicBool::new(false);
static VIEW_OK: AtomicBool = AtomicBool::new(false);

/// What the branch applied, to log a change once.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Applied {
    aiming: bool,
    first_person: bool,
    tx: f32,
    ty: f32,
    value_x: u32,
    value_y: u32,
    source: &'static str,
    aim_from: &'static str,
}
static APPLIED: Mutex<Option<Applied>> = Mutex::new(None);

fn first_person(base: usize) -> bool {
    if !VIEW_OK.load(Ordering::Relaxed) {
        return false;
    }
    // SAFETY: the title's accessor (no arguments, bytes compared at
    // install), called on the camera's thread like the title's selector;
    // the object it returns holds the view mode at +0x98.
    unsafe {
        let state = std::mem::transmute::<usize, extern "C" fn() -> usize>(base + VIEW_STATE)();
        state != 0 && ((state + VIEW_MODE_AT) as *const u32).read_unaligned() == VIEW_FIRST_PERSON
    }
}

/// `t` (0..1) per axis for this mapper update: the title's
/// `mouse{Horizontal,Vertical}LookSensitivity`, or while the title's camera
/// applies its aim pair `mouseAim{Horizontal,Vertical}Sensitivity`, of
/// `thirdPerson` or, in the
/// first-person view, `firstPerson` (`crate::mousesens`);
/// `LARP_MOUSE_LOOK_SENS` overrides. A change is logged.
fn sensitivity(base: usize) -> (f32, f32) {
    // The title's camera picks the aim pair itself (`crate::mousesens`,
    // `0x9f10b0`); `INPUT_AIM` only while no camera step was seen lately.
    let (aiming, aim_from) = match crate::mousesens::camera_aiming() {
        Some(a) => (a, "the title's camera (0x9f10b0 metadata)"),
        None => (
            AIM_OK.load(Ordering::Relaxed) && read_look(base, AIM_HANDLE).is_some_and(|a| a.value > AIM_HELD),
            "INPUT_AIM (no camera step seen)",
        ),
    };
    let fp = first_person(base);
    let applied = match *SENS {
        Some((sx, sy)) => Applied {
            aiming,
            first_person: fp,
            tx: (sx * SLIDER_STEP).clamp(0.0, 1.0),
            ty: (sy * SLIDER_STEP).clamp(0.0, 1.0),
            value_x: sx as u32,
            value_y: sy as u32,
            source: "LARP_MOUSE_LOOK_SENS (debug override)",
            aim_from,
        },
        None => {
            let s = crate::mousesens::t(aiming, fp);
            Applied {
                aiming,
                first_person: fp,
                tx: s.tx,
                ty: s.ty,
                value_x: s.value_x,
                value_y: s.value_y,
                source: if s.from_title {
                    "the title's settings block"
                } else if crate::mousesens::active() {
                    "the parser's default (block not read yet)"
                } else {
                    "the parser's default (mousesens not placed)"
                },
                aim_from,
            }
        }
    };
    let mut last = APPLIED.lock().unwrap_or_else(|e| e.into_inner());
    if last.as_ref() != Some(&applied) {
        *last = Some(applied);
        drop(last);
        let (kx, ky) = rad_per_count(applied.tx, applied.ty);
        tracing::info!(
            aiming,
            first_person = fp,
            setting = %format!(
                "{}.mouse{}",
                if fp { "firstPerson" } else { "thirdPerson" },
                if aiming { "Aim{Horizontal,Vertical}Sensitivity" } else { "{Horizontal,Vertical}LookSensitivity" }
            ),
            value_x = applied.value_x,
            value_y = applied.value_y,
            t_x = applied.tx,
            t_y = applied.ty,
            rad_per_count_x = kx,
            rad_per_count_y = ky,
            source = applied.source,
            aim_from,
            frame = larp_gpu::frame::current(),
            "mouse look: sensitivity applied to the camera"
        );
    }
    (applied.tx, applied.ty)
}

/// The PC reference's `0x4162b0`: the source key's class is keyboard, mouse or cursor.
fn mouse_class(key: u32) -> bool {
    matches!(key & 0x0ff0_0000, 0 | 0x0010_0000 | 0x0020_0000)
}

// ---------------------------------------------------------------------------
// The node detour.
// ---------------------------------------------------------------------------

type NodeFn = unsafe extern "C" fn(usize);

#[derive(Default)]
struct Window {
    mouse_calls: u64,
    pad_calls: u64,
    mixed_calls: u64,
    repeat_calls: u64,
    nodes: Vec<usize>,
    out_h: f64,
    out_p: f64,
    /// The node's input (the look channels) against the cut action values.
    channel_gap: f32,
    last_block: usize,
    /// Calls that wrote a non-zero input length (`+0x80`), and its maximum.
    length_calls: u64,
    max_length: f32,
}

static WINDOW: LazyLock<Mutex<Window>> = LazyLock::new(|| Mutex::new(Window::default()));
/// `(node, mapper update)` each node last took the mouse of.
static TAKEN: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
static FIRST_MOUSE: AtomicBool = AtomicBool::new(false);
static EVER_MOUSE: AtomicBool = AtomicBool::new(false);

/// In place of `NODE_UPDATE`.
unsafe extern "C" fn node_hook(node: usize) {
    let mouse = {
        let _timed = crate::memcheck::timed(crate::memcheck::Hook::MouseLook);
        // SAFETY: the title's node, as the title passes it.
        unsafe { mouse_branch(node) }
    };
    if mouse {
        return;
    }
    let original = ORIGINAL_NODE.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached.
    unsafe { std::mem::transmute::<usize, NodeFn>(original)(node) };
}

/// Writes the node's output for the mouse and says so; `false`: the title's code.
///
/// # Safety
/// `node` is a live look node of the title (`0xe4e680`'s argument).
unsafe fn mouse_branch(node: usize) -> bool {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || node == 0 || !mapped(node, NODE_SIZE, true) {
        return false;
    }
    // SAFETY: the node's fields, committed and writable (VirtualQuery).
    let (vtable, deps, input, output) = unsafe {
        (
            (node as *const usize).read(),
            ((node + NODE_DEPS) as *const u32).read(),
            ((node + NODE_INPUT) as *const usize).read(),
            ((node + NODE_OUTPUT) as *const usize).read(),
        )
    };
    // The class (the look node's vtable) and the place in its look block
    // (`0x585c770`) before any write.
    if vtable != base + NODE_VTABLE
        || deps == 0
        || output != node.wrapping_sub(NODE_IN_BLOCK)
        || input != output + BLOCK_INPUT
        || !mapped(output, 0x20, true)
    {
        return false;
    }
    let (Some(lr), Some(ud)) = (read_look(base, LOOK_LR_HANDLE), read_look(base, LOOK_UD_HANDLE)) else {
        return false;
    };
    let lr_mouse = mouse_class(lr.key);
    let ud_mouse = mouse_class(ud.key);
    let mut w = WINDOW.lock().unwrap_or_else(|e| e.into_inner());
    if !lr_mouse && !ud_mouse {
        w.pad_calls += 1;
        return false;
    }
    if !lr_mouse || !ud_mouse {
        // One axis from the pad: the PC reference takes the mouse branch for both.
        w.mixed_calls += 1;
    }
    // One mapper update's value once per node.
    let update = crate::nativekbm::mapper_updates();
    let repeat = {
        let mut taken = TAKEN.lock().unwrap_or_else(|e| e.into_inner());
        match taken.iter_mut().find(|(n, _)| *n == node) {
            Some((_, at)) if *at == update => true,
            Some((_, at)) => {
                *at = update;
                false
            }
            None => {
                if taken.len() >= 32 {
                    taken.remove(0);
                }
                taken.push((node, update));
                false
            }
        }
    };
    let (vx, vy) = (lr.value, ud.value);
    let (h, p) = if repeat {
        (0.0, 0.0)
    } else {
        let (tx, ty) = sensitivity(base);
        angles(vx, vy, tx, ty)
    };
    // The PC reference's `0x3f87a4`: `this+0x60 = sqrt(x² + y²)` around the mouse
    // branch, the "looked" input length. Here the node's `+0x80`, from which
    // `look_pull` stamps `[block + 0x90]` and sets `[block + 0x94]`.
    let length = (vx * vx + vy * vy).sqrt();
    let length = if length.is_finite() { length } else { 0.0 };
    // SAFETY: the node's input vector and output (16 bytes each, the title's
    // own `vmovaps` targets, checked writable) and its state fields (inside
    // the node's 0x90 bytes, checked writable); the camera's own thread
    // (the title calls the node from its camera update).
    let (cx, cy) = unsafe {
        let c = input as *const f32;
        let (cx, cy) = (c.read(), c.add(1).read());
        (output as *mut [f32; 4]).write([h, p, 0.0, 0.0]);
        ((node + NODE_LAST_INPUT) as *mut [f32; 4]).write([0.0; 4]);
        ((node + NODE_LENGTH) as *mut [f32; 4]).write([length, 0.0, 0.0, 0.0]);
        (cx, cy)
    };
    if length > 0.0 {
        w.length_calls += 1;
        w.max_length = w.max_length.max(length);
    }
    if repeat {
        w.repeat_calls += 1;
    } else {
        w.mouse_calls += 1;
        w.out_h += f64::from(h);
        w.out_p += f64::from(p);
    }
    if !w.nodes.contains(&node) && w.nodes.len() < 16 {
        w.nodes.push(node);
    }
    w.last_block = output;
    let gap = (cx - vx.clamp(-1.0, 1.0)).abs().max((cy - vy.clamp(-1.0, 1.0)).abs());
    if gap > w.channel_gap {
        w.channel_gap = gap;
    }
    drop(w);
    EVER_MOUSE.store(true, Ordering::Relaxed);
    if !FIRST_MOUSE.swap(true, Ordering::Relaxed) {
        tracing::info!(
            node = format_args!("{node:#x}"),
            block = format_args!("{output:#x}"),
            lr_source = %param_label(lr.param()),
            lr_key = format_args!("{:#010x}", lr.key),
            lr_value = lr.value,
            ud_source = %param_label(ud.param()),
            ud_key = format_args!("{:#010x}", ud.key),
            ud_value = ud.value,
            channel_x = cx,
            channel_y = cy,
            heading = h,
            pitch = p,
            frame = larp_gpu::frame::current(),
            "mouse look: first look input from the mouse: the node takes the PC reference mouse formula (no curve, no frame time, no damping)"
        );
    }
    true
}

// ---------------------------------------------------------------------------
// The follow camera's auto-center: the PC reference's mouse window put back.
// ---------------------------------------------------------------------------

type LookTestFn = unsafe extern "C" fn(usize, usize) -> u8;
type TimerFn = unsafe extern "C" fn(usize);

/// The PC reference's `0x3b6aac` second test: the last update with the mouse as the
/// look source (`cam+0x384`, `0x3fbda0`) is less than `hold_us` old.
fn within_hold(now_us: u64, last_mouse_us: u64, hold_us: u64) -> bool {
    last_mouse_us != 0 && now_us >= last_mouse_us && now_us - last_mouse_us < hold_us
}

/// When the look source was last the mouse class (0 = never), in [`now_us`].
static LAST_MOUSE_US: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// Set by the look test inside one `0xb69a10` call: the mouse holds the
    /// camera this update.
    static HELD_THIS_CALL: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Default)]
struct FollowWindow {
    tests: u64,
    /// The title said "looking" by itself (`[block + 0x94]`, `+0x8c` or the actions).
    title_looked: u64,
    /// The look source was the mouse class this update.
    mouse_source: u64,
    /// Held by the mouse window only (source no longer the mouse).
    window_only: u64,
    /// The title would have let the camera recenter; the mouse held it.
    held: u64,
    /// The weight `[+0x17c]` the title wrote below 1 and we set to 1.
    weight_raised: u64,
    min_title_weight: f32,
    /// Neither: the title's own auto-center ran.
    free: u64,
    cfg_mode: &'static str,
    last_block: usize,
    last_follow: usize,
}

static FOLLOW_WINDOW: LazyLock<Mutex<FollowWindow>> = LazyLock::new(|| Mutex::new(FollowWindow::default()));
static FIRST_HOLD: AtomicBool = AtomicBool::new(false);
/// The hold state of the last test, to log the release once.
static WAS_HELD: AtomicBool = AtomicBool::new(false);

/// The look source of `INPUT_LOOK_LR` or `_UD` is the keyboard, mouse or
/// cursor class (the PC reference's `0x4162b0`: one axis is enough).
fn look_source_is_mouse(base: usize) -> (bool, Option<Look>) {
    let lr = read_look(base, LOOK_LR_HANDLE);
    let ud = read_look(base, LOOK_UD_HANDLE);
    let mouse = lr.is_some_and(|l| mouse_class(l.key)) || ud.is_some_and(|l| mouse_class(l.key));
    (mouse, lr)
}

/// In place of `LOOK_TEST` (`rcx` = look block, `rdx` = camera settings).
unsafe extern "C" fn look_test_hook(block: usize, cfg: usize) -> u8 {
    let original = ORIGINAL_LOOK_TEST.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's own arguments.
    let looked = unsafe { std::mem::transmute::<usize, LookTestFn>(original)(block, cfg) } & 1 != 0;
    let _timed = crate::memcheck::timed(crate::memcheck::Hook::MouseLook);
    let base = BASE.load(Ordering::Acquire);
    let now = now_us();
    let (mouse, lr) = look_source_is_mouse(base);
    if mouse {
        LAST_MOUSE_US.store(now, Ordering::Relaxed);
    }
    let held = mouse || within_hold(now, LAST_MOUSE_US.load(Ordering::Relaxed), *HOLD_US);
    HELD_THIS_CALL.with(|c| c.set(held));
    let cfg_bytes = if cfg == 0 { None } else { crate::memcheck::read::<[u8; 0x48]>(cfg) };
    let cfg_mode = if let Some(c) = cfg_bytes {
        let (actions, length) = (c[CFG_READS_ACTIONS], c[CFG_READS_LENGTH]);
        match (actions, length) {
            (1, _) => "the ped's look actions (cfg+0x41)",
            (_, 0) => "[block+0x94] looked now (cfg+0x40 = 0)",
            _ => "[block+0x8c] input length (cfg+0x40)",
        }
    } else {
        "settings not readable"
    };
    {
        let mut w = FOLLOW_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        if w.tests == 0 {
            w.min_title_weight = FOLLOW_FREE;
        }
        w.tests += 1;
        w.title_looked += u64::from(looked);
        w.mouse_source += u64::from(mouse);
        w.window_only += u64::from(held && !mouse);
        w.held += u64::from(held && !looked);
        w.free += u64::from(!held && !looked);
        w.cfg_mode = cfg_mode;
        w.last_block = block;
    }
    if held && !FIRST_HOLD.swap(true, Ordering::Relaxed) {
        let (time, flag, length_sq) = if mapped(block, 0x98, false) {
            // SAFETY: committed, readable (VirtualQuery).
            unsafe {
                (
                    ((block + BLOCK_LOOK_TIME) as *const u32).read(),
                    ((block + BLOCK_LOOKED) as *const u8).read(),
                    ((block + BLOCK_LENGTH_SQ) as *const f32).read(),
                )
            }
        } else {
            (0, 0, 0.0)
        };
        tracing::info!(
            block = format_args!("{block:#x}"),
            cfg = format_args!("{cfg:#x}"),
            cfg_mode,
            title_looked = looked,
            mouse_source = mouse,
            lr_source = %lr.map_or_else(|| "no action".to_owned(), |l| param_label(l.param())),
            block_last_look_ms = time,
            block_looked_now = flag,
            block_length_sq = length_sq,
            hold_ms = *HOLD_US / 1000,
            frame = larp_gpu::frame::current(),
            "mouse look: the follow camera's auto-center is held by the mouse (the PC reference 0x3fbda0/0x3b6aac at 0xb69ce0): the camera stays where the player left it"
        );
    }
    if WAS_HELD.swap(held, Ordering::Relaxed) && !held {
        tracing::info!(
            hold_ms = *HOLD_US / 1000,
            frame = larp_gpu::frame::current(),
            "mouse look: the look source left the mouse and the PC reference window ran out: the title's own auto-center (its delay, then its follow speed) is back"
        );
    }
    u8::from(looked || held)
}

/// In place of `TIMER` (`rcx` = the follow helper).
unsafe extern "C" fn timer_hook(follow: usize) {
    HELD_THIS_CALL.with(|c| c.set(false));
    let original = ORIGINAL_TIMER.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached.
    unsafe { std::mem::transmute::<usize, TimerFn>(original)(follow) };
    if !HELD_THIS_CALL.with(|c| c.replace(false)) {
        return;
    }
    let _timed = crate::memcheck::timed(crate::memcheck::Hook::MouseLook);
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || !mapped(follow, FOLLOW_SIZE, true) {
        return;
    }
    // SAFETY: committed and writable for the helper's 0x188 bytes
    // (VirtualQuery); the class is checked before the write, which happens
    // on the camera's own thread right after the title's update of it.
    unsafe {
        if (follow as *const usize).read() != base + FOLLOW_VTABLE {
            return;
        }
        let block = ((follow + FOLLOW_BLOCK) as *const usize).read();
        let weight = (follow + FOLLOW_WEIGHT) as *mut f32;
        let title = weight.read();
        let raised = title < FOLLOW_FREE;
        if raised {
            weight.write(FOLLOW_FREE);
        }
        let mut w = FOLLOW_WINDOW.lock().unwrap_or_else(|e| e.into_inner());
        if raised {
            w.weight_raised += 1;
        }
        w.min_title_weight = w.min_title_weight.min(title);
        w.last_follow = follow;
        w.last_block = block;
    }
}

/// The follow camera's ~5 s summary (from [`tick`]).
fn follow_summary() {
    if !FOLLOW_LIVE.load(Ordering::Relaxed) {
        return;
    }
    let w = std::mem::take(&mut *FOLLOW_WINDOW.lock().unwrap_or_else(|e| e.into_inner()));
    let (time, flag) = if mapped(w.last_block, 0x98, false) {
        // SAFETY: committed, readable (VirtualQuery).
        unsafe { (((w.last_block + BLOCK_LOOK_TIME) as *const u32).read(), ((w.last_block + BLOCK_LOOKED) as *const u8).read()) }
    } else {
        (0, 0)
    };
    let (weight, recenter_at) = if mapped(w.last_follow, FOLLOW_SIZE, false) {
        // SAFETY: committed, readable (VirtualQuery).
        unsafe {
            (
                ((w.last_follow + FOLLOW_WEIGHT) as *const f32).read(),
                ((w.last_follow + FOLLOW_RECENTER_AT) as *const u32).read(),
            )
        }
    } else {
        (0.0, 0)
    };
    tracing::info!(
        frame = larp_gpu::frame::current(),
        tests = w.tests,
        title_looked = w.title_looked,
        mouse_source = w.mouse_source,
        window_only = w.window_only,
        held_by_mouse = w.held,
        weight_raised = w.weight_raised,
        min_title_weight = w.min_title_weight,
        title_free = w.free,
        cfg_mode = w.cfg_mode,
        block_last_look_ms = time,
        block_looked_now = flag,
        follow_weight = weight,
        recenter_after_ms = recenter_at,
        hold_ms = *HOLD_US / 1000,
        "mouse look: follow camera auto-center, the last ~5 s (held_by_mouse = updates the title would have recentered and the mouse kept the camera free; title_free = the title's own auto-center ran)"
    );
}

// ---------------------------------------------------------------------------
// What the device sent, and the summary (from the mapper's tick).
// ---------------------------------------------------------------------------

static SENT_X: AtomicI64 = AtomicI64::new(0);
static SENT_Y: AtomicI64 = AtomicI64::new(0);
static SENT_UPDATES: AtomicU64 = AtomicU64::new(0);
static SENT_EVENTS: AtomicU64 = AtomicU64::new(0);
static SENT_ZEROS: AtomicU64 = AtomicU64::new(0);
static MAX_VALUE_BITS: AtomicU64 = AtomicU64::new(0);
static NEXT_SUMMARY_US: AtomicU64 = AtomicU64::new(0);
static NEVER_MOUSE_SUMMARIES: AtomicU64 = AtomicU64::new(0);

/// `crate::nativekbm` sent this mapper update's counts (`events`: how many
/// `MOUSE_X/Y` events went out, `zero`: one of them was the 0 after motion).
pub(crate) fn note_sent(dx: i32, dy: i32, events: u32, zero: bool) {
    SENT_UPDATES.fetch_add(1, Ordering::Relaxed);
    SENT_X.fetch_add(i64::from(dx), Ordering::Relaxed);
    SENT_Y.fetch_add(i64::from(dy), Ordering::Relaxed);
    SENT_EVENTS.fetch_add(u64::from(events), Ordering::Relaxed);
    if zero {
        SENT_ZEROS.fetch_add(1, Ordering::Relaxed);
    }
    let v = (dx.unsigned_abs().max(dy.unsigned_abs()) as f32 * UNIT).to_bits() as u64;
    MAX_VALUE_BITS.fetch_max(v, Ordering::Relaxed);
}

/// Each mapper update (`crate::nativekbm`'s tick): the summary every ~5 s.
pub(crate) fn tick() {
    if !active() {
        return;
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
    let base = BASE.load(Ordering::Acquire);
    let lr = read_look(base, LOOK_LR_HANDLE);
    let ud = read_look(base, LOOK_UD_HANDLE);
    let w = std::mem::take(&mut *WINDOW.lock().unwrap_or_else(|e| e.into_inner()));
    let (zoom, mult) = if w.last_block != 0 {
        // SAFETY: the block the node last wrote (the look block: `+0x20`,
        // `+0x30` are the title's multipliers after the node).
        unsafe {
            let b = w.last_block as *const f32;
            ([b.add(12).read(), b.add(13).read()], [b.add(8).read(), b.add(9).read()])
        }
    } else {
        ([0.0; 2], [0.0; 2])
    };
    let sent_x = SENT_X.swap(0, Ordering::Relaxed);
    let sent_y = SENT_Y.swap(0, Ordering::Relaxed);
    let label = |l: Option<Look>| l.map_or_else(|| "no action".to_owned(), |l| param_label(l.param()));
    tracing::info!(
        frame = larp_gpu::frame::current(),
        counts_x = sent_x,
        counts_y = sent_y,
        updates = SENT_UPDATES.swap(0, Ordering::Relaxed),
        events = SENT_EVENTS.swap(0, Ordering::Relaxed),
        zeros = SENT_ZEROS.swap(0, Ordering::Relaxed),
        max_value = f32::from_bits(MAX_VALUE_BITS.swap(0, Ordering::Relaxed) as u32),
        angle_x_rad = w.out_h,
        angle_y_rad = w.out_p,
        angle_x_deg = w.out_h.to_degrees(),
        angle_y_deg = w.out_p.to_degrees(),
        mouse_calls = w.mouse_calls,
        pad_calls = w.pad_calls,
        mixed_calls = w.mixed_calls,
        repeat_calls = w.repeat_calls,
        nodes = w.nodes.len(),
        lr_source = %label(lr),
        ud_source = %label(ud),
        lr_value = lr.map_or(0.0, |l| l.value),
        ud_value = ud.map_or(0.0, |l| l.value),
        channel_gap = w.channel_gap,
        length_calls = w.length_calls,
        max_length = w.max_length,
        zoom_x = zoom[0],
        zoom_y = zoom[1],
        mult_x = mult[0],
        mult_y = mult[1],
        sens = %APPLIED.lock().unwrap_or_else(|e| e.into_inner()).map_or("none yet".to_owned(), |a| format!(
            "{} {}: {}/{} t {:.2}/{:.2} ({})",
            if a.first_person { "first person" } else { "third person" },
            if a.aiming { "aim" } else { "look" },
            a.value_x,
            a.value_y,
            a.tx,
            a.ty,
            a.source
        )),
        "mouse look: the last ~5 s (counts sent as MOUSE_X/Y, angle the node gave, current source of INPUT_LOOK_LR/UD)"
    );
    follow_summary();
    if (sent_x != 0 || sent_y != 0) && !EVER_MOUSE.load(Ordering::Relaxed) {
        let n = NEVER_MOUSE_SUMMARIES.fetch_add(1, Ordering::Relaxed) + 1;
        if n >= NEVER_MOUSE_AFTER && n <= NEVER_MOUSE_AFTER + 3 {
            tracing::warn!(
                summaries = n,
                lr_source = %label(lr),
                lr_key = format_args!("{:#010x}", lr.map_or(0, |l| l.key)),
                ud_source = %label(ud),
                "mouse look: mouse counts were sent but INPUT_LOOK_LR/UD never had MOUSE_X/Y as their source (mapping missing, context off, or the camera does not read these actions)"
            );
        }
    }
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

/// Places the follow camera's mouse window (the look test and the timer),
/// both or none, after the node detour.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
unsafe fn install_follow(base: usize) {
    let checks: [(&str, usize, &[u8]); 3] = [
        ("b69ce0 (follow camera look test)", LOOK_TEST, &LOOK_TEST_CODE),
        ("b69ab0 (its call in the auto-center timer)", LOOK_TEST_CALL, &LOOK_TEST_CALL_CODE),
        ("b69a10 (auto-center timer)", TIMER, &TIMER_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "mouse look: not build 1.0.2.1's code: the follow camera keeps recentering behind the player with the mouse"
        );
        return;
    }
    if [NODE_VTABLE, FOLLOW_VTABLE].iter().any(|&vt| vt + 8 > image_size(base)) {
        tracing::warn!("mouse look: the image is too small for build 1.0.2.1: no follow camera hook");
        return;
    }
    LazyLock::force(&HOLD_US);
    // SAFETY: the caller's promise; both prologues are whole instructions
    // without branches or RIP-relative operands, at the functions' entries.
    let placed = unsafe {
        larp_loader::detour(base + LOOK_TEST, &LOOK_TEST_PROLOGUE, &[], look_test_hook as *const () as usize, &ORIGINAL_LOOK_TEST)
            .and_then(|()| {
                larp_loader::detour(base + TIMER, &TIMER_PROLOGUE, &[], timer_hook as *const () as usize, &ORIGINAL_TIMER)
            })
    };
    match placed {
        Ok(()) => {
            FOLLOW_LIVE.store(true, Ordering::Release);
            tracing::info!(
                look_test = format_args!("{:#x}", PREFERRED + LOOK_TEST),
                timer = format_args!("{:#x}", PREFERRED + TIMER),
                hold_ms = *HOLD_US / 1000,
                "mouse look: follow camera mouse window placed (the PC reference 0x3fbda0/0x3b6aac): while INPUT_LOOK_LR/UD come from the mouse, and hold_ms after, the auto-center does not pull the camera behind the player; with the pad the title's delay and follow speed stay"
            );
        }
        Err(e) => {
            // A half-placed pair: the look test alone only says "looking"
            // (harmless); the timer alone does nothing without it.
            tracing::warn!(error = %e, "mouse look: follow camera hook not placed (the camera keeps recentering with the mouse)");
        }
    }
}

/// Places the node detour when `LARP_NATIVE_MOUSE_LOOK=1`, the switches it
/// needs are on and every byte used is build 1.0.2.1's.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !*WANTED {
        return;
    }
    let mouse_camera = crate::mousehook::wanted();
    let missing: Vec<&str> = [
        (!crate::menumappings::requested(), "LARP_MENU_MAPPINGS=1"),
        (!crate::nativekbm::requested(), "LARP_NATIVE_KBM=1"),
        (!crate::nativekbm::mouse_requested(), "LARP_NATIVE_KBM_MOUSE=1"),
    ]
    .into_iter()
    .filter_map(|(m, what)| m.then_some(what))
    .collect();
    if !missing.is_empty() || mouse_camera {
        tracing::warn!(
            missing = %missing.join(", "),
            direct_camera_on = mouse_camera,
            "mouse look: LARP_NATIVE_MOUSE_LOOK needs the native mouse path and the direct camera off (leave LARP_MOUSE_CAMERA unset or set it to stick): not placed (the mouse stays on the right stick)"
        );
        return;
    }
    let checks: [(&str, usize, &[u8]); 4] = [
        ("a050a0 (look node update)", NODE_UPDATE, &NODE_CODE),
        ("4db8640 (action value)", ACTION_VALUE, &ACTION_VALUE_CODE),
        ("3000fd4 (action reader refs)", READER_REF, &READER_REF_CODE),
        ("36ac1b0 (look handle refs)", LOOK_REF, &LOOK_REF_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "mouse look: not build 1.0.2.1's code: no mouse branch (the mouse stays on the right stick)"
        );
        return;
    }
    if [ACTIONS + 8, LOOK_UD_HANDLE + 4, READ_OPTIONS + 4].iter().any(|&end| end > image_size(base)) {
        tracing::warn!("mouse look: the image is too small for build 1.0.2.1: no hook");
        return;
    }
    BASE.store(base, Ordering::Release);
    LazyLock::force(&SENS);
    // SAFETY: the caller's promise; the prologue is whole instructions
    // without branches or RIP-relative operands, at the function's entry.
    match unsafe {
        larp_loader::detour(base + NODE_UPDATE, &NODE_PROLOGUE, &[], node_hook as *const () as usize, &ORIGINAL_NODE)
    } {
        Ok(()) => {
            LIVE.store(true, Ordering::Release);
            let aim = bytes_match(base, AIM_REF, &AIM_REF_CODE) && AIM_HANDLE + 4 <= image_size(base);
            let view = bytes_match(base, VIEW_STATE, &VIEW_STATE_CODE);
            AIM_OK.store(aim, Ordering::Release);
            VIEW_OK.store(view, Ordering::Release);
            if !aim || !view {
                tracing::warn!(
                    aim_action = aim,
                    view_state = view,
                    "mouse look: INPUT_AIM (1b3dfc0) or the view state (5073c20) is not build 1.0.2.1's: the look pair / third person is used"
                );
            }
            let (ix, iy) = *INVERT;
            let sens = SENS.map(|(sx, sy)| (sx, sy, rad_per_count((sx * SLIDER_STEP).clamp(0.0, 1.0), (sy * SLIDER_STEP).clamp(0.0, 1.0))));
            tracing::info!(
                at = format_args!("{:#x}", PREFERRED + NODE_UPDATE),
                unit = UNIT,
                sens_override = ?sens,
                invert_x = ix,
                invert_y = iy,
                aim_action = aim,
                view_state = view,
                "mouse look: hook placed on the look node (LARP_NATIVE_MOUSE_LOOK=1): INPUT_LOOK_LR/UD <- MOUSE_X/Y, the mouse branch of the PC reference when the source is the mouse; the right stick no longer gets the mouse; sensitivity from the title's settings (mouse sens)"
            );
            // SAFETY: the caller's promise (no title thread yet).
            unsafe { install_follow(base) };
            // SAFETY: the caller's promise (no title thread yet).
            unsafe { crate::mousesens::install(base) };
        }
        Err(e) => tracing::warn!(error = %e, "mouse look: node hook not placed (the mouse stays on the right stick)"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hold_window_is_the_pc_references() {
        let hold = HOLD_MS * 1000;
        // Never on the mouse: the title's auto-center.
        assert!(!within_hold(10_000_000, 0, hold));
        // Mouse this update and up to the window.
        assert!(within_hold(10_000_000, 10_000_000, hold));
        assert!(within_hold(10_000_000 + hold - 1, 10_000_000, hold));
        // The window ran out.
        assert!(!within_hold(10_000_000 + hold, 10_000_000, hold));
        // A stamp from the future (another thread) is not a hold.
        assert!(!within_hold(5, 10, hold));
    }

    #[test]
    fn mouse_class_is_the_pc_references_0x4162b0() {
        assert!(mouse_class(0x100a << 8)); // MOUSE_X
        assert!(mouse_class(0x2001 << 8)); // CURSOR_Y
        assert!(mouse_class(0x0d << 8)); // KEY_RETURN (keyboard)
        assert!(!mouse_class(0x3000 << 8)); // PAD_*
    }

    #[test]
    fn node_sits_in_its_block() {
        // `0x585c770`: node +0x340, its input pointer the block's +0x10, and
        // `look_pull` reads the length at block +0x3c0 = node +0x80.
        assert_eq!(NODE_IN_BLOCK + NODE_LENGTH, 0x3c0);
        assert!(NODE_LENGTH + 0x10 <= NODE_SIZE);
        assert!(FOLLOW_RECENTER_AT + 4 <= FOLLOW_SIZE);
    }
}
