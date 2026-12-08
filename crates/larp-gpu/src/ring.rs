//! A ring of the last presented pictures (`LARP_FRAME_RING=1`): every frame
//! the screen gets is downsampled on the card to 960x540, 8-bit RGBA, and
//! kept in one of [`FRAMES`] textures (about three seconds at 30 frames a
//! second, ~187 MB of card memory). F8 copies the whole ring out and writes
//! its frames as PNG files on a thread of its own, then the ring rolls on:
//! a transient the eye catches for a frame or two can be looked at after the
//! fact.
//!
//! The same press opens a forward recording: after the ring is copied out,
//! every presented picture for the next [`FW_SECONDS`] seconds is
//! downsampled to 1920x1080 into one of [`FW_SLOTS`] textures and copied into
//! its read-back buffer inside the present list (no wait on the present
//! thread); a thread of its own maps the buffers once their copies have run,
//! writes PNGs and recycles the slots. At most [`FW_SLOTS`] frames wait for
//! that thread: beyond it the picture is not taken and the recording goes
//! on. So one press covers the ~3.7 s before it and the ~6 s after it, at
//! the display's own frame rate, without holding a present.
//!
//! Off by default: with `LARP_FRAME_RING` unset the present paths do one
//! atomic read each and nothing is made. The capture is taken from the swap
//! chain's finished back buffer inside the layer's own present list (both
//! the title's frame with frame generation off, and the pacer's generated
//! and kept pictures with it on): the picture, the planes over it and the
//! layer's panel alike, so it is what the screen is handed.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use crate::host::{Host, transition};

const WIDTH: u32 = 960;
const HEIGHT: u32 = 540;
/// The frames kept: ~3 s at 30 a second, ~187 MB at 8-bit RGBA.
const FRAMES: usize = 90;
const FORMAT: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;
const ROW: usize = WIDTH as usize * 4;

/// The forward recording: 1920x1080, every presented frame for
/// [`FW_SECONDS`]. [`FW_SLOTS`] frames may wait for the writing thread: 24
/// textures and 24 read-back buffers (about 400 MB) cover the seconds the
/// writer falls behind at the display's rate.
const FW_WIDTH: u32 = 1920;
const FW_HEIGHT: u32 = 1080;
const FW_SLOTS: usize = 24;
const FW_SECONDS: u64 = 6;
const FW_ROW: usize = FW_WIDTH as usize * 4;

/// `LARP_FRAME_RING=1`: the ring is made and the present paths capture.
pub fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| matches!(std::env::var("LARP_FRAME_RING").as_deref(), Ok("1")))
}

struct Ring {
    textures: Vec<ID3D12Resource>,
    /// Each texture's state between the lists that use it (the present lists
    /// write them, the dump moves them to the copy queue and back).
    states: Mutex<Vec<D3D12_RESOURCE_STATES>>,
    /// Per texture: the presented number and the wall clock of the frame it
    /// holds, if one does.
    slots: Mutex<Vec<Option<(u64, SystemTime)>>>,
    /// The next presented number.
    next: AtomicU64,
    /// A dump is copying the ring out: its textures must not be written.
    dumping: AtomicBool,
}

// SAFETY: card objects are free-threaded; the mutexes and atomics are what
// are shared, and each write and dump takes them in turn.
unsafe impl Send for Ring {}
// SAFETY: as above.
unsafe impl Sync for Ring {}

