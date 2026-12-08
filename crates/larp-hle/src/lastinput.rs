//! The title's "last input" (the device in use) follows the keyboard and
//! mouse again, as the PC reference's `IS_USING_KEYBOARD_AND_MOUSE`: the last device
//! with real input wins (build
//! 1.0.2.1, RVAs from the preferred base `0x140000000`). On with the engine's
//! keyboard+mouse device (`LARP_NATIVE_KBM=1`, `crate::nativekbm`);
//! `LARP_LAST_INPUT=0` leaves the title's alone.
//!
//! Read from the 1.0.2.1 binary for this module:
//! - `[0x9ab14c0]` is the input system's last input `{param << 8 | device}`.
//!   The console build writes it once (`0x439e080`: `0xf000ff`, no source,
//!   no device) and never again: no code stores to it per event (all the
//!   other references read it: `0x2232ff0`, `0x41c5af0`, `0xee8e30`...). The
//!   PC branch that kept it up to date is gone.
//! - Every frame `0x2232ff0` (the mapper's update, under its lock) copies the
//!   device in use `[0xab7b114]` to `[0xab7b118]`, then `[0x9ab14c0]` to
//!   `[0xab7b114]`, and `0x4a90f0` puts the previous one back when the new
//!   one is not valid (`0x52b36c0`: device byte < 0x20 with an entry in the
//!   device list `0x9ab14c8`, and a source other than `0xf000`).
//! - The only other writer: `0x2232bb0` (attaching the user's pad) calls
//!   `0x5935350`, which sets `[0xab7b114]` to `{PAD_LUP << 8 | pad}` when it
//!   is not valid. So the device in use is the pad from the start, for good:
//!   `0x85ea30` (the title's icon set, the "controller" event), the
//!   keyboard picture of the Controls screen and the mouse rows all read it.
//!
//! What this module does (the code bytes of 1.0.2.1 compared first; another
//! build gets no hook and a warning):
//! - A detour on the mapper's listener `0x41c94d0(mapper, event)` (every
//!   device's events, `{u32 param << 8 | device, u32 flags (4 pressed),
//!   u32, f32 value}`): after the title's own handling, a real input (a key
//!   or button pressed, the mouse moved or turned, a stick or trigger past
//!   half way) from a device of the list writes its `{param << 8 | device}`
//!   to `[0x9ab14c0]`, which the title's next update makes the device in use
//!   (as the PC build's own update did). A pad input counts only when it can
//!   only be a real pad: the keyboard's stand-in pad presses nothing for the
//!   keyboard and the mouse any more (step N5, `crate::keymap::pad_keys_off`,
//!   the device's own mouse, the camera's mouse branch), or a host pad
//!   pressed something in the last 0.3 s (`gameinput::host_pad_recent`).
//!   The pad stays attached (the player's identity), nothing else changes.
//! - No host pad at start (XInput or PlayStation): once the keyboard+mouse
//!   device is attached, `[0x9ab14c0]` is set to it (`{CURSOR_X << 8 |
//!   device}`) while it still holds the title's "none": the game starts on
//!   the keyboard and mouse, as the PC reference without a pad.
//! - Besides the title's value, the kind of the device of the last real
//!   input is published ([`last_device_is_keyboard`], also for the stand-in
//!   pad's echo, which the value leaves out): the prompts'
//!   `LARP_PROMPT_DEVICE=auto` follows it (`crate::prompticons`), decided at
//!   every prompt, so the icons switch with the device. The title's value
//!   takes every real pad input (a stick held past half way is one, as on
//!   the console); the prompts' device takes a pad's stick axis only when the
//!   pad already has it or the keyboard and mouse have been quiet for
//!   [`KEYBOARD_HOLD_US`]: a look input must not flip every prompt to the
//!   pad's while the player is on the keyboard and mouse.
//!
//! Only the title's own `u32` at `0x9ab14c0` (in `.data`; its initialiser
//! and the copy that reads it are compared) is written; the event is read.
//! GPL-3.0, like the other input modules (Darner's mouse handling, TrustNo1).

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::LazyLock;

