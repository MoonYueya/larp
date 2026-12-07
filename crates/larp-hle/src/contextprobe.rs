//! Input-context probe (build 1.0.2.1; RVAs from the preferred base
//! `0x140000000`). Measurement only, off by default: `LARP_CONTEXT_PROBE=1`
//! puts a log-only detour on the two functions
//! that ask for
//! and switch the input context. Each detour calls the title's function with
//! the title's arguments, returns its value unchanged and logs the context
//! hash, its name (the contexts of the title's control data, embedded below), the
//! frame number and the raw arguments, so the measurement can say whether the
//! hash really is a context and what the other arguments are.
//!
//! Read from the 1.0.2.1 binary for this module:
//! - `0x19cfa60(rcx = out, edx, r8d = hash, r9d, [rsp+0x28] = ptr)`: takes the
//!   lock at `0x14ab77b98`, copies the 2 bytes `ptr` points at, calls
//!   `0x41ca020(out, edx, hash, r9d, &copy)` and leaves through the unlock
//!   (`jmp 0x4d9dab0`). `0x41ca020` looks the hash up (`0x41ca110` gives a
//!   16-bit index, -1 for none) in a table of 0x98-byte records at
//!   `[0x14ab7a0a8]`; a first copied byte of 0 means "the record's own" bytes
//!   (`+0x80`/`+0x81`). Callers read a 4-byte result back from `out` (byte,
//!   byte, word): `0x2866d20` passes `InteractionLockOn` (`0xbf0250a2`),
//!   `edx` 0, `r9d` 2, a zero word; `0x2b1c750` passes `NoPlayerControl`
//!   (`0x250a2665`, or `0xa1d3a97d`/`0xf3fce851`), `edx` 1, `r9d` 0. Nobody
//!   reads `rax` after it.
//! - `0x1baf210(ecx = hash, edx, r8d, r9d, [rsp+0x28] = qword)`: keeps the
//!   last hash in `[0x1476cfb18]` and an `edx` beside it in `[0x1476cfb1c]`
//!   (with `r8d` 0 and the same hash it only stores `edx` and returns);
//!   compares the hash with `OnFoot` (`0xf5a638b9`), `InVehicle`
//!   (`0x579ffac8`) and others; the 5th argument is tested against 0. Callers
//!   such as `0x2637b00` pass `OnFoot` or `0x71c21326` with every other
//!   argument 0. Its `rax` is returned as it was.
//! - [I] (study): `0x19cfa60` asks for / looks up a context and `0x1baf210`
//!   switches to one by hash. What this probe logs decides it.
//!
//! With `LARP_MENU_MAPPINGS=1` (`crate::menumappings`) the detour on
//! `0x19cfa60` goes in even without the probe and keeps the result of each
//! request of a context that allows the cursor actions ([`CURSOR_CONTEXTS`]);
//! the mapper's update ([`poll_cursor_contexts`]) looks for it in the
//! title's list of active contexts, so [`cursor_context_active`] says
//! whether such a screen (pause menu, start screens) is on now: the mouse is
//! let go by itself there and a left click is the menu's. Its lines are
//! `menu context: ...` (always logged, a few per menu).
//!
//! Lines: the first [`FIRST_LINES`] calls of each distinct (function, hash),
//! a line when a function's hash differs from its previous call (at most
//! [`CHANGE_LINES_PER_WINDOW`] per summary window, the rest counted), and a
//! summary every ~5 s with the calls per context.
//!
//! Hook pattern as `crate::menucursor` (the code bytes of build 1.0.2.1 are
//! compared before anything is written; another build gets no hook and a log
//! line), whose mouse handling is ported from Darner (GPL-3.0, TrustNo1,
//! git.gtahub.st/trustno1/Darner, release v2026.12.04.01); this module is
//! under the same licence.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::Instant;

const PREFERRED: usize = 0x1_4000_0000;

/// [I] asks for / looks up a context: `(out, edx, hash, r9d, ptr)`.
const REQUEST: usize = 0x019c_fa60;
/// `push r15; push r14; push r12`: whole instructions, no branch or
/// RIP-relative operand, no branch into them.
const REQUEST_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54];
/// [I] switches the context by hash: `(hash, edx, r8d, r9d, qword)`.
const SWITCH: usize = 0x01ba_f210;
/// `push r15; push r14; push r13`: as above.
const SWITCH_PROLOGUE: [u8; 6] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x55];
/// The last hash `SWITCH` kept, and the `edx` kept with it.
const SWITCH_CURRENT: usize = 0x076c_fb18;
const SWITCH_CURRENT_ARG: usize = 0x076c_fb1c;

