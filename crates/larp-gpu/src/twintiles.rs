//! Depth twins whose card memory follows their use.
//!
//! A depth texture the title also writes as unordered access has a colour
//! twin (and, with a stencil plane, a plane twin) its shaders write instead
//! (`crate::resource::Twin`, `crate::barriers`). Most twins the title makes
//! are idle at any time: a run had 314 colour twins, 298.6 MiB of card
//! memory. Here a twin is a reserved texture (`CreateReservedResource`, tiled
//! resources tier 1): its address range is its whole size, and card memory is
//! mapped into all of it while it is in use (`ID3D12CommandQueue::UpdateTileMappings`),
//! from a piece of a heap of this module's ([`Piece`]). A twin starts with no
//! memory. The first barrier that takes its depth texture into unordered
//! access maps it, and it is unmapped [`IDLE_US`] after its last use, once no
//! barrier of the title's leaves the depth texture in the unordered access
//! layout. A twin whose texture stays in that layout is never unmapped, so
//! what shaders wrote stays readable. Unmapping loses the twin's content:
//! every use starts with the copy of the depth texture into it
//! (`HostList::twin_in`), which fills it again.
//!
//! The queue operations go out as `crate::sparse`'s do, from that module's
//! send (a `Host::submit` reaches it): ahead of a submission's lists, under
//! the submission lock; unmaps behind every copy and compute flight sent so
//! far, and both marked so that compute submissions from here on go behind
//! them (`Host::tiles_send`). A piece goes back once the submission that
//! unmapped it has finished (`crate::host::retire`), so it is never another
//! mapping's while the card may use it. The pieces are cut from heaps of
//! 64 MiB that admit no buffer and no render target or depth texture: a twin
//! is unordered access only.
//!
//! A twin larger than a piece of a texture heap, one the host will not make
//! reserved, or one whose heap memory cannot be had keeps the committed twin
//! `crate::resource::twin_texture` made before (counted and said once).
//! `LARP_WINE_NO_SPARSE` and `LARP_RT_WHOLE`, which turn reserved buffers off
//! (`crate::sparse::tier`), turn reserved twins off too.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::*;

/// D3D12's tile.
const TILE: u64 = 64 << 10;

/// A heap's size. The twins mapped at one time are a few of the title's
/// 314, and the one empty heap the pool keeps for the next mapping should
/// not hold more of the card than the twins need.
const HEAP: u64 = 64 << 20;

/// How long a mapped twin stands with no use before it is unmapped, in
/// microseconds. Behind this the twin's content is only a copy of its depth
/// texture, which the next use copies again.
const IDLE_US: u64 = 2_000_000;

/// A twin's mapping state.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// No memory, no request.
    Idle,
    /// A use asked for memory; the next [`send`] takes a piece for it.
    ToMap,
    /// [`send`] is taking the piece (outside the lock).
    Mapping,
    /// The piece is in the entry, and the mapping is being sent (or sent).
    Mapped,
}

struct Entry {
    resource: ID3D12Resource,
    /// All of it: `GetResourceTiling`'s count for the whole resource, mips
    /// packed into the tail included.
    tiles: u32,
    /// `tiles` on [`TILE`]: the piece a mapping takes.
    bytes: u64,
    state: State,
    /// The piece, while mapped.
    piece: Option<Piece>,
    /// The last use, in `crate::host::now_us`.
    last_use: u64,
    /// The last barrier of the title's leaves the depth texture in the
    /// unordered access layout: shaders may read or write the twin without a
    /// copy into it, so it is not unmapped.
    in_uav: bool,
    /// The twin is gone: unmap it (or drop its piece) at the next [`send`].
    dead: bool,
}

#[derive(Default)]
struct Registry {
    entries: BTreeMap<u64, Entry>,
    next: u64,
}

static TWINS: Mutex<Registry> = Mutex::new(Registry { entries: BTreeMap::new(), next: 0 });

fn registry() -> std::sync::MutexGuard<'static, Registry> {
    TWINS.lock().unwrap_or_else(|e| e.into_inner())
}

/// Whether [`send`] has work: set under the registry's lock, read without it.
static PENDING: AtomicBool = AtomicBool::new(false);