use crate::inputnames::param_label;

const PREFERRED: usize = 0x1_4000_0000;

/// The mapper's listener (`rcx` = mapper, `rdx` = event), detoured.
const LISTENER: usize = 0x041c_94d0;
/// `push rsi; push rdi; push rbx; sub rsp, 0x20`.
const LISTENER_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20];
const LISTENER_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x71, 0x08, 0x48, 0x89, 0xcb, 0x48, 0x89,
    0xd7, 0x48, 0x89, 0xf1, 0xe8, 0x57, 0xb6, 0xe3, 0xfb, 0x8b, 0x83, 0xc0, 0x26, 0x00, 0x00, 0x85,
];
/// The input system's last input (written once by the title).
const LAST_INPUT: usize = 0x09ab_14c0;
/// `mov [rip -> 0x9ab14c0], edi` in `0x439e080` (the only write: `0xf000ff`).
const LAST_INPUT_INIT: usize = 0x0439_e0ba;
const LAST_INPUT_INIT_CODE: [u8; 6] = [0x89, 0x3d, 0x00, 0x34, 0x71, 0x05];
/// `0x2232ff0`: `mov ecx, [0x9ab14c0]; mov [0xab7b118], eax; mov [0xab7b114], ecx`.
const COPY: usize = 0x0223_3021;
const COPY_CODE: [u8; 0x12] = [
    0x8b, 0x0d, 0x99, 0xe4, 0x87, 0x07, 0x89, 0x05, 0xeb, 0x80, 0x94, 0x08, 0x89, 0x0d, 0xe1, 0x80, 0x94, 0x08,
];
/// The device in use the title copies it to.
const IN_USE: usize = 0x0ab7_b114;
/// The device list (32 pointers) and the keyboard+mouse device.
const DEVICES: usize = 0x09ab_14c8;
const KBM_DEVICE: usize = 0x09ab_1bc0;
/// The title's "no input": no source, no device.
const NONE: u32 = 0x00f0_00ff;
const PRESSED: u32 = 4;
const CURSOR_X: u32 = 0x2000;
const PAST_HALF: f32 = 0.5;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The host had a pad (XInput or PlayStation) when the hook was placed.
static HOST_PAD: AtomicBool = AtomicBool::new(false);
/// The keyboard start is done (or not wanted).
static STARTED: AtomicBool = AtomicBool::new(false);
/// What we wrote last, and counts for the log.
static WRITTEN: AtomicU32 = AtomicU32::new(0);
static WRITES: AtomicU64 = AtomicU64::new(0);
static ECHOES: AtomicU64 = AtomicU64::new(0);
/// The device that produced the last real input ([`KIND_NONE`] until one,
/// [`KIND_KEYBOARD`] or [`KIND_PAD`] after): the title's value alone cannot
/// say (`LARP_NATIVE_KBM_AS_PAD` keeps the pad's device, and the keyboard's
/// stand-in pad's echo is dropped from the value).
const KIND_NONE: u8 = 0;
const KIND_KEYBOARD: u8 = 1;
const KIND_PAD: u8 = 2;
static LAST_KIND: AtomicU8 = AtomicU8::new(KIND_NONE);
/// When the keyboard and mouse last gave real input ([`now_us`], 0 = never):
/// a pad's stick moving does not take the prompts' device from the keyboard
/// and mouse while they are still in use (an analog axis is a look input,
/// not a choice of device; a drifting or held stick would otherwise flip
/// every prompt to the pad's).
static LAST_KEYBOARD_US: AtomicU64 = AtomicU64::new(0);
/// How long after a key or the mouse a pad's stick stays the keyboard's.
const KEYBOARD_HOLD_US: u64 = 2_000_000;

/// µs since this module's first use (the same kind of clock as
/// `crate::prompticons`').
fn now_us() -> u64 {
    static START: LazyLock<std::time::Instant> = LazyLock::new(std::time::Instant::now);
    START.elapsed().as_micros() as u64
}

