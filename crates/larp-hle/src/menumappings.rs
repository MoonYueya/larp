//! Mouse mappings for the menu cursor actions
//! (only the `INPUT_CURSOR_*` actions; build 1.0.2.1, RVAs from the
//! preferred base `0x140000000`). Off by default: `LARP_MENU_MAPPINGS=1`.
//!
//! What the title has, read from the 1.0.2.1 binary and its control data
//! (`common.rpf` entry `000002_3557263f88ce0394.#mt`, root `hash_317C413E`,
//! 0x98 bytes):
//! - The data has no mapping at all for the 19 `INPUT_CURSOR_*` actions (none
//!   of the 1,154 mappings names them; the contexts `FrontendMenu`,
//!   `GameMenuMouse`, `PhotoFeed*`... allow them). So there is no empty
//!   source slot to fill: the mappings themselves are missing.
//! - The data is parsed into the root and compiled into a "resolver" (one per
//!   user, `owner + 0x140 + i * 0xd0`; `resolver[0]` = root):
//!   - `0x41c7940(resolver, layout, options)` clears the resolver's per-action
//!     map and activates each mapping set of the layout with
//!     `0x41c7c00(resolver, set)`. That looks the set up in the root's set map
//!     (`root + 0x70` groups, `+ 0x78` pointer; 0x190-byte groups of 16
//!     control bytes and 16 entries of 0x18 bytes, `0x888c0`) and adds each
//!     mapping `{action, sequence, source}` (12 bytes; hashes, the action is
//!     joaat of the lower-case name) to the per-action map at `resolver +
//!     0x28/+0x30` (pairs `{sequence, source}`, duplicates skipped).
//!   - `0x1c82440(resolver)` clears the compiled source map (`resolver +
//!     0x18/+0x20`) and fills it from the root's source map (`root + 0x30`):
//!     each source key gets its list of `{named source, 2nd named source,
//!     flags u8}` compiled by `0x41c8330(resolver, count, items, key,
//!     overrides)`, which resolves the named sources through `0x180be60` ->
//!     `0x180c110` in the root's named-source map (`root + 0x20`, by
//!     `0x3744e0`; 0xd0-byte groups, entries `{key, param, param2}`) into
//!     parameters (`MOUSE_LEFT` = 0x1000, `CURSOR_X` = 0x2000, `PAD_*` =
//!     0x3000.., `INVALID_SOURCE` = 0xf000). It ends with `jmp 0x5895ff0`,
//!     which tells the resolver's listeners (`resolver + 0x3c/+0x40`) to
//!     rebuild. It also runs again when the user overrides change
//!     (`0x41c8f30`), wiping what was compiled.
//! - Devices push their sources as events (`{param << 8 | device index,
//!   flags, 0, value}`; flags 3, | 4 just pressed, | 8 just released) to their
//!   listeners. The input mapper's listener is `0x41c94d0(0xab77b90, event)`,
//!   which queues the event; `0x41cb9e0` (in the mapper update `0x41cb8e0`,
//!   under the mapper lock `0xab77b98`) applies the queue to the per-parameter
//!   source records. The mapper listens to ONE device: `0x2232bb0` attaches
//!   the user's gamepad with `0x41c9310` (8 slots at `0xab7a0c0 + i * 0x30`,
//!   device index byte at `+0x28`). The keyboard+mouse device (static at
//!   `0x9ab1bc0`, registered in the device list `0x9ab14c8` at start) is
//!   never attached: its update (`0x5457890`) has no listener, and its source
//!   function `0x52399b0` is only called when a device is attached
//!   (`0x5bd9c70`, the first snapshot). That is why `LARP_CURSOR_PROBE` saw
//!   no reads at all, and why replacing `0x5239a60` (`LARP_MENU_CURSOR`)
//!   alone never reaches the mapper.
//!
//! What this module does (all through the title's own functions):
//! 1. A detour on `0x1c82440`: after the title's compile, for each resolver
//!    with data loaded, it points `resolver[0]` for a moment at a copy of the
//!    root whose set map holds one set of ours (the 19 mappings below) and
//!    whose named-source map holds our 9 mouse sources, calls `0x41c7c00`
//!    for that set and `0x41c8330` once per source of ours, puts the real
//!    root back and calls `0x5895ff0` so the listeners rebuild. Every action
//!    is logged with its mapping count before/after and the source it got
//!    (`INVALID_SOURCE -> CURSOR_X`...).
//! 2. A detour on `0x41cb9e0`: before the title applies the event queue, the
//!    mouse (from `crate::menucursor`, the window's messages) is queued with
//!    `0x41c94d0` as a device would: `CURSOR_X/Y` (share of the client area,
//!    0..1: the keyboard+mouse update sends the cursor as pixels times
//!    `1/width`) when they change, `MOUSE_LEFT/RIGHT/MIDDLE/EXTRABTN1/2` on
//!    press/let go, the wheel as one press and let go per notch. The device
//!    index in the events is the attached gamepad's (byte `0xab7a0e8`), so
//!    the title's "last device used" stays the pad (the console build has no
//!    keyboard icons). Only while the mouse is let go, the window has the
//!    focus, the map and the `F10` menu are closed (`menucursor` rules);
//!    otherwise the buttons are let go once and nothing more is sent.
//!
//! 3. With `LARP_NATIVE_KEYMAP=1` (`crate::keymap`, alone or with the
//!    above) the same compile detour also puts in the keys by action: a
//!    second set of ours (`larp_keys`) and two named + compiled sources per
//!    binding (the named-source map grows to as many groups as needed), and
//!    the event detour compiles again when `keymap::apply` asks.
//!
//! Hook patterns as `crate::menucursor` (the code bytes of build 1.0.2.1 are
//! compared before anything is written or called; another build gets no
//! hook and a warning), whose mouse handling is ported from Darner (GPL-3.0,
//! TrustNo1, git.gtahub.st/trustno1/Darner, release v2026.12.04.01); this
//! module is under the same licence.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

use crate::contextprobe::joaat;
use crate::menucursor;

const PREFERRED: usize = 0x1_4000_0000;

/// The resolver's compile of the sources (`rcx` = resolver), detoured.
const COMPILE: usize = 0x01c8_2440;
/// `push r15; push r14; push r13`: whole instructions, no branch or
/// RIP-relative operand, the function's entry.
const COMPILE_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
/// `0x1c82440..0x1c82458`: up to `mov eax, [rcx + 0x18]; mov [rsp + 0x30], rcx`.
const COMPILE_CODE: [u8; 0x18] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38,
    0x8b, 0x41, 0x18, 0x48, 0x89, 0x4c, 0x24, 0x30,
];
/// Its call of `BUILD_SOURCE` (`0x1c82602`) and its tail `jmp NOTIFY` (`0x1c82671`).
const COMPILE_BUILD_CALL: usize = 0x01c8_2602;
const COMPILE_BUILD_CALL_BYTES: [u8; 5] = [0xe8, 0x29, 0x5d, 0x54, 0x02];
const COMPILE_TAIL: usize = 0x01c8_2671;
const COMPILE_TAIL_BYTES: [u8; 5] = [0xe9, 0x7a, 0x39, 0xc1, 0x03];

/// Adds a mapping set of the root to the resolver (`rcx` = resolver, `edx` = set hash).
const ACTIVATE_SET: usize = 0x041c_7c00;
/// `0x41c7c00..0x41c7c38`: reads `[rcx]` (root) and the set map at `root + 0x70/+0x78`.
const ACTIVATE_SET_CODE: [u8; 0x38] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x88,
    0x00, 0x00, 0x00, 0xc5, 0xf9, 0x7f, 0x74, 0x24, 0x70, 0x48, 0x8b, 0x01, 0x48, 0x89, 0x4c, 0x24,
    0x28, 0x48, 0x85, 0xc0, 0x0f, 0x84, 0xe9, 0x06, 0x00, 0x00, 0x41, 0x89, 0xd0, 0x8b, 0x48, 0x70,
    0x48, 0x8b, 0x50, 0x78, 0xe8, 0x87, 0x0c, 0xec,
];
/// Compiles one source key (`rcx` = resolver, `edx` = count, `r8` = items,
/// `r9d` = key, 5th = user overrides or null).
const BUILD_SOURCE: usize = 0x041c_8330;
const BUILD_SOURCE_CODE: [u8; 0x20] = [
    0x55, 0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0x08,
    0x01, 0x00, 0x00, 0x48, 0x8d, 0xac, 0x24, 0x80, 0x00, 0x00, 0x00, 0xc5, 0xf9, 0x7f, 0x7d, 0x70,
];
/// The chain that reads the named sources from `resolver[0] + 0x20`:
/// `0x41c83c9` passes the resolver to `0x180be60`, which passes `[resolver]`
/// to `0x180c110`, which calls `0x3744e0` (`lea rax, [rcx + 0x20]; ret`).
const NAMED_CHAIN: [(usize, &[u8]); 4] = [
    (
        0x041c_83c9,
        &[
            0x48, 0x8b, 0x4d, 0x48, 0x48, 0x89, 0xda, 0x4d, 0x89, 0xf1, 0xe8, 0x88, 0x3a, 0x64,
            0xfd,
        ],
    ),
    (
        0x0180_beb2,
        &[0x4c, 0x89, 0xf1, 0xe8, 0x56, 0x02, 0x00, 0x00],
    ),
    (0x0180_c132, &[0xe8, 0xa9, 0x83, 0xb6, 0xfe]),
    (0x0037_44e0, &[0x48, 0x8d, 0x41, 0x20, 0xc3]),
];
/// Tells the resolver's listeners to rebuild (`rcx` = resolver).
const NOTIFY: usize = 0x0589_5ff0;
const NOTIFY_CODE: [u8; 0x10] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40, 0x8b, 0x59, 0x3c, 0x48, 0x85,
];

