//! Diagnostics only (`feature = "diagnostics"`): the phone's own sources, named.
//!
//! A phone opened from a stick must be told from one opened by a button or a
//! key. The layer has no stick-to-D-pad path in this module (nothing
//! thresholds a left/right stick axis into buttons here); the axis-to-button
//! steps elsewhere are `stick_as_dpad` (the layer's own F10 menu only) and the
//! PlayStation touchpad's gameplay swipes (`touchpad`, D-pad pulses; off by
//! default since a swipe up is the phone's button). So the phone's triggers
//! in the title's data are `PAD_LUP` (the pad's D-pad Up; `keymap_default.tsv`'s
//! `INPUT_PHONE`) and the keys the key table gives that input (the Up arrow
//! by default); the mouse & keyboard's virtual pad adds its board on top.
//!
//! Two lines make a run tell the sources apart:
//!
//! - **When a pad's D-pad Up goes down** (the phone's own button), whichever
//!   screen is up: the moment it happens, with the pad's four axes, its host
//!   backend and whether the phone is already open. A backend that read a
//!   pushed stick as D-pad Up shows here as `ly` (or `lx`/`rx`/`ry`) off its
//!   rest with no other button held.
//! - **When the phone opens**: the sample now and the eight polls before it
//!   (about 64 ms at the 8 ms poll), so the input that opened it is in the
//!   record even though the contexts are only readable once it is up.
//!
//! Both are bounded (`LINES_TOTAL` a run, `EVERY_US` apart), and the
//! non-diagnostics build has none of this code.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex};

use super::mouse::ControlsMode;
use super::{A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PADS, RIGHT, RIGHT_SHOULDER, RIGHT_STICK, UP, VIEW, X, Y};
use crate::modules::gameinput::mouse;

/// The title's phone contexts (`keymap_menu_contexts` / `keymap_ui_menu_contexts.tsv`).
const PHONE_CONTEXTS: [u32; 5] = [
    0x908C_E3B8, // CellPhoneUI
    0x8887_6A14, // CellphoneContactCallUI
    0xEAC5_F72D, // CellPhoneHomeUI
    0x3086_6295, // CellPhoneCamera
    0x7F93_B6F9, // CellPhoneCameraThirdPerson
];
/// A context counts as on this soon after the title asked for it.
const PHONE_ASKED_US: u64 = 1_000_000;
/// Lines a run, and the least between two.
const LINES_TOTAL: u64 = 48;
const EVERY_US: u64 = 100_000;
/// The polls kept for the moment the phone opens (about 64 ms at 8 ms).
const RING: usize = 8;
/// A pad's left stick past this upwards counts (`PadState`: up positive).
const LEFT_UP: f32 = 0.35;
/// The keys near the phone: the Up arrow (the table's key of `INPUT_PHONE`),
/// the other arrows, and the walk keys whose axis actions share the Up
/// arrow's (`W`/`S`, `A`/`D`).
const PHONE_KEYS: [u8; 8] = [0x26, 0x25, 0x27, 0x28, 0x57, 0x53, 0x41, 0x44];
const EVERY_BUTTON: [u32; 14] =
    [MENU, VIEW, A, B, X, Y, UP, DOWN, LEFT, RIGHT, LEFT_SHOULDER, RIGHT_SHOULDER, LEFT_STICK, RIGHT_STICK];

fn now_us() -> u64 {
    static START: LazyLock<std::time::Instant> = LazyLock::new(std::time::Instant::now);
    START.elapsed().as_micros() as u64
}

static LINES: AtomicU64 = AtomicU64::new(0);
static LAST_US: AtomicU64 = AtomicU64::new(0);
/// The sample last logged ([`u64::MAX`] outside an episode): a change of it
/// inside one logs, and the first poll of an episode always does.
static LAST_STATE: AtomicU64 = AtomicU64::new(u64::MAX);
/// The pads' buttons at the last poll, for the D-pad Up edge.
static PREV_BUTTONS: AtomicU32 = AtomicU32::new(0);

