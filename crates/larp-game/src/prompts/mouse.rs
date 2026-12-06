//! Mouse pictures for the key caps, in place of the text "LMB", "RMB" and
//! the like: a mouse's silhouette with the button to press filled, as the
//! PC prompts of the studio's other title show. They are drawn here from
//! lines, as glyphs of characters of the private use area that no font
//! has, so that a label sets them in a row with letters like any other
//! character ([`super::label`]).
//!
//! The mouse is a filled silhouette with windows cut into it: one for each
//! button that is not pressed and one for the palm. A pressed button keeps
//! no window and is solid. The wheel is a bulge in the line between the
//! buttons, larger when it is the thing to use, with an arrow in the palm
//! for scrolling. Mouse movement is the plain mouse (as the title's round
//! stick icons show the stick alone), and the side buttons a solid pill on
//! the mouse's left flank, where the one not pressed is a thin bar.

use std::f64::consts::FRAC_PI_2;

use larp_formats::gfx::{Contour, Edge};

use super::{EmPoint, Glyph};

/// The characters the mouse pictures are, after the virtual keys
/// [`super::key_label`] gives them to.
pub(super) const LEFT: char = '\u{E100}';
pub(super) const RIGHT: char = '\u{E101}';
pub(super) const MIDDLE: char = '\u{E102}';
pub(super) const BACK: char = '\u{E103}';
pub(super) const FORWARD: char = '\u{E104}';
pub(super) const WHEEL_UP: char = '\u{E105}';
pub(super) const WHEEL_DOWN: char = '\u{E106}';
pub(super) const WHEEL: char = '\u{E107}';
pub(super) const MOVE: char = '\u{E108}';

/// Whether `character` is one of the mouse pictures.
pub(super) fn is_mouse(character: char) -> bool {
    ('\u{E100}'..='\u{E108}').contains(&character)
}

/// A point of the drawing, y down, in units of the mouse's height.
type Unit = [f64; 2];

/// The mouse's width and the radius of its corners, in its heights.
const WIDTH: f64 = 0.66;
const CORNER: f64 = 0.30;
/// The width of the silhouette's edge and of the lines between windows:
/// about the stroke of the title's own round button letters (`L`, `R`) at
/// the size the round caps draw.
const STROKE: f64 = 0.12;
/// Where the buttons end and the palm begins.
const BUTTONS_END: f64 = 0.44;
/// The wheel's top and bottom, and half its width, small and large (half
/// the width stays above half the stroke: the line goes round the wheel).
const WHEEL_SMALL: [f64; 3] = [0.13, 0.33, 0.075];
const WHEEL_LARGE: [f64; 3] = [0.14, 0.38, 0.095];
/// The side buttons: their distance from the mouse, the width of the one
/// pressed and of the other, and the top and bottom of the forward and the
/// back one.
const SIDE_GAP: f64 = 0.06;
const SIDE_WIDTH: [f64; 2] = [0.14, 0.05];
const SIDE_FORWARD: [f64; 2] = [0.47, 0.64];
const SIDE_BACK: [f64; 2] = [0.70, 0.87];
/// How tall the mouse is in ems, where its middle is above the baseline
/// (a capital letter's middle), and the room either side of a picture.
const HEIGHT_EMS: f64 = 0.9;
const MIDDLE_EMS: f64 = 0.35;
const BEARING_EMS: f64 = 0.06;
/// The lines each quarter of a rounded corner is drawn with.
const CORNER_LINES: u32 = 8;

