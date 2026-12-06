//! Rules of the keyboard and mouse taken from the title's DATA, not from
//! lists of names (the gun shop's "Exit (ESC)"
//! prompt while Esc opened the pause). Pure functions over
//! `keymap_context_actions.tsv` (made from
//! the title's input context data, build 1.0.2.1): per input context
//! of the title, its game group (`hash_216B8348`: `GameMenu`, `Minigame`,
//! `GameMode`, `MAIN`...) and its OWN actions (`Actions` + `AllowedActions`,
//! without the `DisallowedActions`).
//!
//! The children of a context (`hash_273C25C4`) are left out on purpose: the
//! closure of `OnFoot` by them already holds `INPUT_FRONTEND_CANCEL`,
//! `INPUT_GAME_MENU_CANCEL`, `INPUT_QUIT` and the cursor actions, so a rule
//! over it would never let Esc open the pause on foot.
//!
//! - [`esc_route`] (rule R2): Esc is a screen's "back" when a context that is
//!   on now has, as its own action, an action the key table binds to Esc that
//!   is not the pause; else Esc is the pause. Who calls it gives the contexts
//!   on (`crate::contextprobe`, rule R1) and the table's Esc actions
//!   (`crate::keymap::esc_cancel_actions`), so a rebind follows.
//! - [`reads_cursor`]: the context has the cursor actions (`INPUT_CURSOR_X` /
//!   `INPUT_CURSOR_ACCEPT`): the title reads the mouse pointer there.
//! - [`menu_cursor_data`] (rule R3, `LARP_MENU_CURSOR_DATA=1`): a screen where
//!   the mouse is let go: reads the cursor; or no walking action of its own
//!   (`INPUT_MOVE_LR/UD`) and either the game group `GameMenu` or a list
//!   menu (its own up, down, accept and cancel of `GAME_MENU` or
//!   `FRONTEND`) outside the groups `MAIN`, `GameMode` and `Minigame`.

use std::collections::HashMap;
use std::sync::LazyLock;

use crate::contextprobe::joaat;

const TSV: &str = include_str!("keymap_context_actions.tsv");

/// One input context of the title.
#[derive(Debug)]
pub(crate) struct Context {
    /// The name, empty when the data has only the hash.
    #[allow(dead_code)]
    pub name: &'static str,
    /// The game group (`hash_216B8348`), 0 for none.
    pub group: u32,
    /// Its own actions (hashes).
    pub actions: Vec<u32>,
}

static TABLE: LazyLock<HashMap<u32, Context>> = LazyLock::new(|| {
    let mut out = HashMap::new();
    for line in TSV.lines() {
        if line.starts_with('#') || line.trim().is_empty() {
            continue;
        }
        let f: Vec<&'static str> = line.split('\t').collect();
        let Some(hash) = f
            .first()
            .and_then(|h| u32::from_str_radix(h.trim(), 16).ok())
        else {
            continue;
        };
        out.insert(
            hash,
            Context {
                name: f.get(1).map_or("", |s| s.trim()),
                group: f
                    .get(2)
                    .and_then(|g| u32::from_str_radix(g.trim(), 16).ok())
                    .unwrap_or(0),
                actions: f
                    .get(4)
                    .map(|v| {
                        v.split(',')
                            .filter_map(|a| u32::from_str_radix(a.trim(), 16).ok())
                            .collect()
                    })
                    .unwrap_or_default(),
            },
        );
    }
    out
});

pub(crate) fn context(hash: u32) -> Option<&'static Context> {
    TABLE.get(&hash)
}

/// How many contexts the data has (508 in 1.0.2.1).
#[cfg(test)]
pub(crate) fn count() -> usize {
    TABLE.len()
}

const GROUP_GAME_MENU: u32 = joaat("GameMenu");
const GROUP_MAIN: u32 = joaat("MAIN");
const GROUP_GAME_MODE: u32 = joaat("GameMode");
const GROUP_MINIGAME: u32 = joaat("Minigame");
const CURSOR_ACTIONS: [u32; 2] = [joaat("INPUT_CURSOR_X"), joaat("INPUT_CURSOR_ACCEPT")];
const WALKING: [u32; 2] = [joaat("INPUT_MOVE_LR"), joaat("INPUT_MOVE_UD")];
const LIST_GAME_MENU: [u32; 4] = [
    joaat("INPUT_GAME_MENU_UP"),
    joaat("INPUT_GAME_MENU_DOWN"),
    joaat("INPUT_GAME_MENU_ACCEPT"),
    joaat("INPUT_GAME_MENU_CANCEL"),
];
const LIST_FRONTEND: [u32; 4] = [
    joaat("INPUT_FRONTEND_UP"),
    joaat("INPUT_FRONTEND_DOWN"),
    joaat("INPUT_FRONTEND_ACCEPT"),
    joaat("INPUT_FRONTEND_CANCEL"),
];

