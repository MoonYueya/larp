// The layer's use of D3D12 Memory Allocator (D3D12MemAlloc.h, D3D12MemAlloc.cpp: AMD's, v3.3.0, as
// released; LICENSE.txt, NOTICES.txt), as C functions for `larp_gpu::texheap`.
//
// A texture is placed in a piece of a heap of one of three pools of the allocator's: by what the heap
// may hold (textures that are targets, and those that are not: as the lowest heap tier wants them),
// and the textures placed on 4 KiB apart from the others (below).
// The pools have a fixed heap size. That is what keeps the allocator's own budget rule out: in its
// default pools, and in a pool that sizes its heaps itself, an allocation made while the process is
// over the system's budget gets a heap of its own before the heaps there are looked at
// (`CalcAllocationParams`, `AllocateMemory`), so their free space is never taken again and every
// texture is a heap. A pool with a fixed heap size has no such path. Whether a pool may make a heap
// is the caller's word (`grow`).
//
// A small texture is placed on 4 KiB where the host allows it (`on_4k`): at the default alignment
// every texture takes a multiple of 64 KiB, and most streamed textures are smaller than that. The
// allocator asks for it only on its own `CreateResource` path, which would own the texture; here
// the caller's `AllocateMemory` is given the sizes the device answers. These textures have heaps of
// their own: tens of thousands of pieces of a few KiB, taken and given back among pieces of
// megabytes, leave free space in which no large texture fits, and a heap is then made for one with
// hundreds of megabytes free (a drive as a Series S: 12 heaps made so with 600 to 870 MB free).
//
// The piece is the texture's private data, so it goes back to the allocator when the host destroys
// the texture, whoever held it last.
#include "D3D12MemAlloc.h"

#include <chrono>
#include <mutex>
#include <unordered_set>

// The parts of a placement the layer reports for its slow line: where a placement that took tens of
// milliseconds went. Zero when the caller asked for none.
static UINT64 ns_since(std::chrono::steady_clock::time_point began) {
    return (UINT64)std::chrono::duration_cast<std::chrono::nanoseconds>(std::chrono::steady_clock::now() - began).count();
}

// A pool's statistics, refreshed at most every `STATS_EVERY_NS`. `Pool::GetStatistics` walks every
// block of the pool and every allocation in it, and takes the pool's read lock; measured on this
// title, a placement into a pool with many blocks then took 291-362 ms, with the allocator's own
// call a fraction of a millisecond. Nothing a placement needs is that precise: `how` bit 8 is a
// diagnostic count, and the pre-build's low-water mark is a frame-level signal.
static const UINT64 STATS_EVERY_NS = 50ull * 1000 * 1000;
struct PoolStats {
    std::mutex lock;
    D3D12MA::Statistics stats = {};
    std::chrono::steady_clock::time_point at = {};
    bool ever = false;
    UINT64 blocks_at_refresh = 0;
    // The heaps of the pool's blocks this shim has already seen a piece in: a piece whose heap is
    // not here came from a block made just now, which is what `how` bit 8 means. O(1) a placement,
    // where asking the pool would walk every block.
    std::unordered_set<const void*> heaps;
};
static PoolStats g_pool_stats[6];

/// Whether `heap` is one this pool's pieces were seen in before; inserts it when it is not. `true`
/// means the piece came from a block made just now.
static bool first_piece_in(UINT32 slot, const void* heap) {
    if (slot > 5 || !heap) return false;
    PoolStats& c = g_pool_stats[slot];
    std::lock_guard<std::mutex> held(c.lock);
    // A heap's address can be taken again by a later block after its own was released. The set is
    // bounded so a long run does not grow it: past the cap it is cleared, and the first piece of
    // each live block then counts as new once (a stale `how` bit 8, not a wrong placement).
    if (c.heaps.size() >= 4096) c.heaps.clear();
    return c.heaps.insert(heap).second;
}

// Forces the cache of `slot` to be read again at the next ask: called where the pool's block list
// just changed (a block made here or by the pre-build), so a stale "low on free space" reading does
// not make every placement of the next 50 ms ask for a block that is already there.
static void pool_stats_invalidate(UINT32 slot) {
    if (slot > 5) return;
    PoolStats& c = g_pool_stats[slot];
    std::lock_guard<std::mutex> held(c.lock);
    c.at = {};
    c.ever = true; // still cached, just old: the next ask refreshes and sees the growth
}

