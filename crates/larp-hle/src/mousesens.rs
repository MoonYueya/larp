//! The title's own mouse sensitivity settings, put back to work for the
//! camera's mouse branch (`crate::mouselook`). Build 1.0.2.1, RVAs from the
//! preferred base `0x140000000`. On with `LARP_NATIVE_MOUSE_LOOK=1`.
//!
//! What the console build kept [B, read in the 1.0.2.1 binary]:
//! - The settings block (0x6F8 bytes, parser structure `0x35087c61`) has
//!   `profile` at +0x10 (`0x8c1c3948`), whose `controls` (+0x140, block
//!   +0x150) has `thirdPerson` (+0x28, block +0x178, structure `0x9179352e`)
//!   and `firstPerson` (+0x68, block +0x1b8, structure `0x4c66f07b`). Both
//!   structures have the same 11 u32 members (headers `0x6c33b48` and
//!   `0x6c338a8` list their offsets): `lookHorizontalSensitivity` +0x10 ..
//!   `aimAcceleration` +0x24 (pad, 0..14, default 7), then
//!   `mouseHorizontalLookSensitivity` +0x28, `mouseVerticalLookSensitivity`
//!   +0x2c, `mouseAimHorizontalSensitivity` +0x30,
//!   `mouseAimVerticalSensitivity` +0x34 (0..20, default 5) and `0xe08766ba`
//!   +0x38 (0..3). The PC reference's `mouseLookSensitivity`/`mouseAimSensitivity` are
//!   the same settings, split per axis.
//! - Each mouse member has its settings row item (label, description,
//!   integer range 0..20), in the "Controls" tab (category `0x85556c49`,
//!   sections third person / first person), bound to the profile like the
//!   pad rows. What hides them is the item's condition component
//!   `0x98cbba0` `{u8 id, u8 want, u8 id, u8 want}`: the row state
//!   `0x23a36d0` asks the settings manager `vt+0xf8` = `0x2243190(manager,
//!   id, block)` and sets `row + 0x38` = 2 (hidden) if the 2nd condition
//!   fails, 1 (disabled) if the 1st fails, else 0; `0x23a3870` publishes
//!   `Enabled` (`row + 0x39`) = state != 1. Third person: the pad rows want
//!   condition 5 = 0, the mouse rows condition 5 = 1 (one set or the other:
//!   condition 5 is "keyboard+mouse in use"); first person: every row wants
//!   condition 0x1d = 1. In the console build both cases of `0x2243190`'s
//!   table go straight to "false" (`0x22433b7`): the mouse rows and the
//!   whole first-person section are hidden. The component `0x98d5440`
//!   (`0xc8185479`, at `row + 0x28`) is only the tip text the screen
//!   shows (`TipText`, provider `+0x1b78`, `0x239b600`) for a disabled row.
//! - The profile is written and read whole by the parser (`0x2243e90` ->
//!   `0x407c6a0` and `0x22451f0` -> `0x40795f0`, with the profile's
//!   structure `0x8c1c3948` from `0x2244090`); the mouse members' records
//!   have the same type and flags as the pad ones.
//! - The camera's settings listener `0x5936670(target, old, new block)`
//!   (registered by `0x597f990` on the camera control object `0xa945078`)
//!   copies the pad members (+0x10..+0x24 of both structures) and `1 / max`
//!   of each (`0x1c477b0(structure, base, field)` = the item's range
//!   maximum) for the camera, which uses `t = value * (1 / max)` cut to
//!   [0, 1] (`0x9f10b0`). The mouse members are no longer copied: the
//!   mouse branch was removed.
//!
//! What this module does:
//! - A detour on `0x5936670`: before the title's code, the eight mouse
//!   members of the block the title applies are read, with their maximum
//!   from the title's own `0x1c477b0`; `t = value / max` as the title does
//!   for the pad (= the PC reference's `slider * 0.05` with max 20).
//! - A detour on the conditions `0x2243190`: condition 5 answers whether
//!   the engine's keyboard+mouse device (`crate::nativekbm`) is the
//!   title's device in use, condition 0x1d whether the title's first-person
//!   view is reachable (`crate::firstperson`, the layer's option); every
//!   other condition is the title's. So the title's own rows show and hide
//!   as on PC.
//! - A detour on the row state `0x23a36d0`: each mouse row's state is
//!   logged (shown / disabled / hidden, value).
//! - A detour on the camera's sensitivity step `0x9f10b0(helper)`: the
//!   helper's metadata entries say which pair the camera uses (type 0 =
//!   look, type 2 = aim, jump table `0x67653bc`); [`camera_aiming`] is
//!   whether the camera the title updated last uses the aim pair.
//! - [`t`]: the mouse branch's `t` per axis for look or aim, third or first
//!   person; [`own_text`]: the rows' texts, for the title's text lookup.
//!
//! Every code byte and data byte used is compared with build 1.0.2.1's
//! first (the `gs:[0x58]` accesses the loader rewrites are not in them);
//! another build gets no hook and a warning.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};

const PREFERRED: usize = 0x1_4000_0000;

// ---------------------------------------------------------------------------
// The settings members.
// ---------------------------------------------------------------------------

/// One mouse member of the block: where it lies, its parser record and row
/// item, the structure it belongs to and its index there.
struct Member {
    name: &'static str,
    first_person: bool,
    aim: bool,
    vertical: bool,
    /// Offset in the settings block.
    at: usize,
    /// The structure's offset in the block (`0x1c477b0`'s base).
    structure_at: usize,
    /// The global holding the structure's runtime descriptor.
    structure: usize,
    /// The structure's static header (member offsets at `+0x12 + 4 * i`).
    header: usize,
    index: usize,
    /// The member's parser record (row item at `+0`, name hash at `+0x18`,
    /// type at `+0x1c`, default as a double at `+0x24`).
    record: usize,
    item: usize,
    hash: u32,
    /// Text keys of the row.
    label: u32,
    desc: u32,
}

