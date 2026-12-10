//! DLSS Ray Reconstruction's capability probe: `LARP_DLSS_RR_PROBE=1`
//! (off unless asked for).
//!
//! The probe runs once, from [`crate::dlss::prepare`], after NGX is ready
//! and before the title starts. It asks NGX whether Ray Reconstruction is
//! available, makes a feature from synthetic guides (fixed values, no
//! G-buffer and no title resources), evaluates it once, waits for the card,
//! reads the output back, and releases everything. Every NGX result code is
//! logged as it came. A failure is an answer, not a fault: the layer's
//! super resolution path does not use any of this.
//!
//! The parameters follow NVIDIA's DLSSD headers (feature 13, the
//! `SuperSamplingDenoising.*` capability keys, `DLSS.Input.DiffuseAlbedo`,
//! `DLSS.Input.SpecularAlbedo`, `GBuffer.Normals` with
//! `DLSS.Roughness.Mode` packed, `RayReconstruction.Hint.Render.Preset.*`)
//! and the guide semantics Kemerd/Broadside-RT's `docs/dlss.md` describes
//! for its Streamline wrapper. No Streamline and no third-party code is
//! used here.

use std::ffi::{CStr, c_void};
use std::time::Instant;

use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16G16_FLOAT,
    DXGI_FORMAT_R32_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

use crate::dlss::{self, Map, Ngx, init_result_text, result_text, succeeded};

/// `NVSDK_NGX_Feature_RayReconstruction`: 13 in NGX's own enumeration (the
/// 1001 of Streamline's `FEATURE_DLSS_RR` is a Streamline identifier, not
/// an NGX one).
const FEATURE_RAY_RECONSTRUCTION: i32 = 13;

/// `NVSDK_NGX_DLSS_Roughness_Mode_Packed`: normals in RGB, roughness in A,
/// one `R16G16B16A16_FLOAT` texture.
const ROUGHNESS_MODE_PACKED: i32 = 1;

/// `NVSDK_NGX_DLSS_Denoise_Mode_DLUnified`: required, as 310.9.16 says
/// ("DenoiseModeOff is incompatible with SuperSamplingDenoising features").
const DENOISE_MODE_DL_UNIFIED: i32 = 1;

/// `NVSDK_NGX_DLSS_Hint_Render_Preset_F`: NGX 310.9.16's default RR model,
/// and the one the probe asks for.
const RR_PRESET_F: u32 = 6;

/// `DLSS.Feature.Create.Flags` bit 0 (`NVSDK_NGX_DLSS_Feature_Flags_IsHDR`).
const FLAG_IS_HDR: i32 = 1 << 0;

/// The probes's render and output side, the same for both (DLAA): small
/// enough to be cheap, large enough for NGX to hold a network.
const PROBE_SIDE: u32 = 256;

/// The guide textures' formats, cleared values, and the NGX parameter each
/// is passed under at evaluation.
struct Guide {
    /// The NGX parameter name, or empty for the output (not a guide).
    parameter: &'static CStr,
    label: &'static str,
    format: DXGI_FORMAT,
    clear: [f32; 4],
}

/// Colour (HDR), depth, motion vectors, diffuse albedo, specular albedo,
/// normals+roughness, exposure. Broadside-RT's guide set, with the packed
/// normals texture it uses by default.
const GUIDES: [Guide; 7] = [
    Guide {
        parameter: c"Color",
        label: "colour",
        format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        clear: [0.5, 0.5, 0.5, 1.0],
    },
    Guide {
        parameter: c"Depth",
        label: "depth",
        format: DXGI_FORMAT_R32_FLOAT,
        clear: [0.5, 0.0, 0.0, 0.0],
    },
    Guide {
        parameter: c"MotionVectors",
        label: "motion vectors",
        format: DXGI_FORMAT_R16G16_FLOAT,
        clear: [0.0, 0.0, 0.0, 0.0],
    },
    Guide {
        parameter: c"DLSS.Input.DiffuseAlbedo",
        label: "diffuse albedo",
        format: DXGI_FORMAT_R11G11B10_FLOAT,
        clear: [0.5, 0.5, 0.5, 1.0],
    },
    Guide {
        parameter: c"DLSS.Input.SpecularAlbedo",
        label: "specular albedo",
        format: DXGI_FORMAT_R11G11B10_FLOAT,
        clear: [0.5, 0.5, 0.5, 1.0],
    },
    Guide {
        parameter: c"GBuffer.Normals",
        label: "normals+roughness",
        format: DXGI_FORMAT_R16G16B16A16_FLOAT,
        // World-space normal (0, 0, 1) and roughness 0.5 in A.
        clear: [0.0, 0.0, 1.0, 0.5],
    },
    Guide {
        parameter: c"ExposureTexture",
        label: "exposure",
        format: DXGI_FORMAT_R32_FLOAT,
        clear: [1.0, 0.0, 0.0, 0.0],
    },
];

