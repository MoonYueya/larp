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
//! textures. A texture that finds no room there is committed on its own: the
//! bytes of that one texture on the card, not a 16 MB block pinned around it,
//! given back to the system when the host destroys it. (A heap made past the
//! target is synchronous kernel work of tens of milliseconds under pressure,
//! measured: 30 to 145 ms a heap; a committed texture is made all the same,
//! and the card holds no more than the texture needs.) A texture larger than
//! a heap has a heap of its own, counted.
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

use std::collections::{HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_STATES, ID3D12Resource,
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

/// A placement this long says its own line (the first 64): what it was of,
/// and on which thread and frame.
const SLOW_PLACING: u64 = 10_000_000;

/// What placements took since the last call: `[calls, ns, most]`, and how many
/// of them made a heap.
pub(crate) fn take_slow() -> ([u64; 3], u64) {
    (PLACE_TIME.take(), HEAPS_GROWN.swap(0, std::sync::atomic::Ordering::Relaxed))
}

/// What the longest placement of the last line took, and how it went: the
/// nanoseconds of the device's size answers, of the allocator's
/// `AllocateMemory` (a heap made included) and of the placed texture's
/// making, then `[ns, size ns, alloc ns, placed ns, made a heap, how,
/// grow]`. Written by whichever placement takes longest; cleared by
/// [`take_slow`]. A heap made in a burst is the synchronous kernel work
/// this exists to tell apart from the rest of a placement
/// (`d3d12ma/shim.cpp` `larp_d3d12ma_texture`'s `parts`).
static SLOWEST: std::sync::Mutex<Option<[u64; 7]>> = std::sync::Mutex::new(None);

/// The longest placement of the last line, if there was one: `[ns, size ns,
/// alloc ns, placed ns, made a heap, how, grow]`.
pub(crate) fn take_slowest() -> Option<[u64; 7]> {
    SLOWEST.lock().unwrap_or_else(|e| e.into_inner()).take()
}

/// A placement of `ns` nanoseconds, of which `parts` (the size answers, the
/// allocation, the placed texture's making), `how` and `grow` as
/// `larp_d3d12ma_texture`'s: kept when it took longer than the last one
/// kept.
fn note_slowest(ns: u64, parts: [u64; 3], how: u32, grow: bool) {
    let mut slowest = SLOWEST.lock().unwrap_or_else(|e| e.into_inner());
    if slowest.is_some_and(|[most, ..]| most >= ns) {
        return;
    }
    *slowest = Some([ns, parts[0], parts[1], parts[2], u64::from(how & 8 != 0), u64::from(how), u64::from(grow)]);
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
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    let mut parts = [0u64; 3];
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
    PLACE_TIME.add(took);
    if made.is_ok() && how & 8 != 0 {
        HEAPS_GROWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    note_slowest(took, parts, how, grow);
    if took >= SLOW_PLACING {
        static SAID: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        if SAID.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < 64 {
            tracing::info!(
                ms = took as f64 / 1e6,
                size = bytes,
                how,
                grow,
                frame = crate::frame::current(),
                thread = ?std::thread::current().name(),
                "placed textures: a placement took long (said 64 times at most)"
            );
        }
    }
    if made.is_err() || texture.is_null() {
        // No room in the pools (the budget may have said no heap, and the
        // shim no longer overrides that): the texture takes a committed
        // allocation of its own size instead. One texture's bytes on the
        // card, not a 16 MB block pinned around it, and it goes back to the
        // system when the host destroys it — so the card holds no more than
        // the texture needs, and the texture is made all the same: nothing
        // the title asked for is lost.
        if let Some(texture) = committed_texture(host, desc, state, bytes) {
            crate::cardmem::add(crate::cardmem::COMMITTED_NO_HEAP, 1);
            return Some(texture);
        }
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

/// A committed texture of `desc` in `state` (`bytes` as the placement would
/// have taken): what a texture is made as when the card's budget said no heap
/// may be made and the pools have no room. Counted in `crate::hostmem`'s
/// streamed pool until the host destroys it. `None`, said once, if the host
/// refuses this too (then the placement fails, as it would have before).
fn committed_texture(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    bytes: u64,
) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: the caller's whole description; the out pointer is ours.
    let made = unsafe {
        host.device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut texture)
    };
    let Some(texture) = made.as_ref().ok().and(texture) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                error = ?made.err(),
                bytes,
                "placed textures: a texture could not be committed where the budget allowed no heap: none is made \
                 (said once)"
            );
        });
        return None;
    };
    crate::hostmem::committed(crate::hostmem::Pool::Streamed, &heap, &texture);
    crate::made::at("texture committed (no heap allowed)", bytes);
    Some(texture)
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