/// A reserved twin, held by its [`crate::resource::Twin`]: its entry in the
/// registry lives while it does.
pub(crate) struct TiledTwin {
    id: u64,
}

impl TiledTwin {
    /// A barrier of the title's names the twin: whether the barrier leaves
    /// the depth texture in the unordered access layout.
    pub(crate) fn used(&self, in_uav: bool) {
        used(self.id, in_uav);
    }
}

impl Drop for TiledTwin {
    fn drop(&mut self) {
        ended(self.id);
    }
}

/// Whether a mapped twin with `last_use` is due to be unmapped at `now`.
fn idle_due(now: u64, last_use: u64, in_uav: bool, idle_us: u64) -> bool {
    !in_uav && now.saturating_sub(last_use) >= idle_us
}

/// A use of twin `id` at `now`: it is mapped at the next [`send`], and its
/// unordered access state becomes `in_uav`.
fn used(id: u64, in_uav: bool) {
    let now = crate::host::now_us();
    let mut r = registry();
    let Some(e) = r.entries.get_mut(&id) else { return };
    e.last_use = now;
    e.in_uav = in_uav;
    if e.state == State::Idle {
        e.state = State::ToMap;
    }
    PENDING.store(true, Ordering::Release);
}

/// The twin of `id` is gone: its entry goes now if it holds no piece, else
/// at the next [`send`], which unmaps it and gives the piece back.
fn ended(id: u64) {
    let mut put_back = None;
    {
        let mut r = registry();
        let Some(e) = r.entries.get_mut(&id) else { return };
        e.dead = true;
        if e.state == State::Idle || e.state == State::ToMap {
            put_back = r.entries.remove(&id).map(|e| e.resource);
        } else {
            // A piece is in the entry or in the making: [`send`] lets it go.
            PENDING.store(true, Ordering::Release);
        }
    }
    if let Some(resource) = put_back {
        crate::host::retire(resource);
    }
}

/// A twin made reserved: `resource` (whose tiles are `tiles` of [`TILE`]
/// bytes) is registered with no memory mapped, and the entry's handle is
/// returned. The resource must have been created with
/// `D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE` and no tile mapped.
fn register(resource: ID3D12Resource, tiles: u32) -> TiledTwin {
    let bytes = u64::from(tiles) * TILE;
    let mut r = registry();
    let id = r.next;
    r.next += 1;
    r.entries.insert(
        id,
        Entry {
            resource,
            tiles,
            bytes,
            state: State::Idle,
            piece: None,
            last_use: 0,
            in_uav: false,
            dead: false,
        },
    );
    TiledTwin { id }
}

/// A reserved texture of the host's for the twin a description describes
/// (`crate::resource::twin_texture`'s), with its handle; `None` where the
/// host's tiled resources are off or it cannot be made, and the caller makes
/// a committed twin. `desc` is the description the console-side struct
/// holds, which D3D12's reads as its own (the two have one layout).
pub(crate) fn reserve(
    device: &ID3D12Device,
    desc: &crate::resource::ResourceDesc,
) -> Option<(ID3D12Resource, TiledTwin)> {
    if crate::sparse::tier(device) < D3D12_TILED_RESOURCES_TIER_1.0 {
        return None;
    }
    // SAFETY: 56 bytes in D3D12_RESOURCE_DESC's layout, as everywhere the
    // console's description is read as the host's.
    let mut d = unsafe { std::ptr::from_ref(desc).cast::<D3D12_RESOURCE_DESC>().read_unaligned() };
    if d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D || d.SampleDesc.Count != 1 {
        return None;
    }
    // A tiled texture is laid out in 64 KiB tiles: the host refuses any other
    // layout, and the twin is unordered access only.
    d.Layout = D3D12_TEXTURE_LAYOUT_64KB_UNDEFINED_SWIZZLE;
    d.Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a resource nothing maps yet.
    let r = unsafe { device.CreateReservedResource(&d, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, None, &mut made) };
    let Some(resource) = r.as_ref().ok().and(made) else {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::warn!(
                error = ?r.err(),
                desc = ?d,
                "no reserved depth twin could be made: depth twins stay committed textures (said once)"
            );
        });
        return None;
    };
    // The tiles of the whole resource, packed mips included, which is what
    // one mapping of the whole resource covers.
    let mut tiles = 0u32;
    let mut one = D3D12_SUBRESOURCE_TILING::default();
    let mut count = 0u32;
    // SAFETY: a plain query on the live resource; the count is 0, so nothing
    // is written at the pointer.
    unsafe {
        device.GetResourceTiling(
            &resource,
            Some(&mut tiles as *mut u32),
            None,
            None,
            Some(&mut count as *mut u32),
            0,
            &mut one,
        );
    }
    let bytes = u64::from(tiles) * TILE;
    if tiles == 0 || bytes > HEAP {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::debug!(
                tiles,
                bytes,
                "a depth twin is larger than a piece of a texture heap: it stays a committed texture"
            );
        });
        return None;
    }
    static SAID: std::sync::Once = std::sync::Once::new();
    SAID.call_once(|| {
        tracing::info!(
            heap_mb = HEAP >> 20,
            "depth twins: reserved textures, with card memory mapped where they are used"
        );
    });
    let tiled = register(resource.clone(), tiles);
    Some((resource, tiled))
}