/// One poll of the host's pads, kept for the moment the phone opens.
#[derive(Clone, Copy)]
struct Sample {
    buttons: u32,
    left_x: f32,
    left_y: f32,
    right_x: f32,
    right_y: f32,
}

const EMPTY: Sample = Sample { buttons: 0, left_x: 0.0, left_y: 0.0, right_x: 0.0, right_y: 0.0 };

impl Sample {
    /// The pad whose state it is, for the log.
    fn axes(&self) -> String {
        format!(
            "lx={:+.2},ly={:+.2},rx={:+.2},ry={:+.2},buttons={:#x}",
            self.left_x, self.left_y, self.right_x, self.right_y, self.buttons & 0x3fff
        )
    }
}

struct History {
    next: usize,
    samples: [Sample; RING],
}

static HISTORY: Mutex<History> = Mutex::new(History { next: 0, samples: [EMPTY; RING] });

/// The pads' buttons as one mask, and the sample of the first pad.
fn sample_of(pads: &[Option<super::PadState>; PADS]) -> (Sample, u32) {
    let mut first = EMPTY;
    let mut buttons = 0;
    for (i, pad) in pads.iter().flatten().enumerate() {
        if i == 0 {
            first = Sample {
                buttons: pad.buttons,
                left_x: pad.left_x,
                left_y: pad.left_y,
                right_x: pad.right_x,
                right_y: pad.right_y,
            };
        }
        buttons |= pad.buttons;
    }
    (first, buttons)
}

fn push(sample: Sample) {
    let mut history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    let at = history.next;
    history.samples[at] = sample;
    history.next = (at + 1) % RING;
}

/// The samples of the last `RING` polls, oldest first, for a log line.
fn recent() -> String {
    let history = HISTORY.lock().unwrap_or_else(|e| e.into_inner());
    let next = history.next;
    let mut out = Vec::with_capacity(RING);
    for i in 0..RING {
        let sample = history.samples[(next + i) % RING];
        out.push(format!("[{}]", sample.axes()));
    }
    out.join(" ")
}

/// A "line now?" decision, pure: `count` is how many lines the run has had,
/// `last_us` the time of the last (0 = none), `now` the poll's time.
fn line_due(count: u64, last_us: u64, now: u64) -> bool {
    count < LINES_TOTAL && (last_us == 0 || now.saturating_sub(last_us) >= EVERY_US)
}

fn take_line(now: u64) -> bool {
    let count = LINES.load(Ordering::Relaxed);
    let last = LAST_US.load(Ordering::Relaxed);
    if !line_due(count, last, now) {
        return false;
    }
    LINES.store(count + 1, Ordering::Relaxed);
    LAST_US.store(now.max(1), Ordering::Relaxed);
    true
}

/// The phone is open now: one of its contexts was asked for in the last
/// second, or is among the contexts on.
fn phone_open() -> bool {
    let asked = crate::contextprobe::contexts_now(PHONE_ASKED_US);
    if asked.iter().any(|h| PHONE_CONTEXTS.contains(h)) {
        return true;
    }
    crate::contextprobe::active_contexts().is_some_and(|on| on.iter().any(|h| PHONE_CONTEXTS.contains(h)))
}

/// The contexts on now, for the log.
fn contexts() -> String {
    crate::contextprobe::contexts_now(PHONE_ASKED_US)
        .iter()
        .map(|&h| crate::contextprobe::context_label(h))
        .collect::<Vec<_>>()
        .join(",")
}

