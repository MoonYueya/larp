//! The title's prompts show the key of the ACTION while the keyboard and
//! mouse are in use, and the pad's button while the pad is
//! (build 1.0.2.1, RVAs from the preferred base `0x140000000`).
//! Off by default: `LARP_PROMPT_ICONS=native`, which also gives the icon
//! movie an icon of its own for every key and mouse source
//! (`larp_game::prompts::native_requested`, `prompts/native.rs`).
//!
//! Read from the 1.0.2.1 binary for this module:
//! - A prompt keeps actions (`{u16 id, u8 user}` pairs, `crate::promptprobe`),
//!   not buttons. Its icons come from `0x1b4e3d0(id cx, user dl, list r8,
//!   flag r9d)` (callers `0x1d87150`, `0x2260630`, `0x2271cb0`,
//!   `0x22d9920`): the action's compiled sources are looked up in the action
//!   manager `0xab778d0` (`0x50c420`) and `0x1b4e450` → `0x1b4e4a0(sources
//!   rcx, list rdx, flag r8b)` walks them. `0x1b4e4a0` is also reached from
//!   `0x22d97d0`/`0x22d98a0` (by action index) and `0x22d9ce0`.
//! - The sources: count `u32` at `+4`, items at `[+8]`, 12 bytes each:
//!   `{u32 param, u32 param2 (0xf000 = none), u8 flags (4 = no icon)}`. For
//!   each item `0x1b4e590` calls `0x1b4e7c0(param ecx, dl, r8b)` (and again
//!   for `param2` when the walk's flag is clear; with the flag set and a
//!   `param2`, `0x22d9860` gives a combined icon instead) and appends the
//!   icon to the list (`i32` icons at `+0`, count at `+0x18`: room for 6;
//!   no bound check).
//! - `0x1b4e7c0` (a leaf, 0x67 bytes, no stack) gives an icon only to
//!   `PAD_*` (`0x3000..0x3013`, tables `0x619d170`/`0x619d150`); `KEY_*`
//!   (the virtual key) and `MOUSE_*` (`0x1000 + n`) get -1: the console
//!   build has no key icon.
//! - The device in use: `[0xab7b114]` = `{param << 8 | device}` of the last
//!   input (copied from `[0x9ab14c0]` each frame by `0x2232ff0`; `0x85ea30`
//!   follows its device byte for the title's own icon set). Its source type
//!   (`param & 0xf000`) says keyboard/mouse (0, 0x1000, 0x2000) or pad
//!   (0x3000), as the PC reference's `IS_USING_KEYBOARD_AND_MOUSE`.
//!
//! - Which binding the walk gets: an action has one binding per mapping
//!   (`{sequence, source}` of the resolver; pointers in the action record's
//!   list, `record + 4` count, `+ 8` pointers; binding `+0x10` = its compiled
//!   source, `+0x41 == 1` = live, as `0x20b6080` reads them). `0x50c420`
//!   (manager `0xab778d0`) has `0x3d3f80` copy them all, under the mapper
//!   lock, into a vector of `{counter, binding}` and keeps ONLY entry [0]
//!   (`0x50c48b`). The data's pad mapping comes first and the `KEY_*`
//!   mappings of `crate::menumappings` are added after the title's compile,
//!   so every icon lookup (`0x1b4e3d0`, `0x22d97d0`, `0x22d98a0`,
//!   `0x22d9920`, `0x22d9dd0`) walked the pad binding only: measured
//!   `sources=PAD_RRIGHT` for `INPUT_FRONTEND_CANCEL` with `KEY_ESCAPE`
//!   injected (`missing=0`). The contexts (`OnFoot`) and the device slot do
//!   not enter that lookup: it is by `{id, user}` only.
//!
//! What it does (detours, the code bytes of 1.0.2.1 compared first;
//! another build gets no hook and a warning):
//! - `0x50c420` (naked entry: the return address picks the title's icon
//!   lookups, `ICON_LOOKUPS`) and `0x3d3f80`: with the keyboard and mouse in
//!   use, after the title filled the vector, the live binding with a key
//!   the icon movie has (the key table's first slot first) is swapped into
//!   entry [0], so the title keeps that one: the action's key, as the PC reference's
//!   prompts use the mapping of the device in use. With the pad, untouched.
//!   `LARP_FIRST_BINDING_KEYS` (on unless `0`): the same for EVERY other
//!   caller of `0x50c420` (the title's sequence readers: held, double press,
//!   fired; `0x50c3c0`, `0x89f7a0`, `0x18a7fc0`, `0x1736ef0`, `0x56c5bb0`,
//!   `0x22dd3c0`, `0x22d6900`; the writers `0x12e17b0`, `0x199be80`), with
//!   the active binding (state 4..=7 or fired) first, else the key/mouse one.
//! - `0x1b4e3d0`: notes the action (`id`, `user`) for the thread.
//! - `0x22d6900` (the HUD's action -> icons) and `0x22d7000` (a source ->
//!   icon): the gameplay help prompts' path. `0x22d6900` calls `0x50c420`
//!   too (its return address is in `ICON_LOOKUPS`), then `0x22d6f20` walks
//!   the binding's sources and `0x22d7000` maps `PAD_*` only, so with the
//!   keyboard and mouse in use the key binding the first-binding hook put at
//!   [0] gave no icon and the idle prompt kept the pad's. A `KEY_*`/
//!   `MOUSE_*` source now gets its native icon here.
//! - `0x1b4e4a0`: decides the device in use; with the keyboard and mouse it
//!   picks the action's key source: the item whose `param` is a
//!   `KEY_*`/`MOUSE_*` the icon movie has an icon for, the key table's first
//!   slot first (`crate::keymap`, steps N3/N5), else the list's first. After the title's walk
//!   it logs, once per (action, device, icons): action → source → icon.
//! - `0x1b4e7c0`: with the keyboard and mouse, the picked key source gets its
//!   icon (`0x100 + VK`, `0x200 + mouse`), and the action's `PAD_*` icons
//!   are dropped (-1). An action without a key source keeps its pad source:
//!   while the keyboard's stand-in pad still binds keys (until step N5),
//!   `LARP_PROMPT_KEYS_FALLBACK=virtual` (default) shows the key the stand-in
//!   pad binds to that button (only while it does: not once
//!   `crate::keymap::pad_keys_off`); `pad` shows the pad's button. With the pad
//!   in use the title's own icon is returned, untouched.
//!
//! The device: `LARP_PROMPT_DEVICE=auto` (default): the device of the last
//! real input (`crate::lastinput`'s published kind: a key, the mouse or the
//! keyboard's stand-in pad's echo is the keyboard's; a real pad's press the
//! pad's), decided at every prompt, so a switch shows on the next one drawn;
//! with that off, the title's device in use (`[0xab7b114]`, and a `PAD_*`
//! last input counts as the keyboard when the host has no pad, since only
//! the keyboard's stand-in pad can send it). `kbm` or `pad` force one.
//!
//! What is written of the title's: the order of two entries of the
//! temporary vector `0x50c420` keeps on its own stack (after `VirtualQuery`
//! says it is writable, the action key compared, on the thread that owns it;
//! same entries, same references), and the icon numbers the icon function
//! returns (never more than the list's room). The bindings, their sources,
//! the list's count and the action record are only read, each after
//! `VirtualQuery` says it is readable.
//!
//! Hook patterns as `crate::menumappings`, whose mouse handling is ported
//! from Darner (GPL-3.0, TrustNo1, git.gtahub.st/trustno1/Darner, release
//! v2026.12.04.01); this module is under the same licence.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock};
use std::time::Instant;

use larp_game::prompts::{native_combo, native_icon, native_icon_text, use_native_combos, virtual_pad_icon};

use crate::inputnames::{action_by_hash, param_label};

const PREFERRED: usize = 0x1_4000_0000;

/// An action's icons (`cx` = id, `dl` = user, `r8` = list, `r9d` = flag), detoured.
const PAIR_ICONS: usize = 0x01b4_e3d0;
/// `push r14; push rsi; push rdi; push rbx`.
const PAIR_ICONS_PROLOGUE: [u8; 5] = [0x41, 0x56, 0x56, 0x57, 0x53];
const PAIR_ICONS_CODE: [u8; 0x20] = [
    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x48, 0x4c, 0x89, 0xc6, 0x4c, 0x8d, 0x44, 0x24,
    0x34, 0x48, 0x8d, 0x7c, 0x24, 0x38, 0x44, 0x89, 0xcb, 0x66, 0x41, 0x89, 0x08, 0x41, 0x88, 0x50,
];
/// The walk of an action's sources (`rcx` = sources, `rdx` = list, `r8b` = flag), detoured.
const SOURCES: usize = 0x01b4_e4a0;
/// `push r15; push r14; push r13`.
const SOURCES_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
/// Up to the first read of `gs:[0x58]` (which the loader rewrites), not included.
const SOURCES_CODE: [u8; 0x4f] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x38,
    0x44, 0x8b, 0x72, 0x18, 0x44, 0x88, 0x44, 0x24, 0x27, 0x48, 0x85, 0xc9, 0x0f, 0x84, 0xab, 0x00,
    0x00, 0x00, 0x44, 0x89, 0xf5, 0x43, 0x8d, 0x04, 0x36, 0x48, 0x89, 0xcf, 0x81, 0xe5, 0xfe, 0xff,
    0xff, 0x7f, 0x41, 0x83, 0xfe, 0x02, 0x0f, 0x4c, 0xe8, 0x83, 0x79, 0x04, 0x00, 0x0f, 0x84, 0x8a,
    0x00, 0x00, 0x00, 0x48, 0x89, 0xd6, 0x41, 0xbc, 0x08, 0x00, 0x00, 0x00, 0x45, 0x31, 0xed,
];
/// A source parameter's icon (`ecx` = param, `dl`, `r8b`), detoured.
const ICON: usize = 0x01b4_e7c0;
/// `mov r9d, ecx; mov eax, -1`.
const ICON_PROLOGUE: [u8; 8] = [0x41, 0x89, 0xc9, 0xb8, 0xff, 0xff, 0xff, 0xff];
/// The whole leaf.
const ICON_CODE: [u8; 0x67] = [
    0x41, 0x89, 0xc9, 0xb8, 0xff, 0xff, 0xff, 0xff, 0x41, 0x81, 0xe1, 0x00, 0xf0, 0x00, 0x00, 0x41,
    0x81, 0xf9, 0x00, 0x30, 0x00, 0x00, 0x75, 0x3b, 0x41, 0x89, 0xc9, 0x41, 0x81, 0xe1, 0xfc, 0x3f,
    0xff, 0xff, 0x41, 0x81, 0xf9, 0x10, 0x30, 0x00, 0x00, 0x41, 0x0f, 0x95, 0xc1, 0x41, 0x08, 0xd0,
    0x41, 0x80, 0xf0, 0x01, 0x45, 0x08, 0xc8, 0x74, 0x1b, 0x81, 0xc1, 0x00, 0xd0, 0xff, 0xff, 0x83,
    0xf9, 0x13, 0x77, 0x0f, 0x89, 0xc8, 0x48, 0x8d, 0x0d, 0x63, 0xe9, 0x64, 0x04, 0x48, 0x8d, 0x04,
    0x81, 0x8b, 0x00, 0xc3, 0x0f, 0xb6, 0xc2, 0x8d, 0x84, 0x48, 0xe0, 0x9f, 0xff, 0xff, 0x48, 0x8d,
    0x0d, 0x2b, 0xe9, 0x64, 0x04, 0xeb, 0xe6,
];
/// `push rsi; push rdi; sub rsp, 0x48`.
const HUD_ACTION: usize = 0x022d_6900;
const HUD_ACTION_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x48];
const HUD_ACTION_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x48, 0x4c, 0x89, 0xc6, 0x4c, 0x8d, 0x44, 0x24, 0x24, 0x48, 0x8d,
    0x7c, 0x24, 0x28, 0x66, 0x41, 0x89, 0x08, 0x41, 0x88, 0x50, 0x02, 0x48, 0x8d, 0x0d, 0xae, 0x0f,
];
/// `push rsi; push rdi; push rbx; sub rsp, 0x40`.
const HUD_ITEM: usize = 0x022d_6f20;
const HUD_ITEM_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40];
const HUD_ITEM_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x40, 0x48, 0x8b, 0x01, 0x48, 0x89, 0xce, 0x48, 0x89, 0xd7,
    0x48, 0x89, 0x44, 0x24, 0x20, 0x48, 0x8b, 0x49, 0x08, 0x48, 0x89, 0x4c, 0x24, 0x28, 0x48, 0x85,
];
/// The HUD's input-icon descriptor parser (`0x5b6c900(owner, name, out)`):
/// its `name` is the C string the prompt gives (`~INPUT_CONTEXT~`,
/// `ACTION_...`, `BLIP_...`), the last place a prompt names what it shows.
/// Counted and named only (`prompt icons: the HUD names an input icon ...`).
const HUD_DESC: usize = 0x05b6_c900;
/// `push r15; push r14; push r13; push r12; push rsi`.
const HUD_DESC_PROLOGUE: [u8; 9] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56];
const HUD_DESC_CODE: [u8; 0x20] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x48,
    0x01, 0x00, 0x00, 0x41, 0xc7, 0x40, 0x1c, 0x06, 0x00, 0x00, 0x00, 0x48, 0x85, 0xd2, 0x0f, 0x84,
];

/// The `k_%u_0` keyboard sprite-name formatter (`0x5de0c60(out, kind,
/// number, ...) -> out`): the name the icon widget turns into a sprite. A
/// read-only probe names what the HUD asks for in each device mode before
/// anything rewrites it.
const HUD_SPRITE: usize = 0x05de_0c60;
/// `push rsi; sub rsp, 0x30`.
const HUD_SPRITE_PROLOGUE: [u8; 5] = [0x56, 0x48, 0x83, 0xec, 0x30];
const HUD_SPRITE_CODE: [u8; 0x20] = [
    0x56, 0x48, 0x83, 0xec, 0x30, 0x48, 0x8d, 0x44, 0x24, 0x50, 0xba, 0x1e, 0x00, 0x00, 0x00, 0x48,
    0x89, 0xce, 0x4c, 0x89, 0x00, 0x4c, 0x89, 0x48, 0x08, 0x4c, 0x8d, 0x05, 0xa1, 0x89, 0x9a, 0x00,
];

/// The Scaleform UI event dispatcher (`ecx` = event hash, `rdx`/`r8`/`r9` =
/// event arguments), read-only: names every event the menu system gets around
/// a prompt build or a device change. No argument is changed, nothing is
/// replayed.
const SF_DISPATCH: usize = 0x00d8_f300;
/// `push r14; push rsi; push rdi; push rbp; push rbx`.
const SF_DISPATCH_PROLOGUE: [u8; 6] = [0x41, 0x56, 0x56, 0x57, 0x55, 0x53];
/// Up to `mov rbx, rdx` (`0xd8f300..0xd8f31d`).
const SF_DISPATCH_CODE: [u8; 0x1d] = [
    0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0xc0, 0x00, 0x00, 0x00, 0x4c, 0x8d, 0x74,
    0x24, 0x30, 0x89, 0xcd, 0x4c, 0x89, 0xce, 0x4c, 0x89, 0xc7, 0x48, 0x89, 0xd3,
];
/// The two events `0x85ea30` sends for a cursor/pad device change.
const SF_KNOWN: [u32; 2] = [0xcebc_fd68, 0x4e2c_26ec];
/// The title's device in use (copied from `crate::lastinput`'s value).
const DEVICE_IN_USE: usize = 0x0ab7_b114;