static WANTED: LazyLock<bool> = LazyLock::new(|| {
    let value = std::env::var("LARP_LAST_INPUT").unwrap_or_default();
    match value.trim() {
        "0" | "off" => false,
        "1" | "on" => true,
        _ => crate::nativekbm::requested(),
    }
});

/// The last real input the layer saw: `Some(true)` the keyboard and mouse,
/// `Some(false)` the pad, `None` none yet. The keyboard's stand-in pad's echo
/// counts as the keyboard and mouse (it presses only for them); a pad input
/// counts as the pad only when it can only be a real pad, as [`write`]'s
/// callers rule. What `LARP_PROMPT_DEVICE=auto` follows
/// (`crate::prompticons`), read at every prompt, so a switch between the
/// devices shows on the next prompt drawn.
pub(crate) fn last_device_is_keyboard() -> Option<bool> {
    match LAST_KIND.load(Ordering::Relaxed) {
        KIND_KEYBOARD => Some(true),
        KIND_PAD => Some(false),
        _ => None,
    }
}

fn base() -> usize {
    BASE.load(Ordering::Acquire)
}

fn read_u32(rva: usize) -> u32 {
    // SAFETY: an RVA inside the mapped image (checked at install).
    unsafe { ((base() + rva) as *const u32).read_volatile() }
}

/// The device list holds an entry at `device` (as `0x52b36c0` checks).
fn listed(device: u32) -> bool {
    if device >= 0x20 {
        return false;
    }
    // SAFETY: the 32 pointers of the device list, inside the image.
    unsafe { ((base() + DEVICES + device as usize * 8) as *const usize).read_volatile() != 0 }
}

static KBM_AS_PAD: LazyLock<bool> =
    LazyLock::new(|| std::env::var("LARP_NATIVE_KBM_AS_PAD").is_ok_and(|v| v.trim() == "1"));
/// The keyboard+mouse device's place once found (`u32::MAX`: not yet).
static KBM_INDEX: AtomicU32 = AtomicU32::new(u32::MAX);

/// The keyboard+mouse device's place in the device list.
fn keyboard_device() -> Option<u32> {
    let known = KBM_INDEX.load(Ordering::Relaxed);
    if known != u32::MAX {
        return Some(known);
    }
    let kbm = base() + KBM_DEVICE;
    let found = (0..0x20u32).find(|&i| {
        // SAFETY: as in `listed`.
        unsafe { ((base() + DEVICES + i as usize * 8) as *const usize).read_volatile() == kbm }
    })?;
    KBM_INDEX.store(found, Ordering::Relaxed);
    Some(found)
}

/// Whether the keyboard's stand-in pad can still press something for the
/// keyboard or the mouse: its key binds (until N5), the mouse buttons and
/// wheel (unless the engine's device sends them), the mouse look on the
/// right stick (unless the camera's mouse branch is on).
pub(crate) fn stand_in_echoes() -> bool {
    !crate::keymap::pad_keys_off() || !crate::nativekbm::delivers_mouse() || !crate::mouselook::active()
}

/// A real input: a key or button pressed, the mouse moved or turned, a
/// stick or trigger past half way. `None`: not one (released, at rest, the
/// cursor's accept/valid states).
fn real(param: u32, flags: u32, value: f32) -> Option<&'static str> {
    match param {
        0..=0xff => (flags & PRESSED != 0).then_some("keyboard+mouse"),
        0x1000..=0x1007 => (flags & PRESSED != 0).then_some("keyboard+mouse"),
        0x1008..=0x100b => (value != 0.0).then_some("keyboard+mouse"),
        // The cursor is an absolute position the keyboard+mouse device sends
        // whenever it changes (not a movement count): it is input only when
        // the position changed (`cursor_moved`).
        0x2000 | 0x2001 => Some("keyboard+mouse"),
        0x3000..=0x3013 => (flags & PRESSED != 0 || value.abs() >= PAST_HALF).then_some("pad"),
        _ => None,
    }
}