/// Everything the phone reads, as one sample: what was held, and which of it
/// names the device that may have opened it.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct Held {
    pad_dpad_up: bool,
    pad_other: bool,
    keys: bool,
    virtual_pad: bool,
    /// A pad's right stick off its dead zone (`pad_stick_moved`'s 0.25), as
    /// the look input the layer routes: named so a run tells whether the
    /// stick was moving when the phone opened.
    stick: bool,
    /// A pad's left stick pushed up past `LEFT_UP` (the reported repro: the
    /// left stick up opening the phone; the layer sends it as `PAD_LY`
    /// alone, named so the run shows it if it is there).
    left_up: bool,
}

impl Held {
    /// The one line of the sample: whether anything was held and its source.
    fn source(self) -> (bool, &'static str) {
        if self.pad_dpad_up {
            (true, "pad-dpad-up")
        } else if self.virtual_pad {
            (true, "virtual-pad")
        } else if self.keys {
            (true, "keys")
        } else if self.pad_other {
            (true, "pad-button")
        } else if self.left_up {
            // Named as the device (not a phone source: the layer has no
            // left-stick-to-D-pad path) so the line says the stick was up.
            (true, "pad-left-stick-up")
        } else {
            (false, "none")
        }
    }

    /// The sample as one number, to tell a change.
    fn bits(self) -> u64 {
        u64::from(self.pad_dpad_up)
            | u64::from(self.pad_other) << 1
            | u64::from(self.keys) << 2
            | u64::from(self.virtual_pad) << 3
            | u64::from(self.stick) << 4
            | u64::from(self.left_up) << 5
    }
}

/// In the poll thread, before the title sees the readings: the pads kept for
/// the moment the phone opens, and the phone's sources named.
pub(super) fn observe(pads: &[Option<super::PadState>; PADS], keys: &[super::KeyState]) {
    if !crate::contextprobe::probe_active() {
        return;
    }
    let now = now_us();
    let (sample, buttons) = sample_of(pads);
    push(sample);
    let previous = PREV_BUTTONS.swap(buttons, Ordering::Relaxed);
    let open = phone_open();
    // A pad's D-pad Up went down: the phone's own button, at the moment it
    // happened, whatever the screen shows.
    let up_edge = previous & UP == 0 && buttons & UP != 0;
    if up_edge && take_line(now) {
        let keys_held: Vec<String> = keys.iter().map(|k| format!("{:#04x}", k.virtual_key)).collect();
        tracing::info!(
            slot = pads.iter().position(Option::is_some).map_or(255, |s| s as u8),
            slot_backend = pads.iter().position(Option::is_some).map_or("none", super::slot_source),
            axes = %sample.axes(),
            phone_open = open,
            other_buttons_held = buttons & !UP != 0,
            keys_held = %if keys_held.is_empty() { "none".to_owned() } else { keys_held.join(",") },
            script_input = std::env::var_os("LARP_INPUT_SCRIPT").is_some(),
            contexts = %contexts(),
            frame = larp_gpu::frame::current(),
            "phone probe: a pad's D-pad Up went down (the title's phone button): the axes are the evidence for a backend that read the stick as it"
        );
    }
    if !open {
        // Outside the phone: the next episode starts a fresh sample.
        LAST_STATE.store(u64::MAX, Ordering::Relaxed);
        return;
    }
    let (mut pad_dpad_up, mut pad_other, mut stick, mut left_up) = (false, false, false, false);
    for pad in pads.iter().flatten() {
        pad_dpad_up |= pad.buttons & UP != 0;
        pad_other |= EVERY_BUTTON.iter().any(|&bit| bit != UP && pad.buttons & bit != 0);
        stick |= mouse::pad_stick_moved(pad.right_x, pad.right_y);
        left_up |= pad.left_y > LEFT_UP;
    }
    // The virtual pad presses for the keyboard only while it is not the
    // pad's turn (as `gameinput`'s `maps_keys` rules it).
    let maps_keys = match mouse::controls_mode() {
        ControlsMode::Mnk => true,
        ControlsMode::Pad => !super::HOST_PAD_USED.load(Ordering::Relaxed),
        ControlsMode::Auto => !super::host_pad_recent(),
    };
    let held = Held {
        pad_dpad_up,
        pad_other,
        keys: keys.iter().any(|k| PHONE_KEYS.contains(&k.virtual_key)),
        virtual_pad: maps_keys && mouse::virtual_buttons(keys) & UP != 0,
        stick,
        left_up,
    };
    let bits = held.bits();
    let was = LAST_STATE.load(Ordering::Relaxed);
    let episode_start = was == u64::MAX;
    if !episode_start && was == bits {
        return;
    }
    if !take_line(now) {
        return;
    }
    LAST_STATE.store(bits, Ordering::Relaxed);
    let (active, who) = held.source();
    tracing::info!(
        source = who,
        opened_by = if episode_start { "this poll (the phone just opened)" } else { "a change while it was open" },
        pad_dpad_up = held.pad_dpad_up,
        pad_other = held.pad_other,
        keys = held.keys,
        virtual_pad = held.virtual_pad,
        right_stick_moved = held.stick,
        left_stick_up = held.left_up,
        axes = %sample.axes(),
        just_before = %recent(),
        script_input = std::env::var_os("LARP_INPUT_SCRIPT").is_some(),
        slot_backend = pads.iter().position(Option::is_some).map_or("none", super::slot_source),
        virtual_pad_maps_keys = maps_keys,
        contexts = %contexts(),
        frame = larp_gpu::frame::current(),
        "phone probe: {} while the phone is open (no stick axis becomes a D-pad button anywhere in the layer; a stick up is named for the reported repro)",
        if active {
            format!("the phone's own source: {who}")
        } else if held.stick || held.left_up {
            "nothing the phone reads is held; a pad's stick is off its dead zone".to_owned()
        } else {
            "nothing the phone reads or its stick is held now".to_owned()
        }
    );
}