/// The mapper's device listener: queues one event (`rcx` = mapper, `rdx` = event).
const QUEUE_EVENT: usize = 0x041c_94d0;
const QUEUE_EVENT_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8d, 0x71, 0x08, 0x48, 0x89, 0xcb, 0x48, 0x89,
    0xd7, 0x48, 0x89, 0xf1, 0xe8, 0x57, 0xb6, 0xe3, 0xfb, 0x8b, 0x83, 0xc0, 0x26, 0x00, 0x00, 0x85,
];
/// Where the title hands `QUEUE_EVENT` to a device (`lea rax, [rip - 0x1d3b897]; mov [rcx], rax; ret`).
const LISTENER_SETTER: usize = 0x05f0_4d60;
const LISTENER_SETTER_CODE: [u8; 11] = [
    0x48, 0x8d, 0x05, 0x69, 0x47, 0x2c, 0xfe, 0x48, 0x89, 0x01, 0xc3,
];
/// The mapper object, as `0x41c9310` gives it to the device (`lea rax, [rip + 0x69ae6ef]`).
const MAPPER: usize = 0x0ab7_7b90;
const MAPPER_REF: usize = 0x041c_949a;
const MAPPER_REF_CODE: [u8; 7] = [0x48, 0x8d, 0x05, 0xef, 0xe6, 0x9a, 0x06];
/// The device index of the mapper's first slot (`mov r9b, [rip + 0x69b0d9e]` in `0x41c9310`).
const SLOT0_DEVICE: usize = 0x0ab7_a0e8;
const SLOT0_REF: usize = 0x041c_9343;
const SLOT0_REF_CODE: [u8; 7] = [0x44, 0x8a, 0x0d, 0x9e, 0x0d, 0x9b, 0x06];
/// The device list (32 pointers) and the keyboard+mouse device.
const DEVICES: usize = 0x09ab_14c8;
const KBM_DEVICE: usize = 0x09ab_1bc0;

/// The mapper applies its event queue (no arguments), detoured.
const PROCESS_EVENTS: usize = 0x041c_b9e0;
const PROCESS_EVENTS_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
const PROCESS_EVENTS_CODE: [u8; 0x18] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x78,
    0xc5, 0xf8, 0x29, 0x7c, 0x24, 0x60, 0xc5, 0xf8,
];

/// The parsed control data's size, and where its maps are.
const ROOT_SIZE: usize = 0x98;
const ROOT_NAMED: usize = 0x20;
const ROOT_SETS: usize = 0x70;
/// The resolver's fields.
const RESOLVER_COMPILED: usize = 0x18;
const RESOLVER_ACTIONS: usize = 0x28;
const RESOLVER_LAYOUT: usize = 0x48;

/// The parameters (the parameter table at `0x65efe60`).
const MOUSE_LEFT: u32 = 0x1000;
const MOUSE_RIGHT: u32 = 0x1001;
const MOUSE_MIDDLE: u32 = 0x1002;
const MOUSE_EXTRABTN1: u32 = 0x1003;
const MOUSE_EXTRABTN2: u32 = 0x1004;
const MOUSE_WHEEL_UP: u32 = 0x1008;
const MOUSE_WHEEL_DOWN: u32 = 0x1009;
const CURSOR_X: u32 = 0x2000;
const CURSOR_Y: u32 = 0x2001;
const CURSOR_ACCEPT: u32 = 0x2002;
const MOUSE_X: u32 = 0x100a;
const MOUSE_Y: u32 = 0x100b;
const PAD_LX: u32 = 0x3010;
const PAD_LY: u32 = 0x3011;
const PAD_RX: u32 = 0x3012;
const PAD_RY: u32 = 0x3013;
const INVALID_SOURCE: u32 = 0xf000;

/// Sequences of the data: `NONZERO` (918 of the 1,154 mappings, the
/// `*_HOLD` actions included) and `PRESSED, PRESSED` (a double press).
const SEQ_DIRECT: u32 = 0x96d0_4da8;
const SEQ_DOUBLE: u32 = 0xfbe1_582a;

/// Event flags as the devices send them (`0x43a1890`, `0xa75a50`).
const EVENT_VALUE: u32 = 3;
const EVENT_PRESSED: u32 = 3 | 4;
const EVENT_RELEASED: u32 = 3 | 8;

const SUMMARY_EVERY_US: u64 = 5_000_000;

/// One mouse source of ours: its name hash, parameters, and the key of the
/// compiled source that lists it.
struct Source {
    name: &'static str,
    param: u32,
    param2: u32,
}

const SOURCES: [Source; 13] = [
    Source {
        name: "CURSOR_X",
        param: CURSOR_X,
        param2: INVALID_SOURCE,
    },
    Source {
        name: "CURSOR_Y",
        param: CURSOR_Y,
        param2: INVALID_SOURCE,
    },
    Source {
        name: "MOUSE_LEFT",
        param: MOUSE_LEFT,
        param2: CURSOR_ACCEPT,
    },
    Source {
        name: "MOUSE_RIGHT",
        param: MOUSE_RIGHT,
        param2: INVALID_SOURCE,
    },
    Source {
        name: "MOUSE_MIDDLE",
        param: MOUSE_MIDDLE,
        param2: INVALID_SOURCE,
    },
    Source {
        name: "MOUSE_WHEEL_UP",
        param: MOUSE_WHEEL_UP,
        param2: INVALID_SOURCE,
    },
    Source {
        name: "MOUSE_WHEEL_DOWN",
        param: MOUSE_WHEEL_DOWN,
        param2: INVALID_SOURCE,
    },
    Source {
        name: "MOUSE_EXTRABTN1",
        param: MOUSE_EXTRABTN1,
        param2: INVALID_SOURCE,
    },
    Source {
        name: "MOUSE_EXTRABTN2",
        param: MOUSE_EXTRABTN2,
        param2: INVALID_SOURCE,
    },
    Source {
        name: "MOUSE_X",
        param: MOUSE_X,
        param2: INVALID_SOURCE,
    },
    Source {
        name: "MOUSE_Y",
        param: MOUSE_Y,
        param2: INVALID_SOURCE,
    },
    // The weapon wheel's selection (`INPUT_RADIAL_MENU_NAV_*`): the same
    // relative axes in sources of their own, so the wheel keeps its own
    // flags (the look sources take the camera's invert option).
    Source {
        name: "RADIAL_MOUSE_X",
        param: MOUSE_X,
        param2: INVALID_SOURCE,
    },
    Source {
        name: "RADIAL_MOUSE_Y",
        param: MOUSE_Y,
        param2: INVALID_SOURCE,
    },
];
const S_X: usize = 0;
const S_Y: usize = 1;
const S_LEFT: usize = 2;
const S_RIGHT: usize = 3;
const S_MIDDLE: usize = 4;
const S_WHEEL_UP: usize = 5;
const S_WHEEL_DOWN: usize = 6;
const S_X1: usize = 7;
const S_X2: usize = 8;
const S_MOUSE_X: usize = 9;
const S_MOUSE_Y: usize = 10;
const S_RADIAL_X: usize = 11;
const S_RADIAL_Y: usize = 12;

