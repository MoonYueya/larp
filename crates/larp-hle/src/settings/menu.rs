//! The settings menu over the game: toggled with F10, driven by a pad's
//! d-pad or left stick, A and B and the shoulders, or by the keyboard's
//! arrows, Enter, Escape, Tab and the page keys (`crate::modules::gameinput`
//! gives the buttons held at each of its polls). While it is open, and
//! until everything is let go after it closes, the title is given no pad
//! or keyboard input. Drawn by `larp_gpu::overlay`.

use std::time::{Duration, Instant};

use larp_game::settings::{Page, Target, When};
use larp_gpu::overlay::{self, Band, Panel, Row, Span, Tone};

use crate::modules::gameinput::mouse;

use super::{Pick, QUEUED, State, file, save, share, state};

/// The menu's actions, as bits of what is held.
pub const UP: u32 = 1;
pub const DOWN: u32 = 2;
pub const LEFT: u32 = 4;
pub const RIGHT: u32 = 8;
pub const CONFIRM: u32 = 0x10;
pub const BACK: u32 = 0x20;
pub const PREV_PAGE: u32 = 0x40;
pub const NEXT_PAGE: u32 = 0x80;
pub const TOGGLE: u32 = 0x100;
/// Not the menu's: F7 switches the `first_person` option, menu open or not.
pub const FIRST_PERSON: u32 = 0x200;
/// The row picked back to its default (X on a pad, Space).
pub const RESET: u32 = 0x400;
/// Every option of the tab back to its default, asked first (Y on a pad, F).
pub const RESET_ALL: u32 = 0x800;

/// Whether the last press came from a pad (the new look shows its buttons).
pub fn from_pad(pad: bool) {
    if let Some(s) = state().as_mut() {
        s.menu.look.pad = pad;
    }
}

const DIRECTIONS: u32 = UP | DOWN | LEFT | RIGHT;
/// A direction held repeats after this, then this often.
const REPEAT_AFTER: Duration = Duration::from_millis(350);
const REPEAT_EVERY: Duration = Duration::from_millis(90);
/// Upper bound on post-close / post-rebind input swallowing: long enough for
/// a slow controller close chord (e.g. holding View+Menu for ~1 s so View does
/// not leak into the title and open the map), yet short enough that a genuinely
/// stuck key or button cannot permanently lock out input devices (#1254).
pub(crate) const SWALLOW_MAX: Duration = Duration::from_secs(2);

/// Tracks every digital input held when closing the F10 menu (or finishing a
/// key rebind) so held keys/buttons are swallowed until released or
/// [`SWALLOW_MAX`] elapses. Analog stick/trigger drift or unrelated inputs
/// pressed after close cannot hold input blocked (#1254).
#[derive(Clone, Debug)]
pub(crate) struct Swallow {
    actions: u32,
    pad_buttons: u32,
    vks: Vec<u8>,
    deadline: Instant,
}

impl Swallow {
    pub(crate) fn start(actions: u32, pad_buttons: u32, raw_vks: &[u8], now: Instant) -> Self {
        Self {
            actions,
            pad_buttons,
            vks: raw_vks.to_vec(),
            deadline: now + SWALLOW_MAX,
        }
    }

    fn any_held(&self, held: u32, pad_buttons: u32, raw_vks: &[u8]) -> bool {
        (held & self.actions) != 0
            || (pad_buttons & self.pad_buttons) != 0
            || self.vks.iter().any(|vk| raw_vks.contains(vk))
    }

    pub(crate) fn active(&self, held: u32, pad_buttons: u32, raw_vks: &[u8], now: Instant) -> bool {
        if now >= self.deadline {
            return false;
        }
        self.any_held(held, pad_buttons, raw_vks)
    }
}

const COLUMNS: u16 = 76;
/// Options shown at once; the list scrolls past them.
const VISIBLE: usize = 14;
/// The left edge of the title, the list's labels and every line of text
/// under them: one grid column, not spaces, so the panel's text shares an
/// x on every page and in every language.
const TEXT_AT: u16 = 2;
/// The list's labels begin at the panel's text edge.
const LABEL_AT: u16 = TEXT_AT;
const VALUE_AT: u16 = 34;
/// The right column's tags end against this column ([`COLUMNS`] less two
/// clear): a tag's left edge moves with its length, its right edge does not.
const WHEN_RIGHT: u16 = COLUMNS - 2;
/// The columns a wrapped line may take, two clear of the panel's right edge.
const WRAP: usize = (COLUMNS - 2 - TEXT_AT) as usize;
/// Rows of the selected option's description.
const ABOUT_ROWS: usize = 2;
/// Rows of when its change takes effect.
const EFFECT_ROWS: usize = 2;

const PAGE_COUNT: usize = 4;
const TAB_PICTURE: usize = 0;
const TAB_CONTROLS: usize = 1;
const TAB_MFG: usize = 2;
const TAB_UNTESTED: usize = 3;

/// The pages the classic panel offers now: the MFG tab only while the external
/// unlocker is loaded.
fn visible_pages() -> Vec<usize> {
    let mut pages = vec![TAB_PICTURE, TAB_CONTROLS];
    if mfg_page_shown() {
        pages.push(TAB_MFG);
    }
    pages.push(TAB_UNTESTED);
    pages
}

/// The page one step left or right of `page`, skipping a hidden MFG tab.
fn page_step(page: usize, forward: bool) -> usize {
    let pages = visible_pages();
    let at = pages.iter().position(|&p| p == page).unwrap_or(0);
    let next = if forward {
        (at + 1) % pages.len()
    } else {
        (at + pages.len() - 1) % pages.len()
    };
    pages[next]
}

/// Look sensitivity multiplier presets offered in `F10 -> Controls`.
const SENS_STEPS: &[f32] = &[
    0.20, 0.35, 0.50, 0.75, 1.00, 1.25, 1.50, 2.00, 2.50, 3.00, 4.00, 5.00,
];

/// Rows of the `Controls` tab: MnK options, rebindable actions, and Reset.
#[derive(Clone, Copy, Debug)]
enum ControlRow {
    Profile,
    Enabled,
    Sensitivity,
    InvertY,
    WheelInvert,
    VehicleAutoCenter,
    KeyboardDriving,
    Bind(usize),
    ResetDefaults,
}

fn control_rows() -> Vec<ControlRow> {
    let mut rows = vec![
        ControlRow::Profile,
        ControlRow::Enabled,
        ControlRow::Sensitivity,
        ControlRow::InvertY,
        ControlRow::WheelInvert,
        ControlRow::VehicleAutoCenter,
        ControlRow::KeyboardDriving,
    ];
    for i in 0..mouse::CONTROLS.len() {
        rows.push(ControlRow::Bind(i));
    }
    rows.push(ControlRow::ResetDefaults);
    rows
}

#[derive(Clone, Copy, Debug)]
struct Rebind {
    control_idx: usize,
    /// Wait for the Enter/A press that started rebinding to be released first.
    wait_release: bool,
}

#[derive(Default)]
pub(super) struct Menu {
    open: bool,
    page: usize,
    /// Per page: the option the cursor is on and the first one shown.
    cursor: [usize; PAGE_COUNT],
    top: [usize; PAGE_COUNT],
    /// While a value is being chosen: its index in the option's picks
    /// (0 the default on settings pages).
    edit: Option<usize>,
    /// While waiting for the user to press a key to rebind.
    rebind: Option<Rebind>,
    /// Ignore navigation keys until the bound key is released after a rebind finishes.
    rebind_swallow: Option<Swallow>,
    /// After the import's file dialog closed: `(started, until)` — the menu and
    /// title get no input until every key has been up for `DIALOG_RELEASE`,
    /// bounded by `started + SWALLOW_MAX` so a stuck key cannot wedge input.
    dialog_release: Option<(Instant, Instant)>,
    /// What was held at the last poll.
    held: u32,
    /// Digital gamepad button bitmask from the current poll (for targeted close swallow).
    last_pad_buttons: u32,
    /// Raw keyboard virtual keys from the current poll (for targeted close swallow).
    last_vks: Vec<u8>,
    /// The direction repeating and when it repeats next.
    repeat: Option<(u32, Instant)>,
    /// Closed, and the title ignores everything held at close until released (bounded by `SWALLOW_MAX`).
    swallow: Option<Swallow>,
    /// A line for the next panel (a confirmation or refused change).
    pub(super) note: Option<String>,
    /// The menu's own file (style, console, see-through and the start
    /// options), as key and value; `None` until read.
    values: Option<std::collections::BTreeMap<String, String>>,
    /// Where the cursor is in the new look.
    pub(super) look: super::look::Place,
}

/// The menu's own file as it stands: read once, then as changed.
fn values(s: &State) -> std::collections::BTreeMap<String, String> {
    s.menu.values.clone().unwrap_or_else(|| super::menu_values(&s.path))
}

/// A value of the menu's own file.
pub(super) fn value(s: &State, key: &str) -> Option<String> {
    match &s.menu.values {
        Some(v) => v.get(key).cloned(),
        None => super::menu_values(&s.path).remove(key),
    }
}

/// A value of the menu's own file set (`None`: taken out) and the file written.
pub(super) fn set_value(s: &mut State, key: &str, to: Option<&str>) {
    let mut v = values(s);
    match to {
        Some(to) => v.insert(key.to_owned(), to.to_owned()),
        None => v.remove(key),
    };
    let text: String = v.iter().map(|(k, x)| format!("{k} = {x}\n")).collect();
    s.menu.values = Some(v);
    if let Err(e) = save(&super::menu_path(&s.path), &text) {
        println!("settings       menu: menu file not written ({e})");
    }
}

/// Whether the classic panel is shown: it is unless the menu file asks for the new look.
pub(super) fn classic(s: &State) -> bool {
    value(s, "style").as_deref() != Some("new")
}

/// The console chosen for the next start (true: Series S).
pub(super) fn series_s(s: &State) -> bool {
    match value(s, "console").as_deref() {
        Some("series-s") => true,
        Some("series-x") => false,
        _ => crate::console::current() == crate::console::Console::SeriesS,
    }
}

/// Whether the menu may change `def` though an environment variable named it:
/// a change applies while the title runs for an option that goes at once
/// (`When::Now`) or by the title's supported frame reset (`When::Reset`), as
/// the layer's own `ours` or the title's settings manager takes it. Options
/// whose only reader runs once, at start (`When::Start`), stay fixed: a file
/// value changed here would be overridden by the same variable next start,
/// so F10 would offer a change that never lands.
pub(super) fn env_overridable(def: &larp_game::settings::Setting, when: When) -> bool {
    !matches!(def.when, When::Start(_)) && matches!(when, When::Now | When::Reset)
}

/// Whether the command line fixed the console.
pub(super) fn console_fixed() -> bool {
    super::CONSOLE_FROM_COMMAND_LINE.load(std::sync::atomic::Ordering::Relaxed)
}

/// The see-through choices of the new look's background, in percent.
pub(super) const SEES: [u8; 9] = [0, 10, 20, 30, 40, 50, 60, 70, 80];
/// Darner's: a fifth of the game shows through.
pub(super) const SEE_DEFAULT: u8 = 20;

/// How much of the game shows through the new look, in percent.
pub(super) fn see(s: &State) -> u8 {
    value(s, "see").and_then(|v| v.parse().ok()).filter(|v| SEES.contains(v)).unwrap_or(SEE_DEFAULT)
}

/// The see-through set to `to` and kept in the menu's file.
pub(super) fn set_see(s: &mut State, to: u8) {
    set_value(s, "see", Some(&to.to_string()));
}

/// The other console for the next start.
pub(super) fn switch_console(s: &mut State) {
    let to = !series_s(s);
    set_value(s, "console", Some(if to { "series-s" } else { "series-x" }));
    println!("settings       menu: console at the next start -> {}", if to { "Series S" } else { "Series X" });
}

/// The other style, kept in its file.
pub(super) fn switch_style(s: &mut State) {
    let to = !classic(s);
    set_value(s, "style", Some(if to { "classic" } else { "new" }));
}

/// The options of a settings page (`TAB_PICTURE` or `TAB_UNTESTED`), by index.
fn on_page(s: &State, page: usize) -> Vec<usize> {
    let target = match page {
        TAB_PICTURE => Page::Picture,
        TAB_UNTESTED => Page::Untested,
        _ => return Vec::new(),
    };
    let mut list: Vec<usize> = (0..s.opts.len())
        .filter(|&i| s.opts[i].def.page == target)
        .collect();
    // The first page ends with the menu's style (the way to the new look) and
    // the export and import of the settings.
    if page == TAB_PICTURE {
        list.extend([STYLE_ROW, EXPORT_ROW, IMPORT_ROW]);
    }
    list
}

/// The menu's style as a row of the classic panel (not one of the options).
const STYLE_ROW: usize = usize::MAX;
/// The settings export and import, rows of the classic panel after the style.
const EXPORT_ROW: usize = usize::MAX - 1;
const IMPORT_ROW: usize = usize::MAX - 2;

/// Whether a row of a page is one of these and no option.
fn special(o: usize) -> bool {
    o >= IMPORT_ROW
}

/// Where `pick` stands in an option's picks: the default first.
pub(super) fn index(pick: Pick) -> usize {
    pick.map_or(0, |i| i + 1)
}

pub(super) fn pick(index: usize) -> Pick {
    index.checked_sub(1)
}

/// Whether the menu is shown (the map's mouse stays out of the way while it is).
pub fn is_open() -> bool {
    super::menu_open()
}

fn nearest_sens_idx(sens: f32) -> usize {
    SENS_STEPS
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            ((*a - sens).abs())
                .partial_cmp(&((*b - sens).abs()))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map_or(4, |(i, _)| i)
}

/// How long every key must be up after the import's file dialog closed.
const DIALOG_RELEASE: Duration = Duration::from_millis(300);