/// `0x19cfa60..0x19cfacc`, the whole function up to its tail `jmp`.
const REQUEST_CODE: [u8; 0x6c] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x38, 0x4c, 0x8b, 0xa4,
    0x24, 0x90, 0x00, 0x00, 0x00, 0x4c, 0x8d, 0x3d, 0x1c, 0x81, 0x1a, 0x09, 0x49, 0x89, 0xce, 0x44,
    0x89, 0xce, 0x44, 0x89, 0xc7, 0x89, 0xd3, 0x4c, 0x89, 0xf9, 0xe8, 0xb1, 0x50, 0x63, 0xfe, 0x41,
    0x8a, 0x04, 0x24, 0x48, 0x8d, 0x4c, 0x24, 0x36, 0x89, 0xda, 0x41, 0x89, 0xf8, 0x41, 0x89, 0xf1,
    0x88, 0x01, 0x41, 0x8a, 0x44, 0x24, 0x01, 0x88, 0x41, 0x01, 0x48, 0x89, 0x4c, 0x24, 0x20, 0x4c,
    0x89, 0xf1, 0xe8, 0x69, 0xa5, 0x7f, 0x02, 0x4c, 0x89, 0xf9, 0x48, 0x83, 0xc4, 0x38, 0x5b, 0x5f,
    0x5e, 0x41, 0x5c, 0x41, 0x5e, 0x41, 0x5f, 0xe9, 0xe4, 0xdf, 0x3c, 0x03,
];
/// `0x1baf210..0x1baf259`, up to `cmp esi, 0xf5a638b9` (`OnFoot`).
const SWITCH_CODE: [u8; 0x49] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0xe8,
    0x02, 0x00, 0x00, 0x44, 0x89, 0xcb, 0x45, 0x89, 0xc7, 0x89, 0xd5, 0x89, 0xce, 0x45, 0x85, 0xc0,
    0x75, 0x13, 0x39, 0x35, 0xe0, 0x08, 0xb2, 0x05, 0x75, 0x0b, 0x89, 0x2d, 0xdc, 0x08, 0xb2, 0x05,
    0xe9, 0x39, 0x05, 0x00, 0x00, 0x48, 0x8b, 0x3d, 0xec, 0x7b, 0xfa, 0x08, 0x48, 0x8d, 0x4c, 0x24,
    0x60, 0x48, 0x89, 0xfa, 0xe8, 0x97, 0xf1, 0x1d, 0xff,
];
/// The contexts of the title's control data with a
/// resolved name (the hash is [`joaat`] of it).
const CONTEXT_NAMES: [&str; 77] = [
    "OnFoot",
    "PrecisionAimContext",
    "InVehicle",
    "PARACHUTE",
    "MinigameFishing",
    "FrontendMenu",
    "map",
    "GameMenu",
    "GameMenuMouse",
    "LobbyMenu",
    "ShopBrowsing",
    "Wardrobe",
    "InteractionMultiInputRightTrigger",
    "InteractionMultiInputRightTriggerActiveUse",
    "QuickEquip",
    "QuickEquipAlt",
    "AnimalControlSet",
    "ShopCatalogue",
    "GenericViewable",
    "DocumentMenus",
    "SocialClubFeed",
    "SocialClubFeedOptions",
    "SocialClubFeedFilter",
    "PhotoFeed",
    "PhotoFeedFullscreen",
    "PhotoFeedOptions",
    "InteractionLockOn",
    "InspectItem",
    "InspectItemOutro",
    "UIFeedInteractOverride",
    "MaintainInspectWeapon",
    "NoPlayerControl",
    "Benchmark",
    "PhotoMode",
    "CARWASH",
    "lRVu",
    "ATM",
    "INPUTGROUP_LOOK",
    "INPUTGROUP_MOVE",
    "INPUTGROUP_FRONTEND_DPAD_ALL",
    "INPUTGROUP_FRONTEND_DPAD_UD",
    "INPUTGROUP_FRONTEND_DPAD_LR",
    "INPUTGROUP_FRONTEND_NAV_ALL",
    "INPUTGROUP_FRONTEND_NAV_UD",
    "INPUTGROUP_FRONTEND_NAV_LR",
    "INPUTGROUP_FRONTEND_LSTICK_ALL",
    "INPUTGROUP_FRONTEND_RSTICK_ALL",
    "INPUTGROUP_FRONTEND_GENERIC_UD",
    "INPUTGROUP_FRONTEND_GENERIC_LR",
    "INPUTGROUP_FRONTEND_BUMPERS",
    "INPUTGROUP_FRONTEND_TRIGGERS",
    "INPUTGROUP_FRONTEND_STICKS",
    "INPUTGROUP_SCRIPT_DPAD_ALL",
    "INPUTGROUP_SCRIPT_DPAD_UD",
    "INPUTGROUP_SCRIPT_DPAD_LR",
    "INPUTGROUP_SCRIPT_LSTICK_ALL",
    "INPUTGROUP_SCRIPT_RSTICK_ALL",
    "INPUTGROUP_SCRIPT_BUMPERS",
    "INPUTGROUP_SCRIPT_TRIGGERS",
    "INPUTGROUP_RADIAL_MENU_NAV_CYCLE",
    "INPUTGROUP_FLY",
    "INPUTGROUP_SUB",
    "INPUTGROUP_VEH_MOVE_ALL",
    "INPUTGROUP_CURSOR",
    "INPUTGROUP_CURSOR_SCROLL",
    "INPUTGROUP_SNIPER_ZOOM_SECONDARY",
    "INPUTGROUP_GAME_MENU_ALL",
    "INPUTGROUP_GAME_MENU_UD",
    "INPUTGROUP_GAME_MENU_LR",
    "INPUTGROUP_GAME_MENU_TAB_LR",
    "INPUTGROUP_GAME_MENU_TAB_LR_SECONDARY",
    "INPUTGROUP_GAME_MENU_SCROLL",
    "INPUTGROUP_DOCUMENT_PAGE_LR",
    "INPUTGROUP_MINIGAME_FISHING_LSTICK_ALL",
    "INPUTGROUP_MINIGAME_FISHING_RSTICK_ALL",
    "INPUTGROUP_GAME_MENU_RSTICK_ALL",
    "INPUTGROUP_GAME_MENU_LSTICK_ALL",
];
/// The contexts of the same file without a resolved name, by hash.
const CONTEXT_HASHES: [u32; 449] = [
    0x241fb4ec, 0x683fd0e6, 0x0861b8e0, 0x7fe928d8, 0x8eb0cfeb, 0xf548ae33, 0x8644caad, 0x913c1546,
    0x40bd8a98, 0x0244354b, 0x0b1d96fa, 0xc4e7012b, 0x2bb14d88, 0x4c7e0767, 0x2f9b59d2, 0x6a51fb4e,
    0xad99af6e, 0x3db71431, 0xb19ffa90, 0x282e07df, 0xda99a270, 0xe7d62388, 0x97c38d5d, 0xc91d76e7,
    0xba00a258, 0x4abbae8b, 0x2fbf2a07, 0xa2255d76, 0xef6bd7aa, 0x4aef07bb, 0x5da2a411, 0x92071450,
    0xd05cfe46, 0xb40f2d21, 0xdfc797bb, 0x0b18ac88, 0x48e3a629, 0x6125abba, 0x7fc289b4, 0x31347f18,
    0x5b9ae1ea, 0x50343d6e, 0xca1959ff, 0xa339f81b, 0xcec8acbb, 0x7437783c, 0xda812393, 0xfd4ccf6d,
    0x605dc1df, 0x429745c7, 0xf75b0e02, 0xeb1b5d31, 0x324ace2e, 0xb1200ee8, 0x237445ed, 0x087924b0,
    0xec658ed7, 0xb546ec44, 0xe2bcd8ed, 0x39da7bb9, 0xc90efcc4, 0xb6fc7d5c, 0x3761c5e5, 0x61a612ca,
    0x19591f0e, 0x93115be1, 0xbf89d293, 0x5197811d, 0x85cc2f50, 0x9fd6c80b, 0x674c40dd, 0x483532c3,
    0x3b627f96, 0x5f85c2da, 0xed4abc4c, 0x45eaeb29, 0x0c80cac7, 0xd60d9673, 0x083adf8e, 0xaf46b85a,
    0x88d6e22a, 0x632df0af, 0x2fa3a5a7, 0x350b7b05, 0x3b23f0a2, 0x93ed4b55, 0xae76a193, 0xfa71412b,
    0x6b85bf4d, 0xf75e17df, 0x47a4970e, 0xa31a91f2, 0x099f0fed, 0xb159ff20, 0x38d81794, 0x1bb4bcd5,
    0xc1690001, 0x36511de2, 0x186195cf, 0xc30bb90f, 0x946b3f77, 0xfa8620bb, 0xcd129902, 0xb1f46ede,
    0x4d7a068e, 0x2e51c6e3, 0xb1296e1d, 0x99143149, 0xcf809fa2, 0x1375fa52, 0xf7e35c23, 0x88876a14,
    0x6b38a443, 0x908ce3b8, 0xeac5f72d, 0x7f93b6f9, 0x1309b6fb, 0x30866295, 0x332799f0, 0xbb9318e1,
    0xc543aa59, 0x376b7fd9, 0x27822c54, 0x4ee838ec, 0xbf422ddf, 0x2b1a2476, 0xf44ab179, 0x7bb3124b,
    0xa1d3a97d, 0xee1b99b5, 0x050079f5, 0x74b4cb2f, 0x003e63b8, 0xf3fce851, 0x6b03415c, 0x38b9baac,
    0xd5647db9, 0x2bd032ed, 0xf1252c90, 0xb452c1da, 0x58d7da3c, 0x36c5bd1c, 0x52c25ae5, 0xad326389,
    0x6603ad5f, 0x7e3776ab, 0x7a7568a7, 0xc4f0d463, 0x2bf8772c, 0xba4b6b4c, 0x69027272, 0x51c24d72,
    0x42793ee3, 0x1ff0ee37, 0x4bac0e54, 0x41df565e, 0x2d8af884, 0x77c664c7, 0xe2a0c887, 0x43375027,
    0x6dfc10be, 0xeb78ca73, 0xd6cc4309, 0x419e209e, 0xf682e4ac, 0x3f6a3115, 0x058ad9be, 0x521ffe2c,
    0xa46a58a8, 0xc3914fe8, 0x731f46f7, 0xb632dcf1, 0xefab96f0, 0xb7fb4cd7, 0x2fef353d, 0x111c381b,
    0x287016f5, 0x3cf23439, 0x1daf09ec, 0x04e93b82, 0x4147a114, 0xb345ef7c, 0x5b67431a, 0xb632f059,
    0xb20a18ce, 0x243f5354, 0x52ee716f, 0x9c0e1832, 0xeec9836b, 0xc31455db, 0x70831b23, 0x4e896785,
    0x7f674bf3, 0x3feeb2c9, 0x42748f0b, 0xc7f3b67e, 0xe4ccac93, 0x06a2084f, 0x7f73bea9, 0x19bb7be7,
    0xa185e615, 0x920559ae, 0x89a17400, 0x9bfaad07, 0x005a5280, 0x432053e8, 0xfe5a3176, 0xc2aa4c87,
    0xbfb02964, 0x68077fd8, 0xae19e6e9, 0x687285e3, 0x27d8df74, 0x9f0fb819, 0x956d3cae, 0x8f9c561c,
    0x835bafc9, 0x15477722, 0xb73df55b, 0x551220d9, 0xc0bbfb57, 0x093b91dd, 0x3fcf9b05, 0x6d8464ba,
    0x0fa5793e, 0x5fb7a65f, 0x78088e3a, 0xfe3a39bc, 0x721f34df, 0x329f9f94, 0x3614f279, 0x17d93ced,
    0x62dae0f7, 0x676f68bd, 0xb30bcc01, 0xde2b9b7a, 0x414af09e, 0x9a2f4d94, 0xab927c86, 0x17094d9c,
    0xc2379bbe, 0x4f2b9a86, 0x7b73cede, 0xc13c308e, 0x7e9b2b57, 0x811eb691, 0x3053af51, 0xe57c49be,
    0x447b6d6d, 0x6b29e5bd, 0xf4f509b8, 0x509ed997, 0xe5263849, 0x4d9b6e69, 0x716ae484, 0x62e5ca01,
    0x055fc7f8, 0x719172b0, 0xa5f5170d, 0x978dbf7b, 0x31a0baf6, 0xdd1e5fa9, 0x466d01b5, 0xfb6fe25b,
    0xdd4dbd7a, 0x21193d88, 0xa21d5243, 0xb8a70c2e, 0x56176136, 0x9ef779c5, 0xc8a2cac4, 0x929e0a34,
    0x947a35e5, 0x7fb807a3, 0xdb310406, 0xa9072303, 0xcd257dff, 0xed478e40, 0x8176f29c, 0xb4787757,
    0x24048ea3, 0x16d36dc4, 0xa1239f2b, 0x479a57fa, 0xf4fdc93b, 0xd8f9e406, 0xc3906992, 0x313fc4c4,
    0xe6d44067, 0x53b1383e, 0xdee12e06, 0x6fe38a27, 0xc283df2e, 0x3ca5a370, 0xeacd2f50, 0x4007080c,
    0x6fdfe7ff, 0x40feaa18, 0xaf99c05f, 0x59f96680, 0xad51814b, 0x03ff5588, 0x836f4ab0, 0x495bb41a,
    0xa5c060d3, 0x2ed97496, 0xa75093ed, 0xf6679a95, 0x09bdd278, 0xb74aea13, 0xf1e50a18, 0xce572a8f,
    0xdc45d1f4, 0x9e94ef21, 0xede0ff46, 0x94e39516, 0xb68e28b9, 0x0fe3a9bb, 0xac7897a3, 0x6b0572b8,
    0x9c086080, 0xc9098100, 0x904a25cf, 0x787547b7, 0xa8ee6ee6, 0x51d928fd, 0xd53214be, 0x76854af7,
    0x1cfd14ff, 0x0f74c171, 0xa5ac7088, 0x86346baf, 0x92fc1fff, 0x7b1e4af5, 0x7e0a613b, 0x72fce379,
    0x1512db77, 0xf4cace1b, 0xcb248967, 0xbfdda5bb, 0x72e399c2, 0xd358a354, 0x79e28355, 0x12980d6c,
    0xb3240019, 0xd02d10f8, 0xd6f4355e, 0xe5f75d65, 0xe2d26173, 0x99a94129, 0x4280908e, 0x54f17a77,
    0xfcf03fd3, 0xccc4c53d, 0xd2595fd2, 0xf082f542, 0x3eeb00e5, 0x7f9be28b, 0xa509f3b1, 0x9355bcc8,
    0x55c77e52, 0x7bb2b526, 0x109c9753, 0x981d5edb, 0x647b66ff, 0x5150ee73, 0x0c301974, 0xe29ec7d3,
    0x9409b4da, 0x09c0c858, 0x261e3969, 0x32963fb7, 0x067a5dca, 0x96a3ceb1, 0xfe4c6e6d, 0x56a97148,
    0xbf897734, 0x06db276b, 0x3a69067b, 0x4d5ddfae, 0xb3960d38, 0x45b1f3c5, 0xc4c9998c, 0x32745ebd,
    0x8ea6c6e8, 0x78ba831d, 0x12ea7894, 0xff993d8b, 0xf8e48fbb, 0xfe3346d4, 0x6952ffac, 0x9d363e91,
    0xc5ffdba5, 0xaaaeb6b5, 0xcfc11048, 0xf13a76ed, 0x84861fc0, 0xab2b3010, 0x797f4205, 0x44b35e8f,
    0x5c771719, 0x0a9d3455, 0x69b1add3, 0xf4c4db20, 0x9d7c5bdf, 0xf4c6840c, 0x86b1f5e3, 0x0eb8782d,
    0xa251cb36, 0x81096616, 0x3978a56a, 0x28cdc578, 0x4c3e62d7, 0x2c7a1dac, 0x1a773cee, 0xc1151c8b,
    0xa022bf2f, 0xb21914ac, 0x3c25be81, 0x06062969, 0x88021c9d, 0x6b22bf6c, 0xb79eb3b1, 0x4f7f8071,
    0x382ffef4, 0x4100a7ba, 0x94e64ada, 0x31adf237, 0xce8f3304, 0x9268f172, 0x4b752efd, 0x64b03755,
    0xe90ddb7a, 0xd5c3397b, 0xa92de7ba, 0xcfc482fe, 0x2f132569, 0xc66ea1cd, 0x631da4f7, 0x8e861c97,
    0xabca82ba, 0xc5d72e5d, 0x4f6b0e92, 0x54be5b81, 0xfde710bc, 0x288241df, 0xdd695cc6, 0x7e517316,
    0x96c2349f,
];