const THIRD: usize = 0x178;
const FIRST: usize = 0x1b8;
const THIRD_TYPE: usize = 0x06c3_3b40;
const FIRST_TYPE: usize = 0x06c3_38a0;
const THIRD_HEADER: usize = 0x06c3_3b48;
const FIRST_HEADER: usize = 0x06c3_38a8;

macro_rules! member {
    ($name:literal, $fp:expr, $aim:expr, $v:expr, $index:expr, $record:expr, $item:expr, $hash:expr, $label:expr, $desc:expr) => {
        Member {
            name: $name,
            first_person: $fp,
            aim: $aim,
            vertical: $v,
            at: if $fp { FIRST } else { THIRD } + 0x10 + 4 * $index,
            structure_at: if $fp { FIRST } else { THIRD },
            structure: if $fp { FIRST_TYPE } else { THIRD_TYPE },
            header: if $fp { FIRST_HEADER } else { THIRD_HEADER },
            index: $index,
            record: $record,
            item: $item,
            hash: $hash,
            label: $label,
            desc: $desc,
        }
    };
}

/// Indices into [`MEMBERS`]: third person look H, V, aim H, V, then the
/// same for first person.
const MEMBERS: [Member; 8] = [
    member!("thirdPerson.mouseHorizontalLookSensitivity", false, false, false, 6, 0x06c3_3a61, 0x06c3_3918, 0xfbb6_b1ae, 0x1ceb_2258, 0x4075_6049),
    member!("thirdPerson.mouseVerticalLookSensitivity", false, false, true, 7, 0x06c3_3a8d, 0x06c3_3920, 0x3a90_a545, 0xa3e8_0da6, 0x0a18_1927),
    member!("thirdPerson.mouseAimHorizontalSensitivity", false, true, false, 8, 0x06c3_3ab9, 0x06c3_3928, 0x4f01_76b6, 0x28d0_6033, 0xcd5e_3071),
    member!("thirdPerson.mouseAimVerticalSensitivity", false, true, true, 9, 0x06c3_3ae5, 0x06c3_3930, 0x316e_f516, 0x7ce2_d397, 0x156c_b7a1),
    member!("firstPerson.mouseHorizontalLookSensitivity", true, false, false, 6, 0x06c3_37c1, 0x06c3_3678, 0xfbb6_b1ae, 0x1ceb_2258, 0x4075_6049),
    member!("firstPerson.mouseVerticalLookSensitivity", true, false, true, 7, 0x06c3_37ed, 0x06c3_3680, 0x3a90_a545, 0xa3e8_0da6, 0x0a18_1927),
    member!("firstPerson.mouseAimHorizontalSensitivity", true, true, false, 8, 0x06c3_3819, 0x06c3_3688, 0x4f01_76b6, 0x28d0_6033, 0xcd5e_3071),
    member!("firstPerson.mouseAimVerticalSensitivity", true, true, true, 9, 0x06c3_3845, 0x06c3_3690, 0x316e_f516, 0x7ce2_d397, 0x156c_b7a1),
];
/// joaat of the name as written (the parser's member names keep their case).
const fn joaat_exact(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut h: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        h = h.wrapping_add(bytes[i] as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}
const _: () = assert!(joaat_exact("mouseHorizontalLookSensitivity") == 0xfbb6_b1ae);
const _: () = assert!(joaat_exact("mouseVerticalLookSensitivity") == 0x3a90_a545);
const _: () = assert!(joaat_exact("mouseAimHorizontalSensitivity") == 0x4f01_76b6);
const _: () = assert!(joaat_exact("mouseAimVerticalSensitivity") == 0x316e_f516);
const _: () = assert!(MEMBERS[0].at == 0x1a0 && MEMBERS[3].at == 0x1ac && MEMBERS[4].at == 0x1e0 && MEMBERS[7].at == 0x1ec);

/// The parser's default (`record + 0x24`, 5.0) and the items' maximum (20)
/// of build 1.0.2.1, until the title's block is read.
const DEFAULT: u32 = 5;
const MAX: u32 = 20;
/// Parser member type `u32`.
const TYPE_U32: u8 = 6;

// ---------------------------------------------------------------------------
// The title's code used, and its bytes in build 1.0.2.1.
// ---------------------------------------------------------------------------

/// The camera's settings listener (`rcx` target, `rdx` old block, `r8` new).
const LISTENER: usize = 0x0593_6670;
/// `push r15; push r14; push r13` (whole instructions, the entry).
const LISTENER_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
const LISTENER_CODE: [u8; 0x13] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0x88, 0x00, 0x00, 0x00,
];
/// `mov eax, [r8 + 0x208]; mov rdi, r8; lea rbx, [r8 + 0x178]; mov rsi,
/// rcx; mov rdx, rbx`: the new block in `r8`, the third person structure.
const LISTENER_BLOCK: usize = 0x0593_66a1;
const LISTENER_BLOCK_CODE: [u8; 0x17] = [
    0x41, 0x8b, 0x80, 0x08, 0x02, 0x00, 0x00, 0x4c, 0x89, 0xc7, 0x49, 0x8d, 0x98, 0x78, 0x01, 0x00, 0x00, 0x48, 0x89,
    0xce, 0x48, 0x89, 0xda,
];
/// `mov r12, [0x6c33b40]` and `mov r15, [0x6c338a0]`: the two structures'
/// descriptors the listener passes to `0x1c477b0`.
const LISTENER_THIRD_REF: usize = 0x0593_6715;
const LISTENER_THIRD_REF_CODE: [u8; 7] = [0x4c, 0x8b, 0x25, 0x24, 0xd4, 0x2f, 0x01];
const LISTENER_FIRST_REF: usize = 0x0593_6868;
const LISTENER_FIRST_REF_CODE: [u8; 7] = [0x4c, 0x8b, 0x3d, 0x31, 0xd0, 0x2f, 0x01];
/// `lea rax, [0x5936670]; mov [0xa945080], rax; ret`: the registration.
const LISTENER_SET: usize = 0x0597_f990;
const LISTENER_SET_CODE: [u8; 0xf] =
    [0x48, 0x8d, 0x05, 0xd9, 0x6c, 0xfb, 0xff, 0x48, 0x89, 0x05, 0xe2, 0x56, 0xfc, 0x04, 0xc3];