/// An item's two parameters -> a combined icon (`ecx`, `edx`), detoured.
const COMBINED: usize = 0x022d_9860;
/// The HUD's source -> icon append (`ecx` = a source parameter, `dl` and `r8b`
/// flags, `r9` = the icon list `{count at +0xf0, 40-byte entries}`), detoured:
/// a `KEY_*`/`MOUSE_*` gets the icon movie's native key cap in place of the
/// nothing it used to get (0x22d7000 maps `PAD_*` alone). This is the HUD
/// game prompts' path (`0x22d6900` -> `0x22d6f20` -> here), not the action
/// walk `0x1b4e4a0`: the two never meet.
const HUD_ICON: usize = 0x022d_7000;
/// `push rsi; push rdi; sub rsp, 0x28`.
const HUD_ICON_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28];
/// Up to the `PAD_*` class branch (`0x22d7000..0x22d702d`).
const HUD_ICON_CODE: [u8; 0x2d] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x89, 0xc8, 0x25, 0x00, 0xf0, 0x00, 0x00, 0x3d, 0x00, 0x30,
    0x00, 0x00, 0x0f, 0x85, 0xa0, 0x00, 0x00, 0x00, 0x89, 0xc8, 0x25, 0xfc, 0x3f, 0xff, 0xff, 0x3d,
    0x10, 0x30, 0x00, 0x00, 0x0f, 0x95, 0xc0, 0x41, 0x08, 0xd0, 0x41, 0x80, 0xf0,
];
/// The HUD icon list's count (`+0xf0`) and room (the title checks `< 6`).
const HUD_LIST_COUNT: usize = 0xf0;
const HUD_LIST_ROOM: u32 = 6;
/// The icon appended at the HUD list entry's index: 8 bytes (icon), 4 (a
/// flag), and a word at `+0x24`.
const HUD_ENTRY_BYTES: usize = 40;

/// `push rsi; push rdi; sub rsp, 0x28`.
const COMBINED_PROLOGUE: [u8; 6] = [0x56, 0x57, 0x48, 0x83, 0xec, 0x28];
/// The whole function.
const COMBINED_CODE: [u8; 0x3f] = [
    0x56, 0x57, 0x48, 0x83, 0xec, 0x28, 0x89, 0xd7, 0xe8, 0x93, 0xd6, 0xff, 0xff, 0x89, 0xc6, 0x81,
    0xff, 0x00, 0xf0, 0x00, 0x00, 0x74, 0x09, 0x89, 0xf9, 0xe8, 0x82, 0xd6, 0xff, 0xff, 0x09, 0xc6,
    0x31, 0xc9, 0x83, 0xfe, 0x09, 0xb8, 0x0b, 0x00, 0x00, 0x00, 0x0f, 0x95, 0xc1, 0xf7, 0xd9, 0x83,
    0xc9, 0x0a, 0x83, 0xfe, 0x06, 0x0f, 0x45, 0xc1, 0x48, 0x83, 0xc4, 0x28, 0x5f, 0x5e, 0xc3,
];
/// An action's FIRST binding (`rcx` = manager `0xab778d0`, `rdx` = out
/// `{counter, binding}`, `r8` = `{u16 id, u8 user}`), detoured: it locks
/// `manager + 0x268`, has `BINDINGS` fill a vector with every binding of the
/// action and keeps only entry [0] (`0x50c48b..0x50c49a`).
const FIRST_BINDING: usize = 0x0050_c420;
/// `push r15; push r14; push rsi`.
const FIRST_BINDING_PROLOGUE: [u8; 5] = [0x41, 0x57, 0x41, 0x56, 0x56];
/// Up to and including the take of entry [0] (`0x50c420..0x50c4a3`).
const FIRST_BINDING_CODE: [u8; 0x83] = [
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0xc0, 0x00, 0x00, 0x00, 0x48, 0x8d,
    0xb1, 0x68, 0x02, 0x00, 0x00, 0x49, 0x89, 0xce, 0x4c, 0x89, 0xc3, 0x48, 0x89, 0xd7, 0x48, 0x89,
    0xf1, 0xe8, 0xfa, 0x86, 0xaf, 0xff, 0x4c, 0x8d, 0x7c, 0x24, 0x40, 0x48, 0x8d, 0x54, 0x24, 0x2c,
    0x49, 0x81, 0xc6, 0xc0, 0x02, 0x00, 0x00, 0x4d, 0x89, 0x7f, 0xf8, 0x49, 0xc7, 0x47, 0xf0, 0x08,
    0x00, 0x00, 0x00, 0x4c, 0x89, 0xf1, 0x0f, 0xb7, 0x03, 0x66, 0x89, 0x02, 0x8a, 0x43, 0x02, 0x48,
    0x8d, 0x5c, 0x24, 0x30, 0x49, 0x89, 0xd8, 0x88, 0x42, 0x02, 0xc6, 0x42, 0x03, 0x00, 0xe8, 0xfd,
    0x7a, 0xec, 0xff, 0x8b, 0x43, 0x04, 0x48, 0x85, 0xc0, 0x74, 0x78, 0x48, 0x8b, 0x4c, 0x24, 0x38,
    0x48, 0x8b, 0x11, 0x48, 0x89, 0x17, 0x4c, 0x8b, 0x41, 0x08, 0x4c, 0x89, 0x47, 0x08, 0x4d, 0x85,
    0xc0, 0x74, 0x11,
];
/// Every binding of an action (`rcx` = mapper `0xab77b90`, `rdx` = `{u16
/// id, u8 user}`, `r8` = vector `{u32 room, u32 count, entries}` of 16-byte
/// `{counter, binding}`), detoured: under the mapper lock it appends one
/// entry per pointer of the action record's list (`record + 4` count,
/// `record + 8` pointers; `0x501bdd0` gives the record).
const BINDINGS: usize = 0x003d_3f80;
/// `push r15; push r14; push r13; push r12`.
const BINDINGS_PROLOGUE: [u8; 8] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];
/// Up to and including its call of `0x501bdd0` (`0x3d3f80..0x3d3fc2`).
const BINDINGS_CODE: [u8; 0x42] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x48,
    0xc5, 0xf8, 0x29, 0x74, 0x24, 0x30, 0x48, 0x8d, 0x79, 0x08, 0x48, 0x89, 0xcb, 0x4c, 0x89, 0xc6,
    0x49, 0x89, 0xd6, 0x48, 0x89, 0xf9, 0xe8, 0x95, 0x0b, 0xc3, 0xff, 0x45, 0x0f, 0xb7, 0x06, 0x45,
    0x8a, 0x4e, 0x02, 0x48, 0x8b, 0x4b, 0x48, 0x8a, 0x93, 0x85, 0x27, 0x00, 0x00, 0xe8, 0x0e, 0x7e,
    0xc4, 0x04,
];
/// A binding: the walk needs `+8` non-null (`0x1b4e450`), its compiled
/// source is at `+0x10` (count `u32` at `+4`, 12-byte items at `+8`), and
/// `+0x41 == 1` says it is live (`0x20b6080`, `0x41cc4b0` skip the others).
const BINDING_WALKED: usize = 0x08;
const BINDING_SOURCES: usize = 0x10;
const BINDING_LIVE: usize = 0x41;
/// Its sequence state `u32` and its "fired" byte, as the title's gameplay
/// readers of `0x50c420`'s binding test them: `0x18a7fc0` = state 5/6 or 7
/// or `+0x40`; `0x89f7a0` = 5..6 (held); `0x1736ef0`, `0x56c5bb0`,
/// `0x6fa320` (through `0x22dd3c0`) = state `>= 4` -> value `+0x48`. The
/// constructor (`0x1405681`, `0x41c56f2`) leaves state 8 (rest), so
/// "active" here is state 4..=7 or `+0x40`, not `> 2`.
const BINDING_STATE: usize = 0x1c;
const BINDING_FIRED: usize = 0x40;
const ACTIVE_STATES: std::ops::RangeInclusive<u32> = 4..=7;
/// Entries of a binding vector read at most.
const MOST_BINDINGS: u32 = 16;
/// The title's icon lookups of an action's first binding: the return
/// address of each `call 0x50c420` (checked at install to be one) and the
/// function it is in. Every one passes the binding it gets to the icon walk
/// (`0x1b4e450` / `0x22d9ce0` -> `0x1b4e4a0`) or to the combined icon of
/// several actions (`0x22d9b00`, `-1` unless the sources are `PAD_*`).
const ICON_LOOKUPS: [(usize, &str); 7] = [
    (0x01b4_e405, "0x1b4e3d0 (an action's icons)"),
    (0x022d_692f, "0x22d6900 (an action's HUD icons)"),
    (0x022d_9812, "0x22d97d0 (an action's icons by handle index)"),
    (0x022d_98d8, "0x22d98a0 (an action's icons by action index)"),
    (0x022d_9997, "0x22d9920 (several actions' icons)"),
    (0x022d_9e49, "0x22d9dd0 (several actions' icons)"),
    (0x022d_9ee2, "0x22d9dd0 (one action's icons)"),
];
/// The last input, `{param << 8 | device}` (the device in use).
const LAST_INPUT_FRAME: usize = 0x0ab7_b114;
/// The action records (`[+0] + id * 0x160`, hash at `+0x128`) and the current user byte.
const ACTION_RECORDS: usize = 0x0ab7_7bd8;
const ACTION_RECORD_SIZE: usize = 0x160;
const ACTION_RECORD_HASH: usize = 0x128;
const CURRENT_USER: usize = 0x0ab7_a315;

/// The list's room (6 icons) and where its count is.
const LIST_ROOM: i32 = 6;
const LIST_COUNT: usize = 0x18;
/// Items read of a source list at most.
const MOST_ITEMS: u32 = 32;
const NO_SOURCE: u32 = 0xf000;
const HIDDEN_ITEM: u8 = 4;
/// Distinct (action, device, icons) lines at most, and the summary's period.
const MOST_LINES: usize = 600;
const SUMMARY_EVERY_US: u64 = 5_000_000;

static BASE: AtomicUsize = AtomicUsize::new(0);
static IMAGE_SIZE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_PAIR_ICONS: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_SOURCES: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_ICON: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_HUD_ICON: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_HUD_ACTION: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_HUD_ITEM: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_HUD_DESC: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_HUD_SPRITE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_SF_DISPATCH: AtomicUsize = AtomicUsize::new(0);

/// Scaleform events seen and distinct hashes (the hash table is run-wide,
/// bounded to [`SF_MOST_HASHES`]; the counts are per 5 s summary).
const SF_MOST_HASHES: usize = 96;
static SF_EVENTS: AtomicU64 = AtomicU64::new(0);
static SF_HASHES: [AtomicU32; SF_MOST_HASHES] = [const { AtomicU32::new(0) }; SF_MOST_HASHES];
static SF_HASH_LEN: AtomicUsize = AtomicUsize::new(0);
static SF_KNOWN_EVENTS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
/// Lines already logged per hash (three at most, then count only).
static SF_LOGGED: LazyLock<Mutex<HashMap<u32, u8>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
/// When the prompt system last resolved icons (the menus' bottom bar), and
/// when the prompts' device last changed: the interesting windows for a
/// Scaleform event.
static PROMPT_ACTIVE_US: AtomicU64 = AtomicU64::new(0);
static DEVICE_CHANGED_US: AtomicU64 = AtomicU64::new(0);

fn recent_us(at: &AtomicU64, now: u64, window: u64) -> bool {
    let t = at.load(Ordering::Relaxed);
    t != 0 && now.saturating_sub(t) <= window
}

/// Whether `hash` is new to the run's bounded table (at most 96).
fn note_sf_hash(hash: u32) -> bool {
    let len = SF_HASH_LEN.load(Ordering::Acquire).min(SF_MOST_HASHES);
    if (0..len).any(|i| SF_HASHES[i].load(Ordering::Relaxed) == hash) {
        return false;
    }
    if len < SF_MOST_HASHES {
        SF_HASHES[len].store(hash, Ordering::Relaxed);
        SF_HASH_LEN.store(len + 1, Ordering::Release);
        true
    } else {
        false
    }
}

/// The static event argument the title's own `0x4e2c26ec` dispatch passes
/// (`rdx` at `0x85eb87`/`0x85ebfa`, both `0x68becc5`).
const SF_REBUILD_ARG: usize = 0x068b_ecc5;
/// The device/controller-changed event the title sends to Scaleform on both
/// sides of a switch (`0x4e2c26ec`).
const SF_REBUILD_HASH: u32 = 0x4e2c_26ec;
/// Replays at most one rebuild per this long.
const REBUILD_EVERY_US: u64 = 400_000;
/// The rebuild request counters: dispatched / left out (no hook, UI not up,
/// the argument unreadable, or within the debounce).
static REBUILD_REQUESTS: AtomicU64 = AtomicU64::new(0);
static REBUILD_SKIPPED: AtomicU64 = AtomicU64::new(0);
static LAST_REBUILD_US: AtomicU64 = AtomicU64::new(0);
/// One warning per refusal reason, however often it comes back.
static REBUILD_WARNED_INACTIVE: AtomicBool = AtomicBool::new(false);
static REBUILD_WARNED_NO_UI: AtomicBool = AtomicBool::new(false);
static REBUILD_WARNED_ARG: AtomicBool = AtomicBool::new(false);
/// Inside the replay's dispatcher call (our Scaleform hook must not act on
/// the event it sends itself).
static REPLAYING: AtomicBool = AtomicBool::new(false);

/// Whether a rebuild may run now: the first one, or at least
/// `REBUILD_EVERY_US` after the last (a device can switch twice quickly).
fn rebuild_due(last_us: u64, now: u64) -> bool {
    last_us == 0 || now.saturating_sub(last_us) >= REBUILD_EVERY_US
}

/// A prompts device change: ask the window thread to replay the title's
/// `0x4e2c26ec` ("controller/device changed") into Scaleform, so the menus
/// re-resolve their prompt icons instead of keeping the first build's.
pub(crate) fn request_device_rebuild() {
    let now = now_us();
    let last = LAST_REBUILD_US.load(Ordering::Relaxed);
    if !rebuild_due(last, now) {
        REBUILD_SKIPPED.fetch_add(1, Ordering::Relaxed);
        return;
    }
    LAST_REBUILD_US.store(now.max(1), Ordering::Relaxed);
    if !crate::modules::gameinput::mouse::post_prompt_rebuild() {
        REBUILD_SKIPPED.fetch_add(1, Ordering::Relaxed);
    }
}

/// On the window thread: the title's own controller-changed event, once.
pub(crate) fn replay_device_event() {
    if !active() || base() == 0 {
        REBUILD_SKIPPED.fetch_add(1, Ordering::Relaxed);
        if !REBUILD_WARNED_INACTIVE.swap(true, Ordering::Relaxed) {
            tracing::warn!("prompt icons: the prompt hooks are not in: the title's prompts are not rebuilt on a device change");
        }
        return;
    }
    // Only after the title's prompt UI has been seen (a device switch at
    // startup must not call into Scaleform before it exists).
    if PROMPT_ACTIVE_US.load(Ordering::Relaxed) == 0 {
        REBUILD_SKIPPED.fetch_add(1, Ordering::Relaxed);
        if !REBUILD_WARNED_NO_UI.swap(true, Ordering::Relaxed) {
            tracing::warn!("prompt icons: no prompt has been built yet: the title's prompts are not rebuilt on this device change");
        }
        return;
    }
    let arg = base() + SF_REBUILD_ARG;
    if !crate::memcheck::readable(arg, 0x20) {
        REBUILD_SKIPPED.fetch_add(1, Ordering::Relaxed);
        if !REBUILD_WARNED_ARG.swap(true, Ordering::Relaxed) {
            tracing::warn!(
                at = format_args!("{:#x}", PREFERRED + SF_REBUILD_ARG),
                "prompt icons: the controller event's argument is not readable: the prompts are not rebuilt"
            );
        }
        return;
    }
    // The dispatcher reads the event value as a qword (the title's own
    // `[rsp+0x28]` is the zero-extended 32-bit source): keep that shape.
    let mut value: u64 = u64::from(read_u32(DEVICE_IN_USE));
    let dispatch = unsafe {
        std::mem::transmute::<usize, SfDispatchFn>(base() + SF_DISPATCH)
    };
    REPLAYING.store(true, Ordering::Release);
    // SAFETY: the dispatcher's code bytes were compared at install; the
    // argument is the title's own static (checked readable); the value is
    // the device in use, on the window's thread (Scaleform is not
    // thread-safe). The event is the title's own; nothing is invented.
    unsafe {
        dispatch(SF_REBUILD_HASH, arg, &mut value as *mut u64 as usize, 0);
    }
    REPLAYING.store(false, Ordering::Release);
    let n = REBUILD_REQUESTS.fetch_add(1, Ordering::Relaxed) + 1;
    tracing::info!(
        request = n,
        hash = format_args!("{SF_REBUILD_HASH:#010x}"),
        source = %param_label((value >> 8) as u32),
        frame = larp_gpu::frame::current(),
        "prompt icons: asked the title to rebuild its prompts after the device changed"
    );
}