/// Whether a cursor event is a real input: the position changed since the
/// last one. The title's sender deduplicates its stored value, but a repeat
/// (or the first poll, which only names where the cursor already was) must
/// not make the device in use the keyboard and mouse every frame.
fn cursor_changed(prev: u32, now: u32) -> bool {
    prev != u32::MAX && prev != now
}

/// The last `CURSOR_X` and `CURSOR_Y` value bits (`u32::MAX` = none yet).
static LAST_CURSOR: [AtomicU32; 2] = [const { AtomicU32::new(u32::MAX) }; 2];

fn note_cursor(param: u32, value: f32) -> bool {
    let at = usize::from(param == 0x2001);
    let now = value.to_bits();
    let prev = LAST_CURSOR[at].swap(now, Ordering::Relaxed);
    cursor_changed(prev, now)
}

/// Whether a pad-kind event is the keyboard's stand-in pad rather than a
/// host pad: no host pad pressed anything in its activity window.
fn is_echo(kind: &str, host_pad_recent: bool) -> bool {
    kind == "pad" && !host_pad_recent
}

/// How soon after a key a pad button can be the title's own echo of it.
const PAD_ECHO_US: u64 = 100_000;
/// The last key the keyboard+mouse device sent, and when.
static LAST_KEY_VK: AtomicU32 = AtomicU32::new(0);
static LAST_KEY_US: AtomicU64 = AtomicU64::new(0);
/// Pad-button events ignored as the title's echo of a key.
static PAD_ECHOES: AtomicU64 = AtomicU64::new(0);
/// How many were ignored since the last read.
pub(crate) fn take_pad_echoes() -> u64 {
    PAD_ECHOES.swap(0, Ordering::Relaxed)
}

/// Whether `pad_param` is a button whose action the keyboard's `vk` also
/// binds: the title sends the key and the pad's button of one menu action
/// together (Esc/Start, Space/X, Esc/B, Shift/Y ...). The key is the player's
/// input; the pad button is the title's own echo of it, and must not take the
/// prompts' device (the menu's icons are made at that moment and kept).
fn pad_echo_of_key(pad_param: u32, vk: u32) -> bool {
    if !(0x3000..=0x300f).contains(&pad_param) || vk > 0xff {
        return false;
    }
    let name = crate::inputnames::param_label(pad_param);
    crate::keymap::bindings().iter().any(|b| {
        b.pad.split('/').next() == Some(name.as_str())
            && b.keys.iter().flatten().any(|&k| {
                k == vk || (k == crate::keymap::KEY_ESCAPE && vk == crate::keymap::KEY_ESC_GAME)
                    || (k == crate::keymap::KEY_ESC_GAME && vk == crate::keymap::KEY_ESCAPE)
            })
    })
}

/// Whether a keyboard event is the title's own (its UI's translation of the
/// pad) rather than the player's: the window's input never saw it.
/// `nativekbm` does not forward such keys to the mapper; this stays as the
/// second line, so one that ever reaches here still does not choose the
/// prompts' device.
fn is_title_made_key(kind: &str, param: u32, physical: Option<bool>) -> bool {
    kind == "keyboard+mouse" && param < 0x100 && physical == Some(false)
}

fn write(value: u32, why: &'static str) {
    // SAFETY: the title's own `u32` (its initialiser and its reader compared
    // at install); a plain aligned store, as the PC build's update made.
    unsafe { ((base() + LAST_INPUT) as *mut u32).write_volatile(value) };
    WRITES.fetch_add(1, Ordering::Relaxed);
    if WRITTEN.swap(value, Ordering::Relaxed) & 0xf0_00ff != value & 0xf0_00ff {
        tracing::info!(
            last_input = format_args!("{value:#010x}"),
            source = %param_label(value >> 8),
            device = value & 0xff,
            why,
            in_use_before = format_args!("{:#010x}", read_u32(IN_USE)),
            echoes_ignored = ECHOES.load(Ordering::Relaxed),
            frame = larp_gpu::frame::current(),
            "last input: the title's device in use follows real input ([0x9ab14c0] -> [0xab7b114] next update)"
        );
    }
}