impl Ring {
    fn make() -> Option<Ring> {
        let host = crate::host::host()?;
        let device = &host.device;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(WIDTH),
            Height: HEIGHT,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let mut textures = Vec::with_capacity(FRAMES);
        for _ in 0..FRAMES {
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation of a texture.
            match unsafe {
                device.CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut made,
                )
            } {
                Ok(()) => {
                    let texture = made?;
                    crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &heap, &texture);
                    textures.push(texture);
                }
                Err(e) => {
                    tracing::warn!(error = %e, "frame ring: a ring texture could not be made (LARP_FRAME_RING)");
                    return None;
                }
            }
        }
        tracing::info!(
            frames = FRAMES,
            width = WIDTH,
            height = HEIGHT,
            megabytes = (WIDTH as u64 * HEIGHT as u64 * 4 * FRAMES as u64) / 1_000_000,
            "frame ring: on (LARP_FRAME_RING=1); F8 dumps the last frames and records the next seconds"
        );
        // The forward recording's slots are made now, off the presenting
        // thread, so the first press does not pay for them.
        std::thread::Builder::new()
            .name("frame-ring-make".into())
            .spawn(|| {
                let _ = forward();
            })
            .ok();
        Some(Ring {
            textures,
            states: Mutex::new(vec![D3D12_RESOURCE_STATE_COMMON; FRAMES]),
            slots: Mutex::new(vec![None; FRAMES]),
            next: AtomicU64::new(0),
            dumping: AtomicBool::new(false),
        })
    }
}

fn ring() -> Option<&'static Ring> {
    static RING: OnceLock<Option<Ring>> = OnceLock::new();
    RING.get_or_init(|| if enabled() { Ring::make() } else { None }).as_ref()
}

/// The forward recording: idle, recording, or draining (its last frames
/// being written).
const IDLE: u8 = 0;
const RECORDING: u8 = 1;
const DRAINING: u8 = 2;

struct Forward {
    /// [`FW_SLOTS`] pictures in their render target state, and the read-back
    /// buffer each is copied into inside the present list.
    textures: Vec<ID3D12Resource>,
    readbacks: Vec<ID3D12Resource>,
    states: Mutex<Vec<D3D12_RESOURCE_STATES>>,
    /// Slots not in flight: taken by a present, given back by the writer.
    free: Mutex<Vec<usize>>,
    /// Copied frames the writer has not taken yet, oldest first.
    pending: Mutex<VecDeque<(u64, SystemTime, usize)>>,
    /// The last presented number whose list is known to be submitted: the
    /// writer may read back every frame up to it.
    submitted: AtomicU64,
    next: AtomicU64,
    phase: AtomicU8,
    started: Mutex<Option<Instant>>,
    folder: Mutex<Option<PathBuf>>,
    dropped: AtomicU64,
    written: AtomicU64,
}

// SAFETY: card objects are free-threaded; the state shared between the
// presenting thread and the writer is behind the mutexes and atomics.
unsafe impl Send for Forward {}
// SAFETY: as above.
unsafe impl Sync for Forward {}

static FORWARD: OnceLock<Option<Forward>> = OnceLock::new();

fn forward() -> Option<&'static Forward> {
    FORWARD.get_or_init(|| if enabled() { Forward::make() } else { None }).as_ref()
}

impl Forward {
    fn make() -> Option<Forward> {
        let host = crate::host::host()?;
        let device = &host.device;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(FW_WIDTH),
            Height: FW_HEIGHT,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let mut textures = Vec::with_capacity(FW_SLOTS);
        let mut readbacks = Vec::with_capacity(FW_SLOTS);
        for _ in 0..FW_SLOTS {
            let mut made: Option<ID3D12Resource> = None;
            // SAFETY: plain creation of a texture.
            match unsafe {
                device.CreateCommittedResource(
                    &heap,
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut made,
                )
            } {
                Ok(()) => {
                    let texture = made?;
                    crate::hostmem::committed(crate::hostmem::Pool::Diagnostics, &heap, &texture);
                    textures.push(texture);
                }
                Err(e) => {
                    tracing::warn!(error = %e, "frame ring: a forward texture could not be made");
                    return None;
                }
            }
            let buffer = readback_buffer(device, FW_ROW * FW_HEIGHT as usize)?;
            readbacks.push(buffer);
        }
        tracing::info!(
            slots = FW_SLOTS,
            width = FW_WIDTH,
            height = FW_HEIGHT,
            megabytes = (FW_WIDTH as u64 * FW_HEIGHT as u64 * 4 * FW_SLOTS as u64 * 2) / 1_000_000,
            "frame ring: forward recording slots made (the next F8 records ~6 s ahead)"
        );
        Some(Forward {
            textures,
            readbacks,
            states: Mutex::new(vec![D3D12_RESOURCE_STATE_COMMON; FW_SLOTS]),
            free: Mutex::new((0..FW_SLOTS).collect()),
            pending: Mutex::new(VecDeque::new()),
            submitted: AtomicU64::new(0),
            next: AtomicU64::new(0),
            phase: AtomicU8::new(IDLE),
            started: Mutex::new(None),
            folder: Mutex::new(None),
            dropped: AtomicU64::new(0),
            written: AtomicU64::new(0),
        })
    }