/// The title reads the mouse pointer in this context (its own
/// `INPUT_CURSOR_X` or `INPUT_CURSOR_ACCEPT`).
pub(crate) fn reads_cursor(hash: u32) -> bool {
    context(hash).is_some_and(|c| c.actions.iter().any(|a| CURSOR_ACTIONS.contains(a)))
}

/// Rule R3: why the mouse is let go in this context (`None`: not a menu).
pub(crate) fn menu_cursor_data(hash: u32) -> Option<&'static str> {
    let c = context(hash)?;
    if reads_cursor(hash) {
        return Some("reads the cursor (INPUT_CURSOR_*)");
    }
    if c.actions.iter().any(|a| WALKING.contains(a)) {
        return None;
    }
    if c.group == GROUP_GAME_MENU {
        return Some("game group GameMenu");
    }
    let all = |set: &[u32; 4]| set.iter().all(|a| c.actions.contains(a));
    if (all(&LIST_GAME_MENU) || all(&LIST_FRONTEND))
        && ![GROUP_MAIN, GROUP_GAME_MODE, GROUP_MINIGAME].contains(&c.group)
    {
        return Some("list menu (own up, down, accept and cancel)");
    }
    None
}

/// `keymap_ui_menu_contexts.tsv` (made from
/// the UI's input contexts): the `ActionContext` of
/// each UI input context, with `menu` = 1 for the `uiSimpleMenuInputContext`
/// ones that let the mouse go (the shops, ATM, task log, laptop...; the
/// wheels, the cameras, the map and the in-play ones are 0 with the reason).
const UI_MENU_TSV: &str = include_str!("keymap_ui_menu_contexts.tsv");

static UI_MENUS: LazyLock<Vec<u32>> = LazyLock::new(|| {
    UI_MENU_TSV
        .lines()
        .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
        .filter_map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let hash = u32::from_str_radix(f.first()?.trim(), 16).ok()?;
            (f.get(3).map(|m| m.trim()) == Some("1")).then_some(hash)
        })
        .collect()
});

/// Rule (b) of the shops: the
/// context is the `ActionContext` of a menu input context of the UI (the
/// fwui asks for it, kept, while a screen with that input context has the
/// focus: `ShopMenu` in the four shops and services measured).
pub(crate) fn ui_menu_context(hash: u32) -> bool {
    UI_MENUS.contains(&hash)
}

/// Why Esc is a screen's "back" now: the context on and its own action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct EscCancel {
    pub context: u32,
    pub action: u32,
}