/// Publishes `kind` ([`KIND_KEYBOARD`] or [`KIND_PAD`]) for the prompts'
/// `LARP_PROMPT_DEVICE=auto` ([`last_device_is_keyboard`]), logging a change.
fn publish(kind: u8, source: u32, why: &'static str) {
    if kind == KIND_KEYBOARD {
        LAST_KEYBOARD_US.store(now_us().max(1), Ordering::Relaxed);
    }
    let was = LAST_KIND.swap(kind, Ordering::Relaxed);
    if was != kind {
        tracing::info!(
            device = if kind == KIND_KEYBOARD { "keyboard+mouse" } else { "pad" },
            source = %param_label(source >> 8),
            why,
            frame = larp_gpu::frame::current(),
            "last input: the prompts' device follows the last real input"
        );
        // The Windows arrow follows the device too (`gameinput::mouse`).
        crate::modules::gameinput::mouse::pad_device_changed(kind == KIND_KEYBOARD);
        // The menus cache the icons they built first: have the title's own
        // controller event replayed to Scaleform so they resolve again. Not
        // for the first decision (the UI may not be up yet).
        if was != KIND_NONE {
            crate::prompticons::request_device_rebuild();
        }
    }
}

/// Whether a pad input takes the device from the keyboard and mouse. A
/// button or a trigger pressed does (a deliberate press is a choice of
/// device); a stick axis (`PAD_LX`..`PAD_RY`) only when the pad is already
/// the device, the keyboard and mouse were never used, or they have been
/// quiet for `hold_us`: a look input, held or drifting, must not flip every
/// prompt to the pad's while the player is on the keyboard and mouse.
fn stick_takes_device(prev: u8, last_keyboard_us: u64, now: u64, hold_us: u64) -> bool {
    match prev {
        KIND_PAD => true,
        KIND_KEYBOARD => now.saturating_sub(last_keyboard_us) >= hold_us,
        _ => last_keyboard_us == 0 || now.saturating_sub(last_keyboard_us) >= hold_us,
    }
}

/// No host pad at start: the keyboard+mouse device once attached, while the
/// title's last input is still its "none".
pub(crate) fn start_on_keyboard() {
    if !ACTIVE.load(Ordering::Relaxed) || STARTED.load(Ordering::Relaxed) {
        return;
    }
    if HOST_PAD.load(Ordering::Relaxed) {
        STARTED.store(true, Ordering::Relaxed);
        return;
    }
    if !crate::nativekbm::keyboard_attached() {
        return;
    }
    let Some(device) = keyboard_device() else {
        return;
    };
    if STARTED.swap(true, Ordering::Relaxed) {
        return;
    }
    if read_u32(LAST_INPUT) == NONE {
        write((CURSOR_X << 8) | device, "no host pad at start: the keyboard and mouse (as the PC reference without a pad)");
        publish(KIND_KEYBOARD, CURSOR_X << 8, "no host pad at start: the keyboard and mouse");
    }
}

type ListenerFn = unsafe extern "C" fn(usize, *const u32);