/// `0x1c477b0(structure, base, field) -> i32`: the member's range maximum
/// (component `0x98d4ac4` of its item), -1 when none.
const RANGE_MAX: usize = 0x01c4_77b0;
const RANGE_MAX_CODE: [u8; 0x3b] = [
    0x56, 0x48, 0x83, 0xec, 0x20, 0xe8, 0x36, 0x00, 0x00, 0x00, 0xbe, 0xff, 0xff, 0xff, 0xff, 0x48, 0x85, 0xc0, 0x74,
    0x1f, 0x48, 0x8b, 0x40, 0x08, 0x48, 0x8b, 0x08, 0x48, 0x85, 0xc9, 0x74, 0x13, 0x8b, 0x15, 0xee, 0xd2, 0xc8, 0x07,
    0x48, 0x8b, 0x01, 0xff, 0x50, 0x08, 0x48, 0x85, 0xc0, 0x74, 0x02, 0x8b, 0x30, 0x89, 0xf0, 0x48, 0x83, 0xc4, 0x20,
    0x5e, 0xc3,
];
/// The settings manager's conditions `(manager, u8 id, block) -> bool`
/// (its `vt+0xf8`, `0x6194cc0`): `movzx eax, dl; xor esi, esi; dec eax;
/// cmp eax, 0x35; ja 0x22433b7; lea rcx, [0x674c4bc]; ...`.
const CONDITION: usize = 0x0224_3190;
/// `push rsi; push rdi; push rbx; sub rsp, 0x50`.
const CONDITION_PROLOGUE: [u8; 7] = [0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x50];
const CONDITION_CODE: [u8; 0x25] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x50, 0x0f, 0xb6, 0xc2, 0x31, 0xf6, 0xff, 0xc8, 0x83, 0xf8, 0x35, 0x0f, 0x87,
    0x10, 0x02, 0x00, 0x00, 0x48, 0x8d, 0x0d, 0x0e, 0x93, 0x50, 0x04, 0x48, 0x63, 0x04, 0x81, 0x48, 0x01, 0xc8,
];
/// The "false" end (`and sil, 1; mov eax, esi; ...; ret`); the table's
/// entries (`table + i32`, constant .rdata) of conditions 5 and 0x1d both
/// point at it.
const CONDITION_FALSE: usize = 0x0224_33b7;
const CONDITION_FALSE_CODE: [u8; 0xe] = [0x40, 0x80, 0xe6, 0x01, 0x89, 0xf0, 0x48, 0x83, 0xc4, 0x50, 0x5b, 0x5f, 0x5e, 0xc3];
const CONDITION_TABLE: usize = 0x0674_c4bc;
/// Condition 5: keyboard+mouse in use (third person: mouse rows want 1,
/// pad rows 0). Condition 0x1d: the first-person section (every row of it
/// wants 1).
const COND_KBM: u8 = 5;
const COND_FIRST_PERSON: u8 = 0x1d;
/// The row state (`row`) -> visible: `row + 0x38` = 0 shown, 1 disabled, 2
/// hidden, from the item's component `0x98cbba0` and the conditions.
const ROW_STATE: usize = 0x023a_36d0;
/// `push r14; push rsi; push rdi; push rbx`.
const ROW_STATE_PROLOGUE: [u8; 5] = [0x41, 0x56, 0x56, 0x57, 0x53];
const ROW_STATE_CODE: [u8; 0x8d] = [
    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x28, 0x48, 0x8b, 0x41, 0x40, 0x48, 0x89, 0xce, 0x48, 0x85, 0xc0,
    0x74, 0x09, 0x48, 0x8b, 0x40, 0x08, 0x48, 0x8b, 0x08, 0xeb, 0x0d, 0x48, 0x8b, 0x46, 0x48, 0x48, 0x85, 0xc0, 0x74,
    0x5e, 0x48, 0x8b, 0x48, 0x10, 0x48, 0x85, 0xc9, 0x74, 0x55, 0x8b, 0x15, 0x9a, 0x84, 0x52, 0x07, 0x48, 0x8b, 0x01,
    0xff, 0x50, 0x08, 0x48, 0x85, 0xc0, 0x74, 0x44, 0x48, 0x8b, 0x1d, 0xc8, 0x05, 0x73, 0x08, 0x48, 0x89, 0xc7, 0xe8,
    0xa0, 0x73, 0xbc, 0xff, 0x49, 0x89, 0xc6, 0x8a, 0x57, 0x02, 0x48, 0x8b, 0x03, 0x48, 0x89, 0xd9, 0x4d, 0x89, 0xf0,
    0xff, 0x90, 0xf8, 0x00, 0x00, 0x00, 0xb1, 0x02, 0x38, 0x47, 0x03, 0x75, 0x1b, 0x8a, 0x17, 0x48, 0x8b, 0x03, 0x48,
    0x89, 0xd9, 0x4d, 0x89, 0xf0, 0xff, 0x90, 0xf8, 0x00, 0x00, 0x00, 0x38, 0x47, 0x01, 0x0f, 0x95, 0xc1, 0xeb, 0x02,
    0x31, 0xc9, 0x80, 0xf9, 0x02, 0x88, 0x4e, 0x38,
];
/// The row's fields: label, description, tip (`0x98d5440`), state,
/// `Enabled`; the binding `{node, parent, value}` at +0x40.
const ROW_LABEL: usize = 0x1c;
const ROW_DESC: usize = 0x20;
const ROW_TIP: usize = 0x28;
const ROW_STATE_AT: usize = 0x38;
const ROW_BINDING: usize = 0x40;
const ROW_VALUE: usize = 0x50;
/// The camera helper's sensitivity step (`rcx` = helper).
const CAMERA_SENS: usize = 0x009f_10b0;
/// `push r15; push r14; push r12`.
const CAMERA_SENS_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54];
const CAMERA_SENS_CODE: [u8; 9] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53];
/// `mov rax, [rsi + 0x48]; movzx ebx, word [rax + 0x20]; ...; mov r14, [rax
/// + 0x18]; ...; mov rdi, [r14 + r15]; mov eax, [rdi + 8]; cmp rax, 0xb`:
/// the metadata, its entry count and list, an entry's type.
const CAMERA_SENS_LOOP: usize = 0x009f_1176;
const CAMERA_SENS_LOOP_CODE: [u8; 0x45] = [
    0x48, 0x8b, 0x46, 0x48, 0x0f, 0xb7, 0x58, 0x20, 0x48, 0x85, 0xdb, 0x0f, 0x84, 0x51, 0x01, 0x00, 0x00, 0xc5, 0x62,
    0x2a, 0x15, 0xc5, 0x3f, 0xf5, 0x09, 0xc5, 0x62, 0x2a, 0x1d, 0xc1, 0x3f, 0xf5, 0x09, 0xc5, 0x7a, 0x10, 0x3d, 0x69,
    0xe6, 0x75, 0x05, 0x4c, 0x8b, 0x70, 0x18, 0xc1, 0xe3, 0x03, 0x45, 0x31, 0xff, 0x4c, 0x8d, 0x25, 0x0c, 0x42, 0xd7,
    0x05, 0x4b, 0x8b, 0x3c, 0x3e, 0x8b, 0x47, 0x08, 0x48, 0x83, 0xf8, 0x0b,
];
/// The entry type table: type 0 -> the look pair (`0x9f125d`), type 2 ->
/// the aim pair (`0x9f139d`).
const CAMERA_SENS_TABLE: usize = 0x0676_53bc;
/// The cases the two types lead to.
const CAMERA_LOOK_CASE: usize = 0x009f_125d;
const CAMERA_AIM_CASE: usize = 0x009f_139d;
const ENTRY_LOOK: u32 = 0;
const ENTRY_AIM: u32 = 2;

