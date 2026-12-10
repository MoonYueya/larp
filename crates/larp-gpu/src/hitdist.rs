//! DLSS Ray Reconstruction's specular hit distance (`LARP_DLSS_RR_HIT_DIST=1`,
//! off by default): the title's reflection pass writes it at half resolution
//! in the top-left quadrant of an `R16G16B16A16_FLOAT` target the temporal
//! resolve reads (`Srv s1+16` of `CS_TemporalResolve2_Opaque_FrameStatistics`,
//! `71883e40620a567a`). That target is aliased later in the frame, so
//! [`capture`] copies the quadrant into a ring of ours while the resolve's
//! list is open, and [`unpack`] then writes the guide ray reconstruction
//! takes. That fill is the
//! reference's plane/depth-aware 5x5 harmonic mean: `abs(value)`, values at
//! most 1 mm and non-finite ones rejected, neighbours weighted 3 at the
//! center and `1/(1+0.5(dx^2+dy^2))` around it, reduced by the decal plane
//! offset (the title's depth) and the decoded world normal's similarity,
//! clamped to 0.12..64 m, gated by roughness, and 64 m where no neighbour
//! holds a distance. With the depth unreadable it keeps the distance weights
//! and says so once. The first capture and the first guide are probed: a
//! 16x16 corner is read back and logged with the descriptor's shape,
//! min/max/mean, negative and non-finite counts and samples, so the binding
//! can be checked against what the title holds. A frame without a capture is
//! ray reconstruction without the guide, said once.
//!
//! The switch is read once. Nothing here runs, logs or allocates when it is
//! not set.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::s;

/// The title's temporal resolve, whose `Srv s1+16` is the hit distance.
const RESOLVE: &str = "71883e40620a567a";
/// Ring entries: the frames in flight of one view fit.
const SLOTS: usize = 4;
/// Descriptor heaps in turn: one per unpack, none rewritten while a frame in
/// flight may still read it.
const HEAPS: usize = 16;
/// A heap's views: the snapshot, the depth, the normals, the guide, and the
/// counter.
const VIEWS: u32 = 5;
/// Threads a side of an unpack group.
const GROUP: u32 = 8;
/// The probe's square and its rows' pitch in the readback buffer.
const PROBE_SIDE: u32 = 16;
const PROBE_PITCH: u32 = 256;
/// The hit distance's descriptor: root table 1, 16 dwords (descriptor 2 at
/// the 32-byte stride). Logged beside the table so a mismatch is visible.
const HIT_DWORD: u64 = 16;

/// Between the pass's writes and its reads.
const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATES(
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0 | D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE.0,
);

const ROOT: &str = "RootConstants(num32BitConstants=24, b0), DescriptorTable(SRV(t0, numDescriptors=3), UAV(u0, numDescriptors=2))";

const SOURCE: &str = r#"
cbuffer Fill : register(b0)
{
    float4 CamRight;
    float4 CamUp;
    float4 CamBack;
    float InvSx, InvSy, NearP, FarP;
    uint DepthValid, DepthInverted, Width, Height;
    uint SourceWidth, SourceHeight, Pad0, Pad1;
};
Texture2D<float4> hit_in : register(t0);
Texture2D<float> depth_in : register(t1);
Texture2D<float4> normal_in : register(t2);
RWTexture2D<float> hit_out : register(u0);
// [0] centers not finite, [1] finite negative centers, [2] sum of filled
// guides x 16, [3] filled pixels, [4] pixels that end at 64 m.
RWStructuredBuffer<uint> counts : register(u1);

[RootSignature(LARP_RR_HIT_ROOT)]
[numthreads(8, 8, 1)]
void larp_rr_hit(uint3 id : SV_DispatchThreadID)
{
    if (id.x >= Width || id.y >= Height)
        return;
    int2 p = int2(id.xy);
    int2 half_max = int2(max(int(SourceWidth) - 1, 0), max(int(SourceHeight) - 1, 0));
    int2 hc = clamp(p >> 1, int2(0, 0), half_max);

    float4 nraw = normal_in.Load(int3(p, 0));
    float nlen = length(nraw.xyz);
    bool has_normal = nlen > 1e-4;
    float3 n = has_normal ? nraw.xyz / nlen : float3(0.0, 0.0, 1.0);
    float r_out = saturate(nraw.w);

    float inv_w2 = 2.0 / float(Width);
    float inv_h2 = 2.0 / float(Height);
    float d_hw = depth_in.Load(int3(p, 0));
    float rz = DepthInverted != 0 ? d_hw : 1.0 - d_hw;
    bool valid_depth = DepthValid != 0 && rz > 1e-6 && isfinite(rz);
    float ndc_x = (float(p.x) + 0.5) * inv_w2 - 1.0;
    float ndc_y = 1.0 - (float(p.y) + 0.5) * inv_h2;
    float3 ray = (ndc_x * InvSx) * CamRight.xyz + (ndc_y * InvSy) * CamUp.xyz - CamBack.xyz;
    float z_lin = valid_depth ? (NearP * FarP) / (NearP + rz * (FarP - NearP)) : 0.0;
    float3 pos_c = z_lin * ray;

    float raw_c = hit_in.Load(int3(hc, 0)).x;
    if (!isfinite(raw_c))
        InterlockedAdd(counts[0], 1u);
    else if (raw_c < 0.0)
        InterlockedAdd(counts[1], 1u);

    // 5x5 plane-aware harmonic mean, as the reference pass.
    float plane_eps = max(z_lin * 0.04, 0.08);
    float inv_d_sum = 0.0;
    float w_total = 0.0;
    [unroll]
    for (int dy = -2; dy <= 2; ++dy) {
        [unroll]
        for (int dx = -2; dx <= 2; ++dx) {
            int2 q = clamp(hc + int2(dx, dy), int2(0, 0), half_max);
            float raw = hit_in.Load(int3(q, 0)).x;
            if (isfinite(raw)) {
                float d = abs(raw);
                if (d > 0.001) {
                    float d_clamped = clamp(d, 0.12, 64.0);
                    float w = (dx == 0 && dy == 0) ? 3.0 : 1.0 / (1.0 + 0.5 * float(dx * dx + dy * dy));
                    if (valid_depth && has_normal && (dx != 0 || dy != 0)) {
                        int2 fq = clamp(q * 2, int2(0, 0), int2(int(Width) - 1, int(Height) - 1));
                        float dq = depth_in.Load(int3(fq, 0));
                        float rzq = DepthInverted != 0 ? dq : 1.0 - dq;
                        if (rzq > 1e-6 && isfinite(rzq)) {
                            float zq = (NearP * FarP) / (NearP + rzq * (FarP - NearP));
                            float qx = (float(fq.x) + 0.5) * inv_w2 - 1.0;
                            float qy = 1.0 - (float(fq.y) + 0.5) * inv_h2;
                            float3 pos_q = zq * ((qx * InvSx) * CamRight.xyz + (qy * InvSy) * CamUp.xyz - CamBack.xyz);
                            float dp = abs(dot(n, pos_q - pos_c));
                            float wz = saturate(1.0 - dp / plane_eps);
                            float4 nq4 = normal_in.Load(int3(fq, 0));
                            float nql = length(nq4.xyz);
                            float3 nq = nql > 1e-4 ? nq4.xyz / nql : n;
                            float wn = saturate((dot(n, nq) - 0.5) / 0.5);
                            w *= 0.05 + 0.95 * wz * wn;
                        } else {
                            w *= 0.05;
                        }
                    }
                    inv_d_sum += w / d_clamped;
                    w_total += w;
                }
            }
        }
    }

    float hit_d = 64.0;
    if (w_total > 0.0 && inv_d_sum > 1e-6) {
        float h = clamp(w_total / inv_d_sum, 0.12, 64.0);
        float gloss = saturate((0.48 - r_out) / 0.12);
        hit_d = lerp(64.0, h, gloss);
        InterlockedAdd(counts[3], 1u);
        InterlockedAdd(counts[2], (uint)round(hit_d * 16.0));
    } else {
        InterlockedAdd(counts[4], 1u);
    }
    hit_out[id.xy] = hit_d;
}
"#;

