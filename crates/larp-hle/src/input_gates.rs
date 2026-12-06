//! The switches of the native input path, resolved once and together, so
//! that no combination installs only part of it (one place every module's
//! install and activation asks):
//!
//! - `LARP_NATIVE_KBM`: the engine's keyboard+mouse device attached to the
//!   title's mapper (`crate::nativekbm`). Needs nothing.
//! - `LARP_NATIVE_KBM_MOUSE`: that device's update is ours and sends the real
//!   mouse. Needs `LARP_NATIVE_KBM`; unset, it follows `LARP_NATIVE_KEYMAP`
//!   (the mouse buttons and the wheel are sources of the key table).
//! - `LARP_NATIVE_KEYMAP`: the keys by action (`crate::keymap`), whose keys
//!   reach the mapper only through the device. Needs `LARP_NATIVE_KBM`.
//! - `LARP_MENU_MAPPINGS`: the cursor (and look) mappings and the menu mouse
//!   events (`crate::menumappings`). Needs nothing; its compile hook also
//!   carries the key table's mappings, so it is placed for either switch.
//! - `LARP_NATIVE_MOUSE_LOOK`: `MOUSE_X/Y` to the camera (`crate::mouselook`).
//!   Needs `LARP_NATIVE_KBM`, `LARP_NATIVE_KBM_MOUSE` (the tick sends the
//!   motion through the device) and `LARP_MENU_MAPPINGS` (its look mappings),
//!   and the direct camera off (`LARP_MOUSE_CAMERA` unset or `stick`: the
//!   other camera path).
//!
//! A switch asked for without what it needs is off as a whole, with a
//! warning naming what is missing. All off is the upstream layer.
//!
//! The virtual pad's keyboard binds (the legacy path) go off only once the
//! keys really reach the mapper by action ([`pad_keys_off`]).

use std::sync::LazyLock;

/// The switches as the environment asks for them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Asked {
    pub kbm: bool,
    /// `None`: unset (it follows the key table).
    pub kbm_mouse: Option<bool>,
    pub keymap: bool,
    pub mouse_look: bool,
    pub menu_mappings: bool,
    /// The direct camera (`crate::mousehook`) would be on: upstream's default
    /// with mouse and keyboard, unless `LARP_MOUSE_CAMERA` turns it off or
    /// is left unset with the native mouse look asked for.
    pub mouse_camera_direct: bool,
}

/// What is on, every dependency met.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gates {
    pub kbm: bool,
    pub kbm_mouse: bool,
    pub keymap: bool,
    pub mouse_look: bool,
    pub menu_mappings: bool,
}

impl Gates {
    /// `crate::menumappings` places its hooks (the menu mappings, or the
    /// key table's mappings through its compile hook).
    pub fn menumappings_hooks(&self) -> bool {
        self.menu_mappings || self.keymap
    }

    /// Nothing of the native input path is on: the upstream layer.
    pub fn all_off(&self) -> bool {
        *self == Self::default()
    }
}

/// The gates for `asked`, and a warning per switch turned off for a missing
/// dependency.
pub fn resolve(asked: &Asked) -> (Gates, Vec<String>) {
    let mut warnings = Vec::new();
    let mut needs = |name: &str, wanted: bool, missing: &[(&str, bool)]| -> bool {
        let lacking: Vec<&str> = missing.iter().filter(|(_, ok)| !ok).map(|(what, _)| *what).collect();
        if wanted && !lacking.is_empty() {
            warnings.push(format!("{name}=1 needs {}: {name} off as a whole", lacking.join(", ")));
            return false;
        }
        wanted
    };
    let kbm = asked.kbm;
    let keymap = needs("LARP_NATIVE_KEYMAP", asked.keymap, &[("LARP_NATIVE_KBM=1", kbm)]);
    let kbm_mouse = match asked.kbm_mouse {
        Some(wanted) => needs("LARP_NATIVE_KBM_MOUSE", wanted, &[("LARP_NATIVE_KBM=1", kbm)]),
        None => kbm && keymap,
    };
    let menu_mappings = asked.menu_mappings;
    let mouse_look = needs(
        "LARP_NATIVE_MOUSE_LOOK",
        asked.mouse_look,
        &[
            ("LARP_NATIVE_KBM=1", kbm),
            ("LARP_NATIVE_KBM_MOUSE=1", kbm_mouse),
            ("LARP_MENU_MAPPINGS=1", menu_mappings),
            ("no LARP_MOUSE_CAMERA=direct", !asked.mouse_camera_direct),
        ],
    );
    (
        Gates {
            kbm,
            kbm_mouse,
            keymap,
            mouse_look,
            menu_mappings,
        },
        warnings,
    )
}

/// The virtual pad's keyboard binds are off (step N5) only while the keys
/// reach the mapper by action: the key table on, its mappings in a resolver,
/// the device in a mapper slot, and `LARP_LEGACY_PAD_KEYS` not asked for.
pub fn pad_keys_off(keymap: bool, injected: bool, attached: bool, legacy: bool) -> bool {
    keymap && injected && attached && !legacy
}

fn on(name: &str) -> bool {
    std::env::var(name).is_ok_and(|v| v.trim() == "1")
}

