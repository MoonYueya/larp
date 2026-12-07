//! The keyboard (and mouse buttons) by ACTION in the title's own input
//! mapper, as on the PC reference
//! (build 1.0.2.1). Off by default: `LARP_NATIVE_KEYMAP=1`, with the engine's
//! keyboard+mouse device attached to the mapper (`LARP_NATIVE_KBM=1`,
//! `crate::nativekbm`).
//!
//! - The default table is data: `keymap_default.tsv` (made from the title's control data and the
//!   PC reference QWERTY layout (standard Rockstar PC conventions)): per binding a group (the context it shows under),
//!   an id (`INPUT_JUMP`; `INPUT_MOVE_UD:UP` = the key pushes the stick up;
//!   `0x1234ABCD` = an action of the title without a name), two keys
//!   (`KEY_*`/`MOUSE_*`, the engine's names), where it came from (`title` our
//!   choice, `pcref`, `stick`, `papel` = the key of the named actions on the
//!   same pad button in the same group, `-` none), the pad source and the
//!   contexts the action is on in.
//! - The user's file (`keymappings.xml`, `LARP_KEYMAP_FILE`) holds only the
//!   bindings that differ, in the PC reference's `KeyMappings` layout (`<CustomMappings>
//!   <Actions><Item key="INPUT_SPRINT"><Item><Item>KEY_RSHIFT</Item></Item>
//!   <Item /></Item></Actions></CustomMappings>`: per action, two slots).
//! - Each binding slot is a named source of ours (`larp_kn_<id>_<slot>` ->
//!   `{key, INVALID_SOURCE}`) compiled as a source (`larp_ks_<id>_<slot>`),
//!   and a mapping `{action, sequence, source}` in our set `larp_keys`, put
//!   in after each compile of the title's control data by
//!   `crate::menumappings` (the mechanism of the `INPUT_CURSOR_*`). The
//!   sequence is the one(s) the title's own pad mapping of the action uses
//!   (hold, double press...). A stick direction gets the flags that make the
//!   key give what the stick gives that way with the pad mapping active now
//!   (the title's invert/southpaw sets; the engine's sticks are +1 right and
//!   down: `FRONTEND_NAV_DOWN` is the positive half of `PAD_LY`).
//! - The context is not written anywhere: the engine only lets an action be
//!   on where its context allows it (`E` can be `INPUT_INTERACT_LOCKON_ROB`
//!   locked on a person and the horn in a car). One exception, asked by the
//!   user: Esc. In menus it goes back one screen (`INPUT_FRONTEND_CANCEL`,
//!   `INPUT_GAME_MENU_CANCEL`), in the game it opens the pause
//!   (`INPUT_FRONTEND_PAUSE`, which the pause menu also takes as "close
//!   all"). So the pause bindings of `KEY_ESCAPE` get the unused key 0xE8,
//!   and `crate::nativekbm` sends Esc as 0xE8 while no menu context (with the
//!   cursor actions, `crate::contextprobe`) is on.
//! - A slot without a key (or a mouse key without the device's mouse,
//!   `LARP_NATIVE_KBM_MOUSE=1`) gets no mapping (a binding on
//!   `INVALID_SOURCE` is never updated and kept a stale "live" state); a
//!   rebind needs no layout switch, only a compile (`apply`).
//!
//! N5: once the keys reach the title's mapper (the device attached, our
//! mappings in), the virtual pad stops pressing anything for the keyboard
//! (`gameinput::mouse::mnk_pad`); it stays for the player's identity and the
//! physical pad. `LARP_LEGACY_PAD_KEYS=1` keeps the old binds (emergency).
//!
//! Public API for the remapping screen (K4): [`bindings`], [`bindable_keys`],
//! [`set_key`], [`reset`], [`reset_all`], [`conflicts`], [`save`], [`apply`].

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex};

use crate::contextprobe::joaat;
use crate::inputnames;

const DEFAULT_TSV: &str = include_str!("keymap_default.tsv");

pub(crate) const KEY_ESCAPE: u32 = 0x1b;
/// The key Esc is sent as outside the menus (VK 0xE8 is unassigned).
pub(crate) const KEY_ESC_GAME: u32 = 0xe8;
const INVALID_SOURCE: u32 = 0xf000;
const SEQ_DIRECT: u32 = 0x96d0_4da8;
const MOUSE_FIRST: u32 = 0x1000;
const MOUSE_END: u32 = 0x100a;
/// The pause actions: Esc there is "only outside the menus".
const PAUSE_ACTIONS: [u32; 2] = [joaat("INPUT_FRONTEND_PAUSE"), joaat("INPUT_FRONTEND_PAUSE_ALTERNATE")];

/// Which way a binding moves its action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Dir {
    /// A button (the key's value, 0 or 1).
    Button,
    Up,
    Down,
    Left,
    Right,
}

impl Dir {
    /// The stick's value that way: the engine's sticks are +1 right and down.
    fn stick_value(self) -> i32 {
        match self {
            Dir::Right | Dir::Down => 1,
            Dir::Left | Dir::Up => -1,
            Dir::Button => 1,
        }
    }
}