/// One poll while the menu waits for the keys to come up after the file
/// dialog: the deadline to keep waiting for, or `None` when it is over. A key
/// down (the dialog's Enter, Esc, a click) puts the deadline off again.
fn release_step(until: Instant, now: Instant, anything: bool) -> Option<Instant> {
    if anything {
        Some(now + DIALOG_RELEASE)
    } else if now >= until {
        None
    } else {
        Some(until)
    }
}

/// Bounded variant of [`release_step`]: caps the post-dialog wait at
/// `started + SWALLOW_MAX` so a stuck key cannot wedge input indefinitely.
fn release_step_bounded(started: Instant, until: Instant, now: Instant, anything: bool) -> Option<Instant> {
    let cap = started + SWALLOW_MAX;
    if now >= cap {
        return None;
    }
    release_step(until.min(cap), now, anything).map(|next| next.min(cap))
}

/// Advances the post-close swallow state when the menu is closed.
/// Returns `(block_title, expired_while_held)` and clears `swallow` once
/// released or past [`SWALLOW_MAX`].
fn post_close_step(
    swallow: &mut Option<Swallow>,
    held: u32,
    pad_buttons: u32,
    raw_vks: &[u8],
    now: Instant,
) -> (bool, bool) {
    let Some(sw) = swallow.as_ref() else {
        return (false, false);
    };
    if sw.active(held, pad_buttons, raw_vks, now) {
        return (true, false);
    }
    let expired_while_held = sw.any_held(held, pad_buttons, raw_vks);
    *swallow = None;
    (false, expired_while_held)
}

/// The menu's share of a poll of the input: `held` menu actions, `pad_buttons`
/// (OR of digital button bitmasks across connected pads, excluding analog
/// stick/trigger drift), and `raw_vks` (currently held keyboard virtual keys).
/// Returns true if the title is to get no input from this poll.
pub fn input_with_state(held: u32, pad_buttons: u32, raw_vks: &[u8]) -> bool {
    let mut guard = state();
    let Some(s) = guard.as_mut() else {
        return false;
    };
    let now = Instant::now();
    s.menu.last_pad_buttons = pad_buttons;
    s.menu.last_vks.clear();
    s.menu.last_vks.extend_from_slice(raw_vks);
    // The settings import's file dialog ran on a thread of its own: take its
    // result, and give the title and the menu nothing while it is open.
    if let Some(result) = share::take_picked() {
        let note = share::finish_pick(s, result);
        s.menu.note = Some(note);
        s.menu.held = held;
        s.menu.dialog_release = Some((now, now + DIALOG_RELEASE));
        if s.menu.open {
            show(s);
        }
        return true;
    }
    if share::picking() {
        s.menu.held = held;
        return true;
    }
    if let Some((started, until)) = s.menu.dialog_release {
        let dialog_held = held != 0 || pad_buttons != 0 || !raw_vks.is_empty();
        s.menu.dialog_release = release_step_bounded(started, until, now, dialog_held).map(|next| (started, next));
        // The wait can end by the cap with a key still down: remember it as
        // held, so the next poll does not take it for a fresh press.
        s.menu.held = held;
        return true;
    }
    // While listening for a keybind press, capture the next keyboard key.
    if s.menu.open
        && let Some(mut rb) = s.menu.rebind
    {
        if rb.wait_release {
            let _ = mouse::take_rebind_mouse_vk();
            if (held & CONFIRM) == 0 && raw_vks.is_empty() {
                rb.wait_release = false;
                s.menu.rebind = Some(rb);
            }
            s.menu.held = held;
            return true;
        }
        // Prefer a side/middle mouse button click or non-modifier keyboard key
        // if multiple keys are held at once, while still allowing standalone
        // Shift / Ctrl / Alt bindings.
        let is_modifier = |vk: u8| matches!(vk, 0x10..=0x12 | 0xA0..=0xA5);
        let key_vk = mouse::take_rebind_mouse_vk()
            .or_else(|| {
                raw_vks
                    .iter()
                    .copied()
                    .find(|&vk| vk != 0x79 && !is_modifier(vk))
            })
            .or_else(|| raw_vks.iter().copied().find(|&vk| vk != 0x79));
        if let Some(vk) = key_vk {
            s.menu.rebind = None;
            mouse::set_capturing_rebind(false);
            s.menu.rebind_swallow = Some(Swallow::start(held, pad_buttons, raw_vks, now));
            s.menu.held = held;
            let meta = mouse::CONTROLS[rb.control_idx];
            if vk == 0x1B {
                s.menu.note =
                    Some(larp_core::i18n::text("menu.controls.note.rebind_cancelled").to_owned());
            } else if vk == 0x2E {
                match mouse::clear_control(meta.key) {
                    Ok(path) => {
                        let file = path.file_name().unwrap_or_default().to_string_lossy();
                        s.menu.note = Some(larp_core::i18n::format(
                            "menu.controls.note.cleared",
                            &[&bind_label(&meta), &file],
                        ));
                    }
                    Err(e) => {
                        s.menu.note = Some(larp_core::i18n::format(
                            "menu.controls.note.cleared_failed",
                            &[&bind_label(&meta), &e],
                        ));
                    }
                }
            } else {
                match mouse::rebind_control(meta.key, vk) {
                    Ok((name, path)) => {
                        println!(
                            "controls       rebound {} -> {} (written to {})",
                            meta.key,
                            name,
                            path.display()
                        );
                        let file = path.file_name().unwrap_or_default().to_string_lossy();
                        s.menu.note = Some(larp_core::i18n::format(
                            "menu.controls.note.bound",
                            &[&bind_label(&meta), &name, &file],
                        ));
                    }
                    Err(e) => {
                        s.menu.note = Some(larp_core::i18n::format(
                            "menu.controls.note.bound_unsaved",
                            &[&bind_label(&meta), &e],
                        ));
                    }
                }
            }
            show(s);
        }
        return true;
    }

    if s.menu.open
        && let Some(ref sw) = s.menu.rebind_swallow
    {
        if !sw.active(held, pad_buttons, raw_vks, now) {
            s.menu.rebind_swallow = None;
            s.menu.held = held;
        } else {
            s.menu.held = held;
            return true;
        }
    }

    let pressed = held & !s.menu.held;
    s.menu.held = held;
    if pressed & FIRST_PERSON != 0
        && let Some(o) = s.opts.iter().position(|o| o.def.target == Target::FirstPerson)
    {
        // Its choices are off, on.
        change(s, o, Some(usize::from(!crate::firstperson::on())));
        if s.menu.open {
            show(s);
        }
    }
    if pressed & TOGGLE != 0 {
        if s.menu.open {
            close(s);
        } else {
            s.menu.open = true;
            super::set_menu_open(true);
            s.menu.swallow = None;
            show(s);
        }
        return true;
    }
    if !s.menu.open {
        let snapshot = s.menu.swallow.as_ref().map(|sw| (sw.actions, sw.pad_buttons));
        let (block, expired_while_held) = post_close_step(&mut s.menu.swallow, held, pad_buttons, raw_vks, now);
        if expired_while_held && let Some((actions, sw_pad)) = snapshot {
            tracing::warn!(
                actions = held & actions,
                pad_buttons = pad_buttons & sw_pad,
                "settings menu: post-close input swallow expired after {} ms with closing input still held",
                SWALLOW_MAX.as_millis()
            );
        }
        return block;
    }
    let mut act = pressed;
    match s.menu.repeat {
        _ if pressed & DIRECTIONS != 0 => {
            let d = pressed & DIRECTIONS;
            s.menu.repeat = Some((d & d.wrapping_neg(), now + REPEAT_AFTER));
        }
        Some((d, _)) if held & d == 0 => s.menu.repeat = None,
        Some((d, at)) if now >= at => {
            act |= d;
            s.menu.repeat = Some((d, now + REPEAT_EVERY));
        }
        _ => {}
    }
    if act != 0 {
        act_on(s, act);
        if s.menu.open {
            show(s);
        }
    }
    true
}

pub(super) fn close(s: &mut State) {
    s.menu.open = false;
    s.menu.look.choosing = None;
    super::set_menu_open(false);
    s.menu.edit = None;
    s.menu.rebind = None;
    s.menu.rebind_swallow = None;
    s.menu.dialog_release = None;
    mouse::set_capturing_rebind(false);
    s.menu.repeat = None;
    s.menu.note = None;
    s.menu.swallow = Some(Swallow::start(
        s.menu.held,
        s.menu.last_pad_buttons,
        &s.menu.last_vks,
        Instant::now(),
    ));
    overlay::hide();
}

fn keep_cursor_in_view(s: &mut State) {
    let page = s.menu.page;
    let at = s.menu.cursor[page];
    let top = &mut s.menu.top[page];
    if at < *top {
        *top = at;
    } else if at >= *top + VISIBLE {
        *top = at + 1 - VISIBLE;
    }
}