/// Ray Reconstruction's five quality modes, in the order NGX ranks their
/// render sizes (`NVSDK_NGX_PerfQuality_Value_*`). Ratios are the render
/// side over the output side.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RrMode {
    pub(crate) quality: i32,
    pub(crate) name: &'static str,
    pub(crate) ratio: f64,
}

pub(crate) const RR_MODES: [RrMode; 5] = [
    RrMode {
        quality: 3,
        name: "ultra performance",
        ratio: 1.0 / 3.0,
    },
    RrMode {
        quality: 0,
        name: "performance",
        ratio: 0.5,
    },
    RrMode {
        quality: 1,
        name: "balanced",
        ratio: 0.579,
    },
    RrMode {
        quality: 2,
        name: "quality",
        ratio: 2.0 / 3.0,
    },
    RrMode {
        quality: 5,
        name: "DLAA",
        ratio: 1.0,
    },
];

impl RrMode {
    /// The render size NGX's optimal settings would choose for `output`.
    fn optimal(self, output: [u32; 2]) -> [u32; 2] {
        let side = |v: u32| ((f64::from(v) * self.ratio).floor() as u32).max(1);
        [side(output[0]), side(output[1])]
    }

    /// The NGX preset hint parameter for this mode.
    fn preset_hint(self) -> &'static CStr {
        match self.quality {
            5 => c"RayReconstruction.Hint.Render.Preset.DLAA",
            2 => c"RayReconstruction.Hint.Render.Preset.Quality",
            1 => c"RayReconstruction.Hint.Render.Preset.Balanced",
            0 => c"RayReconstruction.Hint.Render.Preset.Performance",
            _ => c"RayReconstruction.Hint.Render.Preset.UltraPerformance",
        }
    }
}

/// The smallest render size any RR mode makes for `output` that still holds
/// `render` in both sides: Broadside-RT's rule ("the smallest optimal size
/// that holds the title's render size"). None where even DLAA does not.
pub(crate) fn mode_for(render: [u32; 2], output: [u32; 2]) -> Option<RrMode> {
    RR_MODES
        .into_iter()
        .find(|mode| {
            let optimal = mode.optimal(output);
            optimal[0] >= render[0] && optimal[1] >= render[1]
        })
}

/// What a feature is made with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Creation {
    pub(crate) render: [u32; 2],
    pub(crate) output: [u32; 2],
    pub(crate) quality: i32,
    pub(crate) preset: u32,
}

impl Creation {
    fn for_mode(render: [u32; 2], output: [u32; 2], mode: RrMode) -> Self {
        Self {
            render,
            output,
            quality: mode.quality,
            preset: RR_PRESET_F,
        }
    }
}

/// Whether the probe is asked for: `LARP_DLSS_RR_PROBE=1` (`on`, `true`,
/// `yes`), off when unset or anything else.
pub(crate) fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| enabled_for(std::env::var("LARP_DLSS_RR_PROBE").ok().as_deref()))
}

fn enabled_for(value: Option<&str>) -> bool {
    value.is_some_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "on" | "true" | "yes"
        )
    })
}

/// NGX's own answers about the feature, as the capability map gave them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Caps {
    pub(crate) available: Option<i32>,
    pub(crate) feature_init: Option<i32>,
    pub(crate) needs_driver: Option<i32>,
    pub(crate) min_driver_major: Option<i32>,
    pub(crate) min_driver_minor: Option<i32>,
}

impl Caps {
    /// Reads the `SuperSamplingDenoising.*` keys of a capability map.
    pub(crate) fn read(map: &Map) -> Self {
        Self {
            available: map.get_i32(c"SuperSamplingDenoising.Available"),
            feature_init: map.get_i32(c"SuperSamplingDenoising.FeatureInitResult"),
            needs_driver: map.get_i32(c"SuperSamplingDenoising.NeedsUpdatedDriver"),
            min_driver_major: map.get_i32(c"SuperSamplingDenoising.MinDriverVersionMajor"),
            min_driver_minor: map.get_i32(c"SuperSamplingDenoising.MinDriverVersionMinor"),
        }
    }