/// Lines for the first calls of each distinct (function, hash).
const FIRST_LINES: u64 = 4;
/// Distinct (function, hash) pairs that get their first lines; later ones are only counted.
const MAX_PAIRS_LOGGED: usize = 512;
/// "Hash changed" lines per summary window.
const CHANGE_LINES_PER_WINDOW: u64 = 32;
const SUMMARY_EVERY_US: u64 = 5_000_000;
/// Contexts listed per function in a summary (most called first).
const SUMMARY_TOP: usize = 24;

/// The title's context hash: joaat of the lower-case name (also its action hashes).
pub(crate) const fn joaat(name: &str) -> u32 {
    let bytes = name.as_bytes();
    let mut h: u32 = 0;
    let mut i = 0;
    while i < bytes.len() {
        h = h.wrapping_add(bytes[i].to_ascii_lowercase() as u32);
        h = h.wrapping_add(h << 10);
        h ^= h >> 6;
        i += 1;
    }
    h = h.wrapping_add(h << 3);
    h ^= h >> 11;
    h.wrapping_add(h << 15)
}

// The immediates the study read at the call sites.
const _: () = assert!(joaat("OnFoot") == 0xf5a6_38b9);
const _: () = assert!(joaat("InVehicle") == 0x579f_fac8);
const _: () = assert!(joaat("InteractionLockOn") == 0xbf02_50a2);
const _: () = assert!(joaat("NoPlayerControl") == 0x250a_2665);

static PROBE_ON: LazyLock<bool> =
    LazyLock::new(|| std::env::var("LARP_CONTEXT_PROBE").is_ok_and(|v| v.trim() == "1"));

/// The contexts whose actions include `INPUT_CURSOR_X`/`INPUT_CURSOR_ACCEPT`
/// (the title's control data): `FrontendMenu`, `map`, `GameMenuMouse`,
/// `SocialClubFeedOptions`, `SocialClubFeedFilter`, `PhotoFeed`,
/// `PhotoFeedFullscreen`, `PhotoFeedOptions`, `ATM` and five without a name.
/// Only "the title reads the mouse pointer here" (the test checks it against
/// the data, `crate::inputrules::reads_cursor`). Esc no longer follows it
/// (rule R2, [`esc_route_now`]) and the menus without the cursor actions are
/// told apart ([`LIST_MENUS_FIXED`], or the data with `LARP_MENU_CURSOR_DATA=1`).
const CURSOR_CONTEXTS: [u32; 14] = [
    joaat("FrontendMenu"),
    joaat("map"),
    joaat("GameMenuMouse"),
    joaat("SocialClubFeedOptions"),
    joaat("SocialClubFeedFilter"),
    joaat("PhotoFeed"),
    joaat("PhotoFeedFullscreen"),
    joaat("PhotoFeedOptions"),
    joaat("ATM"),
    0x5f85_c2da,
    0x0c80_cac7,
    0xd60d_9673,
    0x6603_ad5f,
    0x7685_4af7,
];
/// The named list menus without cursor actions where the mouse is let go
/// while `LARP_MENU_CURSOR_DATA` is off (the gun shop asked
/// for `ShopCatalogue`, no cursor came): the contexts of the title's control data
/// with `INPUT_GAME_MENU_UP`, `_DOWN`, `_ACCEPT` and `_CANCEL` and a menu
/// name: `ShopCatalogue` (the shop's UI is fwui, `MV_ShopMenu` /
/// `SCRN_ShopsIndex`, lists `shops_list_view`/`shops_grid_view` with
/// `uiScreenNavigationBehavior`), `Wardrobe`, `GameMenu`, `LobbyMenu`,
/// `SocialClubFeed`. Left out: `InspectItem` (its `INPUT_INSPECT_LR/UD` turn
/// the item), `GenericViewable`, `DocumentMenus`, `ShopBrowsing` (no list
/// accept) and the unnamed ones (`AnimalControlSet` has the same actions).
/// With `LARP_MENU_CURSOR_DATA=1` the rule of the data replaces this list
/// (`crate::inputrules::menu_cursor_data`, rule R3).
const LIST_MENUS_FIXED: [u32; 5] = [
    joaat("ShopCatalogue"),
    joaat("Wardrobe"),
    joaat("GameMenu"),
    joaat("LobbyMenu"),
    joaat("SocialClubFeed"),
];
static MENU_CURSOR_DATA: LazyLock<bool> =
    LazyLock::new(|| std::env::var("LARP_MENU_CURSOR_DATA").is_ok_and(|v| v.trim() == "1"));

/// A screen where the mouse is let go (and a left click is the menu's): the
/// title reads the cursor there, or (rule R3) a menu by the data with
/// `LARP_MENU_CURSOR_DATA=1`, else one of [`LIST_MENUS_FIXED`].
pub(crate) fn is_menu_context(hash: u32) -> bool {
    CURSOR_CONTEXTS.contains(&hash)
        || if *MENU_CURSOR_DATA {
            crate::inputrules::menu_cursor_data(hash).is_some()
        } else {
            LIST_MENUS_FIXED.contains(&hash)
        }
}

const _: () = assert!(joaat("FrontendMenu") == 0x4418_df2d);
const _: () = assert!(joaat("ShopCatalogue") == 0x7685_ccab);
/// A cursor context asked for this recently counts as on screen.
const CURSOR_CONTEXT_FRESH_US: u64 = 1_000_000;
/// When the title last asked for a cursor context (0: never).
static LAST_CURSOR_CONTEXT_US: AtomicU64 = AtomicU64::new(0);
static LOGGED_CURSOR_CONTEXT: AtomicBool = AtomicBool::new(false);

/// The title asked for a context with the cursor actions in the last second
/// (only known while the `0x19cfa60` detour is in).
pub(crate) fn cursor_context_fresh() -> bool {
    let last = LAST_CURSOR_CONTEXT_US.load(Ordering::Relaxed);
    last != 0 && now_us().saturating_sub(last) <= CURSOR_CONTEXT_FRESH_US
}

// ---------------------------------------------------------------------------
// Whether a cursor context is still on: the title's list of active contexts.
// ---------------------------------------------------------------------------
//
// Read from the 1.0.2.1 binary for this part:
// - `0x41ca020` (under `0x19cfa60`'s lock, the mapper's `0x14ab77b98`) puts
//   the request in a list `L = 0x14ab778d0 + 0xf48 + slot * 0x60` (`slot` a
//   byte of the context's record, `+0x81`): `0x41ca200` appends a 16-byte
//   entry `{u16 record id, u16 L.id, u16 L.count_of_adds, u32, u32 mode}` to
//   `[L + 0x28]` (count `[L + 0x24]`, capacity `[L + 0x20]`), and copies
//   bytes `+2..+6` of the entry to the caller's 4-byte result. `L.id`
//   (`[L + 0x54]`) is written by `0x41c9c70` when the slot is made: low byte
//   the user byte `[0x14ab7a315]`, high byte the slot number (slots made so
//   far: `[0x14ab78814]`). So the result is `{user, slot, generation}`.
// - `0x41cb0b0(&result)` (same lock) checks `user == [0x14ab7a315] && slot <
//   [0x14ab78814]` (`0x6ccfb0`) and looks for an entry with the same bytes
//   `+2..+6` in that slot's list (`0x41cb140`, which also wants mode 2): the
//   title's own "is this request still on".
// - `0x41cb7a0(out, user, slot)` gives a slot's current context: the record
//   of its LAST entry (`0x53691f0` reads entry `count - 1`), `[record +
//   0x84]`. So each slot's list is a stack, and a context is on while its
//   entry is in it.
// - [I] When the screen that asked goes away, the title takes its entry out
//   of the list (the function that does it was not found). What the log of
//   a run says decides it (`menu context: ... no longer in the title's
//   list`).
//
// [`poll_cursor_contexts`] does `0x41cb0b0`'s search (without the mode
// test, whose meaning is not known; the mode is logged) on the mapper's
// thread inside its update, which holds the lock.

