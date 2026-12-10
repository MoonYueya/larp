//! Host textures for the textures the title places, cut from heaps that
//! stay.
//!
//! A committed texture is an allocation of the graphics kernel's on
//! Microsoft's runtime, and the title places textures by the thousand a
//! second while it streams: a capture of a drive had 171,774 of them in
//! 150 s at 0.31 ms each on the title's render thread, 72% of the time of
//! its long frames. A texture placed in a heap that
//! is there already asks the kernel for nothing.
//!
//! The heaps and their pieces are D3D12 Memory Allocator's (`d3d12ma/`,
//! built by `build.rs`), behind the functions here: heaps of [`BLOCK`]
//! bytes in two pools of the layer's, by what they may hold
//! (`d3d12ma/shim.cpp` has why the pools are the layer's and their heaps of
//! one size), and a piece taken back when the host destroys the texture
//! placed in it (the piece is the texture's private data).
//!
//! Whether a heap may be made for a texture is the budget's word
//! (`crate::cardmem::may_grow`): while the card's use with one more heap is
//! at or under the target, it may; from there a texture takes free space of
//! the heaps there are, which `crate::mips` holds free by dropping kept
//! textures. A texture that finds no room there has a heap made all the
//! same, counted: it is one the title shows. A texture larger than a heap
//! has a heap of its own, counted.
//!
//! A texture that takes 128 KiB or less at the default 64 KiB is placed
//! on 4 KiB instead where the host allows it and it then takes less
//! (`d3d12ma/shim.cpp` `on_4k`): the title streams tens of thousands of
//! textures smaller than 64 KiB, and at the default each takes that. They
//! have heaps of their own, so that their coming and going leaves the
//! larger textures' heaps whole spaces.
//! Counted with the budget's line (`crate::cardmem`).
//!
//! The layer lets a texture go only once the submissions that name
//! it have finished, so a piece is not taken again while the card may use
//! it. A piece holds what the texture before it held: the levels a
//! placement shows are uploaded before they are read
//! (`crate::texevents`).
//!
//! **The pre-build** (`LARP_TEXHEAP_PREBUILD=1`, an A/B switch, default off).
//! A placement that makes a block is the synchronous kernel work of a
//! streaming burst, and it holds the pool's lock while it does it: measured
//! on this title, one frame made four blocks in 149 ms. So a placement that
//! leaves its pool with less than a seed's worth of free space asks the
//! `larp-texheap` worker for the next block there — before the next
//! placement finds none. The worker allocates a seed piece in that pool and
//! keeps it: a block is deleted by D3D12MA the moment it is empty
//! (`BlockVector::Free`), so the block stays only while something lies in it.
//! The next placements find that room and ask the kernel for nothing. The
//! worker checks the card's own budget (`cardmem::may_prebuild`: the budget
//! less a margin, not the layer's target, because a burst is exactly when the
//! use sits between the two), so a pre-build happens only where a block would
//! be made anyway; a placement never waits on it, and a placement that finds
//! no room behaves exactly as it does with the switch off (the shim's own
//! retry makes the block). The seed takes the pool's whole free space plus a
//! 64 KiB piece, so no block there can hold it: the block is made, and it
//! keeps the rest for the burst. At most one seed is kept per pool (three
//! pools), and each is let go after five quiet seconds, when the block,
//! empty, goes back with `release_empty` while the card is over target.

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4};
use windows::core::{HRESULT, Interface};

unsafe extern "C" {
    fn larp_d3d12ma_create(device: *mut c_void, adapter: *mut c_void, block: u64, heaps: *mut *mut c_void) -> HRESULT;
    fn larp_d3d12ma_texture(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        state: i32,
        grow: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
        how: *mut u32,
        saved: *mut u64,
        parts: *mut u64,
    ) -> HRESULT;
    fn larp_d3d12ma_texture_compact(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        state: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
        how: *mut u32,
        saved: *mut u64,
    ) -> HRESULT;
    fn larp_d3d12ma_texture_info(
        texture: *mut c_void,
        heap: *mut *mut c_void,
        size: *mut u64,
        pool: *mut u32,
        compact: *mut u32,
    ) -> HRESULT;
    fn larp_d3d12ma_bytes(heaps: *mut c_void, all: *mut u64, taken: *mut u64);
    fn larp_d3d12ma_blocks(heaps: *mut c_void, count: *mut u64, bytes: *mut u64);
    fn larp_d3d12ma_release_empty(heaps: *mut c_void) -> u32;
    fn larp_d3d12ma_probe_heap(device: *mut c_void, bytes: u64, times: u32, out_ns: *mut u64);
    fn larp_d3d12ma_prebuild(heaps: *mut c_void, pool: u32, seed: u64, out: *mut *mut c_void, made: *mut u32) -> HRESULT;
    fn larp_d3d12ma_prebuild_release(seed: *mut c_void);
    fn larp_d3d12ma_pool_free(heaps: *mut c_void, pool: u32, free: *mut u64);
}