// ---------------------------------------------------------------------------
// State.
// ---------------------------------------------------------------------------

static BASE: AtomicUsize = AtomicUsize::new(0);
static LIVE: AtomicBool = AtomicBool::new(false);
static ORIGINAL_LISTENER: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_CONDITION: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_ROW_STATE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_CAMERA: AtomicUsize = AtomicUsize::new(0);
static CONDITIONS_LIVE: AtomicBool = AtomicBool::new(false);
static CAMERA_LIVE: AtomicBool = AtomicBool::new(false);

/// The members' values and maxima (the title's), as last read.
static VALUES: [AtomicU32; 8] = [const { AtomicU32::new(DEFAULT) }; 8];
static MAXIMA: [AtomicU32; 8] = [const { AtomicU32::new(MAX) }; 8];
/// Blocks read; 0 = the defaults are in use.
static READS: AtomicU64 = AtomicU64::new(0);
static LAST_SAID: Mutex<Option<[u32; 16]>> = Mutex::new(None);
static ROWS_SAID: LazyLock<Mutex<HashSet<(usize, u8, u32)>>> = LazyLock::new(|| Mutex::new(HashSet::new()));
static ROWS: AtomicU64 = AtomicU64::new(0);
/// The last answers given for conditions 5 and 0x1d (0xff: none yet).
static ANSWER_KBM: AtomicU32 = AtomicU32::new(0xff);
static ANSWER_FIRST: AtomicU32 = AtomicU32::new(0xff);
/// The camera helper the title stepped last, the pair its metadata applies
/// last (0 none, 1 look, 2 aim) and the frame.
static CAMERA_HELPER: AtomicUsize = AtomicUsize::new(0);
static CAMERA_PAIR: AtomicU32 = AtomicU32::new(0);
static CAMERA_FRAME: AtomicU64 = AtomicU64::new(0);
static CAMERA_SAID: Mutex<Option<(usize, u32)>> = Mutex::new(None);

/// The title's values are read and in use.
pub fn active() -> bool {
    LIVE.load(Ordering::Relaxed)
}

/// The mouse branch's `t` (0..1) for the horizontal and the vertical:
/// `value / max` of the look or aim pair of the third or first person
/// structure, as the title computes it for the pad. Also the raw values.
pub(crate) fn t(aim: bool, first_person: bool) -> Sens {
    let pick = |vertical: bool| {
        let i = MEMBERS
            .iter()
            .position(|m| m.aim == aim && m.first_person == first_person && m.vertical == vertical)
            .unwrap_or(0);
        let v = VALUES[i].load(Ordering::Relaxed);
        let max = MAXIMA[i].load(Ordering::Relaxed).max(1);
        (v, (v as f32 / max as f32).clamp(0.0, 1.0))
    };
    let (vx, tx) = pick(false);
    let (vy, ty) = pick(true);
    Sens { tx, ty, value_x: vx, value_y: vy, from_title: READS.load(Ordering::Relaxed) > 0 }
}