/// In place of `0x41c94d0`: the title's, then the last input.
unsafe extern "C" fn listener_hook(mapper: usize, event: *const u32) {
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments.
    unsafe { std::mem::transmute::<usize, ListenerFn>(ORIGINAL.load(Ordering::Acquire))(mapper, event) };
    if event.is_null() {
        return;
    }
    let _timed = crate::memcheck::timed(crate::memcheck::Hook::LastInput);
    // SAFETY: the event the senders build (`0x43a1890`, `0xa75a50`): four
    // `u32`s, read only.
    let (source, flags, value) = unsafe { (event.read_unaligned(), event.add(1).read_unaligned(), f32::from_bits(event.add(3).read_unaligned())) };
    let param = source >> 8;
    start_on_keyboard();
    let Some(kind) = real(param, flags, value) else {
        return;
    };
    // The cursor is an absolute position, sent whenever it changes: without
    // the change it is the title's own poll, not the player's input.
    if matches!(param, 0x2000 | 0x2001) && !note_cursor(param, value) {
        return;
    }
    // The title's UI turns the pad into keys; the game gets them (the mapper
    // forwarded them), but they are not the player's choice of device.
    if is_title_made_key(kind, param, crate::nativekbm::key_is_physical(param)) {
        return;
    }
    // A key or the mouse is the keyboard+mouse device's input, whichever
    // device byte its sender stamped (`crate::menumappings` sends the mouse
    // with the pad's), unless `LARP_NATIVE_KBM_AS_PAD=1` asks the pad's.
    let source = match (kind, keyboard_device()) {
        ("keyboard+mouse", Some(kbm)) if !*KBM_AS_PAD => (param << 8) | kbm,
        _ => source,
    };
    if !listed(source & 0xff) {
        return;
    }
    // The last key the keyboard+mouse device sent: the title repeats a menu
    // key as the pad's button of the same action a fraction of a millisecond
    // later (Esc/Start, Space/X, Esc/B, Shift/Y). The key is the player's;
    // the pad's button is the title's own echo and must not choose the pad
    // for the prompts (the menu's icons are made at that moment and kept).
    if kind == "keyboard+mouse" && param < 0x100 {
        LAST_KEY_VK.store(param, Ordering::Relaxed);
        LAST_KEY_US.store(now_us().max(1), Ordering::Relaxed);
    }
    if kind == "pad" {
        let last = LAST_KEY_US.load(Ordering::Relaxed);
        let vk = LAST_KEY_VK.load(Ordering::Relaxed);
        if last != 0
            && now_us().saturating_sub(last) <= PAD_ECHO_US
            && pad_echo_of_key(param, vk)
        {
            let seen = PAD_ECHOES.fetch_add(1, Ordering::Relaxed) + 1;
            if seen <= 8 {
                tracing::info!(
                    pad = %param_label(param),
                    key = %param_label(vk),
                    frame = larp_gpu::frame::current(),
                    "last input: a pad button right after its key is the title's echo (the key already chose the device)"
                );
            }
            return;
        }
    }
    // The keyboard's stand-in pad's echo of a key or the mouse is the
    // keyboard and mouse's own input, though the title's value is not
    // written for it (the echo left out). The prompts' device must still
    // follow it (`LARP_PROMPT_DEVICE=auto`), so the kind is published here
    // and not only with the value. A pad event while no host pad has pressed
    // anything in the last 0.3 s (`gameinput::host_pad_recent`) can only be
    // the stand-in pad's: the host pads are read every poll before the mapper
    // sees their state, so their own presses always mark that window first.
    let echo = is_echo(kind, crate::modules::gameinput::host_pad_recent());
    if echo {
        // The keyboard and mouse's own input: the prompts' device follows it.
        publish(KIND_KEYBOARD, param << 8, "the stand-in pad's echo: the keyboard and mouse (not a real pad)");
        ECHOES.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if kind == "pad" {
        // The title's device in use follows every real pad input (a stick
        // held past half way is one), as on the console; the prompts'
        // device does not: a stick axis is a look input, not a choice of
        // device, and only takes the prompts from the keyboard and mouse
        // after a real press (or once they are quiet).
        if !(0x3010..=0x3013).contains(&param)
            || stick_takes_device(
                LAST_KIND.load(Ordering::Relaxed),
                LAST_KEYBOARD_US.load(Ordering::Relaxed),
                now_us(),
                KEYBOARD_HOLD_US,
            )
        {
            publish(KIND_PAD, param << 8, if param >= 0x3010 { "a real pad's stick, the keyboard and mouse quiet" } else { "a real pad's button or trigger" });
        }
    } else {
        publish(KIND_KEYBOARD, param << 8, "a key, a mouse button, the wheel or the mouse moved");
    }
    if read_u32(LAST_INPUT) == source {
        return;
    }
    write(source, if kind == "pad" { "a pad button or stick" } else { "a key, a mouse button, the wheel or the mouse moved" });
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

/// Places the hook (with `LARP_NATIVE_KBM=1`, unless `LARP_LAST_INPUT=0`)
/// when the code is build 1.0.2.1's. After `crate::menumappings` and
/// `crate::nativekbm` (which compare the listener's bytes).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !*WANTED {
        return;
    }
    let checks: [(&str, usize, &[u8]); 3] = [
        ("41c94d0 (mapper listener)", LISTENER, &LISTENER_CODE),
        ("439e0ba (the last input's initialiser)", LAST_INPUT_INIT, &LAST_INPUT_INIT_CODE),
        ("2233021 (the copy to the device in use)", COPY, &COPY_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "last input: not build 1.0.2.1's code: the device in use stays the title's"
        );
        return;
    }
    if [LAST_INPUT + 4, IN_USE + 4, DEVICES + 0x100, KBM_DEVICE + 8].iter().any(|&end| end > image_size(base)) {
        tracing::warn!("last input: the image is too small for build 1.0.2.1: no hook");
        return;
    }
    BASE.store(base, Ordering::Release);
    let host_pad = crate::modules::gameinput::xinput_pad_present() || crate::modules::gameinput::playstation_pad_present();
    HOST_PAD.store(host_pad, Ordering::Relaxed);
    // SAFETY: the caller's promise; whole instructions without branches or
    // RIP-relative operands, at the function's entry.
    if let Err(e) = unsafe { larp_loader::detour(base + LISTENER, &LISTENER_PROLOGUE, &[], listener_hook as *const () as usize, &ORIGINAL) } {
        tracing::warn!(error = %e, "last input: hook not placed: the device in use stays the title's");
        return;
    }
    ACTIVE.store(true, Ordering::Release);
    tracing::info!(
        listener = format_args!("{:#x}", PREFERRED + LISTENER),
        host_pad,
        start = if host_pad { "the title's (a host pad is connected)" } else { "the keyboard and mouse once the device is attached" },
        "last input: hook placed: the last device with real input becomes the title's device in use ([0x9ab14c0])"
    );
}