/// `LARP_NATIVE_MOUSE_LOOK` (`crate::mouselook`): the look actions get the
/// mouse's relative axes, with the flags of the stick mapping the layout has
/// active (bit 1 = whole axis, bit 0 = inverted: the title's invert option).
const LOOK_MAPPINGS: [(&str, u32, usize, &[u32]); 2] = [
    ("INPUT_LOOK_LR", SEQ_DIRECT, S_MOUSE_X, &[PAD_RX, PAD_LX]),
    ("INPUT_LOOK_UD", SEQ_DIRECT, S_MOUSE_Y, &[PAD_RY, PAD_LY]),
];
const _: () = assert!(joaat("INPUT_LOOK_LR") == 0xa987_235f);
const _: () = assert!(joaat("INPUT_LOOK_UD") == 0xd204_7988);
/// With the mouse look (`crate::mouselook`): the weapon/radial wheel's
/// selection by the mouse's relative axes, as the PC reference (`INPUT_RADIAL_MENU_NAV_LR/UD`
/// = `Mouse_Move_X/Y`; in the GTA VI data only `PAD_RX/RY`, whole axis), with
/// the flags of the wheel's own stick mapping in the active sets.
///
/// The GTA VI's weapon wheel itself: the context the title asks for when
/// `INPUT_OPEN_WHEEL_MENU` completes (`0x632df0af`, `0x19cfa60` at that
/// very frame, measured with the pad's LB) has 27 actions of its own, the named
/// `INPUT_OPEN_WHEEL_MENU` and 26 without a name; its only stick axes are
/// `0xC3F35F77` (`PAD_RX`, whole axis) and `0xD234FBFA` (`PAD_RY`, whole
/// axis): the wheel's selection by the right stick, so the mouse's axes go
/// there too (the title's control data, `keymap_default.tsv`).
const RADIAL_MAPPINGS: [(&str, u32, usize, &[u32]); 4] = [
    ("INPUT_RADIAL_MENU_NAV_LR", SEQ_DIRECT, S_RADIAL_X, &[PAD_RX, PAD_LX]),
    ("INPUT_RADIAL_MENU_NAV_UD", SEQ_DIRECT, S_RADIAL_Y, &[PAD_RY, PAD_LY]),
    ("0xC3F35F77", SEQ_DIRECT, S_RADIAL_X, &[PAD_RX, PAD_LX]),
    ("0xD234FBFA", SEQ_DIRECT, S_RADIAL_Y, &[PAD_RY, PAD_LY]),
];
/// The general rule of the sticks: an axis of the right stick that is
/// the own action of a context switching the camera off (`INPUT_LOOK_LR` and
/// `INPUT_LOOK_UD` disallowed) gets the mouse's relative axes as a source of
/// its own, as the wheel above (the camera does not read the mouse there).
/// Generated from the control data: the car theft's
/// minigame (`0xF4FDC93B`: `0x8CA2E22A`/`0xBBA2A415`) and
/// the other stick minigames. Lines `action`, `X|Y`, `contexts`, `mode`
/// (`posicao:<contexts>` or `delta`, [`mouse_axis_position_contexts`]) (tabs).
const MOUSE_AXES_TSV: &str = include_str!("keymap_mouse_axes.tsv");

/// [`MOUSE_AXES_TSV`]: `(action, source, contexts)`, the wheel's own left out.
pub(crate) fn mouse_axes() -> &'static [(&'static str, usize, Vec<u32>)] {
    static LIST: LazyLock<Vec<(&'static str, usize, Vec<u32>)>> = LazyLock::new(|| {
        MOUSE_AXES_TSV
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .filter_map(|l| {
                let f: Vec<&str> = l.split('\t').collect();
                let source = match f.get(1).map(|s| s.trim()) {
                    Some("X") => S_RADIAL_X,
                    Some("Y") => S_RADIAL_Y,
                    _ => return None,
                };
                let action = f[0].trim();
                if action.is_empty() || RADIAL_MAPPINGS.iter().any(|r| r.0 == action) {
                    return None;
                }
                let contexts = f
                    .get(2)
                    .map(|v| v.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()).collect())
                    .unwrap_or_default();
                Some((&*Box::leak(action.to_owned().into_boxed_str()), source, contexts))
            })
            .collect()
    });
    &LIST
}

/// The contexts where the title reads an axis of [`MOUSE_AXES_TSV`] as the
/// stick's POSITION (4th column `posicao:<hashes>`, a subset of the row's
/// contexts; `delta` = as a motion): there `crate::nativekbm` sends the
/// centred axis, not the motion.
pub(crate) fn mouse_axis_position_contexts() -> &'static [u32] {
    static LIST: LazyLock<Vec<u32>> = LazyLock::new(|| {
        let mut out = Vec::new();
        for l in MOUSE_AXES_TSV.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
            let f: Vec<&str> = l.split('\t').collect();
            let row: Vec<u32> = f
                .get(2)
                .map(|v| v.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()).collect())
                .unwrap_or_default();
            let Some(hashes) = f.get(3).and_then(|m| m.trim().strip_prefix("posicao:")) else {
                continue;
            };
            for h in hashes.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()) {
                if row.contains(&h) && !out.contains(&h) {
                    out.push(h);
                }
            }
        }
        out
    });
    &LIST
}

/// Whole axis, not inverted: what the default layout's `PAD_RX/RY` use.
const FLAGS_WHOLE_AXIS: u8 = 2;

/// The mappings of ours: the PC reference ones (`GameMenuMouse`/`FrontendMenu`):
/// X/Y = mouse position, accept = left, cancel = right, scroll = wheel,
/// scroll click = middle, forward/backward = mouse buttons 1/2 (`EXTRABTN1/2`).
const MAPPINGS: [(&str, u32, usize); 19] = [
    ("INPUT_CURSOR_X", SEQ_DIRECT, S_X),
    ("INPUT_CURSOR_Y", SEQ_DIRECT, S_Y),
    ("INPUT_CURSOR_ACCEPT", SEQ_DIRECT, S_LEFT),
    ("INPUT_CURSOR_ACCEPT_HOLD", SEQ_DIRECT, S_LEFT),
    ("INPUT_CURSOR_ACCEPT_DOUBLE_CLICK", SEQ_DOUBLE, S_LEFT),
    ("INPUT_CURSOR_CANCEL", SEQ_DIRECT, S_RIGHT),
    ("INPUT_CURSOR_CANCEL_HOLD", SEQ_DIRECT, S_RIGHT),
    ("INPUT_CURSOR_CANCEL_DOUBLE_CLICK", SEQ_DOUBLE, S_RIGHT),
    ("INPUT_CURSOR_SCROLL_UP", SEQ_DIRECT, S_WHEEL_UP),
    ("INPUT_CURSOR_SCROLL_DOWN", SEQ_DIRECT, S_WHEEL_DOWN),
    ("INPUT_CURSOR_SCROLL_CLICK", SEQ_DIRECT, S_MIDDLE),
    ("INPUT_CURSOR_SCROLL_HOLD", SEQ_DIRECT, S_MIDDLE),
    ("INPUT_CURSOR_SCROLL_DOUBLE_CLICK", SEQ_DOUBLE, S_MIDDLE),
    ("INPUT_CURSOR_FORWARD_CLICK", SEQ_DIRECT, S_X1),
    ("INPUT_CURSOR_FORWARD_HOLD", SEQ_DIRECT, S_X1),
    ("INPUT_CURSOR_FORWARD_DOUBLE_CLICK", SEQ_DOUBLE, S_X1),
    ("INPUT_CURSOR_BACKWARD_CLICK", SEQ_DIRECT, S_X2),
    ("INPUT_CURSOR_BACKWARD_HOLD", SEQ_DIRECT, S_X2),
    ("INPUT_CURSOR_BACKWARD_DOUBLE_CLICK", SEQ_DOUBLE, S_X2),
];

// The action hashes the PC reference natives use (femga's table), checked here.
const _: () = assert!(joaat("INPUT_CURSOR_X") == 0xd6c4_ecdc);
const _: () = assert!(joaat("INPUT_CURSOR_ACCEPT") == 0x9d2a_ea88);
const _: () = assert!(joaat("INPUT_CURSOR_CANCEL") == 0x2756_8539);
const _: () = assert!(joaat("INPUT_CURSOR_SCROLL_UP") == 0x6280_0c92);
const _: () = assert!(joaat("INPUT_CURSOR_SCROLL_DOWN") == 0x8bde_7443);
// And one the data names (`Action` of `INPUT_FRONTEND_AXIS_X` = 0xFB56DD5B).
const _: () = assert!(joaat("INPUT_FRONTEND_AXIS_X") == 0xfb56_dd5b);

/// Our set's hash, and the hashes of our named and compiled sources.
const SET_NAME: &str = "larp_menu_mappings";
fn named_key(i: usize) -> u32 {
    joaat_runtime(&format!("larp_named_{}", SOURCES[i].name))
}
fn source_key(i: usize) -> u32 {
    joaat_runtime(&format!("larp_source_{}", SOURCES[i].name))
}
/// An action of our mappings: a name (`INPUT_*`, its joaat) or, for an
/// action of the GTA VI without a name, its hash as the data holds it (`0x...`).
fn action_hash(name: &str) -> u32 {
    name.strip_prefix("0x")
        .and_then(|hex| u32::from_str_radix(hex, 16).ok())
        .unwrap_or_else(|| joaat_runtime(name))
}