/// What [`t`] gives.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Sens {
    pub tx: f32,
    pub ty: f32,
    pub value_x: u32,
    pub value_y: u32,
    /// Read from the title's block (else the parser's default 5).
    pub from_title: bool,
}

// ---------------------------------------------------------------------------
// The texts of the rows.
// ---------------------------------------------------------------------------

/// The rows' text keys (labels, then descriptions), for the title's text
/// lookup: a key no text database of the console build has gets the
/// words of [`own_text`].
pub const TEXT_KEYS: [u32; 8] = [
    0x1ceb_2258, 0xa3e8_0da6, 0x28d0_6033, 0x7ce2_d397, 0x4075_6049, 0x0a18_1927, 0xcd5e_3071, 0x156c_b7a1,
];

/// The PC reference's names for these settings ("Mouse look sensitivity", "Mouse
/// aim sensitivity", in Portuguese "Sensibilidade de visão/mira do
/// mouse"), split per axis as the title's members are. English, Portuguese.
const TEXTS: [(u32, &str, &str); 8] = [
    (0x1ceb_2258, "Mouse look sensitivity (horizontal)", "Sensibilidade de visão do mouse (horizontal)"),
    (0xa3e8_0da6, "Mouse look sensitivity (vertical)", "Sensibilidade de visão do mouse (vertical)"),
    (0x28d0_6033, "Mouse aim sensitivity (horizontal)", "Sensibilidade de mira do mouse (horizontal)"),
    (0x7ce2_d397, "Mouse aim sensitivity (vertical)", "Sensibilidade de mira do mouse (vertical)"),
    (
        0x4075_6049,
        "How fast the camera turns left and right when you move the mouse.",
        "Velocidade com que a câmera gira para os lados ao mover o mouse.",
    ),
    (
        0x0a18_1927,
        "How fast the camera turns up and down when you move the mouse.",
        "Velocidade com que a câmera gira para cima e para baixo ao mover o mouse.",
    ),
    (
        0xcd5e_3071,
        "How fast the aim moves left and right with the mouse while aiming.",
        "Velocidade com que a mira se move para os lados com o mouse ao mirar.",
    ),
    (
        0x156c_b7a1,
        "How fast the aim moves up and down with the mouse while aiming.",
        "Velocidade com que a mira se move para cima e para baixo com o mouse ao mirar.",
    ),
];

/// The words of one of [`TEXT_KEYS`] in the layer's language (Portuguese
/// or English), `None` for any other key.
pub fn own_text(key: u32) -> Option<&'static str> {
    let (_, en, pt) = TEXTS.iter().find(|t| t.0 == key)?;
    Some(if larp_core::i18n::language().to_ascii_lowercase().starts_with("pt") { pt } else { en })
}

// ---------------------------------------------------------------------------
// The listener: the block the title applies.
// ---------------------------------------------------------------------------

type ListenerFn = unsafe extern "C" fn(usize, usize, usize) -> u64;
type RangeMaxFn = unsafe extern "C" fn(usize, usize, usize) -> i32;

/// In place of `0x5936670`: the block's mouse members, then the title's code.
unsafe extern "C" fn listener_hook(target: usize, old: usize, new: usize) -> u64 {
    if new != 0 {
        // SAFETY: the block the title hands to its camera listener (0x6F8
        // bytes, its own code reads +0x80..+0x208 of it).
        unsafe { read_block(new) };
    }
    let original = ORIGINAL_LISTENER.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached.
    unsafe { std::mem::transmute::<usize, ListenerFn>(original)(target, old, new) }
}

/// # Safety
/// `block` is a settings block of the title.
unsafe fn read_block(block: usize) {
    let base = BASE.load(Ordering::Acquire);
    let mut now = [0u32; 16];
    let mut bad = Vec::new();
    for (i, m) in MEMBERS.iter().enumerate() {
        // SAFETY: inside the block (offsets < 0x6F8).
        let value = unsafe { ((block + m.at) as *const u32).read() };
        // SAFETY: the structure's runtime descriptor (a global of the image,
        // filled at the title's start), passed to the title's function as
        // its own listener passes it.
        let max = unsafe {
            let structure = ((base + m.structure) as *const usize).read();
            if structure == 0 {
                -1
            } else {
                std::mem::transmute::<usize, RangeMaxFn>(base + RANGE_MAX)(structure, block + m.structure_at, block + m.at)
            }
        };
        let max = if (1..=1000).contains(&max) { max as u32 } else { MAX };
        if value > max {
            bad.push(format!("{} = {value} > {max}", m.name));
            now[i] = VALUES[i].load(Ordering::Relaxed);
        } else {
            VALUES[i].store(value, Ordering::Relaxed);
            now[i] = value;
        }
        MAXIMA[i].store(max, Ordering::Relaxed);
        now[8 + i] = max;
    }
    let reads = READS.fetch_add(1, Ordering::Relaxed) + 1;
    if !bad.is_empty() {
        tracing::warn!(block = format_args!("{block:#x}"), "mouse sens: values outside the item's range kept out: {}", bad.join(", "));
    }
    let mut last = LAST_SAID.lock().unwrap_or_else(|e| e.into_inner());
    if last.as_ref() == Some(&now) {
        return;
    }
    let first = last.is_none();
    *last = Some(now);
    drop(last);
    let list: Vec<String> = MEMBERS
        .iter()
        .enumerate()
        .map(|(i, m)| format!("{}={}/{} (t {:.2})", m.name, now[i], now[8 + i], now[i] as f32 / now[8 + i].max(1) as f32))
        .collect();
    tracing::info!(
        block = format_args!("{block:#x}"),
        reads,
        "mouse sens: {} the title's settings block (camera listener 0x5936670): {}",
        if first { "values read from" } else { "values changed in" },
        list.join(", ")
    );
}