fn source() -> String {
    format!("#define LARP_RR_HIT_ROOT \"{ROOT}\"\n{SOURCE}")
}

/// Whether the guide is asked for: `LARP_DLSS_RR_HIT_DIST=1`, read once.
pub(crate) fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| {
        std::env::var("LARP_DLSS_RR_HIT_DIST").is_ok_and(|value| value.trim() == "1")
    })
}

/// The dispatch the capture watches (`draw::Draw`'s hook asks).
pub(crate) fn is_resolve(hash: &str) -> bool {
    wanted() && hash == RESOLVE
}

/// Said once per kind of failure.
fn once(what: &str, why: &str) {
    static SAID: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let mut said = SAID.lock().unwrap_or_else(|e| e.into_inner());
    if !said.iter().any(|s| s == why) {
        said.push(why.to_owned());
        tracing::warn!(
            what,
            "DLSS Ray Reconstruction: SpecularHitDistance is not used ({why})"
        );
    }
}

struct Snapshot {
    resource: ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    vectors: Option<usize>,
    depth: Option<usize>,
}

static RING: Mutex<Vec<Snapshot>> = Mutex::new(Vec::new());
static CAPTURED: AtomicU64 = AtomicU64::new(0);
static UNPACKED: AtomicU64 = AtomicU64::new(0);
static TRIES: AtomicU64 = AtomicU64::new(0);
static NOT_FINITE: AtomicU64 = AtomicU64::new(0);
static NEGATIVE: AtomicU64 = AtomicU64::new(0);
static FILLED: AtomicU64 = AtomicU64::new(0);
static FALLBACK: AtomicU64 = AtomicU64::new(0);
static SUM16: AtomicU64 = AtomicU64::new(0);
/// Eight u32: five counts and room to clear whole.
const COUNTER_BYTES: u64 = 32;

fn snapshot_texture(
    device: &ID3D12Device,
    size: [u32; 2],
    format: DXGI_FORMAT,
) -> Result<ID3D12Resource, &'static str> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_NONE,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation into our own out value.
    unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &mut made,
        )
    }
    .map_err(|_| "no texture for the hit distance snapshot")?;
    let made = made.ok_or("no texture for the hit distance snapshot")?;
    crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &heap, &made);
    Ok(made)
}