/// The size of a heap of the pools': textures of up to this are cut from
/// such heaps. Smaller than the allocator's own 64 MB: the space left in a
/// heap is a piece of it that cannot be given back until the whole heap is
/// empty (`larp_d3d12ma_release_empty`), and a title streaming textures in
/// and out pins the room around each one. Measured on this title, same scene,
/// 3500-3999 draws a frame: 64 MB held 2.0 GB the card had nothing in and ran
/// 24.6-25.3 fps; 16 MB held 0.78-1.0 GB at 25.6 fps; 4 MB held 1.37 GB (more
/// heaps, each with its own room) and fell to 21.9 fps, so 16 MB is the one
/// kept. A texture larger than this still gets a heap of its own size.
pub(crate) const BLOCK: u64 = 16 << 20;

/// The time a texture's placement in a heap took on the title's thread (the
/// allocator's own allocation and the host's placed resource, which may make a
/// 16 MB heap), and of them the placements that made a heap: the synchronous
/// kernel work of a streaming burst. For the always-on line of the frame line.
static PLACE_TIME: crate::cardmem::Timed = crate::cardmem::Timed::new();
static HEAPS_GROWN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// What placements took since the last call: `[calls, ns, most]`, and how many
/// of them made a heap.
pub(crate) fn take_slow() -> ([u64; 3], u64) {
    (PLACE_TIME.take(), HEAPS_GROWN.swap(0, std::sync::atomic::Ordering::Relaxed))
}

/// A placement this long says its own line (the first 64): what it was of,
/// and on which thread and frame.
const SLOW_PLACING: u64 = 10_000_000;

/// Placements that found no room in any heap (they are the ones a budget
/// rule turning growth off would make committed): counted, probe only.
static PLACE_FAILED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// Placements that found no room while the budget said no heap may be made
/// (`how` 1: the shim's forced retry then made one anyway). This is the
/// count of textures a rule honouring `may_grow` would commit instead:
/// probe only.
static NO_ROOM_NO_GROW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Placements that found no room since the last call, and of them those that
/// found none while the budget said no heap: `[failed, no room and no grow]`.
pub(crate) fn take_failed() -> [u64; 2] {
    [
        PLACE_FAILED.swap(0, std::sync::atomic::Ordering::Relaxed),
        NO_ROOM_NO_GROW.swap(0, std::sync::atomic::Ordering::Relaxed),
    ]
}

/// The calling thread's id (`GetCurrentThreadId`), for a slow placement's
/// line: the title's threads carry no Rust thread name.
fn thread_id() -> u32 {
    #[cfg(windows)]
    // SAFETY: a plain query of the calling thread.
    unsafe {
        windows::Win32::System::Threading::GetCurrentThreadId()
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// What the longest placement of the last line took, and how it went: the
/// nanoseconds of the device's size answers, of the allocator's
/// `AllocateMemory` (a heap made included) and of the placed texture's
/// making, then `[ns, size ns, alloc ns, placed ns, made a heap, how, grow]`.
/// Written by whichever placement takes longest; cleared by [`take_slow`].
static SLOWEST: std::sync::Mutex<Option<[u64; 9]>> = std::sync::Mutex::new(None);

/// The longest placement of the last line, if there was one: `[ns, size ns,
/// alloc ns, placed ns, stats ns, private ns, made a heap, how, grow]`.
pub(crate) fn take_slowest() -> Option<[u64; 9]> {
    SLOWEST.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// A placement of `ns` nanoseconds, of which `parts` (the size answers, the
/// allocation, the placed texture's making, the pool's statistics, the
/// private data), `how` and `grow` as `larp_d3d12ma_texture`'s: kept when it
/// took longer than the last one kept.
fn note_slowest(ns: u64, parts: [u64; 5], how: u32, grow: bool) {
    let mut slowest = SLOWEST.lock().unwrap_or_else(|e| e.into_inner());
    if slowest.is_some_and(|[most, ..]| most >= ns) {
        return;
    }
    *slowest = Some([
        ns,
        parts[0],
        parts[1],
        parts[2],
        parts[3],
        parts[4],
        u64::from(how & 8 != 0),
        u64::from(how),
        u64::from(grow),
    ]);
}

/// Where each placed texture the layer owns lies: the heap of its piece (a
/// block of a pool, or its own heap), its bytes there, the pool (0-2; 3 an own
/// heap), and whether that is a compaction pool.
#[derive(Clone, Copy)]
struct Placed {
    heap: u64,
    bytes: u64,
    pool: u32,
    compact: bool,
}

static PLACED: Mutex<Option<HashMap<usize, Placed>>> = Mutex::new(None);

/// Counts of the compaction, since the last line: `RUN` sweeps that queued
/// moves, `MOVED` textures moved, `HEAPS` heaps given back, `BYTES` their
/// bytes (a block each), `SKIPPED` moves given up as busy.
const RUN: usize = 0;
const MOVED: usize = 1;
const HEAPS: usize = 2;
const BYTES: usize = 3;
const SKIPPED: usize = 4;
static COUNTS: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

/// What the compaction did since the last call.
pub(crate) fn take_compaction() -> [u64; 5] {
    COUNTS.each_ref().map(|c| c.swap(0, Relaxed))
}

/// A move given up in the drain (a slot held, an upload waiting, a texture
/// gone): counted.
pub(crate) fn compaction_skipped() {
    COUNTS[SKIPPED].fetch_add(1, Relaxed);
}

/// A texture was moved: counted.
pub(crate) fn moved() {
    COUNTS[MOVED].fetch_add(1, Relaxed);
}

/// A texture to move out of its heap at the next drain, with the registry's
/// keys that hold it.
pub(crate) struct Move {
    pub(crate) hosted: Arc<crate::texevents::Hosted>,
    pub(crate) keys: Vec<u64>,
    pub(crate) heap: u64,
    pub(crate) bytes: u64,
}

static MOVES: Mutex<VecDeque<Move>> = Mutex::new(VecDeque::new());

/// The next move for the drain, if a sweep queued one.
pub(crate) fn take_move() -> Option<Move> {
    MOVES.lock().unwrap_or_else(|e| e.into_inner()).pop_front()
}

/// Whether the compaction is on: `LARP_COMPACT_HEAPS=1` (an A/B switch,
/// default off; it goes away, or becomes the default, once the measured
/// criterion is met: the streamed heaps' free space at a loaded scene down
/// from 477 MB to at most 400 MB with no more than 95 heaps and no new frame
/// over 50 ms in the five minutes after the load).
fn compact_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_COMPACT_HEAPS")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true"));
        if on {
            tracing::info!("texheap: compaction of nearly empty streamed heaps on (LARP_COMPACT_HEAPS)");
        }
        on
    })
}