/// The environment's switches.
pub fn asked_from_env() -> Asked {
    Asked {
        kbm: on("LARP_NATIVE_KBM"),
        kbm_mouse: std::env::var("LARP_NATIVE_KBM_MOUSE").ok().map(|v| v.trim() == "1"),
        keymap: on("LARP_NATIVE_KEYMAP"),
        mouse_look: on("LARP_NATIVE_MOUSE_LOOK"),
        menu_mappings: on("LARP_MENU_MAPPINGS"),
        mouse_camera_direct: crate::mousehook::direct_camera_asked(on("LARP_NATIVE_MOUSE_LOOK")),
    }
}

static GATES: LazyLock<Gates> = LazyLock::new(|| {
    let asked = asked_from_env();
    let (gates, warnings) = resolve(&asked);
    for warning in &warnings {
        tracing::warn!("input gates: {warning}");
    }
    tracing::info!(
        kbm = gates.kbm,
        kbm_mouse = gates.kbm_mouse,
        keymap = gates.keymap,
        menu_mappings = gates.menu_mappings,
        mouse_look = gates.mouse_look,
        turned_off = warnings.len(),
        "input gates: the native input path's switches, resolved together (a switch without what it needs is off as a whole)"
    );
    gates
});

/// The gates of this run (read and resolved once).
pub fn gates() -> &'static Gates {
    &GATES
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every combination of the five switches (`LARP_NATIVE_KBM_MOUSE` unset,
    /// 0 and 1), with and without the direct camera.
    fn every_asked() -> Vec<Asked> {
        let mut out = Vec::new();
        for bits in 0..16u8 {
            for kbm_mouse in [None, Some(false), Some(true)] {
                for mouse_camera_direct in [false, true] {
                    out.push(Asked {
                        kbm: bits & 1 != 0,
                        keymap: bits & 2 != 0,
                        mouse_look: bits & 4 != 0,
                        menu_mappings: bits & 8 != 0,
                        kbm_mouse,
                        mouse_camera_direct,
                    });
                }
            }
        }
        out
    }

    #[test]
    fn no_part_is_on_without_what_it_needs() {
        for asked in every_asked() {
            let (g, warnings) = resolve(&asked);
            assert!(!g.kbm_mouse || g.kbm, "{asked:?}");
            assert!(!g.keymap || g.kbm, "{asked:?}");
            assert!(!g.mouse_look || (g.kbm && g.kbm_mouse && g.menu_mappings && !asked.mouse_camera_direct), "{asked:?}");
            // Nothing on that was not asked for (the mouse unset follows the keys).
            assert!(!g.kbm || asked.kbm);
            assert!(!g.keymap || asked.keymap);
            assert!(!g.mouse_look || asked.mouse_look);
            assert!(!g.menu_mappings || asked.menu_mappings);
            assert!(!g.kbm_mouse || asked.kbm_mouse == Some(true) || (asked.kbm_mouse.is_none() && asked.keymap));
            // A switch asked for and left off says why.
            let dropped = (asked.keymap && !g.keymap)
                || (asked.mouse_look && !g.mouse_look)
                || (asked.kbm_mouse == Some(true) && !g.kbm_mouse);
            assert_eq!(dropped, !warnings.is_empty(), "{asked:?} {warnings:?}");
            // Resolving what is on again changes nothing (a fixed point).
            let again = Asked {
                kbm: g.kbm,
                kbm_mouse: Some(g.kbm_mouse),
                keymap: g.keymap,
                mouse_look: g.mouse_look,
                menu_mappings: g.menu_mappings,
                mouse_camera_direct: asked.mouse_camera_direct,
            };
            assert_eq!(resolve(&again), (g, Vec::new()), "{asked:?}");
        }
    }

    #[test]
    fn all_off_is_the_upstream_layer() {
        for kbm_mouse in [None, Some(false)] {
            let (g, warnings) = resolve(&Asked { kbm_mouse, ..Asked::default() });
            assert!(g.all_off() && !g.menumappings_hooks() && warnings.is_empty());
        }
        // Asked without the device: the whole native part stays off.
        let (g, warnings) = resolve(&Asked {
            kbm_mouse: Some(true),
            keymap: true,
            mouse_look: true,
            ..Asked::default()
        });
        assert!(g.all_off() && warnings.len() == 3, "{g:?} {warnings:?}");
    }

    #[test]
    fn the_integrated_package_is_whole() {
        let (g, warnings) = resolve(&Asked {
            kbm: true,
            kbm_mouse: Some(true),
            keymap: true,
            mouse_look: true,
            menu_mappings: true,
            mouse_camera_direct: false,
        });
        assert!(warnings.is_empty());
        assert_eq!(
            g,
            Gates {
                kbm: true,
                kbm_mouse: true,
                keymap: true,
                mouse_look: true,
                menu_mappings: true
            }
        );
    }

    /// The legacy path goes off only when the keys reach the mapper by action.
    #[test]
    fn the_legacy_pad_keys_go_off_only_with_the_keys_in_the_mapper() {
        for bits in 0..16u8 {
            let (keymap, injected, attached, legacy) = (bits & 1 != 0, bits & 2 != 0, bits & 4 != 0, bits & 8 != 0);
            let off = pad_keys_off(keymap, injected, attached, legacy);
            assert_eq!(off, keymap && injected && attached && !legacy);
        }
        for asked in every_asked() {
            let (g, _) = resolve(&asked);
            if !g.keymap {
                assert!(!pad_keys_off(g.keymap, true, true, false), "{asked:?}");
            }
        }
    }
}