// The statistics of `pool` (a pool of `heaps->pools` or `heaps->compact`; `slot` 0-5 picks the
// cache), refreshed when the cache is older than `STATS_EVERY_NS` (or never read). `refresh_ns`
// takes the time the walk took when this call refreshed (0 when reused), for the caller's
// `parts[3]`; `grew` says **this call's refresh** found more blocks than the one before it — only
// that call may set `how` bit 8, or a placement in the same 50 ms would inherit it.
static D3D12MA::Statistics pool_stats(D3D12MA::Pool* pool, UINT32 slot, UINT64* refresh_ns, bool* grew) {
    *refresh_ns = 0;
    *grew = false;
    if (!pool || slot > 5) return {};
    PoolStats& c = g_pool_stats[slot];
    std::lock_guard<std::mutex> held(c.lock);
    auto now = std::chrono::steady_clock::now();
    if (!c.ever || (UINT64)std::chrono::duration_cast<std::chrono::nanoseconds>(now - c.at).count() >= STATS_EVERY_NS) {
        auto began = now;
        pool->GetStatistics(&c.stats);
        *refresh_ns = ns_since(began);
        *grew = c.ever && c.stats.BlockCount > c.blocks_at_refresh;
        c.blocks_at_refresh = c.stats.BlockCount;
        c.at = began;
        c.ever = true;
    }
    return c.stats;
}


// {5C2E8E1B-93F4-4B0C-A6D1-3E7F0B2A9C44}
static const GUID PIECE = { 0x5c2e8e1b, 0x93f4, 0x4b0c, { 0xa6, 0xd1, 0x3e, 0x7f, 0x0b, 0x2a, 0x9c, 0x44 } };

struct Heaps {
    D3D12MA::Allocator* allocator;
    // [0] textures that are no targets, [1] targets, [2] textures placed on 4 KiB (no targets).
    D3D12MA::Pool* pools[3];
    // The same three for textures moved out of nearly empty heaps of the pools above
    // (`larp_d3d12ma_texture_compact`): their blocks hold only moved textures, so a move does not
    // land back among the pieces the block is meant to leave. A texture moved there is the same
    // placed resource, cut from a block of a pool of its own.
    D3D12MA::Pool* compact[3];
    UINT64 block;
};

// The info of a placed texture, private data of the texture (`larp_d3d12ma_texture_info`): its
// heap (the block of a pool, or its own heap for a texture larger than a block), its size, and
// the pool it is in (0-2 a pool's, 3 an own heap; `compact` set for a compaction pool's).
struct PlacedInfo {
    void* heap;
    UINT64 size;
    UINT64 offset;
    UINT32 pool;
    UINT32 compact;
};

// {0E7B2A61-5C4D-4F0A-9B3E-6D1C8A2F7E90}
static const GUID PIECE_INFO = { 0x0e7b2a61, 0x5c4d, 0x4f0a, { 0x9b, 0x3e, 0x6d, 0x1c, 0x8a, 0x2f, 0x7e, 0x90 } };

static D3D12_HEAP_FLAGS holds(int target) {
    return target ? D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES : D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES;
}

// The allocator and its pools of heaps of `block` bytes.
extern "C" HRESULT larp_d3d12ma_create(ID3D12Device* device, IDXGIAdapter* adapter, UINT64 block, Heaps** heaps) {
    *heaps = nullptr;
    D3D12MA::ALLOCATOR_DESC desc = {};
    desc.pDevice = device;
    desc.pAdapter = adapter;
    // A heap is not zeroed at its making: a piece holds what the texture before it held anyway.
    desc.Flags = D3D12MA::ALLOCATOR_FLAG_DEFAULT_POOLS_NOT_ZEROED;
    Heaps made = {};
    made.block = block;
    HRESULT hr = D3D12MA::CreateAllocator(&desc, &made.allocator);
    for (int i = 0; SUCCEEDED(hr) && i < 3; ++i) {
        D3D12MA::POOL_DESC pool = {};
        pool.HeapProperties.Type = D3D12_HEAP_TYPE_DEFAULT;
        pool.HeapFlags = holds(i == 1) | D3D12MA_RECOMMENDED_HEAP_FLAGS;
        pool.BlockSize = block;
        hr = made.allocator->CreatePool(&pool, &made.pools[i]);
    }
    // The compaction pools: made the same, best effort. One that cannot be made leaves its class
    // of texture where it is (a move of it fails, and the layer gives the move up).
    for (int i = 0; SUCCEEDED(hr) && i < 3; ++i) {
        D3D12MA::POOL_DESC pool = {};
        pool.HeapProperties.Type = D3D12_HEAP_TYPE_DEFAULT;
        pool.HeapFlags = holds(i == 1) | D3D12MA_RECOMMENDED_HEAP_FLAGS;
        pool.BlockSize = block;
        if (FAILED(made.allocator->CreatePool(&pool, &made.compact[i]))) made.compact[i] = nullptr;
    }
    if (FAILED(hr)) {
        for (D3D12MA::Pool* pool : made.pools)
            if (pool) pool->Release();
        for (D3D12MA::Pool* pool : made.compact)
            if (pool) pool->Release();
        if (made.allocator) made.allocator->Release();
        return hr;
    }
    *heaps = new Heaps(made);
    return S_OK;
}

