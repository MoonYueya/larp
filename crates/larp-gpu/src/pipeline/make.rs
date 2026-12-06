//! Host pipelines are made by workers, from the start on: every pipeline
//! the list of an earlier run names ([`listed`], `super::created`) and
//! every one the title creates is queued at once, and the title is kept at
//! its menu until the queue is empty ([`holding_input`]), with the count
//! across the top of the picture ([`progress`]). Translating a shader and
//! the host driver's compile take from milliseconds to seconds each, and
//! the title draws with any of its 84,000 pipelines with no word before:
//! made at the first draw, each held the title's thread for its making
//! (one run: 1,050 first uses in 19 minutes of driving, 809 made by
//! title threads).
//!
//! A draw or dispatch whose pipeline is still not made (a first run has no
//! list, and the title creates its second batch 23 s before its world)
//! asks for it ahead of the queue and waits ([`ready`]).
//!
//! A graphics pipeline made before any draw asked for it is released as
//! soon as it is made ([`Pending::make`]): what its making leaves is its
//! cached blob on disk (`super::blobs`), compiled if the host had none or
//! refused the one it had, and the first draw with it makes it again from
//! that blob, in milliseconds, on the thread that asks ([`claim`]). Kept
//! alive, each of the 95,000 held its own cache of the driver's code and
//! its SPIR-V in the host's memory for the whole run (11.7 GB resident in
//! one run, the size of the blobs on disk), for the few thousand a
//! session draws with.
//!
//! A compute pipeline is kept from its making on, as the title holds its
//! own: it creates each of its few thousand before its world. They are the
//! slowest to make again from a blob, a thread that dispatches with one not
//! made makes it itself, and a dispatch dropped meanwhile loses what later
//! passes and frames read ([`Pending::lasting`]).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

pub(super) mod prefetch;

use super::Shader;
use super::host::{GraphicsState, HostPipeline};

/// What a host pipeline is made from, and the host pipeline once made.
pub(crate) struct Pending {
    shaders: Vec<Arc<Shader>>,
    pub(crate) graphics: Option<Box<GraphicsState>>,
    queue_state: AtomicU8,
    made: OnceLock<Option<HostPipeline>>,
    /// What identifies it across runs (shader containers and state).
    key: String,
    /// The frame a draw or dispatch first asked for it in ([`first_ask`]).
    asked: AtomicU64,
    /// It was made with nothing asking for it and released
    /// ([`Pending::make`]): the title's creation of it queues it no more
    /// ([`queue`]), the first draw or dispatch with it does.
    warmed: AtomicBool,
    keep_for_world: AtomicBool,
    /// Draws and dispatches dropped while it was being made: how many, the
    /// first and the last frame ([`note_dropped`]).
    #[cfg(feature = "diagnostics")]
    dropped: Mutex<Option<(u64, u64, u64)>>,
    /// When a budgeted wait first dropped a draw or dispatch with this
    /// pipeline ([`since_start_ms`]; `u64::MAX`: never). Within
    /// [`drop_grace`] of it a draw goes on being dropped while the pipeline
    /// is made; past it `ready` waits in full, so a one-time draw unknown to
    /// [`Pending::lasting`] is not lost to the budget for good (#335).
    dropped_at: AtomicU64,
    /// The quad mask variant of this one's pipeline ([`Pending::quad_of`]),
    /// made with its graphics state.
    base: Option<Arc<Pending>>,
}

// SAFETY: D3D12 objects are free-threaded; the graphics state (whose input
// elements point into its own names) is only read after creation.
unsafe impl Send for Pending {}
// SAFETY: as above.
unsafe impl Sync for Pending {}

impl Pending {
    pub(crate) fn new(shaders: Vec<Arc<Shader>>, graphics: Option<Box<GraphicsState>>) -> Pending {
        let key = key_of(shaders.iter().map(|s| (s.stage, s.hash.as_str())), graphics.as_deref());
        Pending {
            shaders,
            graphics,
            queue_state: AtomicU8::new(NOT_QUEUED),
            made: OnceLock::new(),
            key,
            asked: AtomicU64::new(u64::MAX),
            warmed: AtomicBool::new(false),
            keep_for_world: AtomicBool::new(false),
            #[cfg(feature = "diagnostics")]
            dropped: Mutex::new(None),
            dropped_at: AtomicU64::new(u64::MAX),
            base: None,
        }
    }

    /// What the quad mask variant of `base`'s host pipeline is made from
    /// (`super::quad_pipeline`): the same shaders and graphics state, and a key
    /// of its own.
    pub(crate) fn quad_of(base: &Arc<Pending>) -> Pending {
        Pending {
            shaders: base.shaders.clone(),
            graphics: None,
            queue_state: AtomicU8::new(NOT_QUEUED),
            made: OnceLock::new(),
            key: quad_key(&base.key),
            asked: AtomicU64::new(u64::MAX),
            warmed: AtomicBool::new(false),
            keep_for_world: AtomicBool::new(false),
            #[cfg(feature = "diagnostics")]
            dropped: Mutex::new(None),
            dropped_at: AtomicU64::new(u64::MAX),
            base: Some(base.clone()),
        }
    }

    /// What identifies it across runs ([`key_of`]).
    pub(crate) fn key(&self) -> &str {
        &self.key
    }

    /// Makes the host pipeline, and keeps it if it is a compute pipeline,
    /// if a draw has asked for it or if it cannot be made (which is kept
    /// as the answer); a graphics pipeline nothing has asked for is
    /// released, its blob on disk, and stands as not queued again. That
    /// choice is made under the queue's lock, where a first ask queues it
    /// ([`start`]): an ask before the choice is seen by it, and one after
    /// finds the pipeline not queued.
    fn make(&self) {
        self.make_inner(false);
    }

    // A lookahead claim is outside WAITING and must not publish a failed guess.
    fn make_inner(&self, speculative: bool) {
        if self.made.get().is_some() {
            return;
        }
        if let Some(why) = left_out(&self.shaders) {
            tracing::info!(pipeline = %self.key, reason = why, "pipeline: left out");
            let _ = self.made.set(None);
            notify_done();
            return;
        }
        let host = || match &self.base {
            None => HostPipeline::new(&self.shaders, self.graphics.as_deref(), false),
            Some(base) => {
                let made = HostPipeline::new(&self.shaders, base.graphics.as_deref(), true);
                if let Some(p) = &made {
                    tracing::debug!(shaders = ?self.shaders, pixel_stage_added = p.quad_stage, "quad mask variant: made");
                    #[cfg(feature = "diagnostics")]
                    crate::draw::quad_variant_made(p.quad_stage);
                }
                made
            }
        };
        // A graphics pipeline nothing has asked for is made only for its
        // blob (released below), so not at all when its blob is there
        // already (`super::blobs::unless_on_disk`): at a start after the
        // first, the listed ones were all read and created from their blobs
        // and released again, 102,687 in 43 to 47 s of the menu's hold
        // (two runs: 17 GB of blobs read). A draw asking for it
        // since makes it now; one asking later finds it released.
        // Make and retain recently drawn pipelines even if a disk blob exists.
        let wanted = !self.computes() && retain_from_history(&self.key);
        let warming = !speculative && !self.computes() && !wanted && !self.keep_for_world.load(Ordering::Relaxed)
            && self.asked.load(Ordering::Relaxed) == u64::MAX;
        let (mut made, passed) = super::blobs::unless_on_disk(warming, host);
        if passed {
            let released = {
                let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                let needed = self.keep_for_world.load(Ordering::Relaxed) || self.asked.load(Ordering::Relaxed) != u64::MAX;
                if !needed {
                    self.warmed.store(true, Ordering::Relaxed);
                    self.queue_state.store(NOT_QUEUED, Ordering::Relaxed);
                }
                !needed
            };
            if released {
                if let Some(key) = super::blobs::parse_hex_key(&self.key)
                    && let Some(blob_key) = super::blobs::take_last_blob_key()
                {
                    record_warm_pair(key, blob_key);
                }
                notify_done();
                return;
            }
            super::blobs::clear_last_blob();
            made = host();
        }
        if speculative && made.is_none() {
            // Retry if a draw raced this claim; otherwise let a future draw try normally.
            if prefetch::release_failed(self) {
                return;
            }
            made = host();
        }
        let compute = self.computes();
        let kept_compute = made.is_some() && compute;
        if !compute
            && made.is_some()
            && let Some(key) = super::blobs::parse_hex_key(&self.key)
            && let Some(blob_key) = super::blobs::take_last_blob_key()
        {
            record_warm_pair(key, blob_key);
        }
        let keep = speculative || made.is_none() || kept_compute || wanted || {
            let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
            let needed = self.keep_for_world.load(Ordering::Relaxed) || self.asked.load(Ordering::Relaxed) != u64::MAX;
            if !needed {
                self.warmed.store(true, Ordering::Relaxed);
                self.queue_state.store(NOT_QUEUED, Ordering::Relaxed);
            }
            needed
        };
        if keep {
            let kept = if kept_compute { &KEPT_COMPUTE } else { &KEPT_FOR_DRAWS };
            kept.fetch_add(u64::from(made.is_some()), Ordering::Relaxed);
            let _ = self.made.set(made);
        } else {
            RELEASED.fetch_add(1, Ordering::Relaxed);
            drop(made);
        }
        notify_done();
        #[cfg(feature = "diagnostics")]
        if let Some((count, first, last)) = self.dropped.lock().unwrap_or_else(|e| e.into_inner()).take() {
            tracing::debug!(
                count,
                first,
                last,
                shaders = %self.named(),
                "pipeline: made after draws or dispatches with it were dropped while it was being made"
            );
        }
    }

    /// Whether it is a compute pipeline.
    fn computes(&self) -> bool {
        matches!(self.shaders.as_slice(), [only] if only.stage == "compute")
    }

    /// Whether what a draw or dispatch with it would have written can be
    /// lost for good when it is dropped ([`wait_lasting`]): a dispatch's
    /// results are read by later passes and frames, and the title's
    /// decoration bake draws its characters' skin once, while it loads.
    fn lasting(&self) -> bool {
        self.computes()
            || self.shaders.iter().any(|s| crate::draw::BAKE_PIXEL_SHADERS.contains(&s.hash.as_str()))
    }

    /// Its shaders with the title's names for them, from their containers
    /// (diagnostics).
    #[cfg(feature = "diagnostics")]
    fn named(&self) -> String {
        let named: Vec<String> = self
            .shaders
            .iter()
            .map(|s| format!("{} {} {}", s.stage, s.hash, entry_name(&s.container).unwrap_or("?")))
            .collect();
        named.join(", ")
    }
}

/// What identifies a title pipeline across runs: its shaders, by stage and
/// container hash, and all its graphics state holds.
pub(crate) fn key_of<'a>(shaders: impl Iterator<Item = (&'a str, &'a str)>, graphics: Option<&GraphicsState>) -> String {
    let mut key = blake3::Hasher::new();
    for (stage, hash) in shaders {
        key.update(stage.as_bytes());
        key.update(hash.as_bytes());
    }
    key.update(graphics.map(|g| g.describe_cached()).unwrap_or_default().as_bytes());
    key.finalize().to_hex()[..32].to_owned()
}

/// The title's name of a shader (`PS_<name>_<hash>_Wrapped`), as its
/// container holds it (diagnostics).
#[cfg(feature = "diagnostics")]
fn entry_name(container: &[u8]) -> Option<&str> {
    const END: &[u8] = b"_Wrapped";
    let end = container.windows(END.len()).position(|w| w == END)? + END.len();
    let start = container[..end]
        .iter()
        .rposition(|b| !(b.is_ascii_alphanumeric() || *b == b'_'))
        .map_or(0, |i| i + 1);
    std::str::from_utf8(&container[start..end]).ok()
}

/// A draw or dispatch with `p` was dropped while it was being made
/// (diagnostics): its first such drop is said at once, with the shaders'
/// names; how many there were, and in which frames, when it is made. (The
/// frame lines' counts of drops by reason cover one second in five.)
#[cfg(feature = "diagnostics")]
pub(crate) fn note_dropped(p: &Pending) {
    let frame = crate::frame::current();
    let mut dropped = p.dropped.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((count, _, last)) = dropped.as_mut() {
        *count += 1;
        *last = frame;
        return;
    }
    *dropped = Some((1, frame, frame));
    drop(dropped);
    tracing::debug!(
        frame,
        lasting = p.lasting(),
        shaders = %p.named(),
        "pipeline: a draw or dispatch dropped while it is being made (the first with this pipeline)"
    );
}

/// Why a pipeline has no host pipeline (diagnostics): its shaders that do
/// not translate, else "refused" or "being made"; `None` if it has one.
#[cfg(feature = "diagnostics")]
pub(crate) fn missing(p: &Pending) -> Option<String> {
    match p.made.get() {
        Some(Some(_)) => None,
        None => Some("being made".into()),
        Some(None) => {
            let failed: Vec<String> = p
                .shaders
                .iter()
                .filter(|s| matches!(s.translated.get(), Some(None)))
                .map(|s| format!("{} {}", s.stage, s.hash))
                .collect();
            Some(if failed.is_empty() {
                format!("refused {:?}", p.shaders)
            } else {
                failed.join(" + ")
            })
        }
    }
}