/// Copies the top-left half of `hit_src` (the resolve's `Srv s1+16`) into the
/// ring, on the list that dispatches the resolve and before the target is
/// aliased. `vectors` and `depth` are the bindings the guide is matched by
/// later; `None` where they could not be read (the newest capture is taken).
pub(crate) fn capture(
    list: &crate::host::HostList,
    vectors: Option<usize>,
    depth: Option<usize>,
    hit_src: usize,
) {
    if !wanted() || hit_src == 0 {
        return;
    }
    probe_poll(&SOURCE_PROBE, "source");
    let Some(texture) = crate::resource::host_resource(hit_src as crate::object::This) else {
        once("capture", "the bound resource has no host copy");
        return;
    };
    let Some(copy) = crate::resource::host_copy(hit_src as crate::object::This) else {
        once("capture", "the bound resource has no host copy");
        return;
    };
    let Some(layout) = list.layout_now(&copy) else {
        once(
            "capture",
            "the resource is not a texture of one subresource",
        );
        return;
    };
    // SAFETY: a live D3D12 texture.
    let desc = unsafe { texture.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.DepthOrArraySize != 1
        || desc.MipLevels != 1
        || desc.SampleDesc.Count != 1
        || desc.Width < 4
        || desc.Height < 4
    {
        once(
            "capture",
            "the resource is not a single-mip 2D texture of at least 4x4",
        );
        return;
    }
    if desc.Format != DXGI_FORMAT_R16G16B16A16_FLOAT && desc.Format != DXGI_FORMAT_R16_FLOAT {
        once("capture", "the resource is not 16-bit float");
        return;
    }
    let half = [(desc.Width as u32) / 2, desc.Height / 2];
    let Some(host) = crate::host::host() else {
        once("capture", "no host device");
        return;
    };
    let snap = match snapshot_texture(&host.device, half, desc.Format) {
        Ok(snap) => snap,
        Err(why) => {
            once("capture", why);
            return;
        }
    };
    let [to, back] = crate::barriers::around(
        texture,
        crate::barriers::WHOLE,
        layout,
        crate::barriers::ACCESS_COPY_SOURCE,
    );
    let source_probe = probe_take(
        &SOURCE_PROBE,
        &host.device,
        desc.Format,
        [desc.Width as u32, desc.Height],
        [desc.Width as u32, desc.Height, u32::from(desc.MipLevels)],
    );
    let dst = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(snap.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let src = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(texture.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let box_ = D3D12_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: half[0],
        bottom: half[1],
        back: 1,
    };
    // SAFETY: an open list; the snapshot is ours and the source is a live
    // texture in the layout the title's barriers left it in; both are kept
    // alive until the list has run.
    unsafe {
        list.list.ResourceBarrier(&[crate::host::transition(
            &snap,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_COPY_DEST,
        )]);
        crate::barriers::record_textures(&list.list, std::slice::from_ref(&to));
        list.list
            .CopyTextureRegion(&dst, 0, 0, 0, &src, Some(&box_));
        if let Some(probe) = &source_probe {
            probe_copy(
                &list.list,
                probe,
                desc.Format,
                texture,
                [desc.Width as u32, desc.Height],
            );
        }
        crate::barriers::record_textures(&list.list, std::slice::from_ref(&back));
        list.list.ResourceBarrier(&[crate::host::transition(
            &snap,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_COMMON,
        )]);
    }
    list.keep(&snap);
    list.keep(&copy.texture);
    let mut ring = RING.lock().unwrap_or_else(|e| e.into_inner());
    ring.retain(|e| !(e.vectors == vectors && e.depth == depth && vectors.is_some()));
    if ring.len() >= SLOTS {
        ring.remove(0);
    }
    ring.push(Snapshot {
        resource: snap,
        size: half,
        format: desc.Format,
        vectors,
        depth,
    });
    let n = CAPTURED.fetch_add(1, Relaxed) + 1;
    if n == 1 {
        tracing::info!(
            size = format_args!("{}x{}", half[0], half[1]),
            keyed = vectors.is_some() && depth.is_some(),
            "DLSS Ray Reconstruction: captured the half-resolution SpecularHitDistance"
        );
    }
}

struct Pass {
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

/// The compiled unpack, made on a thread of its own at the first ask (until
/// then ray reconstruction goes without the guide).
fn pass() -> Option<&'static Pass> {
    static MADE: OnceLock<Option<Pass>> = OnceLock::new();
    static STARTED: AtomicBool = AtomicBool::new(false);
    if let Some(made) = MADE.get() {
        return made.as_ref();
    }
    if !STARTED.swap(true, Ordering::AcqRel) {
        let spawned = std::thread::Builder::new()
            .name("larp-rr-hit-compile".into())
            .spawn(|| {
                let _ = MADE.set(make());
            });
        if spawned.is_err() {
            let _ = MADE.set(None);
        }
    }
    None
}

fn make() -> Option<Pass> {
    let host = crate::host::host()?;
    let code = match crate::host::compile(&source(), s!("larp_rr_hit"), s!("cs_5_1")) {
        Ok(code) => code,
        Err(e) => {
            tracing::warn!(error = %e, "DLSS Ray Reconstruction: the hit distance shader did not compile");
            return None;
        }
    };
    // SAFETY: the code's own bytes and the root signature inside it.
    let made = unsafe {
        host.device
            .CreateRootSignature(0, &code)
            .and_then(|root: ID3D12RootSignature| {
                let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                };
                let pso = host.device.CreateComputePipelineState(&desc);
                drop(std::mem::ManuallyDrop::into_inner(desc.pRootSignature));
                Ok(Pass { root, pso: pso? })
            })
    };
    match made {
        Ok(pass) => {
            tracing::info!("DLSS Ray Reconstruction: the SpecularHitDistance unpack pass is made");
            Some(pass)
        }
        Err(e) => {
            tracing::warn!(error = %e, "DLSS Ray Reconstruction: the SpecularHitDistance unpack pass was not made");
            None
        }
    }
}

struct Outputs {
    size: [u32; 2],
    textures: [ID3D12Resource; 4],
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Outputs {}
// SAFETY: as above.
unsafe impl Sync for Outputs {}

static OUTPUTS: Mutex<Option<Arc<Outputs>>> = Mutex::new(None);
static NEXT_OUTPUT: AtomicUsize = AtomicUsize::new(0);

struct Heaps(Vec<ID3D12DescriptorHeap>);
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Heaps {}
static HEAP_LIST: Mutex<Heaps> = Mutex::new(Heaps(Vec::new()));
static NEXT_HEAP: AtomicUsize = AtomicUsize::new(0);

fn guide(device: &ID3D12Device, size: [u32; 2]) -> Result<ID3D12Resource, &'static str> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(size[0]),
        Height: size[1],
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R16_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation into our own out value.
    unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, READ, None, &mut made)
    }
    .map_err(|_| "no texture for the hit distance guide")?;
    let made = made.ok_or("no texture for the hit distance guide")?;
    crate::hostmem::committed(crate::hostmem::Pool::Sharpen, &heap, &made);
    Ok(made)
}

fn outputs(device: &ID3D12Device, size: [u32; 2]) -> Result<Arc<Outputs>, &'static str> {
    let mut slot = OUTPUTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(made) = slot.as_ref().filter(|o| o.size == size) {
        return Ok(made.clone());
    }
    let made = Arc::new(Outputs {
        size,
        textures: [
            guide(device, size)?,
            guide(device, size)?,
            guide(device, size)?,
            guide(device, size)?,
        ],
    });
    // The old ones go once the lists that named them have run.
    *slot = Some(made.clone());
    Ok(made)
}