fn joaat_runtime(name: &str) -> u32 {
    let mut h: u32 = 0;
    for &b in name.as_bytes() {
        h = h.wrapping_add(b.to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

fn param_name(param: u32) -> &'static str {
    match param {
        MOUSE_LEFT => "MOUSE_LEFT",
        MOUSE_RIGHT => "MOUSE_RIGHT",
        MOUSE_MIDDLE => "MOUSE_MIDDLE",
        MOUSE_EXTRABTN1 => "MOUSE_EXTRABTN1",
        MOUSE_EXTRABTN2 => "MOUSE_EXTRABTN2",
        MOUSE_WHEEL_UP => "MOUSE_WHEEL_UP",
        MOUSE_WHEEL_DOWN => "MOUSE_WHEEL_DOWN",
        CURSOR_X => "CURSOR_X",
        CURSOR_Y => "CURSOR_Y",
        CURSOR_ACCEPT => "CURSOR_ACCEPT",
        MOUSE_X => "MOUSE_X",
        MOUSE_Y => "MOUSE_Y",
        INVALID_SOURCE => "INVALID_SOURCE",
        _ => "?",
    }
}

// ---------------------------------------------------------------------------
// The data of ours, in the layout of the title's maps.
// ---------------------------------------------------------------------------

/// A group of the named-source map: 16 control bytes, 16 `{key, param, param2}`.
#[repr(C, align(16))]
struct NamedGroup {
    control: [u8; 16],
    entries: [[u32; 3]; 16],
}
const _: () = assert!(size_of::<NamedGroup>() == 0xd0);

/// An entry of the set map: the key and the set's array `{_, count, items}`.
#[repr(C)]
#[derive(Clone, Copy)]
struct SetEntry {
    key: u32,
    pad: u32,
    capacity: u32,
    count: u32,
    items: *const Mapping,
}
#[repr(C, align(16))]
struct SetGroup {
    control: [u8; 16],
    entries: [SetEntry; 16],
}
const _: () = assert!(size_of::<SetGroup>() == 0x190);

/// A mapping of a set: `{action, sequence, source}`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Mapping {
    action: u32,
    sequence: u32,
    source: u32,
}
const _: () = assert!(size_of::<Mapping>() == 12);

/// An item of a compiled source: `{named source, 2nd named source, flags}`.
#[repr(C)]
#[derive(Clone, Copy)]
struct SourceItem {
    named: u32,
    named2: u32,
    /// The data's `Flags` enum: 0 is what the pad buttons and sticks use.
    flags: u8,
    pad: [u8; 3],
}
const _: () = assert!(size_of::<SourceItem>() == 12);

/// A map's header in the root: groups, entries, the groups.
#[repr(C)]
struct MapHeader {
    groups: u32,
    count: u32,
    data: usize,
}

#[repr(C, align(16))]
struct FakeRoot([u8; ROOT_SIZE]);

/// Our data; the mouse part is built once, the keys' part (`crate::keymap`)
/// at each injection. The title reads it only during the injection.
struct Data {
    /// Kept alive: the set's entry points at it.
    _mappings: Vec<Mapping>,
    sets: Box<SetGroup>,
    items: Box<[SourceItem; SOURCES.len()]>,
    root: Box<FakeRoot>,
    set_key: u32,
    /// The named-source map with the mouse sources and the keys' slots.
    named_all: Vec<NamedGroup>,
    /// The keys' set (`larp_keys`): its mappings and its sources' items.
    key_mappings: Vec<Mapping>,
    key_items: Vec<SourceItem>,
    key_set_key: u32,
}

/// Builds a named-source map of the title's layout (`0x180c110`'s search):
/// groups of 16 control bytes (`key & 0x7f`, 0x80 = empty) and 16 entries
/// `{key, param, param2}`, a key in the first group from `(key >> 7) & (n -
/// 1)` with an empty byte, at most half full (every search ends at a group
/// with an empty byte). A key twice is put once.
fn build_named_map(entries: &[[u32; 3]]) -> Vec<NamedGroup> {
    let mut groups = 1usize;
    while groups * 8 < entries.len() {
        groups *= 2;
    }
    let mask = groups - 1;
    let mut map: Vec<NamedGroup> = (0..groups)
        .map(|_| NamedGroup {
            control: [0x80; 16],
            entries: [[0; 3]; 16],
        })
        .collect();
    let mut seen = std::collections::HashSet::new();
    for e in entries {
        if !seen.insert(e[0]) {
            continue;
        }
        let mut g = (e[0] as usize >> 7) & mask;
        loop {
            if let Some(slot) = map[g].control.iter().position(|&c| c == 0x80) {
                map[g].control[slot] = (e[0] & 0x7f) as u8;
                map[g].entries[slot] = *e;
                break;
            }
            g = (g + 1) & mask;
        }
    }
    map
}

/// The mappings of ours this run: `{action, sequence, source}`; the look
/// ones only with `crate::mouselook` in (placed before this module).
fn active_mappings() -> &'static [(&'static str, u32, usize)] {
    static LIST: LazyLock<Vec<(&'static str, u32, usize)>> = LazyLock::new(|| {
        let mut list = MAPPINGS.to_vec();
        if crate::mouselook::active() {
            list.extend(
                LOOK_MAPPINGS
                    .iter()
                    .chain(&RADIAL_MAPPINGS)
                    .map(|&(action, sequence, source, _)| (action, sequence, source)),
            );
            list.extend(mouse_axes().iter().map(|&(action, source, _)| (action, SEQ_DIRECT, source)));
        }
        list
    });
    &LIST
}

/// The sources the active mappings use (each compiled once).
fn used_sources() -> Vec<usize> {
    (0..SOURCES.len()).filter(|&i| active_mappings().iter().any(|&(_, _, s)| s == i)).collect()
}

// SAFETY: plain data; the raw pointer inside points into the same struct's boxes.
unsafe impl Send for Data {}

fn build_data() -> Data {
    let mappings: Vec<Mapping> = active_mappings()
        .iter()
        .map(|&(action, sequence, source)| Mapping {
            action: action_hash(action),
            sequence,
            source: source_key(source),
        })
        .collect();
    let set_key = joaat_runtime(SET_NAME);
    let empty = SetEntry {
        key: 0,
        pad: 0,
        capacity: 0,
        count: 0,
        items: std::ptr::null(),
    };
    let mut sets = Box::new(SetGroup {
        control: [0x80; 16],
        entries: [empty; 16],
    });
    sets.control[0] = (set_key & 0x7f) as u8;
    sets.entries[0] = SetEntry {
        key: set_key,
        pad: 0,
        capacity: mappings.len() as u32,
        count: mappings.len() as u32,
        items: mappings.as_ptr(),
    };
    let mut items = Box::new(
        [SourceItem {
            named: 0,
            named2: 0,
            flags: 0,
            pad: [0; 3],
        }; SOURCES.len()],
    );
    for (i, item) in items.iter_mut().enumerate() {
        item.named = named_key(i);
    }
    Data {
        _mappings: mappings,
        sets,
        items,
        root: Box::new(FakeRoot([0; ROOT_SIZE])),
        set_key,
        named_all: Vec::new(),
        key_mappings: Vec::new(),
        key_items: Vec::new(),
        key_set_key: joaat_runtime(KEY_SET_NAME),
    }
}

/// The keys' set (`crate::keymap`).
const KEY_SET_NAME: &str = "larp_keys";

// ---------------------------------------------------------------------------
// Reading the resolver's maps (the title's layout; read only).
// ---------------------------------------------------------------------------

/// Finds `key` in a map of the title: `groups` groups of 16 control bytes
/// then 16 entries of `entry` bytes, the key first; the probe starts at
/// `(key >> 7) & (groups - 1)` and stops at a group with an empty byte.
///
/// # Safety
/// `data` is a live map of that layout with `groups` groups (a power of two).
unsafe fn map_find(
    groups: u32,
    data: usize,
    stride: usize,
    entry: usize,
    key: u32,
) -> Option<usize> {
    if groups == 0 || data == 0 || !groups.is_power_of_two() {
        return None;
    }
    let mask = groups - 1;
    let wanted = (key & 0x7f) as u8;
    let mut group = (key >> 7) & mask;
    for _ in 0..groups {
        let base = data + group as usize * stride;
        // SAFETY: inside the map, by contract.
        let control = unsafe { std::slice::from_raw_parts(base as *const u8, 16) };
        for (slot, &c) in control.iter().enumerate() {
            let at = base + 0x10 + slot * entry;
            // SAFETY: as above.
            if c == wanted && unsafe { (at as *const u32).read() } == key {
                return Some(at);
            }
        }
        if control.contains(&0x80) {
            return None;
        }
        group = (group + 1) & mask;
    }
    None
}

/// The `{sequence, source}` pairs the resolver has for an action.
///
/// # Safety
/// `resolver` is a live resolver, not being changed by another thread.
unsafe fn action_pairs(resolver: usize, action: u32) -> Vec<(u32, u32)> {
    // SAFETY: the resolver's per-action map, by contract.
    unsafe {
        let groups = ((resolver + RESOLVER_ACTIONS) as *const u32).read();
        let data = ((resolver + RESOLVER_ACTIONS + 8) as *const usize).read();
        let Some(at) = map_find(groups, data, 0x210, 0x20, action) else {
            return Vec::new();
        };
        let count = ((at + 0xc) as *const u32).read() as usize;
        let pairs = ((at + 0x10) as *const usize).read();
        if pairs == 0 || count > 64 {
            return Vec::new();
        }
        (0..count)
            .map(|i| {
                let p = (pairs + i * 8) as *const u32;
                (p.read(), p.add(1).read())
            })
            .collect()
    }
}

/// Whether the resolver has a compiled source `key`, and its list's length.
///
/// # Safety
/// As [`action_pairs`].
unsafe fn compiled_len(resolver: usize, key: u32) -> Option<u32> {
    // SAFETY: the resolver's compiled-source map, by contract.
    unsafe {
        let groups = ((resolver + RESOLVER_COMPILED) as *const u32).read();
        let data = ((resolver + RESOLVER_COMPILED + 8) as *const usize).read();
        map_find(groups, data, 0x190, 0x18, key).map(|at| ((at + 0xc) as *const u32).read())
    }
}