/// Graphics pipelines kept for the draws that asked for them, compute
/// pipelines (all kept), and the graphics pipelines released as soon as
/// made because nothing had asked ([`Pending::make`]).
static KEPT_FOR_DRAWS: AtomicU64 = AtomicU64::new(0);
static KEPT_COMPUTE: AtomicU64 = AtomicU64::new(0);
static RELEASED: AtomicU64 = AtomicU64::new(0);

/// Signalled whenever a worker has made a pipeline.
static DONE: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());
/// Number of title threads currently blocked waiting on `DONE`.
static DONE_WAITERS: AtomicUsize = AtomicUsize::new(0);
/// Signalled whenever `WAITING` drops to zero.
static DRAINED: (Mutex<()>, Condvar) = (Mutex::new(()), Condvar::new());

struct DoneWaiter;

impl DoneWaiter {
    fn enter() -> Self {
        DONE_WAITERS.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for DoneWaiter {
    fn drop(&mut self) {
        DONE_WAITERS.fetch_sub(1, Ordering::Release);
    }
}

fn notify_done() {
    std::sync::atomic::fence(Ordering::SeqCst);
    if DONE_WAITERS.load(Ordering::Acquire) > 0 {
        let (lock, done) = &DONE;
        let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
        done.notify_all();
    }
}

/// Waiting allowed per title frame, over all threads.
const WAIT_BUDGET: Duration = Duration::from_millis(500);

/// Pipelines queued and not made yet.
static WAITING: AtomicU64 = AtomicU64::new(0);

/// Pipelines queued and not made yet (for the frame line).
pub(crate) fn waiting() -> u64 {
    WAITING.load(Ordering::Relaxed)
}

/// The host pipeline if it is made (or is made within the frame's budget);
/// queues it on first use.
pub(crate) fn ready(p: &Arc<Pending>) -> Option<&HostPipeline> {
    let frame = crate::frame::current();
    let first = p.asked.load(Ordering::Relaxed) == u64::MAX
        && p.asked.compare_exchange(u64::MAX, frame, Ordering::Relaxed, Ordering::Relaxed).is_ok();
    if first {
        if !p.computes() {
            super::used::note(&p.key);
        }
        if let Some(base) = &p.base {
            // The next start makes the variant with its pipeline ([`listed`]).
            super::created::note_quad(&base.key);
        }
    }
    let measure = first && prefetch::enabled() && !p.computes();
    let began = (measure && p.made.get().is_none()).then(Instant::now);
    if p.made.get().is_none() {
        start(p, REQUESTED);
        if !p.lasting()
            && in_drop_grace(p.dropped_at.load(Ordering::Relaxed), since_start_ms(), drop_grace())
            && let Some(budget) = pipeline_wait_budget()
        {
            wait_budgeted(p, frame, budget);
            if p.made.get().is_none() {
                // This pipeline has now lost a draw to the budget: draws
                // with it go on being dropped while it is made, for the
                // grace at most; then they wait in full (below), so an
                // unknown one-time draw is not lost for good (#335).
                let _ = p.dropped_at.compare_exchange(u64::MAX, since_start_ms(), Ordering::Relaxed, Ordering::Relaxed);
            }
        } else if waits_for_all() {
            wait_for(p, frame);
        } else {
            wait(p, frame);
            if p.made.get().is_none() && p.lasting() && p.asked.load(Ordering::Relaxed) == frame {
                wait_lasting(p, frame);
            }
        }
    }
    let result = p.made.get()?.as_ref();
    if measure && result.is_some() {
        prefetch::used(p, began.map_or(Duration::ZERO, |t| t.elapsed()));
    }
    result
}

/// Milliseconds since the first ask for the time ([`Pending::dropped_at`]).
fn since_start_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// Whether a draw with a pipeline first budget-dropped at `dropped_at`
/// (`u64::MAX`: never) may still be budget-dropped at `now`.
fn in_drop_grace(dropped_at: u64, now: u64, grace: u64) -> bool {
    dropped_at == u64::MAX || now.saturating_sub(dropped_at) < grace
}

/// How long after a pipeline's first budget-dropped draw its draws go on
/// being dropped while it is made (`LARP_PIPELINE_DROP_GRACE_MS`, 2500 by
/// default; 0: none, the next ask waits in full as in v1.1.6).
///
/// Waiting in full from the second ask on (v1.1.6, for #335) held the
/// title's recording threads for the whole compile of every pipeline met
/// while driving: one run's capture had them waiting 150 to 580 ms in
/// `ready` from mesh dispatches and indirect draws, each a hitch of the
/// frame, while the driver compiled on its own threads for up to 2.4 s.
/// What draws every frame loses a frame or a few of one object meanwhile
/// (it shows when made); the one-time work #335 found (lookup tables,
/// decoration blends) is `lasting` and waited for regardless. Graphics
/// pipelines take a driver at most 2.1 s, 90% under 0.45 s.
fn drop_grace() -> u64 {
    static GRACE: OnceLock<u64> = OnceLock::new();
    *GRACE.get_or_init(|| {
        let grace = std::env::var("LARP_PIPELINE_DROP_GRACE_MS")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .unwrap_or(2500);
        if pipeline_wait_budget().is_some() {
            tracing::info!(
                grace_ms = grace,
                "pipelines: draws with a pipeline still being made go on being dropped for this long after its first \
                 (LARP_PIPELINE_DROP_GRACE_MS), then wait for it"
            );
        }
        grace
    })
}

fn parse_wait_budget(raw: Option<&str>) -> Option<Duration> {
    let ms = raw?.trim().parse::<u64>().ok()?;
    (ms > 0).then(|| Duration::from_millis(ms))
}

/// Opt-in per-frame wait budget (`LARP_PIPELINE_WAIT_MS=<ms>`) for
/// non-lasting graphics pipelines. Unset or 0 keeps the default wait path.
fn pipeline_wait_budget() -> Option<Duration> {
    static BUDGET: OnceLock<Option<Duration>> = OnceLock::new();
    *BUDGET.get_or_init(|| {
        let budget = parse_wait_budget(std::env::var("LARP_PIPELINE_WAIT_MS").ok().as_deref());
        if let Some(d) = budget {
            tracing::info!(
                budget_ms = d.as_millis() as u64,
                "pipelines: graphics pipelines use opt-in per-frame wait budget (LARP_PIPELINE_WAIT_MS)"
            );
        }
        budget
    })
}

/// Whether a draw or dispatch whose pipeline is being made waits for it,
/// however long that takes: nothing is dropped for a pipeline that is
/// being made. On where the title's watchdog can be fed
/// ([`feed_watchdog_at`]: this build of the title); otherwise the frame's
/// budget ([`wait`]) and the waits past it ([`wait_lasting`]).
///
/// Two cold runs dropped the first frames of work the title
/// sets up once and then carries from frame to frame (hair strands, the
/// sky's and the lights' caches), and stayed wrong minutes after every
/// pipeline was made (hair broken, the scene darker); a warm run,
/// same build, dropped almost nothing and was right. A warm run's late
/// pipeline is rare (18 first drops in all of it) and costs one load or
/// compile (a tenth of a second mostly; graphics ones are made on the
/// waiting thread), so it is waited for too.
fn waits_for_all() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = HEARTBEAT.load(Ordering::Relaxed) != 0;
        tracing::info!(
            on,
            "pipelines: draws and dispatches wait for every pipeline being made, however long (where the title's \
             watchdog is fed)"
        );
        on
    })
}

/// The title's watchdog heartbeat (0: not known for this build).
static HEARTBEAT: AtomicUsize = AtomicUsize::new(0);

/// The title's watchdog heartbeat is at `at` (`larp_loader::watchdog_heartbeat`).
pub(crate) fn feed_watchdog_at(at: usize) {
    HEARTBEAT.store(at, Ordering::Relaxed);
    feeder();
}

/// Whether the watchdog is fed for the whole run and not only while a title
/// thread waits for a pipeline: with GPU-based validation on
/// (`LARP_D3D12_GBV` with the debug layer; `crate::host`). Validation
/// patches every shader, a pipeline's first use then takes a third of a
/// second to a second with no title thread in [`wait_for`], and the
/// world's first frame outlasts the watchdog's 30 seconds (one run
/// was ended by the watchdog). A frame's time under validation
/// says nothing the watchdog should judge.
fn feeds_always() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var_os("LARP_D3D12_DEBUG").is_some()
            && std::env::var_os("LARP_D3D12_GBV").is_some()
    })
}

/// Title threads waiting in [`wait_for`] now.
static IN_WAIT: AtomicU64 = AtomicU64::new(0);

/// A stretch of time in which title threads waited for pipelines
/// ([`wait_for`]), from the first wait to the last one's end with less
/// than a second between waits.
struct Episode {
    began: Instant,
    frame: u64,
    /// Library loads and compiles so far when it began, and those made by
    /// title threads ([`MADE_HERE`]).
    made: u64,
    here: u64,
    waits: u64,
    longest: Duration,
    /// When the last wait ended (`None` while one is under way).
    ended: Option<Instant>,
    /// When it was last said while under way ([`tell_episode`]).
    told: Option<Instant>,
}

static EPISODE: Mutex<Option<Episode>> = Mutex::new(None);

/// Library loads and compiles so far.
fn made_so_far() -> u64 {
    super::blobs::MADE.load(Ordering::Relaxed) + super::blobs::LOADED.load(Ordering::Relaxed)
}

/// Episodes under a second, and their milliseconds (said in the
/// "host pipelines: all made" line).
static SHORT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Waits for `p` until it is made: on this thread if no worker has taken
/// it, else until the worker is done. The watchdog is fed meanwhile
/// ([`feeder`]).
///
/// A compute pipeline is made here too, not put at the front of the queue
/// for a worker: in one cold run a thread that waited hid the title's next
/// dispatch, so one pipeline was made at a time (240 compute
/// pipelines, one or two in flight, 7 of the 8 workers idle). With every
/// pipeline queued at creation ([`created`]) the workers are all busy, and
/// a pipeline put at the front waited for one of them to come free; made
/// here, the title's next need is a compiler of its own beside the
/// workers. (The budgeted waits leave compute to the workers: a compile
/// can take many seconds, and those waits can end.)
fn wait_for(p: &Arc<Pending>, frame: u64) {
    let _zone = larp_tracy::zone!("pipeline: wait until made");
    feeder();
    if IN_WAIT.fetch_add(1, Ordering::Relaxed) == 0 {
        let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
        match episode.as_mut() {
            Some(e) => e.ended = None,
            None => {
                *episode = Some(Episode {
                    began: Instant::now(),
                    frame,
                    made: made_so_far(),
                    here: MADE_HERE.load(Ordering::Relaxed),
                    waits: 0,
                    longest: Duration::ZERO,
                    ended: None,
                    told: None,
                })
            }
        }
    }
    let started = Instant::now();
    let here = claim(p);
    if here {
        let _noted = crate::stall::doing(crate::stall::Doing::PipelineMake, frame);
        make_here(p);
    } else {
        let _noted = crate::stall::doing(crate::stall::Doing::PipelineWait, frame);
        let _waiter = DoneWaiter::enter();
        let (lock, done) = &DONE;
        let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut said = Duration::from_secs(60);
        while p.made.get().is_none() {
            held = done.wait_timeout(held, Duration::from_secs(1)).unwrap_or_else(|e| e.into_inner()).0;
            if started.elapsed() >= said {
                said *= 2;
                tracing::warn!(
                    s = started.elapsed().as_secs(),
                    being_made = waiting(),
                    shaders = ?p.shaders,
                    "pipeline: a draw or dispatch is still waiting for it"
                );
            }
        }
    }
    let waited = started.elapsed();
    if long_in_play(waited, holding_input()) {
        // Said for the first 16 and then at each power of two: which pipeline
        // a frame of the world stood for, and whether this thread made it.
        static SAID: AtomicU64 = AtomicU64::new(0);
        let nth = SAID.fetch_add(1, Ordering::Relaxed) + 1;
        if nth <= 16 || nth.is_power_of_two() {
            tracing::info!(
                ms = waited.as_millis() as u64,
                made_by_this_thread = here,
                compute = p.computes(),
                lasting = p.lasting(),
                shaders = ?p.shaders,
                nth,
                "pipeline: a draw or dispatch waited for its pipeline in play"
            );
        }
    }
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(e) = episode.as_mut() {
        e.waits += 1;
        e.longest = e.longest.max(waited);
        if IN_WAIT.fetch_sub(1, Ordering::Relaxed) == 1 {
            e.ended = Some(Instant::now());
        }
    } else {
        IN_WAIT.fetch_sub(1, Ordering::Relaxed);
    }
}

/// A wait for a pipeline long enough to be seen as a hitch.
const LONG_WAIT: Duration = Duration::from_millis(250);

/// Whether a wait of `waited` is said in the log ([`wait_for`]): a long one
/// once the title has its input (while it is held at its menu every draw
/// waits for the pipelines being made, and the count across the top says so).
fn long_in_play(waited: Duration, holding: bool) -> bool {
    !holding && waited >= LONG_WAIT
}