#[cfg(test)]
mod tests {
    use super::{KIND_KEYBOARD, KIND_NONE, KIND_PAD, cursor_changed, is_echo, is_title_made_key, pad_echo_of_key, real, stick_takes_device};

    /// A key the window's input never saw is the title's own (its UI turns
    /// the pad into keys): not forwarded, and not the prompts' device. A real
    /// key or an undecided source is the player's.
    #[test]
    fn a_title_made_key_is_not_the_prompts_device() {
        assert!(is_title_made_key("keyboard+mouse", 0x1b, Some(false)));
        assert!(is_title_made_key("keyboard+mouse", 0x26, Some(false)));
        assert!(!is_title_made_key("keyboard+mouse", 0x1b, Some(true)));
        assert!(!is_title_made_key("keyboard+mouse", 0x1b, None));
        assert!(!is_title_made_key("keyboard+mouse", 0x100a, Some(false)));
        assert!(!is_title_made_key("pad", 0x300e, Some(false)));
    }

    /// The title repeats a menu key as the pad's button of the same action
    /// (Esc/Start, Space/X, Esc/B, Shift/Y): the pad event is its echo, not a
    /// device change. A stick is not a button, and a key with no such action
    /// does not pair.
    #[test]
    fn a_pad_button_right_after_its_key_is_the_titles_echo() {
        // The settings screen's bottom bar: 全部还原 (Shift/Y), 还原默认设置
        // (Space/X), 返回 (Esc/B), and the pause (Esc/Start).
        assert!(pad_echo_of_key(0x3004, 0xa0)); // PAD_RUP + KEY_LSHIFT
        assert!(pad_echo_of_key(0x3007, 0x20)); // PAD_RLEFT + KEY_SPACE
        assert!(pad_echo_of_key(0x3005, 0x1b)); // PAD_RRIGHT + KEY_ESCAPE
        assert!(pad_echo_of_key(0x300f, 0x1b)); // PAD_START + KEY_ESCAPE
        // Esc outside the menus reaches the mapper as 0xE8.
        assert!(pad_echo_of_key(0x300f, 0xe8));
        // A stick axis is not a button; Up is not the pause's key.
        assert!(!pad_echo_of_key(0x3011, 0x26));
        assert!(!pad_echo_of_key(0x300f, 0x26));
    }