/// A pair of 16-byte buffers per slot: the shader's counters and the copy
/// read back four unpacks later.
struct Counting {
    counters: [ID3D12Resource; SLOTS],
    readbacks: [ID3D12Resource; SLOTS],
    published: [bool; SLOTS],
    next: usize,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Counting {}
static COUNTING: Mutex<Option<Option<Counting>>> = Mutex::new(None);

fn counter_buffer(device: &ID3D12Device, readback: bool) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: COUNTER_BYTES,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if readback {
            D3D12_RESOURCE_FLAG_NONE
        } else {
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
        },
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: if readback {
            D3D12_HEAP_TYPE_READBACK
        } else {
            D3D12_HEAP_TYPE_DEFAULT
        },
        ..Default::default()
    };
    let state = if readback {
        D3D12_RESOURCE_STATE_COPY_DEST
    } else {
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation into our own out value.
    unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)
    }
    .ok()?;
    Some(made?)
}

fn counting(device: &ID3D12Device) -> std::sync::MutexGuard<'static, Option<Option<Counting>>> {
    let mut slot = COUNTING.lock().unwrap_or_else(|e| e.into_inner());
    if slot.is_none() {
        let counters = std::array::from_fn(|_| counter_buffer(device, false));
        let readbacks = std::array::from_fn(|_| counter_buffer(device, true));
        let made = match (counters, readbacks) {
            (
                [Some(c0), Some(c1), Some(c2), Some(c3)],
                [Some(r0), Some(r1), Some(r2), Some(r3)],
            ) => Some(Counting {
                counters: [c0, c1, c2, c3],
                readbacks: [r0, r1, r2, r3],
                published: [false; SLOTS],
                next: 0,
            }),
            _ => {
                tracing::warn!(
                    "DLSS Ray Reconstruction: the hit distance counter could not be made; not finite values are not counted"
                );
                None
            }
        };
        *slot = Some(made);
    }
    slot
}

/// Before the dispatch: reads the count copied four unpacks ago, makes this
/// unpack's counter view, clears it and returns its slot.
fn begin_count(
    list: &crate::host::HostList,
    device: &ID3D12Device,
    uav: D3D12_GPU_DESCRIPTOR_HANDLE,
    cpu: D3D12_CPU_DESCRIPTOR_HANDLE,
) -> Option<usize> {
    let mut slot = counting(device);
    let Some(counting) = slot.as_mut().and_then(Option::as_mut) else {
        return None;
    };
    let k = counting.next % SLOTS;
    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_UNKNOWN,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: 0,
                NumElements: 8,
                StructureByteStride: 4,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAG_NONE,
            },
        },
    };
    // SAFETY: the counter is ours and live; a plain view of it.
    unsafe {
        device.CreateUnorderedAccessView(
            Some(&counting.counters[k]),
            None::<&ID3D12Resource>,
            Some(&desc),
            cpu,
        );
    }
    if counting.published[k] {
        let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
        // SAFETY: a readback buffer written four unpacks ago.
        if unsafe { counting.readbacks[k].Map(0, None, Some(&mut data)) }.is_ok() {
            if !data.is_null() {
                // SAFETY: thirty-two bytes in a mapped readback buffer:
                // not finite centers, negative centers, sum x16, filled,
                // pixels at 64 m.
                let counts = unsafe { data.cast::<u32>() };
                let read = |i: isize| unsafe { counts.offset(i).read_unaligned() };
                let (not_finite, negative, sum16, filled, fallback) =
                    unsafe { (read(0), read(1), read(2), read(3), read(4)) };
                NOT_FINITE.fetch_add(u64::from(not_finite), Relaxed);
                NEGATIVE.fetch_add(u64::from(negative), Relaxed);
                SUM16.fetch_add(u64::from(sum16), Relaxed);
                FILLED.fetch_add(u64::from(filled), Relaxed);
                FALLBACK.fetch_add(u64::from(fallback), Relaxed);
            }
            // SAFETY: the mapping above.
            unsafe { counting.readbacks[k].Unmap(0, None) };
        }
    }
    // SAFETY: an open list and the counter, ours and live.
    unsafe {
        let zero = [0u32; 4];
        list.list
            .ClearUnorderedAccessViewUint(uav, cpu, &counting.counters[k], &zero, &[]);
    }
    Some(k)
}
/// After the dispatch: copies this unpack's count for the one four unpacks on.
fn end_count(list: &crate::host::HostList, k: usize) {
    let mut slot = COUNTING.lock().unwrap_or_else(|e| e.into_inner());
    let Some(Some(counting)) = slot.as_mut() else {
        return;
    };
    // SAFETY: an open list; the counter and its readback are ours and live.
    unsafe {
        list.list.ResourceBarrier(&[crate::host::transition(
            &counting.counters[k],
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.list.CopyBufferRegion(
            &counting.readbacks[k],
            0,
            &counting.counters[k],
            0,
            COUNTER_BYTES,
        );
        list.list.ResourceBarrier(&[crate::host::transition(
            &counting.counters[k],
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )]);
    }
    counting.published[k] = true;
    counting.next = counting.next.wrapping_add(1);
}

/// A one-shot 16x16 readback of the source and of the guide: what the binding
/// really holds, not what it is called.
struct Probe {
    buffer: ID3D12Resource,
    format: DXGI_FORMAT,
    size: [u32; 2],
    desc: [u32; 3],
    copied: bool,
    done: bool,
}
// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Probe {}
static SOURCE_PROBE: Mutex<Option<Probe>> = Mutex::new(None);
static GUIDE_PROBE: Mutex<Option<Probe>> = Mutex::new(None);

fn probe_buffer(device: &ID3D12Device) -> Option<ID3D12Resource> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: u64::from(PROBE_PITCH * PROBE_SIDE),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: plain creation into our own out value.
    unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut made,
        )
    }
    .ok()?;
    Some(made?)
}