/// The frames with no texture event after which a sweep may run: the title is
/// in a load, a menu or a pause, not streaming (`crate::texevents`' serial).
const QUIET_FRAMES: u64 = 90;
/// The most heaps one sweep takes (each of a few textures): the copy and the
/// slot remakes are synchronous work of the drain, at the quiet window.
const SWEEP_HEAPS: usize = 4;

static LAST_SERIAL: AtomicU64 = AtomicU64::new(0);
static QUIET_FRAME: AtomicU64 = AtomicU64::new(0);

/// Once a second, when the title has written no texture view for
/// [`QUIET_FRAMES`] frames and nothing is in flight (no started submission,
/// no upload waiting, no mip op queued): picks the pool heaps of at most two
/// textures and at most a quarter used, and queues their textures to be moved
/// in the next drain (`host::Host::compact_send`). Counts the sweep.
pub(crate) fn compact_tick() {
    if !compact_enabled() {
        return;
    }
    if !MOVES.lock().unwrap_or_else(|e| e.into_inner()).is_empty() {
        return;
    }
    let serial = crate::texevents::event_serial();
    let frame = crate::frame::current();
    if LAST_SERIAL.swap(serial, Relaxed) != serial {
        QUIET_FRAME.store(frame, Relaxed);
        return;
    }
    if frame < QUIET_FRAME.load(Relaxed).saturating_add(QUIET_FRAMES) {
        return;
    }
    if crate::host::started() != crate::host::finished()
        || crate::texevents::uploads_waiting() != 0
        || crate::mips::ops_pending()
    {
        return;
    }
    // The pools' heaps with their textures (an own heap is never swept).
    let groups = {
        let map = PLACED.lock().unwrap_or_else(|e| e.into_inner());
        let Some(all) = map.as_ref() else { return };
        let mut groups: HashMap<u64, Vec<(usize, Placed)>> = HashMap::new();
        for (raw, placed) in all {
            if placed.pool < 3 && !placed.compact {
                groups.entry(placed.heap).or_default().push((*raw, *placed));
            }
        }
        groups
    };
    let mut chosen: Vec<(u64, Vec<(usize, Placed)>)> = groups
        .into_iter()
        .filter(|(_, list)| {
            list.len() <= 2 && list.iter().map(|(_, p)| p.bytes).sum::<u64>() <= BLOCK / 4
        })
        .collect();
    // The emptiest first: each freed heap is a whole block.
    chosen.sort_by_key(|(_, list)| list.iter().map(|(_, p)| p.bytes).sum::<u64>());
    let mut moves = VecDeque::new();
    for (heap, list) in chosen.into_iter().take(SWEEP_HEAPS) {
        let mut heap_moves = Vec::with_capacity(list.len());
        let mut all = true;
        for (raw, placed) in list {
            let Some((hosted, keys)) = crate::texevents::hosted_by_resource(raw) else {
                all = false;
                break;
            };
            if keys.is_empty() || crate::texevents::hosted_held(&hosted) {
                all = false;
                break;
            }
            heap_moves.push(Move { hosted, keys, heap, bytes: placed.bytes });
        }
        if all {
            moves.extend(heap_moves);
        }
    }
    if moves.is_empty() {
        return;
    }
    COUNTS[RUN].fetch_add(1, Relaxed);
    *MOVES.lock().unwrap_or_else(|e| e.into_inner()) = moves;
    // The heaps the last sweeps emptied (their textures retired since) go
    // back now, before these moves make more.
    let released = release_empty();
    if released != 0 {
        COUNTS[HEAPS].fetch_add(u64::from(released), Relaxed);
        COUNTS[BYTES].fetch_add(u64::from(released) * BLOCK, Relaxed);
    }
}