/// The slots' lists (`L` of slot 0).
const CONTEXT_LISTS: usize = 0x0ab7_8818;
const CONTEXT_LIST_SIZE: usize = 0x60;
/// Slots made so far, and the user byte of the results.
const CONTEXT_SLOTS: usize = 0x0ab7_8814;
const CONTEXT_USER: usize = 0x0ab7_a315;
/// The most requests of cursor contexts followed at once.
const TRACKED_MAX: usize = 8;
/// `0x41cb0b0..0x41cb13e` and `0x41cb140..0x41cb17d` (compared, never called).
const STILL_ON: usize = 0x041c_b0b0;
const STILL_ON_CODE: [u8; 0x8e] = [
    0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x30, 0x48, 0x89, 0xce, 0x48, 0x8d, 0x0d, 0xd7, 0xca, 0x9a,
    0x06, 0xe8, 0x7a, 0x9a, 0xe3, 0xfb, 0x8a, 0x1e, 0x40, 0x8a, 0x7e, 0x01, 0x8b, 0x0d, 0x42, 0xd7,
    0x9a, 0x06, 0x8a, 0x15, 0x3d, 0xf2, 0x9a, 0x06, 0x41, 0x89, 0xd8, 0x41, 0x89, 0xf9, 0xe8, 0xcd,
    0x1e, 0x50, 0xfc, 0x84, 0xc0, 0x74, 0x3f, 0x4c, 0x8d, 0x44, 0x24, 0x2c, 0x40, 0x0f, 0xb6, 0xc7,
    0x48, 0x8d, 0x15, 0xd9, 0xc7, 0x9a, 0x06, 0x41, 0x88, 0x18, 0x41, 0x88, 0x78, 0x01, 0x48, 0x8d,
    0x04, 0x40, 0x0f, 0xb7, 0x4e, 0x02, 0xc1, 0xe0, 0x05, 0x66, 0x41, 0x89, 0x48, 0x02, 0x8b, 0x8c,
    0x10, 0x6c, 0x0f, 0x00, 0x00, 0x48, 0x8b, 0x94, 0x10, 0x70, 0x0f, 0x00, 0x00, 0xe8, 0x1e, 0x00,
    0x00, 0x00, 0x89, 0xc6, 0xeb, 0x02, 0x31, 0xf6, 0x48, 0x8d, 0x0d, 0x69, 0xca, 0x9a, 0x06, 0xe8,
    0x7c, 0x29, 0xbd, 0x00, 0x89, 0xf0, 0x48, 0x83, 0xc4, 0x30, 0x5b, 0x5f, 0x5e, 0xc3,
];
const STILL_ON_SEARCH: usize = 0x041c_b140;
const STILL_ON_SEARCH_CODE: [u8; 0x3d] = [
    0x85, 0xc9, 0x74, 0x2e, 0x89, 0xc8, 0x41, 0x8a, 0x08, 0x45, 0x8a, 0x48, 0x01, 0x45, 0x0f, 0xb7,
    0x40, 0x02, 0x48, 0xc1, 0xe0, 0x04, 0x38, 0x4a, 0x02, 0x75, 0x0d, 0x44, 0x38, 0x4a, 0x03, 0x75,
    0x07, 0x66, 0x44, 0x39, 0x42, 0x04, 0x74, 0x0d, 0x48, 0x83, 0xc2, 0x10, 0x48, 0x83, 0xc0, 0xf0,
    0x75, 0xe4, 0x31, 0xc0, 0xc3, 0x83, 0x7a, 0x0c, 0x02, 0x0f, 0x94, 0xc0, 0xc3,
];

/// A cursor context request the title made: the context and its result.
#[derive(Clone, Copy, Debug)]
struct Tracked {
    hash: u32,
    result: u32,
    since_frame: u64,
    /// Seen in the title's list at least once.
    seen: bool,
}

static TRACKED: Mutex<Vec<Tracked>> = Mutex::new(Vec::new());
/// The list was read and held a request of ours (or held none any more):
/// [`cursor_context_active`] answers from it, not from the time of the request.
static LIST_READ: AtomicBool = AtomicBool::new(false);
/// A cursor context is in the title's list now.
static CONTEXT_ON: AtomicBool = AtomicBool::new(false);
/// A context of the mouse axes (`crate::menumappings::mouse_axes`: a stick
/// minigame that switches the camera off) is in the title's list now.
static AXIS_CONTEXT_ON: AtomicBool = AtomicBool::new(false);

/// The contexts whose own right-stick axes get the mouse (`keymap_mouse_axes.tsv`).
fn is_mouse_axis_context(hash: u32) -> bool {
    crate::menumappings::mouse_axes().iter().any(|(_, _, contexts)| contexts.contains(&hash))
}

/// A stick minigame of the mouse axes is on: from the title's list of active
/// contexts or the slots' tops read at the mapper's tick ([`tick`]); `None`:
/// neither is read (the gain then stays off).
pub(crate) fn mouse_axis_context_listed() -> Option<bool> {
    let list = (LIST_READ.load(Ordering::Relaxed) && !LIST_REFUSED.load(Ordering::Relaxed))
        .then(|| AXIS_CONTEXT_ON.load(Ordering::Relaxed));
    let tick = TICK_READ.load(Ordering::Relaxed).then(|| TICK_AXIS.load(Ordering::Relaxed) != 0);
    match (list, tick) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(false) || b.unwrap_or(false)),
    }
}

/// A context of the mouse axes the title asked for (`0x19cfa60`) in the last
/// `within_us` (0: none). The stick minigame's HUD may be set up in the frame
/// of its request, before the next tick sees the context on top of its slot
/// (measured: asked at frame 4568, on top at 4569, no icon swapped).
pub(crate) fn mouse_axis_context_asked(within_us: u64) -> u32 {
    let now = now_us();
    let asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    asked
        .iter()
        .find(|&(&h, a)| now.saturating_sub(a.at_us) <= within_us && is_mouse_axis_context(h))
        .map_or(0, |(&h, _)| h)
}

/// A stick minigame whose mouse axes the title reads as the stick's POSITION
/// is on (`keymap_mouse_axes.tsv`, 4th column `posicao`): that context, from
/// the slots' tops at the tick or the title's list (0: none).
pub(crate) fn position_axis_context() -> u32 {
    match TICK_POSITION.load(Ordering::Relaxed) {
        0 => LIST_POSITION.load(Ordering::Relaxed),
        h => h,
    }
}
/// The list could not be read as expected (another layout): the fallback stays.
static LIST_REFUSED: AtomicBool = AtomicBool::new(false);

/// The title has a context with the cursor actions on now (a menu, the
/// start screens): from the title's list of active contexts once it has
/// been read ([`poll_cursor_contexts`]) or a menu context on top of a slot at
/// the mapper's tick ([`tick`]), else "asked for in the last second"
/// ([`cursor_context_fresh`]).
pub(crate) fn cursor_context_active() -> bool {
    match cursor_context_listed() {
        Some(on) => on,
        None => cursor_context_fresh(),
    }
}

/// A menu context is on (`Some`): in the title's list of active contexts,
/// or (rules (a) and (b) of the shops) on top
/// of one of the title's slots at the mapper's tick, before its update takes
/// the requests of one frame out (the gun shop and the Pay 'n' Spray ask for
/// their context every frame: in the list it is never seen). `None`: neither
/// is read (no mapper hook, or another layout). What lets the mouse go by
/// itself (`crate::menucursor::free_reason`): the time of a request alone
/// does not say when the screen closes.
pub(crate) fn cursor_context_listed() -> Option<bool> {
    let list = (LIST_READ.load(Ordering::Relaxed) && !LIST_REFUSED.load(Ordering::Relaxed))
        .then(|| CONTEXT_ON.load(Ordering::Relaxed));
    let tick = TICK_READ.load(Ordering::Relaxed).then(|| TICK_MENU.load(Ordering::Relaxed) != 0);
    match (list, tick) {
        (None, None) => None,
        (a, b) => Some(a.unwrap_or(false) || b.unwrap_or(false)),
    }
}

/// Why a menu context is on now, for `crate::menucursor::free_reason` (the
/// mouse's "let go" line): the tick's top first (the earlier reader).
pub(crate) fn menu_context_reason() -> Option<&'static str> {
    match TICK_MENU.load(Ordering::Relaxed) & 0xff {
        TOP_SCRIPT_MENU => return Some("menu (a script menu context on top of a slot at the mapper's tick)"),
        TOP_UI_MENU => return Some("menu (a UI menu context on top of a slot at the mapper's tick)"),
        _ => {}
    }
    (LIST_READ.load(Ordering::Relaxed) && !LIST_REFUSED.load(Ordering::Relaxed) && CONTEXT_ON.load(Ordering::Relaxed))
        .then_some("menu (cursor context in the title's list)")
}