// The most a texture takes at the default alignment for the small alignment to be asked for it.
// The host allows 4 KiB for a texture whose most detailed level is 64 KiB at most, and such a
// texture with all its levels takes under 128 KiB; the device says whether one asked is allowed.
static const UINT64 SMALL_MOST = 128 << 10;

// DirectX-Headers exposes the COM return buffer explicitly on Windows GNU.
static D3D12_RESOURCE_ALLOCATION_INFO allocation_info(ID3D12Device* device, const D3D12_RESOURCE_DESC* desc) {
#if defined(_MSC_VER) || !defined(_WIN32)
    return device->GetResourceAllocationInfo(0, 1, desc);
#else
    D3D12_RESOURCE_ALLOCATION_INFO info;
    return *device->GetResourceAllocationInfo(&info, 0, 1, desc);
#endif
}

// What `desc` takes placed on 4 KiB, where that is allowed and is less than `whole` (what it takes
// at the default alignment): `desc` then names that alignment, as the placed texture's description
// must. Not for a target (the host allows those only the default) nor a texture of several samples.
// A host that cannot place on 4 KiB answers with the default alignment, with a size made larger so
// that it can align the texture itself (vkd3d-proton, where the driver wants more), or with no
// size: each leaves `desc` as it was.
static bool on_4k(ID3D12Device* device, D3D12_RESOURCE_DESC* desc, D3D12_RESOURCE_ALLOCATION_INFO* whole) {
    if (whole->SizeInBytes > SMALL_MOST || desc->Alignment != 0 || desc->SampleDesc.Count != 1 ||
        desc->Layout != D3D12_TEXTURE_LAYOUT_UNKNOWN || desc->Dimension == D3D12_RESOURCE_DIMENSION_BUFFER ||
        (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)))
        return false;
    desc->Alignment = D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT;
    const D3D12_RESOURCE_ALLOCATION_INFO on = allocation_info(device, desc);
    if (on.SizeInBytes != UINT64_MAX && on.Alignment == D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT &&
        on.SizeInBytes < whole->SizeInBytes) {
        *whole = on;
        return true;
    }
    desc->Alignment = 0;
    return false;
}