// ---------------------------------------------------------------------------
// The rows the title makes.
// ---------------------------------------------------------------------------

type ConditionFn = unsafe extern "C" fn(usize, u32, usize) -> u64;
type RowStateFn = unsafe extern "C" fn(usize) -> u64;
type CameraSensFn = unsafe extern "C" fn(usize) -> u64;

/// In place of `0x2243190`: conditions 5 and 0x1d answered (the console
/// build answers false for both), the others by the title.
unsafe extern "C" fn condition_hook(manager: usize, id: u32, block: usize) -> u64 {
    let timed = crate::memcheck::timed(crate::memcheck::Hook::MouseSens);
    let answer = match (id & 0xff) as u8 {
        COND_KBM => Some((crate::nativekbm::keyboard_mouse_in_use(), &ANSWER_KBM, "5 (keyboard+mouse in use)")),
        COND_FIRST_PERSON => Some((crate::firstperson::on(), &ANSWER_FIRST, "0x1d (first-person section)")),
        _ => None,
    };
    if let Some((on, last, what)) = answer {
        if last.swap(u32::from(on), Ordering::Relaxed) != u32::from(on) {
            tracing::info!(
                condition = what,
                answer = on,
                frame = larp_gpu::frame::current(),
                "mouse sens: the settings condition {what} is {on} (the console build answers false): the title's rows that ask it show or hide"
            );
        }
        return u64::from(on);
    }
    drop(timed);
    let original = ORIGINAL_CONDITION.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached.
    unsafe { std::mem::transmute::<usize, ConditionFn>(original)(manager, id, block) }
}

/// The row's static item, as the title finds it from the binding.
///
/// # Safety
/// `row` is a settings row of the title.
unsafe fn row_item(row: usize) -> usize {
    // SAFETY: the binding `{node, parent, value}`; the node's descriptor's
    // first field is the item (the title reads it the same way).
    unsafe {
        let node = ((row + ROW_BINDING) as *const usize).read();
        if node != 0 {
            let desc = ((node + 8) as *const usize).read();
            return if desc == 0 { 0 } else { (desc as *const usize).read() };
        }
        let parent = ((row + ROW_BINDING + 8) as *const usize).read();
        if parent != 0 { ((parent + 0x10) as *const usize).read() } else { 0 }
    }
}

/// In place of `0x23a36d0`: the title's row state; a mouse row's is logged.
unsafe extern "C" fn row_state_hook(row: usize) -> u64 {
    let original = ORIGINAL_ROW_STATE.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached.
    let result = unsafe { std::mem::transmute::<usize, RowStateFn>(original)(row) };
    if row != 0 {
        // SAFETY: the row the title just updated.
        unsafe { note_row(row) };
    }
    result
}

/// # Safety
/// `row` is a settings row the title just updated.
unsafe fn note_row(row: usize) {
    let base = BASE.load(Ordering::Acquire);
    // SAFETY: the caller's.
    let item = unsafe { row_item(row) };
    let Some(i) = MEMBERS.iter().position(|m| base + m.item == item) else { return };
    let m = &MEMBERS[i];
    // SAFETY: the row's fields written by `0x23a4e10` and `0x23a36d0`.
    let (label, desc, tip, state, value_at) = unsafe {
        let r = |o: usize| ((row + o) as *const u32).read();
        (r(ROW_LABEL), r(ROW_DESC), r(ROW_TIP), ((row + ROW_STATE_AT) as *const u8).read(), ((row + ROW_VALUE) as *const usize).read())
    };
    let value = if value_at % 4 == 0 { read_u32(value_at) } else { None };
    if !ROWS_SAID.lock().unwrap_or_else(|e| e.into_inner()).insert((i, state, value.unwrap_or(u32::MAX))) {
        return;
    }
    let rows = ROWS.fetch_add(1, Ordering::Relaxed) + 1;
    tracing::info!(
        row = format_args!("{row:#x}"),
        item = format_args!("{:#x}", PREFERRED + m.item),
        label = format_args!("{label:#010x}"),
        desc = format_args!("{desc:#010x}"),
        texts_of_item = label == m.label && desc == m.desc,
        tip = format_args!("{tip:#010x}"),
        state = match state {
            0 => "shown",
            1 => "shown, disabled",
            2 => "hidden",
            _ => "?",
        },
        value = value.map_or("unreadable".to_owned(), |v| v.to_string()),
        rows,
        "mouse sens: the title's native row {} (Controls tab, {} section)",
        m.name,
        if m.first_person { "first person" } else { "third person" }
    );
}