fn act_on(s: &mut State, act: u32) {
    if !classic(s) {
        super::look::act_on(s, act);
        return;
    }
    let page = s.menu.page;
    if page == TAB_CONTROLS {
        act_on_controls(s, act);
        return;
    }
    if page == TAB_MFG {
        act_on_mfg(s, act);
        return;
    }
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let Some(&o) = list.get(at) else { return };
    s.menu.note = None;
    if o == STYLE_ROW && act & CONFIRM != 0 {
        switch_style(s);
        return;
    }
    if o == EXPORT_ROW && act & CONFIRM != 0 {
        s.menu.note = Some(share::export(s));
        return;
    }
    if o == IMPORT_ROW && act & CONFIRM != 0 {
        s.menu.note = Some(share::start_import(s));
        return;
    }
    if let Some(e) = s.menu.edit.filter(|_| !special(o)) {
        let n = s.opts[o].def.choices.len() + 1;
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            change(s, o, pick(e));
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.cursor[page] = (at + list.len() - 1) % list.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[page] = (at + 1) % list.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = page_step(page, false);
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = page_step(page, true);
    } else if act & CONFIRM != 0 && !special(o) {
        match s.opts[o].def.env.filter(|_| {
            s.opts[o].env.is_some() && !env_overridable(s.opts[o].def, s.opts[o].when(s.live))
        }) {
            Some(var) => {
                s.menu.note = Some(larp_core::i18n::format("menu.note.fixed_by_env", &[&var]));
            }
            None => s.menu.edit = Some(index(s.opts[o].wanted)),
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_cursor_in_view(s);
}

fn control_choice_count(row: ControlRow) -> usize {
    match row {
        ControlRow::Enabled
        | ControlRow::InvertY
        | ControlRow::WheelInvert
        | ControlRow::KeyboardDriving
        | ControlRow::ResetDefaults => 2,
        ControlRow::VehicleAutoCenter | ControlRow::Profile => 3,
        ControlRow::Sensitivity => SENS_STEPS.len(),
        ControlRow::Bind(_) => 0,
    }
}

fn control_current_edit_idx(row: ControlRow) -> usize {
    match row {
        ControlRow::Profile => mouse::Profile::ALL
            .iter()
            .position(|&p| p == mouse::profile())
            .unwrap_or(0),
        ControlRow::Enabled => usize::from(mouse::live_enabled()),
        ControlRow::Sensitivity => nearest_sens_idx(mouse::look_sensitivity()),
        ControlRow::InvertY => usize::from(mouse::look_invert_y()),
        ControlRow::WheelInvert => usize::from(mouse::wheel_invert()),
        ControlRow::VehicleAutoCenter => match mouse::vehicle_auto_center_mode() {
            mouse::AutoCenterMode::Off => 0,
            mouse::AutoCenterMode::Auto => 1,
            mouse::AutoCenterMode::On => 2,
        },
        ControlRow::KeyboardDriving => usize::from(mouse::keyboard_driving_wanted()),
        ControlRow::ResetDefaults => 0,
        ControlRow::Bind(_) => 0,
    }
}

fn control_edit_choice_text(row: ControlRow, idx: usize) -> String {
    match row {
        ControlRow::Profile => profile_label(
            mouse::Profile::ALL[idx.min(mouse::Profile::ALL.len() - 1)],
        )
        .to_owned(),
        ControlRow::Enabled
        | ControlRow::InvertY
        | ControlRow::WheelInvert => on_off_text(idx != 0).to_owned(),
        ControlRow::KeyboardDriving => larp_core::i18n::text(if idx == 0 {
            "menu.choice.off"
        } else {
            "menu.choice.on"
        })
        .to_owned(),
        ControlRow::VehicleAutoCenter => auto_center_value(idx).to_owned(),
        ControlRow::Sensitivity => format!("{:.2}", SENS_STEPS[idx.min(SENS_STEPS.len() - 1)]),
        ControlRow::ResetDefaults => larp_core::i18n::text(if idx == 1 {
            "menu.controls.value.classic_pc"
        } else {
            "menu.controls.value.cancel"
        })
        .to_owned(),
        ControlRow::Bind(_) => String::new(),
    }
}

fn apply_control_edit(s: &mut State, row: ControlRow, idx: usize) {
    let res = match row {
        ControlRow::Profile => {
            let p = mouse::Profile::ALL[idx.min(mouse::Profile::ALL.len() - 1)];
            if p == mouse::profile() {
                return;
            }
            mouse::set_profile(p).map(|path| {
                let file = path.file_name().unwrap_or_default().to_string_lossy();
                let suffix = larp_core::i18n::text(if p == mouse::Profile::Custom {
                    "menu.controls.note.profile_kept"
                } else {
                    "menu.controls.note.profile_replaced"
                });
                larp_core::i18n::format(
                    "menu.controls.note.profile",
                    &[&profile_label(p), &file, &suffix],
                )
            })
        }
        ControlRow::Enabled => {
            let on = idx != 0;
            mouse::set_live_enabled(on).map(|p| {
                let file = p.file_name().unwrap_or_default().to_string_lossy();
                larp_core::i18n::format(
                    "menu.controls.note.enabled",
                    &[&on_off_text(on), &file],
                )
            })
        }
        ControlRow::Sensitivity => {
            let sens = SENS_STEPS[idx.min(SENS_STEPS.len() - 1)];
            mouse::set_sensitivity(sens).map(|p| {
                let file = p.file_name().unwrap_or_default().to_string_lossy();
                larp_core::i18n::format(
                    "menu.controls.note.sensitivity",
                    &[&format!("{sens:.2}"), &file],
                )
            })
        }
        ControlRow::InvertY => {
            let on = idx != 0;
            mouse::set_invert_y(on).map(|p| {
                let file = p.file_name().unwrap_or_default().to_string_lossy();
                larp_core::i18n::format(
                    "menu.controls.note.invert_y",
                    &[&on_off_text(on), &file],
                )
            })
        }
        ControlRow::WheelInvert => {
            let on = idx != 0;
            mouse::set_wheel_invert(on).map(|p| {
                let file = p.file_name().unwrap_or_default().to_string_lossy();
                larp_core::i18n::format(
                    "menu.controls.note.wheel_invert",
                    &[&on_off_text(on), &file],
                )
            })
        }
        ControlRow::VehicleAutoCenter => {
            let mode = match idx {
                0 => mouse::AutoCenterMode::Off,
                1 => mouse::AutoCenterMode::Auto,
                _ => mouse::AutoCenterMode::On,
            };
            mouse::set_vehicle_auto_center_mode(mode).map(|p| {
                let file = p.file_name().unwrap_or_default().to_string_lossy();
                larp_core::i18n::format(
                    "menu.controls.note.auto_center",
                    &[&auto_center_short(mode), &file],
                )
            })
        }
        ControlRow::KeyboardDriving => {
            let on = idx != 0;
            mouse::set_keyboard_driving(on).map(|p| {
                let value = larp_core::i18n::text(if on { "menu.choice.on" } else { "menu.choice.off" });
                let file = p.file_name().unwrap_or_default().to_string_lossy();
                larp_core::i18n::format(
                    "controls.saved.keyboard_driving",
                    &[&value, &file],
                )
            })
        }
        ControlRow::ResetDefaults => match idx {
            1 => mouse::reset_defaults().map(|p| {
                let file = p.file_name().unwrap_or_default().to_string_lossy();
                larp_core::i18n::format("menu.controls.note.reset", &[&file])
            }),
            _ => return,
        },
        ControlRow::Bind(_) => return,
    };
    match res {
        Ok(msg) => {
            println!("controls       menu: {msg}");
            s.menu.note = Some(msg);
        }
        Err(e) => {
            s.menu.note = Some(larp_core::i18n::format(
                "menu.controls.note.save_failed",
                &[&e],
            ));
        }
    }
}

/// Changes keyboard driving from either menu style. The hook reads this
/// preference at title startup, so the row is marked as restart-required.
pub(super) fn set_keyboard_driving(s: &mut State, on: bool) {
    apply_control_edit(s, ControlRow::KeyboardDriving, usize::from(on));
}

fn act_on_controls(s: &mut State, act: u32) {
    let rows = control_rows();
    let at = s.menu.cursor[TAB_CONTROLS].min(rows.len().saturating_sub(1));
    let Some(&cur) = rows.get(at) else { return };
    s.menu.note = None;

    if let Some(e) = s.menu.edit {
        let n = control_choice_count(cur);
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            apply_control_edit(s, cur, e);
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }

    if act & UP != 0 {
        s.menu.cursor[TAB_CONTROLS] = (at + rows.len() - 1) % rows.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[TAB_CONTROLS] = (at + 1) % rows.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = page_step(TAB_CONTROLS, false);
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = page_step(TAB_CONTROLS, true);
    } else if act & CONFIRM != 0 {
        match cur {
            ControlRow::Enabled if mouse::controls_mode() == mouse::ControlsMode::Pad => {
                s.menu.note =
                    Some(larp_core::i18n::text("menu.controls.note.fixed_pad").to_owned());
            }
            ControlRow::Bind(control_idx) => {
                mouse::set_capturing_rebind(true);
                s.menu.rebind = Some(Rebind {
                    control_idx,
                    wait_release: true,
                });
                s.menu.note =
                    Some(larp_core::i18n::text("menu.controls.note.press_key").to_owned());
            }
            _ => {
                s.menu.edit = Some(control_current_edit_idx(cur));
            }
        }
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_cursor_in_view(s);
}

/// The file's value of option `o` becomes `to`: written to the file at
/// once, and given to the title at once or at the next start.
pub(super) fn change(s: &mut State, o: usize, to: Pick) {
    let opt = &mut s.opts[o];
    if opt.wanted == to {
        return;
    }
    let (was, def) = (opt.text(opt.wanted), opt.def);
    opt.wanted = to;
    let text = to.map_or("default", |i| def.choices[i].text);
    s.file.set(def.key, text, def.page);
    let saved = match save(&s.path, &s.file.text()) {
        Ok(()) => format!("written to {}", s.path.display()),
        Err(e) => format!("not written to {} ({e})", s.path.display()),
    };
    let opt = &mut s.opts[o];
    let when = opt.when(s.live);
    if opt.env.is_some() && env_overridable(def, when) {
        // The menu's value is right for this run: `written` must hand it to
        // the title, not the variable's value, or the next apply would undo
        // the change. The next start reads the variable again.
        opt.env_overridden = true;
    }
    let when = match when {
        w @ (When::Now | When::Reset) if !def.target.in_block() => {
            opt.running = to;
            super::ours(def.target, to.map(|i| def.choices[i].value));
            if w == When::Now {
                "at once, by the layer"
            } else {
                "at the title's frame reset, which the layer asks for"
            }
            .to_owned()
        }
        w @ (When::Now | When::Reset) => {
            opt.queued = Some(to);
            QUEUED.store(true, std::sync::atomic::Ordering::Release);
            if w == When::Now {
                "at once"
            } else {
                "at once, by the title's frame reset"
            }
            .to_owned()
        }
        When::Start(why) => format!("at the next start ({why})"),
    };
    println!(
        "settings       menu: {} {} -> {}, {when}; {saved}",
        def.key,
        was,
        opt.text(to)
    );
}

/// Words / characters of `text` in lines of at most `width` display columns.
fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut lines = vec![String::new()];
    let mut col = 0usize;
    let mut is_first_word = true;
    for word in text.split_whitespace() {
        let word_w = larp_core::i18n::display_width(word);
        let need_space = usize::from(!is_first_word && col > 0);
        if col > 0 && col + need_space + word_w <= width {
            let line = lines.last_mut().expect("one line at least");
            if need_space > 0 {
                line.push(' ');
                col += 1;
            }
            line.push_str(word);
            col += word_w;
        } else if word_w <= width {
            if col > 0 {
                lines.push(String::new());
            }
            let line = lines.last_mut().expect("one line at least");
            line.push_str(word);
            col = word_w;
        } else {
            // Long CJK run or unspaced token: break on char boundaries by display width.
            if col > 0 && need_space > 0 {
                let first_cw = word.chars().next().map_or(1, larp_core::i18n::char_width);
                if col + 1 + first_cw <= width {
                    lines.last_mut().expect("one line at least").push(' ');
                    col += 1;
                } else {
                    lines.push(String::new());
                    col = 0;
                }
            }
            for ch in word.chars() {
                let cw = larp_core::i18n::char_width(ch);
                if col > 0 && col + cw > width {
                    lines.push(String::new());
                    col = 0;
                }
                lines.last_mut().expect("one line at least").push(ch);
                col += cw;
            }
        }
        is_first_word = false;
    }
    lines
}

fn span(column: u16, text: impl Into<String>, tone: Tone) -> Span {
    Span {
        column,
        text: text.into(),
        tone,
    }
}

/// The column a tag begins at, its last one against [`WHEN_RIGHT`]: tags of
/// different lengths (or scripts) line up on the right.
fn when_at(text: &str) -> u16 {
    WHEN_RIGHT.saturating_sub(larp_core::i18n::display_width(text) as u16)
}

/// `text` in the right column, left out when the row's value would run into
/// it: a long value keeps every column it needs.
fn tag_span(spans: &mut Vec<Span>, text: &str, tone: Tone) {
    let column = when_at(text);
    let value_end = spans
        .iter()
        .filter(|sp| sp.column == VALUE_AT)
        .map(|sp| VALUE_AT + larp_core::i18n::display_width(&sp.text) as u16)
        .max();
    if value_end.is_none_or(|end| end + 1 <= column) {
        spans.push(span(column, text, tone));
    }
}

fn row(band: Band, spans: Vec<Span>) -> Row {
    Row { band, spans }
}

fn rule() -> Row {
    row(Band::Rule, Vec::new())
}

fn when_text(when: When) -> (&'static str, Tone) {
    match when {
        When::Now => (larp_core::i18n::text("menu.when.now"), Tone::Now),
        When::Reset => (larp_core::i18n::text("menu.when.reset"), Tone::Now),
        When::Start(_) => (larp_core::i18n::text("menu.when.start"), Tone::Later),
    }
}

pub(super) fn setting_label(def: &larp_game::settings::Setting) -> &str {
    let key = format!("setting.{}.label", def.key);
    larp_core::i18n::lookup(&key).unwrap_or(def.label)
}

pub(super) fn setting_about(def: &larp_game::settings::Setting) -> &str {
    let key = format!("setting.{}.about", def.key);
    larp_core::i18n::lookup(&key).unwrap_or(def.about)
}

fn page_name(page: usize) -> &'static str {
    match page {
        TAB_PICTURE => larp_core::i18n::text("menu.page.picture"),
        TAB_CONTROLS => larp_core::i18n::lookup("menu.page.controls").unwrap_or("Controls"),
        TAB_MFG => larp_core::i18n::lookup("menu.page.mfg").unwrap_or("MFG"),
        _ => larp_core::i18n::text("menu.page.untested"),
    }
}

/// The widest gap between two tabs, used when the names fit beside the title.
const TAB_GAP: u16 = 4;

/// Where the page tabs sit on the title: beside it when the whole names fit
/// with some gap (the widest that fits preferred), else on a row of their own
/// under it, at the panel's text edge.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct TabLayout {
    own_row: bool,
    start: u16,
    gap: u16,
}

fn tab_layout(title_end: u16, widths: &[u16]) -> TabLayout {
    let gaps = widths.len().saturating_sub(1) as u16;
    let total: u16 = widths.iter().sum();
    // One column is the least between two tabs: the renderer clips a span to
    // one column short of the next, so touching spans would end in "..".
    for gap in (1..=TAB_GAP).rev() {
        let span = total + gap * gaps;
        if span <= WHEN_RIGHT && WHEN_RIGHT - span > title_end {
            return TabLayout {
                own_row: false,
                start: WHEN_RIGHT - span,
                gap,
            };
        }
    }
    let gap = if gaps == 0 {
        0
    } else {
        (WHEN_RIGHT - TEXT_AT)
            .saturating_sub(total)
            .checked_div(gaps)
            .unwrap_or(0)
            .min(TAB_GAP)
            .max(1)
    };
    TabLayout {
        own_row: true,
        start: TEXT_AT,
        gap,
    }
}

/// The title row, and the page tabs beside it. Every tab shows its whole name:
/// the gaps between them compress as far as they must, and when the title and
/// the names still cannot share a row (long translations, the doubled title)
/// the tabs take a row of their own rather than lose a character.
fn title_rows(page: usize) -> Vec<Row> {
    let title = larp_core::i18n::text("menu.title");
    let pages = visible_pages();
    let tabs: Vec<(String, u16, bool)> = pages
        .iter()
        .map(|&p| {
            let name = page_name(p);
            let selected = p == page;
            let text = if selected {
                format!("[{name}]")
            } else {
                format!(" {name} ")
            };
            let width = larp_core::i18n::display_width(&text) as u16;
            (text, width, selected)
        })
        .collect();
    // The title row draws its first span at twice the size.
    let title_end = TEXT_AT + 2 * larp_core::i18n::display_width(&title) as u16;
    let widths: Vec<u16> = tabs.iter().map(|tab| tab.1).collect();
    let layout = tab_layout(title_end, &widths);
    let tone = |selected: bool| if selected { Tone::Value } else { Tone::Dim };
    let mut column = layout.start;
    let mut spans = Vec::new();
    for (text, width, selected) in tabs {
        spans.push(span(column, text, tone(selected)));
        column += width + layout.gap;
    }
    let mut rows = Vec::new();
    if layout.own_row {
        rows.push(row(Band::Title, vec![span(TEXT_AT, title, Tone::Heading)]));
    } else {
        spans.insert(0, span(TEXT_AT, title, Tone::Heading));
    }
    rows.push(row(
        if layout.own_row {
            Band::Plain
        } else {
            Band::Title
        },
        spans,
    ));
    rows
}

/// The localized label / about of a rebind row; the table's English is the fallback.
fn bind_label(m: &mouse::ControlMeta) -> &'static str {
    let key = format!("menu.controls.bind.{}.label", m.key);
    larp_core::i18n::lookup(&key).unwrap_or(m.label)
}

fn bind_about(m: &mouse::ControlMeta) -> &'static str {
    let key = format!("menu.controls.bind.{}.about", m.key);
    larp_core::i18n::lookup(&key).unwrap_or(m.about)
}

/// The display name of a controls profile (`Classic PC (default)` and the like).
fn profile_label(p: mouse::Profile) -> &'static str {
    let key = format!("menu.controls.profile.{}", p.as_str());
    larp_core::i18n::lookup(&key).unwrap_or(p.label())
}