// ---------------------------------------------------------------------------
// The slots' tops at the mapper's tick (`crate::nativekbm::tick_hook`, before
// the title's update `0x41cb8e0`): what the title's own input uses this
// frame. A request of one frame (mode != 2) is gone from the list by
// `PROCESS_EVENTS` (`0x41cb9e0`, where [`poll_cursor_contexts`] reads), but
// is the slot's top here (measured:
// `slot27=ShopCatalogue` at the tick, 4,667 "no longer in the list").
// ---------------------------------------------------------------------------

/// Kinds of a menu top (low byte of [`TICK_MENU`]).
const TOP_SCRIPT_MENU: u64 = 1;
const TOP_UI_MENU: u64 = 2;
/// The tick read the tops at least once.
static TICK_READ: AtomicBool = AtomicBool::new(false);
/// The first menu top: `hash << 32 | slot << 8 | kind` (0: none).
static TICK_MENU: AtomicU64 = AtomicU64::new(0);
/// The first top that is a context of the mouse axes (0: none).
static TICK_AXIS: AtomicU32 = AtomicU32::new(0);
/// The first top that is a context of the mouse axes read as a position (0: none).
static TICK_POSITION: AtomicU32 = AtomicU32::new(0);
/// The position context in the title's list (0: none).
static LIST_POSITION: AtomicU32 = AtomicU32::new(0);
/// Every slot's top context at the last tick, lowest slot first.
static TICK_TOPS: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Whether the probe's hooks are in (its contexts can be read); the
/// diagnostics' phone probe asks before it reads them.
#[cfg(feature = "diagnostics")]
pub(crate) fn probe_active() -> bool {
    BASE.load(Ordering::Acquire) != 0
}

/// The contexts on now, the most specific first: those asked for
/// (`0x19cfa60`) in the last `within_us`, then the slots' tops at the last
/// tick from the highest slot down (slot 0 holds `OnFoot`/`InVehicle`).
pub(crate) fn contexts_now(within_us: u64) -> Vec<u32> {
    let now = now_us();
    let mut out: Vec<u32> = ASKED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .filter(|(_, a)| now.saturating_sub(a.at_us) <= within_us)
        .map(|(&h, _)| h)
        .collect();
    for &h in TICK_TOPS.lock().unwrap_or_else(|e| e.into_inner()).iter().rev() {
        if !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// Rule (a): a script menu context ([`is_menu_context`]); rule (b): the
/// `ActionContext` of a UI menu input context (`crate::inputrules::ui_menu_context`).
fn menu_top_kind(hash: u32) -> u64 {
    if is_menu_context(hash) {
        TOP_SCRIPT_MENU
    } else if crate::inputrules::ui_menu_context(hash) {
        TOP_UI_MENU
    } else {
        0
    }
}

fn is_position_context(hash: u32) -> bool {
    crate::menumappings::mouse_axis_position_contexts().contains(&hash)
}

/// The mapper's tick: reads every slot's top context (`0x41cb7a0`, the
/// mapper's lock held), keeps the first menu, mouse-axes and position
/// contexts, logs their changes with the frame, and asks the window's thread
/// to let the mouse go / take it back in this same frame
/// (`crate::menucursor::watch_state`).
pub(crate) fn tick() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 || !TOP_OK.load(Ordering::Relaxed) {
        return;
    }
    let (menu, axis, position) = crate::nativekbm::with_mapper_lock(|| {
        let slots = read_u32(CONTEXT_SLOTS).min(MOST_SLOTS);
        let user = u32::from(read_u8(CONTEXT_USER));
        // SAFETY: the title's function (bytes compared at install), its lock held.
        let top = unsafe { std::mem::transmute::<usize, ContextTopFn>(base + CONTEXT_TOP) };
        let (mut menu, mut axis, mut position) = (0u64, 0u32, 0u32);
        let mut tops = Vec::new();
        for slot in 0..slots {
            let mut out = 0u32;
            // SAFETY: as above, a slot the title made.
            unsafe { top(&mut out, user, slot) };
            if out == 0 {
                continue;
            }
            tops.push(out);
            if menu == 0 {
                let kind = menu_top_kind(out);
                if kind != 0 {
                    menu = (u64::from(out) << 32) | (u64::from(slot) << 8) | kind;
                }
            }
            if axis == 0 && is_mouse_axis_context(out) {
                axis = out;
            }
            if position == 0 && is_position_context(out) {
                position = out;
            }
        }
        *TICK_TOPS.lock().unwrap_or_else(|e| e.into_inner()) = tops;
        (menu, axis, position)
    });
    TICK_READ.store(true, Ordering::Relaxed);
    let frame = larp_gpu::frame::current();
    let was = TICK_MENU.swap(menu, Ordering::Relaxed);
    if (was == 0) != (menu == 0) || (was >> 32) != (menu >> 32) {
        let (hash, slot, kind) = if menu != 0 { (menu >> 32, (menu >> 8) & 0xff, menu & 0xff) } else { (was >> 32, (was >> 8) & 0xff, was & 0xff) };
        tracing::info!(
            on = menu != 0,
            context = %label(hash as u32),
            slot,
            rule = if kind == TOP_SCRIPT_MENU { "(a) script menu context (CURSOR_CONTEXTS / LIST_MENUS_FIXED)" } else { "(b) UI menu context (keymap_ui_menu_contexts.tsv)" },
            listed = CONTEXT_ON.load(Ordering::Relaxed),
            frame,
            "menu context: {} on top of a slot at the mapper's tick (0x41cb7a0 before the update): the mouse is {} in this frame",
            if menu != 0 { "a menu context is" } else { "no menu context is" },
            if menu != 0 { "let go" } else { "taken back after the 300 ms wait" }
        );
    }
    let was_axis = TICK_AXIS.swap(axis, Ordering::Relaxed);
    if was_axis != axis {
        tracing::info!(
            context = %label(if axis != 0 { axis } else { was_axis }),
            on = axis != 0,
            frame,
            "menu context: a stick minigame whose right-stick axes take the mouse is {} on top of a slot at the mapper's tick",
            if axis != 0 { "now" } else { "no longer" }
        );
    }
    TICK_POSITION.store(position, Ordering::Relaxed);
    crate::menucursor::watch_state();
}

/// Where the cursor context state comes from, for the logs.
pub(crate) fn cursor_context_source() -> &'static str {
    let tick = TICK_READ.load(Ordering::Relaxed);
    if LIST_REFUSED.load(Ordering::Relaxed) {
        if tick {
            "the slots' tops at the mapper's tick (the title's list was not as expected)"
        } else {
            "request time (the title's list was not as expected)"
        }
    } else if LIST_READ.load(Ordering::Relaxed) || tick {
        "the slots' tops at the mapper's tick and the title's list of active contexts"
    } else {
        "request time (no request followed yet)"
    }
}

fn read_u8(rva: usize) -> u8 {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return 0;
    }
    // SAFETY: an RVA inside the mapped image (checked against its size at install).
    unsafe { ((base + rva) as *const u8).read() }
}

/// The end of [`in_title_list`]'s error when `crate::memcheck` did not
/// vouch for the entries (not a layout of another build).
const UNREADABLE: &str = ": entries not readable now (memcheck)";

/// What the title's list says of `result`: `Ok(Some(mode))` in it,
/// `Ok(None)` not in it, `Err` the list is not as expected.
///
/// # Safety
/// On the mapper's thread with its lock held (inside its update).
unsafe fn in_title_list(result: u32) -> Result<Option<u32>, String> {
    let base = BASE.load(Ordering::Acquire);
    let [user, slot, ..] = result.to_le_bytes();
    let slots = read_u32(CONTEXT_SLOTS);
    if slots > 0x100 || u32::from(slot) >= slots {
        return Err(format!("slot {slot} of {slots}"));
    }
    if user != read_u8(CONTEXT_USER) {
        return Err(format!("user byte {user:#x}, the title's {:#x}", read_u8(CONTEXT_USER)));
    }
    let list = base + CONTEXT_LISTS + usize::from(slot) * CONTEXT_LIST_SIZE;
    // SAFETY: the slot's list inside the image (the range is checked at install).
    let (id, capacity, count, entries) = unsafe {
        (
            ((list + 0x54) as *const u16).read_unaligned(),
            ((list + 0x20) as *const u32).read_unaligned(),
            ((list + 0x24) as *const u32).read_unaligned(),
            ((list + 0x28) as *const usize).read_unaligned(),
        )
    };
    if id != result as u16 {
        return Err(format!("list id {id:#06x} for result {result:#010x}"));
    }
    if count > capacity || capacity > 0x1000 || (count != 0 && entries == 0) {
        return Err(format!("count {count}, capacity {capacity}, entries {entries:#x}"));
    }
    // The entries (heap): read through `crate::memcheck` (committed, readable).
    let mut buf = vec![0u8; count as usize * 0x10];
    if !buf.is_empty() && !crate::memcheck::read_bytes(entries, &mut buf) {
        return Err(format!("entries {entries:#x} ({count}){UNREADABLE}"));
    }
    for entry in buf.chunks_exact(0x10) {
        let key = u32::from_le_bytes([entry[2], entry[3], entry[4], entry[5]]);
        let mode = u32::from_le_bytes([entry[0xc], entry[0xd], entry[0xe], entry[0xf]]);
        if key == result {
            return Ok(Some(mode));
        }
    }
    Ok(None)
}

/// Reads the title's list for the cursor context requests followed; logs
/// when one is seen on and when it is gone. On the mapper's thread inside
/// its update (`crate::menumappings`), which holds the mapper's lock.
pub(crate) fn poll_cursor_contexts() {
    poll_cursor_list();
    // SAFETY: our caller's promise (the mapper's update, its lock held).
    unsafe { poll_active() };
}