/// Ends the episode if no wait is under way and the last ended a second
/// ago or more: said in a line if it took a second or more.
fn end_episode() {
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = episode.as_ref() else { return };
    let Some(ended) = e.ended else { return };
    if IN_WAIT.load(Ordering::Relaxed) != 0 || ended.elapsed() < Duration::from_secs(1) {
        return;
    }
    let took = ended.duration_since(e.began);
    if took >= Duration::from_secs(1) {
        tracing::debug!(
            frames_begun_meanwhile = crate::frame::current().saturating_sub(e.frame),
            first_frame = e.frame,
            s = format_args!("{:.1}", took.as_secs_f64()),
            pipelines_made_meanwhile = made_so_far().saturating_sub(e.made),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed).saturating_sub(e.here),
            waits = e.waits,
            longest_s = format_args!("{:.1}", e.longest.as_secs_f64()),
            still_being_made = waiting(),
            "pipelines: title threads waited for pipelines being made"
        );
    } else {
        SHORT[0].fetch_add(1, Ordering::Relaxed);
        SHORT[1].fetch_add(took.as_millis() as u64, Ordering::Relaxed);
    }
    *episode = None;
}

/// Says an episode under way every 30 s (its end is said by
/// [`end_episode`]; in one run it never ended, and no single wait reached
/// the minute that [`wait_for`] warns at): how long so far, the pipelines
/// made meanwhile (by anyone: loaded or compiled), and who is making what.
fn tell_episode() {
    const EVERY: Duration = Duration::from_secs(30);
    let mut episode = EPISODE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(e) = episode.as_mut() else { return };
    if e.told.unwrap_or(e.began).elapsed() < EVERY {
        return;
    }
    e.told = Some(Instant::now());
    let workers = WORKERS.load(Ordering::Relaxed);
    let busy = BUSY.load(Ordering::Relaxed);
    tracing::debug!(
        s = e.began.elapsed().as_secs(),
        first_frame = e.frame,
        frames_begun_meanwhile = crate::frame::current().saturating_sub(e.frame),
        pipelines_made_meanwhile = made_so_far().saturating_sub(e.made),
        made_by_title_threads = MADE_HERE.load(Ordering::Relaxed).saturating_sub(e.here),
        waits_ended = e.waits,
        title_threads_waiting = IN_WAIT.load(Ordering::Relaxed),
        title_threads_making = HERE_NOW.load(Ordering::Relaxed),
        workers_making = busy,
        workers_idle = workers.saturating_sub(busy),
        being_made = waiting(),
        "pipelines: title threads are waiting for pipelines being made (every 30 s while it lasts)"
    );
}

/// Starts, once, the thread that feeds the title's watchdog twice a second
/// while pipelines are queued or being made ([`WAITING`]) or a title thread
/// waits for one, or all the time ([`feeds_always`]) (its heartbeat changes,
/// as when the title advances: the watchdog ends the title after 30 seconds
/// without a change), and ends the wait episodes ([`end_episode`]).
///
/// While the queue is not empty, and not only while a title thread waits
/// in here: at its start the title maps its memory pool for some hundred
/// frames' worth of time without ending a frame, in no call of ours, and
/// that stretch grows with what the workers compile beside it (2.3 s with
/// every pipeline loaded from its blob in one run; with the blobs refused
/// and compiled anew, 88 s in another, and three more were ended by
/// the watchdog 30 s into it with no wait of ours under way).
fn feeder() {
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("larp-watchdog-feed".into()).spawn(|| {
            let mut fed = false;
            loop {
                std::thread::sleep(Duration::from_millis(500));
                let at = HEARTBEAT.load(Ordering::Relaxed);
                if at != 0
                    && (WAITING.load(Ordering::Relaxed) != 0
                        || IN_WAIT.load(Ordering::Relaxed) != 0
                        || AT_PHASES.load(Ordering::Relaxed)
                        || feeds_always())
                {
                    // SAFETY: the heartbeat of this build of the title
                    // (`larp_loader::watchdog_heartbeat`), an aligned
                    // 8-byte value in its mapped data; the title only
                    // stores times there and compares them.
                    unsafe { (*(at as *const AtomicU64)).fetch_add(1, Ordering::Relaxed) };
                    FEEDS.fetch_add(1, Ordering::Relaxed);
                    if !fed {
                        fed = true;
                        if feeds_always() {
                            tracing::info!("title's watchdog: fed for the whole run (GPU-based validation is on)");
                        } else {
                            tracing::info!("title's watchdog: fed while pipelines are being made");
                        }
                    }
                }
                end_episode();
                tell_episode();
            }
        });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "title's watchdog: no thread to feed it");
        }
    });
}

/// Times the watchdog was fed ([`feeder`]).
static FEEDS: AtomicU64 = AtomicU64::new(0);

/// The waits past the frame's budget ([`wait_lasting`]) go only to work
/// the title asks for once (as first made they did not):
///
/// - Only in the frame a pipeline is first asked for. A program the title
///   runs every frame asks again in the next one and loses one frame's
///   output; one it runs once has no next frame. At world entry in one cold run
///   753 pipelines' lasting work and 562 others
///   were dropped in one frame; "made after drops" showed most of them
///   running every frame (CS_ComputeImposterTransform: 16,294 dispatches
///   dropped over 54 frames), and 15 of the 17 waits were lost, at
///   4 s a frame, until the 60 s the run had were gone.
/// - The pipeline waited for goes to the front of the queue: it waited
///   behind the 1,145 asked for before it, which a 4 s wait cannot outlast.
/// - In place of 60 s per run: waits bank a quarter of the time that
///   passes, up to this, so later once-work (a character baked as it
///   streams in) still finds some, and frames are held for no more than a
///   quarter of any long stretch.
const LASTING_BANK: Duration = Duration::from_secs(8);

/// Puts `p`, asked for and not taken by a worker yet, at the front of the queue.
fn bump(p: &Arc<Pending>) {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    queue.bump(p);
}

/// A draw or dispatch keeps what it would write when its pipeline is still
/// being made:
///
/// - A graphics pipeline no worker has taken yet is made by the title's
///   thread that waits for it, within the frame's wait ([`wait`]), not
///   behind the queued ones. In one run the workers were
///   at the compute programs a change had made new (1,757 queued), and the
///   decoration bake's first draw (`PS_BakeDecorations`) waited
///   its 500 ms for one of them to come free and was dropped: its pipeline
///   was made 0.8 s after its first bind, the driver's part in 11 ms.
///   Graphics pipelines took a driver at most 2.1 s in those runs
///   (90% under 0.45 s); compute pipelines up to 14 s (90% under 2.6 s),
///   and are left to the workers.
/// - A draw or dispatch whose loss lasts ([`Pending::lasting`]) waits on
///   past the frame's wait ([`wait_lasting`]).
///
/// Takes `p` from the queue for the calling thread to make, if it is queued
/// and no worker has taken it ([`Queue::pop`] passes it over then); whether
/// it did.
fn claim(p: &Pending) -> bool {
    let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    let state = p.queue_state.load(Ordering::Relaxed);
    if state != QUEUED && state != REQUESTED {
        return false;
    }
    p.queue_state.store(MAKING, Ordering::Relaxed);
    true
}

/// Makes `p` on this thread ([`claim`]ed): counted as a worker counts it,
/// and the last one made says the queue ran out as a worker would (in one run
/// title threads made the last ones of world entry, and the "all
/// made" line after it never came).
fn make_here(p: &Pending) {
    HERE_NOW.fetch_add(1, Ordering::Relaxed);
    p.make();
    HERE_NOW.fetch_sub(1, Ordering::Relaxed);
    MADE_HERE.fetch_add(1, Ordering::Relaxed);
    finished();
}

/// Pipelines made by the title's threads that waited for them ([`claim`]).
static MADE_HERE: AtomicU64 = AtomicU64::new(0);
/// Title threads making a pipeline now ([`make_here`]), workers making one
/// now, and workers started ([`workers`]).
static HERE_NOW: AtomicU64 = AtomicU64::new(0);
static BUSY: AtomicU64 = AtomicU64::new(0);
static WORKERS: AtomicU64 = AtomicU64::new(0);

/// Pipelines being made now, by workers and by title threads.
pub(crate) fn making_now() -> u64 {
    BUSY.load(Ordering::Relaxed) + HERE_NOW.load(Ordering::Relaxed)
}

/// What all of a frame's waits past its budget may take ([`wait_lasting`]).
const LASTING_FRAME: Duration = Duration::from_secs(4);

/// Waits on for `p` after the frame's budget ([`wait`]) when what its draw
/// or dispatch writes would be lost for good: up to [`LASTING_FRAME`] for
/// all of a frame's such waits together, and what is banked
/// ([`LASTING_BANK`]), so no frame is held anywhere near the title's watchdog (about 30 s
/// without its main thread advancing, `larp-loader` `hooks`). A compute
/// pipeline is waited for, not made here: one can take a driver many
/// seconds, and a wait can end.
fn wait_lasting(p: &Arc<Pending>, frame: u64) {
    let _zone = larp_tracy::zone!("pipeline: wait past the frame's budget");
    /// The frame `frame_spent` is of; what was taken of it; what is
    /// banked ([`LASTING_BANK`]) and when that was last counted.
    struct Spent {
        frame: u64,
        frame_spent: Duration,
        bank: Option<(Duration, Instant)>,
    }
    static SPENT: Mutex<Spent> = Mutex::new(Spent {
        frame: u64::MAX,
        frame_spent: Duration::ZERO,
        bank: None,
    });
    let left = {
        let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
        if spent.frame != frame {
            (spent.frame, spent.frame_spent) = (frame, Duration::ZERO);
        }
        let now = Instant::now();
        let (banked, at) = spent.bank.unwrap_or((LASTING_BANK, now));
        let room = (banked + now.duration_since(at) / 4).min(LASTING_BANK);
        spent.bank = Some((room, now));
        let left = LASTING_FRAME.saturating_sub(spent.frame_spent).min(room);
        spent.frame_spent += left;
        if let Some((banked, _)) = spent.bank.as_mut() {
            *banked = banked.saturating_sub(left);
        }
        left
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    if !p.computes() && claim(p) {
        make_here(p);
    } else {
        bump(p);
        until_made(p, left);
    }
    let waited = started.elapsed().min(left);
    {
        let mut spent = SPENT.lock().unwrap_or_else(|e| e.into_inner());
        if spent.frame == frame {
            spent.frame_spent = spent.frame_spent.saturating_sub(left - waited);
        }
        if let Some((banked, _)) = spent.bank.as_mut() {
            *banked = (*banked + (left - waited)).min(LASTING_BANK);
        }
    }
    let kept = p.made.get().is_some();
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::debug!(
            frame,
            ms = waited.as_millis() as u64,
            kept,
            "pipeline: a draw or dispatch whose loss would last waited for it past the frame's budget (the first)"
        );
    });
    KEPT[usize::from(!kept)].fetch_add(1, Ordering::Relaxed);
    KEPT_MS.fetch_add(waited.as_millis() as u64, Ordering::Relaxed);
}

/// Waits past the frames' budgets ([`wait_lasting`]) that ended with the
/// pipeline made, and those that did not; and their milliseconds.
static KEPT: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static KEPT_MS: AtomicU64 = AtomicU64::new(0);

/// Waits until `p` is made or `left` has passed.
fn until_made(p: &Pending, left: Duration) {
    if p.made.get().is_some() {
        return;
    }
    let started = Instant::now();
    let _waiter = DoneWaiter::enter();
    let (lock, done) = &DONE;
    let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
    while p.made.get().is_none() {
        let rest = left.saturating_sub(started.elapsed());
        if rest.is_zero() {
            break;
        }
        held = done.wait_timeout(held, rest).unwrap_or_else(|e| e.into_inner()).0;
    }
}

/// The key of the quad mask variant of the pipeline with `key`.
fn quad_key(key: &str) -> String {
    blake3::hash(format!("{key} quad mask").as_bytes()).to_hex()[..32].to_owned()
}

/// Title pipelines by key: the title's creation of one the list named
/// gets the one queued or made already, and so does a second creation of
/// the same.
static SHARED: Mutex<Option<HashMap<String, Arc<Pending>>>> = Mutex::new(None);

/// The one pipeline with `p`'s key.
pub(crate) fn shared(p: Pending) -> Arc<Pending> {
    let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    shared.get_or_insert_with(HashMap::new).entry(p.key.clone()).or_insert_with(|| Arc::new(p)).clone()
}

/// Hands `p` to the workers unless it is queued or made, or one of its
/// shaders is skipped (`LARP_SKIP_PIPELINES`).
fn queue(p: &Arc<Pending>) {
    // One made and released already has its blob: its first draw makes it.
    if p.warmed.load(Ordering::Relaxed) && !p.keep_for_world.load(Ordering::Relaxed) {
        return;
    }
    if super::skipped_shader(&p.shaders).is_none() && !p.shaders.is_empty() {
        start(p, QUEUED);
    }
}

/// At the title's creation of a pipeline: the one with its key, queued for
/// the workers. The first creation starts the listed ones ([`listed`]).
pub(crate) fn created(p: Pending) -> Arc<Pending> {
    static LISTED: std::sync::Once = std::sync::Once::new();
    LISTED.call_once(listed);
    LAST_CREATED_MS.store(crate::host::now_ms(), Ordering::Relaxed);
    CREATED[usize::from(p.computes())].fetch_add(1, Ordering::Relaxed);
    let p = shared(p);
    mark_world_pipeline(&p);
    queue(&p);
    p
}

// Keep only title-created graphics PSOs from after menu prewarm through
// the first render-phase setup. The on-disk key and DXIL are unchanged.
const WORLD_KEEP_CAP: usize = 256;
static WORLD_KEEP_SLOTS: AtomicUsize = AtomicUsize::new(0);
static PHASES_DONE: AtomicBool = AtomicBool::new(false);