fn on_off_text(on: bool) -> &'static str {
    larp_core::i18n::text(if on { "menu.choice.on" } else { "menu.choice.off" })
}

/// A vehicle auto-center choice, the long form used in the row's value.
fn auto_center_value(idx: usize) -> &'static str {
    match idx {
        0 => larp_core::i18n::text("menu.choice.off"),
        1 => larp_core::i18n::text("menu.controls.value.auto_1_5s"),
        _ => larp_core::i18n::text("menu.choice.on"),
    }
}

/// A vehicle auto-center mode, the short form used in status notes.
fn auto_center_short(mode: mouse::AutoCenterMode) -> &'static str {
    match mode {
        mouse::AutoCenterMode::Auto => larp_core::i18n::text("menu.choice.auto"),
        mouse::AutoCenterMode::On => larp_core::i18n::text("menu.choice.on"),
        mouse::AutoCenterMode::Off => larp_core::i18n::text("menu.choice.off"),
    }
}

/// The right-hand status column, by its stable English tag.
fn tag_text(tag: &'static str) -> &'static str {
    let key = match tag {
        "preset" => "menu.controls.tag.preset",
        "env" => "menu.controls.tag.env",
        "restart" => "menu.controls.tag.restart",
        "rebind" => "menu.controls.tag.rebind",
        "action" => "menu.controls.tag.action",
        "listening" => "menu.controls.tag.listening",
        _ => "menu.controls.tag.now",
    };
    larp_core::i18n::text(key)
}

// ------------------------------------------------------- MFG Unlocker's JSON

/// The loaded external MFG Unlocker's control file, beside the game's exe.
///
/// The unlocker reads this file at its start and then watches it: its patch
/// worker wakes every 100 ms, compares `ftLastWriteTime`, re-reads the file
/// and calls `ConfigureXemfg` (`patcher.cpp`: "watching the control file" /
/// "Live control requested"). So a change made here reaches the unlocker
/// immediately, not at the next start.
///
/// Field timing, from `patcher.cpp`/`xess/d3d12_host.cpp`:
/// - `xemfgDynamic`/`xemfgTargetFps`/`xemfgAllow1x`: the source says "Applies
///   live" (`ControlConfig`); `ConfigureXemfg` calls `SetDynamic` at once.
/// - `followGame`/`mode`/`multiplier`: `StoreControl` bumps the control
///   revision and `ReapplyPendingControl` submits the new DLSS-G options to a
///   running feature; the unlocker's UI restarts frame generation once for
///   this. Restart only if that feature cannot be re-created (the unlocker
///   then raises its own `restartRequired`).
/// - `xemfgStandalone`/`xemfgFrames`: the XeMFG host is reconfigured live; a
///   game that ignores the unlocker's window nudge takes the new switch at its
///   next swap chain (restart), as the unlocker's own notes say.
/// - `vsyncMode`: D3D12 applies the Present interval live, but Vulkan fixes
///   the present mode at swap-chain creation (`overlay_vulkan.cpp`), so a
///   restart is the safe mark.
/// - `reflexFrameLimitFps`: the Reflex control applies it live once the game
///   accepts the update.
const MFG_CONFIG_FILE: &str = "RTXMFG-Universal.json";
/// The unlocker's own override for where that file is (`build_variant.h`).
const MFG_CONFIG_ENV: &str = "RTX_MFG_CONFIG_PATH";

/// The frame-count choices offered here (the unlocker accepts 2x-6x).
const MFG_FRAME_CHOICES: [u32; 5] = [2, 3, 4, 5, 6];
/// The DLSS-G multiplier choices offered for fixed mode.
const MFG_MULTIPLIER_CHOICES: [u32; 5] = [2, 3, 4, 5, 6];
/// The numeric steps of the two FPS rows (0 means unlimited/off).
const MFG_FPS_STEPS: &[u32] =
    &[0, 30, 40, 48, 60, 72, 90, 120, 144, 165, 180, 240, 360, 480, 600, 1000];
/// V-Sync: Game and Off; On (2) is an older saved value the unlocker treats as Game.
const MFG_VSYNC_CHOICES: [u32; 2] = [0, 1];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MfgMode {
    Follow,
    Dynamic,
    Fixed,
}

/// The unlocker's settings as its JSON has them (defaults are its own).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MfgSettings {
    /// `xemfgStandalone`: XeMFG standalone frame generation.
    standalone: bool,
    /// `xemfgFrames` (2-6), or `None` when the file leaves it unset.
    frames: Option<u32>,
    /// `xemfgDynamic`: XeMFG's Dynamic MFG.
    dynamic: bool,
    /// `xemfgTargetFps`, 0 = just under the display refresh rate.
    target_fps: u32,
    /// `xemfgAllow1x`.
    allow_1x: bool,
    /// `followGame`.
    follow_game: bool,
    /// `mode` is "dynamic" (and `followGame` is off).
    mode_dynamic: bool,
    /// DLSS-G `multiplier` (1-6).
    multiplier: u32,
    /// `vsyncMode`: 0 game, 1 off, 2 on (legacy).
    vsync: u32,
    /// `reflexFrameLimitFps`, 0 = off.
    reflex_limit: u32,
}

impl Default for MfgSettings {
    fn default() -> Self {
        // The unlocker's own defaults (ControlConfig): follow, 2x, no limits.
        Self {
            standalone: false,
            frames: None,
            dynamic: false,
            target_fps: 0,
            allow_1x: true,
            follow_game: true,
            mode_dynamic: false,
            multiplier: 2,
            vsync: 0,
            reflex_limit: 0,
        }
    }
}

fn mfg_mode(mfg: &MfgSettings) -> MfgMode {
    if mfg.follow_game {
        MfgMode::Follow
    } else if mfg.mode_dynamic {
        MfgMode::Dynamic
    } else {
        MfgMode::Fixed
    }
}

/// Whether the MFG page is shown: the unlocker was asked for and its external
/// `mfg\winmm.dll` really loaded (the built-in unlocker has no JSON).
fn mfg_page_shown() -> bool {
    larp_gpu::mfg::enabled() && larp_gpu::mfg::external_loaded()
}

fn mfg_config_path() -> Option<std::path::PathBuf> {
    let dir = std::env::current_exe().ok()?.parent()?.to_path_buf();
    match std::env::var_os(MFG_CONFIG_ENV).filter(|v| !v.is_empty()) {
        Some(explicit) => {
            let path = std::path::PathBuf::from(explicit);
            Some(if path.is_absolute() { path } else { dir.join(path) })
        }
        None => Some(dir.join(MFG_CONFIG_FILE)),
    }
}

fn mfg_settings() -> MfgSettings {
    mfg_config_path().map_or_else(MfgSettings::default, |path| mfg_settings_at(&path))
}

fn mfg_settings_at(path: &std::path::Path) -> MfgSettings {
    let Ok(text) = std::fs::read_to_string(path) else {
        return MfgSettings::default();
    };
    MfgSettings {
        standalone: json_flag(&text, "xemfgStandalone", false),
        frames: json_u32(&text, "xemfgFrames").filter(|frames| (2..=6).contains(frames)),
        dynamic: json_flag(&text, "xemfgDynamic", false),
        target_fps: json_u32(&text, "xemfgTargetFps")
            .filter(|fps| *fps <= 1000)
            .unwrap_or(0),
        allow_1x: json_flag(&text, "xemfgAllow1x", true),
        follow_game: json_bool(&text, "followGame", true),
        mode_dynamic: json_str(&text, "mode") == Some("dynamic"),
        multiplier: json_u32(&text, "multiplier")
            .filter(|multiplier| (1..=6).contains(multiplier))
            .unwrap_or(2),
        vsync: json_u32(&text, "vsyncMode")
            .filter(|mode| *mode <= 2)
            .unwrap_or(0),
        reflex_limit: json_u32(&text, "reflexFrameLimitFps")
            .filter(|fps| *fps <= 1000)
            .unwrap_or(0),
    }
}

/// The end of the JSON string that starts at `quote` (the closing quote).
fn json_string_end(bytes: &[u8], quote: usize) -> Option<usize> {
    let mut at = quote + 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b'"' => return Some(at),
            _ => at += 1,
        }
    }
    None
}

fn json_skip_ws(bytes: &[u8], at: &mut usize) {
    while matches!(bytes.get(*at), Some(b' ' | b'\t' | b'\r' | b'\n')) {
        *at += 1;
    }
}

/// The first non-whitespace byte of a JSON text, a UTF-8 BOM aside.
fn json_start(bytes: &[u8]) -> usize {
    let mut at = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { 3 } else { 0 };
    json_skip_ws(bytes, &mut at);
    at
}

/// The span of the value of a top-level member of a flat JSON object.
fn json_member_span(text: &str, key: &str) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut at = json_start(bytes);
    if bytes.get(at) != Some(&b'{') {
        return None;
    }
    let mut depth = 0usize;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                let end = json_string_end(bytes, at)?;
                if depth == 1 && &text[at + 1..end] == key {
                    let mut colon = end + 1;
                    json_skip_ws(bytes, &mut colon);
                    if bytes.get(colon) == Some(&b':') {
                        let mut value = colon + 1;
                        json_skip_ws(bytes, &mut value);
                        return json_value_span(bytes, value);
                    }
                }
                at = end + 1;
            }
            b'{' | b'[' => {
                depth += 1;
                at += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                at += 1;
            }
            _ => at += 1,
        }
    }
    None
}

fn json_value_span(bytes: &[u8], start: usize) -> Option<(usize, usize)> {
    match bytes.get(start)? {
        b'"' => Some((start, json_string_end(bytes, start)? + 1)),
        b'{' | b'[' => {
            let (open, close) = (bytes[start], if bytes[start] == b'{' { b'}' } else { b']' });
            let mut depth = 0usize;
            let mut at = start;
            while at < bytes.len() {
                match bytes[at] {
                    b'"' => {
                        at = json_string_end(bytes, at)? + 1;
                        continue;
                    }
                    b if b == open => depth += 1,
                    b if b == close => {
                        depth -= 1;
                        if depth == 0 {
                            return Some((start, at + 1));
                        }
                    }
                    _ => {}
                }
                at += 1;
            }
            None
        }
        _ => {
            let mut end = start;
            while let Some(&b) = bytes.get(end) {
                if matches!(b, b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n') {
                    break;
                }
                end += 1;
            }
            (end > start).then_some((start, end))
        }
    }
}

fn json_member_value<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let (start, end) = json_member_span(text, key)?;
    Some(&text[start..end])
}

fn json_flag(text: &str, key: &str, default: bool) -> bool {
    json_member_value(text, key).map_or(default, |value| {
        matches!(value.trim(), "1" | "true" | "\"1\"" | "\"true\"")
    })
}

fn json_bool(text: &str, key: &str, default: bool) -> bool {
    json_member_value(text, key)
        .map_or(default, |value| matches!(value.trim(), "true" | "\"true\""))
}

fn json_u32(text: &str, key: &str) -> Option<u32> {
    json_member_value(text, key)
        .and_then(|value| value.trim().trim_matches('"').parse::<u32>().ok())
}

fn json_str<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    let value = json_member_value(text, key)?.trim();
    value.strip_prefix('"')?.strip_suffix('"')
}

/// One value written into the unlocker's JSON.
#[derive(Clone, Copy, Debug)]
enum MfgValue {
    /// A 0/1 field (`TryParseUnsigned` in the unlocker).
    Flag(bool),
    /// A `true`/`false` field (`followGame`, `TryParseBoolean`).
    Bool(bool),
    /// A number.
    Number(u32),
    /// A JSON string (the mode).
    Text(&'static str),
}

impl MfgValue {
    fn token(self) -> String {
        match self {
            Self::Flag(on) => if on { "1" } else { "0" }.to_owned(),
            Self::Bool(on) => if on { "true" } else { "false" }.to_owned(),
            Self::Number(value) => value.to_string(),
            Self::Text(text) => {
                let text = text.replace('\\', "\\\\").replace('"', "\\\"");
                format!("\"{text}\"")
            }
        }
    }
}

/// `text` with only the given members changed: everything else (unknown
/// fields, `version`, spacing and key order) stays byte for byte.
fn patch_mfg_members(text: &str, members: &[(&str, MfgValue)]) -> Result<String, String> {
    let text = if text.trim().is_empty() { "{}" } else { text };
    let mut replacements: Vec<(usize, usize, String)> = Vec::new();
    let mut missing: Vec<(&str, String)> = Vec::new();
    for &(key, value) in members {
        let token = value.token();
        match json_member_span(text, key) {
            Some((start, end)) => replacements.push((start, end, token)),
            None => missing.push((key, token)),
        }
    }
    let mut out = text.to_owned();
    // From the back, so the earlier spans keep their offsets.
    replacements.sort_by_key(|(start, _, _)| std::cmp::Reverse(*start));
    for (start, end, value) in replacements {
        out.replace_range(start..end, &value);
    }
    if missing.is_empty() {
        Ok(out)
    } else {
        insert_json_members(&out, &missing)
    }
}

/// Adds members just before the object's closing brace, keeping the text as
/// it was (a comma is added only when the last member lacks one).
fn insert_json_members(text: &str, members: &[(&str, String)]) -> Result<String, String> {
    let bytes = text.as_bytes();
    let start = json_start(bytes);
    if bytes.get(start) != Some(&b'{') {
        return Err("not a JSON object".to_owned());
    }
    let mut depth = 0usize;
    let mut close = None;
    let mut at = start;
    while at < bytes.len() {
        match bytes[at] {
            b'"' => {
                at = json_string_end(bytes, at)
                    .ok_or_else(|| "unterminated JSON string".to_owned())?
                    + 1
            }
            b'{' => {
                depth += 1;
                at += 1;
            }
            b'}' => {
                if depth == 0 {
                    return Err("unbalanced JSON object".to_owned());
                }
                depth -= 1;
                if depth == 0 {
                    close = Some(at);
                    break;
                }
                at += 1;
            }
            _ => at += 1,
        }
    }
    let close = close.ok_or_else(|| "unclosed JSON object".to_owned())?;
    // After the last real byte of the object, before any trailing whitespace.
    let insert_at = text[..close]
        .rfind(|c: char| !c.is_whitespace())
        .map_or(start + 1, |last| last + 1);
    let mut added = String::new();
    for (i, (key, value)) in members.iter().enumerate() {
        if i > 0 {
            added.push(',');
        }
        added.push('"');
        added.push_str(key);
        added.push_str("\":");
        added.push_str(value);
    }
    let mut out = String::with_capacity(text.len() + added.len() + 1);
    out.push_str(&text[..insert_at]);
    if !matches!(out.chars().last(), Some('{') | Some(',')) {
        out.push(',');
    }
    out.push_str(&added);
    out.push_str(&text[insert_at..]);
    Ok(out)
}

/// Writes only the given members. The unlocker may rewrite the file at any
/// moment, so read it again right before patching and retry if it changed
/// between that read and the write.
fn write_mfg_members(members: &[(&str, MfgValue)]) -> Result<std::path::PathBuf, String> {
    let path = mfg_config_path().ok_or_else(|| "the game folder is not known".to_owned())?;
    let mut text = read_mfg_text(&path)?;
    for _ in 0..3 {
        let patched = patch_mfg_members(&text, members)?;
        let now = read_mfg_text(&path)?;
        if now == text {
            write_mfg_text(&path, &patched)?;
            return Ok(path);
        }
        text = now;
    }
    let patched = patch_mfg_members(&text, members)?;
    write_mfg_text(&path, &patched)?;
    Ok(path)
}

fn read_mfg_text(path: &std::path::Path) -> Result<String, String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        // The unlocker creates it when it first saves one of its settings.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok("{}".to_owned()),
        Err(e) => Err(e.to_string()),
    }
}