    /// Every present says which lists are submitted: at `presented`, every
    /// frame before it was recorded and its list submitted.
    fn note_present(&self, presented: u64) {
        let _ = self.submitted.fetch_max(presented.saturating_sub(1), Relaxed);
    }

    /// Opens the window: every present from now for [`FW_SECONDS`] is
    /// recorded, and the writer thread drains the slots meanwhile. Called on
    /// the dump thread once the ring is copied out; a press during a
    /// recording leaves it running.
    fn begin(&self, folder: PathBuf) {
        if self.phase.load(Relaxed) != IDLE {
            return;
        }
        *self.free.lock().unwrap_or_else(|e| e.into_inner()) = (0..FW_SLOTS).collect();
        self.pending.lock().unwrap_or_else(|e| e.into_inner()).clear();
        self.next.store(0, Relaxed);
        self.submitted.store(0, Relaxed);
        self.dropped.store(0, Relaxed);
        self.written.store(0, Relaxed);
        *self.folder.lock().unwrap_or_else(|e| e.into_inner()) = Some(folder);
        *self.started.lock().unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
        self.phase.store(RECORDING, Relaxed);
        tracing::info!(
            seconds = FW_SECONDS,
            slots = FW_SLOTS,
            width = FW_WIDTH,
            height = FW_HEIGHT,
            "frame ring: forward recording starts (every presented frame, written as it goes)"
        );
        if let Err(e) = std::thread::Builder::new().name("frame-ring-fwd".into()).spawn(drain_forward) {
            tracing::warn!(error = %e, "frame ring: no thread for the forward recording's dump");
            self.phase.store(IDLE, Relaxed);
        }
    }

    /// One presented frame inside the window: a downsample into a free slot
    /// and a copy of it into that slot's read-back buffer, both in the
    /// present list. No wait: the writer takes the slot once the copy has
    /// run. With no slot free the frame is dropped and the recording goes
    /// on.
    fn record(&self, host: &Host, list: &ID3D12GraphicsCommandList, back: &ID3D12Resource, format: DXGI_FORMAT, presented: u64) {
        if self.phase.load(Relaxed) != RECORDING {
            return;
        }
        let elapsed = self.started.lock().unwrap_or_else(|e| e.into_inner()).map(|t| t.elapsed());
        if elapsed.is_none_or(|e| e >= Duration::from_secs(FW_SECONDS)) {
            // The current present's list is about to be submitted; the
            // writer may read every frame up to it.
            let _ = self.submitted.fetch_max(presented, Relaxed);
            let _ = self.phase.compare_exchange(RECORDING, DRAINING, Relaxed, Relaxed);
            return;
        }
        let Some(slot) = self.free.lock().unwrap_or_else(|e| e.into_inner()).pop() else {
            self.dropped.fetch_add(1, Relaxed);
            return;
        };
        {
            let mut states = self.states.lock().unwrap_or_else(|e| e.into_inner());
            if states[slot] != D3D12_RESOURCE_STATE_RENDER_TARGET {
                // SAFETY: an open present list and our own texture.
                unsafe {
                    list.ResourceBarrier(&[transition(
                        &self.textures[slot],
                        states[slot],
                        D3D12_RESOURCE_STATE_RENDER_TARGET,
                    )])
                };
                states[slot] = D3D12_RESOURCE_STATE_RENDER_TARGET;
            }
        }
        if crate::planes::record(host, list, &self.textures[slot], [FW_WIDTH, FW_HEIGHT], FORMAT, back, format, false) {
            // SAFETY: the present list records a copy of our texture into
            // our read-back buffer, which the writer maps only after the
            // list has run.
            unsafe {
                list.ResourceBarrier(&[transition(
                    &self.textures[slot],
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                self.states.lock().unwrap_or_else(|e| e.into_inner())[slot] = D3D12_RESOURCE_STATE_COPY_SOURCE;
                let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: FORMAT,
                        Width: FW_WIDTH,
                        Height: FW_HEIGHT,
                        Depth: 1,
                        RowPitch: FW_ROW as u32,
                    },
                };
                let to = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&self.readbacks[slot]),
                    Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
                };
                let from = D3D12_TEXTURE_COPY_LOCATION {
                    pResource: std::mem::transmute_copy(&self.textures[slot]),
                    Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                    Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
                };
                list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
            }
            let n = self.next.fetch_add(1, Relaxed) + 1;
            if n == 1 {
                tracing::info!(presented, width = FW_WIDTH, height = FW_HEIGHT, "frame ring: the forward recording's first frame");
            }
            self.pending.lock().unwrap_or_else(|e| e.into_inner()).push_back((presented, SystemTime::now(), slot));
        } else {
            // The draw did not record: give the slot back untouched.
            self.free.lock().unwrap_or_else(|e| e.into_inner()).push(slot);
        }
    }
}