type SfDispatchFn = unsafe extern "C" fn(u32, usize, usize, usize) -> usize;

/// In place of `0xd8f300`: counts the event, and names it when it is one of
/// the two known controller events, or when the prompts have just been built
/// or the device just changed. Three lines per hash at most, then count only.
unsafe extern "C" fn sf_dispatch_hook(hash: u32, a2: usize, a3: usize, a4: usize) -> usize {
    if REPLAYING.load(Ordering::Relaxed) {
        // Our own rebuild event: pass it through, count it nowhere.
        // SAFETY: the detour stored the copy before the hook could be reached.
        return unsafe {
            std::mem::transmute::<usize, SfDispatchFn>(ORIGINAL_SF_DISPATCH.load(Ordering::Acquire))(hash, a2, a3, a4)
        };
    }
    let n = SF_EVENTS.fetch_add(1, Ordering::Relaxed) + 1;
    let known = SF_KNOWN.iter().position(|&known| known == hash);
    if let Some(at) = known {
        SF_KNOWN_EVENTS[at].fetch_add(1, Ordering::Relaxed);
    }
    let now = now_us();
    let prompt = recent_us(&PROMPT_ACTIVE_US, now, 2_000_000);
    let device = recent_us(&DEVICE_CHANGED_US, now, 2_000_000);
    note_sf_hash(hash);
    if known.is_some() || prompt || device {
        let line = {
            let mut logged = SF_LOGGED.lock().unwrap_or_else(|e| e.into_inner());
            let at = logged.entry(hash).or_insert(0);
            if *at < 3 {
                *at += 1;
                *at
            } else {
                0
            }
        };
        if line != 0 {
            let value = read_u32(DEVICE_IN_USE);
            let callers = title_callers_rva()
                .iter()
                .map(|&rva| format!("{:#x}", PREFERRED + rva))
                .collect::<Vec<_>>()
                .join(",");
            tracing::info!(
                hash = format_args!("{hash:#010x}"),
                event = n,
                line,
                reason = if known.is_some() { "known controller event" } else if prompt { "prompt activity" } else { "device changed" },
                source = %param_label(value >> 8),
                device_byte = value & 0xff,
                prompts = if crate::lastinput::last_device_is_keyboard() == Some(true) {
                    "keyboard+mouse"
                } else if crate::lastinput::last_device_is_keyboard() == Some(false) {
                    "pad"
                } else {
                    "none"
                },
                callers = %callers,
                frame = larp_gpu::frame::current(),
                "prompt icons: scaleform event"
            );
        }
    }
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments, unchanged.
    unsafe { std::mem::transmute::<usize, SfDispatchFn>(ORIGINAL_SF_DISPATCH.load(Ordering::Acquire))(hash, a2, a3, a4) }
}
/// Calls seen on the HUD chain, for the 5 s summary: `0x22d6900` (an action's
/// HUD icons), `0x22d6f20` (an item's sources), and `0x22d7000` (a source's
/// icon) above.
static HUD_ACTION_CALLS: AtomicU64 = AtomicU64::new(0);
static HUD_ITEM_CALLS: AtomicU64 = AtomicU64::new(0);
static ORIGINAL_COMBINED: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_FIRST_BINDING: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_BINDINGS: AtomicUsize = AtomicUsize::new(0);
static ACTIVE: AtomicBool = AtomicBool::new(false);

// ---------------------------------------------------------------------------
// The stick minigames' HUD: the
// panels of the singleton `[0x9e24dd8]` (`0x2271e70`, `0x2272000`,
// `0x22722a0`) set their stick icon with `0x2271c80(hud, dl = slot, r8d =
// icon)`, `icon = 0x11 + 9 * b`: 17 the left stick, 26 the right stick, a
// number fixed in the code that goes through no action nor source, so the
// prompts' hooks above never see it. With the keyboard and mouse in use and
// a stick minigame whose right-stick axes take the mouse on
// (`crate::contextprobe::mouse_axis_context_listed`), 26 becomes the movie's
// own mouse picture (`Main_Button_0x20a`, `MOUSE_X`'s, only with
// `LARP_PROMPT_ICONS=native`). 17 stays: the left stick of those minigames
// is on the keys, and the report does not prove its picture.
// ---------------------------------------------------------------------------

/// `0x2271c80`: `movzx eax, dl; lea rax, [rax + rax*2]; shl eax, 4; mov
/// [rcx + rax + 0x1a8], r8d; mov dword [rcx + rax + 0x1d4], 0; jmp
/// 0x5727160` (a leaf; the tail call reads only `rcx`).
const STICK_HUD_ICON: usize = 0x0227_1c80;
/// The first four instructions (18 bytes, no branch nor RIP-relative operand).
const STICK_HUD_ICON_PROLOGUE: [u8; 18] = [
    0x0f, 0xb6, 0xc2, 0x48, 0x8d, 0x04, 0x40, 0xc1, 0xe0, 0x04, 0x44, 0x89, 0x84, 0x01, 0xa8, 0x01, 0x00, 0x00,
];
/// The whole function, the tail jump included.
const STICK_HUD_ICON_CODE: [u8; 0x22] = [
    0x0f, 0xb6, 0xc2, 0x48, 0x8d, 0x04, 0x40, 0xc1, 0xe0, 0x04, 0x44, 0x89, 0x84, 0x01, 0xa8, 0x01, 0x00, 0x00,
    0xc7, 0x84, 0x01, 0xd4, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xe9, 0xbe, 0x54, 0x4b, 0x03,
];
/// The left and the right stick's icon numbers (`0x11 + 9 * b`).
const LEFT_STICK_ICON: u32 = 17;
const RIGHT_STICK_ICON: u32 = 26;
/// `MOUSE_X`, whose native picture is the mouse moving.
const MOUSE_X_SOURCE: u32 = 0x100a;
static ORIGINAL_STICK_HUD: AtomicUsize = AtomicUsize::new(0);
static STICK_HUD_SWAPS: AtomicU64 = AtomicU64::new(0);
/// Calls of the setter so far, and how many are logged one by one.
static STICK_HUD_CALLS: AtomicU64 = AtomicU64::new(0);
const STICK_HUD_CALL_LINES: u64 = 64;
/// A mouse-axes context asked for this recently counts for the HUD.
const STICK_HUD_ASKED_US: u64 = 250_000;

type StickHudFn = unsafe extern "C" fn(usize, u32, u32, usize) -> u64;

/// In place of `0x2271c80`: the right stick's icon becomes the mouse's while
/// the mouse drives the minigame's stick, then the title's function.
unsafe extern "C" fn stick_hud_icon_hook(hud: usize, slot: u32, icon: u32, r9: usize) -> u64 {
    let mut given = icon;
    // A mouse-axes minigame is on (slot top at the tick or the title's
    // list), or was just asked for: the HUD may be set up in the frame of the
    // request, before the next tick (measured: no swap with "listed" only).
    let listed = crate::contextprobe::mouse_axis_context_listed() == Some(true);
    let asked = crate::contextprobe::mouse_axis_context_asked(STICK_HUD_ASKED_US);
    let kbm = keyboard_in_use();
    let mouse = larp_game::prompts::native_number(MOUSE_X_SOURCE);
    if icon == RIGHT_STICK_ICON
        && (listed || asked != 0)
        && kbm
        && let Some(mouse) = mouse
    {
        given = mouse;
        STICK_HUD_SWAPS.fetch_add(1, Ordering::Relaxed);
    }
    // The left stick (`0x2272000` slot 0 of the two-stick lockpick
    // `D8F9E406`, the `E6D44067` minigame's panel): the combined icon of the
    // keys the key table gives the left stick's actions of the context on
    // (measured: WASD = `0x303` by default,
    // a remapped stick its own combined icon). No mouse context needed.
    let mut stick_context = 0u32;
    if icon == LEFT_STICK_ICON && kbm {
        let bindings = crate::keymap::bindings();
        for context in crate::contextprobe::contexts_now(STICK_HUD_ASKED_US) {
            if let Some(keys) = stick_keys(&bindings, context, true)
                && let Some((number, combo)) = native_combo(&keys)
                && combo.len() == 4
            {
                given = number;
                stick_context = context;
                STICK_HUD_SWAPS.fetch_add(1, Ordering::Relaxed);
                break;
            }
        }
    }
    // The first calls, always (what the title asks for and why we did or did
    // not swap): the swap's conditions are measured, not assumed. Icon 17
    // (the left stick) is logged only: its picture is not proven.
    if STICK_HUD_CALLS.fetch_add(1, Ordering::Relaxed) < STICK_HUD_CALL_LINES {
        tracing::info!(
            slot = slot & 0xff,
            icon,
            given = format_args!("{given:#x}"),
            swapped = given != icon,
            mouse_axis_listed = listed,
            mouse_axis_asked = %crate::contextprobe::context_label(asked),
            keyboard_in_use = kbm,
            native_mouse_icon = ?mouse,
            left_stick_context = %crate::contextprobe::context_label(stick_context),
            shows = %native_icon_text(given),
            position_context = %crate::contextprobe::context_label(crate::contextprobe::position_axis_context()),
            swaps = STICK_HUD_SWAPS.load(Ordering::Relaxed),
            frame = larp_gpu::frame::current(),
            "prompt icons: stick minigame HUD setter 0x2271c80 called (17 = left stick -> the combined icon of its keys in the context on; 26 = right stick -> 0x20a the mouse while a mouse-axes minigame is on or asked in the last 250 ms; keyboard in use)"
        );
    }
    let original = ORIGINAL_STICK_HUD.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's own arguments, only the icon number changed.
    unsafe { std::mem::transmute::<usize, StickHudFn>(original)(hud, slot, given, r9) }
}

/// Places the stick HUD's hook (after the prompts' hooks).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
unsafe fn install_stick_hud(base: usize) {
    if !bytes_match(base, STICK_HUD_ICON, &STICK_HUD_ICON_CODE) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + STICK_HUD_ICON),
            "prompt icons: not build 1.0.2.1's 0x2271c80: the stick minigames keep the pad's stick icons"
        );
        return;
    }
    // SAFETY: the caller's promise; whole instructions without branches or
    // RIP-relative operands at the function's entry; nothing jumps inside.
    match unsafe {
        larp_loader::detour(
            base + STICK_HUD_ICON,
            &STICK_HUD_ICON_PROLOGUE,
            &[],
            stick_hud_icon_hook as *const () as usize,
            &ORIGINAL_STICK_HUD,
        )
    } {
        Ok(()) => tracing::info!(
            at = format_args!("{:#x}", PREFERRED + STICK_HUD_ICON),
            "prompt icons: stick minigame HUD hook placed: icon 26 (right stick) -> 0x20a (the mouse) while a mouse-axes minigame is on and the keyboard is in use"
        ),
        Err(e) => tracing::warn!(error = %e, "prompt icons: the stick minigame HUD hook was not placed"),
    }
}
/// The host had a pad (XInput or PlayStation) when the hook was placed.
static HOST_PAD: AtomicBool = AtomicBool::new(false);

/// Which device the prompts follow (`LARP_PROMPT_DEVICE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeviceMode {
    Auto,
    Kbm,
    Pad,
}

static DEVICE_MODE: LazyLock<DeviceMode> = LazyLock::new(|| {
    match std::env::var("LARP_PROMPT_DEVICE").unwrap_or_default().trim().to_ascii_lowercase().as_str() {
        "kbm" | "mnk" | "keyboard" | "kb" => DeviceMode::Kbm,
        "pad" | "controller" | "gamepad" => DeviceMode::Pad,
        _ => DeviceMode::Auto,
    }
});

/// An action without a key source, with the keyboard: the stand-in pad's key (`true`) or the pad's button.
static FALLBACK_VIRTUAL: LazyLock<bool> = LazyLock::new(|| {
    !matches!(
        std::env::var("LARP_PROMPT_KEYS_FALLBACK").unwrap_or_default().trim().to_ascii_lowercase().as_str(),
        "pad" | "none" | "0" | "off"
    )
});

/// `LARP_FIRST_BINDING_KEYS` (on unless `0`/`off`): with the keyboard and
/// mouse in use, EVERY caller of `0x50c420` (not only the icon lookups) gets
/// the action's active binding, else its key binding, in entry [0].
static FIRST_BINDING_KEYS: LazyLock<bool> = LazyLock::new(|| {
    !matches!(
        std::env::var("LARP_FIRST_BINDING_KEYS").unwrap_or_default().trim().to_ascii_lowercase().as_str(),
        "0" | "off" | "no" | "false"
    )
});

/// The keys each action shows first, by the action's hash (the joaat the
/// action records hold): the slots of the per-action key table of steps
/// N3/N5 (`crate::keymap`), read once at install (no lock of that table is
/// taken from the title's threads). Esc on the pause actions is also the key
/// it reaches the mapper as there (`keymap::KEY_ESC_GAME`).
static KEY_ORDER: OnceLock<HashMap<u32, Vec<u32>>> = OnceLock::new();

fn key_order_of_table() -> HashMap<u32, Vec<u32>> {
    let mut order: HashMap<u32, Vec<u32>> = HashMap::new();
    for binding in crate::keymap::bindings() {
        if binding.dir != crate::keymap::Dir::Button {
            continue;
        }
        let keys = order.entry(binding.action_hash).or_default();
        for key in binding.keys.into_iter().flatten() {
            keys.push(key);
            if key == crate::keymap::KEY_ESCAPE {
                keys.push(crate::keymap::KEY_ESC_GAME);
            }
        }
    }
    order
}

/// The key sets of the key table's axis bindings (per action, the slot's
/// keys in the order up, left, down, right), for the combined icons.
/// The keys of one stick's actions own to `context` (`PAD_LX`/`PAD_LY` for
/// the left, `PAD_RX`/`PAD_RY` for the right), in the order up, left, down,
/// right (a combined icon's); `None` unless all four have a key.
fn stick_keys(bindings: &[crate::keymap::Binding], context: u32, left: bool) -> Option<Vec<u32>> {
    use crate::keymap::Dir;
    let axes: [&str; 2] = if left { ["PAD_LX", "PAD_LY"] } else { ["PAD_RX", "PAD_RY"] };
    let mut keys = [None; 4];
    for b in bindings {
        if !b.own_contexts.contains(&context) || !axes.contains(&b.pad.split('/').next().unwrap_or("")) {
            continue;
        }
        let at = match b.dir {
            Dir::Up => 0,
            Dir::Left => 1,
            Dir::Down => 2,
            Dir::Right => 3,
            Dir::Button => continue,
        };
        if keys[at].is_none() {
            keys[at] = b.keys.iter().flatten().next().copied();
        }
    }
    keys.iter().copied().collect()
}