/// One binding: an action (or a direction of an axis action) and two keys.
#[derive(Clone, Debug)]
pub struct Binding {
    /// The group it shows under (the context: `OnFoot`, `FrontendMenu`...).
    pub group: String,
    /// `INPUT_JUMP`, `INPUT_MOVE_UD:UP`, `0x1234ABCD`.
    pub id: String,
    /// `INPUT_JUMP` or `0x1234ABCD` (no name).
    pub action: String,
    /// The joaat of the lower-case name: what the control data holds.
    pub action_hash: u32,
    pub dir: Dir,
    /// The stick (`PAD_LX`...) of a direction, 0 for a button.
    pub axis: u32,
    /// Its flags in the default table (used while the title's are not known).
    pub default_flags: u8,
    /// The pad source in the title's data (`PAD_RDOWN`, `PAD_LY/2`).
    pub pad: String,
    /// Where the action is on (the groups of the table).
    pub contexts: Vec<String>,
    /// `title`, `classic`, `pcref`, `stick`, `papel`, `-`.
    pub origin: String,
    pub note: String,
    /// The key follows the PC reference (two such bindings on one key is what the PC reference does).
    pub pcref_like: bool,
    /// The title's contexts that have the action as their own (hash): two
    /// bindings are on together only if they share one.
    pub own_contexts: Vec<u32>,
    /// The pad sources of the action in the reference sets (hash of the
    /// mapping's source): "same pad button" only between bindings that
    /// share one of them.
    pub sources: Vec<u32>,
    /// The pad's digital buttons of all the action's sources, no axes
    /// (`botoes`, 14th column, optional): two bindings sharing one are the
    /// same pad button (the LB fires `TAB_LEFT` and `TAB_LEFT_ALT`).
    pub buttons: Vec<String>,
    /// The text the title drew with the action in a prompt (12th column): the display name of an action
    /// without an `INPUT_*` name; empty if none.
    pub prompt_name: String,
    /// The display label of an action without a name and without a prompt text
    /// (13th column).
    /// Display order: `prompt_name`, the `INPUT_*` name, then this.
    pub label: String,
    /// The table's keys and the keys in use (after the user's file).
    pub defaults: [Option<u32>; 2],
    pub keys: [Option<u32>; 2],
}

impl Binding {
    fn differs(&self) -> bool {
        self.keys != self.defaults
    }
}

/// A key on two bindings that are on together.
#[derive(Clone, Debug)]
pub struct Conflict {
    pub key: String,
    pub first: String,
    pub second: String,
    pub group: String,
}

struct Table {
    bindings: Vec<Binding>,
    by_id: HashMap<String, usize>,
    /// The bindings whose mappings went into the resolver (only grows).
    mapped: Vec<bool>,
    path: Option<PathBuf>,
}

/// `LARP_NATIVE_KEYMAP=1` with `LARP_NATIVE_KBM=1` (the keys reach the
/// mapper by the engine's keyboard device; `crate::input_gates` warns).
static ON: LazyLock<bool> = LazyLock::new(|| crate::input_gates::gates().keymap);
static LEGACY: LazyLock<bool> =
    LazyLock::new(|| std::env::var("LARP_LEGACY_PAD_KEYS").is_ok_and(|v| v.trim() == "1"));
static TABLE: LazyLock<Mutex<Table>> = LazyLock::new(|| Mutex::new(load()));
/// Our mappings went into a resolver at least once.
static INJECTED: AtomicBool = AtomicBool::new(false);
/// A compile is asked for (`apply`), done in the mapper's update.
static RECOMPILE: AtomicBool = AtomicBool::new(false);
static PAD_KEYS_OFF_LOGGED: AtomicBool = AtomicBool::new(false);

/// `LARP_NATIVE_KEYMAP=1` (with `LARP_NATIVE_KBM=1`).
pub fn requested() -> bool {
    *ON
}

/// `LARP_LEGACY_PAD_KEYS=1`: the virtual pad keeps its keyboard binds.
pub fn legacy_pad_keys() -> bool {
    *LEGACY
}

/// The keys go to the title's mapper by action now (device attached, our
/// mappings in).
pub(crate) fn live() -> bool {
    *ON && INJECTED.load(Ordering::Relaxed) && crate::nativekbm::keyboard_attached()
}

/// N5: the virtual pad presses nothing for the keyboard (logged once when
/// it starts).
pub(crate) fn pad_keys_off() -> bool {
    let off = crate::input_gates::pad_keys_off(
        *ON,
        INJECTED.load(Ordering::Relaxed),
        crate::nativekbm::keyboard_attached(),
        *LEGACY,
    );
    if off && !PAD_KEYS_OFF_LOGGED.swap(true, Ordering::Relaxed) {
        tracing::info!(
            frame = larp_gpu::frame::current(),
            mouse_buttons_native = crate::nativekbm::delivers_mouse(),
            "keymap: the virtual pad's keyboard binds are off from now on: every key reaches the title's mapper by action only (LARP_LEGACY_PAD_KEYS=1 brings the old binds back)"
        );
    }
    off
}

pub(crate) fn note_injected() {
    INJECTED.store(true, Ordering::Relaxed);
}

/// Taken by `crate::menumappings` in the mapper's update.
pub(crate) fn take_recompile() -> bool {
    RECOMPILE.swap(false, Ordering::AcqRel)
}

fn table() -> std::sync::MutexGuard<'static, Table> {
    TABLE.lock().unwrap_or_else(|e| e.into_inner())
}

// ---------------------------------------------------------------------------
// Names.
// ---------------------------------------------------------------------------

/// The key's name for files and logs (`KEY_SPACE`, `MOUSE_LEFT`).
pub fn key_name(param: u32) -> String {
    if param == KEY_ESC_GAME {
        return "KEY_ESC_GAME(0xe8)".to_owned();
    }
    inputnames::first_name(param).map_or_else(|| format!("{param:#x}"), str::to_owned)
}

/// A key from a name: `KEY_SPACE`, `SPACE`, `Space`, `MOUSE_LEFT`, `W`.
pub fn parse_key(name: &str) -> Option<u32> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    let p = inputnames::param_by_name(n).or_else(|| inputnames::param_by_name(&format!("KEY_{n}")))?;
    (p < 0x100 || (MOUSE_FIRST..MOUSE_END).contains(&p)).then_some(p)
}

/// The keys a binding can take (the remapping screen's list).
pub fn bindable_keys() -> Vec<(u32, String)> {
    let mut out: Vec<(u32, String)> = (0u32..0x100)
        .chain(MOUSE_FIRST..MOUSE_END)
        .filter(|&p| p != KEY_ESC_GAME)
        .filter_map(|p| inputnames::first_name(p).map(|n| (p, n.to_owned())))
        .collect();
    out.dedup_by_key(|(p, _)| *p);
    out
}