fn write_mfg_text(path: &std::path::Path, text: &str) -> Result<(), String> {
    // Write beside the file and rename it over, so the unlocker's 100 ms
    // reader never sees a half-written control file.
    let tmp = path.with_file_name(format!(
        "{}.larp.tmp",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    if std::fs::write(&tmp, text).is_ok() {
        if std::fs::rename(&tmp, path).is_ok() {
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp);
    }
    std::fs::write(path, text).map_err(|e| e.to_string())
}

// ------------------------------------------------------------- the MFG page

/// Rows of the `MFG` tab, in the order the page shows them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MfgRow {
    Standalone,
    Frames,
    Dynamic,
    TargetFps,
    Allow1x,
    FollowGame,
    Mode,
    Multiplier,
    Vsync,
    ReflexLimit,
}

const MFG_ROWS: [MfgRow; 10] = [
    MfgRow::Standalone,
    MfgRow::Frames,
    MfgRow::Dynamic,
    MfgRow::TargetFps,
    MfgRow::Allow1x,
    MfgRow::FollowGame,
    MfgRow::Mode,
    MfgRow::Multiplier,
    MfgRow::Vsync,
    MfgRow::ReflexLimit,
];

fn nearest_step_idx(steps: &[u32], value: u32) -> usize {
    steps
        .iter()
        .enumerate()
        .min_by_key(|&(_, step)| step.abs_diff(value))
        .map_or(0, |(at, _)| at)
}

fn mode_text(mode: MfgMode) -> &'static str {
    match mode {
        MfgMode::Follow => larp_core::i18n::text("menu.mfg.mode.follow"),
        MfgMode::Dynamic => larp_core::i18n::text("menu.mfg.mode.dynamic"),
        MfgMode::Fixed => larp_core::i18n::text("menu.mfg.mode.fixed"),
    }
}

fn fps_text(fps: u32, zero: &'static str) -> String {
    if fps == 0 {
        larp_core::i18n::text(zero).to_owned()
    } else {
        format!("{fps} fps")
    }
}

impl MfgRow {
    fn label(self) -> &'static str {
        let key = match self {
            Self::Standalone => "menu.controls.mfg_standalone.label",
            Self::Frames => "menu.controls.mfg_frames.label",
            Self::Dynamic => "menu.mfg.dynamic.label",
            Self::TargetFps => "menu.mfg.target_fps.label",
            Self::Allow1x => "menu.mfg.allow_1x.label",
            Self::FollowGame => "menu.mfg.follow_game.label",
            Self::Mode => "menu.mfg.mode.label",
            Self::Multiplier => "menu.mfg.multiplier.label",
            Self::Vsync => "menu.mfg.vsync.label",
            Self::ReflexLimit => "menu.mfg.reflex_limit.label",
        };
        larp_core::i18n::text(key)
    }

    fn about(self) -> &'static str {
        let key = match self {
            Self::Standalone => "menu.controls.mfg_standalone.about",
            Self::Frames => "menu.controls.mfg_frames.about",
            Self::Dynamic => "menu.mfg.dynamic.about",
            Self::TargetFps => "menu.mfg.target_fps.about",
            Self::Allow1x => "menu.mfg.allow_1x.about",
            Self::FollowGame => "menu.mfg.follow_game.about",
            Self::Mode => "menu.mfg.mode.about",
            Self::Multiplier => "menu.mfg.multiplier.about",
            Self::Vsync => "menu.mfg.vsync.about",
            Self::ReflexLimit => "menu.mfg.reflex_limit.about",
        };
        larp_core::i18n::text(key)
    }

    fn tag(self) -> &'static str {
        match self {
            // Vulkan fixes its present mode at swap-chain creation
            // (`overlay_vulkan.cpp`), so a restart is the safe mark.
            Self::Vsync => "restart",
            _ => "now",
        }
    }

    fn value(self, mfg: &MfgSettings) -> String {
        match self {
            Self::Standalone => on_off_text(mfg.standalone).to_owned(),
            Self::Frames => mfg.frames.map_or_else(
                || larp_core::i18n::text("menu.choice.auto").to_owned(),
                |frames| format!("{frames}x"),
            ),
            Self::Dynamic => on_off_text(mfg.dynamic).to_owned(),
            Self::TargetFps => fps_text(mfg.target_fps, "menu.mfg.fps.unlimited"),
            Self::Allow1x => on_off_text(mfg.allow_1x).to_owned(),
            Self::FollowGame => on_off_text(mfg.follow_game).to_owned(),
            Self::Mode => mode_text(mfg_mode(mfg)).to_owned(),
            Self::Multiplier => {
                if mfg.multiplier <= 1 {
                    larp_core::i18n::text("menu.choice.off").to_owned()
                } else {
                    format!("{}x", mfg.multiplier)
                }
            }
            Self::Vsync => match mfg.vsync {
                1 => larp_core::i18n::text("menu.mfg.vsync.off").to_owned(),
                2 => larp_core::i18n::text("menu.mfg.vsync.on").to_owned(),
                _ => larp_core::i18n::text("menu.mfg.vsync.game").to_owned(),
            },
            Self::ReflexLimit => fps_text(mfg.reflex_limit, "menu.choice.off"),
        }
    }

    fn choice_count(self) -> usize {
        match self {
            Self::Standalone | Self::Dynamic | Self::Allow1x | Self::FollowGame | Self::Vsync => 2,
            Self::Frames => MFG_FRAME_CHOICES.len(),
            Self::TargetFps | Self::ReflexLimit => MFG_FPS_STEPS.len(),
            Self::Mode => 3,
            Self::Multiplier => MFG_MULTIPLIER_CHOICES.len(),
        }
    }

    fn current_idx(self, mfg: &MfgSettings) -> usize {
        match self {
            Self::Standalone => usize::from(mfg.standalone),
            Self::Frames => mfg
                .frames
                .and_then(|frames| MFG_FRAME_CHOICES.iter().position(|&choice| choice == frames))
                .unwrap_or(0),
            Self::Dynamic => usize::from(mfg.dynamic),
            Self::TargetFps => nearest_step_idx(MFG_FPS_STEPS, mfg.target_fps),
            Self::Allow1x => usize::from(mfg.allow_1x),
            Self::FollowGame => usize::from(mfg.follow_game),
            Self::Mode => match mfg_mode(mfg) {
                MfgMode::Follow => 0,
                MfgMode::Dynamic => 1,
                MfgMode::Fixed => 2,
            },
            Self::Multiplier => MFG_MULTIPLIER_CHOICES
                .iter()
                .position(|&choice| choice == mfg.multiplier)
                .unwrap_or(0),
            Self::Vsync => MFG_VSYNC_CHOICES
                .iter()
                .position(|&choice| choice == mfg.vsync)
                .unwrap_or(0),
            Self::ReflexLimit => nearest_step_idx(MFG_FPS_STEPS, mfg.reflex_limit),
        }
    }

    fn choice_text(self, idx: usize) -> String {
        match self {
            Self::Standalone | Self::Dynamic | Self::Allow1x | Self::FollowGame => {
                on_off_text(idx != 0).to_owned()
            }
            Self::Frames => {
                format!("{}x", MFG_FRAME_CHOICES[idx.min(MFG_FRAME_CHOICES.len() - 1)])
            }
            Self::TargetFps => fps_text(
                MFG_FPS_STEPS[idx.min(MFG_FPS_STEPS.len() - 1)],
                "menu.mfg.fps.unlimited",
            ),
            Self::Mode => match idx {
                0 => mode_text(MfgMode::Follow).to_owned(),
                1 => mode_text(MfgMode::Dynamic).to_owned(),
                _ => mode_text(MfgMode::Fixed).to_owned(),
            },
            Self::Multiplier => format!(
                "{}x",
                MFG_MULTIPLIER_CHOICES[idx.min(MFG_MULTIPLIER_CHOICES.len() - 1)]
            ),
            Self::Vsync => match MFG_VSYNC_CHOICES[idx.min(MFG_VSYNC_CHOICES.len() - 1)] {
                1 => larp_core::i18n::text("menu.mfg.vsync.off").to_owned(),
                _ => larp_core::i18n::text("menu.mfg.vsync.game").to_owned(),
            },
            Self::ReflexLimit => fps_text(
                MFG_FPS_STEPS[idx.min(MFG_FPS_STEPS.len() - 1)],
                "menu.choice.off",
            ),
        }
    }

    /// The JSON members this row's choice rewrites. The mode-related rows also
    /// keep `followGame` and `mode` consistent: the unlocker's parser rejects
    /// `mode:"follow"` while `followGame` is false.
    fn changes(self, idx: usize) -> Vec<(&'static str, MfgValue)> {
        match self {
            Self::Standalone => vec![("xemfgStandalone", MfgValue::Flag(idx != 0))],
            Self::Frames => vec![(
                "xemfgFrames",
                MfgValue::Number(MFG_FRAME_CHOICES[idx.min(MFG_FRAME_CHOICES.len() - 1)]),
            )],
            Self::Dynamic => vec![("xemfgDynamic", MfgValue::Flag(idx != 0))],
            Self::TargetFps => vec![(
                "xemfgTargetFps",
                MfgValue::Number(MFG_FPS_STEPS[idx.min(MFG_FPS_STEPS.len() - 1)]),
            )],
            Self::Allow1x => vec![("xemfgAllow1x", MfgValue::Flag(idx != 0))],
            Self::FollowGame => {
                if idx == 0 {
                    vec![
                        ("followGame", MfgValue::Bool(false)),
                        ("mode", MfgValue::Text("fixed")),
                    ]
                } else {
                    vec![
                        ("followGame", MfgValue::Bool(true)),
                        ("mode", MfgValue::Text("follow")),
                    ]
                }
            }
            Self::Mode => match idx {
                0 => vec![
                    ("followGame", MfgValue::Bool(true)),
                    ("mode", MfgValue::Text("follow")),
                ],
                1 => vec![
                    ("followGame", MfgValue::Bool(false)),
                    ("mode", MfgValue::Text("dynamic")),
                ],
                _ => vec![
                    ("followGame", MfgValue::Bool(false)),
                    ("mode", MfgValue::Text("fixed")),
                ],
            },
            Self::Multiplier => vec![
                (
                    "multiplier",
                    MfgValue::Number(
                        MFG_MULTIPLIER_CHOICES[idx.min(MFG_MULTIPLIER_CHOICES.len() - 1)],
                    ),
                ),
                ("followGame", MfgValue::Bool(false)),
                ("mode", MfgValue::Text("fixed")),
            ],
            Self::Vsync => vec![(
                "vsyncMode",
                MfgValue::Number(MFG_VSYNC_CHOICES[idx.min(MFG_VSYNC_CHOICES.len() - 1)]),
            )],
            Self::ReflexLimit => vec![(
                "reflexFrameLimitFps",
                MfgValue::Number(MFG_FPS_STEPS[idx.min(MFG_FPS_STEPS.len() - 1)]),
            )],
        }
    }
}