// A texture of `desc` in `state`, placed in a piece of `info`'s size and alignment (what the device
// answered for `desc`) of a heap, of the pool of the textures on 4 KiB with `on_small` 鈥?or of the
// compaction pool of that class with `compact`; `how` as `larp_d3d12ma_texture`'s, without the 4.
static HRESULT place(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* desc,
                     const D3D12_RESOURCE_ALLOCATION_INFO* info, bool on_small, BOOL compact,
                     D3D12_RESOURCE_STATES state, BOOL grow, ID3D12Resource** texture, UINT32* how,
                     UINT64* parts) {
    *texture = nullptr;
    *how = 0;
    const int target = (desc->Flags & (D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL)) != 0;
    if (compact && info->SizeInBytes > heaps->block) return E_INVALIDARG;
    D3D12MA::Allocation* piece = nullptr;
    UINT32 pool_index = 3;  // an own heap
    HRESULT hr;
    if (info->SizeInBytes > heaps->block) {
        D3D12MA::ALLOCATION_DESC own = {};
        own.HeapType = D3D12_HEAP_TYPE_DEFAULT;
        own.ExtraHeapFlags = holds(target);
        own.Flags = D3D12MA::ALLOCATION_FLAG_COMMITTED;
        hr = heaps->allocator->AllocateMemory(&own, info, &piece);
        *how = 2;
    } else {
        pool_index = on_small ? 2 : (UINT32)target;
        D3D12MA::Pool* pool = (compact ? heaps->compact : heaps->pools)[pool_index];
        if (!pool) return E_FAIL;
        D3D12MA::ALLOCATION_DESC in = {};
        in.CustomPool = pool;
        in.Flags = grow ? D3D12MA::ALLOCATION_FLAG_NONE : D3D12MA::ALLOCATION_FLAG_NEVER_ALLOCATE;
        // The pools' statistics are not read here at all: the walk over every block and allocation
        // cost a placement 291-362 ms on a busy pool. Whether a block was made is answered O(1) by
        // the heap the piece lies in (below); the pre-build's low-water mark reads the cache.
        const UINT32 slot = pool_index + (compact ? 3 : 0);
        auto alloc_began = std::chrono::steady_clock::now();
        hr = heaps->allocator->AllocateMemory(&in, info, &piece);
        if (parts) parts[1] += ns_since(alloc_began);
        if (FAILED(hr) && !grow) {
            in.Flags = D3D12MA::ALLOCATION_FLAG_NONE;
            alloc_began = std::chrono::steady_clock::now();
            hr = heaps->allocator->AllocateMemory(&in, info, &piece);
            if (parts) parts[1] += ns_since(alloc_began);
            // No block had room (the first ask said so) and the retry was allowed one: a block was
            // made.
            *how = 1 | 8;
            pool_stats_invalidate(slot);
        }
        // Which pool served (bits 16-23: its index plus one), whether or not it made a block: the
        // layer's pre-build watches that pool's free space.
        *how |= (pool_index + 1) << 16;
        // A piece in a heap this pool has not seen before came from a block made just now. This is
        // the only placement that sees that heap for the first time, so bit 8 is not inherited by
        // the placements of the next 50 ms (one run: 9,983 pre-build requests, 43 served).
        if (SUCCEEDED(hr) && first_piece_in(slot, piece->GetHeap())) {
            *how |= 8;
            pool_stats_invalidate(slot);
        }
    }
    if (FAILED(hr)) return hr;
    auto placed_began = std::chrono::steady_clock::now();
    hr = device->CreatePlacedResource(piece->GetHeap(), piece->GetOffset(), desc, state, nullptr, IID_PPV_ARGS(texture));
    if (parts) parts[2] += ns_since(placed_began);
    if (SUCCEEDED(hr)) {
        // Where the texture lies, for the layer's sweep over its heaps (`larp_d3d12ma_texture_info`).
        PlacedInfo placed = { piece->GetHeap(), piece->GetSize(), piece->GetOffset(), pool_index, compact ? 1u : 0u };
        auto private_began = std::chrono::steady_clock::now();
        (*texture)->SetPrivateData(PIECE_INFO, sizeof(placed), &placed);
        hr = (*texture)->SetPrivateDataInterface(PIECE, piece);
        if (parts) parts[4] += ns_since(private_began);
    }
    // The texture holds the piece now; where it does not, this gives the piece back.
    piece->Release();
    if (FAILED(hr) && *texture) {
        (*texture)->Release();
        *texture = nullptr;
    }
    return hr;
}

// A texture of `asked` in `state`, placed in a piece of a heap; `bytes` is the piece's size. With
// `grow` its pool may make a heap for it; without, it is placed in the heaps there are, and only
// where none has room is a heap made all the same (`how` 1: the texture is needed). A texture
// larger than a heap gets a heap of its own (`how` 2). `how` has 4 added for a texture placed on
// 4 KiB, and `saved` is what that took less than the default alignment would have. A texture the
// device said it places on 4 KiB and then does not is placed at the default alignment.
extern "C" HRESULT larp_d3d12ma_texture(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* asked,
                                           D3D12_RESOURCE_STATES state, BOOL grow, ID3D12Resource** texture,
                                           UINT64* bytes, UINT32* how, UINT64* saved, UINT64* parts) {
    *texture = nullptr;
    *how = 0;
    *saved = 0;
    if (parts) parts[0] = parts[1] = parts[2] = parts[3] = parts[4] = 0;
    D3D12_RESOURCE_DESC desc = *asked;
    auto began = std::chrono::steady_clock::now();
    const D3D12_RESOURCE_ALLOCATION_INFO whole = allocation_info(device, &desc);
    if (parts) parts[0] += ns_since(began);
    if (whole.SizeInBytes == UINT64_MAX) return E_INVALIDARG;
    D3D12_RESOURCE_ALLOCATION_INFO info = whole;
    if (on_4k(device, &desc, &info)) {
        if (parts) parts[0] = ns_since(began);
        *bytes = info.SizeInBytes;
        if (SUCCEEDED(place(heaps, device, &desc, &info, true, FALSE, state, grow, texture, how, parts))) {
            *how += 4;
            *saved = whole.SizeInBytes - info.SizeInBytes;
            return S_OK;
        }
        desc.Alignment = 0;
    }
    if (parts) parts[0] = ns_since(began);
    *bytes = whole.SizeInBytes;
    return place(heaps, device, &desc, &whole, false, FALSE, state, grow, texture, how, parts);
}