// ---------------------------------------------------------------------------
// The default table and the user's file.
// ---------------------------------------------------------------------------

fn parse_default(text: &str) -> (Vec<Binding>, Vec<String>) {
    let mut out = Vec::new();
    let mut bad = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 8 {
            bad.push(format!("line {}: {} columns", n + 1, f.len()));
            continue;
        }
        let id = f[1].trim();
        let (action, dir) = match id.split_once(':') {
            Some((a, "UP")) => (a, Dir::Up),
            Some((a, "DOWN")) => (a, Dir::Down),
            Some((a, "LEFT")) => (a, Dir::Left),
            Some((a, "RIGHT")) => (a, Dir::Right),
            Some(_) => {
                bad.push(format!("line {}: id {id}", n + 1));
                continue;
            }
            None => (id, Dir::Button),
        };
        let action_hash = match action.strip_prefix("0x") {
            Some(hex) => match u32::from_str_radix(hex, 16) {
                Ok(h) => h,
                Err(_) => {
                    bad.push(format!("line {}: hash {action}", n + 1));
                    continue;
                }
            },
            None => joaat(action),
        };
        let pad = f[5].trim().to_owned();
        let (axis, default_flags) = match pad.split_once('/') {
            Some((a, fl)) => (inputnames::param_by_name(a).unwrap_or(0), fl.parse::<u8>().unwrap_or(2)),
            None => (0, 0),
        };
        if dir != Dir::Button && !(0x3010..=0x3013).contains(&axis) {
            bad.push(format!("line {}: {id} has no stick ({pad})", n + 1));
            continue;
        }
        let mut key = |s: &str| -> Option<u32> {
            let s = s.trim();
            if s.is_empty() {
                return None;
            }
            let k = parse_key(s);
            if k.is_none() {
                bad.push(format!("line {}: key {s}", n + 1));
            }
            k
        };
        let defaults = [key(f[2]), key(f[3])];
        out.push(Binding {
            group: f[0].trim().to_owned(),
            id: id.to_owned(),
            action: action.to_owned(),
            action_hash,
            dir,
            axis: if dir == Dir::Button { 0 } else { axis },
            default_flags,
            pad,
            contexts: f[6].split(',').filter(|s| !s.is_empty()).map(str::to_owned).collect(),
            origin: f[4].trim().to_owned(),
            note: f[7].trim().to_owned(),
            pcref_like: f.get(8).is_some_and(|v| v.trim() == "1"),
            own_contexts: f
                .get(9)
                .map(|v| v.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()).collect())
                .unwrap_or_default(),
            prompt_name: f.get(11).map(|v| v.trim().to_owned()).unwrap_or_default(),
            label: f.get(12).map(|v| v.trim().to_owned()).unwrap_or_default(),
            sources: f
                .get(10)
                .map(|v| v.split(',').filter_map(|h| u32::from_str_radix(h.trim(), 16).ok()).collect())
                .unwrap_or_default(),
            buttons: f
                .get(13)
                .map(|v| v.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect())
                .unwrap_or_default(),
            defaults,
            keys: defaults,
        });
    }
    (out, bad)
}

/// Where the user's file is: `LARP_KEYMAP_FILE`, else `keymappings.xml` in
/// the larp folder (the one above `bin\`, where `controls.ini` goes).
fn user_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("LARP_KEYMAP_FILE") {
        let p = p.trim();
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    let exe = std::env::current_exe().ok()?;
    let root = exe.parent()?.parent()?;
    Some(root.join("keymappings.xml"))
}