fn axis_key_sets() -> Vec<Vec<u32>> {
    use crate::keymap::Dir;
    let mut by_action: HashMap<u32, [[Option<u32>; 4]; 2]> = HashMap::new();
    for binding in crate::keymap::bindings() {
        let at = match binding.dir {
            Dir::Up => 0,
            Dir::Left => 1,
            Dir::Down => 2,
            Dir::Right => 3,
            Dir::Button => continue,
        };
        let slots = by_action.entry(binding.action_hash).or_default();
        for (slot, key) in binding.keys.iter().enumerate() {
            slots[slot][at] = *key;
        }
    }
    let mut sets: Vec<Vec<u32>> = Vec::new();
    // Each context's whole sticks (its two axis actions together, as the
    // stick minigames' HUD shows them): a remapped stick gets its icon too.
    let bindings = crate::keymap::bindings();
    let mut contexts: Vec<u32> =
        bindings.iter().filter(|b| b.dir != Dir::Button).flat_map(|b| b.own_contexts.iter().copied()).collect();
    contexts.sort_unstable();
    contexts.dedup();
    for context in contexts {
        for left in [true, false] {
            if let Some(keys) = stick_keys(&bindings, context, left)
                && !sets.contains(&keys)
            {
                sets.push(keys);
            }
        }
    }
    for slots in by_action.values() {
        for slot in slots {
            let keys: Vec<u32> = slot.iter().flatten().copied().collect();
            if keys.len() >= 2 && !sets.contains(&keys) {
                sets.push(keys);
            }
        }
    }
    sets.sort();
    sets
}

/// An action without a key source shows the stand-in pad's key: asked
/// (`LARP_PROMPT_KEYS_FALLBACK`), and the stand-in pad still binds keys
/// (step N5 not live, `crate::keymap::pad_keys_off`).
fn fallback_virtual() -> bool {
    *FALLBACK_VIRTUAL && !crate::keymap::pad_keys_off()
}

/// The hook is in.
pub fn active() -> bool {
    ACTIVE.load(Ordering::Relaxed)
}

fn base() -> usize {
    BASE.load(Ordering::Acquire)
}

fn read_u32(rva: usize) -> u32 {
    // SAFETY: an RVA inside the mapped image (checked against its size at install).
    unsafe { ((base() + rva) as *const u32).read_volatile() }
}

fn now_us() -> u64 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_micros() as u64
}

fn is_key_or_mouse(param: u32) -> bool {
    param <= 0xff || (0x1000..0x100c).contains(&param)
}

// ---------------------------------------------------------------------------
// The device in use.
// ---------------------------------------------------------------------------

/// 0 = not decided yet, 1 = keyboard and mouse, 2 = pad.
const DEVICE_NOT_DECIDED: u8 = 0;
const DEVICE_KEYBOARD: u8 = 1;
const DEVICE_PAD: u8 = 2;
static LAST_DEVICE: AtomicU8 = AtomicU8::new(DEVICE_NOT_DECIDED);

/// The device a prompt's icons follow ([`DeviceMode`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PromptDevice {
    Keyboard,
    Pad,
}

impl PromptDevice {
    fn is_keyboard(self) -> bool {
        self == Self::Keyboard
    }

    fn label(self) -> &'static str {
        match self {
            Self::Keyboard => "keyboard+mouse",
            Self::Pad => "pad",
        }
    }
}

/// The device a prompt's icons follow, decided at each prompt, pure.
///
/// `last_real` is the device that produced the last real input the layer
/// saw (`crate::lastinput::last_device_is_keyboard`: `Some(true)` the
/// keyboard and mouse, `Some(false)` the pad, `None` none yet). It wins: the
/// last device with real input's icons are the ones drawn, including when
/// both are in use (a pad press after a key shows the pad's, a key after the
/// pad's shows the keys), and the keyboard's stand-in pad's echo counts as
/// the keyboard and mouse (it presses only for them). With `None` (the
/// layer's last input off, or nothing real seen yet), the title's own device
/// in use `[0xab7b114]` (`title_last`) is read: a key, the mouse or the
/// cursor is the keyboard's; a pad source follows the same rules as before
/// (a real pad's press, `host_pad_recent`, is the pad; the stand-in pad's
/// echo, while it still presses for the keyboard, is the keyboard's; with
/// nothing to tell, as before).
fn prompt_device(
    mode: DeviceMode,
    last_real: Option<bool>,
    title_last: u32,
    host_pad_at_start: bool,
    host_pad_recent: bool,
    stand_in_echoes: bool,
    last_decided: u8,
) -> (PromptDevice, &'static str) {
    match (mode, last_real) {
        (DeviceMode::Kbm, _) => (PromptDevice::Keyboard, "LARP_PROMPT_DEVICE=kbm"),
        (DeviceMode::Pad, _) => (PromptDevice::Pad, "LARP_PROMPT_DEVICE=pad"),
        (DeviceMode::Auto, Some(true)) => {
            (PromptDevice::Keyboard, "the last real input the layer saw is a key or the mouse (crate::lastinput)")
        }
        (DeviceMode::Auto, Some(false)) => {
            (PromptDevice::Pad, "the last real input the layer saw is the pad (crate::lastinput: the stand-in pad's echo left out)")
        }
        (DeviceMode::Auto, None) => {
            let (kbm, why) = match (title_last >> 8) & 0xf000 {
                _ if title_last == 0 => (!host_pad_at_start, "no input yet: the host's pads at start"),
                0x0000 | 0x1000 | 0x2000 => (true, "the title's last input is a key, the mouse or the cursor"),
                0x3000 if !stand_in_echoes => {
                    (false, "the title's last input is the pad (the stand-in pad sends nothing for the keyboard and mouse: N5)")
                }
                0x3000 if host_pad_recent => {
                    (false, "the title's last input is the pad, and a host pad pressed something in the last 0.3 s")
                }
                0x3000 if last_decided == DEVICE_PAD => (false, "the title's last input is the pad: as before"),
                0x3000 => (
                    true,
                    "the title's last input is the pad, but no host pad pressed anything: the stand-in pad's echo of the keyboard/mouse",
                ),
                _ => match last_decided {
                    DEVICE_PAD => (false, "another source: as before"),
                    _ => (true, "another source: as before"),
                },
            };
            (if kbm { PromptDevice::Keyboard } else { PromptDevice::Pad }, why)
        }
    }
}

/// Whether the keyboard and mouse are in use, as [`prompt_device`] says
/// ([`DeviceMode`]), read now: the last real input's device
/// (`crate::lastinput`) wins, else the title's device in use.
fn keyboard_in_use() -> bool {
    let title_last = read_u32(LAST_INPUT_FRAME);
    let (device, why) = prompt_device(
        *DEVICE_MODE,
        crate::lastinput::last_device_is_keyboard(),
        title_last,
        HOST_PAD.load(Ordering::Relaxed),
        crate::modules::gameinput::host_pad_recent(),
        crate::lastinput::stand_in_echoes(),
        LAST_DEVICE.load(Ordering::Relaxed),
    );
    let kbm = device.is_keyboard();
    let now = if kbm { DEVICE_KEYBOARD } else { DEVICE_PAD };
    if LAST_DEVICE.swap(now, Ordering::Relaxed) != now {
        DEVICE_CHANGED_US.store(now_us().max(1), Ordering::Relaxed);
        tracing::info!(
            device = device.label(),
            why,
            last_input = format_args!("{title_last:#010x}"),
            source = %param_label(title_last >> 8),
            frame = larp_gpu::frame::current(),
            "prompt icons: the device the prompts follow changed (the last real input, crate::lastinput; else [0xab7b114], the title's device in use)"
        );
    }
    kbm
}

// ---------------------------------------------------------------------------
// The walk of one action's sources, per thread.
// ---------------------------------------------------------------------------

/// Why the icon function gave what it gave.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Why {
    /// The title's own answer.
    #[default]
    Title,
    /// The action's key source, its native icon.
    NativeKey,
    /// A pad source of an action that has a key source: no icon.
    PadHidden,
    /// A pad source of an action without a key source: the stand-in pad's key.
    VirtualKey,
}