/// In place of `0x9f10b0`: which pair the helper's metadata applies (the
/// last entry of type 0 or 2), then the title's step.
unsafe extern "C" fn camera_sens_hook(helper: usize) -> u64 {
    if helper != 0 {
        // SAFETY: the helper the title steps; its metadata as the step reads
        // it (`[helper + 0x48]`, list `+0x18`, count `+0x20`, type `+8`).
        let pair = unsafe {
            let meta = ((helper + 0x48) as *const usize).read();
            let mut pair = 0u32;
            if meta != 0 {
                let count = usize::from(((meta + 0x20) as *const u16).read());
                let list = ((meta + 0x18) as *const usize).read();
                for k in 0..count.min(64) {
                    let entry = if list == 0 { 0 } else { ((list + 8 * k) as *const usize).read() };
                    if entry == 0 {
                        continue;
                    }
                    match ((entry + 8) as *const u32).read() {
                        ENTRY_LOOK => pair = 1,
                        ENTRY_AIM => pair = 2,
                        _ => {}
                    }
                }
            }
            pair
        };
        if pair != 0 {
            CAMERA_HELPER.store(helper, Ordering::Relaxed);
            CAMERA_PAIR.store(pair, Ordering::Relaxed);
            CAMERA_FRAME.store(larp_gpu::frame::current(), Ordering::Relaxed);
            let mut said = CAMERA_SAID.lock().unwrap_or_else(|e| e.into_inner());
            if *said != Some((helper, pair)) {
                *said = Some((helper, pair));
                drop(said);
                tracing::info!(
                    helper = format_args!("{helper:#x}"),
                    pair = if pair == 2 { "aim" } else { "look" },
                    frame = larp_gpu::frame::current(),
                    "mouse sens: the camera the title stepped uses its {} sensitivity pair (0x9f10b0 metadata entry type {})",
                    if pair == 2 { "aim" } else { "look" },
                    if pair == 2 { ENTRY_AIM } else { ENTRY_LOOK }
                );
            }
        }
    }
    let original = ORIGINAL_CAMERA.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached.
    unsafe { std::mem::transmute::<usize, CameraSensFn>(original)(helper) }
}

/// Whether the camera the title stepped last (this frame or the one
/// before) applies the aim pair, as its own pad path does; `None` when the
/// hook is not in or no camera was stepped lately.
pub(crate) fn camera_aiming() -> Option<bool> {
    if !CAMERA_LIVE.load(Ordering::Relaxed) {
        return None;
    }
    let frame = CAMERA_FRAME.load(Ordering::Relaxed);
    if frame == 0 || frame + 2 < larp_gpu::frame::current() {
        return None;
    }
    Some(CAMERA_PAIR.load(Ordering::Relaxed) == 2)
}

/// Reads 4 bytes if the page is committed and readable, no guard page
/// (`crate::memcheck`: kept answers, the copy survives a page gone).
fn read_u32(at: usize) -> Option<u32> {
    if at == 0 {
        return None;
    }
    crate::memcheck::read::<u32>(at)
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

/// The static parser data of a member is build 1.0.2.1's: the record's
/// name hash, type, default and item, and the structure header's offset.
fn member_matches(base: usize, m: &Member) -> Result<(), String> {
    let size = image_size(base);
    if [m.record + 0x2c, m.header + 0x12 + 4 * (m.index + 1), m.structure + 8, m.item + 8].iter().any(|&end| end > size) {
        return Err("outside the image".to_owned());
    }
    // SAFETY: inside the mapped image (checked above); unaligned data.
    unsafe {
        let item = ((base + m.record) as *const usize).read_unaligned();
        let hash = ((base + m.record + 0x18) as *const u32).read_unaligned();
        let kind = ((base + m.record + 0x1c) as *const u8).read();
        let default = ((base + m.record + 0x24) as *const f64).read_unaligned();
        let offset = ((base + m.header + 0x12 + 4 * m.index) as *const u32).read_unaligned() as usize;
        let item_ok = item == base + m.item || item == PREFERRED + m.item;
        if !item_ok || hash != m.hash || kind != TYPE_U32 || default != f64::from(DEFAULT) || offset != m.at - m.structure_at {
            return Err(format!(
                "record {:#x}: item {item:#x}, hash {hash:#010x}, type {kind}, default {default}, offset {offset:#x}",
                PREFERRED + m.record
            ));
        }
    }
    Ok(())
}

/// How a hooked function's entry looks: build 1.0.2.1's, already detoured
/// by another hook (a `jmp` at the entry, the rest the title's), or other.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Entry {
    Title,
    Detoured,
    Other,
}

/// Compares a function: the bytes after its prologue (constant code), then
/// the prologue itself, which another detour may have replaced.
fn entry_state(base: usize, rva: usize, code: &[u8], prologue_len: usize) -> Entry {
    if !bytes_match(base, rva + prologue_len, &code[prologue_len..]) {
        return Entry::Other;
    }
    if bytes_match(base, rva, &code[..prologue_len]) {
        return Entry::Title;
    }
    // SAFETY: inside the image (the rest matched).
    let head = unsafe { std::slice::from_raw_parts((base + rva) as *const u8, 2) };
    if head[0] == 0xe9 || head == [0xff, 0x25] { Entry::Detoured } else { Entry::Other }
}

/// A jump table entry (`i32` from the table, constant .rdata) leads to `to`.
fn table_leads(base: usize, table: usize, index: usize, to: usize) -> bool {
    let at = table + 4 * index;
    if at + 4 > image_size(base) {
        return false;
    }
    // SAFETY: inside the image (checked).
    let rel = unsafe { ((base + at) as *const i32).read_unaligned() };
    (table as i64 + i64::from(rel)) as usize == to
}