/// The flags (and parameter) of the stick axis an action has in the
/// resolver's active sets: its `{sequence, source}` pairs, each source looked
/// up in the root's source map (`root + 0x30`, the map `0x1c82440` compiles;
/// items `{named, named2, flags}`) and each named source in the root's
/// named-source map (`root + 0x20`, `{key, param, param2}`). The first of
/// `wanted` (right stick, then left: the southpaw layouts) with the whole
/// axis (flags bit 1) wins.
///
/// # Safety
/// `resolver` is the resolver the title just compiled and `root` its control data.
unsafe fn stick_flags(resolver: usize, root: usize, action: u32, wanted: &[u32]) -> Option<(u8, u32)> {
    let mut found: Vec<(u8, u32)> = Vec::new();
    // SAFETY: the resolver and its root, by contract (read only).
    unsafe {
        let (src_groups, src_data) = (((root + 0x30) as *const u32).read(), ((root + 0x38) as *const usize).read());
        let (named_groups, named_data) =
            (((root + ROOT_NAMED) as *const u32).read(), ((root + ROOT_NAMED + 8) as *const usize).read());
        for (_, source) in action_pairs(resolver, action) {
            let Some(at) = map_find(src_groups, src_data, 0x190, 0x18, source) else {
                continue;
            };
            let count = ((at + 0xc) as *const u32).read() as usize;
            let items = ((at + 0x10) as *const usize).read();
            if items == 0 || count > 16 {
                continue;
            }
            for i in 0..count {
                let item = ((items + i * 12) as *const SourceItem).read_unaligned();
                let Some(entry) = map_find(named_groups, named_data, 0xd0, 0xc, item.named) else {
                    continue;
                };
                let param = ((entry + 4) as *const u32).read();
                if wanted.contains(&param) && item.flags & 2 != 0 {
                    found.push((item.flags, param));
                }
            }
        }
    }
    wanted.iter().find_map(|w| found.iter().copied().find(|&(_, p)| p == *w))
}

/// The flags each look source got last (logged when they change).
static LOOK_FLAGS_LOGGED: Mutex<[Option<(u8, u32)>; 6]> = Mutex::new([None; 6]);

// ---------------------------------------------------------------------------
// The compile detour.
// ---------------------------------------------------------------------------

type CompileFn = unsafe extern "C" fn(usize);
type ActivateSetFn = unsafe extern "C" fn(usize, u32);
type BuildSourceFn = unsafe extern "C" fn(usize, u32, *const SourceItem, u32, usize);
type NotifyFn = unsafe extern "C" fn(usize);
type QueueEventFn = unsafe extern "C" fn(usize, *const Event);
type ProcessEventsFn = unsafe extern "C" fn();

/// `LARP_MENU_MAPPINGS=1`: the `INPUT_CURSOR_*` (and look) mappings and the
/// mouse events.
static MAPPINGS_ON: LazyLock<bool> =
    LazyLock::new(|| std::env::var("LARP_MENU_MAPPINGS").is_ok_and(|v| v.trim() == "1"));
/// `LARP_NATIVE_KEYMAP=1` (`crate::keymap`): the keys by action.
static KEYS_ON: LazyLock<bool> = LazyLock::new(crate::keymap::requested);

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_COMPILE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_PROCESS: AtomicUsize = AtomicUsize::new(0);
/// The mappings went into a resolver at least once.
static INJECTED: AtomicBool = AtomicBool::new(false);
/// The events go to the mapper (the queue detour is in).
static EVENTS_LIVE: AtomicBool = AtomicBool::new(false);
static INJECTIONS: AtomicU64 = AtomicU64::new(0);
static DATA: LazyLock<Mutex<Data>> = LazyLock::new(|| Mutex::new(build_data()));