/// The writer: maps each slot's read-back buffer once the copies have run
/// and writes its picture, recycling the slot. Runs from [`Forward::begin`]
/// until the window closes and the backlog is written.
fn drain_forward() {
    let (Some(forward), Some(host)) = (forward(), crate::host::host()) else { return };
    let Some(folder) = forward.folder.lock().unwrap_or_else(|e| e.into_inner()).clone() else {
        forward.phase.store(IDLE, Relaxed);
        return;
    };
    let total = FW_ROW * FW_HEIGHT as usize;
    let mut pixels = vec![0u8; total];
    let mut index = String::new();
    // An empty list on the graphics queue: its fence, reached, says every
    // present list submitted before it (and so every copy in them) has run.
    let Some(order) = empty_list(host) else {
        forward.phase.store(IDLE, Relaxed);
        return;
    };
    let mut batch = 0u64;
    loop {
        let done = forward.phase.load(Relaxed) == DRAINING;
        let (ready, empty) = {
            let mut pending = forward.pending.lock().unwrap_or_else(|e| e.into_inner());
            let submitted = forward.submitted.load(Relaxed);
            let mut ready = Vec::new();
            while let Some(&(seq, at, slot)) = pending.front() {
                if seq > submitted {
                    break;
                }
                pending.pop_front();
                ready.push((seq, at, slot));
            }
            (ready, pending.is_empty())
        };
        if !ready.is_empty() {
            let Some(fence) = order_order(host, &order, &mut batch) else { break };
            if !wait(&fence, batch, Duration::from_secs(10)) {
                tracing::warn!("frame ring: the graphics queue did not reach the forward writer's list");
                break;
            }
            for (seq, at, slot) in ready {
                // SAFETY: the copy of this slot ran with its list; the
                // buffer is not named by any list until its slot is given
                // back below.
                unsafe {
                    let mut data = std::ptr::null_mut();
                    if forward.readbacks[slot].Map(0, None, Some(&mut data)).is_err() {
                        forward.dropped.fetch_add(1, Relaxed);
                    } else {
                        std::ptr::copy_nonoverlapping(data.cast::<u8>(), pixels.as_mut_ptr(), total);
                        forward.readbacks[slot].Unmap(0, None);
                        let file = folder.join(format!("frame-{seq}.png"));
                        crate::capture::save_png_full(&file, FW_WIDTH, FW_HEIGHT, FW_ROW, false, &pixels);
                        index.push_str(&format!("forward\tframe-{seq}.png\t{seq}\t{}\n", utc(at)));
                        forward.written.fetch_add(1, Relaxed);
                    }
                }
                forward.free.lock().unwrap_or_else(|e| e.into_inner()).push(slot);
            }
            continue;
        }
        if done && empty {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    use std::io::Write;
    if !index.is_empty()
        && let Ok(mut file) = std::fs::OpenOptions::new().append(true).create(true).open(folder.join("index.txt"))
    {
        let _ = file.write_all(index.as_bytes());
    }
    let written = forward.written.load(Relaxed);
    let dropped = forward.dropped.load(Relaxed);
    forward.phase.store(IDLE, Relaxed);
    tracing::info!(
        frames = written,
        dropped,
        path = %folder.display(),
        "frame ring: the forward recording written; F8 starts another"
    );
}

/// An empty closed list of the graphics queue's and its own fence, reused by
/// the forward writer's batches.
struct Order {
    _allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
}

fn empty_list(host: &Host) -> Option<Order> {
    // SAFETY: plain object creation.
    unsafe {
        let allocator: ID3D12CommandAllocator = host.device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
        let list: ID3D12GraphicsCommandList =
            host.device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).ok()?;
        list.Close().ok()?;
        let fence: ID3D12Fence = host.device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE).ok()?;
        Some(Order { _allocator: allocator, list, fence })
    }
}