/// A mapping to send: all `tiles` of `resource` from tile 0, to the heap's
/// tiles from the second of `heap`, or to NULL.
struct Op {
    resource: ID3D12Resource,
    tiles: u32,
    heap: Option<(ID3D12Heap, u32)>,
}

/// The twins' queue operations, called from `crate::sparse`'s send (ahead of
/// a submission's lists, under the submission lock): every twin a use asked
/// for mapped, every twin idle for [`IDLE_US`] (and out of the unordered
/// access layout) and every twin that ended unmapped. Pieces and ended twins
/// are retired once this submission has finished.
pub(crate) fn send(host: &crate::host::Host) {
    if !PENDING.load(Ordering::Acquire) {
        return;
    }
    let now = crate::host::now_us();
    let mut pieces: Vec<(u64, u64)> = Vec::new();
    let mut unmaps: Vec<Op> = Vec::new();
    let mut back: Vec<Piece> = Vec::new();
    let mut ended: Vec<ID3D12Resource> = Vec::new();
    let mut dead: Vec<u64> = Vec::new();
    {
        let mut r = registry();
        for (id, e) in r.entries.iter_mut() {
            if e.dead {
                if e.state == State::Mapped
                    && let Some(piece) = e.piece.take()
                {
                    unmaps.push(Op { resource: e.resource.clone(), tiles: e.tiles, heap: None });
                    back.push(piece);
                }
                if e.state != State::Mapping {
                    dead.push(*id);
                }
                continue;
            }
            match e.state {
                State::ToMap => {
                    e.state = State::Mapping;
                    pieces.push((*id, e.bytes));
                }
                State::Mapped if idle_due(now, e.last_use, e.in_uav, IDLE_US) => {
                    if let Some(piece) = e.piece.take() {
                        unmaps.push(Op { resource: e.resource.clone(), tiles: e.tiles, heap: None });
                        back.push(piece);
                    }
                    e.state = State::Idle;
                }
                State::Idle | State::Mapping | State::Mapped => {}
            }
        }
        for id in dead {
            if let Some(e) = r.entries.remove(&id) {
                ended.push(e.resource);
            }
        }
        PENDING.store(false, Ordering::Release);
    }
    // The pieces are taken with no lock held: a heap may have to be made
    // (a driver call), and a twin's use must not wait on that.
    let mut made: Vec<(u64, Option<Piece>)> = Vec::with_capacity(pieces.len());
    for (id, bytes) in pieces {
        made.push((id, take(&host.device, bytes)));
    }
    let mut maps: Vec<Op> = Vec::new();
    {
        let mut r = registry();
        for (id, piece) in made {
            let Some(e) = r.entries.get_mut(&id) else { drop(piece); continue };
            if e.dead {
                drop(piece);
                if let Some(e) = r.entries.remove(&id) {
                    ended.push(e.resource);
                }
                continue;
            }
            let Some(piece) = piece else {
                // No heap memory now: asked again at the next send.
                e.state = State::ToMap;
                continue;
            };
            let offset = u32::try_from(piece.at() / TILE).unwrap_or(0);
            maps.push(Op {
                resource: e.resource.clone(),
                tiles: e.tiles,
                heap: Some((piece.heap().clone(), offset)),
            });
            e.piece = Some(piece);
            e.state = State::Mapped;
            e.last_use = now;
        }
        // What a later send still has to do: a piece in the making, a use
        // not mapped yet, or a mapping that may fall idle.
        let left = r.entries.values().any(|e| {
            e.dead || matches!(e.state, State::ToMap | State::Mapping) || (e.state == State::Mapped && !e.in_uav)
        });
        PENDING.store(left, Ordering::Release);
    }
    if !unmaps.is_empty() {
        host.tiles_send(true, |queue| update(queue, &unmaps));
    }
    if !maps.is_empty() {
        host.tiles_send(false, |queue| update(queue, &maps));
    }
    if !back.is_empty() || !ended.is_empty() {
        crate::host::retire((ended, back));
    }
}