thread_local! {
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

/// The switch is on (asked for; the hooks may still have been refused):
/// the menu mappings (`LARP_MENU_MAPPINGS`) or the keys (`LARP_NATIVE_KEYMAP`).
pub(crate) fn requested() -> bool {
    *MAPPINGS_ON || *KEYS_ON
}

/// The mouse goes to the title's mapper now.
pub(crate) fn live() -> bool {
    *MAPPINGS_ON && EVENTS_LIVE.load(Ordering::Relaxed) && INJECTED.load(Ordering::Relaxed)
}

/// The resolvers our mappings went into (compiled again on `keymap::apply`).
static RESOLVERS: Mutex<Vec<usize>> = Mutex::new(Vec::new());

/// In place of `COMPILE`: the title's compile, then ours.
unsafe extern "C" fn compile_hook(resolver: usize) {
    let original = ORIGINAL_COMPILE.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached.
    unsafe { std::mem::transmute::<usize, CompileFn>(original)(resolver) };
    if INSIDE.with(|c| c.replace(true)) {
        return;
    }
    // SAFETY: the title's resolver, on the thread that just compiled it.
    unsafe { inject(resolver) };
    INSIDE.with(|c| c.set(false));
}

/// The flags of the action's active pad mapping on `axis`, or on the other
/// stick's same axis (the southpaw sets): its `{sequence, source}` pairs,
/// each source in the root's source map and each named source in the
/// root's named-source map, as [`stick_flags`] (any flags).
///
/// # Safety
/// As [`stick_flags`].
unsafe fn pad_axis_flags(resolver: usize, root: usize, action: u32, axis: u32) -> Option<u8> {
    let mirror = axis ^ 2;
    // SAFETY: the resolver and its root, by contract (read only).
    unsafe {
        let (src_groups, src_data) = (((root + 0x30) as *const u32).read(), ((root + 0x38) as *const usize).read());
        let (named_groups, named_data) =
            (((root + ROOT_NAMED) as *const u32).read(), ((root + ROOT_NAMED + 8) as *const usize).read());
        let mut other = None;
        for (_, source) in action_pairs(resolver, action) {
            let Some(at) = map_find(src_groups, src_data, 0x190, 0x18, source) else {
                continue;
            };
            let count = ((at + 0xc) as *const u32).read() as usize;
            let items = ((at + 0x10) as *const usize).read();
            if items == 0 || count > 16 {
                continue;
            }
            for i in 0..count {
                let item = ((items + i * 12) as *const SourceItem).read_unaligned();
                let Some(entry) = map_find(named_groups, named_data, 0xd0, 0xc, item.named) else {
                    continue;
                };
                let param = ((entry + 4) as *const u32).read();
                if param == axis {
                    return Some(item.flags);
                }
                if param == mirror && other.is_none() {
                    other = Some(item.flags);
                }
            }
        }
        other
    }
}

/// Adds our sets and sources to `resolver` through the title's functions:
/// the menu set (`INPUT_CURSOR_*`, look; `LARP_MENU_MAPPINGS`) and the keys'
/// set (`crate::keymap`; `LARP_NATIVE_KEYMAP`).
///
/// # Safety
/// `resolver` is the resolver the title just compiled, on its thread.
unsafe fn inject(resolver: usize) {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || resolver == 0 {
        return;
    }
    // SAFETY: the resolver's first fields (the title just used them).
    let (root, layout) = unsafe {
        (
            (resolver as *const usize).read(),
            ((resolver + RESOLVER_LAYOUT) as *const u32).read(),
        )
    };
    if root == 0 || layout == 0 {
        static LOGGED: AtomicBool = AtomicBool::new(false);
        if !LOGGED.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                resolver = format_args!("{resolver:#x}"),
                root = format_args!("{root:#x}"),
                layout = format_args!("{layout:#x}"),
                "menu mappings: the resolver has no control data or no layout yet: nothing added this time"
            );
        }
        return;
    }
    {
        let mut list = RESOLVERS.lock().unwrap_or_else(|e| e.into_inner());
        if !list.contains(&resolver) {
            list.push(resolver);
        }
    }
    let menu = *MAPPINGS_ON;
    let keys = *KEYS_ON;
    let mut data = DATA.lock().unwrap_or_else(|e| e.into_inner());
    let used: Vec<usize> = if menu { used_sources() } else { Vec::new() };
    let mappings: &[(&str, u32, usize)] = if menu { active_mappings() } else { &[] };

    // The keys' slots and mappings, from the title's own mappings of each
    // action (its sequences; a stick's flags) read before ours go in.
    let plan = keys.then(|| {
        let ours_sources: std::collections::HashSet<u32> = (0..SOURCES.len()).map(source_key).collect();
        let sequences = |action: u32| -> Vec<u32> {
            // SAFETY: the resolver, by contract.
            let mut seqs: Vec<u32> = unsafe { action_pairs(resolver, action) }
                .into_iter()
                .filter(|&(_, source)| !ours_sources.contains(&source) && !is_key_source(source))
                .map(|(seq, _)| seq)
                .collect();
            seqs.sort_unstable();
            seqs.dedup();
            seqs
        };
        // SAFETY: the resolver the title just compiled and its root.
        let stick = |action: u32, axis: u32| unsafe { pad_axis_flags(resolver, root, action, axis) };
        crate::keymap::plan(&sequences, &stick)
    });
    if let Some(plan) = &plan {
        let mut known = KEY_SOURCES.lock().unwrap_or_else(|e| e.into_inner());
        known.extend(plan.slots.iter().map(|s| s.source));
    }

    // Ours must be new to the resolver.
    let clash = used
        .iter()
        .map(|&i| (SOURCES[i].name.to_owned(), source_key(i)))
        .chain(plan.iter().flat_map(|p| p.slots.iter().map(|s| (format!("key slot {:#010x}", s.named), s.source))))
        // SAFETY: the resolver, by contract.
        .find(|&(_, key)| unsafe { compiled_len(resolver, key) }.is_some());
    if let Some((what, key)) = clash {
        tracing::warn!(
            source = %what,
            key = format_args!("{key:#010x}"),
            "menu mappings: the title already has a source with our key: nothing added"
        );
        return;
    }
    let before: Vec<usize> = mappings
        .iter()
        // SAFETY: the resolver, by contract.
        .map(|&(action, _, _)| unsafe { action_pairs(resolver, action_hash(action)) }.len())
        .collect();

    // The copy of the root with our two maps.
    // SAFETY: the root is the title's 0x98-byte control data.
    unsafe {
        std::ptr::copy_nonoverlapping(root as *const u8, data.root.0.as_mut_ptr(), ROOT_SIZE);
    }
    // The named sources: the mouse's, then the keys' slots.
    let mut named_entries: Vec<[u32; 3]> = SOURCES
        .iter()
        .enumerate()
        .map(|(i, s)| [named_key(i), s.param, s.param2])
        .collect();
    if let Some(plan) = &plan {
        named_entries.extend(plan.slots.iter().map(|s| [s.named, s.param, INVALID_SOURCE]));
        data.key_mappings = plan
            .mappings
            .iter()
            .map(|&(action, sequence, source, _)| Mapping { action, sequence, source })
            .collect();
        data.key_items = plan
            .slots
            .iter()
            .map(|s| SourceItem {
                named: s.named,
                named2: 0,
                flags: s.flags,
                pad: [0; 3],
            })
            .collect();
    }
    data.named_all = build_named_map(&named_entries);
    let key_set_key = data.key_set_key;
    // The set map: the menu set (slot 0, built once) and the keys' set.
    {
        let key_count = data.key_mappings.len() as u32;
        let key_items = data.key_mappings.as_ptr();
        let sets = &mut *data.sets;
        sets.control[1] = 0x80;
        sets.entries[1] = SetEntry {
            key: 0,
            pad: 0,
            capacity: 0,
            count: 0,
            items: std::ptr::null(),
        };
        if plan.is_some() {
            sets.control[1] = (key_set_key & 0x7f) as u8;
            sets.entries[1] = SetEntry {
                key: key_set_key,
                pad: 0,
                capacity: key_count,
                count: key_count,
                items: key_items,
            };
        }
    }
    let named_groups = data.named_all.len() as u32;
    let named = MapHeader {
        groups: named_groups,
        count: named_entries.len() as u32,
        data: data.named_all.as_ptr() as usize,
    };
    let sets = MapHeader {
        groups: 1,
        count: 1 + u32::from(plan.is_some()),
        data: &*data.sets as *const SetGroup as usize,
    };
    // The look sources take the flags of the layout's stick mapping (the
    // title's invert option), read before ours go in.
    if menu && crate::mouselook::active() {
        let mut logged = LOOK_FLAGS_LOGGED.lock().unwrap_or_else(|e| e.into_inner());
        for (k, &(action, _, source, wanted)) in LOOK_MAPPINGS.iter().chain(&RADIAL_MAPPINGS).enumerate() {
            // SAFETY: the resolver the title just compiled and its root.
            let got = unsafe { stick_flags(resolver, root, action_hash(action), wanted) };
            let flags = got.map_or(FLAGS_WHOLE_AXIS, |(f, _)| f);
            data.items[source].flags = flags;
            let now = Some((flags, got.map_or(0, |(_, p)| p)));
            if logged[k] != now {
                logged[k] = now;
                tracing::info!(
                    action,
                    source = param_name(SOURCES[source].param),
                    flags,
                    inverted = flags & 1 != 0,
                    from = %got.map_or_else(
                        || "none found: whole axis, not inverted".to_owned(),
                        |(_, p)| crate::inputnames::param_label(p),
                    ),
                    resolver = format_args!("{resolver:#x}"),
                    "mouse look: invert from the title's set (the flags of the active stick mapping, bit 0 = inverted)"
                );
            }
        }
    }
    let fake = data.root.0.as_mut_ptr() as usize;
    // SAFETY: inside our 0x98-byte copy.
    unsafe {
        ((fake + ROOT_NAMED) as *mut MapHeader).write_unaligned(named);
        ((fake + ROOT_SETS) as *mut MapHeader).write_unaligned(sets);
    }
    // SAFETY: addresses of the title's functions (bytes compared at install).
    let (activate, build, notify) = unsafe {
        (
            std::mem::transmute::<usize, ActivateSetFn>(base + ACTIVATE_SET),
            std::mem::transmute::<usize, BuildSourceFn>(base + BUILD_SOURCE),
            std::mem::transmute::<usize, NotifyFn>(base + NOTIFY),
        )
    };
    // SAFETY: the title's functions (bytes compared at install) on the
    // title's thread; `resolver[0]` is the root again before anything else
    // of the title runs here, and our data outlives the calls (the title
    // copies what it keeps into its own allocations).
    unsafe {
        (resolver as *mut usize).write(fake);
        if menu {
            activate(resolver, data.set_key);
            for &i in &used {
                build(resolver, 1, &data.items[i], source_key(i), 0);
            }
        }
        if let Some(plan) = &plan {
            activate(resolver, key_set_key);
            for (item, slot) in data.key_items.iter().zip(&plan.slots) {
                build(resolver, 1, item, slot.source, 0);
            }
        }
        (resolver as *mut usize).write(root);
    }

    let first = !INJECTED.swap(true, Ordering::Relaxed);
    let n = INJECTIONS.fetch_add(1, Ordering::Relaxed) + 1;
    let mut missing = 0usize;
    for (i, &(action, sequence, source)) in mappings.iter().enumerate() {
        let key = source_key(source);
        // SAFETY: the resolver, by contract.
        let pairs = unsafe { action_pairs(resolver, action_hash(action)) };
        let ours = pairs.contains(&(sequence, key));
        let compiled = unsafe { compiled_len(resolver, key) };
        if !ours || compiled.is_none() {
            missing += 1;
            tracing::warn!(
                action,
                in_action_map = ours,
                compiled = ?compiled,
                "menu mappings: a mapping of ours is not in the resolver after adding it"
            );
        } else if first {
            let s = &SOURCES[source];
            tracing::info!(
                action,
                mappings_before = before[i],
                mappings_after = pairs.len(),
                source = format_args!(
                    "INVALID_SOURCE -> {}{}",
                    param_name(s.param),
                    if s.param2 == INVALID_SOURCE {
                        String::new()
                    } else {
                        format!(" + {}", param_name(s.param2))
                    }
                ),
                sequence = if sequence == SEQ_DOUBLE {
                    "PRESSED,PRESSED (0xfbe1582a)"
                } else {
                    "NONZERO (0x96d04da8)"
                },
                flags = data.items[source].flags,
                compiled_params = compiled.unwrap_or(0),
                "menu mappings: mapping added"
            );
        }
    }
    // The keys: every mapping in the action's map and every source compiled.
    let mut key_missing = 0usize;
    if let Some(plan) = &plan {
        let mut lines = 0;
        for &(action, sequence, source, index) in &plan.mappings {
            // SAFETY: the resolver, by contract.
            let in_map = unsafe { action_pairs(resolver, action) }.contains(&(sequence, source));
            // SAFETY: as above.
            let compiled = unsafe { compiled_len(resolver, source) };
            if !in_map || compiled.is_none() {
                key_missing += 1;
                if lines < 8 {
                    lines += 1;
                    tracing::warn!(
                        binding = %crate::keymap::id_of(index),
                        action = format_args!("{action:#010x}"),
                        sequence = format_args!("{sequence:#010x}"),
                        in_action_map = in_map,
                        compiled = ?compiled,
                        "keymap: a key mapping of ours is not in the resolver after adding it"
                    );
                }
            }
        }
        if key_missing == 0 || key_missing < plan.mappings.len() {
            crate::keymap::note_injected();
        }
        // SAFETY: the resolver the title just compiled, ours in.
        unsafe { log_sequences(resolver, plan) };
    }
    drop(data);
    // SAFETY: the title's function; the resolver is whole again.
    unsafe { notify(resolver) };
    if menu && (first || missing != 0 || n <= 4) {
        tracing::info!(
            resolver = format_args!("{resolver:#x}"),
            root = format_args!("{root:#x}"),
            layout = format_args!("{layout:#x}"),
            injection = n,
            mappings = mappings.len(),
            look = crate::mouselook::active(),
            missing,
            "menu mappings: INPUT_CURSOR_* mappings added after the title compiled its control data; listeners told"
        );
    }
    if let Some(plan) = &plan {
        static KEY_LINES: AtomicU64 = AtomicU64::new(0);
        if key_missing != 0 || KEY_LINES.fetch_add(1, Ordering::Relaxed) < 4 {
            tracing::info!(
                resolver = format_args!("{resolver:#x}"),
                layout = format_args!("{layout:#x}"),
                injection = n,
                slots = plan.slots.len(),
                slots_with_key = plan.with_key,
                mappings = plan.mappings.len(),
                missing = key_missing,
                stick_flags_from_title = plan.stick_flags_from_title,
                esc_in_game_only = plan.esc_game,
                mirror_without_pad = plan.mirror_without_pad,
                named_groups,
                "keymap: KEY_* mappings added (by action, native sources of ours) after the title compiled its control data; listeners told"
            );
            tracing::info!(
                check = %plan.stick_check.join("; "),
                "keymap: stick sign check (the engine's sticks: +1 right/down; MOVE_UD with the title's flags 2: W -> -1 = forward, as the pad's stick up)"
            );
            for (group, count, sample) in &plan.groups {
                tracing::info!(
                    group = %group,
                    keys = count,
                    sample = %sample,
                    "keymap: KEY_* mappings added in group"
                );
            }
        }
    }
}