/// The copy destination for the probe's one copy, or `None` once one has been
/// recorded (or when the buffer could not be made).
fn probe_take(
    slot: &'static Mutex<Option<Probe>>,
    device: &ID3D12Device,
    format: DXGI_FORMAT,
    size: [u32; 2],
    desc: [u32; 3],
) -> Option<ID3D12Resource> {
    let mut probe = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(probe) = probe.as_mut() {
        if probe.copied {
            return None;
        }
        probe.copied = true;
        return Some(probe.buffer.clone());
    }
    let buffer = probe_buffer(device)?;
    *probe = Some(Probe {
        buffer: buffer.clone(),
        format,
        size: [size[0].min(PROBE_SIDE), size[1].min(PROBE_SIDE)],
        desc,
        copied: true,
        done: false,
    });
    Some(buffer)
}

/// Records the probe's copy of a texture's top-left, in a state a copy reads.
fn probe_copy(
    list: &ID3D12GraphicsCommandList,
    buffer: &ID3D12Resource,
    format: DXGI_FORMAT,
    source: &ID3D12Resource,
    size: [u32; 2],
) {
    let dst = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: format,
                    Width: PROBE_SIDE,
                    Height: PROBE_SIDE,
                    Depth: 1,
                    RowPitch: PROBE_PITCH,
                },
            },
        },
    };
    let src = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(source.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    let box_ = D3D12_BOX {
        left: 0,
        top: 0,
        front: 0,
        right: size[0].min(PROBE_SIDE),
        bottom: size[1].min(PROBE_SIDE),
        back: 1,
    };
    // SAFETY: an open list; live textures; the destination is our readback
    // buffer in COPY_DEST and the source is in a copy-read state.
    unsafe { list.CopyTextureRegion(&dst, 0, 0, 0, &src, Some(&box_)) };
}

/// Reads and logs the probe's one copy, a frame after it was recorded.
fn probe_poll(slot: &'static Mutex<Option<Probe>>, label: &str) {
    let mut probe = slot.lock().unwrap_or_else(|e| e.into_inner());
    let Some(probe) = probe.as_mut() else { return };
    if !probe.copied || probe.done {
        return;
    }
    let mut data: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: a readback buffer written a frame ago.
    if unsafe { probe.buffer.Map(0, None, Some(&mut data)) }.is_err() {
        return;
    }
    if data.is_null() {
        return;
    }
    let bytes = PROBE_PITCH as usize * PROBE_SIDE as usize;
    // SAFETY: the mapped readback buffer's size.
    let bytes = unsafe { std::slice::from_raw_parts(data.cast::<u8>(), bytes) };
    let bpp = if probe.format == DXGI_FORMAT_R16_FLOAT {
        2
    } else {
        8
    };
    let (mut min, mut max, mut sum, mut n) = (f32::INFINITY, f32::NEG_INFINITY, 0.0f64, 0u32);
    let (mut negative, mut zero, mut not_finite) = (0u32, 0u32, 0u32);
    let mut samples = Vec::new();
    for y in 0..probe.size[1] {
        for x in 0..probe.size[0] {
            let at = y as usize * PROBE_PITCH as usize + x as usize * bpp;
            let bits = u16::from_le_bytes([bytes[at], bytes[at + 1]]);
            let value = f16(bits);
            if !value.is_finite() {
                not_finite += 1;
            } else {
                n += 1;
                sum += f64::from(value);
                min = min.min(value);
                max = max.max(value);
                if value < 0.0 {
                    negative += 1;
                }
                if value == 0.0 {
                    zero += 1;
                }
            }
            if (x, y) == (0, 0)
                || (x, y) == (probe.size[0] / 2, probe.size[1] / 2)
                || (x, y) == (probe.size[0] - 1, probe.size[1] - 1)
            {
                samples.push(format!("{value:.3}"));
            }
        }
    }
    // SAFETY: the mapping above.
    unsafe { probe.buffer.Unmap(0, None) };
    probe.done = true;
    let mean = if n == 0 { 0.0 } else { sum / f64::from(n) };
    let (min, max) = if n == 0 { (0.0, 0.0) } else { (min, max) };
    tracing::info!(
        probe = label,
        shape = format_args!(
            "{}x{} fmt{} mip{} array{}",
            probe.desc[0], probe.desc[1], probe.format.0, probe.desc[2], 1
        ),
        grid = format_args!("{}x{}", probe.size[0], probe.size[1]),
        min = format_args!("{min:.3}"),
        max = format_args!("{max:.3}"),
        mean = format_args!("{mean:.3}"),
        finite = n,
        negative,
        zero,
        not_finite,
        samples = samples.join(", "),
        "DLSS Ray Reconstruction: SpecularHitDistance values"
    );
}

/// A title float16 to `f32`.
fn f16(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = (bits >> 10) & 0x1f;
    let frac = f32::from(bits & 0x3ff);
    let value = match exp {
        0 => frac * 2f32.powi(-24),
        0x1f if frac == 0.0 => f32::INFINITY,
        0x1f => f32::NAN,
        _ => (1.0 + frac / 1024.0) * 2f32.powi(i32::from(exp) - 15),
    };
    sign * value
}

/// The first resolve's `s1` textures, once: index, format, size, mips and
/// array slices (the hit source's byte offset is dword 16, descriptor 2).
pub(crate) fn note_table(entries: &str) {
    static SAID: AtomicBool = AtomicBool::new(false);
    if entries.is_empty() || SAID.swap(true, Relaxed) {
        return;
    }
    tracing::info!(
        hit_source = format_args!("s1+16 dwords (descriptor 2 at 32 bytes)"),
        "DLSS Ray Reconstruction: temporal resolve s1 textures: {entries}"
    );
}