/// The glyph of a mouse picture; `None` for any other character.
pub(super) fn glyph(character: char) -> Option<Glyph> {
    let filled = match character {
        LEFT => mouse(Pressed::Left, Wheel::Small),
        RIGHT => mouse(Pressed::Right, Wheel::Small),
        MIDDLE => mouse(Pressed::None, Wheel::Large),
        WHEEL_UP => with_arrows(mouse(Pressed::None, Wheel::Large), &[Arrow::PalmUp]),
        WHEEL_DOWN => with_arrows(mouse(Pressed::None, Wheel::Large), &[Arrow::PalmDown]),
        WHEEL => with_arrows(
            mouse(Pressed::None, Wheel::Large),
            &[Arrow::PalmUpper, Arrow::PalmLower],
        ),
        // The mouse moved: the plain mouse, as the round stick icons of the
        // title show the stick alone (no arrows).
        MOVE => mouse(Pressed::None, Wheel::Small),
        BACK => with_side_buttons(mouse(Pressed::None, Wheel::Small), false),
        FORWARD => with_side_buttons(mouse(Pressed::None, Wheel::Small), true),
        _ => return None,
    };
    Some(to_glyph(&filled))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Pressed {
    None,
    Left,
    Right,
}

#[derive(Clone, Copy)]
enum Wheel {
    Small,
    Large,
}

#[derive(Clone, Copy)]
enum Arrow {
    /// One arrow in the palm, up or down.
    PalmUp,
    PalmDown,
    /// Two smaller ones there, one over the other.
    PalmUpper,
    PalmLower,
}

/// A polygon and whether it is filled (else a hole).
struct Piece {
    points: Vec<Unit>,
    filled: bool,
}

/// Twice the signed area: above zero when the polygon runs clockwise on the
/// screen (y down), the way [`larp_formats::gfx::shape`] fills it.
fn turning(points: &[Unit]) -> f64 {
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .map(|(a, b)| a[0] * b[1] - b[0] * a[1])
        .sum()
}

/// A box with rounded corners, clockwise, as points.
fn rounded_box(left: f64, top: f64, right: f64, bottom: f64, radius: f64) -> Vec<Unit> {
    let mut points = Vec::new();
    // Each corner's middle and the angle its quarter starts at (y down:
    // clockwise is increasing angle).
    let corners = [
        ([right - radius, top + radius], -90.0_f64),
        ([right - radius, bottom - radius], 0.0),
        ([left + radius, bottom - radius], 90.0),
        ([left + radius, top + radius], 180.0),
    ];
    for (middle, from) in corners {
        for step in 0..=CORNER_LINES {
            let angle = (from + 90.0 * f64::from(step) / f64::from(CORNER_LINES)).to_radians();
            points.push([
                middle[0] + radius * angle.cos(),
                middle[1] + radius * angle.sin(),
            ]);
        }
    }
    points
}

/// `subject` cut to the inside of `clip`, a convex polygon running
/// clockwise (Sutherland and Hodgman).
fn clipped(subject: &[Unit], clip: &[Unit]) -> Vec<Unit> {
    let mut out = subject.to_vec();
    for (i, &a) in clip.iter().enumerate() {
        let b = clip[(i + 1) % clip.len()];
        // Inside is to the right of a to b on the screen: positive cross.
        let side = |p: Unit| (b[0] - a[0]) * (p[1] - a[1]) - (b[1] - a[1]) * (p[0] - a[0]);
        let input = std::mem::take(&mut out);
        for (j, &p) in input.iter().enumerate() {
            let q = input[(j + 1) % input.len()];
            let (sp, sq) = (side(p), side(q));
            if sp >= 0.0 {
                out.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                let t = sp / (sp - sq);
                out.push([p[0] + (q[0] - p[0]) * t, p[1] + (q[1] - p[1]) * t]);
            }
        }
        if out.is_empty() {
            break;
        }
    }
    out.dedup_by(|a, b| (a[0] - b[0]).hypot(a[1] - b[1]) < 1e-6);
    out
}

/// The mouse, its top left at the origin, one unit tall.
fn mouse(pressed: Pressed, wheel: Wheel) -> Vec<Piece> {
    let outline = rounded_box(0.0, 0.0, WIDTH, 1.0, CORNER);
    let inner = rounded_box(
        STROKE,
        STROKE,
        WIDTH - STROKE,
        1.0 - STROKE,
        CORNER - STROKE,
    );
    let middle = WIDTH / 2.0;
    let half_line = STROKE / 2.0;
    let [wheel_top, wheel_bottom, wheel_half] = match wheel {
        Wheel::Small => WHEEL_SMALL,
        Wheel::Large => WHEEL_LARGE,
    };
    // The left button's window before it is cut to the inside: its right
    // edge is the line between the buttons, which goes round the wheel, a
    // pill `wheel_half` wide each side, where the pill reaches past it.
    let edge = middle - half_line;
    let (upper, lower) = (wheel_top + wheel_half, wheel_bottom - wheel_half);
    let past = (half_line / wheel_half).asin();
    let around = |step: u32| past + (FRAC_PI_2 - past) * f64::from(step) / f64::from(CORNER_LINES);
    let mut left_window = vec![[-1.0, -1.0], [edge, -1.0]];
    left_window.extend((0..=CORNER_LINES).map(|step| {
        let angle = around(step);
        [
            middle - wheel_half * angle.sin(),
            upper - wheel_half * angle.cos(),
        ]
    }));
    left_window.extend((0..=CORNER_LINES).rev().map(|step| {
        let angle = around(step);
        [
            middle - wheel_half * angle.sin(),
            lower + wheel_half * angle.cos(),
        ]
    }));
    left_window.extend([[edge, BUTTONS_END], [-1.0, BUTTONS_END]]);
    let right_window: Vec<Unit> = left_window
        .iter()
        .rev()
        .map(|&[x, y]| [WIDTH - x, y])
        .collect();
    let palm = [
        [-1.0, BUTTONS_END + STROKE],
        [2.0, BUTTONS_END + STROKE],
        [2.0, 2.0],
        [-1.0, 2.0],
    ];
    let mut pieces = vec![Piece {
        points: outline,
        filled: true,
    }];
    let hole = |points: Vec<Unit>| Piece {
        points,
        filled: false,
    };
    if pressed != Pressed::Left {
        pieces.push(hole(clipped(&left_window, &inner)));
    }
    if pressed != Pressed::Right {
        pieces.push(hole(clipped(&right_window, &inner)));
    }
    pieces.push(hole(clipped(&palm, &inner)));
    pieces
}

/// A filled triangle, its tip at `tip`, pointing along `towards` (a unit
/// direction), `length` long and `width` wide.
fn triangle(tip: Unit, towards: Unit, length: f64, width: f64) -> Piece {
    let base = [tip[0] - towards[0] * length, tip[1] - towards[1] * length];
    let across = [-towards[1] * width / 2.0, towards[0] * width / 2.0];
    Piece {
        points: vec![
            tip,
            [base[0] + across[0], base[1] + across[1]],
            [base[0] - across[0], base[1] - across[1]],
        ],
        filled: true,
    }
}

fn with_arrows(mut pieces: Vec<Piece>, arrows: &[Arrow]) -> Vec<Piece> {
    let middle = WIDTH / 2.0;
    // The palm window's top and bottom.
    let (palm_top, palm_bottom) = (BUTTONS_END + STROKE, 1.0 - STROKE);
    let palm_middle = (palm_top + palm_bottom) / 2.0;
    let (up, down) = ([0.0, -1.0], [0.0, 1.0]);
    for arrow in arrows {
        pieces.push(match arrow {
            Arrow::PalmUp => triangle([middle, palm_middle - 0.11], up, 0.2, 0.3),
            Arrow::PalmDown => triangle([middle, palm_middle + 0.11], down, 0.2, 0.3),
            Arrow::PalmUpper => triangle([middle, palm_top + 0.04], up, 0.12, 0.24),
            Arrow::PalmLower => triangle([middle, palm_bottom - 0.04], down, 0.12, 0.24),
        });
    }
    pieces
}

fn with_side_buttons(mut pieces: Vec<Piece>, forward: bool) -> Vec<Piece> {
    let pill = |[top, bottom]: [f64; 2], width: f64| {
        let right = -SIDE_GAP;
        let left = right - width;
        Piece {
            points: rounded_box(left, top, right, bottom, width / 2.0),
            filled: true,
        }
    };
    let [pressed, other] = SIDE_WIDTH;
    let (wide, narrow) = if forward {
        (SIDE_FORWARD, SIDE_BACK)
    } else {
        (SIDE_BACK, SIDE_FORWARD)
    };
    pieces.push(pill(wide, pressed));
    pieces.push(pill(narrow, other));
    pieces
}

/// The pieces as a glyph: in ems, y up, each turned the way a font's
/// outline is, its middle a capital letter's.
fn to_glyph(pieces: &[Piece]) -> Glyph {
    let points = pieces.iter().flat_map(|piece| &piece.points);
    let [left, top, right, bottom] = points.fold(
        [f64::MAX, f64::MAX, f64::MIN, f64::MIN],
        |[l, t, r, b], &[x, y]| [l.min(x), t.min(y), r.max(x), b.max(y)],
    );
    let middle_y = (top + bottom) / 2.0;
    // Y up: the turning flips, so a filled piece runs clockwise on the
    // screen before the flip, as the cap's outline does once placed.
    let place = |[x, y]: Unit| -> EmPoint {
        [
            BEARING_EMS + (x - left) * HEIGHT_EMS,
            MIDDLE_EMS - (y - middle_y) * HEIGHT_EMS,
        ]
    };
    let contours = pieces
        .iter()
        .filter(|piece| piece.points.len() >= 3)
        .map(|piece| {
            let mut points = piece.points.clone();
            if (turning(&points) > 0.0) != piece.filled {
                points.reverse();
            }
            let start = place(points[0]);
            Contour {
                start,
                edges: points[1..]
                    .iter()
                    .map(|&point| Edge::Line(place(point)))
                    .chain([Edge::Line(start)])
                    .collect(),
            }
        })
        .collect();
    Glyph {
        contours,
        advance_ems: 2.0 * BEARING_EMS + (right - left) * HEIGHT_EMS,
    }
}