/// The cursor contexts' requests in the title's list (the part of
/// [`poll_cursor_contexts`] that came first).
fn poll_cursor_list() {
    if BASE.load(Ordering::Acquire) == 0 || LIST_REFUSED.load(Ordering::Relaxed) {
        return;
    }
    let mut tracked = TRACKED.lock().unwrap_or_else(|e| e.into_inner());
    let mut on = false;
    let mut axis_on = false;
    let mut position = 0u32;
    let mut i = 0;
    while i < tracked.len() {
        let t = tracked[i];
        let kind = if is_menu_context(t.hash) { "cursor" } else { "mouse axes" };
        // SAFETY: our caller's promise (the mapper's update, its lock held).
        match unsafe { in_title_list(t.result) } {
            Ok(Some(mode)) => {
                if is_menu_context(t.hash) {
                    on = true;
                } else {
                    axis_on = true;
                    if position == 0 && is_position_context(t.hash) {
                        position = t.hash;
                    }
                }
                if !t.seen {
                    tracked[i].seen = true;
                    tracing::info!(
                        context = %label(t.hash),
                        result = format_args!("{:#010x}", t.result),
                        slot = (t.result >> 8) & 0xff,
                        mode,
                        frame = larp_gpu::frame::current(),
                        asked_at_frame = t.since_frame,
                        kind,
                        "menu context: a cursor context is in the title's list of active contexts"
                    );
                }
                i += 1;
            }
            Ok(None) => {
                tracing::info!(
                    context = %label(t.hash),
                    result = format_args!("{:#010x}", t.result),
                    seen_before = t.seen,
                    frame = larp_gpu::frame::current(),
                    asked_at_frame = t.since_frame,
                    kind,
                    "menu context: the cursor context is no longer in the title's list"
                );
                tracked.remove(i);
            }
            // `crate::memcheck` did not vouch for the entries this time: the
            // request keeps the state it had (not a layout of another build).
            Err(why) if why.ends_with(UNREADABLE) => {
                if t.seen {
                    if is_menu_context(t.hash) {
                        on = true;
                    } else {
                        axis_on = true;
                        if position == 0 && is_position_context(t.hash) {
                            position = t.hash;
                        }
                    }
                }
                i += 1;
            }
            Err(why) => {
                if !LIST_REFUSED.swap(true, Ordering::Relaxed) {
                    tracing::warn!(
                        context = %label(t.hash),
                        result = format_args!("{:#010x}", t.result),
                        why = %why,
                        "menu context: the title's list of active contexts is not as build 1.0.2.1's: \
                         menus are told by the time of the request (1 s)"
                    );
                }
                return;
            }
        }
    }
    drop(tracked);
    LIST_POSITION.store(position, Ordering::Relaxed);
    LIST_READ.store(true, Ordering::Relaxed);
    let was_axis = AXIS_CONTEXT_ON.swap(axis_on, Ordering::Relaxed);
    if was_axis != axis_on {
        tracing::info!(
            on = axis_on,
            frame = larp_gpu::frame::current(),
            gain = crate::nativekbm::minigame_mouse_gain(),
            "menu context: the title {} a stick minigame whose right-stick axes take the mouse (keymap_mouse_axes.tsv; LARP_MINIGAME_MOUSE_GAIN applies there)",
            if axis_on { "has" } else { "no longer has" }
        );
    }
    let was = CONTEXT_ON.swap(on, Ordering::Relaxed);
    if was != on {
        tracing::info!(
            on,
            frame = larp_gpu::frame::current(),
            "menu context: the title {} a context with the cursor actions",
            if on { "has" } else { "no longer has" }
        );
    }
}

// ---------------------------------------------------------------------------
// Rule R1: the contexts on now (all of them), and rule R2: where Esc goes.
// ---------------------------------------------------------------------------
//
// Measured: the menus sit in slots 16 and up (NoPlayerControl
// 19, ShopCatalogue 27, FrontendMenu 36), which the probes' 16-slot reads
// never saw, and only the requests of the cursor contexts were followed. Now
// a context is on when:
// - `top`: it is on top of one of the title's slots (`0x41cb7a0(out, user,
//   slot)` for every slot the title made, `[0x14ab78814]`, at most 0x100;
//   the function's bytes compared at install);
// - `list`: a request of it (`0x19cfa60`, any hash) is still in the title's
//   list of active contexts (the search of `0x41cb0b0`, as for the cursor);
// - `asked`: it was asked for in the last [`ASKED_FRESH_US`] (a screen that
//   asks again every frame, as the shop, between two of its requests).
// [I] Which of the three the title's own input uses is what (m1) measures:
// the line `input contexts: on now changed` says each context's sources.

/// A slot's top context (`rcx` = out, `edx` = user, `r8d` = slot).
const CONTEXT_TOP: usize = 0x041c_b7a0;
/// `0x41cb7a0..0x41cb7c0` (checked on the 1.0.2.1 exe).
const CONTEXT_TOP_CODE: [u8; 0x20] = [
    0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x44, 0x89, 0xc3, 0x41, 0x89, 0xd0, 0x48, 0x89,
    0xce, 0x8b, 0x0d, 0x5d, 0xd0, 0x9a, 0x06, 0x8a, 0x15, 0x58, 0xeb, 0x9a, 0x06, 0x41, 0x89, 0xd9,
];
type ContextTopFn = unsafe extern "C" fn(*mut u32, u32, u32);
/// The most slots read (the lists' room checked at install).
const MOST_SLOTS: u32 = 0x100;
/// A request this recent counts as on.
const ASKED_FRESH_US: u64 = 250_000;
/// A request not in the list and older than this is forgotten.
const ASKED_FORGET_US: u64 = 2_000_000;
/// The most contexts whose requests are followed at once.
const ASKED_MAX: usize = 256;
/// "on now changed" lines per ~5 s (the rest counted in the summary).
const ACTIVE_LINES_PER_WINDOW: u64 = 24;

static TOP_OK: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Copy)]
struct Asked {
    result: u32,
    at_us: u64,
}

/// The last request of each context (result != 0), by hash.
static ASKED: LazyLock<Mutex<HashMap<u32, Asked>>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// A context on now and how it was seen (bits: 1 top, 2 list, 4 asked).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct On {
    hash: u32,
    how: u8,
}

struct ActiveState {
    /// `None` until the first read.
    on: Option<Vec<On>>,
    /// The keymap generation the Esc route was worked out with.
    keymap_generation: u64,
    /// The table's Esc actions (rule R2).
    esc_actions: Vec<u32>,
    lines_window: u64,
    lines_dropped: u64,
    changes_window: u64,
    window_start_us: u64,
}

static ACTIVE: Mutex<ActiveState> = Mutex::new(ActiveState {
    on: None,
    keymap_generation: 0,
    esc_actions: Vec::new(),
    lines_window: 0,
    lines_dropped: 0,
    changes_window: 0,
    window_start_us: 0,
});
/// Rule R2's answer, for the device's thread: 0 = not known (no read yet),
/// 1 = the pause, else `context << 32 | action` of the "back".
static ESC_NOW: AtomicU64 = AtomicU64::new(0);
const ESC_PAUSE: u64 = 1;

fn note_any_request(hash: u32, out: *const u8) {
    if out.is_null() {
        return;
    }
    // SAFETY: the callers' 4-byte result slot, which the title just wrote.
    let result = unsafe { out.cast::<u32>().read_unaligned() };
    if result == 0 {
        return;
    }
    let now = now_us();
    let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
    if asked.len() >= ASKED_MAX && !asked.contains_key(&hash) {
        if let Some((&oldest, _)) = asked.iter().min_by_key(|(_, a)| a.at_us) {
            asked.remove(&oldest);
        }
    }
    asked.insert(hash, Asked { result, at_us: now });
}

fn how_text(how: u8) -> String {
    let mut parts = Vec::new();
    if how & 1 != 0 {
        parts.push("top");
    }
    if how & 2 != 0 {
        parts.push("list");
    }
    if how & 4 != 0 {
        parts.push("asked");
    }
    parts.join("+")
}

fn on_text(on: &[On]) -> String {
    if on.is_empty() {
        return "none".to_owned();
    }
    on.iter().map(|o| format!("{}[{}]", label(o.hash), how_text(o.how))).collect::<Vec<_>>().join(" ")
}

/// The contexts on now (rule R1), `None` while not read (no mapper hook).
pub(crate) fn active_contexts() -> Option<Vec<u32>> {
    let state = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    state.on.as_ref().map(|on| on.iter().map(|o| o.hash).collect())
}

/// Rule R2 now: `None` = not known (fall back to the cursor contexts),
/// `Some(None)` = Esc is the pause, `Some(Some(_))` = Esc is this "back".
pub(crate) fn esc_route_now() -> Option<Option<crate::inputrules::EscCancel>> {
    match ESC_NOW.load(Ordering::Relaxed) {
        0 => None,
        ESC_PAUSE => Some(None),
        v => Some(Some(crate::inputrules::EscCancel {
            context: (v >> 32) as u32,
            action: v as u32,
        })),
    }
}

/// `"Esc = back: INPUT_GAME_MENU_CANCEL of ShopCatalogue(0x7685ccab)"`.
pub(crate) fn esc_route_text(route: Option<Option<crate::inputrules::EscCancel>>) -> String {
    match route {
        None => "not known (the cursor contexts decide)".to_owned(),
        Some(None) => "the pause (no context on has an Esc 'back' of its own)".to_owned(),
        Some(Some(r)) => format!(
            "back: {} of {}",
            crate::inputnames::action_by_hash(r.action).map_or_else(|| format!("{:#010x}", r.action), str::to_owned),
            label(r.context)
        ),
    }
}