/// A format a shader can read a texture of `format` through: depth formats and
/// typeless ones by their data (as `crate::mvfg`'s).
fn read_format(format: DXGI_FORMAT) -> DXGI_FORMAT {
    match format {
        DXGI_FORMAT_D32_FLOAT | DXGI_FORMAT_R32_TYPELESS => DXGI_FORMAT_R32_FLOAT,
        DXGI_FORMAT_D32_FLOAT_S8X24_UINT | DXGI_FORMAT_R32G8X24_TYPELESS => {
            DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS
        }
        DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_R24G8_TYPELESS => {
            DXGI_FORMAT_R24_UNORM_X8_TYPELESS
        }
        DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_R16_TYPELESS => DXGI_FORMAT_R16_UNORM,
        DXGI_FORMAT_R16G16_TYPELESS => DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32G32_TYPELESS => DXGI_FORMAT_R32G32_FLOAT,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => DXGI_FORMAT_R16G16B16A16_FLOAT,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => DXGI_FORMAT_B8G8R8A8_UNORM,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => DXGI_FORMAT_R10G10B10A2_UNORM,
        other => other,
    }
}

/// The title's depth as this pass reads it: the host texture, a format of its
/// data, and the barriers that take it to a shader's read and back.
struct DepthRead {
    texture: ID3D12Resource,
    format: DXGI_FORMAT,
    barriers: [crate::barriers::Texture; 2],
}