    fn text(&self) -> String {
        format!(
            "SuperSamplingDenoising.Available {:?}, FeatureInitResult {}, NeedsUpdatedDriver {:?}, \
             MinDriverVersion {}.{}",
            self.available,
            init_result_text(self.feature_init),
            self.needs_driver,
            self.min_driver_major
                .map_or_else(|| "?".to_owned(), |v| v.to_string()),
            self.min_driver_minor
                .map_or_else(|| "?".to_owned(), |v| v.to_string())
        )
    }

    /// Logs the codes as they came.
    pub(crate) fn log(&self) {
        tracing::info!("DLSS-RR probe: capability: {}", self.text());
    }
}

/// What the card's readback held: half-float values, classified by their
/// bit patterns (no conversion needed to tell zero, finite and non-finite).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Stats {
    pub(crate) pixels: u32,
    /// Pixels of which any channel's magnitude bits are not zero.
    pub(crate) nonzero: u32,
    /// Channel values that are Inf or NaN.
    pub(crate) non_finite: u32,
    /// The first pixel's four channels, as they were read.
    pub(crate) first: [u16; 4],
}

fn half_nonzero(bits: u16) -> bool {
    bits & 0x7FFF != 0
}

fn half_non_finite(bits: u16) -> bool {
    bits & 0x7C00 == 0x7C00
}

/// Classifies an `R16G16B16A16_FLOAT` readback (little-endian halves).
pub(crate) fn inspect_half_rgba(bytes: &[u8], row_pitch: usize, width: u32, height: u32) -> Stats {
    let mut stats = Stats::default();
    let mut first = None;
    for y in 0..height as usize {
        let row = &bytes[y * row_pitch..];
        for x in 0..width as usize {
            let at = x * 8;
            if at + 8 > row.len() {
                continue;
            }
            let channels = std::array::from_fn::<u16, 4, _>(|c| {
                u16::from_le_bytes([row[at + c * 2], row[at + c * 2 + 1]])
            });
            first.get_or_insert(channels);
            stats.pixels += 1;
            if channels.iter().any(|&v| half_nonzero(v)) {
                stats.nonzero += 1;
            }
            stats.non_finite += channels.iter().filter(|&&v| half_non_finite(v)).count() as u32;
        }
    }
    stats.first = first.unwrap_or_default();
    stats
}

/// What the probe saw; [`crate::dlss::prepare`] appends [`Report::summary`]
/// to its line.
pub(crate) struct Report {
    pub(crate) caps: Caps,
    pub(crate) mode: RrMode,
    pub(crate) creation: Creation,
    pub(crate) created_ms: f64,
    pub(crate) evaluated_ms: f64,
    pub(crate) stats: Stats,
    pub(crate) vram_before_mib: Option<u64>,
    pub(crate) vram_after_mib: Option<u64>,
    pub(crate) release_result: u32,
}

impl Report {
    /// One line for the start's log: feature, mode, times, output health,
    /// and the memory the making added.
    pub(crate) fn summary(&self) -> String {
        let vram = match (self.vram_before_mib, self.vram_after_mib) {
            (Some(before), Some(after)) => format!(
                "video memory {before} -> {after} MB ({:+} MB)",
                i64::try_from(after).unwrap_or(i64::MAX) - i64::try_from(before).unwrap_or(0)
            ),
            _ => "video memory not read".to_owned(),
        };
        format!(
            "RR available {:?} (FeatureInitResult {}), {}x{} -> {}x{} {}, made {:.1} ms, evaluated {:.1} ms, \
             output {} pixels, {} nonzero, {} not finite, first pixel [{}], {vram}, released {}",
            self.caps.available,
            init_result_text(self.caps.feature_init),
            self.creation.render[0],
            self.creation.render[1],
            self.creation.output[0],
            self.creation.output[1],
            self.mode.name,
            self.created_ms,
            self.evaluated_ms,
            self.stats.pixels,
            self.stats.nonzero,
            self.stats.non_finite,
            first_text(self.stats.first),
            result_text(self.release_result),
        )
    }
}