#[derive(Clone, Copy, Default)]
struct Walk {
    on: bool,
    keyboard: bool,
    list: usize,
    /// The action's key source picked: its item's `param` and `param2`.
    chosen: Option<(u32, u32)>,
    /// Or the combined icon of the action's keys (an axis: `W` over `A S
    /// D`), with its keys.
    combo: Option<(u32, &'static [u32])>,
    /// What the icon function gave: `(param, icon, why)`.
    gave: [(u32, i32, Why); 8],
    given: u8,
    /// The action's first sources (`param`), and how many it has.
    sources: [u32; 6],
    source_count: u8,
}

thread_local! {
    /// The action `0x1b4e3d0` looks up now, on this thread.
    static ACTION: Cell<Option<(u16, u8)>> = const { Cell::new(None) };
    /// The walk `0x1b4e4a0` does now, on this thread.
    static WALK: Cell<Walk> = Cell::new(Walk::default());
    /// A `0x50c420` runs now on this thread with the keyboard in use; the
    /// `0x3d3f80` inside it takes it.
    static ARMED: Cell<Option<Armed>> = const { Cell::new(None) };
}

/// The lookup `0x50c420` does now: the action, the caller's return address
/// (RVA), and whether it is one of the icon lookups.
#[derive(Clone, Copy)]
struct Armed {
    id: u16,
    user: u8,
    caller: usize,
    icon: bool,
}

/// Whether `len` bytes at `at` are committed memory this process may write
/// (`crate::memcheck`: a kept answer only for private memory, a view asked
/// again).
fn writable(at: usize, len: usize) -> bool {
    crate::memcheck::writable(at, len)
}

/// The `{u16 id, u8 user}` pair at `key`, read through `crate::memcheck`
/// (committed, readable, no guard page; the copy survives a page gone).
fn read_pair(key: usize) -> Option<(u16, u8)> {
    if key < 0x1_0000 {
        return None;
    }
    let b: [u8; 3] = crate::memcheck::read(key)?;
    Some((u16::from_le_bytes([b[0], b[1]]), b[2]))
}

/// The hashes read per `{id, user}` (an action's record does not move to
/// another action), so each record is checked and read once.
static ACTION_HASHES: LazyLock<Mutex<HashMap<(u16, u8), Option<u32>>>> = LazyLock::new(|| Mutex::new(HashMap::new()));
const MOST_ACTION_HASHES: usize = 4096;

/// The hash the action record of `{id, user}` holds (as `0xbb77e0` reads it),
/// read only after the record's memory is checked.
fn action_hash(id: u16, user: u8) -> Option<u32> {
    if let Some(&known) = ACTION_HASHES.lock().unwrap_or_else(|e| e.into_inner()).get(&(id, user)) {
        return known;
    }
    let base = base();
    // SAFETY: bytes of the image (checked at install).
    let (records, current) = unsafe {
        (
            ((base + ACTION_RECORDS) as *const usize).read_volatile(),
            ((base + CURRENT_USER) as *const u8).read_volatile(),
        )
    };
    if id == 0 || user == 0 || user != current || records < 0x1_0000 {
        return None;
    }
    let at = records + usize::from(id) * ACTION_RECORD_SIZE + ACTION_RECORD_HASH;
    // The record the title's `0x501bdd0` gives for this pair (read by the
    // title for the same pairs, `0xbb77e0`), checked and read through
    // `crate::memcheck`; read only.
    let hash = crate::memcheck::read::<u32>(at).filter(|&h| h != 0);
    let mut known = ACTION_HASHES.lock().unwrap_or_else(|e| e.into_inner());
    if known.len() < MOST_ACTION_HASHES {
        known.insert((id, user), hash);
    }
    hash
}

fn action_text(action: Option<(u16, u8)>) -> (String, u32) {
    let Some((id, user)) = action else {
        return ("? (not through 0x1b4e3d0)".to_owned(), 0);
    };
    let hash = action_hash(id, user).unwrap_or(0);
    // The id is the action record's id, not the enum index (INPUT_GAME_MENU_ACCEPT
    // is enum 425 and record id 597): the name comes from the hash only.
    let name = match action_by_hash(hash) {
        Some(name) => name.to_owned(),
        None => format!("id {id} ({hash:#010x})"),
    };
    (name, hash)
}

/// The key source of an action's sources to show, with the keyboard.
///
/// # Safety
/// `sources` is the title's source list `0x1b4e4a0` is about to walk.
unsafe fn pick(sources: usize, walk: &mut Walk) {
    if sources == 0 {
        return;
    }
    // SAFETY: the fields `0x1b4e4a0` reads, by contract.
    let (count, items) = unsafe {
        (
            ((sources + 4) as *const u32).read_unaligned().min(MOST_ITEMS),
            ((sources + 8) as *const usize).read_unaligned(),
        )
    };
    if count == 0 || items < 0x1_0000 {
        return;
    }
    let mut candidates: Vec<(u32, u32)> = Vec::new();
    let mut keys: Vec<u32> = Vec::new();
    for i in 0..count as usize {
        let item = items + i * 12;
        // SAFETY: the items `0x1b4e4a0` walks (`count` of 12 bytes).
        let (param, param2, flags) = unsafe {
            (
                (item as *const u32).read_unaligned(),
                ((item + 4) as *const u32).read_unaligned(),
                ((item + 8) as *const u8).read(),
            )
        };
        if usize::from(walk.source_count) < walk.sources.len() {
            walk.sources[usize::from(walk.source_count)] = param;
        }
        walk.source_count = walk.source_count.saturating_add(1);
        // An item with a second parameter gets the title's combined icon
        // (`0x22d9860`) only for the D-pad (`0x22d6f00` classes `PAD_LUP` ..
        // `PAD_LLEFT` alone); keys fall back to the icon function, for both.
        if flags & HIDDEN_ITEM != 0 {
            continue;
        }
        if is_key_or_mouse(param) && native_icon(param).is_some() {
            candidates.push((param, param2));
            keys.push(param);
        }
        if is_key_or_mouse(param2) && native_icon(param2).is_some() {
            keys.push(param2);
        }
    }
    // Two or more keys of an axis: their combined icon, as the pad's D-pad pair.
    if keys.len() >= 2
        && let Some(combo) = native_combo(&keys)
    {
        walk.combo = Some(combo);
        return;
    }
    let preferred = ACTION
        .with(Cell::get)
        .and_then(|(id, user)| action_hash(id, user))
        .zip(KEY_ORDER.get())
        .and_then(|(hash, order)| {
            order
                .get(&hash)?
                .iter()
                .find_map(|&wanted| candidates.iter().copied().find(|&(param, _)| param == wanted))
        });
    walk.chosen = preferred.or_else(|| candidates.first().copied());
}

// ---------------------------------------------------------------------------
// The detours.
// ---------------------------------------------------------------------------

type PairIconsFn = unsafe extern "C" fn(u32, u32, usize, u32) -> u32;
type SourcesFn = unsafe extern "C" fn(usize, usize, u32) -> u32;
type IconFn = unsafe extern "C" fn(u32, u32, u32) -> i32;
type CombinedFn = unsafe extern "C" fn(u32, u32) -> i32;

/// In place of `0x22d9860` (an item's two parameters -> the D-pad pair icons
/// 10/11, else -1; only caller `0x1b4e590`, which then asks the icon function
/// for each parameter): with the keyboard, when the action shows a key (or
/// the stand-in pad's keys stand in), -1, so the pad pair goes through
/// [`icon_hook`] (dropped, or the stand-in pad's key of each).
unsafe extern "C" fn combined_hook(param: u32, param2: u32) -> i32 {
    // SAFETY: the copy of the function's first instructions, with the title's arguments.
    let title = unsafe { std::mem::transmute::<usize, CombinedFn>(ORIGINAL_COMBINED.load(Ordering::Acquire))(param, param2) };
    let walk = WALK.with(Cell::get);
    if title >= 0 && walk.on && walk.keyboard && (walk.chosen.is_some() || walk.combo.is_some() || fallback_virtual()) {
        return -1;
    }
    title
}

/// In place of `0x1b4e3d0`: notes the action for the thread, then the title's.
unsafe extern "C" fn pair_icons_hook(id: u32, user: u32, list: usize, flag: u32) -> u32 {
    let before = ACTION.with(|a| a.replace(Some(((id & 0xffff) as u16, (user & 0xff) as u8))));
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments.
    let given = unsafe { std::mem::transmute::<usize, PairIconsFn>(ORIGINAL_PAIR_ICONS.load(Ordering::Acquire))(id, user, list, flag) };
    ACTION.with(|a| a.set(before));
    given
}

type FirstBindingFn = unsafe extern "C" fn(usize, usize, usize) -> usize;
type BindingsFn = unsafe extern "C" fn(usize, usize, usize) -> usize;

/// In place of `0x50c420`: the title's return address is on the stack only
/// here, before any frame of ours (`r9` is not an argument of `0x50c420`).
#[unsafe(naked)]
unsafe extern "C" fn first_binding_entry() {
    core::arch::naked_asm!("mov r9, [rsp]", "jmp {from}", from = sym first_binding_from)
}

/// `0x50c420` called from `caller`: with the keyboard and mouse in use, for
/// the title's icon lookups and (`LARP_FIRST_BINDING_KEYS`, on by default)
/// for every other caller, the `0x3d3f80` it runs reorders the action's
/// bindings ([`bindings_hook`]); then the title's own function. No caller
/// keeps the binding past its call (read 1.0.2.1: each releases the
/// counter before it returns; `0x22dd3c0` hands it to `0x6fa320`, which
/// does the same).
unsafe extern "C" fn first_binding_from(manager: usize, out: usize, key: usize, caller: usize) -> usize {
    let original = ORIGINAL_FIRST_BINDING.load(Ordering::Acquire);
    let armed = {
        let _timed = crate::memcheck::timed(crate::memcheck::Hook::PromptIcons);
        let rva = caller.wrapping_sub(base());
        let icon = ICON_LOOKUPS.iter().any(|&(at, _)| at == rva);
        // The title's `{u16 id, u8 user}`, read as `0x50c420` reads it
        // (through `crate::memcheck`); read only.
        let pair = if (icon || *FIRST_BINDING_KEYS) && key >= 0x1_0000 && keyboard_in_use() { read_pair(key) } else { None };
        if let Some((id, user)) = pair {
            ARMED.with(|a| a.set(Some(Armed { id, user, caller: rva, icon })));
        }
        pair.is_some()
    };
    // SAFETY: the copy of the function's first instructions, with the title's arguments.
    let given = unsafe { std::mem::transmute::<usize, FirstBindingFn>(original)(manager, out, key) };
    if armed {
        ARMED.with(|a| a.set(None));
    }
    given
}

/// In place of `0x3d3f80`: the title's collection of every binding of the
/// action; inside an armed icon lookup, then [`put_key_binding_first`].
unsafe extern "C" fn bindings_hook(mapper: usize, key: usize, vector: usize) -> usize {
    // SAFETY: the copy of the function's first instructions, with the title's arguments.
    let given = unsafe { std::mem::transmute::<usize, BindingsFn>(ORIGINAL_BINDINGS.load(Ordering::Acquire))(mapper, key, vector) };
    if let Some(armed) = ARMED.with(Cell::take) {
        let _timed = crate::memcheck::timed(crate::memcheck::Hook::PromptIcons);
        // SAFETY: the vector the title's `0x50c420` gave `0x3d3f80`, on its own thread.
        unsafe { put_key_binding_first(armed, key, vector) };
    }
    given
}

/// One binding of an action, as read for the choice and the log.
struct BindingSeen {
    live: bool,
    /// Its sequence state (`+0x1c`) and "fired" byte (`+0x40`).
    state: u32,
    fired: bool,
    params: Vec<u32>,
    /// Its `KEY_*`/`MOUSE_*` parameters the icon movie has an icon for.
    keys: Vec<u32>,
    /// Its `KEY_*`/`MOUSE_*` parameters, icon or not.
    inputs: Vec<u32>,
}

impl BindingSeen {
    /// In a sequence or fired, as the title's gameplay readers test it.
    fn active(&self) -> bool {
        self.fired || ACTIVE_STATES.contains(&self.state)
    }
}

/// The binding at `binding`: its bytes, its compiled source and the
/// source's items each read in one go through `crate::memcheck`
/// (committed, readable, no guard page; kept answers, three reads at most).
fn binding_seen(binding: usize) -> Option<BindingSeen> {
    const LEN: usize = BINDING_LIVE + 1;
    if binding < 0x1_0000 {
        return None;
    }
    let bytes: [u8; LEN] = crate::memcheck::read(binding)?;
    let usize_at = |o: usize| usize::from_le_bytes(bytes[o..o + 8].try_into().expect("eight bytes"));
    let (walked, sources, live, state, fired) = (
        usize_at(BINDING_WALKED),
        usize_at(BINDING_SOURCES),
        bytes[BINDING_LIVE] == 1,
        u32::from_le_bytes(bytes[BINDING_STATE..BINDING_STATE + 4].try_into().expect("four bytes")),
        bytes[BINDING_FIRED] != 0,
    );
    let mut seen = BindingSeen {
        live: live && walked != 0,
        state,
        fired,
        params: Vec::new(),
        keys: Vec::new(),
        inputs: Vec::new(),
    };
    // The compiled source's count and items pointer.
    let head = if sources < 0x1_0000 { None } else { crate::memcheck::read::<[u8; 0x10]>(sources) };
    let Some(head) = head else {
        seen.live = false;
        return Some(seen);
    };
    let count = u32::from_le_bytes(head[4..8].try_into().expect("four bytes")).min(MOST_ITEMS) as usize;
    let items = usize::from_le_bytes(head[8..16].try_into().expect("eight bytes"));
    let mut item_bytes = [0u8; MOST_ITEMS as usize * 12];
    if count == 0 || items < 0x1_0000 || !crate::memcheck::read_bytes(items, &mut item_bytes[..count * 12]) {
        seen.live = false;
        return Some(seen);
    }
    for i in 0..count {
        // The 12-byte items `0x1b4e4a0` walks.
        let item = &item_bytes[i * 12..i * 12 + 12];
        let (param, param2, flags) = (
            u32::from_le_bytes(item[0..4].try_into().expect("four bytes")),
            u32::from_le_bytes(item[4..8].try_into().expect("four bytes")),
            item[8],
        );
        for p in [param, param2] {
            if p == NO_SOURCE {
                continue;
            }
            seen.params.push(p);
            if flags & HIDDEN_ITEM == 0 && is_key_or_mouse(p) && native_icon(p).is_some() && !seen.keys.contains(&p) {
                seen.keys.push(p);
            }
            if is_key_or_mouse(p) && !seen.inputs.contains(&p) {
                seen.inputs.push(p);
            }
        }
    }
    Some(seen)
}

/// The keyboard and mouse are in use and the title asks `0x50c420` for an
/// action's binding: of the action's bindings (in the title's vector,
/// `0x3d3f80`'s output), one goes to entry [0], the one `0x50c420` keeps
/// (the PC reference reads the mapping of the device in use).
/// - Icon lookups: the live binding with a key the icon movie has, the key
///   table's first slot first (`crate::keymap`), else the first such one;
///   with no live key binding and a [0] that is not live either (a hint
///   text naming an action outside its context), the key binding of that
///   same action, liveness aside.
/// - Every other caller (`LARP_FIRST_BINDING_KEYS`): the active binding (in
///   a sequence or fired: [`BindingSeen::active`]), one with a key or mouse
///   source first; else the live binding with a key or mouse source, the key
///   table's first slot first. So the title's sequence readers (held, double
///   press, fired) read the binding the keyboard drives.
///
/// Only the order of the title's own temporary vector changes (two 16-byte
/// entries swapped, same counter, same references), on the thread that
/// owns it.
///
/// # Safety
/// `key` and `vector` are what `0x50c420` gave `0x3d3f80`, which just returned.
unsafe fn put_key_binding_first(armed: Armed, key: usize, vector: usize) {
    let Armed { id, user, .. } = armed;
    let Some(asked) = read_pair(key) else {
        return;
    };
    if asked != (id, user) || vector < 0x1_0000 || !writable(vector, 0x10) {
        return;
    }
    // SAFETY: the vector `{u32 room, u32 count, entries}`, checked just above.
    let (room, count, entries) = unsafe {
        (
            (vector as *const u32).read_unaligned(),
            ((vector + 4) as *const u32).read_unaligned(),
            ((vector + 8) as *const usize).read_unaligned(),
        )
    };
    if count == 0 || count > room || entries < 0x1_0000 || !writable(entries, count.min(MOST_BINDINGS) as usize * 16) {
        tally_lookup(armed, &[], None, false);
        return;
    }
    let count = count.min(MOST_BINDINGS) as usize;
    let seen: Vec<Option<BindingSeen>> = (0..count)
        .map(|i| {
            // SAFETY: entry `i`'s binding pointer, the entries checked above.
            let binding = unsafe { ((entries + i * 16 + 8) as *const usize).read_unaligned() };
            binding_seen(binding)
        })
        .collect();
    let order = action_hash(id, user).zip(KEY_ORDER.get()).and_then(|(hash, order)| order.get(&hash));
    // The first binding that holds one of the action's keys, in the key
    // table's order, among those `fits` accepts.
    let by_order = |fits: &dyn Fn(&BindingSeen, u32) -> bool| {
        order.and_then(|wanted| {
            wanted.iter().find_map(|&k| seen.iter().position(|b| b.as_ref().is_some_and(|b| fits(b, k))))
        })
    };
    let first = |fits: &dyn Fn(&BindingSeen) -> bool| seen.iter().position(|b| b.as_ref().is_some_and(fits));
    let (picked, active) = if armed.icon {
        let live_pick = by_order(&|b, k| b.live && b.keys.contains(&k)).or_else(|| first(&|b| b.live && !b.keys.is_empty()));
        // No live key binding and the title's own [0] is not live either (a
        // hint text naming an action outside its context, e.g. "use Focus"
        // with INPUT_SPECIAL_ABILITY): the title shows [0] anyway, so with the
        // keyboard in use the key binding of that same action stands in its
        // place, the key table's first slot first (same rule, liveness aside).
        let first_live = seen.first().and_then(Option::as_ref).is_some_and(|b| b.live);
        let picked = live_pick.or_else(|| {
            if first_live {
                return None;
            }
            by_order(&|b, k| b.keys.contains(&k)).or_else(|| first(&|b| !b.keys.is_empty()))
        });
        (picked, false)
    } else {
        let active = first(&|b| b.active() && !b.inputs.is_empty()).or_else(|| first(&|b| b.active()));
        match active {
            Some(at) => (Some(at), true),
            None => (by_order(&|b, k| b.live && b.inputs.contains(&k)).or_else(|| first(&|b| b.live && !b.inputs.is_empty())), false),
        }
    };
    if let Some(at) = picked
        && at > 0
    {
        // SAFETY: two entries of the title's vector (writable, checked
        // above), on the thread running the `0x50c420` that owns it.
        unsafe {
            let first = (entries as *const [u64; 2]).read_unaligned();
            let other = ((entries + at * 16) as *const [u64; 2]).read_unaligned();
            (entries as *mut [u64; 2]).write_unaligned(other);
            ((entries + at * 16) as *mut [u64; 2]).write_unaligned(first);
        }
    }
    tally_lookup(armed, &seen, picked, active);
}

/// Counts a lookup and logs it once per (action, caller, binding shown).
fn tally_lookup(armed: Armed, seen: &[Option<BindingSeen>], picked: Option<usize>, active: bool) {
    // The menus' prompt bar is being built: Scaleform events in the next
    // couple of seconds are interesting to the probe.
    PROMPT_ACTIVE_US.store(now_us().max(1), Ordering::Relaxed);
    let Armed { id, user, caller, icon } = armed;
    let picked_binding = picked.and_then(|at| seen.get(at)).and_then(Option::as_ref);
    let shown_key = picked_binding
        .and_then(|b| if icon { b.keys.first() } else { b.inputs.first().or(b.params.first()) })
        .copied()
        .unwrap_or(NO_SOURCE);
    let new = {
        let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
        if icon {
            log.lookups += 1;
            match picked {
                Some(0) => log.key_first_already += 1,
                Some(_) => log.key_moved_first += 1,
                None => log.no_key_binding += 1,
            }
        } else {
            log.gameplay_lookups += 1;
            if picked.is_some_and(|at| at > 0) {
                log.moved_first += 1;
                log.active_moved += u64::from(active);
            }
        }
        log.lookups_seen.len() < MOST_LINES && log.lookups_seen.insert((id, caller, shown_key, active))
    };
    if new {
        let (name, hash) = action_text(Some((id, user)));
        let bindings = seen
            .iter()
            .enumerate()
            .map(|(i, b)| match b {
                None => format!("[{i}] unreadable"),
                Some(b) => format!(
                    "[{i}] {} state={}{}{}",
                    if b.params.is_empty() { "none".to_owned() } else { b.params.iter().map(|&p| param_label(p)).collect::<Vec<_>>().join("+") },
                    b.state,
                    if b.fired { " fired" } else { "" },
                    if b.live { "" } else { " (not live)" }
                ),
            })
            .collect::<Vec<_>>()
            .join("; ");
        let what = if active { "active" } else if icon { "key" } else { "key/mouse" };
        let shown = match picked {
            Some(0) => format!("[0] already: {} ({what})", param_label(shown_key)),
            Some(at) => format!("[{at}] {} moved to [0] ({what})", param_label(shown_key)),
            None if icon => "the title's [0]: no live binding with a key the icon movie has (the pad's icon stays)".to_owned(),
            None => "the title's [0]: no active binding and no live key/mouse binding".to_owned(),
        };
        let lookup = ICON_LOOKUPS.iter().find(|&&(at, _)| at == caller).map_or("gameplay", |&(_, what)| what);
        let bindings = if bindings.is_empty() { "none".to_owned() } else { bindings };
        if icon {
            tracing::info!(
                action = %name,
                hash = format_args!("{hash:#010x}"),
                id,
                user,
                lookup,
                caller = format_args!("{:#x}", PREFERRED + caller),
                bindings = %bindings,
                shown = %shown,
                frame = larp_gpu::frame::current(),
                "prompt icons: the action's bindings (0x3d3f80, the record's list) -> the one 0x50c420 keeps for the icon (keyboard+mouse in use)"
            );
        } else {
            tracing::info!(
                action = %name,
                hash = format_args!("{hash:#010x}"),
                id,
                user,
                lookup,
                caller = format_args!("{:#x}", PREFERRED + caller),
                bindings = %bindings,
                shown = %shown,
                frame = larp_gpu::frame::current(),
                "first binding: the action's bindings (0x3d3f80) -> the one 0x50c420 keeps for this caller (keyboard+mouse in use, LARP_FIRST_BINDING_KEYS)"
            );
        }
    }
    summary_if_due();
}

/// In place of `0x1b4e4a0`: picks the key source, the title's walk, the line.
unsafe extern "C" fn sources_hook(sources: usize, list: usize, flag: u32) -> u32 {
    let original = ORIGINAL_SOURCES.load(Ordering::Acquire);
    crate::lastinput::start_on_keyboard();
    let keyboard = keyboard_in_use();
    let mut walk = Walk {
        on: true,
        keyboard,
        list,
        ..Walk::default()
    };
    {
        let _timed = crate::memcheck::timed(crate::memcheck::Hook::PromptIcons);
        // SAFETY: the title's arguments.
        unsafe { pick(sources, &mut walk) };
    }
    let before = WALK.with(|w| w.replace(walk));
    // SAFETY: as above.
    let count = unsafe { std::mem::transmute::<usize, SourcesFn>(original)(sources, list, flag) };
    let done = WALK.with(|w| w.replace(before));
    {
        let _timed = crate::memcheck::timed(crate::memcheck::Hook::PromptIcons);
        report(&done);
    }
    count
}

/// The list's count now (`0` when there is no list).
fn list_count(list: usize) -> i32 {
    if list < 0x1_0000 {
        return LIST_ROOM;
    }
    // SAFETY: the list `0x1b4e4a0` fills (count at `+0x18`).
    unsafe { ((list + LIST_COUNT) as *const i32).read_unaligned() }
}

/// In place of `0x1b4e7c0`.
unsafe extern "C" fn icon_hook(param: u32, a2: u32, a3: u32) -> i32 {
    // SAFETY: the copy of the leaf's first instructions, with the title's arguments.
    let title = || unsafe { std::mem::transmute::<usize, IconFn>(ORIGINAL_ICON.load(Ordering::Acquire))(param, a2, a3) };
    let mut walk = WALK.with(Cell::get);
    if !walk.on {
        return title();
    }
    let kind = param & 0xf000;
    let (icon, why) = if !walk.keyboard {
        (title(), Why::Title)
    } else if is_key_or_mouse(param)
        && let Some((icon, keys)) = walk.combo
    {
        if keys.contains(&param) { (icon as i32, Why::NativeKey) } else { (title(), Why::Title) }
    } else if is_key_or_mouse(param) {
        match (walk.chosen, native_icon(param)) {
            (Some((p, p2)), Some(icon)) if param == p || param == p2 => (icon as i32, Why::NativeKey),
            _ => (title(), Why::Title),
        }
    } else if kind == 0x3000 && (walk.chosen.is_some() || walk.combo.is_some()) {
        (-1, Why::PadHidden)
    } else if kind == 0x3000 && fallback_virtual() {
        match virtual_pad_icon(param) {
            Some((icon, _)) => (icon as i32, Why::VirtualKey),
            None => (title(), Why::Title),
        }
    } else {
        (title(), Why::Title)
    };
    // Never more icons than the list has room for, nor one icon twice.
    let given = &walk.gave[..usize::from(walk.given).min(walk.gave.len())];
    let icon = if why != Why::Title
        && icon >= 0
        && (list_count(walk.list) >= LIST_ROOM || given.iter().any(|&(_, shown, _)| shown == icon))
    {
        -1
    } else {
        icon
    };
    if usize::from(walk.given) < walk.gave.len() {
        walk.gave[usize::from(walk.given)] = (param, icon, why);
        walk.given += 1;
        WALK.with(|w| w.set(walk));
    }
    icon
}

// ---------------------------------------------------------------------------
// The HUD's source -> icon append (`0x22d7000`).
// ---------------------------------------------------------------------------

type HudIconFn = unsafe extern "C" fn(u32, u32, u32, usize) -> i32;

/// In place of `0x22d7000`: with the keyboard and mouse in use, a key or
/// mouse source gets the icon movie's native key cap. The title's function
/// only maps `PAD_*` (a key source gives no icon), so the HUD prompts read
/// through `0x22d6900` kept the pad's picture (or none) after the binding
/// hook moved the key in. Any other source (the pad, `0xf000`) is the
/// title's.
unsafe extern "C" fn hud_icon_hook(param: u32, a2: u32, a3: u32, list: usize) -> i32 {
    let title = || unsafe {
        std::mem::transmute::<usize, HudIconFn>(ORIGINAL_HUD_ICON.load(Ordering::Acquire))(param, a2, a3, list)
    };
    HUD_ICON_CALLS.fetch_add(1, Ordering::Relaxed);
    if hud_key_wanted(keyboard_in_use(), param)
        && let Some(icon) = native_icon(param)
        && append_hud_icon(list, icon as i32)
    {
        if HUD_KEY_ICONS.fetch_add(1, Ordering::Relaxed) == 0 {
            tracing::info!(
                source = %param_label(param),
                icon = format_args!("{icon:#x}"),
                class = format_args!("Main_Button_{icon}"),
                frame = larp_gpu::frame::current(),
                "prompt icons: the HUD prompt's source is drawn as its key cap (0x22d7000; the gameplay help prompts' path)"
            );
        }
        return 1;
    }
    title()
}

/// Whether the HUD's icon function should draw `param` itself: the keyboard
/// and mouse are in use and the parameter is a key or the mouse.
fn hud_key_wanted(keyboard: bool, param: u32) -> bool {
    keyboard && is_key_or_mouse(param)
}

type HudActionFn = unsafe extern "C" fn(u32, u32, usize) -> usize;
type HudItemFn = unsafe extern "C" fn(usize, usize) -> usize;

/// In place of `0x22d6900`: counts the calls, then the title's. (`0x22d6900`
/// calls `0x50c420` at `0x22d692a` — that return address is in
/// `ICON_LOOKUPS` — so a non-zero count also shows as `binding_lookups`.)
unsafe extern "C" fn hud_action_hook(id: u32, user: u32, list: usize) -> usize {
    HUD_ACTION_CALLS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments (its first three registers; it uses no more).
    unsafe { std::mem::transmute::<usize, HudActionFn>(ORIGINAL_HUD_ACTION.load(Ordering::Acquire))(id, user, list) }
}

/// In place of `0x22d6f20`: counts the calls, then the title's.
unsafe extern "C" fn hud_item_hook(item: usize, list: usize) -> usize {
    HUD_ITEM_CALLS.fetch_add(1, Ordering::Relaxed);
    // SAFETY: as above.
    unsafe { std::mem::transmute::<usize, HudItemFn>(ORIGINAL_HUD_ITEM.load(Ordering::Acquire))(item, list) }
}

type HudDescFn = unsafe extern "C" fn(usize, usize, usize) -> usize;

/// In place of `0x5b6c900`: names the descriptor for the log, then the
/// title's parse. The descriptor string is the prompt's input (`~INPUT_...~`
/// or an `ACTION_...`/`BLIP_...` name), which is what the HUD draws.
unsafe extern "C" fn hud_desc_hook(owner: usize, desc: usize, out: usize) -> usize {
    HUD_DESC_CALLS.fetch_add(1, Ordering::Relaxed);
    if let Some(text) = c_string(desc) {
        let fresh = {
            if HUD_DESC_LOGGED.load(Ordering::Relaxed) >= 96 {
                false
            } else {
                let mut seen = HUD_DESC_SEEN.lock().unwrap_or_else(|e| e.into_inner());
                let new = seen.insert(text.clone());
                if new {
                    HUD_DESC_LOGGED.fetch_add(1, Ordering::Relaxed);
                }
                new
            }
        };
        if fresh {
            let caller = title_callers_rva().iter().find(|&&rva| rva != 0).copied().unwrap_or(0);
            tracing::info!(
                descriptor = %text,
                caller = format_args!("{:#x}", PREFERRED + caller),
                frame = larp_gpu::frame::current(),
                "prompt icons: the HUD names an input icon (0x5b6c900; ~INPUT_/ACTION_/BLIP_ descriptor)"
            );
        }
    }
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments.
    unsafe { std::mem::transmute::<usize, HudDescFn>(ORIGINAL_HUD_DESC.load(Ordering::Acquire))(owner, desc, out) }
}

/// The NUL-terminated text at `at` (at most 96 bytes), when readable.
fn c_string(at: usize) -> Option<String> {
    if at < 0x1_0000 {
        return None;
    }
    let mut buf = [0u8; 96];
    if !crate::memcheck::read_bytes(at, &mut buf) {
        return None;
    }
    let len = buf.iter().position(|&b| b == 0)?;
    if len == 0 {
        return None;
    }
    let text = std::str::from_utf8(&buf[..len]).ok()?;
    // The input-icon descriptors only; other UI strings are not our business.
    (text.contains("INPUT_")
        || text.starts_with("ACTION_")
        || text.starts_with("BLIP_")
        || text.starts_with("PAD_")
        || text.starts_with("KEY_")
        || text.starts_with('~'))
        .then(|| text.to_owned())
}

static HUD_DESC_CALLS: AtomicU64 = AtomicU64::new(0);
static HUD_DESC_LOGGED: AtomicU64 = AtomicU64::new(0);
static HUD_DESC_SEEN: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

type HudSpriteFn = unsafe extern "C" fn(usize, usize, usize, usize) -> usize;

/// In place of `0x5de0c60`: names the `k_%u_0` sprite the HUD asks for, then
/// the title's format. Read-only (the number is the caller's own argument).
unsafe extern "C" fn hud_sprite_hook(out: usize, kind: usize, number: usize, extra: usize) -> usize {
    HUD_SPRITE_CALLS.fetch_add(1, Ordering::Relaxed);
    let key = (kind & 0xffff_ffff, number & 0xffff_ffff);
    let fresh = {
        if HUD_SPRITE_LOGGED.load(Ordering::Relaxed) >= 96 {
            false
        } else {
            let mut seen = HUD_SPRITE_SEEN.lock().unwrap_or_else(|e| e.into_inner());
            let new = seen.insert(key);
            if new {
                HUD_SPRITE_LOGGED.fetch_add(1, Ordering::Relaxed);
            }
            new
        }
    };
    if fresh {
        if number <= 0xff {
            HUD_SPRITE_KEY.fetch_add(1, Ordering::Relaxed);
        } else {
            HUD_SPRITE_PAD.fetch_add(1, Ordering::Relaxed);
        }
        let sprite = format!("k_{number}_0");
        let callers = title_callers_rva()
            .iter()
            .map(|&rva| format!("{:#x}", PREFERRED + rva))
            .collect::<Vec<_>>()
            .join(",");
        tracing::info!(
            sprite = %sprite,
            number = format_args!("{number:#x}"),
            kind = format_args!("{kind:#x}"),
            callers = %callers,
            device = if keyboard_in_use() { "keyboard+mouse" } else { "pad" },
            frame = larp_gpu::frame::current(),
            "prompt icons: the HUD asks for a k_%u_0 sprite (0x5de0c60)"
        );
    }
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the title's arguments.
    unsafe { std::mem::transmute::<usize, HudSpriteFn>(ORIGINAL_HUD_SPRITE.load(Ordering::Acquire))(out, kind, number, extra) }
}

static HUD_SPRITE_CALLS: AtomicU64 = AtomicU64::new(0);
static HUD_SPRITE_KEY: AtomicU64 = AtomicU64::new(0);
static HUD_SPRITE_PAD: AtomicU64 = AtomicU64::new(0);
static HUD_SPRITE_LOGGED: AtomicU64 = AtomicU64::new(0);
static HUD_SPRITE_SEEN: LazyLock<Mutex<HashSet<(usize, usize)>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

type HudDrawFn = unsafe extern "C" fn(
    usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize, usize,
) -> usize;

/// In place of the `call 0x2a52d80` at `0x1be3fc7`: reads the icon list at
/// `rdx` (`list`; the second argument) for the log, then the title's draw.
unsafe extern "C" fn hud_draw_hook(
    a1: usize,
    list: usize,
    a3: usize,
    a4: usize,
    a5: usize,
    a6: usize,
    a7: usize,
    a8: usize,
    a9: usize,
    a10: usize,
    a11: usize,
    a12: usize,
    a13: usize,
    a14: usize,
    a15: usize,
) -> usize {
    HUD_DRAW_CALLS.fetch_add(1, Ordering::Relaxed);
    if let Some(draw) = hud_draw_of(list) {
        if draw.keyboard {
            if draw.icons[..usize::from(draw.count)].iter().any(|&icon| icon >= larp_game::prompts::KEY_ICONS) {
                HUD_DRAW_KEY.fetch_add(1, Ordering::Relaxed);
            }
        } else {
            HUD_DRAW_PAD.fetch_add(1, Ordering::Relaxed);
        }
        let fresh = {
            if HUD_DRAW_LOGGED.load(Ordering::Relaxed) >= 96 {
                false
            } else {
                let mut seen = HUD_DRAW_SEEN.lock().unwrap_or_else(|e| e.into_inner());
                let new = seen.insert(draw);
                if new {
                    HUD_DRAW_LOGGED.fetch_add(1, Ordering::Relaxed);
                }
                new
            }
        };
        if fresh {
            // Only the first few lists pay for the stack walk.
            let caller = title_callers_rva().first().copied().unwrap_or(0);
            let icons = draw.icons[..usize::from(draw.count)]
                .iter()
                .map(|&icon| format!("{icon:#x}"))
                .collect::<Vec<_>>()
                .join(",");
            tracing::info!(
                device = if draw.keyboard { "keyboard+mouse" } else { "pad" },
                icons = %icons,
                caller = format_args!("{:#x}", PREFERRED + caller),
                frame = larp_gpu::frame::current(),
                "prompt icons: the HUD draws an icon list (0x2a52d80 through 0x1be3fc7; every button picture passes here)"
            );
        }
    }
    // SAFETY: the call site's own arguments; the title's draw.
    unsafe {
        std::mem::transmute::<usize, HudDrawFn>(base() + HUD_DRAW)(
            a1, list, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13, a14, a15,
        )
    }
}

/// The icon list at `list`, as the title's draw reads it.
fn hud_draw_of(list: usize) -> Option<HudDraw> {
    let (count, icons) = hud_draw_icons(list)?;
    Some(HudDraw {
        keyboard: keyboard_in_use(),
        count,
        icons,
    })
}

/// The icons the title's draw reads from `list` (`count` at `+0x18`, icons
/// at `+0`), or `None` when the list is not readable.
fn hud_draw_icons(list: usize) -> Option<(u8, [u32; HUD_DRAW_ROOM])> {
    // The call site is this one (its bytes are compared at install) and its
    // `rdx` is the UI's own stack list: valid for the call.
    if list < 0x1_0000 {
        return None;
    }
    // SAFETY: the list the caller just built, on its stack.
    let count = unsafe { ((list + HUD_DRAW_COUNT) as *const u32).read_unaligned() }.min(HUD_DRAW_ROOM as u32) as u8;
    let mut icons = [0u32; HUD_DRAW_ROOM];
    // SAFETY: the icons the title's draw reads (count 6 or less).
    for (at, icon) in icons.iter_mut().enumerate().take(usize::from(count)) {
        *icon = unsafe { ((list + at * 4) as *const u32).read_unaligned() };
    }
    Some((count, icons))
}

/// The title's return addresses above this call, as RVAs (at most 3).
fn title_callers_rva() -> Vec<usize> {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let (base, size) = (base(), IMAGE_SIZE.load(Ordering::Relaxed));
    let mut frames = [std::ptr::null_mut(); 10];
    // SAFETY: fills at most `frames.len()` return addresses.
    let n = unsafe { RtlCaptureStackBackTrace(0, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) };
    frames[..usize::from(n)]
        .iter()
        .map(|&f| f as usize)
        .filter(|&a| a > base && a < base + size)
        .take(3)
        .map(|a| a - base)
        .collect()
}

static HUD_DRAW_CALLS: AtomicU64 = AtomicU64::new(0);
static HUD_DRAW_PAD: AtomicU64 = AtomicU64::new(0);
static HUD_DRAW_KEY: AtomicU64 = AtomicU64::new(0);
static HUD_DRAW_SEEN: LazyLock<Mutex<HashSet<HudDraw>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
/// Distinct lists logged so far (96); after that no lock is taken.
static HUD_DRAW_LOGGED: AtomicU64 = AtomicU64::new(0);

/// Appends `icon` to the title's HUD icon list (`0x22d7000`'s own append:
/// count at `+0xf0`, room for [`HUD_LIST_ROOM`], a 40-byte entry per icon).
/// `false` when the list cannot be written or is full, so the title's answer
/// stands.
fn append_hud_icon(list: usize, icon: i32) -> bool {
    if list < 0x1_0000 || !crate::memcheck::writable(list + HUD_LIST_COUNT, std::mem::size_of::<u32>()) {
        return false;
    }
    // SAFETY: the list is the title's, writable at the count, at the entry
    // (`0x22d7000` writes the same fields, and its caller gives the room).
    unsafe {
        let count = ((list + HUD_LIST_COUNT) as *const u32).read_unaligned();
        if count >= HUD_LIST_ROOM {
            return false;
        }
        let entry = list + count as usize * HUD_ENTRY_BYTES;
        if !crate::memcheck::writable(entry, HUD_ENTRY_BYTES) {
            return false;
        }
        ((list + HUD_LIST_COUNT) as *mut u32).write_unaligned(count + 1);
        (entry as *mut i32).write_unaligned(icon);
        ((entry + 4) as *mut u8).write_volatile(0);
        ((entry + 0x24) as *mut u16).write_unaligned(0);
    }
    true
}

/// The HUD's icon list -> Scaleform (`0x1be3fc7` calls `0x2a52d80` with the
/// list at `rdx`): the place every button picture is made, whichever lookup
/// filled it. A call-site hook counts and names what the game draws, so a
/// prompt path the action hooks never see still shows its icons here.
const HUD_DRAW_CALL: usize = 0x01be_3fc7;
const HUD_DRAW: usize = 0x02a5_2d80;
/// The list's count (`0x18`) and room, as `0x2a52d80` reads them.
const HUD_DRAW_COUNT: usize = 0x18;
const HUD_DRAW_ROOM: usize = 6;

/// What one drawn icon list holds, for the log and the summary.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct HudDraw {
    keyboard: bool,
    count: u8,
    icons: [u32; HUD_DRAW_ROOM],
}