/// Reads the contexts on, works out Esc's route, logs the changes.
///
/// # Safety
/// On the mapper's thread with its lock held (inside its update).
unsafe fn poll_active() {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return;
    }
    let now = now_us();
    let mut on: Vec<On> = Vec::new();
    fn add(hash: u32, how: u8, on: &mut Vec<On>) {
        if hash == 0 {
            return;
        }
        match on.iter_mut().find(|o| o.hash == hash) {
            Some(o) => o.how |= how,
            None => on.push(On { hash, how }),
        }
    }
    if TOP_OK.load(Ordering::Relaxed) {
        let slots = read_u32(CONTEXT_SLOTS).min(MOST_SLOTS);
        let user = u32::from(read_u8(CONTEXT_USER));
        // SAFETY: the title's function (bytes compared at install), its lock held.
        let top = unsafe { std::mem::transmute::<usize, ContextTopFn>(base + CONTEXT_TOP) };
        for slot in 0..slots {
            let mut out = 0u32;
            // SAFETY: as above, a slot the title made.
            unsafe { top(&mut out, user, slot) };
            add(out, 1, &mut on);
        }
    }
    {
        let mut asked = ASKED.lock().unwrap_or_else(|e| e.into_inner());
        let refused = LIST_REFUSED.load(Ordering::Relaxed);
        asked.retain(|&hash, a| {
            let listed = !refused
                // SAFETY: our caller's promise (the mapper's update, its lock held).
                && matches!(unsafe { in_title_list(a.result) }, Ok(Some(_)));
            let fresh = now.saturating_sub(a.at_us) <= ASKED_FRESH_US;
            if listed {
                add(hash, 2, &mut on);
            }
            if fresh {
                add(hash, 4, &mut on);
            }
            listed || now.saturating_sub(a.at_us) <= ASKED_FORGET_US
        });
    }
    let mut state = ACTIVE.lock().unwrap_or_else(|e| e.into_inner());
    if now.saturating_sub(state.window_start_us) >= SUMMARY_EVERY_US {
        if state.window_start_us != 0 && (state.changes_window != 0 || state.lines_dropped != 0) {
            tracing::info!(
                changes = state.changes_window,
                lines_dropped = state.lines_dropped,
                on = %state.on.as_deref().map_or_else(|| "not read".to_owned(), on_text),
                esc = %esc_route_text(esc_route_now()),
                frame = larp_gpu::frame::current(),
                "input contexts: the last ~5 s"
            );
        }
        state.window_start_us = now;
        state.lines_window = 0;
        state.lines_dropped = 0;
        state.changes_window = 0;
    }
    let generation = crate::keymap::generation();
    let changed = state.on.as_deref() != Some(&on[..]);
    let hashes_changed = state.on.as_ref().is_none_or(|old| {
        old.len() != on.len() || old.iter().zip(&on).any(|(a, b)| a.hash != b.hash)
    });
    if changed {
        state.changes_window += 1;
        if state.lines_window < ACTIVE_LINES_PER_WINDOW {
            state.lines_window += 1;
            tracing::info!(
                on = %on_text(&on),
                frame = larp_gpu::frame::current(),
                "input contexts: on now changed (top = a slot's top, list = a request still in the title's list, asked = asked for in the last 250 ms)"
            );
        } else {
            state.lines_dropped += 1;
        }
    }
    if !hashes_changed && generation == state.keymap_generation && ESC_NOW.load(Ordering::Relaxed) != 0 {
        state.on = Some(on);
        return;
    }
    if generation != state.keymap_generation {
        state.keymap_generation = generation;
        state.esc_actions = crate::keymap::esc_cancel_actions();
    }
    let hashes: Vec<u32> = on.iter().map(|o| o.hash).collect();
    let esc = crate::inputrules::esc_route(&hashes, |a| state.esc_actions.contains(&a));
    let value = esc.map_or(ESC_PAUSE, |r| (u64::from(r.context) << 32) | u64::from(r.action));
    let before = ESC_NOW.swap(value, Ordering::Relaxed);
    if before != value {
        let why = esc.and_then(|r| on.iter().find(|o| o.hash == r.context)).map_or_else(String::new, |o| how_text(o.how));
        tracing::info!(
            route = %esc_route_text(esc_route_now()),
            seen_as = %why,
            sent_as = if esc.is_some() { "KEY_ESCAPE" } else { "KEY_ESC_GAME(0xe8)" },
            on = %on_text(&on),
            esc_actions = state.esc_actions.len(),
            frame = larp_gpu::frame::current(),
            "esc route: changed (rule R2: a context on with an Esc 'back' of its own, else the pause)"
        );
    }
    state.on = Some(on);
}

/// Keeps a cursor context request's result for [`poll_cursor_contexts`].
fn track_request(hash: u32, out: *const u8) {
    if out.is_null() {
        return;
    }
    // SAFETY: the callers' 4-byte result slot, which the title just wrote.
    let result = unsafe { out.cast::<u32>().read_unaligned() };
    if result == 0 {
        return;
    }
    let mut tracked = TRACKED.lock().unwrap_or_else(|e| e.into_inner());
    if tracked.iter().any(|t| t.result == result) {
        return;
    }
    if tracked.len() >= TRACKED_MAX {
        tracked.remove(0);
    }
    tracked.push(Tracked {
        hash,
        result,
        since_frame: larp_gpu::frame::current(),
        seen: false,
    });
}

fn note_cursor_context(hash: u32) {
    if is_menu_context(hash) {
        LAST_CURSOR_CONTEXT_US.store(now_us().max(1), Ordering::Relaxed);
        if !LOGGED_CURSOR_CONTEXT.swap(true, Ordering::Relaxed) {
            tracing::info!(
                context = %label(hash),
                frame = larp_gpu::frame::current(),
                "context probe: first request of a context with the cursor actions (19cfa60)"
            );
        }
    }
}

/// Hash -> name (`None`: in the contexts file without a resolved name).
static CONTEXTS: LazyLock<HashMap<u32, Option<&'static str>>> = LazyLock::new(|| {
    let mut map: HashMap<u32, Option<&'static str>> =
        CONTEXT_HASHES.iter().map(|&h| (h, None)).collect();
    for name in CONTEXT_NAMES {
        map.insert(joaat(name), Some(name));
    }
    map
});

/// The image, once a hook is in (0: none).
static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_REQUEST: AtomicUsize = AtomicUsize::new(0);
static ORIGINAL_SWITCH: AtomicUsize = AtomicUsize::new(0);
static NEXT_SUMMARY_US: AtomicU64 = AtomicU64::new(0);
static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| Mutex::new(State::default()));

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Hooked {
    Request = 0,
    Switch = 1,
}

#[derive(Default)]
struct Counts {
    total: u64,
    window: u64,
}

#[derive(Default)]
struct State {
    counts: HashMap<(Hooked, u32), Counts>,
    /// Each function's hash on its previous call.
    last: [Option<u32>; 2],
    changes_logged: u64,
    changes_not_logged: u64,
}

/// A call that gets a line: its number for this (function, hash), and the
/// function's previous hash when it differs (`Some(None)`: the first call).
#[derive(Clone, Copy)]
struct Why {
    call: u64,
    changed_from: Option<Option<u32>>,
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

/// A dword of the title's data (inside the image: checked at install).
fn read_u32(rva: usize) -> u32 {
    let base = BASE.load(Ordering::Acquire);
    if base == 0 {
        return 0;
    }
    // SAFETY: an RVA inside the mapped image (checked against its size at install).
    unsafe { ((base + rva) as *const u32).read_unaligned() }
}

/// The context's name, `?` when the contexts file has the hash without a
/// name, `-` when the hash is not in it.
fn name_of(hash: u32) -> &'static str {
    match CONTEXTS.get(&hash) {
        Some(Some(name)) => name,
        Some(None) => "?",
        None => "-",
    }
}

fn label(hash: u32) -> String {
    format!("{}({hash:#010x})", name_of(hash))
}

/// `Name(0x...)` of a context hash (`?` without a name, `-` not a context),
/// for the other modules' log lines.
pub(crate) fn context_label(hash: u32) -> String {
    label(hash)
}

/// Counts a call; says whether it gets a line.
fn note(which: Hooked, hash: u32) -> Option<Why> {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let pairs = state.counts.len();
    let known = state.counts.contains_key(&(which, hash));
    let counts = state.counts.entry((which, hash)).or_default();
    counts.total += 1;
    counts.window += 1;
    let call = counts.total;
    let previous = std::mem::replace(&mut state.last[which as usize], Some(hash));
    let changed_from = (previous != Some(hash)).then_some(previous);
    if call <= FIRST_LINES && (known || pairs < MAX_PAIRS_LOGGED) {
        return Some(Why { call, changed_from });
    }
    if changed_from.is_some() {
        if state.changes_logged < CHANGE_LINES_PER_WINDOW {
            state.changes_logged += 1;
            return Some(Why { call, changed_from });
        }
        state.changes_not_logged += 1;
    }
    None
}

fn why_text(why: Why) -> String {
    match why.changed_from {
        None => format!("call {}", why.call),
        Some(None) => format!("call {}, first call of this function", why.call),
        Some(Some(from)) => format!("call {}, changed from {}", why.call, label(from)),
    }
}

fn hex_or_null<T: std::fmt::LowerHex>(value: Option<T>) -> String {
    value.map_or_else(|| "null".to_owned(), |v| format!("{v:#x}"))
}

