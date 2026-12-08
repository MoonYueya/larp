use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use windows::Win32::Foundation::E_INVALIDARG;

use super::{Fallback, GraphicsState, with_rect_fallback};

/// A state with one input element per record: `[semantic_index, format,
/// input_slot, aligned_byte_offset, input_slot_class, instance_data_step_rate]`.
fn state_with(fields: &[[u32; 6]]) -> GraphicsState {
    let names: Vec<_> = fields
        .iter()
        .map(|f| std::ffi::CString::new(format!("SEM{}", f[0])).unwrap())
        .collect();
    let mut graphics = GraphicsState::default();
    graphics.set_input_layout(names, fields.iter().copied());
    graphics
}

const PER_VERTEX: u32 = 0;

#[test]
fn elements_keeps_the_offsets_of_valid_records() {
    // A 4-byte format at offset 16, then an appended 4-byte element: the
    // offsets the pre-fix code produced must be the ones it still produces.
    let graphics = state_with(&[
        [0, 41, 0, 16, PER_VERTEX, 0],
        [1, 41, 0, u32::MAX, PER_VERTEX, 0],
    ]);
    let elements = graphics.elements();
    assert_eq!(elements.len(), 2);
    assert_eq!(elements[0].offset, 16);
    assert_eq!(elements[1].offset, 20);
    assert_eq!(elements[0].slot, 0);
    assert_eq!(elements[1].slot, 0);
}

#[test]
fn elements_saturates_the_running_offset_near_u32_max() {
    // A record with AlignedByteOffset = u32::MAX - 1 and a 4-byte format,
    // then an appended element: pre-fix the running offset panicked in
    // debug and wrapped to 2 in release, so the appended element read
    // offset 2; it must now saturate at u32::MAX.
    let graphics = state_with(&[
        [0, 41, 0, u32::MAX - 1, PER_VERTEX, 0],
        [1, 41, 0, u32::MAX, PER_VERTEX, 0],
    ]);
    let elements = graphics.elements();
    assert_eq!(elements.len(), 2);
    assert_eq!(elements[0].offset, u32::MAX - 1);
    assert_eq!(elements[1].offset, u32::MAX);
}

/// What a creation does when the host actually makes it.
#[derive(Clone, Copy)]
enum Outcome {
    Made,
    Refused,
}

/// The entry a creation of `with_gs` is looked up by (`host.rs`, `name`).
fn entry(with_gs: bool) -> &'static str {
    if with_gs { "gs" } else { "plain" }
}

/// Runs [`with_rect_fallback`] as `host.rs` calls it: the primary entry is
/// checked first (`pass_over_if_on_disk`), then each attempt's creation.
/// `on_disk` names the entries a warm start leaves on disk — a creation for
/// one of those would load it and make the pipeline (`super::super::blobs::
/// pipeline_in`), so it must never be asked. Returns how it ended, the
/// stages asked for, and the retries.
fn run(gs: bool, on_disk: &[&'static str], outcomes: &[Outcome]) -> (Fallback<u32>, Vec<bool>, u32) {
    let names: HashSet<String> = on_disk.iter().map(|n| (*n).to_owned()).collect();
    let passed_over = |name: &str| names.contains(name);
    // The caller's check, before it builds the description (`host.rs`).
    if passed_over(entry(gs)) {
        return (Fallback::PassedOver, Vec::new(), 0);
    }
    let asked = RefCell::new(Vec::new());
    let retries = Cell::new(0);
    let made = with_rect_fallback(
        gs,
        |with_gs| {
            assert!(
                !passed_over(entry(with_gs)),
                "a creation was asked for {} while its entry was on disk: it would have loaded and made it",
                entry(with_gs)
            );
            let mut asked = asked.borrow_mut();
            let outcome = outcomes[asked.len()];
            asked.push(with_gs);
            match outcome {
                Outcome::Made => Ok(7),
                Outcome::Refused => Err(E_INVALIDARG.into()),
            }
        },
        |with_gs| entry(with_gs).to_owned(),
        passed_over,
        || retries.set(retries.get() + 1),
    );
    (made, asked.into_inner(), retries.get())
}

#[test]
fn the_fallback_without_the_geometry_stage_on_disk_is_passed_over_before_making_it() {
    // The geometry stage refused and the pipeline without it on disk (a warm
    // start): its creation must not be asked, or it would load the blob and
    // make the very object this path exists to skip.
    let (made, asked, retries) = run(true, &["plain"], &[Outcome::Refused]);
    assert!(matches!(made, Fallback::PassedOver), "{made:?}");
    assert_eq!(asked, [true]);
    assert_eq!(retries, 1);
}

#[test]
fn a_pipeline_on_disk_with_the_geometry_stage_is_not_tried_without_it() {
    let (made, asked, retries) = run(true, &["gs"], &[]);
    assert!(matches!(made, Fallback::PassedOver), "{made:?}");
    assert!(asked.is_empty());
    assert_eq!(retries, 0);
}

#[test]
fn a_geometry_stage_the_host_refuses_falls_back_without_it() {
    let (made, asked, retries) = run(true, &[], &[Outcome::Refused, Outcome::Made]);
    assert!(matches!(made, Fallback::Made(7, false)), "{made:?}");
    assert_eq!(asked, [true, false]);
    assert_eq!(retries, 1);
}

#[test]
fn refused_with_and_without_the_geometry_stage_is_refused() {
    // Neither entry is on disk, so both errors are the host's own refusals:
    // the second must not be reported as passed over.
    let (made, asked, _) = run(true, &[], &[Outcome::Refused, Outcome::Refused]);
    assert!(
        matches!(made, Fallback::Refused(ref e) if e.code() == E_INVALIDARG),
        "{made:?}"
    );
    assert_eq!(asked, [true, false]);
}

#[test]
fn a_pipeline_made_with_the_geometry_stage_keeps_it() {
    let (made, asked, retries) = run(true, &[], &[Outcome::Made]);
    assert!(matches!(made, Fallback::Made(7, true)), "{made:?}");
    assert_eq!(asked, [true]);
    assert_eq!(retries, 0);
}

#[test]
fn without_a_geometry_stage_a_refusal_is_not_retried() {
    let (made, asked, retries) = run(false, &[], &[Outcome::Refused]);
    assert!(matches!(made, Fallback::Refused(_)), "{made:?}");
    assert_eq!(asked, [false]);
    assert_eq!(retries, 0);
}