/// The compiled sources of the keys' slots (for the sequences: a pair of
/// ours is not the title's).
static KEY_SOURCES: LazyLock<Mutex<std::collections::HashSet<u32>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashSet::new()));

/// Actions whose pad and key sequences are logged at each injection (once
/// per distinct content): the cases measured (E, M, Tab and its tap/hold
/// actions) and the mouse's attack.
const SEQUENCE_REPORT: [&str; 9] = [
    "INPUT_ENTER",
    "INPUT_MAP",
    "INPUT_OPEN_WHEEL_MENU",
    "INPUT_QUICK_EQUIP_ITEM",
    "INPUT_TOGGLE_HOLSTER",
    "INPUT_PICKUP",
    "INPUT_SURRENDER",
    "INPUT_FRONTEND_SELECT",
    "INPUT_ATTACK",
];
static SEQUENCES_LOGGED: LazyLock<Mutex<std::collections::HashMap<u32, String>>> =
    LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

/// A sequence's name where the data names it (the title's control data).
fn sequence_label(seq: u32) -> String {
    let name = match seq {
        SEQ_DIRECT => "NONZERO",
        SEQ_DOUBLE => "PRESSED,PRESSED",
        0xe68a_4a98 => "weapon (Weapon, 0.8)",
        0x7a23_5616 => "PRESSED",
        0x3514_be4e => "PRESSED then DOWN 150 ms (hold)",
        0x44a2_7fb3 => "PRESSED then DOWN 200 ms (hold)",
        0x643b_144a => "PRESSED then RELEASED in 350 ms (tap)",
        0xac2f_cc52 => "PRESSED then RELEASED in 200 ms (tap)",
        0x254b_1c19 => "PRESSED then DOWN",
        _ => "",
    };
    if name.is_empty() {
        format!("{seq:#010x}")
    } else {
        format!("{name} ({seq:#010x})")
    }
}

/// `keymap: sequence pad vs key`: per reported action, the title's own
/// pairs `{sequence, source}` against our key pairs, read back from the
/// resolver after the injection.
///
/// # Safety
/// `resolver` is the resolver the title just compiled, on its thread.
unsafe fn log_sequences(resolver: usize, plan: &crate::keymap::Plan) {
    let ours: std::collections::HashSet<u32> = (0..SOURCES.len()).map(source_key).collect();
    let mut logged = SEQUENCES_LOGGED.lock().unwrap_or_else(|e| e.into_inner());
    for name in SEQUENCE_REPORT {
        let action = joaat_runtime(name);
        // SAFETY: the caller's promise.
        let pairs = unsafe { action_pairs(resolver, action) };
        let pad: Vec<String> = pairs
            .iter()
            .filter(|&&(_, src)| !ours.contains(&src) && !is_key_source(src))
            .map(|&(seq, src)| format!("{} on {src:#010x}", sequence_label(seq)))
            .collect();
        let key: Vec<String> = pairs
            .iter()
            .filter(|&&(_, src)| is_key_source(src))
            .map(|&(seq, src)| {
                let param = plan.slots.iter().find(|s| s.source == src).map_or(INVALID_SOURCE, |s| s.param);
                format!("{} on {}", sequence_label(seq), crate::inputnames::param_label(param))
            })
            .collect();
        let pad_seqs: std::collections::BTreeSet<u32> =
            pairs.iter().filter(|&&(_, src)| !ours.contains(&src) && !is_key_source(src)).map(|&(q, _)| q).collect();
        let key_seqs: std::collections::BTreeSet<u32> =
            pairs.iter().filter(|&&(_, src)| is_key_source(src)).map(|&(q, _)| q).collect();
        let line = format!("{} | {}", pad.join("; "), key.join("; "));
        if logged.get(&action) == Some(&line) {
            continue;
        }
        logged.insert(action, line);
        tracing::info!(
            action = name,
            pad = %if pad.is_empty() { "none".to_owned() } else { pad.join("; ") },
            key = %if key.is_empty() { "none".to_owned() } else { key.join("; ") },
            same_sequences = pad_seqs == key_seqs,
            resolver = format_args!("{resolver:#x}"),
            "keymap: sequence pad vs key (the title's pairs of the action against ours, read back after the injection)"
        );
    }
}

fn is_key_source(source: u32) -> bool {
    KEY_SOURCES.lock().unwrap_or_else(|e| e.into_inner()).contains(&source)
}

/// `crate::keymap::apply`: the title's compile again for each resolver
/// (our hook puts the keys in use in). On the mapper's thread, under its
/// lock (the event queue's detour).
fn recompile() {
    let base = BASE.load(Ordering::Acquire);
    let list = RESOLVERS.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for &resolver in &list {
        // SAFETY: the title's compile entry (our detour, bytes compared at
        // install) with a resolver it compiled before, under the mapper's lock
        // as its own callers (`0x1c823c0`) hold it.
        unsafe { std::mem::transmute::<usize, CompileFn>(base + COMPILE)(resolver) };
    }
    tracing::info!(
        resolvers = list.len(),
        frame = larp_gpu::frame::current(),
        "keymap: control data compiled again for the new keys (keymap::apply)"
    );
}

// ---------------------------------------------------------------------------
// The events.
// ---------------------------------------------------------------------------

/// A device event as the title's devices build it.
#[repr(C)]
struct Event {
    id: u32,
    flags: u32,
    zero: u32,
    value: f32,
}

/// What was last sent, per button, and the cursor.
struct Sent {
    buttons: u8,
    wheel_up_down: bool,
    wheel_down_down: bool,
    x: f32,
    y: f32,
    have_xy: bool,
}

static SENT: Mutex<Sent> = Mutex::new(Sent {
    buttons: 0,
    wheel_up_down: false,
    wheel_down_down: false,
    x: -1.0,
    y: -1.0,
    have_xy: false,
});
static EVENTS_SENT: AtomicU64 = AtomicU64::new(0);
static PRESSES_SENT: AtomicU64 = AtomicU64::new(0);
static UPDATES_OURS: AtomicU64 = AtomicU64::new(0);
static UPDATES_KEPT: AtomicU64 = AtomicU64::new(0);
static NEXT_SUMMARY_US: AtomicU64 = AtomicU64::new(0);
static LOGGED_FIRST_EVENT: AtomicBool = AtomicBool::new(false);

fn now_us() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_micros() as u64
}

fn read_u8(rva: usize) -> u8 {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: an RVA inside the mapped image (checked at install).
    unsafe { ((base + rva) as *const u8).read() }
}

/// The device index the events carry: the mapper's first slot's (the
/// user's pad), else the keyboard+mouse device's place in the device list.
fn device_index() -> u8 {
    let slot0 = read_u8(SLOT0_DEVICE);
    if slot0 != 0xff {
        return slot0;
    }
    let base = BASE.load(Ordering::Acquire);
    (0..32u8)
        .find(|&i| {
            // SAFETY: the 32-pointer device list inside the image.
            unsafe {
                ((base + DEVICES + i as usize * 8) as *const usize).read() == base + KBM_DEVICE
            }
        })
        .unwrap_or(0xff)
}

/// In place of `PROCESS_EVENTS`: the mouse queued, then the title's function.
unsafe extern "C" fn process_events_hook() {
    // Under the mapper's lock, as the title's list of active contexts wants.
    crate::contextprobe::poll_cursor_contexts();
    menucursor::watch_state();
    if *KEYS_ON && crate::keymap::take_recompile() {
        recompile();
    }
    if live() {
        if crate::nativekbm::delivers_mouse() {
            // The keyboard+mouse device sends the real mouse itself
            // (`LARP_NATIVE_KBM_MOUSE=1`): no events of ours (no duplicate).
            static LOGGED: AtomicBool = AtomicBool::new(false);
            if !LOGGED.swap(true, Ordering::Relaxed) {
                tracing::info!(
                    frame = larp_gpu::frame::current(),
                    "menu mappings: the keyboard+mouse device delivers the mouse (LARP_NATIVE_KBM_MOUSE): no mouse events of ours from now on"
                );
            }
        } else {
            push_mouse();
        }
    }
    let original = ORIGINAL_PROCESS.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached.
    unsafe { std::mem::transmute::<usize, ProcessEventsFn>(original)() };
}