/// A placed texture was destroyed (its piece free now): forgotten. The heap
/// is counted when [`compact_tick`] gives it back.
pub(crate) fn placed_gone(resource: &ID3D12Resource) {
    if let Some(all) = PLACED.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        all.remove(&(resource.as_raw() as usize));
    }
}

/// The heap, bytes, pool and compaction flag of `resource` (from the shim's
/// private data of the placement); `None` if it has none.
fn placed_of(resource: &ID3D12Resource, bytes: u64) -> Option<Placed> {
    let (mut heap, mut size, mut pool, mut compact) = (std::ptr::null_mut(), 0u64, 3u32, 0u32);
    // SAFETY: a live placed texture; the out pointers are ours.
    let made = unsafe { larp_d3d12ma_texture_info(resource.as_raw(), &mut heap, &mut size, &mut pool, &mut compact) };
    if made.is_err() || heap.is_null() {
        return None;
    }
    Some(Placed {
        heap: heap as usize as u64,
        bytes: if size != 0 { size } else { bytes },
        pool,
        compact: compact != 0,
    })
}

/// The allocator and its pools (the shim's `Heaps`), kept for the run.
struct Allocator(*mut c_void);
// SAFETY: D3D12 Memory Allocator's allocator is made for use from any
// thread (its own locks).
unsafe impl Send for Allocator {}
// SAFETY: as above.
unsafe impl Sync for Allocator {}

static ALLOCATOR: OnceLock<Option<Allocator>> = OnceLock::new();

/// Probe only: measures `CreateHeap` of a few block sizes on a worker thread
/// (not the title's), so one run says whether a smaller block is cheaper and
/// whether the call is as slow off the title's thread. Each heap is released
/// at once; nothing stays on the card.
fn probe_heaps(device: &ID3D12Device, when: &'static str) {
    let device = device.clone();
    let _ = std::thread::Builder::new().name("larp-heapprobe".into()).spawn(move || {
        for bytes in [2u64 << 20, 4 << 20, 16 << 20] {
            let mut out = [0u64; 3];
            // SAFETY: the device is live for the thread (a COM reference of
            // its own); the out array is ours.
            unsafe { larp_d3d12ma_probe_heap(device.as_raw(), bytes, 3, out.as_mut_ptr()) };
            tracing::info!(
                mb = bytes >> 20,
                when,
                first_ms = out[0] as f64 / 1e6,
                second_ms = out[1] as f64 / 1e6,
                third_ms = out[2] as f64 / 1e6,
                "probe: CreateHeap of a block on a worker thread"
            );
        }
    });
}

/// Where the first slow placement asks for [`probe_heaps`] once (under load).
static PROBED_UNDER_LOAD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `LARP_TEXHEAP_PREBUILD=1`: the worker that pre-builds the next block of a pool when a placement
/// has just made one (`crate::texheap`'s module comment). Default off (the A/B arm): with it off
/// nothing is started and every placement behaves as before.
fn prebuild_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        let on = std::env::var("LARP_TEXHEAP_PREBUILD")
            .is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "on" | "true"));
        if on {
            tracing::info!("placed textures: blocks pre-built ahead of a burst on larp-texheap (LARP_TEXHEAP_PREBUILD)");
        }
        on
    })
}

/// The free space below which a pool is asked for a pre-built block, after a placement there: less
/// than half a block and the burst's next pieces may find no room before the worker's block lands
/// (measured: one window asked for 27 blocks, faster than a 2 MB low-water mark could follow).
const PREBUILD_LOW: u64 = BLOCK / 2;
/// The most a seed piece takes (`min(free + 64 KiB, this)`): the block it is in keeps the rest.
const PREBUILD_SEED_MOST: u64 = BLOCK - (64 << 10);
/// How long a pre-built block is kept with no request for its pool: the seed is released then, and
/// the block, empty, goes back with the next `release_empty` while the card is over target.
const PREBUILD_IDLE: std::time::Duration = std::time::Duration::from_secs(5);