/// The first pixel's channels as hex, for the log.
fn first_text(first: [u16; 4]) -> String {
    first
        .iter()
        .map(|v| format!("{v:04x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// Runs the probe: capability, synthetic guides, one evaluation, readback,
/// release. Errors carry the NGX code or the D3D12 failure as it came.
pub(crate) fn probe() -> Result<Report, String> {
    let host = crate::host::host().ok_or_else(|| "no host D3D12 device".to_owned())?;
    let ngx = dlss::ngx().ok_or_else(|| "NGX is not ready".to_owned())?;
    let caps = read_caps(ngx)?;
    caps.log();
    let mode = mode_for([PROBE_SIDE, PROBE_SIDE], [PROBE_SIDE, PROBE_SIDE])
        .ok_or_else(|| "no RR mode holds the probe's size".to_owned())?;
    let creation = Creation::for_mode([PROBE_SIDE; 2], [PROBE_SIDE; 2], mode);

    let mut params = std::ptr::null_mut();
    {
        let _held = dlss::lock();
        // SAFETY: the core's export; it writes the map's pointer.
        let result = unsafe { (ngx.allocate)(&mut params) };
        if !succeeded(result) || params.is_null() {
            return Err(format!(
                "allocating a parameter map failed: {}",
                result_text(result)
            ));
        }
    }
    let _params = ParamsGuard { ngx, params };
    let map = Map {
        params,
        layout: ngx.layout,
    };
    set_creation(&map, &creation);

    let device = &host.device;
    let mut made_guides = Vec::with_capacity(GUIDES.len());
    for guide in &GUIDES {
        made_guides.push(
            texture(
                device,
                guide.format,
                PROBE_SIDE,
                PROBE_SIDE,
                D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            )
            .map_err(|why| format!("{} guide: {why}", guide.label))?,
        );
    }
    let guides: [ID3D12Resource; GUIDES.len()] = made_guides
        .try_into()
        .map_err(|_| "wrong guide count".to_owned())?;
    let output = texture(
        device,
        DXGI_FORMAT_R16G16B16A16_FLOAT,
        PROBE_SIDE,
        PROBE_SIDE,
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    )
    .map_err(|why| format!("output: {why}"))?;

    let rtv_heap = descriptor_heap(device, GUIDES.len() as u32 + 1)?;
    let rtv_size = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) };
    let rtv = |i: u32| {
        let mut handle = unsafe { rtv_heap.GetCPUDescriptorHandleForHeapStart() };
        handle.ptr += (i * rtv_size) as usize;
        handle
    };
    for (i, guide) in guides.iter().enumerate() {
        // SAFETY: a live resource and a free slot of our own heap.
        unsafe { device.CreateRenderTargetView(Some(guide), None, rtv(i as u32)) };
    }
    // SAFETY: as above, for the output's slot.
    unsafe { device.CreateRenderTargetView(Some(&output), None, rtv(GUIDES.len() as u32)) };

    let row_pitch = ((PROBE_SIDE as usize * 8) + 255) & !255;
    let readback = buffer(device, (row_pitch * PROBE_SIDE as usize) as u64)?;

    let queue: ID3D12CommandQueue = unsafe {
        device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
            .map_err(|e| format!("CreateCommandQueue: {e}"))?
    };
    let allocator: ID3D12CommandAllocator = unsafe {
        device
            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
            .map_err(|e| format!("CreateCommandAllocator: {e}"))?
    };
    let list: ID3D12GraphicsCommandList = unsafe {
        device
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
            .map_err(|e| format!("CreateCommandList: {e}"))?
    };
    let fence: ID3D12Fence = unsafe {
        device
            .CreateFence(0, D3D12_FENCE_FLAG_NONE)
            .map_err(|e| format!("CreateFence: {e}"))?
    };

    // Clear each guide and the output, then put them in the states NGX
    // wants: inputs readable by non-pixel shaders, the output writable.
    let mut barriers: Vec<D3D12_RESOURCE_BARRIER> = Vec::new();
    for guide in &guides {
        barriers.push(crate::host::transition(
            guide,
            D3D12_RESOURCE_STATE_COMMON,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        ));
    }
    barriers.push(crate::host::transition(
        &output,
        D3D12_RESOURCE_STATE_COMMON,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    ));
    unsafe {
        list.ResourceBarrier(&barriers);
        for (i, guide) in GUIDES.iter().enumerate() {
            list.ClearRenderTargetView(rtv(i as u32), &guide.clear, None);
        }
        list.ClearRenderTargetView(rtv(GUIDES.len() as u32), &[0.0; 4], None);
    }
    barriers.clear();
    for guide in &guides {
        barriers.push(crate::host::transition(
            guide,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
        ));
    }
    barriers.push(crate::host::transition(
        &output,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    ));
    unsafe { list.ResourceBarrier(&barriers) };

    let vram_before_mib = host.video_memory_groups().map(|groups| groups[0][1] >> 20);
    tracing::info!(
        render = format_args!("{}x{}", creation.render[0], creation.render[1]),
        output = format_args!("{}x{}", creation.output[0], creation.output[1]),
        mode = mode.name,
        presets = creation.preset,
        "DLSS-RR probe: making a feature from synthetic guides"
    );
    let making = Instant::now();
    let mut handle = std::ptr::null_mut();
    let create_result = {
        let _held = dlss::lock();
        // SAFETY: an open list, a map from the core and its out pointer.
        unsafe { (ngx.create)(list.as_raw(), FEATURE_RAY_RECONSTRUCTION, params, &mut handle) }
    };
    let created_ms = making.elapsed().as_secs_f64() * 1000.0;
    let vram_after_mib = host.video_memory_groups().map(|groups| groups[0][1] >> 20);
    if !succeeded(create_result) || handle.is_null() {
        let why = format!("CreateFeature failed: {}", result_text(create_result));
        tracing::warn!("DLSS-RR probe: {why}");
        return Err(why);
    }
    tracing::info!(
        result = %result_text(create_result),
        created_ms,
        handle = format_args!("{handle:p}"),
        "DLSS-RR probe: feature made"
    );
    let mut feature = FeatureGuard {
        ngx,
        handle: Some(handle),
    };

    set_evaluation(&map, &creation, &guides, &output);
    let evaluating = Instant::now();
    let evaluate_result = {
        let _held = dlss::lock();
        // SAFETY: an open list, a live feature and its map.
        unsafe {
            (ngx.evaluate)(
                list.as_raw(),
                handle as *const c_void,
                params,
                std::ptr::null(),
            )
        }
    };
    let evaluated_ms = evaluating.elapsed().as_secs_f64() * 1000.0;
    if !succeeded(evaluate_result) {
        let why = format!("EvaluateFeature failed: {}", result_text(evaluate_result));
        tracing::warn!("DLSS-RR probe: {why}");
        return Err(why);
    }
    tracing::info!(
        result = %result_text(evaluate_result),
        evaluated_ms,
        "DLSS-RR probe: feature evaluated"
    );

    // The output into the readback buffer, and the card waited for.
    let to = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer; the location never releases it.
        pResource: unsafe { std::mem::transmute_copy(&readback) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT_R16G16B16A16_FLOAT,
                    Width: PROBE_SIDE,
                    Height: PROBE_SIDE,
                    Depth: 1,
                    RowPitch: row_pitch as u32,
                },
            },
        },
    };
    let from = D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed pointer; the location never releases it.
        pResource: unsafe { std::mem::transmute_copy(&output) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            SubresourceIndex: 0,
        },
    };
    unsafe {
        list.ResourceBarrier(&[crate::host::transition(
            &output,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        list.Close()
            .map_err(|e| format!("closing the command list: {e}"))?;
        let command_list: ID3D12CommandList = list.cast().map_err(|e| format!("{e}"))?;
        queue.ExecuteCommandLists(&[Some(command_list)]);
        queue
            .Signal(&fence, 1)
            .map_err(|e| format!("signalling the fence: {e}"))?;
    }
    wait(&fence, 1, 30_000)?;
    if let Err(e) = unsafe { device.GetDeviceRemovedReason() } {
        return Err(format!("the device was removed while evaluating: {e}"));
    }

    let bytes = (row_pitch * PROBE_SIDE as usize) as u64;
    let mut data = std::ptr::null_mut();
    // SAFETY: the fence completed; the readback is mapped for its own size.
    unsafe {
        readback
            .Map(
                0,
                Some(&D3D12_RANGE {
                    Begin: 0,
                    End: bytes as usize,
                }),
                Some(&mut data),
            )
            .map_err(|e| format!("mapping the readback buffer: {e}"))?;
    }
    // SAFETY: `Map` gave `bytes` writable bytes.
    let stats = inspect_half_rgba(
        unsafe { std::slice::from_raw_parts(data.cast::<u8>(), bytes as usize) },
        row_pitch,
        PROBE_SIDE,
        PROBE_SIDE,
    );
    // SAFETY: the mapped range; the CPU read all it needs.
    unsafe { readback.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 })) };

    let release_result = feature.release();
    tracing::info!(
        result = %result_text(release_result),
        "DLSS-RR probe: feature released"
    );
    if !succeeded(release_result) {
        tracing::warn!(
            result = %result_text(release_result),
            "DLSS-RR probe: releasing the feature failed"
        );
    }
    if stats.pixels == 0 || stats.nonzero == 0 || stats.non_finite != 0 {
        tracing::warn!(
            pixels = stats.pixels,
            nonzero = stats.nonzero,
            not_finite = stats.non_finite,
            first = %first_text(stats.first),
            "DLSS-RR probe: the output is all zero or holds values that are not finite"
        );
    } else {
        tracing::info!(
            pixels = stats.pixels,
            nonzero = stats.nonzero,
            first = %first_text(stats.first),
            "DLSS-RR probe: the output holds finite values"
        );
    }

    Ok(Report {
        caps,
        mode,
        creation,
        created_ms,
        evaluated_ms,
        stats,
        vram_before_mib,
        vram_after_mib,
        release_result,
    })
}