/// The `<Item key="...">` entries of a `CustomMappings` file: id -> two slots.
fn parse_user(text: &str) -> Result<Vec<(String, [Option<String>; 2])>, String> {
    /// The tags and texts of the file (no entities, no comments: what the PC reference writes).
    #[derive(Debug, PartialEq)]
    enum Tok {
        Open(String, Option<String>),
        Empty(String),
        Close(String),
        Text(String),
    }
    let mut toks = Vec::new();
    let mut rest = text;
    while let Some(lt) = rest.find('<') {
        let txt = rest[..lt].trim();
        if !txt.is_empty() {
            toks.push(Tok::Text(txt.to_owned()));
        }
        let gt = rest[lt..].find('>').ok_or("unterminated tag")? + lt;
        let tag = rest[lt + 1..gt].trim();
        rest = &rest[gt + 1..];
        if tag.starts_with('?') || tag.starts_with('!') {
            continue;
        }
        if let Some(name) = tag.strip_prefix('/') {
            toks.push(Tok::Close(name.trim().to_owned()));
            continue;
        }
        let (body, empty) = match tag.strip_suffix('/') {
            Some(b) => (b.trim(), true),
            None => (tag, false),
        };
        let name = body.split_whitespace().next().unwrap_or("").to_owned();
        let key = body
            .find("key=\"")
            .and_then(|at| body[at + 5..].split('"').next())
            .map(str::to_owned);
        toks.push(if empty { Tok::Empty(name) } else { Tok::Open(name, key) });
    }
    let start = toks
        .iter()
        .position(|t| matches!(t, Tok::Open(n, _) | Tok::Empty(n) if n == "Actions"))
        .ok_or("no <Actions>")?;
    if matches!(toks[start], Tok::Empty(_)) {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    let mut i = start + 1;
    let item = |t: Option<&Tok>| matches!(t, Some(Tok::Open(n, None)) if n == "Item");
    let close = |t: Option<&Tok>| matches!(t, Some(Tok::Close(n)) if n == "Item");
    while let Some(tok) = toks.get(i) {
        let id = match tok {
            Tok::Close(n) if n == "Actions" => break,
            Tok::Open(n, Some(key)) if n == "Item" => key.clone(),
            other => return Err(format!("unexpected {other:?} in <Actions>")),
        };
        i += 1;
        let mut slots: [Option<String>; 2] = [None, None];
        for slot in &mut slots {
            match toks.get(i) {
                Some(Tok::Empty(n)) if n == "Item" => i += 1,
                t if item(t) => {
                    i += 1;
                    // `<Item>KEY</Item>` entries; the first is the key (more = a chord).
                    while item(toks.get(i)) {
                        if let (Some(Tok::Text(k)), true) = (toks.get(i + 1), close(toks.get(i + 2))) {
                            if slot.is_none() {
                                *slot = Some(k.clone());
                            }
                            i += 3;
                        } else {
                            return Err(format!("{id}: a key is not <Item>KEY</Item>"));
                        }
                    }
                    if !close(toks.get(i)) {
                        return Err(format!("{id}: slot not closed"));
                    }
                    i += 1;
                }
                other => return Err(format!("{id}: slot is {other:?}")),
            }
        }
        if !close(toks.get(i)) {
            return Err(format!("{id}: not two slots"));
        }
        i += 1;
        out.push((id, slots));
    }
    Ok(out)
}

fn render_user(bindings: &[Binding]) -> String {
    let mut s = String::from("<?xml version=\"1.0\" encoding=\"UTF-8\"?>\r\n\r\n<CustomMappings>\r\n");
    let diffs: Vec<&Binding> = bindings.iter().filter(|b| b.differs()).collect();
    if diffs.is_empty() {
        s.push_str("  <Actions />\r\n");
    } else {
        s.push_str("  <Actions>\r\n");
        for b in diffs {
            s.push_str(&format!("    <Item key=\"{}\">\r\n", b.id));
            for k in b.keys {
                match k {
                    Some(k) => s.push_str(&format!("      <Item>\r\n        <Item>{}</Item>\r\n      </Item>\r\n", key_name(k))),
                    None => s.push_str("      <Item />\r\n"),
                }
            }
            s.push_str("    </Item>\r\n");
        }
        s.push_str("  </Actions>\r\n");
    }
    s.push_str("</CustomMappings>\r\n");
    s
}

fn load() -> Table {
    let (bindings, bad) = parse_default(DEFAULT_TSV);
    if !bad.is_empty() {
        tracing::warn!(count = bad.len(), first = %bad.iter().take(6).cloned().collect::<Vec<_>>().join("; "), "keymap: lines of the default table not used");
    }
    let by_id: HashMap<String, usize> = bindings.iter().enumerate().map(|(i, b)| (b.id.clone(), i)).collect();
    let mut t = Table {
        mapped: vec![false; bindings.len()],
        bindings,
        by_id,
        path: user_path(),
    };
    let with_keys = t.bindings.iter().filter(|b| b.keys.iter().any(Option::is_some)).count();
    let mut origins: HashMap<&str, usize> = HashMap::new();
    for b in &t.bindings {
        *origins.entry(b.origin.as_str()).or_default() += 1;
    }
    let mut origins: Vec<String> = origins.into_iter().map(|(o, n)| format!("{o}={n}")).collect();
    origins.sort();
    tracing::info!(
        bindings = t.bindings.len(),
        with_keys,
        origins = %origins.join(","),
        "keymap: default table (keymap_default.tsv: the PC reference keys by action, the title's choices, sticks, pad roles)"
    );
    if let Some(path) = t.path.clone() {
        match std::fs::read_to_string(&path) {
            Ok(text) => match parse_user(text.trim_start_matches('\u{feff}')) {
                Ok(entries) => {
                    let mut used = 0usize;
                    let mut unknown = Vec::new();
                    for (id, slots) in entries {
                        let Some(&i) = t.by_id.get(&id) else {
                            unknown.push(id);
                            continue;
                        };
                        let keys = slots.map(|s| s.and_then(|n| parse_key(&n)));
                        t.bindings[i].keys = keys;
                        used += 1;
                    }
                    tracing::info!(
                        path = %path.display(),
                        differences = used,
                        unknown = %unknown.join(","),
                        "keymap: user key mappings read (only what differs from the table)"
                    );
                }
                Err(why) => tracing::warn!(path = %path.display(), why, "keymap: the user key mappings file is not as the PC reference's CustomMappings: not used"),
            },
            Err(_) => tracing::info!(path = %path.display(), "keymap: no user key mappings file (the table as is)"),
        }
    }
    let c = conflicts_of(&t.bindings);
    {
        tracing::info!(
            real_conflicts = c.len(),
            sample = %c.iter().take(12).map(|c| format!("{} {} x {} ({})", c.key, c.first, c.second, c.group)).collect::<Vec<_>>().join("; "),
            "keymap: REAL conflicts (keys on two actions a context of the title has together, different pad buttons, not the PC reference's own sharing; 0 with the table as is)"
        );
    }
    t
}

// ---------------------------------------------------------------------------
// The API for the remapping screen.
// ---------------------------------------------------------------------------

/// The bindings, in the table's order (group by group).
pub fn bindings() -> Vec<Binding> {
    table().bindings.clone()
}

/// Puts `key` (`None`: none) in `slot` (0 or 1) of binding `id`. Takes
/// effect with [`apply`]; kept with [`save`].
pub fn set_key(id: &str, slot: usize, key: Option<u32>) -> Result<(), String> {
    if slot > 1 {
        return Err(format!("slot {slot}: 0 or 1"));
    }
    if let Some(k) = key
        && !(k < 0x100 && k != KEY_ESC_GAME || (MOUSE_FIRST..MOUSE_END).contains(&k))
    {
        return Err(format!("{k:#x} is not a key or a mouse button"));
    }
    let mut t = table();
    let i = *t.by_id.get(id).ok_or_else(|| format!("no binding {id}"))?;
    t.bindings[i].keys[slot] = key;
    bump();
    tracing::debug!(id, slot, key = %key.map_or_else(|| "none".to_owned(), key_name), "keymap: key changed (apply() puts it in the mapper)");
    Ok(())
}

/// Back to the table's keys for `id`.
pub fn reset(id: &str) -> Result<(), String> {
    let mut t = table();
    let i = *t.by_id.get(id).ok_or_else(|| format!("no binding {id}"))?;
    t.bindings[i].keys = t.bindings[i].defaults;
    bump();
    Ok(())
}

/// Every binding back to the table's keys.
pub fn reset_all() {
    for b in &mut table().bindings {
        b.keys = b.defaults;
    }
    bump();
}

/// Not a player's action (scripts read the raw pad; minigames, replay,
/// multiplayer, touch, creator have contexts of their own).
fn not_player(name: &str) -> bool {
    [
        "SCRIPT", "REPLAY", "DEBUG", "_MP_", "MULTIPLAYER", "CREATOR", "TOUCH", "SPECTATE", "CHEAT", "DEPRECATED",
        "MINIGAME_", "HORSE", "CAMP_", "BENCHMARK", "LEADERBOARD", "SOCIAL_CLUB", "PUSH_TO_TALK", "TEXT_CHAT",
        "ENDSCREEN", "CELLPHONE_CAMERA",
    ]
    .iter()
    .any(|w| name.contains(w))
}

/// The vehicle kind of a `INPUT_VEH_*` action (`""` = any vehicle), `None`
/// for the rest.
fn vehicle_kind(name: &str) -> Option<&str> {
    let rest = name.strip_prefix("INPUT_VEH_")?;
    let kind = rest.split('_').next().unwrap_or("");
    Some(
        if ["CAR", "BOAT", "FLY", "PUSHBIKE", "SUB", "DRAFT", "HANDCART", "BIKE", "PASSENGER", "HELI", "PLANE"].contains(&kind) {
            kind
        } else {
            ""
        },
    )
}

/// The way a menu's list scroll goes (`UP`/`DOWN`), for the bindings that
/// scroll a menu's list or text: the wheel is on both, as the PC reference scrolls
/// its menus by the wheel.
fn menu_scroll(id: &str) -> Option<&'static str> {
    match id {
        "INPUT_GAME_MENU_RIGHT_AXIS_Y:UP" | "INPUT_GAME_MENU_SCROLL_FORWARD" | "INPUT_FRONTEND_RIGHT_AXIS_Y:UP" => Some("UP"),
        "INPUT_GAME_MENU_RIGHT_AXIS_Y:DOWN" | "INPUT_GAME_MENU_SCROLL_BACKWARD" | "INPUT_FRONTEND_RIGHT_AXIS_Y:DOWN" => {
            Some("DOWN")
        }
        _ => None,
    }
}