/// What the worker's block creations took since the last call, and the longest: `[calls, ns,
/// most]`. It says whether the worker itself ever waits on a pool's lock (the title's thread does).
static PREBUILD_TIME: crate::cardmem::Timed = crate::cardmem::Timed::new();
/// The shortest pre-build since the last line (`u64::MAX`: none yet).
static PREBUILD_LEAST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(u64::MAX);

/// What the pre-build's own block creations took since the last call: `[calls, ns, most]` and the
/// least.
pub(crate) fn take_prebuild_time() -> ([u64; 3], u64) {
    let taken = PREBUILD_TIME.take();
    let least = PREBUILD_LEAST.swap(u64::MAX, std::sync::atomic::Ordering::Relaxed);
    (taken, if taken[0] == 0 { 0 } else { least })
}

/// Blocks the pre-build made and requests it did not serve (a budget that said no, or a pool
/// already had room), since the last call: `[made, skipped]`.
static PREBUILT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
static PREBUILD_SKIPPED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// What the pre-build did since the last call.
pub(crate) fn take_prebuilt() -> [u64; 2] {
    [
        PREBUILT.swap(0, std::sync::atomic::Ordering::Relaxed),
        PREBUILD_SKIPPED.swap(0, std::sync::atomic::Ordering::Relaxed),
    ]
}

/// The request channel to the pre-build worker: the allocator and a one-slot sender (so a burst's
/// requests are coalesced rather than queued). `None` until the first request, and for the run when
/// the switch is off.
static PREBUILD_TX: OnceLock<Option<std::sync::mpsc::SyncSender<u32>>> = OnceLock::new();

/// A seed allocation the worker holds (so its block is not empty and not deleted), and its pool.
/// Owned by the worker thread.
struct Seed(u32, *mut c_void);
// SAFETY: a D3D12MA allocation is free-threaded (its allocator is), and the worker is the only one
// to touch it.
unsafe impl Send for Seed {}

/// Asks the pre-build worker for one block of pool `pool`, unless a request is already queued.
fn request_prebuild(pool: u32) {
    if !prebuild_enabled() {
        return;
    }
    let Some(tx) = PREBUILD_TX.get_or_init(start_prebuild_worker).as_ref() else { return };
    let _ = tx.try_send(pool);
}