fn order_order(host: &Host, order: &Order, batch: &mut u64) -> Option<ID3D12Fence> {
    *batch += 1;
    host.run_own(&order.list, &order.fence, *batch).ok()?;
    Some(order.fence.clone())
}

fn readback_buffer(device: &ID3D12Device, bytes: usize) -> Option<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes as u64,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation of a buffer.
    match unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut made,
        )
    } {
        Ok(()) => made.inspect(|buffer| crate::hostmem::committed(crate::hostmem::Pool::ReadBack, &heap, buffer)),
        Err(e) => {
            tracing::warn!(error = %e, "frame ring: a read-back buffer could not be made");
            None
        }
    }
}

/// Records into `list`, the layer's present list, the downsample of `back`
/// (the finished swap chain buffer, in `format`) into the ring's next
/// texture. The caller has put `back` in `PIXEL_SHADER_RESOURCE` and leaves
/// it for the present's transition.
pub(crate) fn record(
    host: &Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    format: DXGI_FORMAT,
) {
    let Some(ring) = ring() else { return };
    if ring.dumping.load(Relaxed) {
        return;
    }
    let seq = ring.next.fetch_add(1, Relaxed) + 1;
    let slot = ((seq - 1) as usize) % FRAMES;
    {
        let mut states = ring.states.lock().unwrap_or_else(|e| e.into_inner());
        if states[slot] != D3D12_RESOURCE_STATE_RENDER_TARGET {
            // SAFETY: an open present list and our own texture.
            unsafe {
                list.ResourceBarrier(&[transition(
                    &ring.textures[slot],
                    states[slot],
                    D3D12_RESOURCE_STATE_RENDER_TARGET,
                )])
            };
            states[slot] = D3D12_RESOURCE_STATE_RENDER_TARGET;
        }
    }
    // The same draw the layer stretches a plane with: linear filtered, into
    // a 960x540 target, no exposure but the title's own.
    if crate::planes::record(host, list, &ring.textures[slot], [WIDTH, HEIGHT], FORMAT, back, format, false) {
        ring.slots.lock().unwrap_or_else(|e| e.into_inner())[slot] = Some((seq, SystemTime::now()));
    }
    // The press's forward recording, if one runs (its slots are made at
    // startup, so a run that never presses still makes them once).
    if let Some(Some(forward)) = FORWARD.get() {
        forward.note_present(seq);
        forward.record(host, list, back, format, seq);
    }
}

/// F8 (`larp_hle`'s input): the ring is copied out and written as PNGs on a
/// thread of its own, and a forward recording of the next seconds starts
/// once the ring is out.
pub fn key() {
    let Some(ring) = ring() else { return };
    if ring.dumping.swap(true, Relaxed) {
        tracing::info!("frame ring: a dump is already being written; the ring keeps rolling");
        return;
    }
    if let Err(e) = std::thread::Builder::new().name("frame-ring".into()).spawn(dump) {
        ring.dumping.store(false, Relaxed);
        tracing::warn!(error = %e, "frame ring: no thread for the dump");
    }
}

