//! Opt-in replay of the graphics PSOs which cost the most on first use.
//! The sidecar only ranks logical keys. Driver blobs still go through Store.
mod plan;
use super::{HOLD, LISTED_QUEUED, MAKING, NOT_QUEUED, Pending, QUEUE, SHARED, WAITING};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::*};
use std::sync::{
    Mutex, OnceLock,
    mpsc::{self, SyncSender},
};
use std::time::{Duration, Instant};

type Sample = (String, Duration);
static TX: OnceLock<SyncSender<Sample>> = OnceLock::new();
static WORKER: Mutex<Option<std::thread::JoinHandle<()>>> = Mutex::new(None);
static STOP: AtomicBool = AtomicBool::new(false);

pub(super) fn enabled() -> bool {
    TX.get().is_some() && !STOP.load(Relaxed)
}

pub(in crate::pipeline) fn start(dir: &Path) {
    if std::env::var("LARP_PSO_LOOKAHEAD").as_deref() != Ok("1")
        || std::env::var_os("LARP_PRELOAD").is_some_and(|v| v != "0")
    {
        return;
    }
    let mut worker = WORKER.lock().unwrap_or_else(|e| e.into_inner());
    if TX.get().is_some() || STOP.load(Acquire) {
        return;
    }
    let (tx, rx) = mpsc::sync_channel(4096);
    let path = dir.join("pso-first-use-v1.txt");
    let mut builder = std::thread::Builder::new().name("larp-pipelines-lookahead".into());
    if let Some(stack) = super::worker_stack() {
        builder = builder.stack_size(stack);
    }
    match builder.spawn(move || run(rx, path)) {
        Ok(thread) => {
            *worker = Some(thread);
            let _ = TX.set(tx);
        }
        Err(e) => tracing::warn!(error=%e, "PSO lookahead: could not start worker"),
    }
}

pub(in crate::pipeline) fn stop() {
    STOP.store(true, Release);
    let worker = WORKER.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(thread) = worker {
        // Finish the one outstanding creation before the blob writer exits.
        let _ = thread.join();
    }
}

pub(super) fn used(p: &Pending, elapsed: Duration) {
    if let Some(tx) = TX.get() {
        // Full channel: discard the hint. No I/O or waiting for space at a draw.
        let _ = tx.try_send((p.key.clone(), elapsed));
    }
}

// The same lock orders a first draw's start(REQUESTED) against this claim.
// Do not touch WAITING or FINISHED: speculative work never enters that queue.
fn claim(p: &Pending, waiting: impl FnOnce() -> u64) -> bool {
    if !p.warmed.load(Relaxed) || p.computes() || p.made.get().is_some() {
        return false;
    }
    let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if waiting() != 0
        || p.queue_state.load(Relaxed) != NOT_QUEUED
        || p.asked.load(Relaxed) != u64::MAX
        || p.made.get().is_some()
    {
        return false;
    }
    p.queue_state.store(MAKING, Relaxed);
    true
}

// If a request has arrived while making this pipeline, the worker owns it
// until DONE is signalled. Otherwise leave the first draw free to retry.
pub(super) fn release_failed(p: &Pending) -> bool {
    let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if p.asked.load(Relaxed) != u64::MAX {
        return false;
    }
    p.queue_state.store(NOT_QUEUED, Relaxed);
    true
}

fn run(rx: mpsc::Receiver<Sample>, path: PathBuf) {
    // SAFETY: only the calling thread is affected.
    unsafe {
        use windows::Win32::System::Threading::*;
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    let mut plan = std::fs::metadata(&path)
        .ok()
        .filter(|m| m.len() <= 128 * 1024)
        .and_then(|_| std::fs::read_to_string(&path).ok())
        .map(|s| plan::Plan::parse(&s))
        .unwrap_or_default();
    let mut keys = plan.replay().into_iter().peekable();
    let mut dirty = false;
    let mut report = Instant::now();
    let (mut prefetched, mut ready_first, mut waited_first, mut over_20ms) =
        (0u64, 0u64, 0u64, 0u64);
    tracing::info!(candidates = keys.len(), "PSO lookahead: started");
    loop {
        let quit = STOP.load(Acquire);
        let replay = !quit
            && keys.peek().is_some()
            && LISTED_QUEUED.load(Acquire)
            && !HOLD.load(Acquire)
            && WAITING.load(Relaxed) == 0;
        let delay = if replay || quit {
            Duration::ZERO
        } else {
            Duration::from_millis(50)
        };
        for (key, cost) in rx
            .recv_timeout(delay)
            .ok()
            .into_iter()
            .chain(rx.try_iter().take(4096))
        {
            plan.used(&key, cost);
            if cost.is_zero() {
                ready_first += 1;
            } else {
                waited_first += 1;
            }
            if cost >= Duration::from_millis(20) {
                over_20ms += 1;
            }
            dirty = true;
        }
        if quit || report.elapsed() >= Duration::from_secs(20) {
            if dirty {
                let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
                match std::fs::write(&tmp, plan.encode()).and_then(|_| std::fs::rename(&tmp, &path))
                {
                    Ok(()) => dirty = false,
                    Err(e) => {
                        let _ = std::fs::remove_file(&tmp);
                        tracing::warn!(error=%e, "PSO lookahead: could not save ranking");
                    }
                }
            }
            tracing::info!(
                prefetched,
                ready_first,
                waited_first,
                over_20ms,
                "PSO lookahead: totals"
            );
            report = Instant::now();
        }
        if quit {
            break;
        }
        if !replay || WAITING.load(Relaxed) != 0 || STOP.load(Acquire) {
            continue;
        }
        let Some(key) = keys.next() else { continue };
        let p = SHARED
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .and_then(|map| map.get(&key))
            .cloned();
        if let Some(p) = p
            && super::workers()
            && claim(&p, super::waiting)
        {
            p.make_inner(true);
            prefetched += u64::from(p.made.get().is_some_and(Option::is_some));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn respects_queue_ownership_and_releases_failed_guesses() {
        let p = Pending::new(Vec::new(), None);
        assert!(!claim(&p, || 0));
        p.warmed.store(true, Relaxed);
        assert!(!claim(&p, || 1));
        for state in [super::super::QUEUED, super::super::REQUESTED, MAKING] {
            p.queue_state.store(state, Relaxed);
            assert!(!claim(&p, || 0));
            assert_eq!(p.queue_state.load(Relaxed), state);
        }
        p.queue_state.store(NOT_QUEUED, Relaxed);
        assert!(claim(&p, || 0));
        assert!(!claim(&p, || 0));
        assert!(release_failed(&p));
        assert!(p.made.get().is_none());
        assert!(claim(&p, || 0));
        p.asked.store(8, Relaxed);
        assert!(!release_failed(&p));
        assert_eq!(p.queue_state.load(Relaxed), MAKING);
        p.queue_state.store(NOT_QUEUED, Relaxed);
        assert!(!claim(&p, || 0));
    }
}