fn control_row_info(item: ControlRow) -> (&'static str, String, &'static str, &'static str) {
    match item {
        ControlRow::Profile => (
            larp_core::i18n::text("menu.controls.profile.label"),
            profile_label(mouse::profile()).to_owned(),
            "preset",
            larp_core::i18n::text("menu.controls.profile.about"),
        ),
        ControlRow::Enabled => (
            larp_core::i18n::text("menu.controls.enabled.label"),
            on_off_text(mouse::live_enabled()).to_owned(),
            if mouse::controls_mode() == mouse::ControlsMode::Pad {
                "env"
            } else {
                "now"
            },
            larp_core::i18n::text("menu.controls.enabled.about"),
        ),
        ControlRow::Sensitivity => (
            larp_core::i18n::text("menu.controls.sensitivity.label"),
            format!("{:.2}", mouse::look_sensitivity()),
            "now",
            larp_core::i18n::text("menu.controls.sensitivity.about"),
        ),
        ControlRow::InvertY => (
            larp_core::i18n::text("menu.controls.invert_y.label"),
            on_off_text(mouse::look_invert_y()).to_owned(),
            "now",
            larp_core::i18n::text("menu.controls.invert_y.about"),
        ),
        ControlRow::WheelInvert => (
            larp_core::i18n::text("menu.controls.wheel_invert.label"),
            on_off_text(mouse::wheel_invert()).to_owned(),
            "now",
            larp_core::i18n::text("menu.controls.wheel_invert.about"),
        ),
        ControlRow::VehicleAutoCenter => (
            larp_core::i18n::text("menu.controls.vehicle_auto_center.label"),
            auto_center_value(match mouse::vehicle_auto_center_mode() {
                mouse::AutoCenterMode::Off => 0,
                mouse::AutoCenterMode::Auto => 1,
                mouse::AutoCenterMode::On => 2,
            })
            .to_owned(),
            if crate::vehicle::auto_center_hook_active() {
                "now"
            } else {
                "restart"
            },
            larp_core::i18n::text("menu.controls.vehicle_auto_center.about"),
        ),
        ControlRow::KeyboardDriving => (
            larp_core::i18n::text("controls.keyboard_driving.label"),
            larp_core::i18n::text(if mouse::keyboard_driving_wanted() { "menu.choice.on" } else { "menu.choice.off" }).to_owned(),
            if mouse::keyboard_driving_wanted() == crate::vehicle::keyboard_driving() {
                "now"
            } else {
                "restart"
            },
            larp_core::i18n::text("controls.about.keyboard_driving"),
        ),
        ControlRow::Bind(i) => {
            let m = mouse::CONTROLS[i];
            (bind_label(&m), mouse::format_binding(m.key), "rebind", bind_about(&m))
        }
        ControlRow::ResetDefaults => (
            larp_core::i18n::text("menu.controls.reset.label"),
            larp_core::i18n::text("menu.controls.value.choose").to_owned(),
            "action",
            larp_core::i18n::text("menu.controls.reset.about"),
        ),
    }
}

fn show_controls(s: &State) {
    let list = control_rows();
    let at = s.menu.cursor[TAB_CONTROLS].min(list.len().saturating_sub(1));
    let top = s.menu.top[TAB_CONTROLS];
    let mut rows = Vec::new();
    rows.extend(title_rows(TAB_CONTROLS));
    // The position in the list against the right edge, as the other pages.
    let count = format!("{}/{}", at + 1, list.len());
    let count_at = (COLUMNS - 2).saturating_sub(larp_core::i18n::display_width(&count) as u16);
    rows.push(row(
        Band::Plain,
        vec![
            span(
                TEXT_AT,
                larp_core::i18n::text("menu.controls.about_page"),
                Tone::Dim,
            ),
            span(count_at, count, Tone::Dim),
        ],
    ));
    rows.push(rule());

    for slot in 0..VISIBLE {
        let Some(&item) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        let (label, value, tag, _) = control_row_info(item);
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, label, label_tone)];
        let tag_tone = match tag {
            "env" => Tone::Fixed,
            "restart" => Tone::Later,
            _ => Tone::Now,
        };
        if selected && s.menu.rebind.is_some() {
            spans.push(span(
                VALUE_AT,
                larp_core::i18n::text("menu.controls.press_key"),
                Tone::Later,
            ));
            tag_span(&mut spans, tag_text("listening"), Tone::Later);
        } else if selected && let Some(e) = s.menu.edit {
            spans.push(span(
                VALUE_AT,
                format!("< {} >", control_edit_choice_text(item, e)),
                Tone::Value,
            ));
            tag_span(&mut spans, tag_text(tag), tag_tone);
        } else {
            spans.push(span(VALUE_AT, value, Tone::Value));
            tag_span(&mut spans, tag_text(tag), tag_tone);
        }
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }

    rows.push(rule());
    let selected_about = list
        .get(at)
        .map(|&item| control_row_info(item).3)
        .unwrap_or("");
    let mut about = wrap(selected_about, WRAP);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(TEXT_AT, line, Tone::Text)]));
    }

    let effect_text = if s.menu.rebind.is_some() {
        larp_core::i18n::text("menu.controls.effect.rebind").to_owned()
    } else if let Some(ControlRow::Bind(i)) = list.get(at).copied() {
        larp_core::i18n::format(
            "menu.controls.effect.default",
            &[&mouse::CONTROLS[i].default_text],
        )
    } else {
        larp_core::i18n::text("menu.controls.effect.applies").to_owned()
    };
    let mut effect = wrap(&effect_text, WRAP);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(
            Band::Plain,
            vec![span(
                1,
                line,
                if s.menu.rebind.is_some() {
                    Tone::Later
                } else {
                    Tone::Now
                },
            )],
        ));
    }

    let max_status = WRAP;
    let mut status = s.menu.note.clone().unwrap_or_else(|| {
        larp_core::i18n::format(
            "menu.controls.file",
            &[&mouse::controls_path().display()],
        )
    });
    if status.len() > max_status {
        let keep = max_status.saturating_sub(3);
        let tail: String = status
            .chars()
            .rev()
            .take(keep)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        status = format!("...{tail}");
    }
    rows.push(row(Band::Plain, vec![span(TEXT_AT, status, Tone::Later)]));
    rows.push(rule());
    let hints = if s.menu.rebind.is_some() {
        larp_core::i18n::text("menu.controls.hint.rebind")
    } else if s.menu.edit.is_some() {
        larp_core::i18n::text("menu.controls.hint.edit")
    } else {
        larp_core::i18n::text("menu.controls.hint.browse")
    };
    rows.push(row(Band::Plain, vec![span(TEXT_AT, hints, Tone::Dim)]));
    overlay::show(Panel {
        columns: COLUMNS,
        rows,
    });
}

fn apply_mfg_edit(s: &mut State, row: MfgRow, idx: usize) {
    let value = row.choice_text(idx);
    match write_mfg_members(&row.changes(idx)) {
        Ok(path) => {
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            let msg = larp_core::i18n::format("menu.controls.note.mfg", &[&value, &file]);
            println!("settings       menu: {msg}");
            s.menu.note = Some(msg);
        }
        Err(e) => {
            s.menu.note = Some(larp_core::i18n::format(
                "menu.controls.note.mfg_failed",
                &[&e],
            ));
        }
    }
}

fn act_on_mfg(s: &mut State, act: u32) {
    let at = s.menu.cursor[TAB_MFG].min(MFG_ROWS.len() - 1);
    let row = MFG_ROWS[at];
    s.menu.note = None;
    if let Some(e) = s.menu.edit {
        let n = row.choice_count();
        if act & (UP | LEFT) != 0 {
            s.menu.edit = Some((e + n - 1) % n);
        } else if act & (DOWN | RIGHT) != 0 {
            s.menu.edit = Some((e + 1) % n);
        } else if act & CONFIRM != 0 {
            s.menu.edit = None;
            apply_mfg_edit(s, row, e);
        } else if act & BACK != 0 {
            s.menu.edit = None;
        }
        return;
    }
    if act & UP != 0 {
        s.menu.cursor[TAB_MFG] = (at + MFG_ROWS.len() - 1) % MFG_ROWS.len();
    } else if act & DOWN != 0 {
        s.menu.cursor[TAB_MFG] = (at + 1) % MFG_ROWS.len();
    } else if act & (LEFT | PREV_PAGE) != 0 {
        s.menu.page = page_step(TAB_MFG, false);
    } else if act & (RIGHT | NEXT_PAGE) != 0 {
        s.menu.page = page_step(TAB_MFG, true);
    } else if act & CONFIRM != 0 {
        s.menu.edit = Some(row.current_idx(&mfg_settings()));
    } else if act & BACK != 0 {
        close(s);
        return;
    }
    keep_cursor_in_view(s);
}

fn show_mfg(s: &State) {
    let mfg = mfg_settings();
    let at = s.menu.cursor[TAB_MFG].min(MFG_ROWS.len() - 1);
    let mut rows = Vec::new();
    rows.extend(title_rows(TAB_MFG));
    // The position in the list against the right edge, as the other pages.
    let count = format!("{}/{}", at + 1, MFG_ROWS.len());
    let count_at = (COLUMNS - 2).saturating_sub(larp_core::i18n::display_width(&count) as u16);
    rows.push(row(
        Band::Plain,
        vec![
            span(TEXT_AT, larp_core::i18n::text("menu.mfg.about_page"), Tone::Dim),
            span(count_at, count, Tone::Dim),
        ],
    ));
    rows.push(rule());
    // As many rows as the other pages' list, so the panel keeps their size.
    for slot in 0..VISIBLE {
        let Some(&item) = MFG_ROWS.get(slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = slot == at;
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, item.label(), label_tone)];
        let tag = item.tag();
        let tag_tone = if tag == "restart" { Tone::Later } else { Tone::Now };
        if selected && let Some(e) = s.menu.edit {
            spans.push(span(
                VALUE_AT,
                format!("< {} >", item.choice_text(e)),
                Tone::Value,
            ));
            tag_span(&mut spans, tag_text(tag), tag_tone);
        } else {
            spans.push(span(VALUE_AT, item.value(&mfg), Tone::Value));
            tag_span(&mut spans, tag_text(tag), tag_tone);
        }
        rows.push(row(
            if selected { Band::Selected } else { Band::Plain },
            spans,
        ));
    }
    rows.push(rule());
    let selected = MFG_ROWS[at];
    let mut about = wrap(selected.about(), WRAP);
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(TEXT_AT, line, Tone::Text)]));
    }
    // The other pages' effect rows, so the panel's height matches theirs.
    for _ in 0..EFFECT_ROWS {
        rows.push(row(Band::Plain, Vec::new()));
    }
    let max_status = WRAP;
    let mut status = s.menu.note.clone().unwrap_or_else(|| {
        mfg_config_path()
            .map(|path| larp_core::i18n::format("menu.controls.file", &[&path.display()]))
            .unwrap_or_default()
    });
    if status.len() > max_status {
        let keep = max_status.saturating_sub(3);
        let tail: String = status
            .chars()
            .rev()
            .take(keep)
            .collect::<Vec<_>>()
            .into_iter()
            .rev()
            .collect();
        status = format!("...{tail}");
    }
    rows.push(row(Band::Plain, vec![span(TEXT_AT, status, Tone::Later)]));
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        larp_core::i18n::text("menu.mfg.hint.edit")
    } else {
        larp_core::i18n::text("menu.mfg.hint.browse")
    };
    rows.push(row(Band::Plain, vec![span(TEXT_AT, hints, Tone::Dim)]));
    overlay::show(Panel {
        columns: COLUMNS,
        rows,
    });
}

/// The menu as it stands, shown from the next present: the new look, or
/// the classic panel if it is chosen or the new look cannot be painted.
fn show(s: &State) {
    if !classic(s) && super::look::show(s) {
        return;
    }
    show_classic(s);
}