/// The sets of the title's contexts MEASURED on together (the slots' tops,
/// read from the logs of test runs): hashes per line, before the first tab.
const MEASURED_TSV: &str = include_str!("keymap_contexts.tsv");

fn measured_sets() -> &'static [Vec<u32>] {
    static SETS: std::sync::LazyLock<Vec<Vec<u32>>> = std::sync::LazyLock::new(|| {
        MEASURED_TSV
            .lines()
            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
            .map(|l| {
                l.split('\t')
                    .next()
                    .unwrap_or("")
                    .split(',')
                    .filter_map(|h| u32::from_str_radix(h.trim(), 16).ok())
                    .collect()
            })
            .collect()
    });
    &SETS
}

/// Whether two bindings are on AT THE SAME TIME: a context of the title both have as
/// their own, or one own context of each in a set measured on together.
/// Inheritance without a measurement does not count (planes, bikes,
/// parachute: to be measured).
fn on_together(a: &Binding, b: &Binding) -> bool {
    if a.own_contexts.iter().any(|c| b.own_contexts.contains(c)) {
        return true;
    }
    measured_sets()
        .iter()
        .any(|set| a.own_contexts.iter().any(|c| set.contains(c)) && b.own_contexts.iter().any(|c| set.contains(c)))
}

/// Why two bindings on the same key are never on together (`None`: a real
/// conflict).
fn apparent(a: &Binding, b: &Binding) -> Option<&'static str> {
    let pad = |x: &Binding| x.pad.split('/').next().unwrap_or("").to_owned();
    let (pa, pb) = (pad(a), pad(b));
    if !pa.is_empty() && pa == pb && a.sources.iter().any(|s| b.sources.contains(s)) {
        return Some("same pad button (the same named source of the pad)");
    }
    // The same digital button among the sources: the
    // pad fires both (LB: `TAB_LEFT` and `TAB_LEFT_ALT`), the key mirrors it.
    if a.buttons.iter().any(|x| b.buttons.contains(x)) {
        return Some("same pad button (a digital button both actions' sources have)");
    }
    if !on_together(a, b) {
        return Some("never on at the same time (own contexts, measured sets)");
    }
    if menu_scroll(&a.id).is_some() && menu_scroll(&a.id) == menu_scroll(&b.id) {
        return Some("the same menu scroll, same way (the wheel scrolls the list, as the PC reference)");
    }
    match (vehicle_kind(&a.action), vehicle_kind(&b.action)) {
        (Some(x), Some(y)) if (!x.is_empty() || !y.is_empty()) && x != y => return Some("other vehicle kinds"),
        _ => {}
    }
    if a.action.contains("SCRIPTED_FLY") || b.action.contains("SCRIPTED_FLY") || not_player(&a.action) || not_player(&b.action) {
        return Some("script or minigame action");
    }
    if a.pcref_like && b.pcref_like {
        return Some("The PC reference has both on the key");
    }
    let stick = |p: &str| p == "PAD_LX" || p == "PAD_LY";
    let trigger = |p: &str| p == "PAD_R2" || p == "PAD_L2";
    if (stick(&pa) && trigger(&pb)) || (stick(&pb) && trigger(&pa)) {
        return Some("walking stick and a trigger (W walks and accelerates, as on the classic PC layout)");
    }
    if (pa == "PAD_LX" || pa == "PAD_LY") && (pb == "PAD_LX" || pb == "PAD_LY") {
        return Some("the same way of the left stick (the pad moves both)");
    }
    if a.action.starts_with("0x") && b.action.starts_with("0x") && a.origin == "papel" && b.origin == "papel" {
        return Some("both by the pad button's role");
    }
    None
}