fn maybe_summary() {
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
    let (request, request_calls, switch, switch_calls, not_logged) = {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let mut per: [Vec<(u32, u64)>; 2] = [Vec::new(), Vec::new()];
        for (&(which, hash), counts) in state.counts.iter_mut() {
            if counts.window != 0 {
                per[which as usize].push((hash, counts.window));
                counts.window = 0;
            }
        }
        let not_logged = std::mem::take(&mut state.changes_not_logged);
        state.changes_logged = 0;
        let [mut request, mut switch] = per;
        let request_calls = request.iter().map(|&(_, c)| c).sum::<u64>();
        let switch_calls = switch.iter().map(|&(_, c)| c).sum::<u64>();
        (
            listing(&mut request),
            request_calls,
            listing(&mut switch),
            switch_calls,
            not_logged,
        )
    };
    let current = read_u32(SWITCH_CURRENT);
    tracing::info!(
        frame = larp_gpu::frame::current(),
        request_calls,
        request = %request,
        switch_calls,
        switch = %switch,
        switch_current = %label(current),
        switch_current_edx = format_args!("{:#x}", read_u32(SWITCH_CURRENT_ARG)),
        change_lines_dropped = not_logged,
        "context probe: calls in the last ~5 s (19cfa60 = request, 1baf210 = switch)"
    );
}

/// `name(hash)=count ...`, most called first.
fn listing(counts: &mut [(u32, u64)]) -> String {
    if counts.is_empty() {
        return "none".to_owned();
    }
    counts.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut text = String::new();
    for &(hash, count) in counts.iter().take(SUMMARY_TOP) {
        if !text.is_empty() {
            text.push(' ');
        }
        let _ = write!(text, "{}={count}", label(hash));
    }
    if counts.len() > SUMMARY_TOP {
        let _ = write!(text, " +{} more", counts.len() - SUMMARY_TOP);
    }
    text
}

// ---------------------------------------------------------------------------
// The detours.
// ---------------------------------------------------------------------------

type RequestFn = unsafe extern "C" fn(*mut u8, u32, u32, u32, *const u8) -> u64;
type SwitchFn = unsafe extern "C" fn(u32, u32, u32, u32, u64) -> u64;

/// In place of `REQUEST`: the title's function, logged.
unsafe extern "C" fn probe_request(
    out: *mut u8,
    arg2: u32,
    hash: u32,
    arg4: u32,
    arg5: *const u8,
) -> u64 {
    // SAFETY: the title's function reads these two bytes itself (`mov al, [r12]`, `[r12 + 1]`).
    let arg5_bytes = (!arg5.is_null()).then(|| unsafe { [arg5.read(), arg5.add(1).read()] });
    let original = ORIGINAL_REQUEST.load(Ordering::Acquire);
    // SAFETY: the detour stored the copy before the hook could be reached;
    // the arguments are the title's own.
    let ret =
        unsafe { std::mem::transmute::<usize, RequestFn>(original)(out, arg2, hash, arg4, arg5) };
    note_cursor_context(hash);
    if is_menu_context(hash) || is_mouse_axis_context(hash) {
        track_request(hash, out);
    }
    note_any_request(hash, out);
    if !*PROBE_ON {
        return ret;
    }
    if let Some(why) = note(Hooked::Request, hash) {
        // SAFETY: the callers' 4-byte result slot (read back by them).
        let out_after = (!out.is_null()).then(|| unsafe { out.cast::<u32>().read_unaligned() });
        tracing::info!(
            hash = format_args!("{hash:#010x}"),
            name = name_of(hash),
            why = %why_text(why),
            frame = larp_gpu::frame::current(),
            out = format_args!("{:#x}", out as usize),
            out_after = %hex_or_null(out_after),
            arg2 = format_args!("{arg2:#x}"),
            arg4 = format_args!("{arg4:#x}"),
            arg5 = format_args!("{:#x}", arg5 as usize),
            arg5_bytes = %hex_or_null(arg5_bytes.map(u16::from_le_bytes)),
            ret = format_args!("{ret:#x}"),
            "context probe: 19cfa60 (request) call"
        );
    }
    maybe_summary();
    ret
}

/// In place of `SWITCH`: the title's function, logged.
unsafe extern "C" fn probe_switch(hash: u32, arg2: u32, arg3: u32, arg4: u32, arg5: u64) -> u64 {
    let before = read_u32(SWITCH_CURRENT);
    let original = ORIGINAL_SWITCH.load(Ordering::Acquire);
    // SAFETY: as in `probe_request`.
    let ret =
        unsafe { std::mem::transmute::<usize, SwitchFn>(original)(hash, arg2, arg3, arg4, arg5) };
    if let Some(why) = note(Hooked::Switch, hash) {
        tracing::info!(
            hash = format_args!("{hash:#010x}"),
            name = name_of(hash),
            why = %why_text(why),
            frame = larp_gpu::frame::current(),
            arg2 = format_args!("{arg2:#x}"),
            arg3 = format_args!("{arg3:#x}"),
            arg4 = format_args!("{arg4:#x}"),
            arg5 = format_args!("{arg5:#x}"),
            ret = format_args!("{ret:#x}"),
            current_before = %label(before),
            current_after = %label(read_u32(SWITCH_CURRENT)),
            current_edx_after = format_args!("{:#x}", read_u32(SWITCH_CURRENT_ARG)),
            "context probe: 1baf210 (switch) call"
        );
    }
    maybe_summary();
    ret
}

// ---------------------------------------------------------------------------
// Install.
// ---------------------------------------------------------------------------

/// Places the log-only detours when `LARP_CONTEXT_PROBE=1` and the code is
/// build 1.0.2.1's.
///
/// # Safety
/// `base` is the mapped title image and no title thread runs yet. Each
/// function's bytes are compared with build 1.0.2.1's first, so another
/// build gets no hook.
pub unsafe fn install(base: usize) {
    let track = crate::menumappings::requested();
    if !*PROBE_ON && !track {
        return;
    }
    if SWITCH_CURRENT_ARG + 4 > image_size(base) {
        tracing::warn!("context probe: the image is too small for build 1.0.2.1: no hook");
        return;
    }
    // The title's own "is this request still on" (`0x41cb0b0`, `0x41cb140`)
    // reads the lists where `poll_cursor_contexts` does; its bytes say so.
    let lists_end = CONTEXT_LISTS + 0x100 * CONTEXT_LIST_SIZE;
    if lists_end > image_size(base)
        || CONTEXT_USER + 1 > image_size(base)
        || !bytes_match(base, STILL_ON, &STILL_ON_CODE)
        || !bytes_match(base, STILL_ON_SEARCH, &STILL_ON_SEARCH_CODE)
    {
        LIST_REFUSED.store(true, Ordering::Relaxed);
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + STILL_ON),
            "menu context: the title's list of active contexts is not build 1.0.2.1's: menus are told by the time of the request (1 s)"
        );
    }
    if (CONTEXT_SLOTS + 4) <= image_size(base) && bytes_match(base, CONTEXT_TOP, &CONTEXT_TOP_CODE) {
        TOP_OK.store(true, Ordering::Relaxed);
    } else {
        tracing::warn!(
            at = format_args!("{:#x}", PREFERRED + CONTEXT_TOP),
            "input contexts: 0x41cb7a0 is not build 1.0.2.1's: the slots' tops are not read (requests only)"
        );
    }
    BASE.store(base, Ordering::Release);
    let hooks: [(&str, usize, &[u8], &[u8], usize, &AtomicUsize); 2] = [
        (
            "19cfa60 (request)",
            REQUEST,
            &REQUEST_CODE,
            &REQUEST_PROLOGUE,
            probe_request as *const () as usize,
            &ORIGINAL_REQUEST,
        ),
        (
            "1baf210 (switch)",
            SWITCH,
            &SWITCH_CODE,
            &SWITCH_PROLOGUE,
            probe_switch as *const () as usize,
            &ORIGINAL_SWITCH,
        ),
    ];
    for (what, rva, code, prologue, hook, original) in hooks {
        // Without the probe only the request is needed (cursor contexts).
        if !*PROBE_ON && rva != REQUEST {
            continue;
        }
        if !bytes_match(base, rva, code) {
            tracing::warn!(
                at = format_args!("{:#x}", PREFERRED + rva),
                function = what,
                "context probe: not build 1.0.2.1's code: no hook"
            );
            continue;
        }
        // SAFETY: the caller's promise; the prologue is whole instructions
        // without branches or RIP-relative operands, and no branch of the
        // function lands inside it.
        match unsafe { larp_loader::detour(base + rva, prologue, &[], hook, original) } {
            Ok(()) => tracing::info!(
                at = format_args!("{:#x}", PREFERRED + rva),
                function = what,
                contexts = CONTEXTS.len(),
                named = CONTEXT_NAMES.len(),
                logging = *PROBE_ON,
                cursor_contexts = track,
                "context probe: hook placed (the title's value is returned unchanged)"
            ),
            Err(e) => tracing::warn!(function = what, error = %e, "context probe: hook not placed"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cursor list is the data's: the contexts that read the cursor.
    #[test]
    fn cursor_contexts_are_the_datas() {
        for h in CURSOR_CONTEXTS {
            assert!(crate::inputrules::reads_cursor(h), "{h:#010x}");
        }
        let n = CONTEXT_HASHES
            .iter()
            .copied()
            .chain(CONTEXT_NAMES.iter().map(|n| joaat(n)))
            .filter(|&h| crate::inputrules::reads_cursor(h))
            .count();
        assert_eq!(n, CURSOR_CONTEXTS.len());
    }

    /// The fixed list menus are menus by the data too (rule R3).
    #[test]
    fn fixed_list_menus_are_menus_by_the_data() {
        for h in LIST_MENUS_FIXED {
            assert!(crate::inputrules::menu_cursor_data(h).is_some(), "{h:#010x}");
        }
    }
}