/// The capability map's `SuperSamplingDenoising` keys, read under the NGX
/// lock and destroyed after.
fn read_caps(ngx: &Ngx) -> Result<Caps, String> {
    let _held = dlss::lock();
    let mut caps = std::ptr::null_mut();
    // SAFETY: the core's export; it writes the map's pointer.
    let result = unsafe { (ngx.capability)(&mut caps) };
    if !succeeded(result) || caps.is_null() {
        return Err(format!(
            "NGX gave no capability parameters ({})",
            result_text(result)
        ));
    }
    let map = Map {
        params: caps,
        layout: ngx.layout,
    };
    let read = Caps::read(&map);
    // SAFETY: a map from `capability`, destroyed once.
    unsafe { (ngx.destroy)(caps) };
    Ok(read)
}

fn set_creation(map: &Map, creation: &Creation) {
    map.set_u32(c"CreationNodeMask", 1);
    map.set_u32(c"VisibilityNodeMask", 1);
    map.set_u32(c"Width", creation.render[0]);
    map.set_u32(c"Height", creation.render[1]);
    map.set_u32(c"OutWidth", creation.output[0]);
    map.set_u32(c"OutHeight", creation.output[1]);
    map.set_i32(c"PerfQualityValue", creation.quality);
    map.set_i32(c"DLSS.Denoise.Mode", DENOISE_MODE_DL_UNIFIED);
    map.set_i32(c"DLSS.Feature.Create.Flags", FLAG_IS_HDR);
    map.set_i32(c"DLSS.Enable.Output.Subrects", 0);
    map.set_i32(c"FreeMemOnReleaseFeature", 1);
    let mode = RR_MODES
        .into_iter()
        .find(|mode| mode.quality == creation.quality)
        .unwrap_or(RR_MODES[4]);
    map.set_u32(mode.preset_hint(), creation.preset);
}