/// Appends the native key caps seen on the HUD path (the 5 s summary).
static HUD_KEY_ICONS: AtomicU64 = AtomicU64::new(0);
/// Calls of the HUD's source icon function (the 5 s summary): 0 means the
/// gameplay help prompts do not use this path on this build/screen.
static HUD_ICON_CALLS: AtomicU64 = AtomicU64::new(0);

// ---------------------------------------------------------------------------
// The log.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Log {
    seen: HashSet<(u16, bool, u32, [i32; 4])>,
    walks: u64,
    native: u64,
    hidden: u64,
    virtual_keys: u64,
    keyboard_walks: u64,
    by_action: HashMap<u16, u64>,
    /// The icon lookups of an action's binding with the keyboard in use
    /// ([`put_key_binding_first`]): the key binding was [0] already, was
    /// moved to [0], or the action has none.
    lookups: u64,
    key_first_already: u64,
    key_moved_first: u64,
    no_key_binding: u64,
    /// The other callers of `0x50c420` (`LARP_FIRST_BINDING_KEYS`): lookups,
    /// a binding moved to [0], and of those an active one.
    gameplay_lookups: u64,
    moved_first: u64,
    active_moved: u64,
    lookups_seen: HashSet<(u16, usize, u32, bool)>,
}

static LOG: LazyLock<Mutex<Log>> = LazyLock::new(|| Mutex::new(Log::default()));
static NEXT_SUMMARY_US: AtomicU64 = AtomicU64::new(0);