#[cfg(test)]
mod tests {
    use super::{EVERY_US, Held, LINES_TOTAL, line_due};

    /// The source seen first wins the name: a real pad's D-pad Up is told
    /// from the keyboard's virtual pad and from a key; a stick alone names
    /// nothing the phone reads.
    #[test]
    fn the_phones_sources_are_told_apart_by_what_is_held() {
        assert_eq!(Held::default().source(), (false, "none"));
        let pad = Held { pad_dpad_up: true, ..Held::default() };
        assert_eq!(pad.source(), (true, "pad-dpad-up"));
        // The virtual pad's board (the script's `press UP`, `1`) is not a real pad.
        let board = Held { pad_other: true, virtual_pad: true, ..Held::default() };
        assert_eq!(board.source(), (true, "virtual-pad"));
        let key = Held { keys: true, ..Held::default() };
        assert_eq!(key.source(), (true, "keys"));
        let other = Held { pad_other: true, ..Held::default() };
        assert_eq!(other.source(), (true, "pad-button"));
        // A stick is a look input: it is named beside, never as a source.
        let stick = Held { stick: true, ..Held::default() };
        assert_eq!(stick.source(), (false, "none"));
        assert_ne!(stick.bits(), Held::default().bits());
        // The reported repro: the left stick up names itself, after the
        // phone's real sources (it is not one).
        let up = Held { left_up: true, ..Held::default() };
        assert_eq!(up.source(), (true, "pad-left-stick-up"));
        let both = Held { pad_dpad_up: true, left_up: true, ..Held::default() };
        assert_eq!(both.source(), (true, "pad-dpad-up"));
    }

    /// Bounded: `LINES_TOTAL` a run, at least `EVERY_US` apart.
    #[test]
    fn the_probe_lines_are_bounded_and_rate_limited() {
        assert!(line_due(0, 0, 1));
        assert!(!line_due(0, 1_000_000, 1_000_000 + EVERY_US - 1));
        assert!(line_due(0, 1_000_000, 1_000_000 + EVERY_US));
        assert!(!line_due(LINES_TOTAL, 0, 10 * EVERY_US));
    }
}