fn conflicts_of(bindings: &[Binding]) -> Vec<Conflict> {
    // By the key as it reaches the mapper (Esc of the game and of the menus differ).
    let mut by_key: HashMap<u32, Vec<&Binding>> = HashMap::new();
    for b in bindings {
        for &k in &b.keys {
            let p = slot_param(b, k, true);
            if p != INVALID_SOURCE {
                by_key.entry(p).or_default().push(b);
            }
        }
    }
    let mut out = Vec::new();
    let mut keys: Vec<u32> = by_key.keys().copied().collect();
    keys.sort_unstable();
    for k in keys {
        let list = &by_key[&k];
        for (i, a) in list.iter().enumerate() {
            for b in &list[i + 1..] {
                // Esc of the game: every binding there opens the pause.
                if k == KEY_ESC_GAME || a.action_hash == b.action_hash || apparent(a, b).is_some() {
                    continue;
                }
                out.push(Conflict {
                    key: key_name(k),
                    first: a.id.clone(),
                    second: b.id.clone(),
                    group: a.group.clone(),
                });
            }
        }
    }
    out
}

/// Real conflicts: keys on two bindings of different actions and pad
/// buttons that a context of the title has together, with none of the
/// reasons of [`apparent`].
pub fn conflicts() -> Vec<Conflict> {
    conflicts_of(&table().bindings)
}

/// Writes the user's file (only what differs; `.new` then renamed).
pub fn save() -> Result<PathBuf, String> {
    let t = table();
    let path = t.path.clone().ok_or("no place for keymappings.xml")?;
    let text = render_user(&t.bindings);
    drop(t);
    let tmp = path.with_extension("xml.new");
    std::fs::write(&tmp, text).map_err(|e| format!("{}: {e}", tmp.display()))?;
    std::fs::rename(&tmp, &path).map_err(|e| format!("{}: {e}", path.display()))?;
    tracing::info!(path = %path.display(), "keymap: user key mappings written (only what differs)");
    Ok(path)
}

/// Asks for the title's compile of its control data (in the mapper's next
/// update), which puts the keys in use into the mapper. `false`: the
/// keymap is not live (nothing to do).
pub fn apply() -> bool {
    if !*ON {
        return false;
    }
    RECOMPILE.store(true, Ordering::Release);
    true
}

// ---------------------------------------------------------------------------
// What `crate::menumappings` puts in the resolver.
// ---------------------------------------------------------------------------

/// One slot of ours: its named source and compiled source, the parameter
/// and the flags.
pub(crate) struct Slot {
    pub named: u32,
    pub source: u32,
    pub param: u32,
    pub flags: u8,
}

/// What goes in: the slots (named + compiled sources) and the mappings.
pub(crate) struct Plan {
    pub slots: Vec<Slot>,
    /// `{action, sequence, source}`, with the binding's index.
    pub mappings: Vec<(u32, u32, u32, usize)>,
    /// Per group: slots with a key, a sample.
    pub groups: Vec<(String, usize, String)>,
    pub with_key: usize,
    pub stick_flags_from_title: usize,
    pub esc_game: usize,
    /// The sign check of the sticks: `binding: pad flags -> key flags -> value`.
    pub stick_check: Vec<String>,
    /// Rows of the pad mirror (origin `espelho`) left out: no pad pair in the active resolver.
    pub mirror_without_pad: usize,
}

pub(crate) fn named_key(id: &str, slot: usize) -> u32 {
    joaat(&format!("larp_kn_{id}_{slot}"))
}
pub(crate) fn source_key(id: &str, slot: usize) -> u32 {
    joaat(&format!("larp_ks_{id}_{slot}"))
}

/// The flags that make a key (value 1) give what the stick gives at `dir`
/// with the pad mapping's flags `pad` (`0xee9030`: bit 0 inverts, then
/// without bit 1 `max(0, v)`).
fn key_flags(pad: u8, dir: Dir) -> u8 {
    let v = dir.stick_value();
    let v = if pad & 1 != 0 { -v } else { v };
    let v = if pad & 2 != 0 { v } else { v.max(0) };
    match v {
        1 => 0,
        -1 => 3,
        // A key that must give 0 (this way does not move the action now).
        _ => 1,
    }
}

/// The parameter a slot's key goes in as.
fn slot_param(b: &Binding, key: Option<u32>, mouse: bool) -> u32 {
    match key {
        None => INVALID_SOURCE,
        Some(k) if (MOUSE_FIRST..MOUSE_END).contains(&k) && !mouse => INVALID_SOURCE,
        Some(KEY_ESCAPE) if PAUSE_ACTIONS.contains(&b.action_hash) || b.pad == "PAD_START" => KEY_ESC_GAME,
        Some(k) => k,
    }
}