fn dump() {
    let result = (|| -> Option<()> {
        let ring = ring()?;
        let host = crate::host::host()?;
        let entries: Vec<(u64, SystemTime, usize)> = {
            let slots = ring.slots.lock().unwrap_or_else(|e| e.into_inner());
            let mut entries: Vec<_> =
                slots.iter().enumerate().filter_map(|(slot, s)| s.map(|(seq, at)| (seq, at, slot))).collect();
            entries.sort_by_key(|e| e.0);
            entries
        };
        let folder = if entries.is_empty() { folder(SystemTime::now()) } else { folder(entries[0].1) };
        if let Err(e) = std::fs::create_dir_all(&folder) {
            tracing::warn!(error = %e, path = %folder.display(), "frame ring: the dump folder cannot be made");
            return Some(());
        }
        let mut index = String::from("kind\tframe\tpresented\twall clock (UTC)\n");
        if entries.is_empty() {
            ring.dumping.store(false, Relaxed);
            let _ = std::fs::write(folder.join("index.txt"), &index);
            tracing::info!("frame ring: the ring has no frames yet; only the forward recording starts");
        } else {
            let (pixels, row) = read_frames(ring, host, &entries)?;
            // The ring rolls on again before the pictures are written.
            ring.dumping.store(false, Relaxed);
            for &(seq, at, _) in &entries {
                index.push_str(&format!("ring\tframe-{seq}.png\t{seq}\t{}\n", utc(at)));
            }
            // The index is written before the forward recording can append
            // to it.
            if let Err(e) = std::fs::write(folder.join("index.txt"), &index) {
                tracing::warn!(error = %e, path = %folder.display(), "frame ring: index.txt not written");
            }
            // The forward recording of the next seconds starts here, beside
            // the ring's own frames.
            if let Some(forward) = forward() {
                forward.begin(folder.clone());
            }
            for (k, &(seq, _, _)) in entries.iter().enumerate() {
                let rows = &pixels[k * row * HEIGHT as usize..(k + 1) * row * HEIGHT as usize];
                let file = folder.join(format!("frame-{seq}.png"));
                crate::capture::save_png_full(&file, WIDTH, HEIGHT, row, false, rows);
            }
            tracing::info!(
                frames = entries.len(),
                path = %folder.display(),
                "frame ring: the last frames written; the forward recording runs now"
            );
        }
        Some(())
    })();
    let _ = result;
    if let Some(ring) = ring() {
        ring.dumping.store(false, Relaxed);
    }
}

/// The dump's folder: `logs/cap-<yyyyMMdd-HHmmss>` under the working folder
/// (the package's root, which the launcher sets), named by the oldest frame
/// kept.
fn folder(oldest: SystemTime) -> PathBuf {
    let root = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    root.join("logs").join(format!("cap-{}", stamp(oldest)))
}