/// Starts the worker (the first request): it holds a seed in a block it made for the pool, so the
/// next placement there finds room without a `CreateHeap` on the title's thread.
fn start_prebuild_worker() -> Option<std::sync::mpsc::SyncSender<u32>> {
    // The raw pointer is cast to `usize` for the thread: D3D12MA's allocator is free-threaded, and
    // the thread outlives every allocator this layer makes (one for the run).
    let heaps = ALLOCATOR.get().and_then(Option::as_ref)?.0 as usize;
    let (tx, rx) = std::sync::mpsc::sync_channel::<u32>(1);
    std::thread::Builder::new()
        .name("larp-texheap".into())
        .spawn(move || {
            let mut seeds: Vec<Seed> = Vec::new();
            loop {
                match rx.recv_timeout(PREBUILD_IDLE) {
                    Ok(pool) => {
                        if !crate::cardmem::may_prebuild(BLOCK) {
                            PREBUILD_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                        let mut free = 0u64;
                        // SAFETY: the allocator is live for the run; the out pointer is ours.
                        unsafe { larp_d3d12ma_pool_free(heaps as *mut c_void, pool, &mut free) };
                        if free >= PREBUILD_LOW {
                            // The pool has room again (a block this thread made is not yet full):
                            // nothing to build. A stale request is dropped this way.
                            PREBUILD_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            continue;
                        }
                        // The pool has less than a seed's worth free: build the next block now.
                        // The new seed is taken *before* the old one is let go: releasing first
                        // would free its bytes and let the new seed land in the same block
                        // (`made` false), which is exactly the "worker arrived late" case this
                        // trigger exists to avoid.
                        //
                        // Its size is one byte more than the pool's whole free space (at least a
                        // 64 KiB piece): no block can take it, so a block is made, and the block
                        // keeps `BLOCK - seed` free for the placements of the burst.
                        let seed = prebuild_seed(free);
                        let mut out = std::ptr::null_mut();
                        let mut made = 0u32;
                        let began = std::time::Instant::now();
                        // SAFETY: the allocator is live for the run; the out pointers are ours.
                        let hr = unsafe {
                            larp_d3d12ma_prebuild(heaps as *mut c_void, pool, seed, &mut out, &mut made)
                        };
                        let spent = began.elapsed().as_nanos() as u64;
                        PREBUILD_TIME.add(spent);
                        PREBUILD_LEAST.fetch_min(spent, std::sync::atomic::Ordering::Relaxed);
                        if hr.is_ok() && made != 0 && !out.is_null() {
                            if let Some(i) = seeds.iter().position(|s| s.0 == pool) {
                                let Seed(_, old) = seeds.swap_remove(i);
                                // SAFETY: a live allocation of the worker's.
                                unsafe { larp_d3d12ma_prebuild_release(old) };
                            }
                            PREBUILT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            seeds.push(Seed(pool, out));
                        } else {
                            PREBUILD_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if !out.is_null() {
                                // SAFETY: a live allocation of the worker's.
                                unsafe { larp_d3d12ma_prebuild_release(out) };
                            }
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                        // Quiet: let every seed go. A block it was in is empty then, and
                        // `release_empty` gives it back while the card is over target.
                        for Seed(_, seed) in seeds.drain(..) {
                            // SAFETY: a live allocation of the worker's.
                            unsafe { larp_d3d12ma_prebuild_release(seed) };
                        }
                    }
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
        })
        .ok()?;
    Some(tx)
}

fn allocator(host: &crate::host::Host) -> Option<&'static Allocator> {
    ALLOCATOR
        .get_or_init(|| {
            // SAFETY: plain queries and object creation; the allocator
            // holds the device and the adapter it is given.
            let made = unsafe {
                (|| -> windows::core::Result<Allocator> {
                    let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                        .EnumAdapterByLuid(host.device.GetAdapterLuid())?;
                    let mut allocator = std::ptr::null_mut();
                    larp_d3d12ma_create(host.device.as_raw(), adapter.as_raw(), BLOCK, &mut allocator).ok()?;
                    Ok(Allocator(allocator))
                })()
            };
            match made {
                Ok(allocator) => {
                    tracing::info!(
                        "placed textures: host textures cut from D3D12 Memory Allocator's heaps of {} MB in the \
                         layer's pools, a heap made while the card's budget allows",
                        BLOCK >> 20
                    );
                    probe_heaps(&host.device, "at the allocator's making");
                    Some(allocator)
                }
                Err(e) => {
                    tracing::error!(error = %e, "placed textures: no allocator for their host textures: none is made");
                    None
                }
            }
        })
        .as_ref()
}

/// A host texture of `desc` (the host's layout) in `state`, placed in a
/// piece of a heap of the allocator's (module comment: whether one may be
/// made for it). `None`, said once, if the allocator or the host refuses
/// it.
#[track_caller]
pub(crate) fn texture(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    // Where the time went, for a placement that took long: `entered` to `began` is the gate (the
    // allocator and the budget's answer, before the shim), `began` to after the call is the shim's
    // own, and the three parts cover only part of that — the rest is `gap`, time in the shim
    // outside the instrumented calls (or a thread the system suspended between them).
    let entered = std::time::Instant::now();
    let allocator = allocator(host)?;
    // A placement that would make a block: the kept textures go first
    // (`crate::mips::make_room`), so the block is not made. Both answers of
    // `may_grow` can make one (the shim retries a "never allocate" ask with a
    // block allowed, `how` 1|8), so neither is skipped here. The allocator's
    // free space is its own O(1) count (`bytes`; `pool_free` would walk a
    // pool's blocks); a texture larger than a block gets an own heap either
    // way and makes no room.
    if let Some(free) = crate::texheap::bytes().map(|[heaps, taken]| heaps.saturating_sub(taken))
        && free < BLOCK
        && let Some(wanted) = placement_bytes(host, desc)
        && free < wanted
    {
        crate::mips::make_room(free, wanted);
    }
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    let mut parts = [0u64; 5];
    let grow = crate::cardmem::may_grow(BLOCK);
    let began = std::time::Instant::now();
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours.
    let made = unsafe {
        larp_d3d12ma_texture(
            allocator.0,
            host.device.as_raw(),
            desc,
            state.0,
            grow.into(),
            &mut texture,
            &mut bytes,
            &mut how,
            &mut saved,
            parts.as_mut_ptr(),
        )
    };
    let took = began.elapsed().as_nanos() as u64;
    let gate = began.saturating_duration_since(entered).as_nanos() as u64;
    PLACE_TIME.add(took);
    if made.is_ok() && how & 8 != 0 {
        HEAPS_GROWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    if how & 1 != 0 {
        // The shim's forced retry: no room, and the budget had said no heap.
        NO_ROOM_NO_GROW.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    if let Some(pool) = used_pool(how) {
        // The pool this placement took its piece from (`how` bits 16-23: its index plus one). Below
        // a seed's worth of free space, ask the worker for the next block there *before* a
        // placement finds none: the worker then has the time the burst spends to make it off the
        // title's thread. Never on the path of the placement itself.
        if prebuild_enabled() && pool_free(host, pool).is_some_and(|free| free < PREBUILD_LOW) {
            request_prebuild(pool);
        }
    }
    note_slowest(took, parts, how, grow);
    if took >= SLOW_PLACING {
        static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if SAID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 64 {
            // Where in its frame the placement happened, and how the frame
            // before looked: a placement that is the frame's long part shows
            // as an origin far behind now, the one before as its own.
            let (in_frame_ms, last_frame_ms) = match crate::frame::origins() {
                Some([this, last, _]) => {
                    let now = crate::frame::origin_now_ns().unwrap_or(this);
                    (Some(now.saturating_sub(this) as f64 / 1e6), (this != 0).then(|| (this.saturating_sub(last)) as f64 / 1e6))
                }
                None => (None, None),
            };
            let gap = took
                .saturating_sub(parts[0])
                .saturating_sub(parts[1])
                .saturating_sub(parts[2])
                .saturating_sub(parts[3])
                .saturating_sub(parts[4]);
            let wall = entered.elapsed().as_nanos() as u64;
            tracing::info!(
                ms = took as f64 / 1e6,
                wall_ms = wall as f64 / 1e6,
                gate_ms = gate as f64 / 1e6,
                gap_ms = gap as f64 / 1e6,
                size = bytes,
                how,
                grow,
                frame = crate::frame::current(),
                tid = thread_id(),
                in_frame_ms,
                last_frame_ms,
                "placed textures: a placement took long (said 64 times at most)"
            );
            if !PROBED_UNDER_LOAD.swap(true, std::sync::atomic::Ordering::Relaxed) {
                probe_heaps(&host.device, "under load, after a slow placement");
            }
        }
    }
    if made.is_err() || texture.is_null() {
        PLACE_FAILED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                error = %windows::core::Error::from(made),
                bytes,
                "placed textures: a host texture could not be placed in a heap: none is made (said once)"
            );
        });
        return None;
    }
    match how & 3 {
        1 => crate::cardmem::add(crate::cardmem::PAST_TARGET, 1),
        2 => crate::cardmem::add(crate::cardmem::OWN_HEAP, 1),
        _ => {}
    }
    crate::cardmem::add(crate::cardmem::PLACED, 1);
    if how & 4 != 0 {
        crate::cardmem::add(crate::cardmem::PLACED_SMALL, 1);
        crate::cardmem::add(crate::cardmem::PLACED_SMALL_SAVED, saved);
    }
    crate::made::at("texture placed in a heap", bytes);
    // SAFETY: a reference the call gave us.
    let texture = unsafe { ID3D12Resource::from_raw(texture) };
    if let Some(placed) = placed_of(&texture, bytes)
        && let Some(all) = PLACED.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
    {
        all.insert(texture.as_raw() as usize, placed);
    }
    Some(texture)
}

/// The seed a pre-build takes in a pool with `free` bytes free: one 64 KiB piece more than that, so
/// no block there can take it and a block is made; capped where even that would not fit.
fn prebuild_seed(free: u64) -> u64 {
    free.saturating_add(64 << 10).min(PREBUILD_SEED_MOST)
}

/// The pool a placement took its piece from, from `how` bits 16-23 (the shim's pool index plus
/// one); `None` for a texture that got a heap of its own.
fn used_pool(how: u32) -> Option<u32> {
    ((how >> 16) & 0xff).checked_sub(1)
}

/// The free space of pool `pool` in the allocator's heaps: their bytes less what is taken from
/// them. `None` before the allocator is made.
fn pool_free(_host: &crate::host::Host, pool: u32) -> Option<u64> {
    let allocator = ALLOCATOR.get().and_then(Option::as_ref)?;
    let mut free = 0u64;
    // SAFETY: the allocator is live for the run; the out pointer is ours.
    unsafe { larp_d3d12ma_pool_free(allocator.0, pool, &mut free) };
    Some(free)
}

/// The allocation size a placement described by `desc` asks of the
/// allocator (the shim's own `GetResourceAllocationInfo`), read before the
/// placement so that `crate::mips::make_room` knows how much room to make.
/// `None` for a texture larger than a block (it gets an own heap either way)
/// or a description the device gives no size for. The size is the default
/// alignment's: the shim's 4 KiB path for a small texture asks for less, so
/// this is an upper bound of the room needed.
fn placement_bytes(host: &crate::host::Host, desc: *const D3D12_RESOURCE_DESC) -> Option<u64> {
    // SAFETY: the caller passes a whole description, as the shim reads it.
    let desc = unsafe { *desc };
    // SAFETY: a plain query on a live device.
    let whole = unsafe { host.device.GetResourceAllocationInfo(0, &[desc]) };
    if whole.SizeInBytes == 0 || whole.SizeInBytes == u64::MAX || whole.SizeInBytes > BLOCK {
        return None;
    }
    Some(whole.SizeInBytes)
}

/// A host texture of `desc` in `state` placed in a compaction pool's heap
/// (`larp_d3d12ma_texture_compact`): a texture `crate::texheap`'s compaction
/// moves out of a nearly empty heap (`compact_tick`), into a block that holds
/// only moved textures. `None` if the host refuses it or it is larger than a
/// block.
pub(crate) fn texture_compact(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
) -> Option<ID3D12Resource> {
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours.
    let made = unsafe {
        larp_d3d12ma_texture_compact(
            allocator.0,
            host.device.as_raw(),
            desc,
            state.0,
            &mut texture,
            &mut bytes,
            &mut how,
            &mut saved,
        )
    };
    if made.is_err() || texture.is_null() {
        return None;
    }
    crate::made::at("texture moved to a compact heap", bytes);
    // SAFETY: a reference the call gave us.
    let texture = unsafe { ID3D12Resource::from_raw(texture) };
    if let Some(placed) = placed_of(&texture, bytes)
        && let Some(all) = PLACED.lock().unwrap_or_else(|e| e.into_inner()).as_mut()
    {
        all.insert(texture.as_raw() as usize, placed);
    }
    Some(texture)
}

/// The bytes of the heaps on the card and, of them, those in pieces taken
/// (the allocator's own counts); `None` before the first texture. A piece
/// given back is free space of its heap, for the next texture: the heap
/// itself goes back to the system only when it is empty, so letting
/// textures go lowers the second figure and, as a rule, not the card's
/// memory in use.
pub(crate) fn bytes() -> Option<[u64; 2]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut heaps, mut taken) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe { larp_d3d12ma_bytes(allocator.0, &mut heaps, &mut taken) };
    Some([heaps, taken])
}