/// Places the detours (called by `crate::mouselook::install` once its own
/// hook is in, so with `LARP_NATIVE_MOUSE_LOOK=1`). Each one is checked on
/// its own (constant code and .rdata only; the .data records before the
/// title fills them); one that fails is left out with a warning, the
/// others still go in.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet.
pub(crate) unsafe fn install(base: usize) {
    let said = |what: &str, rva: usize, why: &str| {
        tracing::warn!(at = format_args!("{:#x}", PREFERRED + rva), function = what, "mouse sens: {why}: this hook left out");
    };
    let entry = |what: &str, rva: usize, code: &[u8], prologue: usize| match entry_state(base, rva, code, prologue) {
        Entry::Title => true,
        Entry::Detoured => {
            said(what, rva, "the entry is already detoured by another hook (the rest is build 1.0.2.1's)");
            false
        }
        Entry::Other => {
            said(what, rva, "not build 1.0.2.1's code");
            false
        }
    };
    let code = |what: &str, rva: usize, bytes: &[u8]| {
        let ok = bytes_match(base, rva, bytes);
        if !ok {
            said(what, rva, "not build 1.0.2.1's code");
        }
        ok
    };
    // The listener: its code, the structures it passes, the members' data.
    let listener_ok = entry("5936670 (camera settings listener)", LISTENER, &LISTENER_CODE, LISTENER_PROLOGUE.len())
        && code("59366a1 (its block in r8)", LISTENER_BLOCK, &LISTENER_BLOCK_CODE)
        && code("5936715 (third person structure)", LISTENER_THIRD_REF, &LISTENER_THIRD_REF_CODE)
        && code("5936868 (first person structure)", LISTENER_FIRST_REF, &LISTENER_FIRST_REF_CODE)
        && code("597f990 (listener registration)", LISTENER_SET, &LISTENER_SET_CODE)
        && code("1c477b0 (member range maximum)", RANGE_MAX, &RANGE_MAX_CODE)
        && match MEMBERS.iter().find_map(|m| member_matches(base, m).err().map(|e| (m, e))) {
            Some((m, e)) => {
                tracing::warn!(member = m.name, "mouse sens: not build 1.0.2.1's settings data ({e}): the listener hook left out");
                false
            }
            None => true,
        };
    // The conditions: code, the false end, and the table entries of 5 and 0x1d.
    let conditions_ok = entry("2243190 (settings conditions)", CONDITION, &CONDITION_CODE, CONDITION_PROLOGUE.len())
        && code("22433b7 (its false end)", CONDITION_FALSE, &CONDITION_FALSE_CODE)
        && {
            let ok = [COND_KBM, COND_FIRST_PERSON]
                .iter()
                .all(|&id| table_leads(base, CONDITION_TABLE, usize::from(id) - 1, CONDITION_FALSE));
            if !ok {
                said("674c4bc (conditions table)", CONDITION_TABLE, "conditions 5/0x1d do not lead to the false end");
            }
            ok
        };
    let rows_ok = entry("23a36d0 (row state)", ROW_STATE, &ROW_STATE_CODE, ROW_STATE_PROLOGUE.len());
    // The camera step: code, its loop, and entry types 0 and 2 of its table.
    let camera_ok = entry("9f10b0 (camera sensitivity step)", CAMERA_SENS, &CAMERA_SENS_CODE, CAMERA_SENS_PROLOGUE.len())
        && code("9f1176 (its metadata loop)", CAMERA_SENS_LOOP, &CAMERA_SENS_LOOP_CODE)
        && {
            let ok = table_leads(base, CAMERA_SENS_TABLE, ENTRY_LOOK as usize, CAMERA_LOOK_CASE)
                && table_leads(base, CAMERA_SENS_TABLE, ENTRY_AIM as usize, CAMERA_AIM_CASE);
            if !ok {
                said("67653bc (camera entry table)", CAMERA_SENS_TABLE, "types 0/2 do not lead to the look/aim pair");
            }
            ok
        };
    BASE.store(base, Ordering::Release);
    let place = |what: &str, rva: usize, prologue: &[u8], hook: usize, original: &AtomicUsize| {
        // SAFETY: the caller's promise; each prologue is whole instructions
        // without branches or RIP-relative operands, at the function's entry.
        match unsafe { larp_loader::detour(base + rva, prologue, &[], hook, original) } {
            Ok(()) => true,
            Err(e) => {
                tracing::warn!(function = what, error = %e, "mouse sens: hook not placed");
                false
            }
        }
    };
    let listener = listener_ok
        && place("5936670 (camera settings listener)", LISTENER, &LISTENER_PROLOGUE, listener_hook as *const () as usize, &ORIGINAL_LISTENER);
    LIVE.store(listener, Ordering::Release);
    let conditions = conditions_ok
        && place("2243190 (settings conditions)", CONDITION, &CONDITION_PROLOGUE, condition_hook as *const () as usize, &ORIGINAL_CONDITION);
    CONDITIONS_LIVE.store(conditions, Ordering::Release);
    let rows = rows_ok
        && place("23a36d0 (row state)", ROW_STATE, &ROW_STATE_PROLOGUE, row_state_hook as *const () as usize, &ORIGINAL_ROW_STATE);
    let camera = camera_ok
        && place("9f10b0 (camera sensitivity step)", CAMERA_SENS, &CAMERA_SENS_PROLOGUE, camera_sens_hook as *const () as usize, &ORIGINAL_CAMERA);
    CAMERA_LIVE.store(camera, Ordering::Release);
    let fields: Vec<String> = MEMBERS.iter().map(|m| format!("{} +{:#x}", m.name, m.at)).collect();
    tracing::info!(
        listener,
        conditions,
        rows_log = rows,
        camera_pair = camera,
        default = DEFAULT,
        max = MAX,
        "mouse sens: hooks: the title's own mouse sensitivity members (settings block {}) feed the mouse branch, t = value / max (the title's pad formula, the PC reference's slider * 0.05); conditions 5 (keyboard+mouse in use) and 0x1d (first-person section) answered; aim pair as the title's camera picks it",
        fields.join(", ")
    );
}