// A texture of `asked` in `state` placed in a compaction pool's heap (`heaps->compact`): a texture
// moved out of a nearly empty heap of the pools above, in a block that holds only moved textures
// (`crate::texheap`'s compaction). Like `larp_d3d12ma_texture` with `grow`, without its own-heap
// path (a texture larger than a block is never moved). `bytes`, `how` and `saved` as there.
extern "C" HRESULT larp_d3d12ma_texture_compact(Heaps* heaps, ID3D12Device* device, const D3D12_RESOURCE_DESC* asked,
                                                D3D12_RESOURCE_STATES state, ID3D12Resource** texture,
                                                UINT64* bytes, UINT32* how, UINT64* saved) {
    *texture = nullptr;
    *how = 0;
    *saved = 0;
    D3D12_RESOURCE_DESC desc = *asked;
    const D3D12_RESOURCE_ALLOCATION_INFO whole = allocation_info(device, &desc);
    if (whole.SizeInBytes == UINT64_MAX || whole.SizeInBytes > heaps->block) return E_INVALIDARG;
    D3D12_RESOURCE_ALLOCATION_INFO info = whole;
    if (on_4k(device, &desc, &info)) {
        *bytes = info.SizeInBytes;
        if (SUCCEEDED(place(heaps, device, &desc, &info, true, TRUE, state, TRUE, texture, how, nullptr))) {
            *how += 4;
            *saved = whole.SizeInBytes - info.SizeInBytes;
            return S_OK;
        }
        desc.Alignment = 0;
    }
    *bytes = whole.SizeInBytes;
    return place(heaps, device, &desc, &whole, false, TRUE, state, TRUE, texture, how, nullptr);
}

// Where a placed texture lies: its heap (a block of a pool, or its own), its size in it, the pool// {0,1,2}, and whether it is in a compaction pool. `crate::texheap`'s sweep over nearly empty heaps.
extern "C" HRESULT larp_d3d12ma_texture_info(ID3D12Resource* texture, void** heap, UINT64* size,
                                             UINT32* pool, UINT32* compact) {
    *heap = nullptr;
    *size = 0;
    *pool = 3;
    *compact = 0;
    UINT32 len = 0;
    if (FAILED(texture->GetPrivateData(PIECE_INFO, &len, nullptr)) || len != sizeof(PlacedInfo))
        return E_FAIL;
    PlacedInfo info = {};
    if (FAILED(texture->GetPrivateData(PIECE_INFO, &len, &info)) || len != sizeof(PlacedInfo))
        return E_FAIL;
    *heap = info.heap;
    *size = info.size;
    *pool = info.pool;
    *compact = info.compact;
    return S_OK;
}

// The bytes of the allocator's heaps of the card's own memory, and those of them in pieces taken (the
// allocator's own counts; no pass over its heaps).
extern "C" void larp_d3d12ma_bytes(Heaps* heaps, UINT64* all, UINT64* taken) {
    D3D12MA::Budget own = {};
    heaps->allocator->GetBudget(&own, nullptr);
    *all = own.Stats.BlockBytes;
    *taken = own.Stats.AllocationBytes;
}

// The pools' heaps, the compaction pools' among them: their count and bytes (a pass over them, for
// a line said now and then). What `larp_d3d12ma_bytes` counts beyond these bytes is in heaps of one
// texture.
extern "C" void larp_d3d12ma_blocks(Heaps* heaps, UINT64* count, UINT64* bytes) {
    *count = 0;
    *bytes = 0;
    for (int i = 0; i < 3; ++i) {
        D3D12MA::Pool* both[2] = { heaps->pools[i], heaps->compact[i] };
        for (D3D12MA::Pool* pool : both) {
            if (!pool) continue;
            D3D12MA::Statistics s = {};
            pool->GetStatistics(&s);
            *count += s.BlockCount;
            *bytes += s.BlockBytes;
        }
    }
}