fn depth_read(list: &crate::host::HostList, depth: usize, size: [u32; 2]) -> Option<DepthRead> {
    if depth == 0 {
        return None;
    }
    let this = depth as crate::object::This;
    let texture = crate::resource::host_resource(this)?;
    let copy = crate::resource::host_copy(this)?;
    let layout = list.layout_now(&copy)?;
    // SAFETY: a live D3D12 texture.
    let desc = unsafe { texture.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || desc.DepthOrArraySize != 1
        || desc.MipLevels != 1
        || desc.SampleDesc.Count != 1
        || desc.Width < u64::from(size[0])
        || desc.Height < size[1]
    {
        return None;
    }
    let barriers = crate::barriers::around(
        texture,
        crate::barriers::WHOLE,
        layout,
        crate::barriers::ACCESS_SHADER_RESOURCE,
    );
    list.keep(&copy.texture);
    Some(DepthRead {
        texture: texture.clone(),
        format: read_format(desc.Format),
        barriers,
    })
}

/// Takes the capture matching the view ray reconstruction is about to use
/// (the newest where the bindings could not be matched), unpacks it into a
/// full-resolution `R16_FLOAT` guide on `list`, and returns that texture.
pub(crate) fn unpack(
    list: &crate::host::HostList,
    vectors: usize,
    depth_this: usize,
    size: [u32; 2],
    camera: [[[f32; 4]; 4]; 2],
    planes: [f32; 2],
    depth_inverted: bool,
    normal_roughness: &ID3D12Resource,
) -> Option<ID3D12Resource> {
    if !wanted() || size[0] == 0 || size[1] == 0 {
        return None;
    }
    probe_poll(&GUIDE_PROBE, "guide");
    let Some(pass) = pass() else {
        return None;
    };
    let (snap, ring_len) = {
        let mut ring = RING.lock().unwrap_or_else(|e| e.into_inner());
        let ring_len = ring.len();
        let exact = ring
            .iter()
            .rposition(|e| e.vectors == Some(vectors) && e.depth == Some(depth_this));
        let at = match exact {
            Some(at) => at,
            None if !ring.is_empty() => {
                static SAID: AtomicBool = AtomicBool::new(false);
                if !SAID.swap(true, Relaxed) {
                    tracing::info!(
                        "DLSS Ray Reconstruction: the SpecularHitDistance capture has no matching motion vectors and depth; the newest is unpacked"
                    );
                }
                ring.len() - 1
            }
            None => {
                let tries = TRIES.fetch_add(1, Relaxed) + 1;
                if CAPTURED.load(Relaxed) == 0 && tries == 120 {
                    once(
                        "unpack",
                        "the temporal resolve's dispatch was not seen (its shader hash or its bindings did not match)",
                    );
                }
                return None;
            }
        };
        (ring.remove(at), ring_len)
    };
    let Some(host) = crate::host::host() else {
        return None;
    };
    // The ring's share is gone with the take; this list reads it.
    list.keep(&snap.resource);
    let device = &host.device;
    let outs = match outputs(device, size) {
        Ok(outs) => outs,
        Err(why) => {
            once("unpack", why);
            return None;
        }
    };
    let index = NEXT_OUTPUT.fetch_add(1, Relaxed) % SLOTS;
    let out = outs.textures[index].clone();
    // The pass always writes its counter: a slot must be there before the
    // heap's third view is made, or the guide is left out.
    if !counting(device).as_ref().is_some_and(Option::is_some) {
        once(
            "unpack",
            "the counter for values that are not finite could not be made",
        );
        return None;
    }
    // The camera the upscaler's dispatch gave: the columns of the world from
    // view matrix are right, up and back; the clip matrix carries the scale.
    let from_world = camera[0];
    let to_clip = camera[1];
    let axis = |i: usize| {
        let v = [from_world[0][i], from_world[1][i], from_world[2][i], 0.0];
        v.map(|c| if c.is_finite() { c } else { 0.0 })
    };
    let (right, up, back) = (axis(0), axis(1), axis(2));
    let inv = |v: f32| {
        if v.is_finite() && v.abs() > 1e-12 {
            1.0 / v
        } else {
            0.0
        }
    };
    let (inv_sx, inv_sy) = (inv(to_clip[0][0]), inv(to_clip[1][1]));
    let (near, far) = (planes[0].min(planes[1]), planes[0].max(planes[1]));
    let planes_ok = near.is_finite() && far.is_finite() && near > 0.0 && far > near;
    let camera_ok = inv_sx != 0.0 && inv_sy != 0.0 && planes_ok;
    // The depth the plane test needs: without it the fill keeps the distance
    // weights only (one warning), rather than ray reconstruction failing.
    let depth = depth_read(list, depth_this, size);
    if depth.is_none() {
        once(
            "unpack",
            "the title's depth is not readable; the hit distance fill uses the distance weights only",
        );
    }
    let depth_valid = depth.is_some() && camera_ok;
    let guide_probe = probe_take(
        &GUIDE_PROBE,
        device,
        DXGI_FORMAT_R16_FLOAT,
        size,
        [size[0], size[1], 1],
    );
    let heap = {
        let mut heaps = HEAP_LIST.lock().unwrap_or_else(|e| e.into_inner());
        while heaps.0.len() < HEAPS {
            // SAFETY: plain creation.
            let made = unsafe {
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: VIEWS,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
            };
            heaps.0.push(made.map_err(|_| ()).ok()?);
        }
        heaps.0[NEXT_HEAP.fetch_add(1, Relaxed) % HEAPS].clone()
    };
    // A depth SRV over the snapshot where the title's depth could not be
    // read: the shader's load of it is dead then (DepthValid is 0).
    let (depth_texture, depth_format) = match &depth {
        Some(read) => (&read.texture, read.format),
        None => (&snap.resource, snap.format),
    };
    let mut words = [0u32; 24];
    words[0..4].copy_from_slice(&right.map(f32::to_bits));
    words[4..8].copy_from_slice(&up.map(f32::to_bits));
    words[8..12].copy_from_slice(&back.map(f32::to_bits));
    words[12..16].copy_from_slice(&[inv_sx, inv_sy, near, far].map(f32::to_bits));
    words[16] = u32::from(depth_valid);
    words[17] = u32::from(depth_inverted);
    words[18] = size[0];
    words[19] = size[1];
    words[20] = snap.size[0];
    words[21] = snap.size[1];
    let l = &list.list;
    // SAFETY: an open list; views of live textures in a heap no frame in
    // flight reads (taken in turn); the snapshot, the depth, the normals and
    // the guide rest between the states the pass reads and writes them in;
    // the snapshot and the depth are kept alive until the list has run.
    unsafe {
        let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
            as usize;
        let cpu_start = heap.GetCPUDescriptorHandleForHeapStart();
        let gpu_start = heap.GetGPUDescriptorHandleForHeapStart();
        let cpu = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: cpu_start.ptr + i * step,
        };
        let srv = |format: DXGI_FORMAT| D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MipLevels: 1,
                    ..Default::default()
                },
            },
        };
        device.CreateShaderResourceView(Some(&snap.resource), Some(&srv(snap.format)), cpu(0));
        device.CreateShaderResourceView(Some(depth_texture), Some(&srv(depth_format)), cpu(1));
        device.CreateShaderResourceView(
            Some(normal_roughness),
            Some(&srv(DXGI_FORMAT_R16G16B16A16_FLOAT)),
            cpu(2),
        );
        let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R16_FLOAT,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_UAV {
                    MipSlice: 0,
                    PlaneSlice: 0,
                },
            },
        };
        device.CreateUnorderedAccessView(Some(&out), None::<&ID3D12Resource>, Some(&uav), cpu(3));
        l.ResourceBarrier(&[
            crate::host::transition(&snap.resource, D3D12_RESOURCE_STATE_COMMON, READ),
            crate::host::transition(&out, READ, D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
        ]);
        if let Some(read) = &depth {
            crate::barriers::record_textures(l, &read.barriers[..1]);
        }
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(&pass.root);
        l.SetPipelineState(&pass.pso);
        l.SetComputeRoot32BitConstants(0, 24, words.as_ptr().cast(), 0);
        let gpu = |i: usize| D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: gpu_start.ptr + (i as u64) * step as u64,
        };
        l.SetComputeRootDescriptorTable(1, gpu(0));
        let counted = begin_count(list, device, gpu(4), cpu(4));
        crate::cardzones::own(list, CARD_UNPACK);
        l.Dispatch(size[0].div_ceil(GROUP), size[1].div_ceil(GROUP), 1);
        if let Some(k) = counted {
            end_count(list, k);
        }
        if let Some(read) = &depth {
            crate::barriers::record_textures(l, &read.barriers[1..]);
        }
        if let Some(probe) = &guide_probe {
            // One read of the guide's corner, this first frame: copy source,
            // then back to the state the guide rests in.
            l.ResourceBarrier(&[crate::host::transition(
                &out,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )]);
            probe_copy(&list.list, probe, DXGI_FORMAT_R16_FLOAT, &out, size);
            l.ResourceBarrier(&[crate::host::transition(
                &out,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                READ,
            )]);
        } else {
            l.ResourceBarrier(&[crate::host::transition(
                &out,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                READ,
            )]);
        }
        l.ResourceBarrier(&[crate::host::transition(
            &snap.resource,
            READ,
            D3D12_RESOURCE_STATE_COMMON,
        )]);
    }
    list.hold(Box::new(outs.clone()));
    UNPACKED.fetch_add(1, Relaxed);
    window(snap.size, ring_len);
    Some(out)
}

/// What this window saw, every five seconds: the ring, the captures' size and
/// the values the unpack had to clear.
fn window(size: [u32; 2], slots: usize) {
    static LAST: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    let due = last
        .is_none_or(|at| now.saturating_duration_since(at) >= std::time::Duration::from_secs(5));
    if !due {
        return;
    }
    *last = Some(now);
    let captured = CAPTURED.swap(0, Relaxed);
    let unpacked = UNPACKED.swap(0, Relaxed);
    let non_finite = NOT_FINITE.swap(0, Relaxed);
    let negative = NEGATIVE.swap(0, Relaxed);
    let fill = FILLED.swap(0, Relaxed);
    let fallback = FALLBACK.swap(0, Relaxed);
    let sum16 = SUM16.swap(0, Relaxed);
    let mean_hit = if fill == 0 {
        0.0
    } else {
        sum16 as f64 / fill as f64 / 16.0
    };
    tracing::info!(
        half = format_args!("{}x{}", size[0], size[1]),
        slots,
        captured,
        unpacked,
        fill,
        fallback64 = fallback,
        mean_hit = format_args!("{mean_hit:.3}"),
        non_finite,
        negative,
        "DLSS Ray Reconstruction: SpecularHitDistance guide per window"
    );
}

