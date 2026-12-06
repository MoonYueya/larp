//! What each program is asked to run: a dispatch's thread groups, by
//! program.
//!
//! A frame's cost on the card is its work and its overheads. The marks of
//! `crate::cardzones` give the time of each stretch, but a stretch of one
//! program can be long because it was asked for more groups or because the
//! same groups cost more. This keeps the groups, so the two can be told
//! apart: a program whose groups grow with the scene is work; one whose
//! groups stand still is cost.
//!
//! Counted only while the marks are (`LARP_CARD_TIMES`), and reported with
//! them.

use std::sync::Mutex;

/// A program's dispatches since the last report.
#[derive(Default, Clone, Copy)]
struct Ran {
    /// Dispatches.
    n: u64,
    /// Groups of all of them.
    groups: u64,
    /// The most any one was asked for.
    most: u64,
}

/// The programs dispatched since the last report, by hash.
static RAN: Mutex<Option<std::collections::HashMap<String, Ran>>> = Mutex::new(None);

/// `p` is dispatched over `groups` (x, y, z), as the host runs it.
pub(crate) fn note(p: &crate::pipeline::host::HostPipeline, groups: [u32; 3]) {
    if !crate::cardzones::times() {
        return;
    }
    let Some(stage) = p.stages.first() else {
        return;
    };
    let all: u64 = groups.iter().map(|&n| u64::from(n)).product();
    let mut ran = RAN.lock().unwrap_or_else(|e| e.into_inner());
    let entry = ran.get_or_insert_with(Default::default).entry(stage.shader.hash.clone()).or_default();
    entry.n += 1;
    entry.groups += all;
    entry.most = entry.most.max(all);
}

/// Each program's dispatches a frame and the groups of them, the largest
/// by groups first: what of a frame is the work asked for.
pub(crate) fn report(frames: f64) {
    let Some(ran) = RAN.lock().unwrap_or_else(|e| e.into_inner()).take() else {
        return;
    };
    if ran.is_empty() {
        return;
    }
    let mut rows: Vec<(String, Ran)> = ran.into_iter().collect();
    rows.sort_by_key(|(_, r)| std::cmp::Reverse(r.groups));
    let most: Vec<String> = rows
        .iter()
        .take(24)
        .map(|(hash, r)| {
            let per = r.groups as f64 / frames;
            let each = r.groups as f64 / r.n.max(1) as f64;
            format!(
                "{hash} {per:.0} groups a frame in {:.1} dispatches of {each:.0} (at most {})",
                r.n as f64 / frames,
                r.most
            )
        })
        .collect();
    tracing::info!(
        "dispatch sizes (LARP_CARD_TIMES), per frame over {frames:.0} frames: {} programs, the largest by groups \
         dispatched: {}",
        rows.len(),
        most.join("; ")
    );
}