/// `ops` on `queue`: one `UpdateTileMappings` each, all of the resource
/// ([`Op`]).
fn update(queue: &ID3D12CommandQueue, ops: &[Op]) {
    for op in ops {
        match &op.heap {
            Some((heap, offset)) => {
                // SAFETY: our queue, a live reserved texture and heap; the
                // formats are NULL, so the whole resource is the region, and
                // one range of the heap's tiles is its mapping.
                unsafe {
                    queue.UpdateTileMappings(
                        &op.resource,
                        1,
                        None,
                        None,
                        Some(heap),
                        1,
                        None,
                        Some(offset as *const u32),
                        Some(&op.tiles as *const u32),
                        D3D12_TILE_MAPPING_FLAG_NONE,
                    );
                }
            }
            None => {
                let null = D3D12_TILE_RANGE_FLAG_NULL;
                let no_heap: Option<&ID3D12Heap> = None;
                // SAFETY: as above; no heap, the range maps to NULL tiles.
                unsafe {
                    queue.UpdateTileMappings(
                        &op.resource,
                        1,
                        None,
                        None,
                        no_heap,
                        1,
                        Some(&null as *const D3D12_TILE_RANGE_FLAGS),
                        None,
                        None,
                        D3D12_TILE_MAPPING_FLAG_NONE,
                    );
                }
            }
        }
    }
}

// ---- the heaps the pieces are cut from ----

/// A piece of a heap of ours: the memory a mapped twin's tiles lie in,
/// counted in `crate::hostmem`'s texture pool while it is held. Given back
/// when it is dropped, which a caller does only once no tile is mapped to it
/// and no submission that may use it is running.
struct Piece {
    heap: ID3D12Heap,
    number: usize,
    at: u64,
    len: u64,
}

// SAFETY: D3D12 heaps are free-threaded.
unsafe impl Send for Piece {}
// SAFETY: as above.
unsafe impl Sync for Piece {}

impl Piece {
    /// The heap it lies in.
    fn heap(&self) -> &ID3D12Heap {
        &self.heap
    }

    /// Its offset in the heap, in bytes (on 64 KiB, a tile's size).
    fn at(&self) -> u64 {
        self.at
    }
}

impl Drop for Piece {
    fn drop(&mut self) {
        crate::hostmem::piece_back(crate::hostmem::Pool::Textures, crate::hostmem::Place::Card, self.len);
        put_back(self.number, self.at, self.len);
    }
}

struct Heap {
    heap: ID3D12Heap,
    /// Free pieces: offset to length, none touching another.
    free: BTreeMap<u64, u64>,
    free_bytes: u64,
}

impl Heap {
    fn empty(&self) -> bool {
        self.free_bytes == HEAP
    }
}

/// The heaps, by number; `None`: released, the number free for the next one.
static HEAPS: Mutex<Vec<Option<Heap>>> = Mutex::new(Vec::new());
/// Said once: no more heaps can be made.
static REFUSED: AtomicBool = AtomicBool::new(false);

fn heaps() -> std::sync::MutexGuard<'static, Vec<Option<Heap>>> {
    HEAPS.lock().unwrap_or_else(|e| e.into_inner())
}