fn icon_text(icon: i32, why: Why) -> String {
    match why {
        Why::NativeKey | Why::VirtualKey => {
            let kind = if icon >= larp_game::prompts::COMBO_ICONS as i32 { "combined key cap" } else { "key cap" };
            format!("{icon:#x} ({kind} {}, class Main_Button_{icon})", native_icon_text(icon as u32))
        }
        Why::PadHidden => "none (pad icon dropped)".to_owned(),
        Why::Title if icon < 0 => "none".to_owned(),
        Why::Title => format!("{icon} (title's pad icon)"),
    }
}

/// The title's return addresses above our hook, as RVAs (at most 3).
fn title_callers() -> String {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let (base, size) = (base(), IMAGE_SIZE.load(Ordering::Relaxed));
    let mut frames = [std::ptr::null_mut(); 10];
    // SAFETY: fills at most `frames.len()` return addresses.
    let n = unsafe { RtlCaptureStackBackTrace(0, frames.len() as u32, frames.as_mut_ptr(), std::ptr::null_mut()) };
    frames[..usize::from(n)]
        .iter()
        .map(|&f| f as usize)
        .filter(|&a| a > base && a < base + size)
        .take(3)
        .map(|a| format!("{:#x}", PREFERRED + a - base))
        .collect::<Vec<_>>()
        .join(",")
}

fn report(walk: &Walk) {
    PROMPT_ACTIVE_US.store(now_us().max(1), Ordering::Relaxed);
    let action = ACTION.with(Cell::get);
    let given = &walk.gave[..usize::from(walk.given).min(walk.gave.len())];
    let shown: Vec<&(u32, i32, Why)> = given.iter().filter(|&&(_, icon, why)| icon >= 0 || why == Why::PadHidden).collect();
    let mut icons = [-1i32; 4];
    for (slot, &&(_, icon, _)) in icons.iter_mut().zip(shown.iter().filter(|g| g.1 >= 0)) {
        *slot = icon;
    }
    let chosen = walk.chosen.map_or(NO_SOURCE, |(p, _)| p);
    // The prompt × action check: the key drawn, pressed now, reaches the action?
    if walk.keyboard
        && let Some((param, _)) = walk.chosen
        && shown.iter().any(|g| g.0 == param && g.2 == Why::NativeKey)
        && let Some((id, user)) = action
        && let Some(hash) = action_hash(id, user)
    {
        check_route(hash, param);
    }
    let key = (action.map_or(0xffff, |(id, _)| id), walk.keyboard, chosen, icons);
    let new = {
        let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
        log.walks += 1;
        log.keyboard_walks += u64::from(walk.keyboard);
        for &(_, _, why) in given {
            match why {
                Why::NativeKey => log.native += 1,
                Why::PadHidden => log.hidden += 1,
                Why::VirtualKey => log.virtual_keys += 1,
                Why::Title => {}
            }
        }
        *log.by_action.entry(key.0).or_default() += 1;
        log.seen.len() < MOST_LINES && log.seen.insert(key)
    };
    if new {
        let (name, hash) = action_text(action);
        let sources = walk.sources[..usize::from(walk.source_count).min(walk.sources.len())]
            .iter()
            .map(|&p| param_label(p))
            .collect::<Vec<_>>()
            .join(",");
        let source = match (walk.chosen, given.iter().find(|g| g.2 == Why::VirtualKey)) {
            _ if walk.combo.is_some() => format!(
                "{} (the action's key sources, one combined icon)",
                walk.combo.map_or(&[][..], |(_, keys)| keys).iter().map(|&k| param_label(k)).collect::<Vec<_>>().join(" + ")
            ),
            (Some((p, p2)), _) if p2 != NO_SOURCE => format!("{} + {} (the action's key source)", param_label(p), param_label(p2)),
            (Some((p, _)), _) => format!("{} (the action's key source)", param_label(p)),
            (None, Some(&(pad, _, _))) => format!(
                "{} (no key source: the stand-in pad's key {})",
                param_label(pad),
                virtual_pad_icon(pad).map_or_else(|| "?".to_owned(), |(_, key)| param_label(key))
            ),
            (None, None) => given
                .iter()
                .find(|g| g.1 >= 0)
                .map_or_else(|| "none".to_owned(), |g| format!("{} (the title's)", param_label(g.0))),
        };
        let drawn = shown
            .iter()
            .map(|&&(param, icon, why)| format!("{} -> {}", param_label(param), icon_text(icon, why)))
            .collect::<Vec<_>>()
            .join("; ");
        tracing::info!(
            action = %name,
            hash = format_args!("{hash:#010x}"),
            id = action.map_or(0, |(id, _)| id),
            device = if walk.keyboard { "keyboard+mouse" } else { "pad" },
            source = %source,
            drawn = %if drawn.is_empty() { "none".to_owned() } else { drawn },
            sources = %sources,
            callers = %title_callers(),
            on_screen = if shown.iter().any(|g| matches!(g.2, Why::NativeKey | Why::VirtualKey)) {
                "the key cap must show; an empty space there = Scaleform did not make the class Main_Button_<n> (only the run tells)"
            } else {
                "the title's own icon"
            },
            frame = larp_gpu::frame::current(),
            "prompt icons: action -> source -> icon drawn"
        );
    }
    summary_if_due();
}

// ---------------------------------------------------------------------------
// Prompt × action (the gun shop's "Exit (ESC)" prompt while
// Esc opened the pause): every key drawn in a prompt is checked against
// where that key goes now (`crate::nativekbm::route_key`, the same function
// the key takes); a key that does not reach the prompt's action is a line
// `prompt vs action: ...` (once per action, key, route and Esc route) and the
// counter `prompt_mismatch` of the 5 s summary.
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RouteCheck {
    checks: u64,
    mismatches: u64,
    /// (action, key drawn, route, Esc's route) found wrong / found right.
    wrong: HashSet<(u32, u32, u32, Option<Option<u32>>)>,
    right: HashSet<(u32, u32, u32, Option<Option<u32>>)>,
    /// (action, key drawn) -> when last drawn (`crate::keyautotest`'s "avisos").
    recent: HashMap<(u32, u32), u64>,
}

static ROUTE: LazyLock<Mutex<RouteCheck>> = LazyLock::new(|| Mutex::new(RouteCheck::default()));
const ROUTE_SEEN_MAX: usize = 512;

fn check_route(action: u32, param: u32) {
    use crate::keymap::{KEY_ESCAPE, KEY_ESC_GAME};
    if !crate::keymap::live() {
        return;
    }
    let now = now_us();
    // The key the user presses for this cap (the pause's 0xE8 is drawn as Esc).
    let physical = if param == KEY_ESC_GAME { KEY_ESCAPE } else { param };
    let route = crate::nativekbm::route_key(physical);
    let esc = crate::contextprobe::esc_route_now();
    let esc_key = esc.map(|r| r.map(|c| c.context));
    let key = (action, param, route, esc_key);
    {
        let mut st = ROUTE.lock().unwrap_or_else(|e| e.into_inner());
        st.checks += 1;
        if st.recent.len() < ROUTE_SEEN_MAX || st.recent.contains_key(&(action, param)) {
            st.recent.insert((action, param), now);
        }
        if route == param || st.right.contains(&key) {
            return;
        }
        if st.wrong.contains(&key) {
            st.mismatches += 1;
            return;
        }
    }
    let reached = crate::keymap::actions_on(route);
    let mut st = ROUTE.lock().unwrap_or_else(|e| e.into_inner());
    if reached.iter().any(|(h, _)| *h == action) {
        if st.right.len() < ROUTE_SEEN_MAX {
            st.right.insert(key);
        }
        return;
    }
    st.mismatches += 1;
    if st.wrong.len() >= ROUTE_SEEN_MAX || !st.wrong.insert(key) {
        return;
    }
    drop(st);
    let name = action_by_hash(action).map_or_else(|| format!("{action:#010x}"), str::to_owned);
    let text = String::new();
    let contexts = crate::contextprobe::active_contexts().map_or_else(
        || "not read".to_owned(),
        |on| on.iter().map(|&h| crate::contextprobe::context_label(h)).collect::<Vec<_>>().join(","),
    );
    tracing::warn!(
        action = %name,
        text = %text,
        shown = %crate::keymap::key_name(param),
        pressed = %crate::keymap::key_name(physical),
        goes_as = %crate::keymap::key_name(route),
        reaches = %if reached.is_empty() { "nothing".to_owned() } else { reached.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(",") },
        rule = %crate::nativekbm::esc_route().1,
        contexts = %contexts,
        frame = larp_gpu::frame::current(),
        "prompt vs action: the prompt shows {} for {name} (\"{text}\"), but the key goes as {} -> {}",
        crate::keymap::key_name(physical),
        crate::keymap::key_name(route),
        if reached.is_empty() { "nothing".to_owned() } else { reached.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(",") }
    );
}

/// The (action, key) pairs drawn in prompts in the last `max_age_us`
/// (the key autotest of the diagnostics change, group `avisos`).
#[allow(dead_code)]
pub(crate) fn recent_prompt_keys(max_age_us: u64) -> Vec<(u32, u32)> {
    let now = now_us();
    let st = ROUTE.lock().unwrap_or_else(|e| e.into_inner());
    let mut out: Vec<(u32, u32)> = st
        .recent
        .iter()
        .filter(|&(_, &at)| now.saturating_sub(at) <= max_age_us)
        .map(|(&k, _)| k)
        .collect();
    out.sort_unstable();
    out
}