/// Rule R2. `active`: the contexts on now (in the order the reason is
/// looked for); `is_esc_cancel(action)`: the table binds Esc to the action
/// and it is not the pause. `None`: Esc is the pause.
pub(crate) fn esc_route(active: &[u32], is_esc_cancel: impl Fn(u32) -> bool) -> Option<EscCancel> {
    active.iter().find_map(|&ctx| {
        let c = context(ctx)?;
        c.actions
            .iter()
            .copied()
            .find(|&a| is_esc_cancel(a))
            .map(|action| EscCancel {
                context: ctx,
                action,
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn esc_actions() -> Vec<u32> {
        crate::keymap::esc_cancel_actions_of_default()
    }

    fn route(active: &[u32]) -> Option<EscCancel> {
        let esc = esc_actions();
        esc_route(active, |a| esc.contains(&a))
    }

    const ON_FOOT: u32 = joaat("OnFoot");
    const IN_VEHICLE: u32 = joaat("InVehicle");

    #[test]
    fn the_data_has_every_context() {
        assert_eq!(count(), 508);
        let shop = context(joaat("ShopCatalogue")).expect("ShopCatalogue");
        assert_eq!(shop.name, "ShopCatalogue");
        assert_eq!(shop.group, GROUP_GAME_MENU);
        assert!(shop.actions.contains(&joaat("INPUT_GAME_MENU_CANCEL")));
    }

    #[test]
    fn esc_actions_of_the_table_are_not_the_pause() {
        let esc = esc_actions();
        assert!(esc.contains(&joaat("INPUT_GAME_MENU_CANCEL")));
        assert!(esc.contains(&joaat("INPUT_FRONTEND_CANCEL")));
        assert!(!esc.contains(&joaat("INPUT_FRONTEND_PAUSE")));
        assert!(!esc.contains(&joaat("INPUT_FRONTEND_PAUSE_ALTERNATE")));
    }

    /// Measured: the gun shop (ShopCatalogue and NoPlayerControl, both
    /// asked for every frame): Esc is the shop's "Sair".
    #[test]
    fn esc_in_the_shop_is_the_shops_cancel() {
        let r = route(&[ON_FOOT, joaat("NoPlayerControl"), joaat("ShopCatalogue")]);
        assert_eq!(
            r,
            Some(EscCancel {
                context: joaat("ShopCatalogue"),
                action: joaat("INPUT_GAME_MENU_CANCEL")
            })
        );
    }

    /// The menus that worked before keep their back.
    #[test]
    fn esc_in_the_old_menus_is_still_back() {
        let front = route(&[ON_FOOT, joaat("FrontendMenu")]).map(|r| r.action);
        assert!(
            front == Some(joaat("INPUT_FRONTEND_CANCEL"))
                || front == Some(joaat("INPUT_FRONTEND_RRIGHT")),
            "{front:x?}"
        );
        assert_eq!(
            route(&[ON_FOOT, joaat("map")]).map(|r| r.action),
            Some(joaat("INPUT_MAP_MENU_CANCEL"))
        );
        assert_eq!(
            route(&[ON_FOOT, 0xd60d_9673]).map(|r| r.action),
            Some(joaat("INPUT_FEED_MESSAGE_BACK"))
        );
        for menu in [
            "GameMenu",
            "Wardrobe",
            "LobbyMenu",
            "SocialClubFeed",
            "InspectItem",
            "DocumentMenus",
        ] {
            assert!(route(&[ON_FOOT, joaat(menu)]).is_some(), "{menu}");
        }
    }

    /// Every set of contexts MEASURED on in play without a screen
    /// (`keymap_contexts.tsv`, the requests of the logs)
    /// keeps Esc for the pause.
    #[test]
    fn esc_in_play_is_the_pause() {
        let sets: [&[u32]; 13] = [
            &[ON_FOOT],
            &[IN_VEHICLE],
            &[joaat("NoPlayerControl")],
            &[ON_FOOT, joaat("InteractionLockOn")],
            &[ON_FOOT, joaat("PrecisionAimContext")],
            &[ON_FOOT, joaat("PrecisionAimContext"), 0x9914_3149],
            &[ON_FOOT, 0x9914_3149],
            &[IN_VEHICLE, 0x3053_af51],
            &[IN_VEHICLE, joaat("InteractionLockOn")],
            &[ON_FOOT, 0xf4fd_c93b],
            &[IN_VEHICLE, 0xd8f9_e406],
            &[ON_FOOT, 0x632d_f0af, 0xc13c_308e, 0x44b3_5e8f, 0x7b73_cede],
            &[0xa1d3_a97d, ON_FOOT, joaat("PARACHUTE")],
        ];
        for set in sets {
            assert_eq!(route(set), None, "{set:08x?}");
        }
    }

    /// What changes on purpose: a context of play that has
    /// the pad's B as "cancel" of its own takes Esc too, as on the PC reference.
    #[test]
    fn esc_cancels_the_multi_input_interaction() {
        assert_eq!(
            route(&[ON_FOOT, joaat("InteractionMultiInputRightTrigger")]).map(|r| r.action),
            Some(joaat("INPUT_GAME_MENU_CANCEL"))
        );
    }

    #[test]
    fn cursor_contexts_are_fourteen() {
        let n = TABLE.keys().filter(|&&h| reads_cursor(h)).count();
        assert_eq!(n, 14);
    }

    #[test]
    fn menu_cursor_by_data() {
        for menu in [
            "ShopCatalogue",
            "Wardrobe",
            "GameMenu",
            "LobbyMenu",
            "SocialClubFeed",
            "FrontendMenu",
            "map",
            "GameMenuMouse",
        ] {
            assert!(menu_cursor_data(joaat(menu)).is_some(), "{menu}");
        }
        for play in [
            "OnFoot",
            "InVehicle",
            "NoPlayerControl",
            "AnimalControlSet",
            "InteractionLockOn",
            "PrecisionAimContext",
            "PARACHUTE",
        ] {
            assert!(menu_cursor_data(joaat(play)).is_none(), "{play}");
        }
        // The debug context that has every action walks: not a menu.
        assert!(menu_cursor_data(0x9207_1450).is_none());
    }

    /// Rule (b): the UI's menu input contexts are the twelve of the shops'
    /// report (6.3), made from the data; the wheels, cameras, map and the
    /// in-play ones stay out.
    #[test]
    fn ui_menu_contexts_from_the_data() {
        let names = [
            "ShopMenu",
            "GenericMenu",
            "StorageManagementMenu",
            "TaskLogMenu",
            "ATM_UI",
            "LaptopUI",
            "SocialMenu",
            "ReadOverlayMenu",
            "ShootingRangeMenu",
            "ArcadeGameMenuUi",
            "StatusFeedMessage",
            "FrontendMenu",
        ];
        assert_eq!(UI_MENUS.len(), names.len());
        for n in names {
            assert!(ui_menu_context(joaat(n)), "{n}");
        }
        assert!(ui_menu_context(0xed4a_bc4c));
        for out in [
            "HudQuickSelectMenu",
            "HudQuickSelectMenuAudio",
            "CellPhoneCamera",
            "CellPhoneCameraThirdPerson",
            "PhotoMode",
            "Map",
            "GeneralFeedMessage",
            "OnFoot",
            "NoPlayerControl",
        ] {
            assert!(!ui_menu_context(joaat(out)), "{out}");
        }
    }
}