/// The ring's frames copied to the PC's memory: one row-pitched RGBA run per
/// frame, oldest first.
fn read_frames(ring: &Ring, host: &Host, entries: &[(u64, SystemTime, usize)]) -> Option<(Vec<u8>, usize)> {
    let device = &host.device;
    let height = HEIGHT as usize;
    let total = ROW * height * entries.len();
    // SAFETY: our lists, fence and buffer; every resource is kept until the
    // fence behind it has been reached.
    unsafe {
        // A list on the graphics queue first: every ring draw sent so far is
        // finished when its fence is reached, and the textures a dump reads
        // leave the render target state there.
        let order_allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).ok()?;
        let order: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &order_allocator, None).ok()?;
        {
            let mut states = ring.states.lock().unwrap_or_else(|e| e.into_inner());
            for &(_, _, slot) in entries {
                if states[slot] != D3D12_RESOURCE_STATE_COPY_SOURCE {
                    order.ResourceBarrier(&[transition(
                        &ring.textures[slot],
                        states[slot],
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                    )]);
                    states[slot] = D3D12_RESOURCE_STATE_COPY_SOURCE;
                }
            }
        }
        order.Close().ok()?;
        let ordered: ID3D12Fence = device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE).ok()?;
        host.run_own(&order, &ordered, 1).ok()?;
        if !wait(&ordered, 1, Duration::from_secs(5)) {
            tracing::warn!("frame ring: the graphics queue did not reach the dump's list");
            return None;
        }
        // The read-back buffer and the copies, on the copy queue.
        let buffer = readback_buffer(device, total)?;
        let copy_allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY).ok()?;
        let copy: ID3D12GraphicsCommandList =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &copy_allocator, None).ok()?;
        for (k, &(_, _, slot)) in entries.iter().enumerate() {
            let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: (k * ROW * height) as u64,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: FORMAT,
                    Width: WIDTH,
                    Height: HEIGHT,
                    Depth: 1,
                    RowPitch: ROW as u32,
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffer),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
            };
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&ring.textures[slot]),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            copy.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
        copy.Close().ok()?;
        let copied: ID3D12Fence = device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE).ok()?;
        host.run_copy_list(&copy, &copied, 1).ok()?;
        if !wait(&copied, 1, Duration::from_secs(5)) {
            tracing::warn!("frame ring: the copy queue did not reach the dump's copies");
            return None;
        }
        let mut data = std::ptr::null_mut();
        if buffer.Map(0, None, Some(&mut data)).is_err() {
            tracing::warn!("frame ring: the read-back buffer cannot be mapped");
            return None;
        }
        let mut pixels = vec![0u8; total];
        std::ptr::copy_nonoverlapping(data.cast::<u8>(), pixels.as_mut_ptr(), total);
        buffer.Unmap(0, None);
        Some((pixels, ROW))
    }
}

fn wait(fence: &ID3D12Fence, value: u64, limit: Duration) -> bool {
    let until = Instant::now() + limit;
    loop {
        // SAFETY: our fence.
        if unsafe { fence.GetCompletedValue() } >= value {
            return true;
        }
        if Instant::now() >= until {
            return false;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// `yyyyMMdd-HHmmss` of `at`, in UTC.
fn stamp(at: SystemTime) -> String {
    let (year, month, day, hour, minute, second, _) = broken_down(at);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}")
}

/// `yyyy-MM-dd HH:mm:ss.SSSZ` of `at`.
fn utc(at: SystemTime) -> String {
    let (year, month, day, hour, minute, second, millis) = broken_down(at);
    format!("{year:04}-{month:02}-{day:02} {hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

fn broken_down(at: SystemTime) -> (i64, u32, u32, u32, u32, u32, u32) {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let seconds = since.as_secs();
    let days = (seconds / 86_400) as i64;
    let of_day = seconds % 86_400;
    let (year, month, day) = civil_from_days(days);
    (
        year,
        month,
        day,
        (of_day / 3600) as u32,
        ((of_day % 3600) / 60) as u32,
        (of_day % 60) as u32,
        since.subsec_millis(),
    )
}

/// The civil date of `days` since 1970-01-01 (Howard Hinnant's `civil_from_days`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let of_era = (z - era * 146_097) as u64;
    let year_of_era = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let year = year_of_era as i64 + era * 400;
    let day_of_year = of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * month_prime + 2) / 5 + 1) as u32;
    let month = if month_prime < 10 { month_prime + 3 } else { month_prime - 9 } as u32;
    (if month <= 2 { year + 1 } else { year }, month, day)
}

#[cfg(test)]
mod tests {
    use super::{civil_from_days, utc};

    #[test]
    fn the_epoch_and_a_later_day_are_named() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_723), (2024, 1, 1));
        assert_eq!(utc(std::time::UNIX_EPOCH + std::time::Duration::from_millis(1_700_000_000_123)), "2023-11-14 22:13:20.123Z");
    }
}