fn reserve_world_slot(slots: &AtomicUsize) -> bool {
    slots.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| (n < WORLD_KEEP_CAP).then_some(n + 1)).is_ok()
}

fn mark_world_pipeline(p: &Pending) {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    if p.computes() || p.shaders.is_empty() || !WORLD_LOAD_WINDOW.load(Ordering::Acquire)
        || PHASES_DONE.load(Ordering::Relaxed) || p.made.get().is_some()
        || super::used::wanted(p.key())
        || !*ENABLED.get_or_init(|| std::env::var("LARP_KEEP_WORLD_LOAD").as_deref() != Ok("0"))
    {
        return;
    }
    let _queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if !PHASES_DONE.load(Ordering::Relaxed) && !p.keep_for_world.load(Ordering::Relaxed) && reserve_world_slot(&WORLD_KEEP_SLOTS) {
        p.keep_for_world.store(true, Ordering::Relaxed);
    }
}

const WARM_INDEX_MAGIC: &[u8; 8] = b"VICBIDX2";
const WARM_INDEX_FILE: &str = "blobs-index-v2.bin";

static WARM_PAIRS: Mutex<Option<HashMap<[u8; 16], [u8; 16]>>> = Mutex::new(None);
static WARM_DIRTY: AtomicBool = AtomicBool::new(false);
static WARM_SKIPPED: AtomicU64 = AtomicU64::new(0);
static LISTED_COUNT: AtomicU64 = AtomicU64::new(0);
static LAST_CREATED_MS: AtomicU64 = AtomicU64::new(0);

fn record_warm_pair(pending_key: [u8; 16], blob_key: [u8; 16]) {
    let mut guard = WARM_PAIRS.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    if map.insert(pending_key, blob_key) != Some(blob_key) {
        WARM_DIRTY.store(true, Ordering::Release);
    }
}

// The index is only a prewarm hint; requested pipelines still derive their
// real content key and follow the normal blob and driver validation path.
// Keep it across packaging/launcher changes, not across pipeline semantics
// changes. If new inputs to pending-key generation or host creation are
// introduced, add them here (or bump the index version).
fn warm_sources() -> &'static [u8; 32] {
    static SOURCES: OnceLock<[u8; 32]> = OnceLock::new();
    SOURCES.get_or_init(|| {
        let mut h = blake3::Hasher::new();
        let inputs = [
            env!("CARGO_PKG_VERSION"),
            include_str!("../pipeline.rs"),
            include_str!("host.rs"),
            include_str!("blobs.rs"),
            include_str!("../shader_cache.rs"),
            include_str!("../shader_replace.rs"),
            // Unlike the DXIL cache, this index is shared by all shaders.
            include_str!("../../../larp-shader/src/emit/by_hash/alike.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/batched_lane_reads.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/chosen_samplers.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/code.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/counted_views.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/defrag_scan.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/exchanged_adds.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/half_wave_lds.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/idle_lds_reads.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/ordered_views.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/own_barriers.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/rules.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/stripped_gone.rs"),
            include_str!("../../../larp-shader/src/emit/by_hash/whole.rs"),
            include_str!("../../../larp-shader/src/emit/sites/table.rs"),
        ];
        for input in larp_shader::sources().iter().copied().chain(inputs) {
            h.update(&(input.len() as u64).to_le_bytes());
            h.update(input.as_bytes());
        }
        *h.finalize().as_bytes()
    })
}

fn warm_fingerprint() -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(WARM_INDEX_MAGIC);
    h.update(warm_sources());
    if crate::host::host().is_some() {
        crate::descriptor::host::probe_view_limit();
    }
    crate::shader_replace::fingerprint(&mut h);
    h.update(&larp_shader::emit::view_title_limit().to_le_bytes());
    h.update(&[u8::from(larp_shader::emit::host_uses_wave32())]);
    h.update(&larp_shader::emit::host_float_bits().to_le_bytes());
    for var in [
        "LARP_WAVE32",
        "LARP_D3D12_DEBUG",
        "LARP_D3D12_GBV",
        "LARP_LEAVE_OUT",
        "LARP_AMD_GLASS_PREPASS",
    ].into_iter().chain(larp_shader::SWITCHES.iter().copied()) {
        h.update(var.as_bytes());
        h.update(&[0]);
        if let Some(val) = std::env::var_os(var) {
            h.update(&[1]);
            h.update(val.to_string_lossy().as_bytes());
        } else {
            h.update(&[0]);
        }
    }
    if let Some(host) = crate::host::host() {
        h.update(&[
            1,
            u8::from(host.mesh_shaders()),
            u8::from(host.depth_bounds()),
            u8::from(host.is_amd()),
        ]);
    } else {
        h.update(&[0]);
    }
    *h.finalize().as_bytes()
}

fn encode_warm_index(fingerprint: &[u8; 32], pairs: &HashMap<[u8; 16], [u8; 16]>) -> Vec<u8> {
    let mut entries: Vec<([u8; 16], [u8; 16])> = pairs.iter().map(|(&k, &v)| (k, v)).collect();
    entries.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let mut out = Vec::with_capacity(8 + 32 + 8 + entries.len() * 32 + 32);
    out.extend_from_slice(WARM_INDEX_MAGIC);
    out.extend_from_slice(fingerprint);
    out.extend_from_slice(&(entries.len() as u64).to_le_bytes());
    for (pk, bk) in entries {
        out.extend_from_slice(&pk);
        out.extend_from_slice(&bk);
    }
    let digest = blake3::hash(&out);
    out.extend_from_slice(digest.as_bytes());
    out
}

fn decode_warm_index(bytes: &[u8], expected_fp: &[u8; 32]) -> Option<HashMap<[u8; 16], [u8; 16]>> {
    const MIN_LEN: usize = 8 + 32 + 8 + 32;
    if bytes.len() < MIN_LEN || &bytes[..8] != WARM_INDEX_MAGIC || &bytes[8..40] != expected_fp {
        return None;
    }
    let payload_len = bytes.len() - 32;
    if &bytes[payload_len..] != blake3::hash(&bytes[..payload_len]).as_bytes() {
        return None;
    }
    let count = usize::try_from(u64::from_le_bytes(bytes[40..48].try_into().ok()?)).ok()?;
    let expected_payload = 48usize.checked_add(count.checked_mul(32)?)?;
    if expected_payload != payload_len {
        return None;
    }
    let mut map = HashMap::with_capacity(count);
    for chunk in bytes[48..payload_len].chunks_exact(32) {
        let mut pk = [0u8; 16];
        let mut bk = [0u8; 16];
        pk.copy_from_slice(&chunk[..16]);
        bk.copy_from_slice(&chunk[16..]);
        map.insert(pk, bk);
    }
    Some(map)
}

fn load_warm_index(dir: &std::path::Path, fp: &[u8; 32]) -> HashMap<[u8; 16], [u8; 16]> {
    let began = Instant::now();
    let (pairs, status) = match std::fs::read(dir.join(WARM_INDEX_FILE)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (None, "missing"),
        Err(_) => (None, "unreadable"),
        Ok(bytes) if bytes.len() >= 40 && &bytes[..8] == WARM_INDEX_MAGIC && &bytes[8..40] != fp => {
            (None, "fingerprint mismatch")
        }
        Ok(bytes) => match decode_warm_index(&bytes, fp) {
            Some(pairs) => (Some(pairs), "loaded"),
            None => (None, "invalid"),
        },
    };
    tracing::info!(status, pairs = pairs.as_ref().map_or(0, HashMap::len), ms = began.elapsed().as_millis() as u64,
        "pipeline warm index");
    pairs.unwrap_or_default()
}

fn write_warm_encoded(dir: &std::path::Path, encoded: &[u8]) -> std::io::Result<()> {
    let path = dir.join(WARM_INDEX_FILE);
    let tmp = dir.join(format!("{WARM_INDEX_FILE}.{}.tmp", std::process::id()));
    let write_res = std::fs::create_dir_all(dir)
        .and_then(|()| std::fs::write(&tmp, encoded))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if write_res.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    write_res
}

#[cfg(test)]
fn write_warm_index(
    dir: &std::path::Path,
    fp: &[u8; 32],
    pairs: &HashMap<[u8; 16], [u8; 16]>,
) -> std::io::Result<()> {
    let encoded = encode_warm_index(fp, pairs);
    write_warm_encoded(dir, &encoded)
}

pub(crate) fn save_warm_index() {
    if !WARM_DIRTY.swap(false, Ordering::AcqRel) {
        return;
    }
    let Some(dir) = super::blobs::entries_dir() else {
        return;
    };
    let encoded = {
        let guard = WARM_PAIRS.lock().unwrap_or_else(|e| e.into_inner());
        let Some(pairs) = guard.as_ref() else {
            return;
        };
        if pairs.is_empty() {
            return;
        }
        encode_warm_index(&warm_fingerprint(), pairs)
    };
    if let Err(e) = write_warm_encoded(dir, &encoded) {
        let path = dir.join(WARM_INDEX_FILE);
        WARM_DIRTY.store(true, Ordering::Release);
        tracing::warn!(error = %e, path = %path.display(), "pipeline blobs index: not saved");
    }
}

fn retain_from_history(key: &str) -> bool {
    prefetch::startup_wanted(key) || super::used::wanted(key)
}

fn try_warm_skip(
    pending: &Pending,
    warm_map: &HashMap<[u8; 16], [u8; 16]>,
    on_disk: impl Fn(&[u8; 16]) -> bool,
) -> bool {
    try_warm_skip_with_retention(pending, warm_map, on_disk, retain_from_history(pending.key()))
}

// Kept graphics PSOs (base and quad variants) must reach the workers, not
// just be marked warm by #481. Disk availability is not live residency.
fn try_warm_skip_with_retention(
    pending: &Pending,
    warm_map: &HashMap<[u8; 16], [u8; 16]>,
    on_disk: impl Fn(&[u8; 16]) -> bool,
    keep_resident: bool,
) -> bool {
    if pending.computes() || keep_resident {
        return false;
    }
    let skip = super::blobs::parse_hex_key(pending.key())
        .and_then(|pk| warm_map.get(&pk))
        .is_some_and(on_disk);
    if skip {
        pending.warmed.store(true, Ordering::Relaxed);
    }
    skip
}

fn build_listed_entry<F: Fn(&[u8; 16]) -> bool>(
    shaders: Vec<Arc<Shader>>,
    graphics: Option<Box<GraphicsState>>,
    quads: &HashSet<String>,
    warm_map: &HashMap<[u8; 16], [u8; 16]>,
    on_disk: &F,
    base_items: &mut Vec<(String, Arc<Pending>, bool, bool)>,
    variant_items: &mut Vec<(String, Arc<Pending>, bool)>,
    warm_skipped: &mut u64,
) {
    let pending = Pending::new(shaders, graphics);
    let key = pending.key().to_owned();
    let computes = pending.computes();
    let skip_base = try_warm_skip(&pending, warm_map, on_disk);
    if skip_base {
        *warm_skipped += 1;
    }
    let p = Arc::new(pending);
    if p.graphics.is_some() && quads.contains(&key) {
        let qp = Pending::quad_of(&p);
        let qkey = qp.key().to_owned();
        let skip_quad = try_warm_skip(&qp, warm_map, on_disk);
        if skip_quad {
            *warm_skipped += 1;
        }
        variant_items.push((qkey, Arc::new(qp), !skip_quad));
    }
    base_items.push((key, p, computes, !skip_base));
}

type ListedBatch = (
    Vec<(String, Arc<Pending>, bool, bool)>,
    Vec<(String, Arc<Pending>, bool)>,
    u64,
);

fn plan_listed_queues(
    batches: Vec<ListedBatch>,
    shared_map: &mut HashMap<String, Arc<Pending>>,
) -> (Vec<Arc<Pending>>, Vec<Arc<Pending>>, HashSet<String>, u64, u64, u64) {
    let mut compute_queue = Vec::new();
    let mut graphics_queue = Vec::new();
    let mut keys = HashSet::with_capacity(batches.iter().map(|b| b.0.len()).sum());
    let mut warm_skipped = 0u64;
    let mut variants = 0u64;
    let mut queued_total = 0u64;
    for (base_items, variant_items, skipped) in batches {
        warm_skipped += skipped;
        for (key, candidate, computes, should_queue) in base_items {
            keys.insert(key.clone());
            let p = shared_map.entry(key).or_insert_with(|| candidate).clone();
            queued_total += 1;
            if should_queue
                && !p.warmed.load(Ordering::Relaxed)
                && super::skipped_shader(&p.shaders).is_none()
                && !p.shaders.is_empty()
            {
                if computes {
                    compute_queue.push(p);
                } else {
                    graphics_queue.push(p);
                }
            }
        }
        for (qkey, candidate, should_queue) in variant_items {
            let qp = shared_map.entry(qkey).or_insert_with(|| candidate).clone();
            variants += 1;
            if should_queue
                && !qp.warmed.load(Ordering::Relaxed)
                && super::skipped_shader(&qp.shaders).is_none()
                && !qp.shaders.is_empty()
            {
                graphics_queue.push(qp);
            }
        }
    }
    (compute_queue, graphics_queue, keys, warm_skipped, variants, queued_total)
}