fn set_evaluation(map: &Map, creation: &Creation, guides: &[ID3D12Resource], output: &ID3D12Resource) {
    for (guide, resource) in GUIDES.iter().zip(guides) {
        // SAFETY: live resources stay so until the fence completes.
        map.set_resource(guide.parameter, resource.as_raw());
    }
    // SAFETY: as above.
    map.set_resource(c"Output", output.as_raw());
    map.set_i32(c"DLSS.Roughness.Mode", ROUGHNESS_MODE_PACKED);
    map.set_f32(c"Jitter.Offset.X", 0.0);
    map.set_f32(c"Jitter.Offset.Y", 0.0);
    map.set_f32(c"MV.Scale.X", 1.0);
    map.set_f32(c"MV.Scale.Y", 1.0);
    map.set_i32(c"Reset", 1);
    map.set_f32(c"Sharpness", 0.0);
    map.set_u32(c"DLSS.Render.Subrect.Dimensions.Width", creation.render[0]);
    map.set_u32(c"DLSS.Render.Subrect.Dimensions.Height", creation.render[1]);
    map.set_f32(c"DLSS.Pre.Exposure", 1.0);
    map.set_f32(c"DLSS.Exposure.Scale", 1.0);
    map.set_f32(c"FrameTimeDeltaInMsec", 1000.0 / 60.0);
}

struct ParamsGuard {
    ngx: &'static Ngx,
    params: *mut dlss::Params,
}

impl Drop for ParamsGuard {
    fn drop(&mut self) {
        let _held = dlss::lock();
        // SAFETY: a map from `allocate`, destroyed once.
        unsafe { (self.ngx.destroy)(self.params) };
    }
}

struct FeatureGuard {
    ngx: &'static Ngx,
    handle: Option<*mut c_void>,
}

impl FeatureGuard {
    /// Releases the feature, once: the guard has nothing left to release
    /// when `probe` returns normally.
    fn release(&mut self) -> u32 {
        let Some(handle) = self.handle.take() else {
            return 1;
        };
        let _held = dlss::lock();
        // SAFETY: a live feature, released once.
        unsafe { (self.ngx.release)(handle) }
    }
}

impl Drop for FeatureGuard {
    fn drop(&mut self) {
        let result = self.release();
        if !succeeded(result) {
            tracing::warn!(
                result = %result_text(result),
                "DLSS-RR probe: releasing the feature failed"
            );
        }
    }
}