/// The slots and mappings for a resolver: `sequences(action)` are the
/// sequences of the title's own mappings of the action (none: `NONZERO`),
/// `stick(action, axis)` the flags of its active pad mapping on that stick.
pub(crate) fn plan(sequences: &dyn Fn(u32) -> Vec<u32>, stick: &dyn Fn(u32, u32) -> Option<u8>) -> Plan {
    let mouse = crate::nativekbm::mouse_requested();
    let mut t = table();
    let mut plan = Plan {
        slots: Vec::new(),
        mappings: Vec::new(),
        groups: Vec::new(),
        with_key: 0,
        stick_flags_from_title: 0,
        esc_game: 0,
        stick_check: Vec::new(),
        mirror_without_pad: 0,
    };
    let mut groups: Vec<(String, usize, Vec<String>)> = Vec::new();
    let mut seq_cache: HashMap<u32, Vec<u32>> = HashMap::new();
    for i in 0..t.bindings.len() {
        if t.bindings[i].keys.iter().any(Option::is_some) {
            t.mapped[i] = true;
        }
        if !t.mapped[i] {
            continue;
        }
        let b = &t.bindings[i];
        let flags = if b.dir == Dir::Button {
            0
        } else {
            let pad = stick(b.action_hash, b.axis);
            if pad.is_some() {
                plan.stick_flags_from_title += 1;
            }
            let f = pad.unwrap_or(b.default_flags);
            let g = key_flags(f, b.dir);
            if matches!(b.id.as_str(), "INPUT_MOVE_UD:UP" | "INPUT_MOVE_UD:DOWN" | "INPUT_MOVE_LR:RIGHT" | "INPUT_MOVE_UP_ONLY" | "INPUT_FRONTEND_NAV_DOWN") {
                let v = if g & 1 != 0 { -1 } else { 1 };
                let v = if g & 2 != 0 { v } else { v.max(0) };
                plan.stick_check.push(format!(
                    "{}={}: pad flags {f} ({}) -> key flags {g} -> {v:+}",
                    b.id,
                    b.keys[0].map_or_else(|| "-".to_owned(), key_name),
                    if pad.is_some() { "the title's active mapping" } else { "table default" }
                ));
            }
            g
        };
        let mut seqs = seq_cache
            .entry(b.action_hash)
            .or_insert_with(|| {
                let mut s = sequences(b.action_hash);
                s.dedup();
                s
            })
            .clone();
        if seqs.is_empty() {
            // The pad mirror (origin "espelho"): the key only counts with the action's
            // pad pair in the ACTIVE resolver. Without it (the pad only in an option set that is
            // off: 0x744AEDD7 in a test run, M zoomed the camera) the row gets no mapping: no NONZERO
            // stand-in.
            if b.origin == "espelho" {
                plan.mirror_without_pad += 1;
                continue;
            }
            seqs.push(SEQ_DIRECT);
        }
        for slot in 0..2 {
            let param = slot_param(b, b.keys[slot], mouse);
            if param != INVALID_SOURCE {
                plan.with_key += 1;
                if param == KEY_ESC_GAME {
                    plan.esc_game += 1;
                }
                match groups.iter_mut().find(|g| g.0 == b.group) {
                    Some(g) => {
                        g.1 += 1;
                        if g.2.len() < 4 {
                            g.2.push(format!("{}={}", b.id, key_name(param)));
                        }
                    }
                    None => groups.push((b.group.clone(), 1, vec![format!("{}={}", b.id, key_name(param))])),
                }
            }
            // A slot without a key gets no mapping: an INVALID_SOURCE
            // binding is never updated by the mapper, so it stayed "live,
            // state 4" when the action's other bindings went off with their
            // context (measured in a test run: `INPUT_ENTER [2] none state=4` while
            // the pad's and E's were `not live, state 0`), and the title's
            // checks of an action's first binding (`0x50c3c0`: not live and
            // state < 4 = the action is off) could be given it. A rebind
            // compiles again (`apply`), so the slot comes back with its key.
            if param == INVALID_SOURCE {
                continue;
            }
            let source = source_key(&b.id, slot);
            plan.slots.push(Slot {
                named: named_key(&b.id, slot),
                source,
                param,
                flags,
            });
            for &seq in &seqs {
                plan.mappings.push((b.action_hash, seq, source, i));
            }
        }
    }
    plan.groups = groups.into_iter().map(|(g, n, s)| (g, n, s.join(","))).collect();
    plan
}

/// The binding's id for a mapping's index (logs).
pub(crate) fn id_of(index: usize) -> String {
    table().bindings.get(index).map_or_else(String::new, |b| b.id.clone())
}

/// The bindings a key (as it reaches the mapper) is in, by id.
pub(crate) fn bindings_on(param: u32) -> Vec<String> {
    let mouse = crate::nativekbm::mouse_requested();
    table()
        .bindings
        .iter()
        .filter(|b| b.keys.iter().any(|&k| k.is_some() && slot_param(b, k, mouse) == param))
        .map(|b| b.id.clone())
        .collect()
}

/// Some binding has this key (as it reaches the mapper).
pub(crate) fn has_binding(param: u32) -> bool {
    let mouse = crate::nativekbm::mouse_requested();
    table().bindings.iter().any(|b| b.keys.iter().any(|&k| k.is_some() && slot_param(b, k, mouse) == param))
}

/// Bumped when the keys in use change (`set_key`, `reset`, `reset_all`):
/// who caches what the table says (the Esc actions of `crate::contextprobe`)
/// reads it again.
static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(crate) fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