/// The pools' heaps, their count and bytes, and the bytes of all the
/// allocator's heaps (the rest are heaps of one texture); `None` before
/// the first texture. A pass over the heaps: for a line, not a frame.
pub(crate) fn blocks() -> Option<[u64; 3]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut count, mut pooled, mut all, mut taken) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe {
        larp_d3d12ma_blocks(allocator.0, &mut count, &mut pooled);
        larp_d3d12ma_bytes(allocator.0, &mut all, &mut taken);
    }
    Some([count, pooled, all])
}

/// Gives every empty heap of the pools back to the system but one, and
/// answers how many went (0 before the first texture). The allocator keeps
/// one empty heap for the next texture and, under the system's budget,
/// never gives it back: a rush that made heaps then holds the card's
/// memory after it passes, and the card stays at its budget with the free
/// space in heaps nothing uses. `crate::mips::Store::trim` asks this while
/// the card's use is past the layer's target.
pub(crate) fn release_empty() -> u32 {
    let Some(allocator) = ALLOCATOR.get().and_then(Option::as_ref) else { return 0 };
    // SAFETY: the allocator is live for the run.
    unsafe { larp_d3d12ma_release_empty(allocator.0) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pool_a_placement_used_is_read_from_how_and_an_own_heap_names_none() {
        // `how` bits 16-23 carry the pool's index plus one.
        assert_eq!(used_pool(1 << 16), Some(0));
        assert_eq!(used_pool(2 << 16), Some(1));
        assert_eq!(used_pool(3 << 16), Some(2));
        // The retry, 4 KiB and heap-made bits do not disturb the pool.
        assert_eq!(used_pool(1 | 4 | 8 | (2 << 16)), Some(1));
        // An own heap (bit 2, no pool bits): none.
        assert_eq!(used_pool(2), None);
        // No bits at all: none.
        assert_eq!(used_pool(0), None);
    }

    #[test]
    fn a_pre_builds_seed_is_more_than_the_pools_free_space_so_a_block_is_made() {
        // While any free space is short of the cap, the seed is one 64 KiB piece
        // more than it: no block can take it, so a block is made for the burst.
        for free in [0u64, 1, 64 << 10, 2 << 20, PREBUILD_LOW - 1] {
            let seed = prebuild_seed(free);
            assert!(seed > free, "seed {seed} must not fit in {free} free");
            assert_eq!(seed, free + (64 << 10));
        }
        // At the cap it stops (a piece has to fit a block).
        assert_eq!(prebuild_seed(u64::MAX), PREBUILD_SEED_MOST);
        assert!(PREBUILD_SEED_MOST < BLOCK);
    }

    #[test]
    fn the_prebuild_keeps_at_most_one_block_per_pool() {
        // The pre-build's steady-state ceiling is written out: one block for each of the three
        // pools, the same block a burst would have made anyway.
        const POOLS: u64 = 3;
        assert_eq!(POOLS * BLOCK, 48 << 20);
    }
}