/// A texture in the card's memory, zeroed by the caller's clears.
fn texture(
    device: &ID3D12Device,
    format: DXGI_FORMAT,
    width: u32,
    height: u32,
    flags: D3D12_RESOURCE_FLAGS,
) -> Result<ID3D12Resource, String> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: height,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: flags,
        ..Default::default()
    };
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    // SAFETY: the descriptors and the out pointer are live through creation.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut made,
            )
            .map_err(|e| format!("CreateCommittedResource: {e}"))?;
    }
    made.ok_or_else(|| "CreateCommittedResource gave no resource".to_owned())
}

/// A readback buffer for the output.
fn buffer(device: &ID3D12Device, size: u64) -> Result<ID3D12Resource, String> {
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: size.max(1),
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
    // SAFETY: the descriptors and the out pointer are live through creation.
    unsafe {
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut made,
            )
            .map_err(|e| format!("CreateCommittedResource (readback): {e}"))?;
    }
    made.ok_or_else(|| "CreateCommittedResource (readback) gave no resource".to_owned())
}

fn descriptor_heap(device: &ID3D12Device, count: u32) -> Result<ID3D12DescriptorHeap, String> {
    let desc = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
        NumDescriptors: count,
        Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
        NodeMask: 0,
    };
    // SAFETY: a plain creation call.
    unsafe { device.CreateDescriptorHeap(&desc) }.map_err(|e| format!("CreateDescriptorHeap: {e}"))
}