    /// The cursor is an absolute position: only a change is input; the first
    /// poll and a repeated value are not, so the title's own polling cannot
    /// make the keyboard and mouse the device every frame.
    #[test]
    fn only_a_changed_cursor_position_is_an_input() {
        assert!(!cursor_changed(u32::MAX, 0.5f32.to_bits()));
        let first = 0.5f32.to_bits();
        assert!(!cursor_changed(first, first));
        assert!(cursor_changed(first, 0.75f32.to_bits()));
        assert!(cursor_changed(first, 0.0f32.to_bits()));
    }

    /// A pad-kind event is the keyboard's stand-in pad unless a host pad
    /// pressed something in its window: the stand-in pad's axes are built
    /// from the keyboard, so they must keep the prompts on the keyboard.
    #[test]
    fn a_pad_event_with_no_host_pad_behind_it_is_the_stand_ins_echo() {
        assert!(is_echo("pad", false));
        assert!(!is_echo("pad", true));
        assert!(!is_echo("keyboard+mouse", false));
    }

    /// A pad's stick axis takes the prompts' device only when the pad already
    /// has it, the keyboard and mouse were never used, or they have been
    /// quiet for the hold; a button press (not this test) always does. A
    /// stick held or drifting while the player types must not flip every
    /// prompt to the pad's — it is a look input, not a choice of device.
    #[test]
    fn a_pad_stick_does_not_take_the_prompts_device_from_a_live_keyboard() {
        const HOLD: u64 = 2_000_000;
        // The pad already has it: a held stick keeps it.
        assert!(stick_takes_device(KIND_PAD, 1_000_000, 1_100_000, HOLD));
        // Nothing seen yet: the stick decides (a pad-only player).
        assert!(stick_takes_device(KIND_NONE, 0, 5, HOLD));
        // The keyboard and mouse just moved: the stick does not.
        assert!(!stick_takes_device(KIND_KEYBOARD, 1_000_000, 1_100_000, HOLD));
        assert!(!stick_takes_device(KIND_KEYBOARD, 1_000_000, 1_000_000 + HOLD - 1, HOLD));
        // Quiet for the hold: a pad is genuinely in use.
        assert!(stick_takes_device(KIND_KEYBOARD, 1_000_000, 1_000_000 + HOLD, HOLD));
        // Undecided but the keyboard moved earlier (the start's "none"): the stick waits.
        assert!(!stick_takes_device(KIND_NONE, 1_000_000, 1_000_000, HOLD));
    }

    #[test]
    fn presses_moves_and_sticks_past_half_way_are_real_input() {
        assert_eq!(real(0x52, 7, 1.0), Some("keyboard+mouse"));
        assert_eq!(real(0x52, 11, 0.0), None);
        assert_eq!(real(0x1001, 7, 1.0), Some("keyboard+mouse"));
        assert_eq!(real(0x100a, 3, 0.0), None);
        assert_eq!(real(0x100a, 3, 0.01), Some("keyboard+mouse"));
        assert_eq!(real(0x2000, 3, 0.4), Some("keyboard+mouse"));
        assert_eq!(real(0x2003, 3, 1.0), None);
        assert_eq!(real(0x3006, 7, 1.0), Some("pad"));
        assert_eq!(real(0x3011, 3, 0.2), None);
        assert_eq!(real(0x3011, 3, -0.8), Some("pad"));
        assert_eq!(real(0xf000, 7, 1.0), None);
    }
}