fn push_mouse() {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the title's listener's address (bytes compared at install).
    let queue = unsafe { std::mem::transmute::<usize, QueueEventFn>(base + QUEUE_EVENT) };
    let device = device_index();
    let send = |param: u32, flags: u32, value: f32| {
        let event = Event {
            id: (param << 8) | device as u32,
            flags,
            zero: 0,
            value,
        };
        // SAFETY: the title's listener (bytes compared at install), called
        // on the mapper's thread inside its update (its lock is recursive).
        unsafe { queue(base + MAPPER, &event) };
        EVENTS_SENT.fetch_add(1, Ordering::Relaxed);
        if flags == EVENT_PRESSED {
            PRESSES_SENT.fetch_add(1, Ordering::Relaxed);
        }
        if !LOGGED_FIRST_EVENT.swap(true, Ordering::Relaxed) {
            tracing::info!(
                source = param_name(param),
                flags = format_args!("{flags:#x}"),
                value,
                device,
                frame = larp_gpu::frame::current(),
                "menu mappings: first mouse event queued to the input mapper"
            );
        }
    };
    let mouse = menucursor::mouse_now();
    let mut sent = SENT.lock().unwrap_or_else(|e| e.into_inner());
    const BUTTONS: [(u8, u32); 5] = [
        (menucursor::BUTTON_LEFT, MOUSE_LEFT),
        (menucursor::BUTTON_RIGHT, MOUSE_RIGHT),
        (menucursor::BUTTON_MIDDLE, MOUSE_MIDDLE),
        (menucursor::BUTTON_X1, MOUSE_EXTRABTN1),
        (menucursor::BUTTON_X2, MOUSE_EXTRABTN2),
    ];
    let ours = mouse.why_not.is_none();
    if ours {
        UPDATES_OURS.fetch_add(1, Ordering::Relaxed);
    } else {
        UPDATES_KEPT.fetch_add(1, Ordering::Relaxed);
    }
    let want = if ours { mouse.down | mouse.pressed } else { 0 };
    for (bit, param) in BUTTONS {
        let down = want & bit != 0;
        let was = sent.buttons & bit != 0;
        if down && !was {
            send(param, EVENT_PRESSED, 1.0);
            sent.buttons |= bit;
        } else if !down && was {
            send(param, EVENT_RELEASED, 0.0);
            sent.buttons &= !bit;
        }
    }
    // The wheel: a press and a let go per notch, one step per update.
    let s = &mut *sent;
    for (is_down, up, param) in [
        (&mut s.wheel_up_down, true, MOUSE_WHEEL_UP),
        (&mut s.wheel_down_down, false, MOUSE_WHEEL_DOWN),
    ] {
        if *is_down {
            send(param, EVENT_RELEASED, 0.0);
            *is_down = false;
        } else if ours && menucursor::take_notch(up) {
            send(param, EVENT_PRESSED, 1.0);
            *is_down = true;
        }
    }
    if !ours {
        menucursor::clear_notches();
    }
    if ours {
        let [x, y] = mouse.position;
        if !sent.have_xy || x != sent.x {
            send(CURSOR_X, EVENT_VALUE, x);
        }
        if !sent.have_xy || y != sent.y {
            send(CURSOR_Y, EVENT_VALUE, y);
        }
        sent.x = x;
        sent.y = y;
        sent.have_xy = true;
    }
    drop(sent);
    summary(device, mouse);
}

fn summary(device: u8, mouse: menucursor::MouseNow) {
    let now = now_us();
    let next = NEXT_SUMMARY_US.load(Ordering::Relaxed);
    if next == 0 {
        let _ = NEXT_SUMMARY_US.compare_exchange(
            0,
            now + SUMMARY_EVERY_US,
            Ordering::Relaxed,
            Ordering::Relaxed,
        );
        return;
    }
    if now < next
        || NEXT_SUMMARY_US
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
    let events = EVENTS_SENT.swap(0, Ordering::Relaxed);
    let presses = PRESSES_SENT.swap(0, Ordering::Relaxed);
    let ours = UPDATES_OURS.swap(0, Ordering::Relaxed);
    let kept = UPDATES_KEPT.swap(0, Ordering::Relaxed);
    tracing::info!(
        frame = larp_gpu::frame::current(),
        events,
        presses,
        updates_ours = ours,
        updates_kept = kept,
        kept_why = ?mouse.why_not,
        device,
        x = mouse.position[0],
        y = mouse.position[1],
        cursor_context = crate::contextprobe::cursor_context_active(),
        cursor_context_from = crate::contextprobe::cursor_context_source(),
        injections = INJECTIONS.load(Ordering::Relaxed),
        "menu mappings: mouse events queued to the input mapper in the last ~5 s"
    );
}

/// A left click on the let-go mouse goes to the title (not to capturing the
/// mouse) while the mappings are live and the title has a context with the
/// cursor actions on (`crate::contextprobe::cursor_context_active`).
pub(crate) fn wants_clicks() -> bool {
    live() && crate::contextprobe::cursor_context_active()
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

/// Places the two detours when `LARP_MENU_MAPPINGS=1` and every function and
/// reference used is build 1.0.2.1's.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !*MAPPINGS_ON && !*KEYS_ON {
        return;
    }
    let size = image_size(base);
    let checks: [(&str, usize, &[u8]); 12] = [
        ("1c82440 (compile sources)", COMPILE, &COMPILE_CODE),
        (
            "1c82602 (its call of 41c8330)",
            COMPILE_BUILD_CALL,
            &COMPILE_BUILD_CALL_BYTES,
        ),
        (
            "1c82671 (its jmp to 5895ff0)",
            COMPILE_TAIL,
            &COMPILE_TAIL_BYTES,
        ),
        ("41c7c00 (activate a set)", ACTIVATE_SET, &ACTIVATE_SET_CODE),
        (
            "41c8330 (compile a source)",
            BUILD_SOURCE,
            &BUILD_SOURCE_CODE,
        ),
        ("5895ff0 (notify)", NOTIFY, &NOTIFY_CODE),
        ("41c94d0 (mapper listener)", QUEUE_EVENT, &QUEUE_EVENT_CODE),
        (
            "5f04d60 (listener setter)",
            LISTENER_SETTER,
            &LISTENER_SETTER_CODE,
        ),
        ("41c949a (mapper object ref)", MAPPER_REF, &MAPPER_REF_CODE),
        ("41c9343 (slot 0 device ref)", SLOT0_REF, &SLOT0_REF_CODE),
        (
            "41cb9e0 (apply event queue)",
            PROCESS_EVENTS,
            &PROCESS_EVENTS_CODE,
        ),
        ("named-source chain", NAMED_CHAIN[0].0, NAMED_CHAIN[0].1),
    ];
    let bad = checks
        .iter()
        .map(|&(what, rva, code)| (what, rva, bytes_match(base, rva, code)))
        .chain(
            NAMED_CHAIN[1..]
                .iter()
                .map(|&(rva, code)| ("named-source chain", rva, bytes_match(base, rva, code))),
        )
        .find(|&(_, _, ok)| !ok);
    if let Some((what, rva, _)) = bad {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "menu mappings: not build 1.0.2.1's code: no mappings, no mouse events (LARP_MENU_MAPPINGS ignored)"
        );
        return;
    }
    if [
        MAPPER + 0x26d8,
        SLOT0_DEVICE + 1,
        DEVICES + 32 * 8,
        KBM_DEVICE + 8,
    ]
    .iter()
    .any(|&end| end > size)
    {
        tracing::warn!("menu mappings: the image is too small for build 1.0.2.1: no hooks");
        return;
    }
    BASE.store(base, Ordering::Release);
    LazyLock::force(&DATA);
    if *MAPPINGS_ON {
        menucursor::track_mouse(base);
    }
    if *KEYS_ON {
        // The table and the user's file, read now (logged once).
        let n = crate::keymap::bindings().len();
        tracing::info!(
            bindings = n,
            legacy_pad_keys = crate::keymap::legacy_pad_keys(),
            "keymap: LARP_NATIVE_KEYMAP=1: the keys go in as KEY_* mappings by action after each compile of the control data"
        );
    }

    // SAFETY: the caller's promise; the prologue is whole instructions
    // without branches or RIP-relative operands, at the function's entry.
    match unsafe {
        larp_loader::detour(
            base + COMPILE,
            &COMPILE_PROLOGUE,
            &[],
            compile_hook as *const () as usize,
            &ORIGINAL_COMPILE,
        )
    } {
        Ok(()) => tracing::info!(
            at = format_args!("{:#x}", PREFERRED + COMPILE),
            mappings = active_mappings().len(),
            sources = used_sources().len(),
            menu = *MAPPINGS_ON,
            keys = *KEYS_ON,
            "menu mappings: hook placed on the control data compile (INPUT_CURSOR_* and/or KEY_* mappings go in after each compile)"
        ),
        Err(e) => {
            tracing::warn!(error = %e, "menu mappings: compile hook not placed: no mappings");
            return;
        }
    }
    // SAFETY: as above.
    match unsafe {
        larp_loader::detour(
            base + PROCESS_EVENTS,
            &PROCESS_EVENTS_PROLOGUE,
            &[],
            process_events_hook as *const () as usize,
            &ORIGINAL_PROCESS,
        )
    } {
        Ok(()) => {
            EVENTS_LIVE.store(true, Ordering::Release);
            tracing::info!(
                at = format_args!("{:#x}", PREFERRED + PROCESS_EVENTS),
                "menu mappings: hook placed on the mapper's event queue (mouse events queued as a device would; the keyboard+mouse device is never attached to the mapper)"
            );
        }
        Err(e) => {
            tracing::warn!(error = %e, "menu mappings: event hook not placed: mappings without mouse events")
        }
    }
}