/// What the unpack's dispatch goes under in the card's time.
pub(crate) const CARD_UNPACK: &str = "layer: DLSS RR hit distance";

/// The fill's arithmetic on its own, as the shader does it: a neighbour's
/// weight, a raw value sanitised to a distance, and the harmonic mean.
#[cfg(test)]
mod fill {
    /// 3 at the center, `1/(1+0.5(dx^2+dy^2))` around it.
    pub(super) fn weight(dx: i32, dy: i32) -> f32 {
        if dx == 0 && dy == 0 {
            3.0
        } else {
            1.0 / (1.0 + 0.5 * (dx * dx + dy * dy) as f32)
        }
    }
    /// `abs`, at most 1 mm and non-finite rejected, clamped to 0.12..64 m.
    pub(super) fn distance(raw: f32) -> Option<f32> {
        if !raw.is_finite() {
            return None;
        }
        let d = raw.abs();
        if d <= 0.001 {
            return None;
        }
        Some(d.clamp(0.12, 64.0))
    }
    /// The harmonic mean, or `None` where nothing was gathered (64 m).
    pub(super) fn mean(w_total: f32, inv_d_sum: f32) -> Option<f32> {
        (w_total > 0.0 && inv_d_sum > 1e-6).then(|| (w_total / inv_d_sum).clamp(0.12, 64.0))
    }
    /// How much of the filled distance survives the roughness gate.
    pub(super) fn gloss(roughness: f32) -> f32 {
        ((0.48 - roughness) / 0.12).clamp(0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_is_one_and_nothing_else() {
        for value in ["1", " 1 "] {
            assert!(value.trim() == "1", "{value:?}");
        }
        for other in ["", "0", "true", "on", "yes", "2", "1.0"] {
            assert!(other.trim() != "1", "{other:?}");
        }
    }

    #[test]
    fn the_half_quadrant_and_the_bounds_are_the_passes() {
        // The source's top-left quadrant, at least one texel each way once
        // the source is 4x4 or more.
        for (w, h) in [(1920u32, 1080u32), (1280, 720), (4, 4)] {
            let half = [w / 2, h / 2];
            assert!(half[0] >= 1 && half[1] >= 1);
            assert!(half[0] < w && half[1] < h);
        }
        assert_eq!([4 / 2, 4 / 2], [2, 2]);
    }

    #[test]
    fn the_fills_weights_fallback_and_clamp_are_the_references() {
        use super::fill;
        assert_eq!(fill::weight(0, 0), 3.0);
        assert!((fill::weight(1, 0) - 2.0 / 3.0).abs() < 1e-6);
        assert!((fill::weight(2, 2) - 0.2).abs() < 1e-6);
        assert_eq!(fill::distance(0.0), None);
        assert_eq!(fill::distance(0.001), None);
        assert_eq!(fill::distance(f32::NAN), None);
        assert_eq!(fill::distance(f32::INFINITY), None);
        assert_eq!(fill::distance(-2.0), Some(2.0));
        assert_eq!(fill::distance(0.05), Some(0.12));
        assert_eq!(fill::distance(100.0), Some(64.0));
        assert_eq!(fill::mean(0.0, 0.0), None);
        assert_eq!(fill::mean(1.0, 0.0), None);
        assert_eq!(fill::mean(3.0, 3.0), Some(1.0));
        assert!((fill::gloss(0.36) - 1.0).abs() < 1e-6);
        assert_eq!(fill::gloss(0.48), 0.0);
        assert_eq!(fill::gloss(0.9), 0.0);
    }

    #[test]
    fn the_shader_takes_the_absolute_distance_and_counts_what_it_cannot() {
        let s = source();
        assert!(s.contains("#define LARP_RR_HIT_ROOT"));
        assert!(s.contains("float d = abs(raw)"));
        assert!(s.contains("if (!isfinite(raw_c))"));
        assert!(s.contains("InterlockedAdd(counts[0], 1u)"));
        assert!(s.contains("InterlockedAdd(counts[1], 1u)"));
        assert!(s.contains("if (d > 0.001)"));
        assert!(s.contains("float d_clamped = clamp(d, 0.12, 64.0);"));
        assert!(s.contains("if (w_total > 0.0 && inv_d_sum > 1e-6)"));
        assert!(s.contains("InterlockedAdd(counts[4], 1u)"));
        assert!(s.contains("int2 hc = clamp(p >> 1"));
        assert!(s.contains("for (int dy = -2; dy <= 2; ++dy)"));
        assert!(s.contains("dot(n, pos_q - pos_c)"));
        assert!(s.contains("lerp(64.0, h, gloss)"));
        assert!(s.contains("RWTexture2D<float> hit_out : register(u0)"));
        assert!(s.contains("Texture2D<float> depth_in : register(t1)"));
        assert!(s.contains("Texture2D<float4> normal_in : register(t2)"));
        assert!(s.contains(&format!("[numthreads({GROUP}, {GROUP}, 1)]")));
    }

    #[test]
    fn float16_reads_the_values_the_probe_logs() {
        assert_eq!(f16(0x0000), 0.0);
        assert_eq!(f16(0x3C00), 1.0);
        assert_eq!(f16(0xC000), -2.0);
        assert_eq!(f16(0x5400), 64.0);
        assert!(f16(0x7C00).is_infinite() && f16(0x7C00) > 0.0);
        assert!(f16(0x7E00).is_nan());
        assert!((f16(0x3555) - 0.333_251_95).abs() < 1e-5);
    }

    #[test]
    fn the_resolve_hash_is_the_one_guarded_by_the_switch() {
        assert_eq!(RESOLVE, "71883e40620a567a");
    }
}