/// The classic panel for the menu as it stands.
fn show_classic(s: &State) {
    let page = s.menu.page;
    if page == TAB_CONTROLS {
        show_controls(s);
        return;
    }
    if page == TAB_MFG {
        show_mfg(s);
        return;
    }
    let list = on_page(s, page);
    let at = s.menu.cursor[page].min(list.len().saturating_sub(1));
    let top = s.menu.top[page];
    let mut rows = Vec::new();
    rows.extend(title_rows(page));
    let about_page = match page {
        TAB_PICTURE => larp_core::i18n::text("menu.page_about.picture"),
        _ => larp_core::i18n::text("menu.page_about.untested"),
    };
    // The position in the list against the right edge; the carets say the
    // list runs past the rows shown.
    let count = match (top > 0, top + VISIBLE < list.len()) {
        (true, true) => format!("^ {}/{} v", at + 1, list.len()),
        (true, false) => format!("^ {}/{}", at + 1, list.len()),
        (false, true) => format!("{}/{} v", at + 1, list.len()),
        (false, false) => format!("{}/{}", at + 1, list.len()),
    };
    let count_at = (COLUMNS - 2).saturating_sub(larp_core::i18n::display_width(&count) as u16);
    rows.push(row(
        Band::Plain,
        vec![span(TEXT_AT, about_page, Tone::Dim), span(count_at, count, Tone::Dim)],
    ));
    rows.push(rule());
    for slot in 0..VISIBLE {
        let Some(&o) = list.get(top + slot) else {
            rows.push(row(Band::Plain, Vec::new()));
            continue;
        };
        let selected = top + slot == at;
        if special(o) {
            let tone = if selected { Tone::Heading } else { Tone::Text };
            let (label, value, when) = match o {
                STYLE_ROW => ("look.menu_style.label", "look.menu_style.classic", "menu.when.now"),
                EXPORT_ROW => ("look.share.export.label", "look.share.export.value", "menu.when.now"),
                _ => ("look.share.import.label", "look.share.import.value", "menu.when.now"),
            };
            let mut spans = vec![
                span(LABEL_AT, larp_core::i18n::text(label), tone),
                span(VALUE_AT, larp_core::i18n::text(value), Tone::Value),
            ];
            tag_span(&mut spans, larp_core::i18n::text(when), Tone::Now);
            rows.push(row(
                if selected { Band::Selected } else { Band::Plain },
                spans,
            ));
            continue;
        }
        let opt = &s.opts[o];
        let label_tone = if selected { Tone::Heading } else { Tone::Text };
        let mut spans = vec![span(LABEL_AT, setting_label(opt.def), label_tone)];
        // An environment variable that F10 cannot override keeps its own
        // value and tag; one it may (the change applies while running) shows
        // the value this run's change made.
        let fixed = opt.env.as_ref().filter(|_| !env_overridable(opt.def, opt.when(s.live)));
        let tag = match (fixed, s.menu.edit.filter(|_| selected)) {
            (Some((text, _)), _) => {
                spans.push(span(VALUE_AT, text.clone(), Tone::Fixed));
                (larp_core::i18n::text("menu.when.env"), Tone::Fixed)
            }
            (None, Some(e)) => {
                spans.push(span(
                    VALUE_AT,
                    format!("< {} >", opt.display_text(pick(e))),
                    Tone::Value,
                ));
                when_text(opt.when(s.live))
            }
            (None, None) => {
                spans.push(span(VALUE_AT, opt.display_text(opt.wanted), Tone::Value));
                when_text(opt.when(s.live))
            }
        };
        tag_span(&mut spans, tag.0, tag.1);
        rows.push(row(
            if selected {
                Band::Selected
            } else {
                Band::Plain
            },
            spans,
        ));
    }
    rows.push(rule());
    let special_row = list.get(at).copied().filter(|&o| special(o));
    let selected = list.get(at).filter(|&&o| !special(o)).map(|&o| &s.opts[o]);
    let mut about = match (selected, special_row) {
        (Some(o), _) => wrap(setting_about(o.def), WRAP),
        (None, Some(STYLE_ROW)) => wrap(larp_core::i18n::text("look.menu_style.about"), WRAP),
        (None, Some(EXPORT_ROW)) => wrap(&larp_core::i18n::format("look.share.export.about", &[&share::FILE_NAME]), WRAP),
        (None, Some(_)) => wrap(larp_core::i18n::text("look.share.import.about"), WRAP),
        (None, None) => Vec::new(),
    };
    about.resize(ABOUT_ROWS, String::new());
    for line in about.into_iter().take(ABOUT_ROWS) {
        rows.push(row(Band::Plain, vec![span(TEXT_AT, line, Tone::Text)]));
    }
    let (effect, effect_tone, state_line) = match selected {
        Some(o) => {
            let when = o.when(s.live);
            match (&o.env, o.def.env) {
                (Some((text, _)), Some(var)) if !env_overridable(o.def, when) => {
                    let key = if matches!(when, When::Start(_)) {
                        "menu.effect.env_start"
                    } else {
                        "menu.effect.env"
                    };
                    (
                        larp_core::i18n::format(key, &[&var, text]),
                        Tone::Fixed,
                        String::new(),
                    )
                }
                (Some((text, _)), Some(var)) => (
                    larp_core::i18n::format("menu.effect.env_now", &[&var, text]),
                    Tone::Fixed,
                    String::new(),
                ),
                _ => {
                    let tone = if matches!(when, When::Now | When::Reset) {
                        Tone::Now
                    } else {
                        Tone::Later
                    };
                    let running = if o.wanted != o.running && !matches!(when, When::Now | When::Reset) {
                        larp_core::i18n::format("menu.status.this_run", &[&o.display_text(o.running)])
                    } else {
                        super::ours_status(o.def.target)
                    };
                    (file::when_localized(when), tone, running)
                }
            }
        }
        None => (String::new(), Tone::Dim, String::new()),
    };
    let mut effect = wrap(&effect, WRAP);
    effect.resize(EFFECT_ROWS, String::new());
    for line in effect.into_iter().take(EFFECT_ROWS) {
        rows.push(row(Band::Plain, vec![span(TEXT_AT, line, effect_tone)]));
    }
    let line = s.menu.note.clone().unwrap_or(state_line);
    rows.push(row(Band::Plain, vec![span(TEXT_AT, line, Tone::Later)]));
    if s.manager.is_none() && selected.is_some_and(|o| o.def.target.in_block()) {
        let last = rows.len() - 1;
        rows[last] = row(
            Band::Plain,
            vec![span(
                1,
                larp_core::i18n::text("menu.status.no_hooks"),
                Tone::Fixed,
            )],
        );
    }
    rows.push(rule());
    let hints = if s.menu.edit.is_some() {
        larp_core::i18n::text("menu.hints.edit")
    } else {
        larp_core::i18n::text("menu.hints.browse")
    };
    rows.push(row(Band::Plain, vec![span(TEXT_AT, hints, Tone::Dim)]));
    overlay::show(Panel {
        columns: COLUMNS,
        rows,
    });
}

#[cfg(test)]
mod locale_tests {
    use super::{COLUMNS, TEXT_AT, VALUE_AT, WHEN_RIGHT, tab_layout, when_at};
    use std::collections::BTreeSet;
    use std::path::Path;

    /// The message keys of a locale file, read the way the build reads it:
    /// only the `"key": "text"` entries inside the `messages` object.
    fn message_keys(locale: &str) -> BTreeSet<String> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("locales")
            .join(locale);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut keys = BTreeSet::new();
        let mut in_messages = false;
        for line in text.lines() {
            if !in_messages {
                if line.contains("\"messages\"") && line.contains('{') {
                    in_messages = true;
                }
                continue;
            }
            let trimmed = line.trim_start();
            if trimmed.starts_with('}') {
                break;
            }
            let Some(after_quote) = trimmed.strip_prefix('"') else {
                continue;
            };
            let Some((key, rest)) = after_quote.split_once("\":") else {
                continue;
            };
            if rest.trim_start().starts_with('"') {
                keys.insert(key.to_owned());
            }
        }
        keys
    }

    /// One message's text from a locale file, read as [`message_keys`] reads
    /// it.
    fn message_text(locale: &str, wanted: &str) -> Option<String> {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("locales")
            .join(locale);
        let text = std::fs::read_to_string(&path)
            .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let mut in_messages = false;
        for line in text.lines() {
            if !in_messages {
                if line.contains("\"messages\"") && line.contains('{') {
                    in_messages = true;
                }
                continue;
            }
            let trimmed = line.trim_start();
            if trimmed.starts_with('}') {
                break;
            }
            let Some(after_quote) = trimmed.strip_prefix('"') else {
                continue;
            };
            let Some((key, rest)) = after_quote.split_once("\":") else {
                continue;
            };
            if key == wanted {
                return rest.trim().strip_prefix('"')?.strip_suffix(',').and_then(|v| v.strip_suffix('"')).map(str::to_owned);
            }
        }
        None
    }

    #[test]
    fn english_and_simplified_chinese_share_every_menu_controls_key() {
        let en = message_keys("en.json");
        let zh = message_keys("zh-CN.json");
        assert_eq!(en, zh, "en.json and zh-CN.json key sets differ");
        assert!(en.contains("menu.page.controls"));
        let controls: Vec<&String> = en
            .iter()
            .filter(|key| key.starts_with("menu.controls."))
            .collect();
        assert!(
            controls.len() > 100,
            "expected the Controls page to be localized, found {} menu.controls keys",
            controls.len()
        );
        for key in controls {
            assert!(zh.contains(key), "zh-CN.json is missing {key}");
        }
    }

    /// The classic panel holds the upscaler's default as "default (DLSS/FSR)"
    /// in a value column of 26: a name long enough to pass it makes the row
    /// drop its when column while the rows around it keep theirs.
    #[test]
    fn the_default_upscaler_value_fits_its_column_in_every_locale() {
        for locale in ["en.json", "zh-CN.json", "zh-TW.json", "de.json", "es.json", "fr.json", "it.json", "pl.json", "pt-BR.json", "ru.json", "tr.json"] {
            let word = message_text(locale, "menu.value.default").unwrap_or_else(|| panic!("{locale}: no menu.value.default"));
            let name = message_text(locale, "menu.default.dlss_or_fsr")
                .unwrap_or_else(|| panic!("{locale}: no menu.default.dlss_or_fsr"));
            let value = larp_core::i18n::display_width(&word) + 3 + larp_core::i18n::display_width(&name);
            assert!(
                value < 26,
                "{locale}: default ({name}) is {value} columns; the value column is 26"
            );
        }
    }

    /// Every tag of the right column ends at the same column, whatever its
    /// length or script, and stays clear of the value column.
    #[test]
    fn every_when_tag_ends_at_the_same_right_edge() {
        for text in [
            "now",
            "now, resets",
            "next start",
            "立即生效",
            "立即生效(重置)",
            "сразу, сброс",
        ] {
            let at = when_at(text);
            assert_eq!(
                at + larp_core::i18n::display_width(text) as u16,
                WHEN_RIGHT,
                "{text}"
            );
            assert!(at >= VALUE_AT + 8, "{text} starts at {at}");
        }
    }

    /// The panel's tags in every locale share that right edge, and none is
    /// left of the value column.
    #[test]
    fn the_when_tags_of_every_locale_share_the_right_edge() {
        for locale in ["en.json", "zh-CN.json", "zh-TW.json", "de.json", "es.json", "fr.json", "it.json", "pl.json", "pt-BR.json", "ru.json", "tr.json"] {
            for key in ["menu.when.now", "menu.when.reset", "menu.when.start", "menu.when.env"] {
                let text = message_text(locale, key).unwrap_or_else(|| panic!("{locale}: no {key}"));
                let at = when_at(&text);
                assert_eq!(
                    at + larp_core::i18n::display_width(&text) as u16,
                    WHEN_RIGHT,
                    "{locale} {key}: {text}"
                );
                assert!(at >= VALUE_AT + 8, "{locale} {key}: {text} starts at {at}");
            }
        }
    }

    /// The title row's tabs: every locale shows all four page names whole.
    /// The gaps between them take the widest value that clears the doubled
    /// title, shrink when they must, and the tabs move to a row of their own
    /// when no gap lets them share the title's row. A tab is never cut and
    /// never runs past the panel's right edge (which the renderer turns into
    /// "..": the untested tab used to end at column 82 and read "未..").
    #[test]
    fn every_locale_shows_every_page_tab_in_full() {
        for locale in ["en.json", "zh-CN.json", "zh-TW.json", "de.json", "es.json", "fr.json", "it.json", "pl.json", "pt-BR.json", "ru.json", "tr.json"] {
            let title = message_text(locale, "menu.title").unwrap_or_else(|| panic!("{locale}: no menu.title"));
            let widths: Vec<u16> = ["picture", "controls", "mfg", "untested"]
                .iter()
                .map(|page| {
                    let key = format!("menu.page.{page}");
                    let name = message_text(locale, &key).unwrap_or_else(|| panic!("{locale}: no {key}"));
                    // The selected tab is bracketed and the rest padded: two columns.
                    larp_core::i18n::display_width(&name) as u16 + 2
                })
                .collect();
            let title_end = TEXT_AT + 2 * larp_core::i18n::display_width(&title) as u16;
            assert!(title_end < COLUMNS, "{locale}: the title ends at {title_end}");
            let layout = tab_layout(title_end, &widths);
            assert!(layout.gap >= 1, "{locale}: no gap would clip the tabs to \"..\"");
            let gaps = widths.len() as u16 - 1;
            let end = layout.start + widths.iter().sum::<u16>() + layout.gap * gaps;
            assert!(
                end <= WHEN_RIGHT,
                "{locale}: the tabs end at {end}, past {WHEN_RIGHT}: {}",
                layout.own_row
            );
            if layout.own_row {
                assert_eq!(layout.start, TEXT_AT, "{locale}: own row starts at the text edge");
            } else {
                assert!(layout.start > title_end, "{locale}: tabs start at {} over the title", layout.start);
            }
        }
    }

    /// The four Chinese tabs beside the title need fewer columns than the bug
    /// code assumed; the longest (bracketed) selected name still ends clear.
    #[test]
    fn the_chinese_tabs_share_the_title_row_with_room_to_spare() {
        // "[画面]" " 控制 " " MFG " "[未知效果]" in display columns.
        let widths = [6, 6, 5, 10];
        let layout = tab_layout(TEXT_AT + 2 * 4, &widths);
        assert!(!layout.own_row, "they fit beside the title");
        assert_eq!(layout.gap, 4, "and need no squeezing");
        let end = layout.start + widths.iter().sum::<u16>() + layout.gap * 3;
        assert_eq!(end, WHEN_RIGHT);
    }

    /// With names as long as Russian's the title and the tabs cannot share a
    /// row; the tabs then take the next one, still ending inside the panel.
    #[test]
    fn long_page_names_take_a_row_of_their_own() {
        // " Картинка ", " Управление ", " MFG ", " Неизвестно " in columns.
        let widths = [18, 20, 5, 20];
        let layout = tab_layout(TEXT_AT + 2 * 18, &widths);
        assert!(layout.own_row);
        assert_eq!(layout.start, TEXT_AT);
        let end = layout.start + widths.iter().sum::<u16>() + layout.gap * 3;
        assert!(end <= WHEN_RIGHT, "the row ends at {end}");
        assert!(layout.gap * 3 < 18, "the gap squeezes to fit: {}", layout.gap);
    }
}

#[cfg(test)]
mod grid_tests {
    use super::{COLUMNS, LABEL_AT, TEXT_AT, VALUE_AT, WHEN_RIGHT, WRAP};

    /// The classic panel's text grid: the title, the list's labels and every
    /// line under them start at one column, wrapped lines stop two columns
    /// short of the panel's edge, and the tags end two columns short of it.
    #[test]
    fn the_text_grid_shares_its_edges() {
        assert_eq!(LABEL_AT, TEXT_AT, "labels start at the text edge");
        assert_eq!(TEXT_AT + WRAP as u16 + 2, COLUMNS, "wrapped lines end clear");
        assert_eq!(WHEN_RIGHT + 2, COLUMNS, "tags end clear");
        assert!(TEXT_AT < VALUE_AT && VALUE_AT < WHEN_RIGHT);
    }
}

#[cfg(test)]
mod env_override_tests {
    use super::*;