// Gives every empty heap of the pools back to the system but one, and answers how many went. The
// layer calls this while the card's use is past its target: the allocator otherwise keeps one
// empty heap for the next texture and never gives it back while the process is under the system's
// budget, so a rush that made heaps keeps the memory on the card after it passes (`texheap`).
extern "C" UINT32 larp_d3d12ma_release_empty(Heaps* heaps) {
    UINT32 released = 0;
    for (int i = 0; i < 3; ++i) {
        D3D12MA::Pool* both[2] = { heaps->pools[i], heaps->compact[i] };
        for (D3D12MA::Pool* pool : both)
            if (pool) released += pool->ReleaseEmptyHeaps();
    }
    return released;
}

// Probe only (no allocation policy here): how long a bare `CreateHeap` of `bytes` takes on the
// calling thread, `times` times, in nanoseconds (`UINT64_MAX` where one failed). Each heap is
// released at once, so nothing stays on the card. It answers two questions with one run: whether a
// smaller block is cheaper (2 MiB against 16 MiB), and whether the same call is as slow on a thread
// that is not the title's.
extern "C" void larp_d3d12ma_probe_heap(ID3D12Device* device, UINT64 bytes, UINT32 times, UINT64* out_ns) {
    for (UINT32 i = 0; i < times; ++i) {
        D3D12_HEAP_DESC desc = {};
        desc.SizeInBytes = bytes;
        desc.Properties.Type = D3D12_HEAP_TYPE_DEFAULT;
        desc.Flags = D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES | D3D12_HEAP_FLAG_CREATE_NOT_ZEROED;
        ID3D12Heap* heap = nullptr;
        auto began = std::chrono::steady_clock::now();
        HRESULT hr = device->CreateHeap(&desc, IID_PPV_ARGS(&heap));
        out_ns[i] = ns_since(began);
        if (heap) heap->Release();
        if (FAILED(hr)) out_ns[i] = UINT64_MAX;
    }
}

// Pre-builds one block in pool `pool` (0-2) for `crate::texheap`'s worker, on whatever thread calls
// this (never the title's): allocates a `seed` piece, which makes a block where none has room, and
// keeps that allocation in `*out` — an empty block is deleted by `BlockVector::Free`
// (D3D12MemAlloc.cpp:8762-8770), so the block stays only while something is allocated in it. `made`
// says a block was created. The caller releases the seed (`larp_d3d12ma_prebuild_release`); the
// block it was in is then empty and `larp_d3d12ma_release_empty` gives it back while the card is
// over target.
extern "C" HRESULT larp_d3d12ma_prebuild(Heaps* heaps, UINT32 pool, UINT64 seed,
                                         D3D12MA::Allocation** out, UINT32* made) {
    *out = nullptr;
    *made = 0;
    if (pool > 2) return E_INVALIDARG;
    D3D12MA::Pool* p = heaps->pools[pool];
    if (!p) return E_FAIL;
    D3D12_RESOURCE_ALLOCATION_INFO info = {};
    info.SizeInBytes = seed;
    info.Alignment = D3D12_DEFAULT_RESOURCE_PLACEMENT_ALIGNMENT;
    D3D12MA::ALLOCATION_DESC in = {};
    in.CustomPool = p;
    in.Flags = D3D12MA::ALLOCATION_FLAG_NONE;
    D3D12MA::Statistics before = {}, after = {};
    p->GetStatistics(&before);
    D3D12MA::Allocation* piece = nullptr;
    HRESULT hr = heaps->allocator->AllocateMemory(&in, &info, &piece);
    p->GetStatistics(&after);
    if (FAILED(hr)) return hr;
    if (after.BlockCount > before.BlockCount) {
        *made = 1;
        // The pool's cached free space is stale now: a placement must see the block this made.
        pool_stats_invalidate(pool);
    }
    *out = piece;
    return S_OK;
}

extern "C" void larp_d3d12ma_prebuild_release(D3D12MA::Allocation* seed) {
    if (seed) seed->Release();
}

// The free space of pool `pool` (0-2): its blocks' bytes less what is taken from them, from the
// cached statistics (a placement must not walk the pool's blocks). A stale answer is fine: the
// caller asks whether the pool is running low, a frame-level question.
extern "C" void larp_d3d12ma_pool_free(Heaps* heaps, UINT32 pool, UINT64* free_bytes) {
    *free_bytes = 0;
    if (pool > 2) return;
    UINT64 refresh = 0;
    bool grew = false;
    D3D12MA::Statistics s = pool_stats(heaps->pools[pool], pool, &refresh, &grew);
    *free_bytes = s.BlockBytes - s.AllocationBytes;
}