/// A piece of `len` bytes of a heap, first fit in the fullest heap with room
/// (so pieces gather in few heaps and the others empty); a 64 MiB heap is
/// made when none has room, with no lock held for the driver call.
fn take(device: &ID3D12Device, len: u64) -> Option<Piece> {
    if len == 0 || !len.is_multiple_of(TILE) || len > HEAP {
        return None;
    }
    {
        let mut all = heaps();
        let fullest = all
            .iter()
            .enumerate()
            .filter_map(|(i, h)| {
                let h = h.as_ref()?;
                let (&at, &n) = h.free.iter().find(|&(_, &n)| n >= len)?;
                Some((h.free_bytes, i, at, n))
            })
            .min_by_key(|&(free, ..)| free);
        if let Some((_, i, at, n)) = fullest
            && let Some(h) = all[i].as_mut()
        {
            h.free.remove(&at);
            if n > len {
                h.free.insert(at + len, n - len);
            }
            h.free_bytes -= len;
            let piece = Piece { heap: h.heap.clone(), number: i, at, len };
            drop(all);
            crate::hostmem::piece(crate::hostmem::Pool::Textures, crate::hostmem::Place::Card, len);
            return Some(piece);
        }
        if REFUSED.load(Ordering::Relaxed) {
            return None;
        }
    }
    let desc = D3D12_HEAP_DESC {
        SizeInBytes: HEAP,
        Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
        Alignment: 0,
        // A twin is unordered access only: no render target, no depth.
        Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
    };
    let mut heap: Option<ID3D12Heap> = None;
    // SAFETY: plain creation.
    let made = unsafe { device.CreateHeap(&desc, &mut heap) };
    let Some(heap) = made.as_ref().ok().and(heap) else {
        if !REFUSED.swap(true, Ordering::Relaxed) {
            tracing::warn!(error = ?made.err(), "no heap for depth twins' tiles: every twin stays a committed texture from now on");
        }
        return None;
    };
    crate::made::at("heap of depth twins' tiles", HEAP);
    crate::hostmem::heap_of_pieces(crate::hostmem::Place::Card, HEAP);
    crate::residency::set_heap(device, &heap, crate::residency::Priority::Critical);
    crate::host::name(&heap, || "a heap of depth twins' tiles".into());
    let mut free = BTreeMap::new();
    if HEAP > len {
        free.insert(len, HEAP - len);
    }
    let made = Heap { heap: heap.clone(), free, free_bytes: HEAP - len };
    let mut all = heaps();
    let number = match all.iter().position(Option::is_none) {
        Some(i) => {
            all[i] = Some(made);
            i
        }
        None => {
            all.push(Some(made));
            all.len() - 1
        }
    };
    drop(all);
    crate::hostmem::piece(crate::hostmem::Pool::Textures, crate::hostmem::Place::Card, len);
    Some(Piece { heap, number, at: 0, len })
}

/// A piece free again, joined with the free pieces beside it. A heap it
/// leaves empty is released unless it is the pool's spare: the allocator
/// keeps one empty heap for the next mapping.
fn put_back(number: usize, mut at: u64, mut len: u64) {
    let released = {
        let mut all = heaps();
        let Some(Some(h)) = all.get_mut(number) else { return };
        h.free_bytes += len;
        if let Some((&before, &n)) = h.free.range(..at).next_back()
            && before + n == at
        {
            h.free.remove(&before);
            at = before;
            len += n;
        }
        if let Some(&n) = h.free.get(&(at + len)) {
            h.free.remove(&(at + len));
            len += n;
        }
        h.free.insert(at, len);
        let other_empty = || all.iter().enumerate().any(|(i, h)| i != number && h.as_ref().is_some_and(Heap::empty));
        if all[number].as_ref().is_some_and(Heap::empty) && other_empty() { all[number].take() } else { None }
    };
    if let Some(h) = released {
        crate::hostmem::heap_of_pieces_gone(crate::hostmem::Place::Card, HEAP);
        drop(h);
    }
}

#[cfg(test)]
mod tests {
    use super::idle_due;

    #[test]
    fn a_mapped_twin_is_due_only_out_of_unordered_access_and_after_its_idle_time() {
        assert!(!idle_due(1_000, 1_000, false, 2_000));
        assert!(idle_due(3_000, 1_000, false, 2_000));
        assert!(!idle_due(3_000, 1_000, true, 2_000));
        // A use at a time past now (seen after the read) is not due.
        assert!(!idle_due(1_000, 2_000, false, 1_000));
    }
}