fn bump() {
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// The actions Esc is a "back" of (rule R2, `crate::inputrules::esc_route`):
/// a binding with `KEY_ESCAPE` that does not reach the mapper as the
/// pause's 0xE8. From the keys in use, so a rebind follows.
pub(crate) fn esc_cancel_actions() -> Vec<u32> {
    esc_cancel_actions_of(&table().bindings)
}

fn esc_cancel_actions_of(bindings: &[Binding]) -> Vec<u32> {
    let mut out: Vec<u32> = bindings
        .iter()
        .filter(|b| b.keys.iter().any(|&k| k == Some(KEY_ESCAPE) && slot_param(b, k, true) == KEY_ESCAPE))
        .map(|b| b.action_hash)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// The same from the default table (tests of `crate::inputrules`).
#[cfg(test)]
pub(crate) fn esc_cancel_actions_of_default() -> Vec<u32> {
    esc_cancel_actions_of(&parse_default(DEFAULT_TSV).0)
}

/// The actions a key reaches (as it reaches the mapper), with their names.
pub(crate) fn actions_on(param: u32) -> Vec<(u32, String)> {
    let mouse = crate::nativekbm::mouse_requested();
    let mut out: Vec<(u32, String)> = Vec::new();
    for b in &table().bindings {
        if b.keys.iter().any(|&k| k.is_some() && slot_param(b, k, mouse) == param) && !out.iter().any(|(h, _)| *h == b.action_hash) {
            out.push((b.action_hash, b.action.clone()));
        }
    }
    out
}

/// The ids in the table (each once), for checks.
#[allow(dead_code)]
pub(crate) fn ids() -> HashSet<String> {
    table().bindings.iter().map(|b| b.id.clone()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default table has no real conflict by the runtime rule.
    #[test]
    fn default_table_has_no_real_conflict() {
        let (bindings, _) = parse_default(DEFAULT_TSV);
        let real = conflicts_of(&bindings);
        assert!(
            real.is_empty(),
            "real conflicts in the default table: {:?}",
            real.iter().map(|c| format!("{} {} x {}", c.key, c.first, c.second)).collect::<Vec<_>>()
        );
    }

    /// The pad mirror (origin `espelho`) only goes in with the action's pad pair
    /// in the active resolver: with no pairs its rows get no mapping (no NONZERO
    /// stand-in, the 0x744AEDD7 case of a test run); with a pair they go in.
    #[test]
    fn mirror_rows_need_the_pad_pair() {
        let mirrored = |t: &Table| -> Vec<u32> {
            t.bindings
                .iter()
                .filter(|b| b.origin == "espelho" && b.keys.iter().any(Option::is_some))
                .map(|b| b.action_hash)
                .collect()
        };
        let without = plan(&|_| Vec::new(), &|_, _| None);
        let ours = mirrored(&table());
        assert!(!ours.is_empty(), "the default table has mirror rows");
        assert_eq!(without.mirror_without_pad, ours.len());
        let other_rows = |h: u32| table().bindings.iter().any(|b| b.action_hash == h && b.origin != "espelho");
        for m in &without.mappings {
            assert!(!ours.contains(&m.0) || other_rows(m.0), "mirror action {:#x} mapped without a pad pair", m.0);
        }
        let with = plan(&|_| vec![SEQ_DIRECT], &|_, _| None);
        assert_eq!(with.mirror_without_pad, 0);
        // (mouse keys go in only with LARP_NATIVE_KBM_MOUSE: count the keyboard ones)
        assert!(with.mappings.iter().filter(|m| ours.contains(&m.0)).count() > 0);
    }

    /// The 13th column (`rotulo`): the label of an action without a name and
    /// without a prompt text; empty for a named one.
    #[test]
    fn label_column_is_read() {
        let row = "InVehicle\t0x16C4FD80\t\t\t-\tPAD_R2\tInVehicle\t\t0\t\t\t\tRT action in the driver's seat\n";
        let (bindings, bad) = parse_default(row);
        assert!(bad.is_empty(), "{bad:?}");
        assert_eq!(bindings[0].label, "RT action in the driver's seat");
        let (table, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        let named = table.iter().find(|b| b.id == "INPUT_JUMP").expect("INPUT_JUMP");
        assert!(named.label.is_empty());
    }

    /// Aiming's context was measured on top of on foot: the set is in.
    #[test]
    fn precision_aim_with_on_foot_is_measured() {
        assert!(
            measured_sets().iter().any(|s| s.contains(&0x9e5e_209e) && s.contains(&0xf5a6_38b9)),
            "PrecisionAimContext + OnFoot in keymap_contexts.tsv"
        );
    }

    /// Hold Tab (the action wheel) and press Space: the title must get the
    /// wheel's own confirm (its D-pad Down, the heal), not only the on-foot
    /// jump, which the wheel's context does not have as an action. Space picks
    /// the pad's D-pad Down in every wheel; the action wheel's D-pad Down is
    /// `INPUT_RADIAL_MENU_SHORTCUT_RDOWN` (context `88D6E22A`), so without a key
    /// on that binding the second key of the chord reaches nothing while the
    /// wheel is open. The two actions are on together in that context: the
    /// chord is legal.
    #[test]
    fn holding_tab_then_pressing_space_reaches_the_action_wheels_confirm() {
        let (bindings, bad) = parse_default(DEFAULT_TSV);
        assert!(bad.is_empty(), "{bad:?}");
        let find = |id: &str| {
            bindings
                .iter()
                .find(|b| b.id == id)
                .unwrap_or_else(|| panic!("{id} in the table"))
        };
        let wheel = find("INPUT_OPEN_WHEEL_MENU");
        let confirm = find("INPUT_RADIAL_MENU_SHORTCUT_RDOWN");
        let tab = parse_key("KEY_TAB");
        let space = parse_key("KEY_SPACE");
        assert_eq!(wheel.keys[0], tab, "Tab alone still opens the wheel");
        assert_eq!(
            confirm.keys[0], space,
            "Space, while the wheel is open, is the wheel's D-pad Down (the heal)"
        );
        assert_eq!(find("INPUT_JUMP").keys[0], space, "Space alone still jumps");
        // Both actions are on at the same time while the wheel is open: the chord forms.
        assert!(
            on_together(wheel, confirm),
            "the wheel's open and its D-pad Down share the wheel's context (88D6E22A)"
        );
        // The planner puts each in the resolver under its own key, so holding
        // Tab and pressing Space reaches the wheel's confirm on the title's side.
        let p = plan(&|_| vec![SEQ_DIRECT], &|_, _| None);
        let key_of = |action: &str| -> Vec<Option<u32>> {
            let hash = joaat(action);
            p.slots
                .iter()
                .filter(|s| p.mappings.iter().any(|m| m.0 == hash && m.2 == s.source))
                .map(|s| Some(s.param))
                .collect()
        };
        assert_eq!(
            key_of("INPUT_OPEN_WHEEL_MENU"),
            vec![tab],
            "the wheel's open reaches the title on Tab"
        );
        assert_eq!(
            key_of("INPUT_RADIAL_MENU_SHORTCUT_RDOWN"),
            vec![space],
            "the wheel's confirm (the heal) reaches the title on Space"
        );
    }
}