/// Queues every pipeline the list of earlier runs names
/// (`super::created`), on a thread of its own, and starts the progress
/// ([`progress`]). The title creates its first pipelines in its first
/// seconds, before its menu; from then the workers have the whole set, the
/// second batch included, which the title itself creates only when its
/// world loads.
///
/// Prewarm quad mask variants ([`Pending::quad_of`]) only for pipeline
/// keys a previous draw requested. Many pipelines share render targets
/// with fading draws but never use the mask. A first request for a new
/// variant is handled by [`ready`], including its usual cache lookup.
fn listed() {
    HOLD.store(true, Ordering::Relaxed);
    let spawned = std::thread::Builder::new().name("larp-pipelines-listed".into()).spawn(|| {
        let began = Instant::now();
        let fp = warm_fingerprint();
        let (shader_bytes, pipe_bytes, quads, warm_map) = std::thread::scope(|scope| {
            let h_blobs = scope.spawn(|| {
                super::blobs::warm_index();
                super::blobs::entries_dir()
                    .map(|dir| load_warm_index(dir, &fp))
                    .unwrap_or_default()
            });
            let h_shaders = scope.spawn(super::created::container_bytes);
            let pipe_bytes = super::created::pipeline_bytes();
            let quads = super::created::quads();
            (
                h_shaders.join().unwrap_or_default(),
                pipe_bytes,
                quads,
                h_blobs.join().unwrap_or_default(),
            )
        });
        if !warm_map.is_empty() {
            let mut guard = WARM_PAIRS.lock().unwrap_or_else(|e| e.into_inner());
            let map = guard.get_or_insert_with(|| HashMap::with_capacity(warm_map.len()));
            for (&k, &v) in &warm_map {
                map.entry(k).or_insert(v);
            }
        }
        let (mut stored, whole_shaders) = super::created::ListedShaders::new_with_whole(&shader_bytes);
        let shader_hashes = stored.shader_hashes();
        let (recipes, whole_pipelines) = super::created::parse_borrowed(&pipe_bytes);
        LISTED_COUNT.store(recipes.len() as u64, Ordering::Relaxed);
        let mut resolved_recipes = Vec::with_capacity(recipes.len());
        let mut without_shader = 0u64;
        for recipe in &recipes {
            let shaders: Option<Vec<Arc<Shader>>> = recipe
                .shaders()
                .iter()
                .map(|(stage, hex)| {
                    let short = std::str::from_utf8(hex).ok()?;
                    stored.resolve(stage, short)
                })
                .collect();
            match shaders {
                Some(shaders) => resolved_recipes.push((recipe, shaders)),
                None => without_shader += 1,
            }
        }
        drop(stored);
        drop(shader_bytes);

        let build_chunk = |chunk: &[(&super::created::ListedRef<'_>, Vec<Arc<Shader>>)]| {
            let mut base_items = Vec::with_capacity(chunk.len());
            let mut variant_items = Vec::new();
            let mut warm_skipped = 0u64;
            for (recipe, shaders) in chunk {
                build_listed_entry(
                    shaders.clone(),
                    recipe.graphics(),
                    &quads,
                    &warm_map,
                    &super::blobs::is_on_disk_key,
                    &mut base_items,
                    &mut variant_items,
                    &mut warm_skipped,
                );
            }
            (base_items, variant_items, warm_skipped)
        };

        let batches = if resolved_recipes.len() >= 256 {
            let workers = std::thread::available_parallelism()
                .map_or(4, |n| n.get())
                .clamp(2, 8)
                .min(resolved_recipes.len());
            let chunk_size = resolved_recipes.len().div_ceil(workers);
            std::thread::scope(|scope| {
                let handles: Vec<_> = resolved_recipes
                    .chunks(chunk_size)
                    .map(|chunk| scope.spawn(|| build_chunk(chunk)))
                    .collect();
                handles.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>()
            })
        } else {
            vec![build_chunk(&resolved_recipes)]
        };

        let (compute_queue, mut graphics_queue, keys, warm_skipped, variants, queued_total) = {
            let mut shared_guard = SHARED.lock().unwrap_or_else(|e| e.into_inner());
            let shared_map = shared_guard.get_or_insert_with(|| HashMap::with_capacity(resolved_recipes.len()));
            plan_listed_queues(batches, shared_map)
        };
        let queued_compute = compute_queue.len();
        let queued_graphics = graphics_queue.len();
        let slow_history = graphics_queue.iter().filter(|p| prefetch::startup_wanted(p.key())).count();
        if slow_history != 0 {
            // The normal graphics lane builds these first and keeps its FIFO otherwise.
            // The separately scheduled compute lane and live requests keep their priority.
            graphics_queue.sort_by_key(|p| !prefetch::startup_wanted(p.key()));
        }
        WARM_SKIPPED.fetch_add(warm_skipped, Ordering::Relaxed);
        if !compute_queue.is_empty() || !graphics_queue.is_empty() {
            if workers() {
                let mut added = 0u64;
                let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
                for p in compute_queue.into_iter().chain(graphics_queue) {
                    if queue.push(&p, QUEUED) == Some(true) {
                        added += 1;
                    }
                }
                if added > 0 {
                    PEAK.fetch_max(WAITING.fetch_add(added, Ordering::Relaxed) + added, Ordering::Relaxed);
                }
                drop(queue);
                if added > 0 {
                    AVAILABLE.notify_all();
                    BOOST_WAKE.notify_all();
                }
            } else {
                for p in compute_queue.into_iter().chain(graphics_queue) {
                    if p.queue_state.swap(MAKING, Ordering::Relaxed) == NOT_QUEUED {
                        p.make();
                    }
                }
            }
        }
        tracing::info!(
            listed = recipes.len(),
            queued = queued_total,
            warm_skipped,
            queued_compute,
            queued_graphics,
            slow_history,
            quad_mask_variants = variants,
            without_a_stored_shader = without_shader,
            ms = began.elapsed().as_millis() as u64,
            "pipelines: those of the title's creations in earlier runs are queued"
        );
        LISTED_QUEUED.store(true, Ordering::Relaxed);
        super::created::seed_disk_and_noted(keys, whole_pipelines, shader_hashes, whole_shaders, quads);
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread to queue the listed ones");
        LISTED_QUEUED.store(true, Ordering::Relaxed);
    }
    progress();
}

/// Whether [`listed`] has queued all it had.
static LISTED_QUEUED: AtomicBool = AtomicBool::new(false);

/// Whether the title is kept at its menu ([`holding_input`]).
static HOLD: AtomicBool = AtomicBool::new(false);

/// Whether the title gets no input yet: from its first creation of a
/// pipeline until the workers' queue has been empty for [`HOLD_EMPTY`]
/// with the listed pipelines queued. The title's menu shows and its world
/// does not start; the menu's own first batch is created within 4 s of
/// the first creation (58,003 graphics pipelines), far
/// faster than the workers make it, so a queue that long empty has no
/// more coming before a button is pressed. Held once: the pipelines the title creates
/// later (the second batch of a first run, with no list; tens in play)
/// are made beside the title.
pub fn holding_input() -> bool {
    HOLD.load(Ordering::Relaxed)
}

const HOLD_EMPTY: Duration = Duration::from_secs(3);
static WORLD_LOAD_WINDOW: AtomicBool = AtomicBool::new(false);

/// Whether the title stands in [`wait_until_all_made`] (its watchdog is
/// fed meanwhile, [`feeder`]).
static AT_PHASES: AtomicBool = AtomicBool::new(false);

/// Returns when no pipeline is queued or being made: called on the
/// title's thread where the title itself waits for all its pipeline jobs,
/// at the end of the routine that builds its render phases
/// (`frame_render_phases_create`).
/// That routine's constructors create the
/// title's second batch, some 23,500 pipelines, after the start is
/// pressed, and then wait with no limit for the console's compiles; here
/// a creation returns at once, so that wait is over at once and the world
/// started 23 s later with the batch still being made. In a run whose
/// list named the batch ([`listed`]) the queue is empty by then, and this
/// returns at once; in a first run the title stands on its loading screen
/// until the batch is made, the count at the top ([`progress`]).
pub fn wait_until_all_made() {
    let began = Instant::now();
    let waiting = WAITING.load(Ordering::Relaxed);
    feeder();
    AT_PHASES.store(true, Ordering::Relaxed);
    {
        let (lock, drained) = &DRAINED;
        let mut held = lock.lock().unwrap_or_else(|e| e.into_inner());
        while WAITING.load(Ordering::Acquire) > 0 {
            held = drained
                .wait_timeout(held, Duration::from_millis(50))
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
    }
    PHASES_DONE.store(true, Ordering::Relaxed);
    AT_PHASES.store(false, Ordering::Relaxed);
    tracing::info!(
        queued_at_its_start = waiting,
        ms = began.elapsed().as_millis() as u64,
        world_load_selected = WORLD_KEEP_SLOTS.load(Ordering::Relaxed),
        "pipelines: the title's render phases are built, it was held until every queued pipeline was made"
    );
}

/// Pipelines made of those ever queued (by workers and by title threads).
static FINISHED: AtomicU64 = AtomicU64::new(0);

/// One left the queue made.
fn finished() {
    FINISHED.fetch_add(1, Ordering::Relaxed);
    if WAITING.fetch_sub(1, Ordering::AcqRel) == 1 {
        {
            let (lock, drained) = &DRAINED;
            let _held = lock.lock().unwrap_or_else(|e| e.into_inner());
            drained.notify_all();
        }
        say_drained();
    }
}

/// Starts the thread that shows the queue's progress across the top of
/// the picture while pipelines are being made, a bar and "made / of" for
/// the batch since the queue was last empty (while the title is held, and
/// later for a batch of [`SHOWN_FROM`] or more), and that ends the hold.
fn progress() {
    /// A batch smaller than this after the hold is not shown: a handful
    /// made in play would flash the bar.
    const SHOWN_FROM: u64 = 10;
    const HOLD_EMPTY_WARM: Duration = Duration::from_millis(400);
    let spawned = std::thread::Builder::new().name("larp-pipelines-progress".into()).spawn(|| {
        // What was finished when the batch began, and since when the queue is empty.
        let mut batch_from = FINISHED.load(Ordering::Relaxed);
        let mut batch_made_from = super::blobs::MADE.load(Ordering::Relaxed);
        let mut batch_loaded_from = super::blobs::LOADED.load(Ordering::Relaxed);
        let mut empty_since: Option<Instant> = None;
        let mut shown: Option<(u64, u64, bool)> = None;
        let mut last_report = Instant::now();
        loop {
            let tick = if HOLD.load(Ordering::Relaxed) && WAITING.load(Ordering::Relaxed) == 0 {
                Duration::from_millis(50)
            } else {
                Duration::from_millis(250)
            };
            {
                let (lock, drained) = &DRAINED;
                let held = lock.lock().unwrap_or_else(|e| e.into_inner());
                let _ = drained.wait_timeout(held, tick);
            }
            let waiting = WAITING.load(Ordering::Relaxed);
            let made = FINISHED.load(Ordering::Relaxed).saturating_sub(batch_from);
            let of = made + waiting;
            let compiled = super::blobs::MADE.load(Ordering::Relaxed).saturating_sub(batch_made_from);
            let loaded = super::blobs::LOADED.load(Ordering::Relaxed).saturating_sub(batch_loaded_from);
            let loading_cache = loaded > 0 && loaded >= compiled;
            let hold = HOLD.load(Ordering::Relaxed);
            if hold && waiting != 0 && last_report.elapsed() >= Duration::from_secs(30) {
                last_report = Instant::now();
                tracing::info!(
                    waiting, finished = made, loaded_with_blob = loaded, created_without_blob = compiled,
                    skipped_with_blob = super::blobs::PASSED_OVER.load(Ordering::Relaxed),
                    busy = BUSY.load(Ordering::Relaxed), compute_busy = COMPUTE_BUSY.load(Ordering::Relaxed),
                    translating_s = super::TRANSLATION_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
                    waiting_for_translations_s = super::TRANSLATION_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
                    "pipelines: prewarm progress"
                );
            }
            if waiting == 0 {
                let since = *empty_since.get_or_insert_with(Instant::now);
                let listed_total = LISTED_COUNT.load(Ordering::Relaxed);
                let warm_run = listed_total > 0
                    && WARM_SKIPPED.load(Ordering::Relaxed)
                        + super::blobs::PASSED_OVER.load(Ordering::Relaxed)
                        + super::blobs::LOADED.load(Ordering::Relaxed)
                        >= listed_total / 2;
                let empty_target = if warm_run { HOLD_EMPTY_WARM } else { HOLD_EMPTY };
                let quiet_created = if warm_run {
                    crate::host::now_ms().saturating_sub(LAST_CREATED_MS.load(Ordering::Relaxed)) >= 400
                } else {
                    true
                };
                if hold && LISTED_QUEUED.load(Ordering::Relaxed) && since.elapsed() >= empty_target && quiet_created {
                    WORLD_LOAD_WINDOW.store(true, Ordering::Release);
                    HOLD.store(false, Ordering::Relaxed);
                    tracing::info!(
                        made,
                        loaded_with_blob = super::blobs::LOADED.load(Ordering::Relaxed),
                        from_legacy_folder = super::blobs::ADOPTED.load(Ordering::Relaxed),
                        skipped_with_blob = super::blobs::PASSED_OVER.load(Ordering::Relaxed),
                        skipped_via_index = WARM_SKIPPED.load(Ordering::Relaxed),
                        created_without_blob = super::blobs::MADE.load(Ordering::Relaxed),
                        "pipelines: every queued one is made, the title gets its input"
                    );
                    if std::env::var_os("LARP_PRELOAD").is_some_and(|v| v != "0") {
                        preload_done(made);
                    }
                }
                if !HOLD.load(Ordering::Relaxed) {
                    batch_from = FINISHED.load(Ordering::Relaxed);
                    batch_made_from = super::blobs::MADE.load(Ordering::Relaxed);
                    batch_loaded_from = super::blobs::LOADED.load(Ordering::Relaxed);
                    if shown.take().is_some() {
                        crate::overlay::hide_top();
                    }
                    continue;
                }
            } else {
                empty_since = None;
            }
            if (hold || of >= SHOWN_FROM) && shown != Some((made, of, loading_cache)) {
                shown = Some((made, of, loading_cache));
                crate::overlay::show_at_top(progress_panel(made, of, loading_cache));
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!(error = %e, "pipelines: no thread for their progress, the title is not held at its menu");
        HOLD.store(false, Ordering::Relaxed);
    }
}

/// The progress panel: the count, and a bar under it.
fn progress_panel(made: u64, of: u64, loading_cache: bool) -> crate::overlay::Panel {
    use crate::overlay::{Band, Panel, Row, Span, Tone};
    const COLUMNS: u16 = 40;
    let key = if loading_cache { "overlay.loading_pipelines" } else { "overlay.compiling_pipelines" };
    let title = larp_core::i18n::text(key);
    let count = format!("{made} / {of}");
    let count_w = larp_core::i18n::display_width(&count) as u16;
    let filled = if of == 0 { u16::MAX } else { (made * u64::from(u16::MAX) / of) as u16 };
    Panel {
        columns: COLUMNS,
        rows: vec![
            Row {
                band: Band::Plain,
                spans: vec![
                    Span { column: 0, text: title.into(), tone: Tone::Text },
                    Span { column: COLUMNS.saturating_sub(count_w), text: count, tone: Tone::Value },
                ],
            },
            Row { band: Band::Meter { parts: vec![(filled, [120, 170, 255])], mark: None, thick: 4 }, spans: Vec::new() },
        ],
    }
}

/// Title pipelines created (with shaders): graphics and mesh, compute.
static CREATED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// Waits for `p` while frame `frame` has budget left ([`WAIT_BUDGET`]).
///
/// The frame's budget is one for all threads together: a thread that
/// waits takes what is left of it and gives back what it did not use.
/// Counted only when a wait had ended, the budget was one per thread: each
/// of the title's five recording threads began its first wait of a frame
/// with nothing counted yet and waited the whole half second, 2.5 s of
/// waiting in every frame in which pipelines were being made (several runs:
/// "2504 ms waiting for pipelines" in each such frame).
fn run_with_frame_budget(
    spent_lock: &Mutex<(u64, Duration)>,
    budget: Duration,
    frame: u64,
    f: impl FnOnce(Duration),
) {
    let left = {
        let mut spent = spent_lock.lock().unwrap_or_else(|e| e.into_inner());
        if spent.0 != frame {
            *spent = (frame, Duration::ZERO);
        }
        budget.saturating_sub(spent.1)
    };
    if left.is_zero() {
        return;
    }
    let started = Instant::now();
    f(left);
    let waited = started.elapsed();
    {
        let mut spent = spent_lock.lock().unwrap_or_else(|e| e.into_inner());
        // A frame that began meanwhile has its own budget.
        if spent.0 == frame {
            spent.1 = spent.1.saturating_add(waited);
        }
    }
    #[cfg(feature = "diagnostics")]
    crate::copystat::add(
        crate::copystat::C::PipelineWaitUs,
        waited.as_micros() as u64,
    );
}

fn wait(p: &Arc<Pending>, frame: u64) {
    let _zone = larp_tracy::zone!("pipeline: wait in the frame's budget");
    // The frame the budget belongs to, and what was waited of it so far.
    static SPENT: Mutex<(u64, Duration)> = Mutex::new((u64::MAX, Duration::ZERO));
    run_with_frame_budget(&SPENT, WAIT_BUDGET, frame, |left| {
        // (A graphics pipeline takes a driver well under the budget mostly;
        // one made here can take longer, and the frame's budget is spent then.)
        if !p.computes() && claim(p) {
            make_here(p);
        } else {
            bump(p);
            until_made(p, left);
        }
    });
}

/// Waits up to `budget` per title frame (shared across all threads) for a
/// worker to finish `p`, never calling `make_here()` on the title thread.
fn wait_budgeted(p: &Arc<Pending>, frame: u64, budget: Duration) {
    let _zone = larp_tracy::zone!("pipeline: budgeted worker wait");
    static SPENT: Mutex<(u64, Duration)> = Mutex::new((u64::MAX, Duration::ZERO));
    run_with_frame_budget(&SPENT, budget, frame, |left| {
        bump(p);
        until_made(p, left);
    });
}

/// Where a pipeline stands with the makers.
const NOT_QUEUED: u8 = 0;
/// Listed, or created by the title, and asked for by nothing yet.
const QUEUED: u8 = 1;
/// A draw or dispatch asks for it now ([`ready`]): ahead of the queued.
const REQUESTED: u8 = 2;
const MAKING: u8 = 3;

struct Queue {
    ram_sample: Option<(Instant, bool)>,
    compute: VecDeque<Arc<Pending>>,
    queued: VecDeque<Arc<Pending>>,
    requested: VecDeque<Arc<Pending>>,
}

impl Queue {
    const fn new() -> Self {
        Self {
            ram_sample: None,
            compute: VecDeque::new(),
            queued: VecDeque::new(),
            requested: VecDeque::new(),
        }
    }

    fn can_boost(&mut self) -> bool {
        if let Some((sampled, allowed)) = self.ram_sample
            && sampled.elapsed() < RAM_SAMPLE_INTERVAL
        {
            return allowed;
        }
        let free = crate::host::available_physical_ram();
        let allowed = ram_has_headroom(free);
        if self.ram_sample.is_none_or(|(_, previous)| previous != allowed) {
            tracing::info!(boost_enabled = allowed, free_mib = ?free.map(|b| b >> 20), "pipeline worker RAM guard");
        }
        self.ram_sample = Some((Instant::now(), allowed));
        allowed
    }

    /// Queues a pipeline, or puts a queued one among those asked for.
    /// Returns whether it is new to the queue, or `None` if nothing changed.
    fn push(&mut self, p: &Arc<Pending>, priority: u8) -> Option<bool> {
        let prev = p.queue_state.load(Ordering::Relaxed);
        if prev >= priority {
            return None;
        }
        p.queue_state.store(priority, Ordering::Relaxed);
        if priority == REQUESTED {
            self.requested.push_back(p.clone());
        } else if p.computes() {
            self.compute.push_back(p.clone());
        } else {
            self.queued.push_back(p.clone());
        }
        Some(prev == NOT_QUEUED)
    }

    /// Moves `p` to the front of the requested queue if it is still waiting
    /// there, without pushing duplicate entries.
    fn bump(&mut self, p: &Arc<Pending>) {
        if p.queue_state.load(Ordering::Relaxed) != REQUESTED {
            return;
        }
        if self.requested.front().is_some_and(|front| Arc::ptr_eq(front, p)) {
            return;
        }
        let entry = if self.requested.back().is_some_and(|back| Arc::ptr_eq(back, p)) {
            self.requested.pop_back()
        } else if let Some(pos) = self.requested.iter().position(|q| Arc::ptr_eq(q, p)) {
            self.requested.remove(pos)
        } else {
            None
        };
        self.requested.push_front(entry.unwrap_or_else(|| p.clone()));
    }

    /// Keep workers from piling up behind the same shader's OnceLock.
    /// Requested pipelines keep priority. If every candidate is busy,
    /// take the head anyway; this is a scheduling hint, not a dependency.
    fn pop_background(lane: &mut VecDeque<Arc<Pending>>) -> Option<Arc<Pending>> {
        let first = std::iter::from_fn(|| lane.pop_front())
            .find(|p| p.queue_state.load(Ordering::Relaxed) == QUEUED)?;
        if first.shaders.iter().any(|s| s.is_translating())
            && let Some(pos) = lane.iter().take(31).position(|p| {
                p.queue_state.load(Ordering::Relaxed) == QUEUED && !p.shaders.iter().any(|s| s.is_translating())
            })
        {
            let ready = lane.remove(pos);
            lane.push_front(first);
            ready
        } else {
            Some(first)
        }
    }

    fn pop(&mut self, compute_busy: usize, compute_limit: usize) -> Option<Arc<Pending>> {
        // A requested entry can have been claimed by a title thread ([`claim`]).
        let requested = std::iter::from_fn(|| self.requested.pop_front())
            .find(|p| p.queue_state.load(Ordering::Relaxed) == REQUESTED);
        let p = requested
            .or_else(|| {
                if compute_busy < compute_limit {
                    Self::pop_background(&mut self.compute)
                } else {
                    None
                }
            })
            .or_else(|| Self::pop_background(&mut self.queued))
            // Only limit compute when graphics is waiting; don't idle a worker.
            .or_else(|| Self::pop_background(&mut self.compute))?;
        p.queue_state.store(MAKING, Ordering::Relaxed);
        Some(p)
    }
}

static QUEUE: Mutex<Queue> = Mutex::new(Queue::new());
static AVAILABLE: Condvar = Condvar::new();
// Keep parked workers off AVAILABLE so they cannot consume a wake meant
// for a steady worker when a live draw is queued.
static BOOST_WAKE: Condvar = Condvar::new();
const RAM_SAMPLE_INTERVAL: Duration = Duration::from_secs(1);
const BOOST_RAM_FLOOR: u64 = 6 << 30;

fn ram_has_headroom(free: Option<u64>) -> bool {
    free.is_some_and(|bytes| bytes >= BOOST_RAM_FLOOR)
}
static COMPUTE_BUSY: AtomicUsize = AtomicUsize::new(0);

fn compute_limit(workers: usize) -> usize {
    (workers / 2).clamp(2, 6).min(workers.max(1))
}

/// Queues `p`, or puts it ahead of the queued for a draw that asks. Queue
/// changes and worker claims happen under the same lock.
fn start(p: &Arc<Pending>, priority: u8) {
    // An ask looks under the lock ([`Queue::push`]): a worker may be about
    // to release the pipeline it is making ([`Pending::make`]).
    if priority != REQUESTED && p.queue_state.load(Ordering::Relaxed) >= priority {
        return;
    }
    if !workers() {
        if p.queue_state.swap(MAKING, Ordering::Relaxed) == NOT_QUEUED {
            p.make();
        }
        return;
    }
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(new) = queue.push(p, priority) {
        if new {
            PEAK.fetch_max(WAITING.fetch_add(1, Ordering::Relaxed) + 1, Ordering::Relaxed);
        }
        AVAILABLE.notify_one();
    }
}

fn next(extra: bool) -> Arc<Pending> {
    let mut queue = QUEUE.lock().unwrap_or_else(|e| e.into_inner());
    loop {
        let limit = compute_limit(WORKERS.load(Ordering::Relaxed) as usize);
        let may_work = !extra || ((holding_input() || AT_PHASES.load(Ordering::Relaxed)) && queue.can_boost());
        if may_work && let Some(p) = queue.pop(COMPUTE_BUSY.load(Ordering::Relaxed), limit) {
            if p.computes() {
                // Reserve under the queue lock, before the next worker chooses.
                COMPUTE_BUSY.fetch_add(1, Ordering::Relaxed);
            }
            return p;
        }
        queue = if extra {
            BOOST_WAKE.wait_timeout(queue, RAM_SAMPLE_INTERVAL).unwrap_or_else(|e| e.into_inner()).0
        } else {
            AVAILABLE.wait(queue).unwrap_or_else(|e| e.into_inner())
        };
    }
}

/// How many workers make pipelines: three quarters of the logical
/// processors, 2 to 24. A worker is busy for the whole of a compile (the
/// driver's compiler runs on the calling thread), and the whole set is
/// made while the title stands at its menu ([`holding_input`]), where it
/// has little to do itself. On a 32-thread PC (16 cores) the
/// driver's compiles run side by side, at a cost each: the 176 compute
/// pipelines over 0.2 s that one run made one or two at a time took 344 s
/// there, 427 s with eight in flight (1.24 times as long each)
/// and 710 s with 24 (an offline warm of that time on an empty cache, our
/// translation on the same threads, 2.06 times): 8 / 1.24 = 6.5 and
/// 24 / 2.06 = 11.7 compiles' worth at once. Offline, 32 threads made the
/// 83,579 listed pipelines anew in 253 s.
fn worker_counts() -> (usize, usize) {
    let logical = std::thread::available_parallelism().map_or(4, |n| n.get());
    let env_val = std::env::var("LARP_PRELOAD_THREADS")
        .or_else(|_| std::env::var("LARP_PRELOAD_CPU"))
        .ok();
    let value = env_val.as_deref().map(|s| s.trim().to_ascii_lowercase());
    let steady = match value.as_deref() {
        Some("low") => (logical / 4).max(1),
        Some("medium" | "med") => (logical / 2).max(2),
        Some("high") => (logical * 3 / 4).clamp(2, 24),
        Some("max" | "full") => logical.clamp(2, 32),
        Some(n) => n.parse::<usize>().ok().map(|v| v.clamp(1, 32)).unwrap_or((logical * 3 / 4).clamp(2, 24)),
        None => (logical * 3 / 4).clamp(2, 24),
    };
    let workers = if value.as_deref() == Some("auto") {
        logical.clamp(2, 32).max(steady)
    } else {
        steady
    };
    tracing::info!(workers, steady, dynamic = workers != steady, "host pipeline workers: started");
    (steady, workers)
}

/// The pipeline workers' stack size, if not the default (2 MiB).
///
/// The host driver compiles on these threads: under Wine, vkd3d-proton's
/// DXIL to SPIR-V translation recurses deep enough to pass 2 MiB on some of
/// the title's programs (taken from the Darner fork, `0a7cc751e`).
/// `LARP_WORKER_STACK_MB=<n>` sets it (`0`: the default); unset, 64 MiB
/// under Wine, the default elsewhere. Reserved, not committed: it costs
/// address space, not memory.
fn worker_stack() -> Option<usize> {
    let mb = std::env::var("LARP_WORKER_STACK_MB").ok().and_then(|v| v.trim().parse::<usize>().ok());
    match mb {
        Some(0) => None,
        Some(mb) => Some(mb.min(1024) << 20),
        None => crate::host::on_wine().then_some(64 << 20),
    }
}

/// Select both scheduler priority and explicit opt-out of EcoQoS. Windows
/// exposes these as independent process settings.
fn set_process_scheduling() {
    use windows_sys::Win32::System::Threading::{
        ABOVE_NORMAL_PRIORITY_CLASS, GetCurrentProcess, PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        PROCESS_POWER_THROTTLING_EXECUTION_SPEED, PROCESS_POWER_THROTTLING_STATE, ProcessPowerThrottling,
        SetPriorityClass, SetProcessInformation,
    };
    if std::env::var("LARP_ABOVE_NORMAL").as_deref() != Ok("1") {
        return;
    }
    let qos = PROCESS_POWER_THROTTLING_STATE {
        Version: PROCESS_POWER_THROTTLING_CURRENT_VERSION,
        ControlMask: PROCESS_POWER_THROTTLING_EXECUTION_SPEED,
        StateMask: 0,
    };
    // SAFETY: pseudo-handle for this process; Windows reads the sized stack struct synchronously.
    let (priority, high_qos) = unsafe {
        let process = GetCurrentProcess();
        (
            SetPriorityClass(process, ABOVE_NORMAL_PRIORITY_CLASS) != 0,
            SetProcessInformation(process, ProcessPowerThrottling, (&qos as *const PROCESS_POWER_THROTTLING_STATE).cast(),
                std::mem::size_of_val(&qos) as u32) != 0,
        )
    };
    tracing::info!(above_normal = priority, high_qos, "pipeline process scheduling");
}

/// Starts the workers ([`worker_counts`]) on first use.
fn workers() -> bool {
    static RUNNING: OnceLock<bool> = OnceLock::new();
    *RUNNING.get_or_init(|| {
        let mut running = false;
        set_process_scheduling();
        let (steady, workers) = worker_counts();
        let stack = worker_stack();
        for i in 0..workers {
            let mut builder = std::thread::Builder::new().name(format!("larp-pipelines-{i}"));
            if let Some(stack) = stack {
                builder = builder.stack_size(stack);
            }
            let extra = i >= steady;
            let spawned = builder.spawn(move || {
                    let mut normal_priority = false;
                    loop {
                        let asked = Instant::now();
                        let p = next(extra);
                        let want_normal = HOLD.load(Ordering::Relaxed) || AT_PHASES.load(Ordering::Relaxed);
                        if want_normal != normal_priority {
                            normal_priority = want_normal;
                            // Below the title's own threads during play; normal priority while loading/held.
                            // SAFETY: a plain call on our own thread.
                            unsafe {
                                use windows::Win32::System::Threading::*;
                                let prio = if want_normal {
                                    THREAD_PRIORITY_NORMAL
                                } else {
                                    THREAD_PRIORITY_BELOW_NORMAL
                                };
                                let _ = SetThreadPriority(GetCurrentThread(), prio);
                            }
                        }
                        let began = Instant::now();
                        BUSY.fetch_add(1, Ordering::Relaxed);
                        p.make();
                        if p.computes() {
                            COMPUTE_BUSY.fetch_sub(1, Ordering::Relaxed);
                        }
                        BUSY.fetch_sub(1, Ordering::Relaxed);
                        let ns = |d: Duration| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX);
                        WORKER_NS[0].fetch_add(ns(began - asked), Ordering::Relaxed);
                        WORKER_NS[1].fetch_add(ns(began.elapsed()), Ordering::Relaxed);
                        finished();
                    }
                });
            if let Err(e) = spawned {
                tracing::warn!(error = %e, "host pipeline workers: one not started");
            } else {
                WORKERS.fetch_add(1, Ordering::Relaxed);
                running = true;
            }
        }
        running
    })
}

/// The workers' time since the start, in ns: waiting for a pipeline to
/// make, and making them (of which the translations' and the host's are
/// `TRANSLATION_NS` and the blobs' counts). Read by [`say_drained`].
static WORKER_NS: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];

/// The most pipelines waiting at once since the workers last ran out.
static PEAK: AtomicU64 = AtomicU64::new(0);

/// The workers ran out of work: the "host pipelines: all made" line, after
/// a batch of 10 or more.
fn say_drained() {
    use super::blobs::{LOADED, MADE};
    if PEAK.swap(0, Ordering::Relaxed) >= 10 {
        tracing::debug!(
            made = MADE.load(Ordering::Relaxed),
            loaded = LOADED.load(Ordering::Relaxed),
            made_by_title_threads = MADE_HERE.load(Ordering::Relaxed),
            kept_for_draws = KEPT_FOR_DRAWS.load(Ordering::Relaxed),
            kept_compute = KEPT_COMPUTE.load(Ordering::Relaxed),
            released_unasked = RELEASED.load(Ordering::Relaxed),
            not_made_blob_on_disk = super::blobs::PASSED_OVER.load(Ordering::Relaxed),
            lasting_waits_kept = KEPT[0].load(Ordering::Relaxed),
            lasting_waits_lost = KEPT[1].load(Ordering::Relaxed),
            lasting_wait_ms = KEPT_MS.load(Ordering::Relaxed),
            created_graphics = CREATED[0].load(Ordering::Relaxed),
            created_compute = CREATED[1].load(Ordering::Relaxed),
            short_wait_episodes = SHORT[0].load(Ordering::Relaxed),
            short_wait_episode_ms = SHORT[1].load(Ordering::Relaxed),
            watchdog_feeds = FEEDS.load(Ordering::Relaxed),
            resident_gb = format_args!("{:.1}", crate::host::private_resident() as f64 / 1e9),
            workers_waiting_s = WORKER_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            workers_making_s = WORKER_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            translating_s = super::TRANSLATION_NS[0].load(Ordering::Relaxed) / 1_000_000_000,
            waiting_for_translations_s =
                super::TRANSLATION_NS[1].load(Ordering::Relaxed) / 1_000_000_000,
            "host pipelines: all made"
        );
    }
}

/// Breakable-glass alpha prepass pixel shader that crashes AMD's `amdxc64`
/// shader compiler on RX 9060 XT / 9070 XT (RDNA 3/4). Skipped automatically
/// on AMD GPUs unless `LARP_AMD_GLASS_PREPASS=1`.
const AMD_GLASS_PREPASS: &str = "cad3ecfdcdcf2a7d";

/// Shader hashes whose pipelines are skipped via `LARP_LEAVE_OUT=<hash>[,...]`.
fn leave_out() -> &'static [String] {
    static HASHES: OnceLock<Vec<String>> = OnceLock::new();
    HASHES.get_or_init(|| {
        std::env::var("LARP_LEAVE_OUT")
            .unwrap_or_default()
            .split(',')
            .map(|h| h.trim().to_ascii_lowercase())
            .filter(|h| h.len() == 16 && h.bytes().all(|b| b.is_ascii_hexdigit()))
            .collect()
    })
}

fn amd_glass_left_out(shaders: &[Arc<Shader>]) -> bool {
    static KEEP: OnceLock<bool> = OnceLock::new();
    if *KEEP.get_or_init(|| std::env::var_os("LARP_AMD_GLASS_PREPASS").is_some_and(|v| v == "1")) {
        return false;
    }
    static IS_AMD: OnceLock<bool> = OnceLock::new();
    let is_amd = *IS_AMD.get_or_init(|| crate::host::host().is_some_and(|h| h.is_amd()));
    is_amd && shaders.iter().any(|s| s.hash.eq_ignore_ascii_case(AMD_GLASS_PREPASS))
}

fn left_out(shaders: &[Arc<Shader>]) -> Option<&'static str> {
    if !leave_out().is_empty() && shaders.iter().any(|s| leave_out().contains(&s.hash)) {
        return Some("named in LARP_LEAVE_OUT");
    }
    if amd_glass_left_out(shaders) {
        return Some("AMD amdxc64 breakable-glass prepass crash workaround (LARP_AMD_GLASS_PREPASS=1 keeps it)");
    }
    None
}

/// `LARP_PRELOAD=1` (off unless set): the run only makes the pipelines the
/// list of earlier runs names, then leaves before any input, once the
/// list and the blobs are on disk; the next start finds them all and its
/// hold at the menu is short. `LARP_PRELOAD_FLUSH_S` (default 10): how long
/// it waits for the blob writer before leaving.
fn preload_done(made: u64) {
    let timeout = Duration::from_secs(
        std::env::var("LARP_PRELOAD_FLUSH_S").ok().and_then(|s| s.parse().ok()).unwrap_or(10),
    );
    super::blobs::flush(timeout);
    super::blobs::save_created();
    save_warm_index();
    tracing::info!(made, "pipelines: preload done, leaving");
    std::process::exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wait_is_said_only_when_long_and_in_play() {
        assert!(long_in_play(LONG_WAIT, false));
        assert!(long_in_play(Duration::from_secs(5), false));
        assert!(!long_in_play(LONG_WAIT - Duration::from_millis(1), false));
        assert!(!long_in_play(Duration::from_secs(5), true));
    }

    #[test]
    fn parse_wait_budget_handles_opt_in_values() {
        assert_eq!(parse_wait_budget(None), None);
        assert_eq!(parse_wait_budget(Some("")), None);
        assert_eq!(parse_wait_budget(Some("0")), None);
        assert_eq!(parse_wait_budget(Some(" 0 ")), None);
        assert_eq!(parse_wait_budget(Some("-5")), None);
        assert_eq!(parse_wait_budget(Some("invalid")), None);
        assert_eq!(parse_wait_budget(Some("8")), Some(Duration::from_millis(8)));
        assert_eq!(parse_wait_budget(Some(" 12 ")), Some(Duration::from_millis(12)));
    }

    #[test]
    fn queue_bump_deduplicates_and_moves_to_front() {
        let a = Arc::new(Pending::new(Vec::new(), None));
        let b = Arc::new(Pending::new(Vec::new(), None));
        let c = Arc::new(Pending::new(Vec::new(), None));
        let mut queue = Queue::new();
        assert_eq!(queue.push(&a, REQUESTED), Some(true));
        assert_eq!(queue.push(&b, REQUESTED), Some(true));
        assert_eq!(queue.push(&c, REQUESTED), Some(true));
        queue.bump(&b);
        queue.bump(&b);
        assert_eq!(queue.requested.len(), 3);
        queue.bump(&c);
        queue.bump(&c);
        assert_eq!(queue.requested.len(), 3);
        assert!(Arc::ptr_eq(&queue.pop(0, 1).unwrap(), &c));
        assert!(Arc::ptr_eq(&queue.pop(0, 1).unwrap(), &b));
        assert!(Arc::ptr_eq(&queue.pop(0, 1).unwrap(), &a));
        assert!(queue.pop(0, 1).is_none());
    }

    #[test]
    fn world_pipeline_retention_stops_at_its_cap() {
        let slots = AtomicUsize::new(WORLD_KEEP_CAP - 1);
        assert!(reserve_world_slot(&slots));
        assert!(!reserve_world_slot(&slots));
        assert_eq!(slots.load(Ordering::Relaxed), WORLD_KEEP_CAP);
    }

    #[test]
    fn dynamic_worker_guard_requires_six_gib_available() {
        assert!(!ram_has_headroom(None));
        assert!(!ram_has_headroom(Some((6 << 30) - 1)));
        assert!(ram_has_headroom(Some(6 << 30)));
        assert!(ram_has_headroom(Some(10 << 30)));
    }

    #[test]
    fn cold_queue_balances_compute_without_delaying_live_requests_or_idling() {
        let compute = |bytes: &'static [u8]| {
            Arc::new(Pending::new(vec![super::super::shader("compute", bytes)], None))
        };
        let first = compute(b"compute-lane-first");
        let second = compute(b"compute-lane-second");
        let asked = compute(b"compute-lane-requested");
        let graphics = Arc::new(Pending::new(Vec::new(), None));
        let mut queue = Queue::new();
        for p in [&first, &second, &asked, &graphics] {
            assert_eq!(queue.push(p, QUEUED), Some(true));
        }
        assert_eq!(queue.push(&asked, REQUESTED), Some(false));
        assert!(Arc::ptr_eq(&queue.pop(1, 1).unwrap(), &asked));
        assert!(Arc::ptr_eq(&queue.pop(0, 1).unwrap(), &first));
        assert!(Arc::ptr_eq(&queue.pop(1, 1).unwrap(), &graphics));
        assert!(Arc::ptr_eq(&queue.pop(1, 1).unwrap(), &second));
        assert!(queue.pop(1, 1).is_none()); // Promoted entry is not created twice.
        assert_eq!(compute_limit(1), 1);
        assert_eq!(compute_limit(12), 6);
    }

    #[test]
    fn cold_queue_skips_busy_shader_but_not_requested_or_all_busy_work() {
        let shader = super::super::shader("vertex", b"queue-convoy-test");
        shader.active_translations.store(1, Ordering::Relaxed);
        let busy = Arc::new(Pending::new(vec![shader.clone()], None));
        let request = Arc::new(Pending::new(vec![shader.clone()], None));
        let ready = Arc::new(Pending::new(Vec::new(), None));
        let mut queue = Queue::new();
        assert_eq!(queue.push(&busy, QUEUED), Some(true));
        assert_eq!(queue.push(&ready, QUEUED), Some(true));
        assert_eq!(queue.push(&request, REQUESTED), Some(true));
        assert!(Arc::ptr_eq(&queue.pop(0, 1).unwrap(), &request));
        assert!(Arc::ptr_eq(&queue.pop(0, 1).unwrap(), &ready));
        assert!(Arc::ptr_eq(&queue.pop(0, 1).unwrap(), &busy));
        assert!(queue.pop(0, 1).is_none());
        shader.active_translations.store(0, Ordering::Relaxed);
    }

    #[test]
    fn run_with_frame_budget_does_not_starve_concurrent_waiters() {
        let spent = Mutex::new((u64::MAX, Duration::ZERO));
        let budget = Duration::from_millis(50);
        let gate = (Mutex::new(0usize), Condvar::new());
        std::thread::scope(|s| {
            for _ in 0..2 {
                s.spawn(|| {
                    run_with_frame_budget(&spent, budget, 1, |left| {
                        assert_eq!(left, budget);
                        let (lock, cv) = &gate;
                        let mut entered = lock.lock().unwrap();
                        *entered += 1;
                        cv.notify_all();
                        let deadline = Instant::now() + Duration::from_millis(200);
                        while *entered < 2 {
                            let rest = deadline.saturating_duration_since(Instant::now());
                            if rest.is_zero() {
                                break;
                            }
                            entered = cv.wait_timeout(entered, rest).unwrap().0;
                        }
                    });
                });
            }
        });
        assert_eq!(*gate.0.lock().unwrap(), 2);

        let exhausted_spent = Mutex::new((u64::MAX, Duration::ZERO));
        let short_budget = Duration::from_millis(5);
        run_with_frame_budget(&exhausted_spent, short_budget, 1, |_| {
            std::thread::sleep(Duration::from_millis(25));
        });
        let mut ran_same_frame = false;
        run_with_frame_budget(&exhausted_spent, short_budget, 1, |_| {
            ran_same_frame = true;
        });
        assert!(!ran_same_frame);

        let mut ran_next_frame = false;
        run_with_frame_budget(&exhausted_spent, short_budget, 2, |left| {
            assert_eq!(left, short_budget);
            ran_next_frame = true;
        });
        assert!(ran_next_frame);
    }

    #[test]
    fn warm_index_round_trip_and_fingerprint_mismatch() {
        let fp = [0x42u8; 32];
        let other_fp = [0x99u8; 32];
        let mut map = HashMap::new();
        map.insert([0x11u8; 16], [0xAAu8; 16]);
        map.insert([0x22u8; 16], [0xBBu8; 16]);
        let encoded = encode_warm_index(&fp, &map);
        let decoded = decode_warm_index(&encoded, &fp).expect("matching fingerprint decodes");
        assert_eq!(decoded, map);
        assert!(decode_warm_index(&encoded, &other_fp).is_none());

        let mut corrupt = encoded.clone();
        corrupt[50] ^= 0xFF;
        assert!(decode_warm_index(&corrupt, &fp).is_none());
    }

    #[test]
    fn retained_base_and_quad_are_not_skipped_by_disk_index() {
        let vs = super::super::shader("vertex", b"retained-warm-vs");
        let base = Arc::new(Pending::new(vec![vs], Some(Box::new(GraphicsState::default()))));
        let quad = Pending::quad_of(&base);
        for p in [&*base, &quad] {
            let mut pairs = HashMap::new();
            pairs.insert(super::super::blobs::parse_hex_key(p.key()).unwrap(), [7u8; 16]);
            assert!(!try_warm_skip_with_retention(p, &pairs, |_| panic!("retained PSO must be queued"), true));
            assert!(!p.warmed.load(Ordering::Relaxed));
            // Unretained PSOs still use #481's fast warm skip.
            assert!(try_warm_skip_with_retention(p, &pairs, |_| true, false));
            assert!(p.warmed.load(Ordering::Relaxed));
        }
        let cs = Pending::new(vec![super::super::shader("compute", b"retained-warm-cs")], None);
        for keep in [false, true] {
            assert!(!try_warm_skip_with_retention(&cs, &HashMap::new(), |_| panic!("compute cannot skip"), keep));
        }
    }

    #[test]
    fn warm_index_load_and_flush_fail_open_to_full_queue() {
        struct TempDir(std::path::PathBuf);
        impl Drop for TempDir {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let dir_guard = TempDir(std::env::temp_dir().join(format!(
            "larp-warm-index-test-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        )));
        std::fs::create_dir_all(&dir_guard.0).unwrap();
        let dir = &dir_guard.0;

        let vs = super::super::shader("vertex", b"warm-test-vs");
        let ps = super::super::shader("pixel", b"warm-test-ps");
        let ms = super::super::shader("mesh", b"warm-test-ms");
        let cs = super::super::shader("compute", b"warm-test-cs");

        let mk_gfx = || {
            (
                vec![vs.clone(), ps.clone()],
                Some(Box::new(GraphicsState::default())),
            )
        };
        let mk_mesh = || {
            (
                vec![ms.clone(), ps.clone()],
                Some(Box::new(GraphicsState::default())),
            )
        };
        let mk_cs = || (vec![cs.clone()], None);

        let sample_gfx = Pending::new(mk_gfx().0, mk_gfx().1);
        let sample_gfx_arc = Arc::new(sample_gfx);
        let gfx_key = sample_gfx_arc.key().to_owned();
        let gfx_quad_key = Pending::quad_of(&sample_gfx_arc).key().to_owned();
        let mesh_key = Pending::new(mk_mesh().0, mk_mesh().1).key().to_owned();
        let cs_key = Pending::new(mk_cs().0, mk_cs().1).key().to_owned();

        let mut quads = HashSet::new();
        quads.insert(gfx_key.clone());

        let gfx_pk = super::super::blobs::parse_hex_key(&gfx_key).unwrap();
        let quad_pk = super::super::blobs::parse_hex_key(&gfx_quad_key).unwrap();
        let mesh_pk = super::super::blobs::parse_hex_key(&mesh_key).unwrap();
        let cs_pk = super::super::blobs::parse_hex_key(&cs_key).unwrap();

        let gfx_bk = [0xA1u8; 16];
        let quad_bk = [0xB2u8; 16];
        let mesh_bk = [0xC3u8; 16];
        let cs_bk = [0xD4u8; 16];

        let mut pairs = HashMap::new();
        pairs.insert(gfx_pk, gfx_bk);
        pairs.insert(quad_pk, quad_bk);
        pairs.insert(mesh_pk, mesh_bk);
        // Include compute in the map as well to verify compute pipelines are never warm-skipped.
        pairs.insert(cs_pk, cs_bk);

        let run_listed = |warm_map: &HashMap<[u8; 16], [u8; 16]>, on_disk: &dyn Fn(&[u8; 16]) -> bool| {
            let mut base_items = Vec::new();
            let mut variant_items = Vec::new();
            let mut warm_skipped = 0u64;
            for (shaders, graphics) in [mk_gfx(), mk_mesh(), mk_cs()] {
                build_listed_entry(
                    shaders,
                    graphics,
                    &quads,
                    warm_map,
                    &on_disk,
                    &mut base_items,
                    &mut variant_items,
                    &mut warm_skipped,
                );
            }
            let mut shared_map = HashMap::new();
            let (compute_queue, graphics_queue, _keys, planned_skipped, variants, queued_total) =
                plan_listed_queues(vec![(base_items, variant_items, warm_skipped)], &mut shared_map);
            assert_eq!(queued_total, 3);
            assert_eq!(variants, 1);
            (compute_queue, graphics_queue, planned_skipped, shared_map)
        };

        let fp = [0x42u8; 32];
        let other_fp = [0x99u8; 32];
        let index_path = dir.join(WARM_INDEX_FILE);

        // Case A: valid flush + load skips gfx/gfx_quad/mesh (never compute), and partial disk falls back only for missing blob.
        write_warm_index(dir, &fp, &pairs).unwrap();
        let warm_map = load_warm_index(dir, &fp);
        let (cq, gq, skipped, shared) = run_listed(&warm_map, &|_| true);
        assert_eq!(skipped, 3);
        assert!(gq.is_empty());
        assert_eq!(cq.len(), 1);
        assert_eq!(cq[0].key(), cs_key);
        assert!(shared[&gfx_key].warmed.load(Ordering::Relaxed));
        assert!(shared[&gfx_quad_key].warmed.load(Ordering::Relaxed));
        assert!(shared[&mesh_key].warmed.load(Ordering::Relaxed));
        assert!(!shared[&cs_key].warmed.load(Ordering::Relaxed));

        let (cq_partial, gq_partial, skipped_partial, shared_partial) =
            run_listed(&warm_map, &|bk| *bk != mesh_bk);
        assert_eq!(skipped_partial, 2);
        assert_eq!(cq_partial.len(), 1);
        assert_eq!(gq_partial.len(), 1);
        assert_eq!(gq_partial[0].key(), mesh_key);
        assert!(!shared_partial[&mesh_key].warmed.load(Ordering::Relaxed));

        let assert_full_fallback = |warm_map: &HashMap<[u8; 16], [u8; 16]>| {
            assert!(warm_map.is_empty());
            let (cq, gq, skipped, shared) = run_listed(warm_map, &|_| true);
            assert_eq!(skipped, 0);
            assert_eq!(gq.len(), 3);
            assert_eq!(cq.len(), 1);
            for k in [&gfx_key, &gfx_quad_key, &mesh_key, &cs_key] {
                assert!(!shared[k].warmed.load(Ordering::Relaxed));
            }
        };

        // Case B: absent blobs-index.bin fails open to the full legacy queue.
        std::fs::remove_file(&index_path).unwrap();
        assert_full_fallback(&load_warm_index(dir, &fp));

        // Case C: truncated blobs-index.bin fails open to the full legacy queue.
        let valid_bytes = encode_warm_index(&fp, &pairs);
        std::fs::write(&index_path, &valid_bytes[..valid_bytes.len() / 2]).unwrap();
        assert_full_fallback(&load_warm_index(dir, &fp));

        // Case D: bad footer (corrupted trailing BLAKE3 digest) fails open to the full legacy queue.
        let mut bad_footer = valid_bytes.clone();
        *bad_footer.last_mut().unwrap() ^= 0xFF;
        std::fs::write(&index_path, &bad_footer).unwrap();
        assert_full_fallback(&load_warm_index(dir, &fp));

        // Case E: stale fingerprint fails open to the full legacy queue.
        std::fs::write(&index_path, &valid_bytes).unwrap();
        assert_full_fallback(&load_warm_index(dir, &other_fp));

        // A legacy index is not an assertion about the current semantics.
        let mut legacy_bytes = valid_bytes.clone();
        legacy_bytes[..8].copy_from_slice(b"VICBIDX1");
        let payload_len = legacy_bytes.len() - 32;
        let legacy_hash = blake3::hash(&legacy_bytes[..payload_len]);
        legacy_bytes[payload_len..].copy_from_slice(legacy_hash.as_bytes());
        std::fs::write(&index_path, &legacy_bytes).unwrap();
        assert_full_fallback(&load_warm_index(dir, &fp));

        // Flushing overwrites a bad index cleanly and leaves no .tmp behind.
        std::fs::write(&index_path, b"corrupt-blobs-index").unwrap();
        write_warm_index(dir, &fp, &pairs).unwrap();
        assert_eq!(load_warm_index(dir, &fp), pairs);
        let leftover_tmp = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .any(|e| e.file_name().to_string_lossy().ends_with(".tmp"));
        assert!(!leftover_tmp);
    }

    /// A pipeline never dropped may be; one dropped is for the grace after
    /// its first drop, then waited for in full (#335); no grace is v1.1.6.
    #[test]
    fn drops_go_on_for_the_grace_only() {
        assert!(in_drop_grace(u64::MAX, 10_000, 2500));
        assert!(in_drop_grace(1_000, 1_000, 2500));
        assert!(in_drop_grace(1_000, 3_499, 2500));
        assert!(!in_drop_grace(1_000, 3_500, 2500));
        assert!(!in_drop_grace(1_000, 1_000, 0), "no grace: the next ask waits");
        assert!(in_drop_grace(u64::MAX, 0, 0), "the first ask is budgeted still");
    }
}