/// The 5 s summary, from the walks and from the binding lookups.
fn summary_if_due() {
    let now = now_us();
    let next = NEXT_SUMMARY_US.load(Ordering::Relaxed);
    if next == 0 {
        NEXT_SUMMARY_US.store(now + SUMMARY_EVERY_US, Ordering::Relaxed);
        return;
    }
    if now < next || NEXT_SUMMARY_US.compare_exchange(next, now + SUMMARY_EVERY_US, Ordering::Relaxed, Ordering::Relaxed).is_err() {
        return;
    }
    let mut log = LOG.lock().unwrap_or_else(|e| e.into_inner());
    let hud_key_icons = HUD_KEY_ICONS.swap(0, Ordering::Relaxed);
    let hud_icon_calls = HUD_ICON_CALLS.swap(0, Ordering::Relaxed);
    let hud_action_calls = HUD_ACTION_CALLS.swap(0, Ordering::Relaxed);
    let hud_item_calls = HUD_ITEM_CALLS.swap(0, Ordering::Relaxed);
    let hud_draw_calls = HUD_DRAW_CALLS.swap(0, Ordering::Relaxed);
    let hud_draw_pad = HUD_DRAW_PAD.swap(0, Ordering::Relaxed);
    let hud_draw_key = HUD_DRAW_KEY.swap(0, Ordering::Relaxed);
    let hud_desc_calls = HUD_DESC_CALLS.swap(0, Ordering::Relaxed);
    let hud_sprite_calls = HUD_SPRITE_CALLS.swap(0, Ordering::Relaxed);
    let hud_sprite_key = HUD_SPRITE_KEY.swap(0, Ordering::Relaxed);
    let hud_sprite_pad = HUD_SPRITE_PAD.swap(0, Ordering::Relaxed);
    let sf_events = SF_EVENTS.swap(0, Ordering::Relaxed);
    let sf_hashes = SF_HASH_LEN.load(Ordering::Relaxed).min(SF_MOST_HASHES);
    let sf_known = format!(
        "0xcebcfd68:{},0x4e2c26ec:{}",
        SF_KNOWN_EVENTS[0].swap(0, Ordering::Relaxed),
        SF_KNOWN_EVENTS[1].swap(0, Ordering::Relaxed)
    );
    let rebuild_requests = REBUILD_REQUESTS.swap(0, Ordering::Relaxed);
    let rebuild_skipped = REBUILD_SKIPPED.swap(0, Ordering::Relaxed);
    if log.walks == 0 && log.lookups == 0 && log.gameplay_lookups == 0 && hud_icon_calls == 0 && hud_action_calls == 0 && hud_item_calls == 0 && hud_draw_calls == 0 && hud_desc_calls == 0 && hud_sprite_calls == 0 && sf_events == 0 && rebuild_requests == 0 && rebuild_skipped == 0 {
        return;
    }
    let lines = log.seen.len();
    let actions = log.by_action.len();
    let (walks, keyboard_walks, native, hidden, virtual_keys) = (
        std::mem::take(&mut log.walks),
        std::mem::take(&mut log.keyboard_walks),
        std::mem::take(&mut log.native),
        std::mem::take(&mut log.hidden),
        std::mem::take(&mut log.virtual_keys),
    );
    let (lookups, key_first_already, key_moved_first, no_key_binding) = (
        std::mem::take(&mut log.lookups),
        std::mem::take(&mut log.key_first_already),
        std::mem::take(&mut log.key_moved_first),
        std::mem::take(&mut log.no_key_binding),
    );
    let (gameplay_lookups, moved_first, active_moved) = (
        std::mem::take(&mut log.gameplay_lookups),
        std::mem::take(&mut log.moved_first),
        std::mem::take(&mut log.active_moved),
    );
    log.by_action.clear();
    drop(log);
    let (prompt_route_checks, prompt_mismatch) = {
        let mut st = ROUTE.lock().unwrap_or_else(|e| e.into_inner());
        (std::mem::take(&mut st.checks), std::mem::take(&mut st.mismatches))
    };
    tracing::info!(
        prompt_route_checks,
        prompt_mismatch,
        walks,
        keyboard_walks,
        native_key_icons = native,
        pad_icons_dropped = hidden,
        stand_in_pad_keys = virtual_keys,
        stand_in_pad_keys_possible = fallback_virtual(),
        binding_lookups = lookups,
        key_binding_first_already = key_first_already,
        key_binding_moved_first = key_moved_first,
        no_key_binding,
        first_binding_keys = *FIRST_BINDING_KEYS,
        gameplay_lookups,
        moved_first,
        active_moved,
        hud_key_icons,
        hud_icon_calls,
        hud_action_calls,
        hud_item_calls,
        hud_draw_calls,
        hud_draw_pad,
        hud_draw_key,
        hud_desc_calls,
        hud_sprite_calls,
        hud_sprite_key,
        hud_sprite_pad,
        sf_events,
        sf_hashes,
        sf_known = %sf_known,
        prompt_rebuild_requests = rebuild_requests,
        prompt_rebuild_skipped = rebuild_skipped,
        actions,
        lines_in_run = lines,
        device = match LAST_DEVICE.load(Ordering::Relaxed) {
            DEVICE_KEYBOARD => "keyboard+mouse",
            DEVICE_PAD => "pad",
            _ => "not decided",
        },
        frame = larp_gpu::frame::current(),
        "prompt icons: the last ~5 s"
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

/// Places the hooks when `LARP_PROMPT_ICONS=native` and the code is build
/// 1.0.2.1's. After `crate::promptprobe::install` (which compares the bytes
/// of `0x1b4e3d0` and calls it).
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub unsafe fn install(base: usize) {
    if !larp_game::prompts::native_requested() {
        return;
    }
    let checks: [(&str, usize, &[u8]); 12] = [
        ("22d9860 (an item's combined icon)", COMBINED, &COMBINED_CODE),
        ("1b4e3d0 (an action's icons)", PAIR_ICONS, &PAIR_ICONS_CODE),
        ("1b4e4a0 (the walk of an action's sources)", SOURCES, &SOURCES_CODE),
        ("1b4e7c0 (a source's icon)", ICON, &ICON_CODE),
        ("22d6900 (an action's HUD icons)", HUD_ACTION, &HUD_ACTION_CODE),
        ("22d6f20 (an item's sources, HUD)", HUD_ITEM, &HUD_ITEM_CODE),
        ("22d7000 (the HUD's source icon)", HUD_ICON, &HUD_ICON_CODE),
        ("5b6c900 (the HUD's input-icon name)", HUD_DESC, &HUD_DESC_CODE),
        ("5de0c60 (the HUD's k_%u_0 sprite name)", HUD_SPRITE, &HUD_SPRITE_CODE),
        ("d8f300 (the Scaleform event dispatcher)", SF_DISPATCH, &SF_DISPATCH_CODE),
        ("50c420 (an action's first binding)", FIRST_BINDING, &FIRST_BINDING_CODE),
        ("3d3f80 (an action's bindings)", BINDINGS, &BINDINGS_CODE),
    ];
    if let Some(&(what, rva, _)) = checks.iter().find(|&&(_, rva, code)| !bytes_match(base, rva, code)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + rva),
            function = what,
            "prompt icons: not build 1.0.2.1's code: the prompts keep the title's icons (LARP_PROMPT_ICONS=native ignored)"
        );
        return;
    }
    // Each icon lookup's return address follows a `call 0x50c420`.
    let calls_first_binding = |ret: usize| {
        let rel = (FIRST_BINDING as i64 - ret as i64) as i32;
        let mut call = [0xe8u8; 5];
        call[1..].copy_from_slice(&rel.to_le_bytes());
        bytes_match(base, ret - 5, &call)
    };
    if let Some(&(ret, what)) = ICON_LOOKUPS.iter().find(|&&(ret, _)| !calls_first_binding(ret)) {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + ret - 5),
            function = what,
            "prompt icons: not build 1.0.2.1's code (no call of 0x50c420 there): the prompts keep the title's icons"
        );
        return;
    }
    let size = image_size(base);
    if [LAST_INPUT_FRAME + 4, ACTION_RECORDS + 8, CURRENT_USER + 1].iter().any(|&end| end > size) {
        tracing::warn!("prompt icons: the image is too small for build 1.0.2.1: no hooks");
        return;
    }
    BASE.store(base, Ordering::Release);
    IMAGE_SIZE.store(size, Ordering::Relaxed);
    let host_pad = crate::modules::gameinput::xinput_pad_present() || crate::modules::gameinput::playstation_pad_present();
    HOST_PAD.store(host_pad, Ordering::Relaxed);
    let order = KEY_ORDER.get_or_init(key_order_of_table);
    let axes = axis_key_sets();
    let axis_sets = axes.len();
    if !use_native_combos(axes) {
        tracing::warn!("prompt icons: the combined icons were set already: the key table's axes are not among them");
    }
    // The binding hooks go in first: `0x3d3f80` acts only when `0x50c420`
    // armed it, and `0x50c420` arms only for the lookups above.
    let hooks: [(&str, usize, &[u8], usize, &AtomicUsize); 12] = [
        ("3d3f80", BINDINGS, &BINDINGS_PROLOGUE, bindings_hook as *const () as usize, &ORIGINAL_BINDINGS),
        ("50c420", FIRST_BINDING, &FIRST_BINDING_PROLOGUE, first_binding_entry as *const () as usize, &ORIGINAL_FIRST_BINDING),
        ("22d9860", COMBINED, &COMBINED_PROLOGUE, combined_hook as *const () as usize, &ORIGINAL_COMBINED),
        ("1b4e3d0", PAIR_ICONS, &PAIR_ICONS_PROLOGUE, pair_icons_hook as *const () as usize, &ORIGINAL_PAIR_ICONS),
        ("1b4e4a0", SOURCES, &SOURCES_PROLOGUE, sources_hook as *const () as usize, &ORIGINAL_SOURCES),
        ("1b4e7c0", ICON, &ICON_PROLOGUE, icon_hook as *const () as usize, &ORIGINAL_ICON),
        ("22d6900", HUD_ACTION, &HUD_ACTION_PROLOGUE, hud_action_hook as *const () as usize, &ORIGINAL_HUD_ACTION),
        ("22d6f20", HUD_ITEM, &HUD_ITEM_PROLOGUE, hud_item_hook as *const () as usize, &ORIGINAL_HUD_ITEM),
        ("22d7000", HUD_ICON, &HUD_ICON_PROLOGUE, hud_icon_hook as *const () as usize, &ORIGINAL_HUD_ICON),
        ("5b6c900", HUD_DESC, &HUD_DESC_PROLOGUE, hud_desc_hook as *const () as usize, &ORIGINAL_HUD_DESC),
        ("5de0c60", HUD_SPRITE, &HUD_SPRITE_PROLOGUE, hud_sprite_hook as *const () as usize, &ORIGINAL_HUD_SPRITE),
        ("d8f300", SF_DISPATCH, &SF_DISPATCH_PROLOGUE, sf_dispatch_hook as *const () as usize, &ORIGINAL_SF_DISPATCH),
    ];
    for (what, rva, prologue, hook, original) in hooks {
        // SAFETY: the caller's promise; whole instructions without branches
        // or RIP-relative operands, at the function's entry. A hook placed
        // before a later one fails is harmless: each passes the title's
        // answer through until its own state says otherwise.
        if let Err(e) = unsafe { larp_loader::detour(base + rva, prologue, &[], hook, original) } {
            tracing::warn!(function = what, error = %e, "prompt icons: hook not placed: the prompts keep the title's icons");
            return;
        }
    }
    // The one place every button picture is made (`0x1be3fc7` calls
    // `0x2a52d80`): counts and names what the game draws, whichever lookup
    // filled the list. Not fatal: the action paths above are placed already.
    let rel = (HUD_DRAW as i64 - (HUD_DRAW_CALL as i64 + 5)) as i32;
    let mut draw_call = [0xE8u8; 5];
    draw_call[1..].copy_from_slice(&rel.to_le_bytes());
    if let Err(e) = unsafe { larp_loader::call_site(base + HUD_DRAW_CALL, &draw_call, hud_draw_hook as *const () as usize) } {
        tracing::warn!(
            error = %e,
            "prompt icons: the HUD's icon draw (0x1be3fc7) was not hooked: its lists are not counted"
        );
    }
    ACTIVE.store(true, Ordering::Release);
    // SAFETY: the caller's promise.
    unsafe { install_stick_hud(base) };
    tracing::info!(
        pair_icons = format_args!("{:#x}", PREFERRED + PAIR_ICONS),
        sources = format_args!("{:#x}", PREFERRED + SOURCES),
        icon = format_args!("{:#x}", PREFERRED + ICON),
        hud_icon = format_args!("{:#x}", PREFERRED + HUD_ICON),
        hud_draw = format_args!("{:#x}", PREFERRED + HUD_DRAW_CALL),
        hud_desc = format_args!("{:#x}", PREFERRED + HUD_DESC),
        hud_sprite = format_args!("{:#x}", PREFERRED + HUD_SPRITE),
        sf_dispatch = format_args!("{:#x}", PREFERRED + SF_DISPATCH),
        first_binding = format_args!("{:#x}", PREFERRED + FIRST_BINDING),
        bindings = format_args!("{:#x}", PREFERRED + BINDINGS),
        icon_lookups = ICON_LOOKUPS.len(),
        first_binding_keys = *FIRST_BINDING_KEYS,
        device = ?*DEVICE_MODE,
        host_pad,
        actions_with_key_order = order.len(),
        axis_key_sets = axis_sets,
        fallback = if *FALLBACK_VIRTUAL { "the stand-in pad's key" } else { "the pad's button" },
        "prompt icons: hooks placed (LARP_PROMPT_ICONS=native): with the keyboard and mouse in use, a prompt shows the key of its action"
    );
}

#[cfg(test)]
mod tests {
    use super::is_key_or_mouse;

    /// The stick minigames' left stick is WASD in the default table (the
    /// two-stick lockpick and the `E6D44067` minigame), the order of a
    /// combined icon; a context without four keys gives none.
    #[test]
    fn the_minigames_left_stick_keys_are_wasd() {
        let bindings = crate::keymap::bindings();
        let wasd = Some(vec![0x57, 0x41, 0x53, 0x44]);
        for context in [0xd8f9_e406, 0xe6d4_4067, 0xa123_9f2b] {
            assert_eq!(super::stick_keys(&bindings, context, true), wasd, "{context:#x}");
        }
        assert_eq!(super::stick_keys(&bindings, 0xf4fd_c93b, true), None);
    }

    #[test]
    fn keys_and_mouse_sources_are_told_from_the_pad_and_the_cursor() {
        assert!(is_key_or_mouse(0x1b));
        assert!(is_key_or_mouse(0x1000));
        assert!(is_key_or_mouse(0x100b));
        assert!(!is_key_or_mouse(0x100c));
        assert!(!is_key_or_mouse(0x2000));
        assert!(!is_key_or_mouse(0x3005));
        assert!(!is_key_or_mouse(0xf000));
    }

    /// The gameplay HUD's icon function gets a source parameter, not an
    /// action: only a key or the mouse, and only with the keyboard and mouse
    /// in use, is drawn here; a pad source and `f000` keep the title's.
    #[test]
    fn the_hud_draws_its_key_caps_only_for_keys_while_the_keyboard_is_in_use() {
        use super::hud_key_wanted;
        assert!(hud_key_wanted(true, 0x57)); // KEY_W
        assert!(hud_key_wanted(true, 0x1b)); // KEY_ESCAPE
        assert!(hud_key_wanted(true, 0x100a)); // MOUSE_X
        assert!(!hud_key_wanted(false, 0x57));
        assert!(!hud_key_wanted(true, 0x3000)); // PAD_LUP
        assert!(!hud_key_wanted(true, 0x3011)); // PAD_LY
        assert!(!hud_key_wanted(true, 0xf000));
    }

    /// The HUD list takes at most the title's six icons (its own append's
    /// bound); the seventh is refused so no memory past the list is written.
    /// The rebuild replay is debounced: a switch can flip twice quickly;
    /// only the first may call into Scaleform, the next waits 400 ms.
    #[test]
    fn a_prompt_rebuild_waits_between_device_switches() {
        use super::rebuild_due;
        assert!(rebuild_due(0, 1_000_000));
        assert!(!rebuild_due(1_000_000, 1_000_000 + 399_999));
        assert!(rebuild_due(1_000_000, 1_000_000 + 400_000));
    }

    #[test]
    fn the_hud_list_appends_six_icons_at_most() {
        use super::{HUD_LIST_COUNT, HUD_LIST_ROOM, HUD_ENTRY_BYTES, append_hud_icon};
        let mut list = [0u8; HUD_LIST_COUNT + HUD_LIST_ROOM as usize * HUD_ENTRY_BYTES + 8];
        let base = list.as_mut_ptr() as usize;
        for i in 0..HUD_LIST_ROOM as i32 {
            assert!(append_hud_icon(base, 0x100 + i), "icon {i}");
        }
        assert!(!append_hud_icon(base, 0x200));
        // SAFETY: the test's own array.
        unsafe {
            assert_eq!(((base + HUD_LIST_COUNT) as *const u32).read_unaligned(), HUD_LIST_ROOM);
            assert_eq!((base as *const i32).read_unaligned(), 0x100);
            assert_eq!(((base + 5 * HUD_ENTRY_BYTES) as *const i32).read_unaligned(), 0x105);
        }
    }

    /// The HUD's draw reads the same list layout its icon paths fill: the
    /// count at `+0x18`, the icon numbers at `+0` (at most six).
    #[test]
    fn the_hud_draw_reads_the_icon_list_the_title_fills() {
        use super::{HUD_DRAW_COUNT, hud_draw_icons};
        let mut list = [0u8; 0x40];
        // SAFETY: the test's own array.
        unsafe {
            let at = list.as_mut_ptr() as usize;
            (at as *mut u32).write_unaligned(30); // A
            (at as *mut u32).add(1).write_unaligned(0x110); // key cap
            ((at + HUD_DRAW_COUNT) as *mut u32).write_unaligned(2);
        }
        let (count, icons) = hud_draw_icons(list.as_ptr() as usize).unwrap();
        assert_eq!(count, 2);
        assert_eq!(&icons[..2], &[30, 0x110]);
        // A count past the room is clamped: nothing past the six is read.
        unsafe { ((list.as_ptr() as usize + HUD_DRAW_COUNT) as *mut u32).write_unaligned(99) };
        assert_eq!(hud_draw_icons(list.as_ptr() as usize).unwrap().0, 6);
    }

    /// A prompt's icon set is the device of the last real input, decided at
    /// that prompt: a pad-only player sees the pad's, a keyboard-only one the
    /// keys', and a player who switches devices sees the switch on the next
    /// prompt. Both in use: the last one wins (a pad press after a key shows
    /// the pad's, a key after the pad's shows the keys).
    #[test]
    fn a_prompts_icon_set_is_the_device_of_the_last_real_input_and_switches_at_each_prompt() {
        use super::{DeviceMode, PromptDevice, prompt_device};
        let auto = DeviceMode::Auto;
        let pad_source = 0x3000 << 8; // PAD_LUP
        let key_source = 0x52 << 8; // KEY_R
        // Only one device in use: its icons.
        assert_eq!(prompt_device(auto, Some(false), 0, true, false, false, 0).0, PromptDevice::Pad);
        assert_eq!(prompt_device(auto, Some(true), 0, false, false, true, 0).0, PromptDevice::Keyboard);
        // Both in use: the last real input wins, re-decided at each prompt.
        assert_eq!(prompt_device(auto, Some(false), pad_source, true, true, false, 1).0, PromptDevice::Pad);
        assert_eq!(prompt_device(auto, Some(true), key_source, true, true, false, 2).0, PromptDevice::Keyboard);
        // A forced mode ignores the last input.
        assert_eq!(prompt_device(DeviceMode::Pad, Some(true), key_source, false, false, true, 1).0, PromptDevice::Pad);
        assert_eq!(prompt_device(DeviceMode::Kbm, Some(false), pad_source, true, false, false, 2).0, PromptDevice::Keyboard);
        // Without the layer's last input, the title's device in use is read.
        assert_eq!(prompt_device(auto, None, pad_source, false, true, true, 0).0, PromptDevice::Pad);
        assert_eq!(prompt_device(auto, None, key_source, false, false, true, 0).0, PromptDevice::Keyboard);
    }
}