    fn setting(key: &str) -> &'static larp_game::settings::Setting {
        larp_game::settings::SETTINGS.iter().find(|s| s.key == key).unwrap_or_else(|| panic!("{key}"))
    }

    /// An option the environment named is editable in F10 only where the
    /// change lands while the title runs; a start-only option stays fixed,
    /// since the same variable would override the file again next start.
    #[test]
    fn an_environment_option_is_editable_only_where_the_change_applies_now() {
        for key in [
            "language",
            "frame_rate",
            "upscaler_sharpening",
            "hud_placement",
            "hud_scale",
            "exposure",
            "frame_generation",
            "frame_generator",
            "reflex",
            "texture_detail",
            "first_person",
        ] {
            let s = setting(key);
            assert!(s.env.is_some(), "{key} must name its variable");
            assert!(env_overridable(s, When::Now), "{key} applies while the title runs");
        }
        for key in ["resolution", "upscaler", "upscaler_mode", "nvapi_cvv"] {
            let s = setting(key);
            assert!(s.env.is_some(), "{key} must name its variable");
            assert!(!env_overridable(s, When::Now), "{key} must stay fixed by its variable");
            assert!(!env_overridable(s, When::Start("x")), "{key}");
        }
        // The runtime path can be missing even for a Now option: the title's
        // settings manager not hooked, or the experimental HUD reset absent.
        assert!(!env_overridable(setting("frame_rate"), When::Start("no hook")));
        assert!(!env_overridable(setting("hud_placement"), When::Start("no reset")));
        assert!(env_overridable(setting("hud_placement"), When::Reset));
    }

    /// A variable's value must not win back the title's next apply: after the
    /// menu changes an option the variable named, this run writes the menu's
    /// value. The variable fixes the file again only at the next start.
    #[test]
    fn a_menu_change_to_a_variable_bound_option_is_what_this_run_writes() {
        let def = setting("frame_rate");
        let dir = std::env::temp_dir().join(format!("larp-env-override-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        let mut s = super::super::State {
            path: dir.join("settings.ini"),
            file: super::super::file::File::parse(""),
            opts: vec![super::super::Opt {
                def,
                wanted: Some(0),
                running: Some(0),
                queued: None,
                title: None,
                env: Some(("LARP_FRAME_RATE".to_owned(), 30.0)),
                env_overridden: false,
            }],
            menu: Menu::default(),
            manager: None,
            live: true,
            applied: false,
        };
        assert_eq!(s.opts[0].written(), Some(30.0), "the variable fixes 30");
        // 60 frames a second, while the variable says 30.
        change(&mut s, 0, Some(2));
        assert!(s.opts[0].env_overridden);
        assert_eq!(s.opts[0].written(), Some(60.0));
    }
}

#[cfg(test)]
mod mfg_config_tests {
    use super::*;

    /// The unlocker's real file, as generated.
    const SAMPLE: &str = r#"{"followGame":true,"mode":"follow","multiplier":2,"dynamicTargetFrameRate":0,"dlssgPreset":0,"dlssgDefaults":1,"vsyncMode":0,"reflexFrameLimitFps":0,"generatedOnlyDebug":false,"intervalLogging":false,"version":13,"xemfgStandalone":1,"xemfgFrames":2,"xemfgDynamic":0,"xemfgTargetFps":0,"xemfgRounding":1,"xemfgAllow1x":1,"xemfgTargetAsCap":0}"#;

    #[test]
    fn changing_two_settings_keeps_every_other_field_and_version() {
        let patched = patch_mfg_members(
            SAMPLE,
            &[
                ("xemfgStandalone", MfgValue::Flag(false)),
                ("xemfgFrames", MfgValue::Number(4)),
            ],
        )
        .unwrap();
        assert_eq!(
            patched,
            r#"{"followGame":true,"mode":"follow","multiplier":2,"dynamicTargetFrameRate":0,"dlssgPreset":0,"dlssgDefaults":1,"vsyncMode":0,"reflexFrameLimitFps":0,"generatedOnlyDebug":false,"intervalLogging":false,"version":13,"xemfgStandalone":0,"xemfgFrames":4,"xemfgDynamic":0,"xemfgTargetFps":0,"xemfgRounding":1,"xemfgAllow1x":1,"xemfgTargetAsCap":0}"#
        );
        assert_eq!(json_member_value(&patched, "version"), Some("13"));
        assert_eq!(json_member_value(&patched, "followGame"), Some("true"));
        assert_eq!(json_member_value(&patched, "xemfgTargetAsCap"), Some("0"));
    }

    #[test]
    fn one_numeric_setting_changes_and_the_rest_stays_byte_for_byte() {
        let expected = SAMPLE.replace(r#""reflexFrameLimitFps":0"#, r#""reflexFrameLimitFps":120"#);
        assert_eq!(
            patch_mfg_members(SAMPLE, &[("reflexFrameLimitFps", MfgValue::Number(120))]).unwrap(),
            expected
        );
        let expected = SAMPLE.replace(r#""xemfgTargetFps":0"#, r#""xemfgTargetFps":90"#);
        assert_eq!(
            patch_mfg_members(SAMPLE, &[("xemfgTargetFps", MfgValue::Number(90))]).unwrap(),
            expected
        );
        let patched = patch_mfg_members(SAMPLE, &[("xemfgTargetFps", MfgValue::Number(90))]).unwrap();
        assert_eq!(json_member_value(&patched, "version"), Some("13"));
        assert_eq!(json_member_value(&patched, "dlssgDefaults"), Some("1"));
    }

    #[test]
    fn missing_settings_are_added_without_touching_the_rest() {
        assert_eq!(
            patch_mfg_members(
                r#"{"version":13}"#,
                &[
                    ("xemfgStandalone", MfgValue::Flag(true)),
                    ("xemfgFrames", MfgValue::Number(3)),
                ],
            )
            .unwrap(),
            r#"{"version":13,"xemfgStandalone":1,"xemfgFrames":3}"#
        );
        let only = patch_mfg_members(SAMPLE, &[("xemfgStandalone", MfgValue::Flag(false))]).unwrap();
        assert_eq!(json_member_value(&only, "xemfgStandalone"), Some("0"));
        assert_eq!(json_member_value(&only, "xemfgFrames"), Some("2"));
    }

    #[test]
    fn mode_and_follow_game_write_their_json_types_and_leave_the_rest() {
        let patched = patch_mfg_members(
            SAMPLE,
            &[
                ("followGame", MfgValue::Bool(false)),
                ("mode", MfgValue::Text("dynamic")),
            ],
        )
        .unwrap();
        assert_eq!(json_member_value(&patched, "followGame"), Some("false"));
        assert_eq!(json_member_value(&patched, "mode"), Some("\"dynamic\""));
        assert_eq!(json_member_value(&patched, "version"), Some("13"));
        assert_eq!(json_member_value(&patched, "multiplier"), Some("2"));
    }

    #[test]
    fn a_nested_unknown_field_with_the_same_name_is_left_alone() {
        let text = r#"{"version":13,"unknown":{"xemfgFrames":9,"a":[1,2]},"xemfgFrames":2}"#;
        assert_eq!(
            patch_mfg_members(text, &[("xemfgFrames", MfgValue::Number(3))]).unwrap(),
            r#"{"version":13,"unknown":{"xemfgFrames":9,"a":[1,2]},"xemfgFrames":3}"#
        );
    }
}

#[cfg(test)]
mod release_tests {
    use super::*;

    #[test]
    fn keys_still_down_after_the_dialog_keep_the_menu_waiting() {
        let t0 = Instant::now();
        let until = t0 + DIALOG_RELEASE;
        // Enter still down: the wait starts over from now.
        let later = t0 + DIALOG_RELEASE * 2;
        assert_eq!(release_step(until, later, true), Some(later + DIALOG_RELEASE));
        // Nothing down but the time is not up (focus may not be back yet).
        assert_eq!(release_step(until, t0 + Duration::from_millis(10), false), Some(until));
        // Up for the whole time: over.
        assert_eq!(release_step(until, until, false), None);
        // Bounded variant stops extending once SWALLOW_MAX elapses even if a key stays stuck.
        assert_eq!(
            release_step_bounded(t0, until, t0 + SWALLOW_MAX - Duration::from_millis(50), true),
            Some(t0 + SWALLOW_MAX)
        );
        assert_eq!(release_step_bounded(t0, until, t0 + SWALLOW_MAX, true), None);
    }
}

#[cfg(test)]
mod swallow_tests {
    use super::*;

    #[test]
    fn post_close_step_clears_swallow_on_release_and_reports_expiry_when_stuck() {
        let t0 = Instant::now();
        let mut sw = Some(Swallow::start(TOGGLE, 0x3, &[0x79], t0));
        // Held immediately after close: blocks title and keeps swallow armed.
        assert_eq!(post_close_step(&mut sw, TOGGLE, 0x3, &[0x79], t0 + Duration::from_millis(50)), (true, false));
        assert!(sw.is_some());
        // Released cleanly: unblocks title, clears swallow, no expiry warning.
        assert_eq!(post_close_step(&mut sw, 0, 0, &[], t0 + Duration::from_millis(80)), (false, false));
        assert!(sw.is_none());
        // Subsequent polls with no swallow stay unblocked.
        assert_eq!(post_close_step(&mut sw, 0, 0, &[b'W'], t0 + Duration::from_millis(100)), (false, false));

        // Stuck key hitting SWALLOW_MAX: unblocks title, clears swallow, signals expiry.
        let mut stuck = Some(Swallow::start(TOGGLE, 0, &[0x79], t0));
        assert_eq!(post_close_step(&mut stuck, TOGGLE, 0, &[0x79], t0 + SWALLOW_MAX), (false, true));
        assert!(stuck.is_none());
    }

    #[test]
    fn closing_swallow_ignores_unrelated_keys_and_analog_drift() {
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(20);
        // Closed via Esc (0x1B) or gamepad B (bit 0x8):
        let sw = Swallow::start(BACK, 0x8, &[0x1B], t0);
        assert!(sw.active(BACK, 0x8, &[0x1B], t1));
        assert!(sw.active(0, 0x8, &[], t1));
        assert!(sw.active(0, 0, &[0x1B], t1));
        // Once closing inputs are released, unrelated movement keys, other
        // buttons, or analog stick drift (which does not set pad_buttons)
        // must not keep input blocked (#1254).
        assert!(!sw.active(0, 0, &[b'W'], t1));
        assert!(!sw.active(0, 0x4, &[], t1));
        assert!(!sw.active(0, 0, &[], t1));
    }

    #[test]
    fn closing_swallow_holds_controller_chord_until_both_buttons_release() {
        const VIEW: u32 = 0x2;
        const MENU: u32 = 0x1;
        let t0 = Instant::now();
        let t1 = t0 + Duration::from_millis(20);
        let sw = Swallow::start(TOGGLE, VIEW | MENU, &[], t0);
        // Releasing View while Menu is still held keeps swallowing Menu so Pause does not leak.
        assert!(sw.active(0, MENU, &[], t1));
        // Once both buttons release, input resumes immediately.
        assert!(!sw.active(0, 0, &[], t1));
    }

    #[test]
    fn closing_swallow_keeps_slow_one_second_chord_swallowed_until_release_or_cap() {
        const VIEW: u32 = 0x2;
        const MENU: u32 = 0x1;
        let t0 = Instant::now();
        let sw = Swallow::start(TOGGLE, VIEW | MENU, &[], t0);
        let at_1s = t0 + Duration::from_secs(1);
        // Holding View+Menu for ~1 s (or releasing Menu first while View is
        // still held) must remain swallowed so View does not leak and open the
        // world map right after closing F10.
        assert!(sw.active(TOGGLE, VIEW | MENU, &[], at_1s));
        assert!(sw.active(0, VIEW, &[], at_1s));
        // Releasing the chord resumes title input immediately.
        assert!(!sw.active(0, 0, &[], at_1s + Duration::from_millis(50)));
        // If the chord stays held through the 2 s safety cap, input resumes at the cap.
        assert!(!sw.active(TOGGLE, VIEW | MENU, &[], t0 + SWALLOW_MAX));
    }

    #[test]
    fn closing_swallow_expires_at_deadline_even_if_key_stays_stuck() {
        let t0 = Instant::now();
        let sw = Swallow::start(TOGGLE, 0, &[0x79], t0);
        assert!(sw.active(TOGGLE, 0, &[0x79], t0 + Duration::from_secs(1)));
        assert!(!sw.active(TOGGLE, 0, &[0x79], t0 + SWALLOW_MAX));
    }
}

#[cfg(test)]
mod dialog_cap_tests {
    use super::*;

    fn install(menu: Menu) {
        *super::super::state() = Some(super::super::State {
            path: std::path::PathBuf::new(),
            file: super::super::file::File::parse(""),
            opts: vec![],
            menu,
            manager: None,
            live: false,
            applied: false,
        });
    }

    fn take_state() -> super::super::State {
        let s = super::super::state().take().expect("the installed state");
        super::super::set_menu_open(false);
        s
    }

    /// The wait after the dialog ends at its cap while a key is still down:
    /// that key was never released, so the polls after it must not read it as
    /// a new press.
    #[test]
    fn a_key_still_held_when_the_dialog_wait_hits_its_cap_does_not_fire() {
        for (action, vks) in [(TOGGLE, &[0x79u8][..]), (CONFIRM, &[0x0Du8][..])] {
            let mut menu = Menu::default();
            let now = Instant::now();
            let started = now - SWALLOW_MAX - Duration::from_millis(1);
            menu.dialog_release = Some((started, now));
            menu.held = action;
            install(menu);
            // Past the cap on the first poll, the key down through both.
            input_with_state(action, 0, vks);
            input_with_state(action, 0, vks);
            let s = take_state();
            assert_eq!(s.menu.held, action, "a held key was forgotten");
            assert!(!s.menu.open, "a held key opened the menu: {action:#x}");
            assert!(s.menu.dialog_release.is_none());
        }
    }
}