/// Waits for `fence` to reach `value`, failing on a timeout.
fn wait(fence: &ID3D12Fence, value: u64, timeout_ms: u32) -> Result<(), String> {
    // SAFETY: an event of our own, set on the fence and closed after.
    unsafe {
        let event = CreateEventW(None, false, false, None)
            .map_err(|e| format!("CreateEventW: {e}"))?;
        let waited = fence
            .SetEventOnCompletion(value, event)
            .map_err(|e| format!("SetEventOnCompletion: {e}"))
            .map(|()| WaitForSingleObject(event, timeout_ms));
        CloseHandle(event).map_err(|e| format!("CloseHandle: {e}"))?;
        match waited? {
            WAIT_OBJECT_0 => Ok(()),
            other => Err(format!(
                "the fence did not reach {value} within {timeout_ms} ms ({other:?})"
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Creation, DENOISE_MODE_DL_UNIFIED, GUIDES, RR_MODES, ROUGHNESS_MODE_PACKED, RR_PRESET_F, Stats,
        enabled_for, inspect_half_rgba, mode_for, half_non_finite, half_nonzero,
    };
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R11G11B10_FLOAT, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R16G16_FLOAT,
        DXGI_FORMAT_R32_FLOAT,
    };

    #[test]
    fn the_probe_is_off_unless_asked_for_by_a_word_that_says_so() {
        for on in ["1", "on", "ON", " true ", "Yes"] {
            assert!(enabled_for(Some(on)), "{on:?}");
        }
        for off in [None, Some(""), Some("0"), Some("off"), Some("no"), Some("probe")] {
            assert!(!enabled_for(off), "{off:?}");
        }
    }

    #[test]
    fn the_smallest_optimal_size_that_holds_the_render_size_is_chosen() {
        // 3840x2160 output: the five optimal render sizes.
        let output = [3840, 2160];
        assert_eq!(mode_for([1280, 720], output).map(|m| m.name), Some("ultra performance"));
        assert_eq!(mode_for([1920, 1080], output).map(|m| m.name), Some("performance"));
        assert_eq!(mode_for([2223, 1250], output).map(|m| m.name), Some("balanced"));
        // One line more than balanced's optimal width is quality's.
        assert_eq!(mode_for([2224, 1250], output).map(|m| m.name), Some("quality"));
        assert_eq!(mode_for([2560, 1440], output).map(|m| m.name), Some("quality"));
        assert_eq!(mode_for([3840, 2160], output).map(|m| m.name), Some("DLAA"));
        // 2000x1200 is between performance and balanced in width too, and
        // balanced's 2222x1250 still holds it.
        assert_eq!(mode_for([2000, 1200], output).map(|m| m.name), Some("balanced"));
        // Nothing holds a render size past the output.
        assert_eq!(mode_for([3841, 2160], output), None);
        assert_eq!(mode_for([3840, 2161], output), None);
    }

    #[test]
    fn the_probe_uses_dlaa_at_its_own_size_and_the_f_preset() {
        let mode = mode_for([256, 256], [256, 256]).expect("DLAA holds 256x256");
        let creation = Creation::for_mode([256, 256], [256, 256], mode);
        assert_eq!(creation.render, [256, 256]);
        assert_eq!(creation.output, [256, 256]);
        assert_eq!(creation.quality, 5);
        assert_eq!(creation.preset, RR_PRESET_F);
        assert_eq!(RR_MODES[4].quality, 5);
        assert_eq!(RR_MODES[4].ratio, 1.0);
    }

    #[test]
    fn the_guides_are_broadsides_set_with_the_packed_normals() {
        assert_eq!(GUIDES.len(), 7);
        assert_eq!(GUIDES[0].format, DXGI_FORMAT_R16G16B16A16_FLOAT);
        assert_eq!(GUIDES[1].format, DXGI_FORMAT_R32_FLOAT);
        assert_eq!(GUIDES[2].format, DXGI_FORMAT_R16G16_FLOAT);
        assert_eq!(GUIDES[3].format, DXGI_FORMAT_R11G11B10_FLOAT);
        assert_eq!(GUIDES[4].format, DXGI_FORMAT_R11G11B10_FLOAT);
        assert_eq!(GUIDES[5].format, DXGI_FORMAT_R16G16B16A16_FLOAT);
        assert_eq!(GUIDES[6].format, DXGI_FORMAT_R32_FLOAT);
        assert_eq!(ROUGHNESS_MODE_PACKED, 1);
        assert_eq!(DENOISE_MODE_DL_UNIFIED, 1);
        // The packed normal is (0, 0, 1) with roughness 0.5 in alpha.
        assert_eq!(GUIDES[5].clear, [0.0, 0.0, 1.0, 0.5]);
    }

    #[test]
    fn half_values_are_classified_by_their_bits() {
        assert!(!half_nonzero(0));
        assert!(!half_nonzero(0x8000));
        assert!(half_nonzero(0x0001));
        assert!(half_nonzero(0x3C00)); // 1.0
        assert!(!half_non_finite(0x3C00));
        assert!(!half_non_finite(0x7BFF)); // the largest finite half
        assert!(half_non_finite(0x7C00)); // +Inf
        assert!(half_non_finite(0xFC00)); // -Inf
        assert!(half_non_finite(0x7E00)); // NaN
    }

    #[test]
    fn a_readback_is_inspected_row_by_row_and_all_zero_is_visible() {
        // Two 1-pixel rows, 8 bytes each, on a 16-byte pitch.
        let mut bytes = vec![0u8; 32];
        let stats = inspect_half_rgba(&bytes, 16, 1, 2);
        assert_eq!(
            stats,
            Stats {
                pixels: 2,
                nonzero: 0,
                non_finite: 0,
                first: [0; 4],
            }
        );
        // Second row: 1.0, NaN, 2.0, 0.
        bytes[16..24].copy_from_slice(&[0x00, 0x3C, 0x00, 0x7E, 0x00, 0x40, 0x00, 0x00]);
        let stats = inspect_half_rgba(&bytes, 16, 1, 2);
        assert_eq!(stats.pixels, 2);
        assert_eq!(stats.nonzero, 1);
        assert_eq!(stats.non_finite, 1);
        assert_eq!(stats.first, [0; 4]);
    }

    /// The probe on this machine's card, without the title: `LARP_DLSS_PATH`
    /// names the folder with `nvngx_dlssd.dll`, and the test binary runs on
    /// the D3D12 device the layer's host makes. Run with
    /// `cargo test -p larp-gpu --release -- --ignored native_windows_dlss_rr_probe --nocapture`.
    #[test]
    #[ignore = "requires a native Windows D3D12 device, NGX and LARP_DLSS_PATH"]
    fn native_windows_dlss_rr_probe() {
        assert!(!crate::host::on_wine(), "this test requires native Windows");
        let folder = std::env::var("LARP_DLSS_PATH").expect("LARP_DLSS_PATH names the NGX model folder");
        assert!(
            std::path::Path::new(&folder).is_dir(),
            "LARP_DLSS_PATH is not a folder: {folder}"
        );
        // SAFETY: set for this test process only, before the probe reads it.
        unsafe { std::env::set_var("LARP_DLSS_RR_PROBE", "1") };
        larp_core::logging::init();
        let line = crate::dlss::prepare().expect("NGX starts on this machine");
        eprintln!("{line}");
        assert!(!line.contains("RR probe failed"), "{line}");
        assert!(line.contains("RR available"), "{line}");
        assert!(line.contains("0 not finite"), "{line}");
    }
}
