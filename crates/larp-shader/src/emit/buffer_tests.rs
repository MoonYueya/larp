//! Typed buffer accesses as the console's buffer unit makes them, after
//! cool_fox 9a6c829d6 (whose `valu_tests` these follow):
//!
//! - Normalized buffer codes load as the float nearest their quotient
//!   (`lower.rs` `norm_quotient`, `exact_norm`; VIctory da82e444). The
//!   method itself is checked for every code of every width it takes, on
//!   the CPU, by a model of the emitted arithmetic (`u32` integers,
//!   conversions of integers below 2^24 to `f32`).
//! - d16 data through a typed view of an integer format the program picks
//!   from the view heap keeps its 16 bits (`lower.rs` `integer_view`,
//!   `shader.rs` `VIEW_INTEGER`; VIctory 4243a96a).
//!
//! On Windows, synthetic console programs are translated and run on the
//! host GPU and on WARP, their results compared bit for bit.

/// `(Q, r)`: `Q = floor(a * 2^32 / d)` as the translation computes it in
/// 32 bits, `d = 2^w - 1`, and the remainder of `a * (2^32 mod d)` by `d`.
fn quotient(a: u32, w: u32) -> (u32, u32) {
    let d = (1u64 << w) - 1;
    let (kk, r) = ((1u64 << 32) / d, (1u64 << 32) % d);
    let mut q = a.wrapping_mul(kk as u32);
    let mut rem = a;
    if r != 1 {
        let t = a.wrapping_mul(r as u32);
        q = q.wrapping_add(t / d as u32);
        rem = t % d as u32;
    }
    (q, rem)
}

/// A model of `Lower::norm_quotient` (widths but 11 and 12).
fn model_quotient(a: u32, w: u32) -> u32 {
    let (q, _) = quotient(a, w);
    let top = ((q >> 8) as f32).to_bits();
    let e = top >> 23;
    let shift = if q < 1 << 24 { 0 } else { e.wrapping_sub(127 + 15) };
    let up = (q << 1) >> shift & 1;
    let m = (q >> shift) + up;
    let scale = f32::from_bits((shift + 127 - 32) << 23);
    (m as f32 * scale).to_bits()
}

/// A model of `Lower::exact_norm`.
fn model_exact(a: u32, w: u32) -> u32 {
    let d = (1u64 << w) - 1;
    let kk = (1u64 << 32) / d;
    let (mut q, mut rem) = quotient(a, w);
    let mut bias = 127 + 23 - 32u32;
    if kk < 1 << 24 && q < 1 << 24 {
        let t = rem << 8;
        q = (q << 8) | (t / d as u32);
        rem = t % d as u32;
        bias = 127 + 23 - 40;
    }
    let shift = 1 + (25..32).filter(|&bit| q >= 1 << bit).count() as u32;
    let mant = q >> shift;
    let half = q >> (shift - 1) & 1;
    let rest = (q & ((1 << (shift - 1)) - 1)) | rem;
    let up = half & if rest != 0 { 1 } else { mant & 1 };
    let mant = mant + up;
    let carry = mant >> 24;
    let mant = mant >> carry;
    let bits = (bias + shift + carry) << 23 | (mant & 0x7F_FFFF);
    if a == 0 { 0 } else { bits }
}

/// The bits of the float nearest to `a / d`, ties to even, by exact
/// integer comparison of the candidates around the host's quotient.
fn nearest(a: u32, d: u32) -> u32 {
    if a == 0 {
        return 0;
    }
    let f = (f64::from(a) / f64::from(d)) as f32;
    // |m * 2^e * d - a| as an exact rational over 2^-e: compare
    // |m * d - a * 2^-e| at a common scale (the floats here lie in (0, 1)).
    let error = |bits: u32| -> u128 {
        let (exp, frac) = (bits >> 23 & 0xFF, bits & 0x7F_FFFF);
        let m = u128::from(frac | 0x80_0000);
        let k = 150 - exp; // value = m / 2^k
        let lhs = m * u128::from(d);
        let rhs = u128::from(a) << k;
        lhs.abs_diff(rhs)
    };
    let b = f.to_bits();
    let mut best = b;
    for c in [b - 1, b + 1] {
        let (ec, eb) = (error(c), error(best));
        if ec < eb || (ec == eb && c & 1 == 0) {
            best = c;
        }
    }
    best
}

/// Every code of every width from 2 to 16 gives the nearest float by the
/// method `norm_quotient` takes for its width, and by `exact_norm` for any.
#[test]
fn normalized_quotients_are_nearest_for_every_code() {
    for w in 2..=16u32 {
        let d = (1u32 << w) - 1;
        for a in 0..d {
            let want = nearest(a, d);
            let exact = model_exact(a, w);
            assert_eq!(exact, want, "exact_norm: {w}-bit code {a}: {exact:#010x}, want {want:#010x}");
            if !matches!(w, 11 | 12) {
                let got = model_quotient(a, w);
                assert_eq!(got, want, "norm_quotient: {w}-bit code {a}: {got:#010x}, want {want:#010x}");
            }
        }
    }
}

#[cfg(windows)]
mod gpu {
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::*;
    use windows::Win32::Graphics::Dxgi::*;
    use windows::core::Interface;

    use super::super::host::Host;
    use super::super::{HostShader, lower, validator};
    use crate::native::{ComputeIo, HwStage, NativeProgram, ResourceType, RootParam, RootType, StageIo, UsedResource};
    use crate::{io, ir, resource, structure};

    const S_ENDPGM: u32 = 0xBF81_0000;

    /// SOP1 `s_mov_b32 sdst, src0`.
    const fn s_mov_b32(sdst: u8, src0: u8) -> u32 {
        0xBE80_0000 | (sdst as u32) << 16 | 0x03 << 8 | src0 as u32
    }

    /// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], 0` (soffset = null).
    const fn s_load_dwordx4(dst: u8, base: u8) -> [u32; 2] {
        [0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1), 125 << 25]
    }

    /// VOP1 `op vdst, src0` (`src0`: 0..105 = SGPR, 256..511 = VGPR).
    const fn vop1(op: u16, vdst: u8, src0: u16) -> u32 {
        0x7E00_0000 | (vdst as u32) << 17 | (op as u32) << 9 | (src0 as u32 & 0x1FF)
    }

    /// MUBUF `buffer_store_dword vdata, off, s[srsrc:srsrc+3], 0 offset:byte_off`.
    const fn buffer_store_dword(vdata: u8, srsrc: u8, byte_off: u16) -> [u32; 2] {
        [
            0x38 << 26 | 0x1C << 18 | (byte_off as u32 & 0xFFF),
            0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8,
        ]
    }

    /// MTBUF `op vdata, off, s[srsrc:srsrc+3], 0 format:format` (at byte 0).
    const fn mtbuf(op: u8, vdata: u8, srsrc: u8, format: u8) -> [u32; 2] {
        [
            0x3A << 26 | (format as u32 & 0x7F) << 19 | (op as u32 & 7) << 16,
            0x80 << 24 | (op as u32 >> 3 & 1) << 21 | (srsrc as u32 >> 2 & 0x1F) << 16 | (vdata as u32) << 8,
        ]
    }

    const fn sgpr(n: u8) -> u16 {
        n as u16
    }

    const fn vgpr(n: u8) -> u16 {
        256 + n as u16
    }

    /// MUBUF `op vdata, vaddr, s[srsrc:srsrc+3], 0 [idxen] offset:byte_off`
    /// (soffset the inline constant 0).
    const fn mubuf(op: u8, vdata: u8, vaddr: u8, srsrc: u8, idxen: bool, byte_off: u16) -> [u32; 2] {
        [
            0x38 << 26 | (op as u32 >> 7 & 1) << 25 | (op as u32 & 0x7F) << 18 | (idxen as u32) << 13 | (byte_off as u32 & 0xFFF),
            0x80 << 24 | ((srsrc as u32 >> 2) & 0x1F) << 16 | (vdata as u32) << 8 | vaddr as u32,
        ]
    }

    /// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], s<soffset>`.
    const fn s_load_dwordx4_at(dst: u8, base: u8, soffset: u8) -> [u32; 2] {
        [0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1), (soffset as u32) << 25]
    }

    /// SMEM `s_load_dwordx4 s[dst:dst+3], s[base:base+1], offset` (no soffset).
    #[cfg(feature = "difftest")]
    const fn s_load_dwordx4_off(dst: u8, base: u8, offset: u32) -> [u32; 2] {
        [
            0x3D << 26 | 0x02 << 18 | (dst as u32) << 6 | (base as u32 >> 1),
            offset & 0x1F_FFFF | 125 << 25,
        ]
    }

    /// SMEM `s_buffer_load_dword s<dst>, s[base:base+3], s<soffset>`.
    #[cfg(feature = "difftest")]
    const fn s_buffer_load_dword(dst: u8, base: u8, soffset: u8) -> [u32; 2] {
        [0x3D << 26 | 0x08 << 18 | (dst as u32) << 6 | (base as u32 >> 1), (soffset as u32) << 25]
    }

    /// SMEM `s_buffer_load_dwordx4 s[dst:dst+3], s[base:base+3], s<soffset>`.
    #[cfg(feature = "difftest")]
    const fn s_buffer_load_dwordx4(dst: u8, base: u8, soffset: u8) -> [u32; 2] {
        [0x3D << 26 | 0x0A << 18 | (dst as u32) << 6 | (base as u32 >> 1), (soffset as u32) << 25]
    }

    /// SMEM `s_load_dwordx8/x16 s[dst:..], s[base:base+1], offset` (no
    /// soffset); `op` is the SMEM opcode (3 x8, 4 x16).
    #[cfg(feature = "difftest")]
    const fn s_load_wide_off(op: u32, dst: u8, base: u8, offset: u32) -> [u32; 2] {
        [
            0x3D << 26 | op << 18 | (dst as u32) << 6 | (base as u32 >> 1),
            offset & 0x1F_FFFF | 125 << 25,
        ]
    }

    /// SMEM `s_buffer_load_dword*` of any width: `op` 9 x2, 11 x8, 12 x16.
    #[cfg(feature = "difftest")]
    const fn s_buffer_load_wide(op: u32, dst: u8, base: u8, soffset: u8) -> [u32; 2] {
        [0x3D << 26 | op << 18 | (dst as u32) << 6 | (base as u32 >> 1), (soffset as u32) << 25]
    }

    /// A one-thread console compute program: 4 dwords of root constants in
    /// `s0..s3` (copied to `v1..v4`), the descriptor of a raw buffer from a
    /// table (user data `s4`) in `s[8:11]`; runs `body`, then stores `v0` to
    /// byte 0 of the buffer. Translated, and validated where `dxil.dll` is.
    fn build_valu_cs(body: &[u32]) -> HostShader {
        build_cs(body, false)
    }

    /// [`build_valu_cs`], with `heap` the view heap's address in `s6` (a
    /// `ResourceHeap` parameter; the body sets `s7`), for descriptors the
    /// body picks from it.
    fn build_cs(body: &[u32], heap: bool) -> HostShader {
        build_cs_full(body, heap, [1, 1, 1], false, false, None, |_| {})
    }

    /// [`build_cs`] for `threads`, a wave64 program with `wave64`; `emitted`: through
    /// [`super::super::emit`] (its retries included, such as taking per-lane branches
    /// wave-wide), else lowered once.
    fn build_cs_with(body: &[u32], heap: bool, threads: [u32; 3], wave64: bool, emitted: bool) -> HostShader {
        build_cs_full(body, heap, threads, wave64, emitted, None, |_| {})
    }

    fn build_cs_with_table_entry(
        body: &[u32],
        heap: bool,
        extra_uav: Option<u32>,
        check: impl FnOnce(&lower::Lowered),
    ) -> HostShader {
        build_cs_full(body, heap, [1, 1, 1], false, false, extra_uav, check)
    }

    /// The static samplers `l`'s sampler words make (as `emit` builds them).
    fn static_samplers_of(l: &lower::Lowered) -> Vec<super::super::StaticSampler> {
        l.samplers
            .iter()
            .enumerate()
            .map(|(n, &w)| {
                let mut s = super::super::StaticSampler::from_words(w);
                if l.cmp_samplers >> n & 1 != 0 {
                    s.filter |= 0x80;
                }
                s
            })
            .collect()
    }

    fn build_cs_full(
        body: &[u32],
        heap: bool,
        threads: [u32; 3],
        wave64: bool,
        emitted: bool,
        extra_uav: Option<u32>,
        check: impl FnOnce(&lower::Lowered),
    ) -> HostShader {
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        for i in 0..4u8 {
            words.push(vop1(0x001, i + 1, sgpr(i)));
        }
        words.extend_from_slice(body);
        words.extend_from_slice(&buffer_store_dword(0, 8, 0));
        words.push(S_ENDPGM);
        if std::env::var_os("ISADIFF_DUMP_CODE").is_some() {
            let hex: Vec<String> = words.iter().map(|w| format!("{w:08x}")).collect();
            eprintln!("code: {}", hex.join(" "));
        }
        let mut native = NativeProgram {
            stage: HwStage::Cs,
            wave64,
            vgprs: 8,
            layout: vec![
                RootParam {
                    root: RootType::Constants,
                    table_offset_dwords: 0,
                    sgprs: 4,
                    base_register: 0,
                    user_data: 0,
                    slot: 0,
                },
                RootParam {
                    root: RootType::Table,
                    table_offset_dwords: 0,
                    sgprs: 1,
                    base_register: 0,
                    user_data: 4,
                    slot: 1,
                },
            ],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 4,
                slot: 1,
            }],
            io: StageIo::Cs(ComputeIo {
                rsrc2: 5 << 1, // 5 user SGPRs: s0..s4
                threads,
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        if let Some(table_offset_dwords) = extra_uav {
            native.used.push(UsedResource { table_offset_dwords, ..native.used[0] });
        }
        if heap {
            native.layout.push(RootParam {
                root: RootType::ResourceHeap,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 6,
                slot: 2,
            });
            native.io = StageIo::Cs(ComputeIo {
                rsrc2: 8 << 1, // 8 user SGPRs: s0..s7
                threads,
            });
        }
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        if emitted {
            let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
            let shader = super::super::emit(&c, &native, &p, &st, &io, &res).expect("emit");
            if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
                let mut copy = shader.dxil.clone();
                v.validate(&mut copy).expect("DXIL validation failed");
            }
            return shader;
        }
        let l = lower::lower(&lower::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &io,
            res: &res,
            inputs: Vec::new(),
            outputs: Vec::new(),
            prims: Vec::new(),
            mesh_stride: 0,
        })
        .expect("lower");
        check(&l);
        let static_samplers = static_samplers_of(&l);
        let shader = HostShader {
            stage: HwStage::Cs,
            dxil: l.dxil,
            user_data: l.user_data,
            static_samplers,
            samplers: l.samplers,
            root_cbvs: l.root_cbvs,
            root_srvs: l.root_srvs,
            root_uavs: l.root_uavs,
            root_indexed_views: res.root_indexed_views.clone(),
            half_views: l.half_views,
            half_accesses: l.half_accesses,
            lds_meetings: l.lds_meetings,
            constant_reads: l.constant_reads,
            slot_views: l.slot_views,
        };
        if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
            let mut copy = shader.dxil.clone();
            v.validate(&mut copy).expect("DXIL validation failed");
        }
        shader
    }

    /// [`build_cs`] with explicit layout, used resources and stage IO, for
    /// programs that need a root descriptor (a 64-bit buffer VA).
    #[cfg(feature = "difftest")]
    fn build_cs_parts(
        words: Vec<u32>,
        vgprs: u16,
        layout: Vec<RootParam>,
        used: Vec<UsedResource>,
        io: StageIo,
    ) -> HostShader {
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs,
            layout,
            used,
            io,
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        let l = lower::lower(&lower::Parts {
            native: &native,
            p: &p,
            st: &st,
            io: &io,
            res: &res,
            inputs: Vec::new(),
            outputs: Vec::new(),
            prims: Vec::new(),
            mesh_stride: 0,
        })
        .expect("lower");
        let static_samplers = static_samplers_of(&l);
        let shader = HostShader {
            stage: HwStage::Cs,
            dxil: l.dxil,
            user_data: l.user_data,
            static_samplers,
            samplers: l.samplers,
            root_cbvs: l.root_cbvs,
            root_srvs: l.root_srvs,
            root_uavs: l.root_uavs,
            root_indexed_views: res.root_indexed_views.clone(),
            half_views: l.half_views,
            half_accesses: l.half_accesses,
            lds_meetings: l.lds_meetings,
            constant_reads: l.constant_reads,
            slot_views: l.slot_views,
        };
        if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
            let mut copy = shader.dxil.clone();
            v.validate(&mut copy).expect("DXIL validation failed");
        }
        if let Some(p) = std::env::var_os("ISADIFF_DUMP_DXIL") {
            std::fs::write(p, &shader.dxil).expect("write DXIL dump");
        }
        shader
    }

    /// Stores `v1` to the buffer, then reads it back into `v0` with the
    /// tbuffer load `op` in buffer format `format`.
    fn tbuffer_load_of_v1(op: u8, format: u8) -> HostShader {
        let mut body = buffer_store_dword(1, 8, 0).to_vec();
        body.extend(mtbuf(op, 0, 8, format));
        build_valu_cs(&body)
    }

    #[test]
    fn scalar_uint_table_uav_emits_integer_load_and_full_mask_store() {
        use super::super::by_hash::{Lowering, enter_lowering};

        let _lowering = enter_lowering(Lowering {
            uint_buffer: Some((4, 480)),
            ..Lowering::default()
        });
        for (dword, format, ty) in [(480, 0x105, "i32"), (484, 0x409, "f32")] {
            let mut body = vec![vop1(0x001, 5, 128)]; // element 0
            let mut descriptor = s_load_dwordx4(12, 4);
            descriptor[1] |= dword * 4;
            body.extend(descriptor);
            body.extend(mubuf(0x07, 1, 5, 12, true, 0));
            body.extend(mubuf(0x00, 0, 5, 12, true, 0));
            // Put the next descriptor inside the same declared UAV range; it is not the UINT view.
            build_cs_with_table_entry(&body, false, Some(480), |lowered| {
                assert_eq!(
                    lowered.typed_buffer_accesses,
                    [
                        (format!("dx.op.bufferStore.{ty}"), [0x100a, format], Some(15)),
                        (format!("dx.op.bufferLoad.{ty}"), [0x100a, format], None),
                    ],
                    "table dword {dword}"
                );
            });
        }
    }

    /// One GPU test at a time (several at once on WARP have hung or
    /// crashed the test process in cool_fox's runs).
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn device(warp: bool) -> Result<Host, String> {
        let err = |e: windows::core::Error| e.message().to_string();
        // SAFETY: plain D3D12/DXGI calls with valid out pointers.
        unsafe {
            let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).map_err(err)?;
            let mut device: Option<ID3D12Device> = None;
            if warp {
                let adapter: IDXGIAdapter = factory.EnumWarpAdapter().map_err(err)?;
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).map_err(err)?;
            } else {
                D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device).map_err(err)?;
                if let Some(made) = &device
                    && let Ok(adapter) = factory.EnumAdapterByLuid::<IDXGIAdapter1>(made.GetAdapterLuid())
                    && let Ok(desc) = adapter.GetDesc1()
                    && (desc.Flags & 2 != 0 || (desc.VendorId == 0x1414 && desc.DeviceId == 0x8c))
                {
                    return Err("the default device is the software adapter".to_owned());
                }
            }
            let device = device.ok_or("no device")?;
            let mut sm = D3D12_FEATURE_DATA_SHADER_MODEL { HighestShaderModel: D3D_SHADER_MODEL_6_6 };
            device
                .CheckFeatureSupport(D3D12_FEATURE_SHADER_MODEL, (&raw mut sm).cast(), size_of_val(&sm) as u32)
                .map_err(err)?;
            if sm.HighestShaderModel.0 < D3D_SHADER_MODEL_6_6.0 {
                return Err(format!("SM {:#x} only", sm.HighestShaderModel.0));
            }
            Ok(Host { device })
        }
    }

    fn buffer(device: &ID3D12Device, bytes: u64, heap: D3D12_HEAP_TYPE, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
        let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: if heap == D3D12_HEAP_TYPE_DEFAULT {
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_FLAG_NONE
            },
            ..Default::default()
        };
        let mut r: Option<ID3D12Resource> = None;
        // SAFETY: valid descriptions and out pointer.
        unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut r) }
            .expect("CreateCommittedResource");
        r.expect("a buffer")
    }

    fn transition(r: &ID3D12Resource, from: D3D12_RESOURCE_STATES, to: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
        D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    // SAFETY: a borrowed pointer the barrier never releases.
                    pResource: unsafe { std::mem::transmute_copy(r) },
                    Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                    StateBefore: from,
                    StateAfter: to,
                }),
            },
        }
    }

    /// What the view heap holds besides the raw view of the buffer at slot
    /// 0: at `slot`, a typed view of `format` of 4 elements, and the host's
    /// table of strides by slot ([`super::super::SLOT_STRIDES`]) its
    /// `stride` there. An unordered view of the buffer from element 8 (byte
    /// 64 at the d16 tests' 8-byte elements; for stores; the translation
    /// reads a view the program picks from the heap and does not write as a
    /// shader resource), or with `read` a shader resource view of other
    /// memory whose first dwords are those.
    #[derive(Clone, Copy)]
    struct Typed<'a> {
        slot: u32,
        format: DXGI_FORMAT,
        stride: u32,
        read: Option<&'a [u32]>,
    }

    /// Runs `shader` once per case (the case in its root constants) on
    /// `host`; the dword it stores, per case. The table's list (t252), the
    /// shifts (t253) and every other root view the translation declares
    /// read zeros (the table's descriptor is the raw view at heap slot 0),
    /// but the table of strides, which holds `typed`'s.
    fn run(host: &Host, shader: &HostShader, cases: &[[u32; 4]], typed: Option<Typed<'_>>) -> Result<Vec<u32>, String> {
        run_impl(host, shader, cases, typed, None)
    }

    /// [`run`] with a known data buffer bound as table entry 1 (host view
    /// slot 1) and as every root SRV: `source`'s first dwords are the input.
    #[cfg(feature = "difftest")]
    fn run_with_source(
        host: &Host,
        shader: &HostShader,
        cases: &[[u32; 4]],
        typed: Option<Typed<'_>>,
        source: &[u32],
    ) -> Result<Vec<u32>, String> {
        run_impl(host, shader, cases, typed, Some(source))
    }

    fn run_impl(
        host: &Host,
        shader: &HostShader,
        cases: &[[u32; 4]],
        typed: Option<Typed<'_>>,
        source: Option<&[u32]>,
    ) -> Result<Vec<u32>, String> {
        let (root, pso) = host.compute_pipeline(shader)?;
        let device = &host.device;
        let n = cases.len() as u64;
        // SAFETY: D3D12 calls on live objects with valid descriptions; the
        // list's resources outlive its execution (waited for below).
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .map_err(|e| e.to_string())?;
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(|e| e.to_string())?;
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .map_err(|e| e.to_string())?;
            let target = buffer(device, 256, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let src = match source {
                None => None,
                Some(words) => {
                    let b = buffer(device, 256, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
                    let mut q = std::ptr::null_mut();
                    b.Map(0, None, Some(&mut q)).map_err(|e| e.to_string())?;
                    std::ptr::write_bytes(q.cast::<u8>(), 0, 256);
                    std::ptr::copy_nonoverlapping(words.as_ptr(), q.cast::<u32>(), words.len().min(64));
                    b.Unmap(0, None);
                    Some(b)
                }
            };
            let src_va = src.as_ref().map_or(0, |b| b.GetGPUVirtualAddress());
            let zeros = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            let back = buffer(device, 4 * n.max(1), D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 16,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(|e| e.to_string())?;
            let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: 64,
                        Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let cpu = heap.GetCPUDescriptorHandleForHeapStart();
            device.CreateUnorderedAccessView(&target, None, Some(&uav), cpu);
            for k in 1..16 {
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + k * step };
                // The source buffer is table entry 1: a raw SRV of the upload
                // buffer the cases' words were written to.
                if k == 1
                    && let Some(src) = &src
                {
                    let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: DXGI_FORMAT_R32_TYPELESS,
                        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Buffer: D3D12_BUFFER_SRV {
                                FirstElement: 0,
                                NumElements: 64,
                                Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                                ..Default::default()
                            },
                        },
                    };
                    device.CreateShaderResourceView(src, Some(&srv), at);
                    continue;
                }
                device.CreateUnorderedAccessView(&target, None, Some(&uav), at);
            }
            // The stage's view-slot list (`t<SLOT_TABLES>`): table entry 1
            // (console dword 8) is the source view, heap slot 1.
            let tables = buffer(device, 1 << 16, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut q = std::ptr::null_mut();
            tables.Map(0, None, Some(&mut q)).map_err(|e| e.to_string())?;
            std::ptr::write_bytes(q.cast::<u8>(), 0, 1 << 16);
            if src.is_some() {
                q.cast::<u32>().add(1).write(1);
            }
            tables.Unmap(0, None);
            let strides = buffer(device, 1 << 16, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut p = std::ptr::null_mut();
            strides.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            std::ptr::write_bytes(p.cast::<u8>(), 0, 1 << 16);
            let mut _source = None;
            if let Some(t) = typed {
                p.cast::<u32>().add(t.slot as usize).write(t.stride);
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + t.slot as usize * step };
                match t.read {
                    None => {
                        let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                            Format: t.format,
                            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                                Buffer: D3D12_BUFFER_UAV { FirstElement: 8, NumElements: 4, ..Default::default() },
                            },
                        };
                        device.CreateUnorderedAccessView(&target, None, Some(&view), at);
                    }
                    Some(words) => {
                        let b = buffer(device, 256, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
                        let mut q = std::ptr::null_mut();
                        b.Map(0, None, Some(&mut q)).map_err(|e| e.to_string())?;
                        std::ptr::write_bytes(q.cast::<u8>(), 0, 256);
                        std::ptr::copy_nonoverlapping(words.as_ptr(), q.cast::<u32>(), words.len().min(64));
                        b.Unmap(0, None);
                        let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                            Format: t.format,
                            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                                Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: 4, ..Default::default() },
                            },
                        };
                        device.CreateShaderResourceView(&b, Some(&view), at);
                        _source = Some(b);
                    }
                }
            }
            strides.Unmap(0, None);
            list.SetDescriptorHeaps(&[Some(heap.clone())]);
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&pso);
            // Root views after the user data, by slot then kind, as
            // `Host::root_signature_for` declares them.
            let mut views: Vec<(u8, u8)> = shader
                .root_cbvs
                .iter()
                .map(|&r| (r, 0))
                .chain(shader.root_srvs.iter().map(|&r| (r, 1)))
                .chain(shader.root_uavs.iter().map(|&r| (r, 2)))
                .collect();
            views.sort_unstable();
            views.dedup();
            let zero_va = zeros.GetGPUVirtualAddress();
            let mut scratch = Vec::new();
            for (k, &(slot, kind)) in views.iter().enumerate() {
                let param = 1 + k as u32;
                match kind {
                    0 => list.SetComputeRootConstantBufferView(param, zero_va),
                    1 if slot == super::super::SLOT_TABLES => {
                        list.SetComputeRootShaderResourceView(param, tables.GetGPUVirtualAddress())
                    }
                    1 if slot == super::super::SLOT_SHIFTS => {
                        list.SetComputeRootShaderResourceView(param, zero_va)
                    }
                    1 if slot == super::super::SLOT_STRIDES => {
                        list.SetComputeRootShaderResourceView(param, strides.GetGPUVirtualAddress())
                    }
                    1 => list.SetComputeRootShaderResourceView(
                        param,
                        if src.is_some() { src_va } else { zero_va },
                    ),
                    _ => {
                        let b = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                        list.SetComputeRootUnorderedAccessView(param, b.GetGPUVirtualAddress());
                        scratch.push(b);
                    }
                }
            }
            let dwords = shader.user_data_dwords().max(1) as usize;
            for (i, case) in cases.iter().enumerate() {
                let mut ud = vec![0u32; dwords];
                for u in &shader.user_data {
                    ud[u.index as usize] = match (u.root, u.slot) {
                        (RootType::Constants, 0) => case[u.dword as usize],
                        (RootType::Table, 1) | (RootType::ResourceHeap, 2) => 0,
                        (RootType::Descriptor, _) => {
                            if u.dword == 0 {
                                (src_va & 0xFFFF_FFFF) as u32
                            } else {
                                (src_va >> 32) as u32
                            }
                        }
                        (RootType::Other(crate::emit::USER_ZERO), 0) => 0,
                        other => return Err(format!("unexpected user data {other:?}")),
                    };
                }
                list.SetComputeRoot32BitConstants(0, ud.len() as u32, ud.as_ptr().cast(), 0);
                list.Dispatch(1, 1, 1);
                list.ResourceBarrier(&[transition(
                    &target,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                list.CopyBufferRegion(&back, 4 * i as u64, &target, 0, 4);
                list.ResourceBarrier(&[transition(
                    &target,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                )]);
            }
            list.Close().map_err(|e| e.to_string())?;
            queue.ExecuteCommandLists(&[Some(list.cast().map_err(|e| e.to_string())?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(|e| e.to_string())?;
            queue.Signal(&fence, 1).map_err(|e| e.to_string())?;
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() < 1 {
                if let Err(e) = device.GetDeviceRemovedReason() {
                    return Err(format!("device removed: {e}"));
                }
                if start.elapsed().as_secs() > 60 {
                    return Err("the dispatches did not complete".to_owned());
                }
                std::thread::yield_now();
            }
            let mut p = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            let out = std::slice::from_raw_parts(p.cast::<u32>(), cases.len()).to_vec();
            back.Unmap(0, None);
            Ok(out)
        }
    }

    /// Runs `shader` with a `width`鑴砢height` `R32G32B32A32_FLOAT` texture
    /// (`texels`, row major) and returns the dword each case stores. Heap slot
    /// 0 is the texture's raw SRV (or, with `uav`, slot 1 is its UAV), slot 2
    /// the output buffer's raw UAV; the stage's table list maps table entries
    /// 0..7 to those slots.
    #[cfg(feature = "difftest")]
    fn run_textured(
        host: &Host,
        shader: &HostShader,
        cases: &[[u32; 4]],
        texels: &[[u32; 4]],
        width: u32,
        height: u32,
        uav: bool,
    ) -> Result<Vec<u32>, String> {
        run_textured_n(host, shader, cases, texels, width, height, uav, 1)
    }

    /// [`run_textured`] returning `out_dwords` dwords per case, which the
    /// shader stores at the start of the output buffer.
    #[cfg(feature = "difftest")]
    fn run_textured_n(
        host: &Host,
        shader: &HostShader,
        cases: &[[u32; 4]],
        texels: &[[u32; 4]],
        width: u32,
        height: u32,
        uav: bool,
        out_dwords: u32,
    ) -> Result<Vec<u32>, String> {
        run_textured_fmt(
            host,
            shader,
            cases,
            texels,
            width,
            height,
            uav,
            out_dwords,
            DXGI_FORMAT_R32G32B32A32_FLOAT,
        )
    }

    /// [`run_textured_n`] with the texture's format: `R32_UINT` holds one word
    /// per texel, the four-component formats sixteen bytes.
    #[cfg(feature = "difftest")]
    fn run_textured_fmt(
        host: &Host,
        shader: &HostShader,
        cases: &[[u32; 4]],
        texels: &[[u32; 4]],
        width: u32,
        height: u32,
        uav: bool,
        out_dwords: u32,
        format: DXGI_FORMAT,
    ) -> Result<Vec<u32>, String> {
        let root = host
            .root_signature_for(&[(shader, D3D12_SHADER_VISIBILITY_ALL)])
            .map_err(|e| format!("root signature: {e}"))?;
        let pso = host
            .compute_pipeline_with(&root, &shader.dxil)
            .map_err(|e| format!("pipeline state: {e}"))?;
        let device = &host.device;
        let n = cases.len() as u64;
        let texel_bytes = if format == DXGI_FORMAT_R32_UINT { 4u32 } else { 16 };
        // D3D12 wants a placed footprint's rows 256-byte aligned.
        let row_pitch = (width * texel_bytes + 255) & !255;
        let bytes = (row_pitch * height) as usize;
        // SAFETY: D3D12 calls on live objects with valid descriptions; every
        // resource outlives the list's execution (waited for below).
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                })
                .map_err(|e| e.to_string())?;
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(|e| e.to_string())?;
            let list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None)
                .map_err(|e| e.to_string())?;
            let target = buffer(device, 256, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
            let back = buffer(
                device,
                4 * n.max(1) * u64::from(out_dwords),
                D3D12_HEAP_TYPE_READBACK,
                D3D12_RESOURCE_STATE_COPY_DEST,
            );
            // The texels, into an upload buffer row by row (its rows are the
            // texture's row pitch already: each texel is 16 bytes).
            let upload = buffer(
                device,
                bytes as u64,
                D3D12_HEAP_TYPE_UPLOAD,
                D3D12_RESOURCE_STATE_GENERIC_READ,
            );
            let mut q = std::ptr::null_mut();
            upload.Map(0, None, Some(&mut q)).map_err(|e| e.to_string())?;
            std::ptr::write_bytes(q.cast::<u8>(), 0, bytes);
            for y in 0..height as usize {
                for x in 0..width as usize {
                    let t = texels[y * width as usize + x];
                    let at = q
                        .cast::<u8>()
                        .add(y * row_pitch as usize + x * texel_bytes as usize);
                    std::ptr::copy_nonoverlapping(t.as_ptr().cast::<u8>(), at, texel_bytes as usize);
                }
            }
            upload.Unmap(0, None);
            let desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: width as u64,
                Height: height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            };
            let mut made: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
                    D3D12_HEAP_FLAG_NONE,
                    &desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut made,
                )
                .map_err(|e| e.to_string())?;
            let tex = made.ok_or("no texture")?;
            let dst = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(std::mem::transmute_copy(&tex)),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let src = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(std::mem::transmute_copy(&upload)),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: width,
                            Height: height,
                            Depth: 1,
                            RowPitch: row_pitch,
                        },
                    },
                },
            };
            list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            let after = if uav {
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS
            } else {
                D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE
            };
            list.ResourceBarrier(&[transition(&tex, D3D12_RESOURCE_STATE_COPY_DEST, after)]);
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 16,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(|e| e.to_string())?;
            let uav_buffer = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                Format: DXGI_FORMAT_R32_TYPELESS,
                ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                    Buffer: D3D12_BUFFER_UAV {
                        FirstElement: 0,
                        NumElements: 64,
                        Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                        ..Default::default()
                    },
                },
            };
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let cpu = heap.GetCPUDescriptorHandleForHeapStart();
            let at = |k: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + k * step };
            if uav {
                let view = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 },
                    },
                };
                device.CreateUnorderedAccessView(&tex, None, Some(&view), at(1));
            } else {
                let view = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format,
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV {
                            MostDetailedMip: 0,
                            MipLevels: 1,
                            PlaneSlice: 0,
                            ResourceMinLODClamp: 0.0,
                        },
                    },
                };
                device.CreateShaderResourceView(&tex, Some(&view), at(0));
            }
            device.CreateUnorderedAccessView(&target, None, Some(&uav_buffer), at(2));
            // The table list maps its first entries to the heap slots above.
            let tables = buffer(device, 1 << 16, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut p = std::ptr::null_mut();
            tables.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            std::ptr::write_bytes(p.cast::<u8>(), 0, 1 << 16);
            for k in 0..8usize {
                p.cast::<u32>().add(k).write(k as u32);
            }
            tables.Unmap(0, None);
            let strides = buffer(device, 1 << 16, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let zeros = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            let mut p = std::ptr::null_mut();
            strides.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            std::ptr::write_bytes(p.cast::<u8>(), 0, 1 << 16);
            strides.Unmap(0, None);
            list.SetDescriptorHeaps(&[Some(heap.clone())]);
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&pso);
            let zero_va = zeros.GetGPUVirtualAddress();
            let mut views: Vec<(u8, u8)> = shader
                .root_cbvs
                .iter()
                .map(|&r| (r, 0))
                .chain(shader.root_srvs.iter().map(|&r| (r, 1)))
                .chain(shader.root_uavs.iter().map(|&r| (r, 2)))
                .collect();
            views.sort_unstable();
            views.dedup();
            let mut scratch = Vec::new();
            for (k, &(slot, kind)) in views.iter().enumerate() {
                let param = 1 + k as u32;
                match kind {
                    0 => list.SetComputeRootConstantBufferView(param, zero_va),
                    1 if slot == super::super::SLOT_TABLES => {
                        list.SetComputeRootShaderResourceView(param, tables.GetGPUVirtualAddress())
                    }
                    1 if slot == super::super::SLOT_SHIFTS => {
                        list.SetComputeRootShaderResourceView(param, zero_va)
                    }
                    1 if slot == super::super::SLOT_STRIDES => {
                        list.SetComputeRootShaderResourceView(param, strides.GetGPUVirtualAddress())
                    }
                    1 => list.SetComputeRootShaderResourceView(param, zero_va),
                    _ => {
                        let b = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
                        list.SetComputeRootUnorderedAccessView(param, b.GetGPUVirtualAddress());
                        scratch.push(b);
                    }
                }
            }
            let dwords = shader.user_data_dwords().max(1) as usize;
            for (i, case) in cases.iter().enumerate() {
                let mut ud = vec![0u32; dwords];
                for u in &shader.user_data {
                    ud[u.index as usize] = match (u.root, u.slot) {
                        (RootType::Constants, 0) => case[u.dword as usize],
                        (RootType::Table, 1) | (RootType::ResourceHeap, 2) => 0,
                        (RootType::Other(crate::emit::USER_ZERO), 0) => 0,
                        other => return Err(format!("unexpected user data {other:?}")),
                    };
                }
                list.SetComputeRoot32BitConstants(0, ud.len() as u32, ud.as_ptr().cast(), 0);
                list.Dispatch(1, 1, 1);
                list.ResourceBarrier(&[transition(
                    &target,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                let out_bytes = 4 * u64::from(out_dwords);
                list.CopyBufferRegion(&back, out_bytes * i as u64, &target, 0, out_bytes);
                list.ResourceBarrier(&[transition(
                    &target,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                )]);
            }
            list.Close().map_err(|e| e.to_string())?;
            queue.ExecuteCommandLists(&[Some(list.cast().map_err(|e| e.to_string())?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(|e| e.to_string())?;
            queue.Signal(&fence, 1).map_err(|e| e.to_string())?;
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() < 1 {
                if let Err(e) = device.GetDeviceRemovedReason() {
                    return Err(format!("device removed: {e}"));
                }
                if start.elapsed().as_secs() > 60 {
                    return Err("the dispatches did not complete".to_owned());
                }
                std::thread::yield_now();
            }
            let mut p = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            let out = std::slice::from_raw_parts(p.cast::<u32>(), cases.len() * out_dwords as usize).to_vec();
            back.Unmap(0, None);
            Ok(out)
        }
    }

    /// [`run`] on the hardware adapter and WARP (those there are), checking    /// each result with `check(backend, case, result)`.
    fn run_cases(shader: &HostShader, cases: &[[u32; 4]], check: impl FnMut(&str, [u32; 4], u32)) {
        run_cases_with(shader, cases, None, check);
    }

    /// [`run_cases`] with a typed view in the heap ([`Typed`]).
    fn run_cases_with(
        shader: &HostShader,
        cases: &[[u32; 4]],
        typed: Option<Typed<'_>>,
        mut check: impl FnMut(&str, [u32; 4], u32),
    ) {
        let _one = super::super::host::GPU_TEST_LOCK
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut ran = 0;
        for (label, warp) in [("hardware", false), ("warp", true)] {
            let host = match device(warp) {
                Ok(host) => host,
                Err(e) => {
                    eprintln!("no SM 6.6 {label} device ({e}); skipped");
                    continue;
                }
            };
            let got = run(&host, shader, cases, typed).unwrap_or_else(|e| panic!("{label}: {e}"));
            for (case, got) in cases.iter().zip(got) {
                check(label, *case, got);
            }
            ran += 1;
        }
        assert!(ran > 0, "no SM 6.6 device");
    }

    /// Codes of the normalized formats sampled below: every code of up to
    /// 10 bits; for 16 bits a stride, the RX 6700 XT's division misses
    /// (257, 261, ...) and the ends.
    fn normalized_codes(bits: u32) -> Vec<u32> {
        if bits <= 10 {
            return (0..1 << bits).collect();
        }
        let edges = [1, 2, 3, 255, 256, 257, 261, 265, 269, 511, 512, 1000, 0x7FFF, 0x8000, 0x8001, 0xFFFE, 0xFFFF];
        (0..=0xFFFF).step_by(257).chain(edges).collect()
    }

    /// A normalized format's ends load as exactly 1.0 and -1.0, the signed
    /// formats' two lowest codes both -1.0.
    #[test]
    fn normalized_buffer_formats_load_their_ends_exactly() {
        // tbuffer_load_format_x; (format, dword stored, value loaded).
        let cases: &[(u8, u32, f32)] = &[
            (1, 0xFF, 1.0),   // 8_UNORM
            (7, 0xFFFF, 1.0), // 16_UNORM
            (2, 0x7F, 1.0),   // 8_SNORM: the top, the one above the lowest, the lowest
            (2, 0x81, -1.0),
            (2, 0x80, -1.0),
            (8, 0x7FFF, 1.0), // 16_SNORM
            (8, 0x8001, -1.0),
            (8, 0x8000, -1.0),
        ];
        for &(format, stored, want) in cases {
            let shader = tbuffer_load_of_v1(0, format);
            run_cases(&shader, &[[stored, 0, 0, 0]], |backend, _, got| {
                assert_eq!(got, want.to_bits(), "{backend}: format {format} of {stored:#x} = {got:#010x}, want {want}");
            });
        }
    }

    /// Every normalized code loads as the float nearest its exact quotient,
    /// as the console's buffer unit converts it, not as the host divides:
    /// unsigned and signed, 8, 10 (the x channel of 2_10_10_10) and 16
    /// bits, the signed formats' two lowest codes -1.0.
    #[test]
    fn normalized_buffer_formats_load_correctly_rounded_quotients() {
        // (format, bits, signed): 8_UNORM, 16_UNORM, 8_SNORM, 16_SNORM,
        // 2_10_10_10_UNORM and _SNORM.
        for (format, bits, signed) in [(1u8, 8u32, false), (7, 16, false), (2, 8, true), (8, 16, true), (50, 10, false), (51, 10, true)] {
            let shader = tbuffer_load_of_v1(0, format);
            let cases: Vec<[u32; 4]> = normalized_codes(bits).iter().map(|&a| [a, 0, 0, 0]).collect();
            run_cases(&shader, &cases, |backend, [a, ..], got| {
                // The magnitude's nearest quotient, its sign; the ends 1.0
                // and -1.0 (and the lowest code -1.0 too).
                let (m, d, negative) = if signed {
                    let top = (1i32 << (bits - 1)) - 1;
                    let s = (((a << (32 - bits)) as i32) >> (32 - bits)).max(-top);
                    (s.unsigned_abs(), top as u32, s < 0)
                } else {
                    (a, (1u32 << bits) - 1, false)
                };
                let q = if m == d { 1.0f32.to_bits() } else { super::nearest(m, d) };
                let want = if negative { q | 0x8000_0000 } else { q };
                let sign = if signed { "signed" } else { "unsigned" };
                assert_eq!(got, want, "{backend}: {bits}-bit {sign} normalized {a:#x} loads as {got:#010x}, want {want:#010x}");
            });
        }
    }

    /// A title truncates `x * (2^n - 1)` back to the code it stored (a
    /// material index read from a vertex colour's alpha, as
    /// `v_mul_legacy_f32` by 255.0 then `v_cvt_u32_f32`): every code comes
    /// back as itself, which a quotient one ulp low breaks.
    #[test]
    fn normalized_codes_truncate_back_to_themselves() {
        for (format, bits) in [(1u8, 8u32), (7, 16)] {
            let scale = (((1u32 << bits) - 1) as f32).to_bits();
            let mut body = buffer_store_dword(1, 8, 0).to_vec();
            body.extend(mtbuf(0, 0, 8, format));
            // v_mul_legacy_f32 v0, literal, v0; v_cvt_u32_f32 v0, v0.
            body.extend([0x07 << 25 | 0xFF, scale]);
            body.push(vop1(0x07, 0, vgpr(0)));
            let shader = build_valu_cs(&body);
            let cases: Vec<[u32; 4]> = normalized_codes(bits).iter().map(|&a| [a, 0, 0, 0]).collect();
            run_cases(&shader, &cases, |backend, [a, ..], got| {
                assert_eq!(got, a, "{backend}: {bits}-bit code {a} comes back as {got}");
            });
        }
    }

    /// d16 data through a typed view the program picks from the view heap,
    /// as the face network keeps its tensors (`R16G16B16A16_UINT`): stored
    /// (`buffer_store_format_d16_xyzw` at element 0 of the unordered view at
    /// slot 1, then the memory read back raw) and loaded
    /// (`buffer_load_format_d16_xyzw` of the view at slot 2), each channel's
    /// 16 bits through a view of an integer format, unsigned or signed, as
    /// they are; through a float view (`R16G16B16A16_FLOAT`) halves, as
    /// before.
    #[test]
    fn d16_data_of_integer_views_picked_from_the_heap_keeps_its_bits() {
        use super::super::{VIEW_INTEGER, VIEW_SIGNED};
        // s7 = 0, the heap address's high half; v_mov_b32 v5, 0: element 0;
        // s[12:15] the descriptor at byte s3 of the view heap.
        let program = |access: [u32; 2], out: [u32; 2]| {
            let mut body = vec![s_mov_b32(7, 0x80), vop1(0x001, 5, 128)];
            body.extend(s_load_dwordx4_at(12, 6, 3));
            body.extend(access);
            body.extend(out);
            build_cs(&body, true)
        };
        // buffer_store_format_d16_xyzw v[1:2], v5, s[12:15] idxen, then
        // buffer_load_dword v0, off, s[8:11] offset:64 / 68.
        let store = mubuf(0x87, 1, 5, 12, true, 0);
        let stores = [mubuf(0x0C, 0, 0, 8, false, 64), mubuf(0x0C, 0, 0, 8, false, 68)];
        // buffer_load_format_d16_xyzw v[6:7], v5, s[12:15] idxen, then
        // v_mov_b32 v0, v6 / v7 (and once more, for two words).
        let load = mubuf(0x83, 6, 5, 12, true, 0);
        let loads = [6, 7].map(|r| [vop1(0x001, 0, vgpr(r)), vop1(0x001, 0, vgpr(r))]);
        // (format, the table's dword, two dwords of data)
        let views = [
            (DXGI_FORMAT_R16G16B16A16_UINT, 8 | VIEW_INTEGER, [0xBEEF_1234u32, 0x8001_7FFF]),
            (DXGI_FORMAT_R16G16B16A16_SINT, 8 | VIEW_INTEGER | VIEW_SIGNED, [0xBEEF_1234, 0x8001_7FFF]),
            (DXGI_FORMAT_R16G16B16A16_FLOAT, 8, [0x4000_3C00, 0x3555_C200]),
        ];
        let mut wrong = Vec::new();
        for (format, stride, data) in views {
            for k in 0..2 {
                for (what, slot, access, out, read) in [
                    ("stored", 1u32, store, stores[k], None),
                    ("loaded", 2, load, loads[k], Some(&data[..])),
                ] {
                    let typed = Typed { slot, format, stride, read };
                    let case = [data[0], data[1], 0, 32 * slot];
                    run_cases_with(&program(access, out), &[case], Some(typed), |backend, _, got| {
                        let want = data[k];
                        if got != want {
                            wrong.push(format!(
                                "{backend}: {format:?} ({stride:#x}), dword {k} {what}: {got:#010x}, want {want:#010x}"
                            ));
                        }
                    });
                }
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    const VCC_LO: u32 = 106;
    const EXEC_LO: u32 = 126;
    /// VOPC `v_cmp_eq_u32 vcc_lo, k, v0` (`k` an inline constant 0..=64; v0: the thread's id).
    const fn v_cmp_eq_v0(k: u32) -> u32 {
        0x7C00_0000 | 0xC2 << 17 | (128 + k)
    }
    /// SOP1 `s_and_saveexec_b32 s<sdst>, vcc_lo`.
    const fn s_and_saveexec_vcc(sdst: u32) -> u32 {
        0xBE80_0000 | sdst << 16 | 0x3C << 8 | VCC_LO
    }
    /// SOP2 `s_or_b32 exec_lo, exec_lo, s<s>`.
    const fn s_or_exec(s: u32) -> u32 {
        0x8000_0000 | 0x10 << 23 | EXEC_LO << 16 | s << 8 | EXEC_LO
    }
    /// SOPP `s_cbranch_execz` `skip` dwords ahead of the next instruction.
    const fn s_cbranch_execz(skip: u32) -> u32 {
        0xBF80_0000 | 8 << 16 | skip
    }

    /// SOPP `s_barrier`.
    const S_BARRIER: u32 = 0xBF8A_0000;
    /// SOP1 `s_and_saveexec_b64 s[sdst:sdst+1], vcc`.
    const fn s_and_saveexec_vcc64(sdst: u32) -> u32 {
        0xBE80_0000 | sdst << 16 | 0x24 << 8 | VCC_LO
    }
    /// SOP2 `s_or_b64 exec, exec, s[s:s+1]`.
    const fn s_or_exec64(s: u32) -> u32 {
        0x8000_0000 | 0x11 << 23 | EXEC_LO << 16 | s << 8 | EXEC_LO
    }

    /// The heap handles (`(sampler, nonuniform)`) that translating `body` (a wave64 program
    /// with `wave64`) in a group of `threads` as `emit` does makes, and how many branches it
    /// took wave-wide. `host_wave32`: on a host whose widest wave is 32 lanes.
    fn translated(body: &[u32], threads: u32, wave64: bool, host_wave32: bool) -> (Vec<(bool, bool)>, usize) {
        super::super::shader::HEAP_HANDLES.with(|h| h.borrow_mut().clear());
        super::super::WIDENED.set(0);
        let was = lower::TEST_HOST_WAVE32.replace(Some(host_wave32));
        build_cs_with(body, false, [threads, 1, 1], wave64, true);
        lower::TEST_HOST_WAVE32.set(was);
        let handles = super::super::shader::HEAP_HANDLES.with(|h| h.take());
        assert!(!handles.is_empty(), "no heap handle made");
        (handles, super::super::WIDENED.get())
    }

    /// [`translated`] for a wave32 program in a group of 32 threads.
    fn handles_of(body: &[u32]) -> (Vec<(bool, bool)>, usize) {
        translated(body, 32, false, false)
    }

    fn all_uniform(handles: &[(bool, bool)]) -> bool {
        handles.iter().all(|&(_, nonuniform)| !nonuniform)
    }

    fn all_non_uniform(handles: &[(bool, bool)]) -> bool {
        handles.iter().all(|&(_, nonuniform)| nonuniform)
    }

    /// A descriptor loaded again in a region that lanes skip on their own (`s_and_saveexec`
    /// of a per-lane compare, `s_cbranch_execz`), used after the join: a phi of two edges,
    /// the skip's and the region's.
    fn per_lane_skip() -> Vec<u32> {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc(20), s_cbranch_execz(2)];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.push(s_or_exec(20));
        body
    }

    /// [`per_lane_skip`] in wave64 form (`s_and_saveexec_b64`, `s_or_b64 exec`).
    fn per_lane_skip64() -> Vec<u32> {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc64(20), s_cbranch_execz(2)];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.push(s_or_exec64(20));
        body
    }

    /// [`per_lane_skip`]: the descriptor phi joins the skip's edge and the region's. On the
    /// console the region's scalar load runs once for the wave; the lowering asks for the skip
    /// to be the wave's, the retry takes that one branch wave-wide, and the joined descriptor
    /// is the wave's one, a uniform handle.
    #[test]
    fn a_descriptor_joined_from_two_edges_after_a_per_lane_skip_takes_the_skip_wave_wide() {
        let (handles, widened) = handles_of(&per_lane_skip());
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// Per-lane skips one inside the other, each loading the descriptor: both taken
    /// wave-wide, uniform.
    #[test]
    fn a_descriptor_joined_after_nested_per_lane_skips_takes_both_wave_wide() {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc(20), s_cbranch_execz(8)];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.extend([v_cmp_eq_v0(1), s_and_saveexec_vcc(21), s_cbranch_execz(2)]);
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.extend([s_or_exec(21), s_or_exec(20)]);
        let (handles, widened) = handles_of(&body);
        assert_eq!(widened, 2, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// A wave32 program on a wave32 host in a group of one wave: the console wave is the
    /// host's, the skip is taken wave-wide.
    #[test]
    fn a_wave32_join_on_a_wave32_host_takes_the_skip_wave_wide() {
        let (handles, widened) = translated(&per_lane_skip(), 32, false, true);
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// A wave64 program on a host of 64-lane waves in a group of one wave: the console wave is
    /// the host's, the skip is taken wave-wide.
    #[test]
    fn a_wave64_join_on_a_wave64_host_takes_the_skip_wave_wide() {
        let (handles, widened) = translated(&per_lane_skip64(), 64, true, false);
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// The same joins in groups of several console waves (four of 32 lanes, on either host;
    /// two of 64 on a wave64 host): each wave would take the skip on its own, so it is not
    /// taken wave-wide. Each lane keeps its own descriptor (non-uniform), nothing is asked of
    /// the retry, and the program is still translated.
    #[test]
    fn a_join_in_a_group_of_several_waves_falls_back_to_non_uniform() {
        for (body, threads, wave64, host_wave32) in [
            (per_lane_skip(), 128, false, true),
            (per_lane_skip(), 128, false, false),
            (per_lane_skip64(), 128, true, false),
        ] {
            let (handles, widened) = translated(&body, threads, wave64, host_wave32);
            let case = format!("{threads} threads, wave64 {wave64}, wave32 host {host_wave32}");
            assert_eq!(widened, 0, "{case}: {handles:?}");
            assert!(all_non_uniform(&handles), "{case}: {handles:?}");
        }
    }

    /// [`per_lane_skip`] with a group barrier (`s_barrier`) in the skipped region, in a group of
    /// four waves: taking the skip wave-wide would leave the barrier to the waves with a lane
    /// in the region, and the group would wait for the others forever. Not widened: each
    /// lane's own descriptor, non-uniform, and still a translation.
    #[test]
    fn a_join_after_a_skip_holding_a_group_barrier_in_several_waves_falls_back_to_non_uniform() {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc(20), s_cbranch_execz(3)];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.extend([S_BARRIER, s_or_exec(20)]);
        for host_wave32 in [true, false] {
            let (handles, widened) = translated(&body, 128, false, host_wave32);
            assert_eq!(widened, 0, "wave32 host {host_wave32}: {handles:?}");
            assert!(all_non_uniform(&handles), "wave32 host {host_wave32}: {handles:?}");
        }
    }

    /// A panic inside [`lower::with_split_joins`] (caught, as a compile worker does) leaves the
    /// setting it found: the next program on the thread is widened again, and inside an outer
    /// `with_split_joins` it stays per-lane.
    #[test]
    fn a_panic_inside_with_split_joins_restores_the_setting_before() {
        let caught = std::panic::catch_unwind(|| lower::with_split_joins(|| panic!("a lowering that panics")));
        assert!(caught.is_err());
        let (handles, widened) = handles_of(&per_lane_skip());
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
        lower::with_split_joins(|| {
            let caught = std::panic::catch_unwind(|| lower::with_split_joins(|| panic!("a lowering that panics")));
            assert!(caught.is_err());
            let (handles, widened) = handles_of(&per_lane_skip());
            assert_eq!(widened, 0, "{handles:?}");
            assert!(all_non_uniform(&handles), "{handles:?}");
        });
    }

    /// A console mesh program of one wave of 32 lanes with a raw buffer view in its table (user
    /// data 0, so `s8` after the 8 system SGPRs: [`HwStage::user_sgpr`]): `s[12:15]` holds the
    /// view's descriptor, the lane's number is in `v0`, then `body` runs and every lane stores
    /// `v0` through `s[12:15]`. It exports nothing. Translated as `emit` does, and validated
    /// where `dxil.dll` is. The heap handles it made.
    fn mesh_handles_of(body: &[u32]) -> Vec<(bool, bool)> {
        let mut words = vec![s_mov_b32(9, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(12, 8));
        // v_mbcnt_lo_u32_b32 v0, -1, 0
        words.extend([0xD765_0000, 193 | 128 << 9]);
        words.extend_from_slice(body);
        words.extend_from_slice(&buffer_store_dword(0, 12, 0));
        words.push(S_ENDPGM);
        let native = NativeProgram {
            stage: HwStage::Ms,
            wave64: false,
            vgprs: 8,
            layout: vec![RootParam {
                root: RootType::Table,
                table_offset_dwords: 0,
                sgprs: 1,
                base_register: 0,
                user_data: 0,
                slot: 0,
            }],
            used: vec![UsedResource {
                kind: ResourceType::Uav,
                root: RootType::Table,
                table_offset_dwords: 0,
                lower_bound: 0,
                stride: 0,
                dwords: 4,
                user_data: 0,
                slot: 0,
            }],
            io: StageIo::Ms(crate::native::MeshIo {
                outputs: Vec::new(),
                clip_cntl: 0,
                threads: 32,
                max_vertices: 3,
                max_primitives: 1,
                topology: 2,
                lds_bytes: 0,
            }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
        super::super::shader::HEAP_HANDLES.with(|h| h.borrow_mut().clear());
        super::super::WIDENED.set(0);
        let shader = super::super::emit(&c, &native, &p, &st, &io, &res).expect("emit");
        assert_eq!(shader.stage, HwStage::Ms);
        assert_eq!(super::super::WIDENED.get(), 0, "a mesh program is not widened");
        if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
            let mut copy = shader.dxil.clone();
            v.validate(&mut copy).expect("DXIL validation failed");
        }
        let handles = super::super::shader::HEAP_HANDLES.with(|h| h.take());
        assert!(!handles.is_empty(), "no heap handle made");
        handles
    }

    /// [`per_lane_skip`] in a mesh program (the descriptor `s[12:15]`, loaded again in the
    /// region from the table at `s[8:9]`): only compute programs take a skip wave-wide, so each
    /// lane keeps its own descriptor (non-uniform) and the mesh program still translates.
    #[test]
    fn a_descriptor_joined_after_a_per_lane_skip_in_a_mesh_program_is_non_uniform() {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc(20), s_cbranch_execz(2)];
        body.extend_from_slice(&s_load_dwordx4(12, 8));
        body.push(s_or_exec(20));
        let handles = mesh_handles_of(&body);
        assert!(all_non_uniform(&handles), "{handles:?}");
    }

    /// The control for [`a_descriptor_joined_after_a_per_lane_skip_in_a_mesh_program_is_non_uniform`]:
    /// the same mesh program without the skip makes a uniform handle.
    #[test]
    fn a_descriptor_loaded_once_in_a_mesh_program_is_uniform() {
        let handles = mesh_handles_of(&[]);
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// A wave64 program on a wave32 host, in a group of one console wave and of two: each
    /// console wave is two host waves, and such programs go through the forms of their own
    /// (`emit_forms`), so the skip is not taken wave-wide. Each lane keeps its own descriptor
    /// (non-uniform), nothing is asked of the retry, and the program is still translated.
    #[test]
    fn a_wave64_join_split_across_wave32_halves_falls_back_to_non_uniform() {
        for threads in [64, 128] {
            let (handles, widened) = translated(&per_lane_skip64(), threads, true, true);
            assert_eq!(widened, 0, "{threads} threads: {handles:?}");
            assert!(all_non_uniform(&handles), "{threads} threads: {handles:?}");
        }
    }

    /// [`per_lane_skip`] where the skip is not taken wave-wide (the form after the retry
    /// failed): each lane's own descriptor, a non-uniform handle, and still a translation.
    #[test]
    fn a_descriptor_joined_after_a_skip_left_per_lane_falls_back_to_non_uniform() {
        let (handles, widened) = lower::with_split_joins(|| handles_of(&per_lane_skip()));
        assert_eq!(widened, 0, "{handles:?}");
        assert!(all_non_uniform(&handles), "{handles:?}");
    }

    /// The same join after a branch on SCC of a scalar compare: the whole wave goes one way;
    /// uniform, nothing asked.
    #[test]
    fn a_descriptor_joined_after_a_scalar_branch_stays_uniform() {
        let mut body = vec![
            // s_cmp_eq_u32 s0, 0
            0xBF00_0000 | 0x06 << 16 | 128 << 8,
            // s_cbranch_scc0 over the load
            0xBF80_0000 | 4 << 16 | 2,
        ];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        let (handles, widened) = handles_of(&body);
        assert_eq!(widened, 0, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// [`per_lane_skip`] with another scalar the region writes (`s12`) read past the join: with
    /// the skip the wave's, every lane holds the wave's `s12` as on the console; uniform.
    #[test]
    fn a_descriptor_joined_beside_another_escaping_scalar_is_uniform_once_the_skip_is_the_waves() {
        let mut body = vec![s_mov_b32(12, 128), v_cmp_eq_v0(0), s_and_saveexec_vcc(20), s_cbranch_execz(3)];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.extend([s_mov_b32(12, 133), s_or_exec(20), vop1(0x001, 0, sgpr(12))]);
        let (handles, widened) = handles_of(&body);
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// [`per_lane_skip`] taken by `s_cbranch_execnz` (the region runs only when no lane is left
    /// in the mask): wave-wide too, uniform.
    #[test]
    fn a_descriptor_joined_after_an_execnz_skip_is_uniform_once_the_skip_is_the_waves() {
        let mut body = vec![v_cmp_eq_v0(0), s_and_saveexec_vcc(20), 0xBF80_0000 | 9 << 16 | 2];
        body.extend_from_slice(&s_load_dwordx4(8, 4));
        body.push(s_or_exec(20));
        let (handles, widened) = handles_of(&body);
        assert_eq!(widened, 1, "{handles:?}");
        assert!(all_uniform(&handles), "{handles:?}");
    }

    /// A one-group console compute program of 32 threads (wave32) with two raw buffer views in
    /// its table, at table bytes 0 and 32 (`s4` the table, `s0..s3` root constants): `s[8:11]`
    /// holds the first view's descriptor, then `body` runs. Translated as `emit` does, and
    /// validated where `dxil.dll` is.
    fn build_two_view_cs(body: &[u32]) -> HostShader {
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        words.extend_from_slice(body);
        words.push(S_ENDPGM);
        let used = |at: u32| UsedResource {
            kind: ResourceType::Uav,
            root: RootType::Table,
            table_offset_dwords: at,
            lower_bound: at / 8,
            stride: 0,
            dwords: 4,
            user_data: 4,
            slot: 1,
        };
        let native = NativeProgram {
            stage: HwStage::Cs,
            wave64: false,
            vgprs: 8,
            layout: vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used: vec![used(0), used(8)],
            io: StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [32, 1, 1] }),
            code: words.iter().flat_map(|w| w.to_le_bytes()).collect(),
        };
        let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
        let st = structure::structure(&p).expect("structure");
        let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource::track");
        let io = io::raise(&p, &native).expect("io::raise");
        // (as `emit` translates it, its retries included)
        let c = crate::dxbc::Container { digest: [0; 16], version: (0, 0), size: 0, parts: Vec::new(), raw: &[] };
        let shader = super::super::emit(&c, &native, &p, &st, &io, &res).expect("emit");
        if let Ok(mut v) = validator::Validator::load(validator::Validator::default_path().as_deref()) {
            let mut copy = shader.dxil.clone();
            v.validate(&mut copy).expect("DXIL validation failed");
        }
        shader
    }

    /// A device as [`device`] makes it, with the debug layer and GPU-based validation on when
    /// `LARP_TEST_GBV` is set: then an error if either cannot be turned on or the device has no
    /// info queue (no debug layer on it), rather than a device without them.
    fn checked_device(warp: bool) -> Result<Host, String> {
        let gbv = std::env::var_os("LARP_TEST_GBV").is_some();
        if gbv {
            // SAFETY: a plain D3D12 call with a valid out pointer, before any device is made.
            unsafe {
                let mut debug: Option<ID3D12Debug1> = None;
                D3D12GetDebugInterface(&mut debug)
                    .map_err(|e| format!("LARP_TEST_GBV: no debug interface: {}", e.message()))?;
                let d = debug.ok_or("LARP_TEST_GBV: no ID3D12Debug1 for GPU-based validation")?;
                d.EnableDebugLayer();
                d.SetEnableGPUBasedValidation(true);
            }
        }
        let host = device(warp)?;
        if gbv {
            host.device
                .cast::<ID3D12InfoQueue>()
                .map_err(|e| format!("LARP_TEST_GBV: the device has no info queue: {}", e.message()))?;
        }
        Ok(host)
    }

    /// Forgets the debug layer's stored messages on `host`'s device.
    fn clear_debug_messages(host: &Host) {
        if let Ok(queue) = host.device.cast::<ID3D12InfoQueue>() {
            // SAFETY: a plain call on a live info queue.
            unsafe { queue.ClearStoredMessages() };
        }
    }

    /// The debug layer's stored messages on `host`'s device (none without it), each with its
    /// severity (`D3D12_MESSAGE_SEVERITY`: 0 corruption, 1 error, 2 warning, 3 info, 4 message).
    /// An error if the device has no info queue (no debug layer).
    fn debug_messages(host: &Host) -> Result<Vec<(i32, String)>, String> {
        let queue = host.device.cast::<ID3D12InfoQueue>().map_err(|e| format!("no info queue: {}", e.message()))?;
        let mut out = Vec::new();
        // SAFETY: the message is read into a buffer of the length the queue reports.
        unsafe {
            for i in 0..queue.GetNumStoredMessages() {
                let mut len = 0usize;
                let _ = queue.GetMessage(i, None, &mut len);
                let mut buffer = vec![0u64; len.div_ceil(8)];
                let m = buffer.as_mut_ptr().cast::<D3D12_MESSAGE>();
                if queue.GetMessage(i, Some(m), &mut len).is_ok() {
                    let m = &*m;
                    let b = std::slice::from_raw_parts(m.pDescription, m.DescriptionByteLength.saturating_sub(1));
                    out.push((m.Severity.0, String::from_utf8_lossy(b).into_owned()));
                }
            }
        }
        Ok(out)
    }

    /// Runs `shader` (from [`build_two_view_cs`]) as one group of 32 threads on `host`, the
    /// table's first view the raw buffer view of bytes 0..256 of a buffer (heap slot 0), the
    /// second that of bytes 256..512 (slot 1); the table's list (t252) names them. The buffer's
    /// 128 dwords after the run.
    fn run_two_views(host: &Host, shader: &HostShader) -> Result<Vec<u32>, String> {
        let (root, pso) = host.compute_pipeline(shader)?;
        let device = &host.device;
        // SAFETY: D3D12 calls on live objects with valid descriptions; the list's resources
        // outlive its execution (waited for below).
        unsafe {
            let queue: ID3D12CommandQueue = device
                .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
                .map_err(|e| e.to_string())?;
            let alloc: ID3D12CommandAllocator =
                device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).map_err(|e| e.to_string())?;
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None).map_err(|e| e.to_string())?;
            let target = buffer(device, 512, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            let zeros = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
            let back = buffer(device, 512, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST);
            let heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 2,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(|e| e.to_string())?;
            // (the root signature indexes the sampler heap too: one must be bound)
            let samplers: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
                    NumDescriptors: 1,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(|e| e.to_string())?;
            let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
            let cpu = heap.GetCPUDescriptorHandleForHeapStart();
            for k in 0..2u64 {
                let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_UAV {
                            FirstElement: 64 * k,
                            NumElements: 64,
                            Flags: D3D12_BUFFER_UAV_FLAG_RAW,
                            ..Default::default()
                        },
                    },
                };
                let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu.ptr + k as usize * step };
                device.CreateUnorderedAccessView(&target, None, Some(&uav), at);
            }
            // the table's list: the descriptor at table byte b is the view at the slot in dword b / 32
            let lists = buffer(device, 256, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ);
            let mut p = std::ptr::null_mut();
            lists.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            std::ptr::write_bytes(p.cast::<u8>(), 0, 256);
            p.cast::<u32>().add(1).write(1);
            lists.Unmap(0, None);
            list.SetDescriptorHeaps(&[Some(heap.clone()), Some(samplers.clone())]);
            list.SetComputeRootSignature(&root);
            list.SetPipelineState(&pso);
            let mut views: Vec<(u8, u8)> = shader
                .root_cbvs
                .iter()
                .map(|&r| (r, 0))
                .chain(shader.root_srvs.iter().map(|&r| (r, 1)))
                .chain(shader.root_uavs.iter().map(|&r| (r, 2)))
                .collect();
            views.sort_unstable();
            views.dedup();
            let zero_va = zeros.GetGPUVirtualAddress();
            let mut scratch = Vec::new();
            for (k, &(slot, kind)) in views.iter().enumerate() {
                let param = 1 + k as u32;
                match kind {
                    0 => list.SetComputeRootConstantBufferView(param, zero_va),
                    1 if slot == super::super::SLOT_TABLES => list.SetComputeRootShaderResourceView(param, lists.GetGPUVirtualAddress()),
                    1 => list.SetComputeRootShaderResourceView(param, zero_va),
                    _ => {
                        let b = buffer(device, 1 << 16, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON);
                        list.SetComputeRootUnorderedAccessView(param, b.GetGPUVirtualAddress());
                        scratch.push(b);
                    }
                }
            }
            let dwords = shader.user_data_dwords().max(1) as usize;
            let mut ud = vec![0u32; dwords];
            for u in &shader.user_data {
                ud[u.index as usize] = match (u.root, u.slot) {
                    (RootType::Constants, 0) | (RootType::Table, 1) => 0,
                    (RootType::Other(crate::emit::USER_ZERO), 0) => 0,
                    other => return Err(format!("unexpected user data {other:?}")),
                };
            }
            list.SetComputeRoot32BitConstants(0, ud.len() as u32, ud.as_ptr().cast(), 0);
            list.Dispatch(1, 1, 1);
            list.ResourceBarrier(&[transition(&target, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            list.CopyBufferRegion(&back, 0, &target, 0, 512);
            list.Close().map_err(|e| e.to_string())?;
            queue.ExecuteCommandLists(&[Some(list.cast().map_err(|e| e.to_string())?)]);
            let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).map_err(|e| e.to_string())?;
            queue.Signal(&fence, 1).map_err(|e| e.to_string())?;
            let start = std::time::Instant::now();
            while fence.GetCompletedValue() < 1 {
                if let Err(e) = device.GetDeviceRemovedReason() {
                    return Err(format!("device removed: {e}"));
                }
                if start.elapsed().as_secs() > 60 {
                    return Err("the dispatch did not complete".to_owned());
                }
                std::thread::yield_now();
            }
            let mut p = std::ptr::null_mut();
            back.Map(0, None, Some(&mut p)).map_err(|e| e.to_string())?;
            let out = std::slice::from_raw_parts(p.cast::<u32>(), 128).to_vec();
            back.Unmap(0, None);
            Ok(out)
        }
    }

    /// Lanes 0..7 of a wave of 32 load the table's second descriptor in a region the others
    /// skip (`s_and_saveexec` of `v_cmp_gt_u32 8, v0`, `s_cbranch_execz`), and after the join
    /// every lane stores 1 at byte `4 * (lane + 1)` through `s[8:11]`. On the console the
    /// region's scalar load runs once for the wave, so every lane stores through the second
    /// view. Per backend (hardware, WARP): the view each lane stored through. With
    /// `LARP_TEST_GBV` (the debug layer and GPU-based validation) the hardware backend must run
    /// and the debug layer must report no corruption, error or warning; WARP may refuse the
    /// console's wave size.
    #[test]
    fn lanes_that_skipped_a_region_store_through_the_descriptor_it_loaded() {
        let gbv = std::env::var_os("LARP_TEST_GBV").is_some();
        const VCC_LO: u32 = 106;
        const EXEC_LO: u32 = 126;
        let body = [
            // v_cmp_gt_u32 vcc_lo, 8, v0
            0x7C00_0000 | 0xC4 << 17 | (128 + 8),
            // s_mov_b32 s13, 32
            s_mov_b32(13, 128 + 32),
            // s_and_saveexec_b32 s20, vcc_lo
            0xBE80_0000 | 20 << 16 | 0x3C << 8 | VCC_LO,
            // s_cbranch_execz over the load
            0xBF80_0000 | 8 << 16 | 2,
            // s_load_dwordx4 s[8:11], s[4:5], s13 (the table's second descriptor)
            s_load_dwordx4_at(8, 4, 13)[0],
            s_load_dwordx4_at(8, 4, 13)[1],
            // s_or_b32 exec_lo, exec_lo, s20
            0x8000_0000 | 0x10 << 23 | EXEC_LO << 16 | 20 << 8 | EXEC_LO,
            // v_lshlrev_b32 v1, 2, v0; v_add_nc_u32 v1, 4, v1; v_mov_b32 v2, 1
            0x1A << 25 | 1 << 17 | (128 + 2), // (vsrc1 v0: 0 in bits 9..17)
            0x25 << 25 | 1 << 17 | 1 << 9 | (128 + 4),
            vop1(0x001, 2, 128 + 1),
            // buffer_store_dword v2, v1, s[8:11], 0 offen
            0x38 << 26 | 0x1C << 18 | 1 << 12,
            0x80 << 24 | (8 >> 2) << 16 | 2 << 8 | 1,
        ];
        let shader = build_two_view_cs(&body);
        let mut wrong = Vec::new();
        let mut ran = Vec::new();
        let mut skipped = Vec::new();
        for (backend, warp) in [("hardware", false), ("WARP", true)] {
            let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
            let host = match checked_device(warp) {
                Ok(host) => host,
                Err(e) => {
                    eprintln!("{backend}: no device: {e}");
                    skipped.push(format!("{backend}: no device: {e}"));
                    continue;
                }
            };
            // (what the debug layer said of making the device, such as CheckFeatureSupport being
            // superseded under the Agility SDK, is not this program's)
            clear_debug_messages(&host);
            // (WARP's waves are not of 32 lanes: a pipeline that keeps the console's wave of 32
            // is refused there)
            if let Err(e) = host.compute_pipeline(&shader) {
                eprintln!("{backend}: no pipeline: {e}");
                skipped.push(format!("{backend}: no pipeline: {e}"));
                continue;
            }
            let got = run_two_views(&host, &shader);
            let messages = match debug_messages(&host) {
                Ok(messages) => messages,
                Err(e) if gbv => panic!("{backend}: LARP_TEST_GBV: {e}"),
                Err(_) => Vec::new(),
            };
            for (severity, m) in messages {
                eprintln!("{backend} debug layer ({severity}): {m}");
                if gbv && severity <= 2 {
                    wrong.push(format!("{backend}: debug layer message of severity {severity}: {m}"));
                }
            }
            ran.push(backend);
            let words = match got {
                Ok(words) => words,
                Err(e) => panic!("{backend}: {e}"),
            };
            let by: Vec<char> = (0..32)
                .map(|lane| match (words[lane + 1], words[64 + lane + 1]) {
                    (0, 1) => 'B',
                    (1, 0) => 'A',
                    (0, 0) => '-',
                    _ => '?',
                })
                .collect();
            let by: String = by.into_iter().collect();
            eprintln!("{backend}: lanes 0..31 stored through {by}");
            if by != "B".repeat(32) {
                wrong.push(format!("{backend}: a lane that skipped the region stored through another view: {by}"));
            }
        }
        if gbv {
            assert!(ran.contains(&"hardware"), "LARP_TEST_GBV: the hardware backend did not run ({})", skipped.join("; "));
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    /// MUBUF `buffer_atomic_add` (0x32) or `buffer_atomic_cmpswap` (0x31)
    /// `vdata, vaddr, s[srsrc:srsrc+3], 0 [idxen]`, returning the memory's
    /// value with `glc`.
    const fn buffer_atomic(op: u8, vdata: u8, vaddr: u8, srsrc: u8, idxen: bool, glc: bool) -> [u32; 2] {
        let [w0, w1] = mubuf(op, vdata, vaddr, srsrc, idxen, 0);
        [w0 | (glc as u32) << 14, w1]
    }

    /// A buffer atomic (`op`) through a view picked from the heap, at
    /// element 1 of the slot in root constant 3, or at byte 0 of the
    /// table's raw view (`heap` false): the `dx.op` calls and handles it
    /// emits.
    fn atomic_ops(op: u8, heap: bool) -> Vec<String> {
        // s7 = 0 (the heap's high dword), v5 = 1 (the element), v0 = 7, v1 = 3.
        let mut body = vec![s_mov_b32(7, 0x80), vop1(0x001, 5, 129), vop1(0x001, 0, 135), vop1(0x001, 1, 131)];
        let srsrc = if heap {
            body.extend(s_load_dwordx4_at(12, 6, 3));
            12
        } else {
            8
        };
        body.extend(buffer_atomic(op, 0, 5, srsrc, heap, true));
        let (_, ops) = super::super::shader::recording(|| build_cs(&body, heap));
        ops
    }

    fn after<'a>(ops: &'a [String], handle: &str) -> Vec<&'a str> {
        let at = ops.iter().position(|o| o == handle).unwrap_or_else(|| panic!("no {handle} in {ops:?}"));
        ops[at + 1..].iter().map(String::as_str).collect()
    }

    /// An atomic through a view the program picks from the heap is a typed
    /// one at the element where the host's table marks the slot's view as
    /// one of a 32-bit integer format (a typed view on the host, unsigned
    /// or signed as the table says), raw
    /// elsewhere; one through the table's view stays raw alone.
    #[test]
    fn heap_atomics_go_typed_through_integer_views_and_raw_elsewhere() {
        for (op, name) in [(0x32, "atomicBinOp.i32"), (0x31, "atomicCompareExchange.i32")] {
            let ops = atomic_ops(op, true);
            for handle in ["handle 0x100a 0x105", "handle 0x100a 0x104"] {
                let typed = after(&ops, handle);
                assert_eq!(typed.iter().find(|o| o.starts_with("atomic")), Some(&name), "{handle}: {ops:?}");
            }
            assert_eq!(ops.iter().filter(|o| *o == name).count(), 3, "two typed and a raw {name}: {ops:?}");
            assert!(ops.iter().any(|o| o == "handle 0x100b 0x0"), "the raw handle: {ops:?}");

            let ops = atomic_ops(op, false);
            assert!(!ops.iter().any(|o| o.starts_with("handle 0x100a")), "no typed handle: {ops:?}");
            assert_eq!(ops.iter().filter(|o| *o == name).count(), 1, "{ops:?}");
        }
    }

    /// Record 9215's arithmetic (`v_cmp_lt_f32 vcc, 0, v1; v_mov_b32 v0,
    /// 0x1C04; v_cndmask_b32 v1, 0x2B87, v0, vcc`) in a one-thread console
    /// compute program: the entry word is root constant s0 -> v1, and the
    /// result is stored from v0. Expected words come from `isa_ref_run`'s
    /// output for the synthetic COMPR=0 listing (`ISADIFF_9215_EXPECTED`),
    /// both denormal models; the GPU must match one model on every case.
    #[cfg(feature = "difftest")]
    #[test]
    fn record_9215_arithmetic_matches_isa_ref() {
        let path = std::env::var("ISADIFF_9215_EXPECTED").expect("ISADIFF_9215_EXPECTED");
        let text = std::fs::read_to_string(&path).expect("read expected");
        let mut cases = Vec::new();
        let mut preserve = Vec::new();
        let mut ftz = Vec::new();
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 6 {
                continue;
            }
            let bits = u32::from_str_radix(f[0], 16).expect("bits");
            let p = u32::from_str_radix(f[1], 16).expect("preserve");
            let z = u32::from_str_radix(f[5], 16).expect("ftz");
            cases.push([bits, 0, 0, 0]);
            preserve.push(p);
            ftz.push(z);
        }
        assert_eq!(cases.len(), 12, "expected 12 entry cases");
        let body = [
            0x7C02_0280u32,           // v_cmp_lt_f32 vcc, 0, v1
            0x7E00_02FF, 0x0000_1C04, // v_mov_b32 v0, 0x00001C04
            0x0202_00FF, 0x0000_2B87, // v_cndmask_b32 v1, 0x00002B87, v0, vcc
            0x7E00_0301,              // v_mov_b32 v0, v1
        ];
        let shader = build_valu_cs(&body);
        let host = device(false).expect("a D3D12 device");
        let got = run(&host, &shader, &cases, None).expect("run");
        assert_eq!(got.len(), cases.len());
        let mut matched_preserve = 0;
        let mut matched_ftz = 0;
        for (i, &word) in got.iter().enumerate() {
            if word == preserve[i] {
                matched_preserve += 1;
            }
            if word == ftz[i] {
                matched_ftz += 1;
            }
            assert!(
                word == preserve[i] || word == ftz[i],
                "case {} (entry {:#010x}): GPU {word:#010x}, preserve {:#010x}, ftz {:#010x}",
                i,
                cases[i][0],
                preserve[i],
                ftz[i],
            );
        }
        eprintln!(
            "record 9215 arithmetic: {}/{} preserve, {}/{} ftz",
            matched_preserve,
            cases.len(),
            matched_ftz,
            cases.len()
        );
        assert!(
            matched_preserve == cases.len() || matched_ftz == cases.len(),
            "denormal models disagree in both directions (preserve {matched_preserve}/{}, ftz {matched_ftz}/{})",
            cases.len(),
            cases.len()
        );
    }

    /// First ALU batch: `rj_arith` (the independent CPU oracle) against the
    /// translated DXIL on the host GPU, for the same cases. Each op is a
    /// one-thread console compute program: v1 = A, v2 = B, v3 = C, the op
    /// writes v0, and the existing store returns v0. Expected words come from
    /// `rj_arith_run alu` (`ISADIFF_ALU_EXPECTED`), both denormal models.
    #[cfg(feature = "difftest")]
    #[test]
    fn alu_batch_matches_rj_arith() {
        let cases_path = std::env::var("ISADIFF_ALU_CASES").expect("ISADIFF_ALU_CASES");
        let expected_path = std::env::var("ISADIFF_ALU_EXPECTED").expect("ISADIFF_ALU_EXPECTED");
        let hx = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
        let mut expected: std::collections::HashMap<(String, u32, u32, u32), (u32, u32)> =
            std::collections::HashMap::new();
        for line in std::fs::read_to_string(&expected_path).expect("read expected").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 6 || f[0].trim_start_matches('\u{feff}').starts_with('#') {
                continue;
            }
            expected.insert(
                (f[0].to_string(), hx(f[1]), hx(f[2]), hx(f[3])),
                (hx(f[4]), hx(f[5])),
            );
        }
        let mut by_op: std::collections::BTreeMap<String, Vec<[u32; 4]>> =
            std::collections::BTreeMap::new();
        let mut keys: std::collections::BTreeMap<String, Vec<(u32, u32, u32)>> =
            std::collections::BTreeMap::new();
        for line in std::fs::read_to_string(&cases_path).expect("read cases").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 4 || f[0].starts_with('#') {
                continue;
            }
            let (a, b, c) = (hx(f[1]), hx(f[2]), hx(f[3]));
            by_op.entry(f[0].to_string()).or_default().push([a, b, c, 0]);
            keys.entry(f[0].to_string()).or_default().push((a, b, c));
        }
        let host = device(false).expect("a D3D12 device");
        let mut total = 0usize;
        let mut matched = 0usize;
        let mut nan_class = 0usize;
        let mut bad = Vec::new();
        let is_nan = |x: u32| (x & 0x7F80_0000) == 0x7F80_0000 && (x & 0x007F_FFFF) != 0;
        for (op, cases) in &by_op {
            // compare: cmp, mov v3,0; mov v4,1; cndmask v0,v3,v4,vcc
            let cmp = |w: u32| vec![w, 0x7E06_0280, 0x7E08_0281, 0x0200_0903];
            let words: Vec<u32> = match op.as_str() {
                "v_add_f32" => vec![0x0600_0501],
                "v_mul_f32" => vec![0x1000_0501],
                "v_sub_f32" => vec![0x0800_0501],
                "v_max_f32" => vec![0x2000_0501],
                "v_and_b32" => vec![0x3600_0501],
                "v_lshlrev_b32" => vec![0x3400_0501],
                // v_mov_b32 v0, v3; v_fmac_f32 v0, v1, v2
                "v_fmac_f32" => vec![0x7E00_0303, 0x5600_0501],
                "v_cvt_f32_u32" => vec![0x7E00_0D01],
                "v_cvt_u32_f32" => vec![0x7E00_0F01],
                "v_fract_f32" => vec![0x7E00_4101],
                "v_sqrt_f32" => vec![0x7E00_6701],
                "v_cvt_i32_f32" => vec![0x7E00_1101],
                "v_fma_f32" => vec![0xD54B_0000, 0x040E_0501],
                "v_fmamk_f32" => vec![0x5800_0501, 0x3FC0_0000],
                "v_fmaak_f32" => vec![0x5A00_0501, 0x3FC0_0000],
                "v_cvt_pkrtz_f16_f32" => vec![0x5E00_0501],
                "v_readfirstlane_b32" => vec![0x7E0C_0501, 0x7E00_0206],
                "v_cvt_f32_i32" => vec![0x7E00_0B01],
                "v_subrev_f32" => vec![0x0A00_0501],
                "v_min_f32" => vec![0x1E00_0501],
                "v_or_b32" => vec![0x3800_0501],
                "v_xor_b32" => vec![0x3A00_0501],
                "v_not_b32" => vec![0x7E00_6F01],
                "v_add_nc_u32" => vec![0x4A00_0501],
                "v_sub_nc_u32" => vec![0x4C00_0501],
                "v_mul_lo_u32" => vec![0xD569_0000, 0x0002_0501],
                "s_mov_b32" => vec![0xBE86_0300, 0x7E00_0206],
                "s_mov_b64_lo" => vec![0xBE86_0400, 0x7E00_0206],
                "s_mov_b64_hi" => vec![0xBE86_0400, 0x7E00_0207],
                "s_and_b32" => vec![0x8706_0100, 0x7E00_0206],
                "s_add_u32" => vec![0x8006_0100, 0x7E00_0206],
                "s_lshl_b32" => vec![0x8F06_0100, 0x7E00_0206],
                "s_bfe_u32" => vec![0x9386_0100, 0x7E00_0206],
                "s_mul_i32" => vec![0x9306_0100, 0x7E00_0206],
                "s_or_b32" => vec![0x8806_0100, 0x7E00_0206],
                "s_max_u32" => vec![0x8486_0100, 0x7E00_0206],
                "s_min_u32" => vec![0x8386_0100, 0x7E00_0206],
                "s_lshr_b32" => vec![0x9006_0100, 0x7E00_0206],
                "s_ashr_i32" => vec![0x9106_0100, 0x7E00_0206],
                "s_bfm_b32" => vec![0x9206_0100, 0x7E00_0206],
                "s_bcnt1_i32_b32" => vec![0xBE86_0F00, 0x7E00_0206],
                "s_ff1_i32_b32" => vec![0xBE86_1300, 0x7E00_0206],
                "s_pack_ll_b32_b16" => vec![0x9906_0100, 0x7E00_0206],
                "s_sub_i32" => vec![0x8186_0100, 0x7E00_0206],
                "s_mul_hi_u32" => vec![0x9A86_0100, 0x7E00_0206],
                "s_cmp_eq_i32" => vec![0xBF00_0100, 0x8506_8081, 0x7E00_0206],
                "s_cmp_lg_i32" => vec![0xBF01_0100, 0x8506_8081, 0x7E00_0206],
                "s_cselect_b32" => vec![0xBF01_8002, 0x8506_0100, 0x7E00_0206],
                "v_trunc_f32" => vec![0x7E00_4301],
                "v_bfe_u32" => vec![0xD548_0000, 0x040E_0501],
                "v_mul_hi_u32" => vec![0xD56A_0000, 0x0002_0501],
                "v_subrev_nc_u32" => vec![0x4E00_0501],
                "v_add_lshl_u32" => vec![0xD747_0000, 0x040E_0501],
                "v_lshl_or_b32" => vec![0xD76F_0000, 0x040E_0501],
                "v_min3_f32" => vec![0xD551_0000, 0x040E_0501],
                "v_max3_f32" => vec![0xD554_0000, 0x040E_0501],
                "v_med3_f32" => vec![0xD557_0000, 0x040E_0501],
                "v_cmp_le_u32" => cmp(0x7D86_0501),
                "v_cmp_lt_u32" => cmp(0x7D82_0501),
                "v_cmp_gt_u32" => cmp(0x7D88_0501),
                "v_cmp_eq_i32" => cmp(0x7D04_0501),
                "v_cmp_gt_i32" => cmp(0x7D08_0501),
                "s_wqm_b64_lo" => vec![0xBE86_0A00, 0x7E00_0206],
                "s_wqm_b64_hi" => vec![0xBE86_0A00, 0x7E00_0207],
                "v_lshrrev_b32" => vec![0x2C00_0501],
                "v_lshl_add_u32" => vec![0xD746_0000, 0x040E_0501],
                "v_cmp_eq_f32" => cmp(0x7C04_0501),
                "v_cmp_le_f32" => cmp(0x7C06_0501),
                "v_cmp_gt_f32" => cmp(0x7C08_0501),
                "v_cmp_ge_f32" => cmp(0x7C0C_0501),
                "v_cmp_neq_f32" => cmp(0x7C1A_0501),
                "v_cmp_nlt_f32" => cmp(0x7C1C_0501),
                "v_cmp_nge_f32" => cmp(0x7C12_0501),
                "v_cmp_ngt_f32" => cmp(0x7C16_0501),
                "v_cmp_nlg_f32" => cmp(0x7C14_0501),
                "v_floor_f32" => vec![0x7E00_4901],
                "v_and_or_b32" => vec![0xD771_0000, 0x040E_0501],
                "v_add3_u32" => vec![0xD76D_0000, 0x040E_0501],
                "v_mul_u32_u24" => vec![0x1600_0501],
                "v_med3_i32" => vec![0xD558_0000, 0x040E_0501],
                "v_pk_mul_f16" => vec![0xCC10_0000, 0x1802_0501],
                "s_min_i32" => vec![0x8306_0100, 0x7E00_0206],
                "s_cmp_lt_i32" => vec![0xBF04_0100, 0x8506_8081, 0x7E00_0206],
                "v_cmp_ne_i32" => cmp(0x7D0A_0501),
                "v_cmp_class_f32" => cmp(0x7D10_0501),
                "v_min_u32" => vec![0x2600_0501],
                "v_max_u32" => vec![0x2800_0501],
                "v_bfrev_b32" => vec![0x7E00_7101],
                "v_or3_b32" => vec![0xD772_0000, 0x040E_0501],
                "v_ceil_f32" => vec![0x7E00_4501],
                "v_pk_add_f16" => vec![0xCC0F_0000, 0x1802_0501],
                "v_cmp_lt_i32" => cmp(0x7D02_0501),
                "v_cmp_le_i32" => cmp(0x7D06_0501),
                "s_cmp_ge_u32" => vec![0xBF09_0100, 0x8506_8081, 0x7E00_0206],
                "s_cmp_lt_u32" => vec![0xBF0A_0100, 0x8506_8081, 0x7E00_0206],
                "s_lshl2_add_u32" => vec![0x9786_0100, 0x7E00_0206],
                "s_lshl4_add_u32" => vec![0x9886_0100, 0x7E00_0206],
                "s_pack_hh_b32_b16" => vec![0x9A06_0100, 0x7E00_0206],
                // scc -> s6 = scc ? 1 : 0, then out
                "s_bitcmp1_b32" => vec![0xBF0D_0100, 0x8506_8081, 0x7E00_0206],
                "v_cmp_class_f16" => cmp(0x7D1E_0501),
                "s_max_i32" => vec![0x8406_0100, 0x7E00_0206],
                "s_andn2_b32" => vec![0x8A06_0100, 0x7E00_0206],
                "s_abs_i32" => vec![0xBE86_3400, 0x7E00_0206],
                // s_bitset1: s6 = a, set bit s1, out
                "s_bitset1_b32" => vec![0xBE86_0300, 0xBE86_1D01, 0x7E00_0206],
                "s_lshl1_add_u32" => vec![0x9706_0100, 0x7E00_0206],
                "v_min_i32" => vec![0x2200_0501],
                "v_max_i32" => vec![0x2400_0501],
                "v_mad_u32_u24" => vec![0xD543_0000, 0x040E_0501],
                "v_cvt_f32_ubyte0" => vec![0x7E00_2301],
                "v_cvt_f32_ubyte1" => vec![0x7E00_2501],
                "v_cvt_f32_ubyte2" => vec![0x7E00_2701],
                "v_cmp_ge_i32" => cmp(0x7D0C_0501),
                "v_cmp_ge_u32" => cmp(0x7D8C_0501),
                "v_cmp_lg_f32" => cmp(0x7C0A_0501),
                "s_nor_b32" => vec![0x8D06_0100, 0x7E00_0206],
                "s_absdiff_i32" => vec![0x9606_0100, 0x7E00_0206],
                "s_brev_b32" => vec![0xBE86_0B00, 0x7E00_0206],
                "s_cmp_ge_i32" => vec![0xBF03_0100, 0x8506_8081, 0x7E00_0206],
                "s_cmp_gt_u32" => vec![0xBF08_0100, 0x8506_8081, 0x7E00_0206],
                "s_bitcmp0_b32" => vec![0xBF0C_0100, 0x8506_8081, 0x7E00_0206],
                "v_bfi_b32" => vec![0xD54A_0000, 0x040E_0501],
                "v_min3_u32" => vec![0xD553_0000, 0x040E_0501],
                "v_bfm_b32" => vec![0xD763_0000, 0x0002_0501],
                "v_rndne_f32" => vec![0x7E00_4701],
                "v_mul_f16" => vec![0x6A00_0501],
                "v_sub_f16" => vec![0x6600_0501],
                "v_add_nc_u16" => vec![0xD703_0000, 0x0002_0501],
                "v_pk_min_f16" => vec![0xCC11_0000, 0x1802_0501],
                "v_pk_max_f16" => vec![0xCC12_0000, 0x1802_0501],
                "v_cvt_f32_ubyte3" => vec![0x7E00_2901],
                "v_ashrrev_i32" => vec![0x3000_0501],
                "s_lshl3_add_u32" => vec![0x9806_0100, 0x7E00_0206],
                "v_max_f16" => vec![0x7200_0501],
                "v_pack_b32_f16" => vec![0xD711_0000, 0x0002_0501],
                "v_pk_lshlrev_b16" => vec![0xCC04_0000, 0x1802_0501],
                "v_pk_lshrrev_b16" => vec![0xCC05_0000, 0x1802_0501],
                "v_sqrt_f16" => vec![0x7E00_AB01],
                "v_cvt_u16_f16" => vec![0x7E00_A501],
                "v_swap_b32" => vec![0x7E00_CB01],
                "v_med3_u32" => vec![0xD559_0000, 0x040E_0501],
                "v_max3_u32" => vec![0xD556_0000, 0x040E_0501],
                "v_pk_fma_f16" => vec![0xCC0E_4000, 0x1C0E_0501],
                "v_cubeid_f32" => vec![0xD544_0000, 0x040E_0501],
                "v_cubesc_f32" => vec![0xD545_0000, 0x040E_0501],
                "v_cubetc_f32" => vec![0xD546_0000, 0x040E_0501],
                "v_cubema_f32" => vec![0xD547_0000, 0x040E_0501],
                _ => continue,
            };
            let shader = build_valu_cs(&words);
            let got = run(&host, &shader, cases, None).expect("run");
            let ks = &keys[op];
            // Packed 16-bit results carry two NaNs: compare each half.
            let pk = op.starts_with("v_pk_");
            let f16_op = pk
                || matches!(
                    op.as_str(),
                    "v_mul_f16"
                        | "v_sub_f16"
                        | "v_max_f16"
                        | "v_sqrt_f16"
                        | "v_pack_b32_f16"
                        | "v_pk_fma_f16"
                );
            let nan16 = |x: u32| (x & 0x7C00) == 0x7C00 && (x & 0x03FF) != 0;
            let half_ok = |g: u32, w: u32| {
                ((g & 0xFFFF) == (w & 0xFFFF) || (nan16(g & 0xFFFF) && nan16(w & 0xFFFF)))
                    && ((g >> 16) == (w >> 16) || (nan16(g >> 16) && nan16(w >> 16)))
            };
            for (i, &word) in got.iter().enumerate() {
                let (a, b, c) = ks[i];
                let (p, z) = expected[&(op.clone(), a, b, c)];
                total += 1;
                if word == p || word == z {
                    matched += 1;
                } else if f16_op && (half_ok(word, p) || half_ok(word, z)) {
                    nan_class += 1;
                } else if is_nan(word) && (is_nan(p) || is_nan(z)) {
                    // NVIDIA canonicalises a NaN result to 0x7FFFFFFF; AMD's
                    // model preserves the input payload. Same class, different
                    // payload: a host-driver difference, not a value difference.
                    nan_class += 1;
                } else if bad.len() < 20 {
                    bad.push(format!(
                        "{op} A={a:08x} B={b:08x} C={c:08x}: gpu={word:08x} p={p:08x} f={z:08x}"
                    ));
                }
            }
        }
        eprintln!("ALU batch: {matched} bit-exact, {nan_class} NaN-class, {total} total");
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// 64-bit scalar batch: `rj_arith` against the translated program, low
    /// and high halves compared separately. BCNT1/FF1 B64 produce a 32-bit
    /// count, so only their low half is compared. `S_BFM_B64` (41 in the
    /// corpus) is absent: larp's lower refuses it.
    #[cfg(feature = "difftest")]
    #[test]
    fn alu64_batch_matches_rj_arith() {
        let cases_path = std::env::var("ISADIFF_ALU64_CASES").expect("ISADIFF_ALU64_CASES");
        let expected_path = std::env::var("ISADIFF_ALU64_EXPECTED").expect("ISADIFF_ALU64_EXPECTED");
        let hx = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
        let mut expected: std::collections::HashMap<(String, u32, u32, u32, u32), (u32, u32)> =
            std::collections::HashMap::new();
        for line in std::fs::read_to_string(&expected_path).expect("read expected").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 7 || f[0].trim_start_matches('\u{feff}').starts_with('#') {
                continue;
            }
            expected.insert(
                (f[0].to_string(), hx(f[1]), hx(f[2]), hx(f[3]), hx(f[4])),
                (hx(f[5]), hx(f[6])),
            );
        }
        let mut by_op: std::collections::BTreeMap<String, Vec<[u32; 4]>> =
            std::collections::BTreeMap::new();
        for line in std::fs::read_to_string(&cases_path).expect("read cases").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 5 || f[0].starts_with('#') {
                continue;
            }
            by_op
                .entry(f[0].to_string())
                .or_default()
                .push([hx(f[1]), hx(f[2]), hx(f[3]), hx(f[4])]);
        }
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut total = 0usize;
        let mut matched = 0usize;
        let mut bad = Vec::new();
        for (op, cases) in &by_op {
            let (words, two_halves) = match op.as_str() {
                "s_and_b64" => (vec![0x8786_0200u32], true),
                "s_or_b64" => (vec![0x8886_0200], true),
                "s_andn2_b64" => (vec![0x8A86_0200], true),
                "s_orn2_b64" => (vec![0x8B86_0200], true),
                "s_nor_b64" => (vec![0x8D86_0200], true),
                // scc = s0 < s2 (unsigned), then select of s[0:1] / s[2:3]
                "s_cselect_b64" => (vec![0xBF0A_0200, 0x8586_0200], true),
                "s_not_b64" => (vec![0xBE86_0800], true),
                "s_lshl_b64" => (vec![0x8F86_0200], true),
                "s_bfm_b64" => (vec![0x9286_0302], true),
                "s_bcnt1_i32_b64" => (vec![0xBE86_1000], false),
                "s_ff1_i32_b64" => (vec![0xBE86_1400], false),
                other => panic!("unknown 64-bit op {other}"),
            };
            let mut lo_words = words.clone();
            lo_words.push(0x7E00_0206); // v_mov_b32 v0, s6
            let lo = build_valu_cs(&lo_words);
            let got_lo = run(&host, &lo, cases, None).expect("run lo");
            let got_hi = if two_halves {
                let mut hi_words = words.clone();
                hi_words.push(0x7E00_0207); // v_mov_b32 v0, s7
                Some(run(&host, &build_valu_cs(&hi_words), cases, None).expect("run hi"))
            } else {
                None
            };
            for (i, &[a, b, c, d]) in cases.iter().enumerate() {
                let want = expected
                    .get(&(op.clone(), a, b, c, d))
                    .unwrap_or_else(|| panic!("no oracle result for {op} {a:08x} {b:08x} {c:08x} {d:08x}"));
                total += 1;
                if got_lo[i] == want.0 && got_hi.as_ref().is_none_or(|h| h[i] == want.1) {
                    matched += 1;
                } else if bad.len() < 20 {
                    bad.push(format!(
                        "{op} A={a:08x} B={b:08x} C={c:08x} D={d:08x}: gpu={:08x}/{:08x} want={:08x}/{:08x}",
                        got_lo[i],
                        got_hi.as_ref().map_or(0, |h| h[i]),
                        want.0,
                        want.1
                    ));
                }
            }
        }
        eprintln!("ALU64 batch: {matched} matched, {} bad, {total} total", bad.len());
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// SOPK immediates: `s_addk_i32` (SCC carry) and `s_mulk_i32` carry the
    /// addend or multiplier in the instruction word, so one program per
    /// immediate; each starts from the case's word in `s0`. Expected values
    /// come from `rj_arith_run alu` (`ISADIFF_SOPK_CASES` / `_EXPECTED`).
    #[cfg(feature = "difftest")]
    #[test]
    fn sopk_immediate_matches_rj_arith() {
        let cases_path = std::env::var("ISADIFF_SOPK_CASES").expect("ISADIFF_SOPK_CASES");
        let expected_path = std::env::var("ISADIFF_SOPK_EXPECTED").expect("ISADIFF_SOPK_EXPECTED");
        let hx = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
        let mut expected: std::collections::HashMap<(String, u32, u32), u32> =
            std::collections::HashMap::new();
        for line in std::fs::read_to_string(&expected_path).expect("read expected").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 6 || f[0].trim_start_matches('\u{feff}').starts_with('#') {
                continue;
            }
            expected.insert((f[0].to_string(), hx(f[1]), hx(f[2])), hx(f[4]));
        }
        let mut by_op: std::collections::BTreeMap<(String, u32), Vec<u32>> =
            std::collections::BTreeMap::new();
        for line in std::fs::read_to_string(&cases_path).expect("read cases").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 4 || f[0].starts_with('#') {
                continue;
            }
            by_op
                .entry((f[0].to_string(), hx(f[2])))
                .or_default()
                .push(hx(f[1]));
        }
        let host = device(false).expect("a D3D12 device");
        let mut total = 0usize;
        let mut matched = 0usize;
        let mut bad = Vec::new();
        for ((op, imm), words) in &by_op {
            let op_num = match op.as_str() {
                "s_addk_i32" => 0x00Fu32,
                "s_mulk_i32" => 0x010,
                other => panic!("unknown SOPK op {other}"),
            };
            let word = 0xB000_0000 | op_num << 23 | 6 << 16 | (imm & 0xFFFF);
            let body = [
                0xBE86_0300u32, // s_mov_b32 s6, s0
                word,
                0x7E00_0206, // v_mov_b32 v0, s6
            ];
            let shader = build_valu_cs(&body);
            let cases: Vec<[u32; 4]> = words.iter().map(|&a| [a, 0, 0, 0]).collect();
            let got = run(&host, &shader, &cases, None).expect("run");
            for (i, &a) in words.iter().enumerate() {
                let want = expected[&(op.clone(), a, *imm)];
                total += 1;
                if got[i] == want {
                    matched += 1;
                } else if bad.len() < 20 {
                    bad.push(format!(
                        "{op} {a:08x} imm={imm:08x}: gpu={:08x} want={want:08x}",
                        got[i]
                    ));
                }
            }
        }
        eprintln!("SOPK batch: {matched} bit-exact, {} bad, {total} total", bad.len());
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// `v_add_co_ci_u32` (VOP2): the carry-in and carry-out are in VCC; the
    /// prelude sets it with `v_cmp_eq_u32 vcc, v3, v2` (carry-in = c == b),
    /// the sum goes to v0, and a second run turns the carry into 0/1 in v0.
    /// Expected lo is the sum and hi the carry, from `rj_arith_run alu64`
    /// (`ISADIFF_COCI_CASES` / `_EXPECTED`).
    #[cfg(feature = "difftest")]
    #[test]
    fn v_add_co_ci_u32_batch_matches_rj_arith() {
        let cases_path = std::env::var("ISADIFF_COCI_CASES").expect("ISADIFF_COCI_CASES");
        let expected_path = std::env::var("ISADIFF_COCI_EXPECTED").expect("ISADIFF_COCI_EXPECTED");
        let hx = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
        let mut cases: Vec<[u32; 4]> = Vec::new();
        for line in std::fs::read_to_string(&cases_path).expect("read cases").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 5 || f[0].starts_with('#') {
                continue;
            }
            cases.push([hx(f[1]), hx(f[2]), hx(f[3]), hx(f[4])]);
        }
        let mut expected: std::collections::HashMap<(u32, u32, u32, u32), (u32, u32)> =
            std::collections::HashMap::new();
        for line in std::fs::read_to_string(&expected_path).expect("read expected").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 7 || f[0].trim_start_matches('\u{feff}').starts_with('#') {
                continue;
            }
            expected.insert(
                (hx(f[1]), hx(f[2]), hx(f[3]), hx(f[4])),
                (hx(f[5]), hx(f[6])),
            );
        }
        // v_cmp_eq_u32 vcc, v3, v2; v_add_co_ci_u32 v0, v1, v2 (carry -> VCC)
        let sum_words = vec![0x7D84_0503u32, 0x5000_0501];
        // Read the carry by turning VCC into 0/1 in v0.
        let carry_words = vec![
            0x7D84_0503u32,
            0x5000_0501,
            0x7E06_0280, // v_mov_b32 v3, 0
            0x7E08_0281, // v_mov_b32 v4, 1
            0x0200_0903, // v_cndmask_b32 v0, v3, v4, vcc
        ];
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let sums = run(&host, &build_valu_cs(&sum_words), &cases, None).expect("run sum");
        let carries = run(&host, &build_valu_cs(&carry_words), &cases, None).expect("run carry");
        let mut total = 0usize;
        let mut matched = 0usize;
        let mut bad = Vec::new();
        for (i, &c) in cases.iter().enumerate() {
            let want = expected[&(c[0], c[1], c[2], c[3])];
            total += 1;
            if sums[i] == want.0 && carries[i] == want.1 {
                matched += 1;
            } else if bad.len() < 20 {
                bad.push(format!(
                    "A={:08x} B={:08x} C={:08x}: gpu={:08x}/{:08x} want={:08x}/{:08x}",
                    c[0], c[1], c[2], sums[i], carries[i], want.0, want.1
                ));
            }
        }
        eprintln!("add_co_ci batch: {matched} bit-exact, {} bad, {total} total", bad.len());
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// `v_lshrrev_b64` (VOP3, 64-bit): the value's halves from two root
    /// constants, the shift from the third; both result halves compared.
    #[cfg(feature = "difftest")]
    #[test]
    fn v_lshrrev_b64_batch_matches_rj_arith() {
        let cases_path = std::env::var("ISADIFF_V64_CASES").expect("ISADIFF_V64_CASES");
        let expected_path = std::env::var("ISADIFF_V64_EXPECTED").expect("ISADIFF_V64_EXPECTED");
        let hx = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
        let mut cases: Vec<[u32; 4]> = Vec::new();
        for line in std::fs::read_to_string(&cases_path).expect("read cases").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 5 || f[0].starts_with('#') {
                continue;
            }
            cases.push([hx(f[1]), hx(f[2]), hx(f[3]), hx(f[4])]);
        }
        let mut expected: std::collections::HashMap<(String, u32, u32, u32, u32), (u32, u32)> =
            std::collections::HashMap::new();
        for line in std::fs::read_to_string(&expected_path).expect("read expected").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 7 || f[0].trim_start_matches('\u{feff}').starts_with('#') {
                continue;
            }
            expected.insert(
                (f[0].to_string(), hx(f[1]), hx(f[2]), hx(f[3]), hx(f[4])),
                (hx(f[5]), hx(f[6])),
            );
        }
        let instruction = [0xD700_0000u32, 0x0002_0303]; // v_lshrrev_b64 v[0:1], v3, v[1:2]
        let lo = build_valu_cs(&instruction);
        let hi = build_valu_cs(&[instruction[0], instruction[1], 0x7E00_0301]);
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let got_lo = run(&host, &lo, &cases, None).expect("run lo");
        let got_hi = run(&host, &hi, &cases, None).expect("run hi");
        let mut bad = Vec::new();
        for (i, &[a, b, c, d]) in cases.iter().enumerate() {
            let want = expected[&("v_lshrrev_b64".to_string(), a, b, c, d)];
            if got_lo[i] != want.0 || got_hi[i] != want.1 {
                bad.push(format!(
                    "A={a:08x} B={b:08x} C={c:08x}: gpu={:08x}/{:08x} want={:08x}/{:08x}",
                    got_lo[i], got_hi[i], want.0, want.1
                ));
            }
        }
        eprintln!("v_lshrrev_b64: {} cases", cases.len());
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// `v_lshlrev_b64` (VOP3, 64-bit): same shape as the right-shift batch.
    #[cfg(feature = "difftest")]
    #[test]
    fn v_lshlrev_b64_batch_matches_rj_arith() {
        let cases_path = std::env::var("ISADIFF_V64L_CASES").expect("ISADIFF_V64L_CASES");
        let expected_path = std::env::var("ISADIFF_V64L_EXPECTED").expect("ISADIFF_V64L_EXPECTED");
        let hx = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
        let mut cases: Vec<[u32; 4]> = Vec::new();
        for line in std::fs::read_to_string(&cases_path).expect("read cases").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 5 || f[0].starts_with('#') {
                continue;
            }
            cases.push([hx(f[1]), hx(f[2]), hx(f[3]), hx(f[4])]);
        }
        let mut expected: std::collections::HashMap<(String, u32, u32, u32, u32), (u32, u32)> =
            std::collections::HashMap::new();
        for line in std::fs::read_to_string(&expected_path).expect("read expected").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 7 || f[0].trim_start_matches('\u{feff}').starts_with('#') {
                continue;
            }
            expected.insert(
                (f[0].to_string(), hx(f[1]), hx(f[2]), hx(f[3]), hx(f[4])),
                (hx(f[5]), hx(f[6])),
            );
        }
        let instruction = [0xD6FF_0000u32, 0x0002_0303]; // v_lshlrev_b64 v[0:1], v3, v[1:2]
        let lo = build_valu_cs(&instruction);
        let hi = build_valu_cs(&[instruction[0], instruction[1], 0x7E00_0301]);
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let got_lo = run(&host, &lo, &cases, None).expect("run lo");
        let got_hi = run(&host, &hi, &cases, None).expect("run hi");
        let mut bad = Vec::new();
        for (i, &[a, b, c, d]) in cases.iter().enumerate() {
            let want = expected[&("v_lshlrev_b64".to_string(), a, b, c, d)];
            if got_lo[i] != want.0 || got_hi[i] != want.1 {
                bad.push(format!(
                    "A={a:08x} B={b:08x} C={c:08x}: gpu={:08x}/{:08x} want={:08x}/{:08x}",
                    got_lo[i], got_hi[i], want.0, want.1
                ));
            }
        }
        eprintln!("v_lshlrev_b64: {} cases", cases.len());
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// `ds_add_rtn_u32` returns the LDS word before the add, while the memory
    /// holds the sum. Two runs: the read-back (the sum) and the returned old
    /// value.
    #[cfg(feature = "difftest")]
    #[test]
    fn ds_add_rtn_u32_returns_the_old_value() {
        let vals = [
            0x00000000u32, 0xFFFFFFFF, 0x80000000, 0x7FFFFFFF, 0x0000FFFF,
            0xFFFF0000, 0xAAAAAAAA, 0x55555555, 0x01234567, 0x89ABCDEF,
        ];
        let cases: Vec<[u32; 4]> = vals
            .iter()
            .flat_map(|&a| vals.iter().map(move |&b| [a, b, 0, 0]))
            .collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        for i in 0..4u8 {
            words.push(vop1(0x001, i + 1, sgpr(i)));
        }
        words.extend([
            vop1(0x001, 0, 0x80), // v_mov_b32 v0, 0 (address)
            0xD834_0000,          // ds_write_b32 v0, v1, offset 0
            0x0000_0100,
            0xD880_0000, // ds_add_rtn_u32 v1, v0, v2
            0x0100_0200,
        ]);
        let mut sum_words = words.clone();
        sum_words.extend([
            0xD8D8_0000, // ds_read_b32 v0, v0
            0x0000_0000,
        ]);
        let mut old_words = words.clone();
        old_words.push(0x7E00_0301); // v_mov_b32 v0, v1
        let shader = |body: Vec<u32>| {
            let mut w = body;
            w.extend_from_slice(&buffer_store_dword(0, 8, 0));
            w.push(S_ENDPGM);
            build_cs_parts(
                w,
                8,
                vec![
                    RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                    RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
                ],
                vec![image_used(ResourceType::Uav, 0, 4)],
                StageIo::Cs(ComputeIo { rsrc2: (5 << 1) | (1 << 15), threads: [1, 1, 1] }),
            )
        };
        let sums = run(&host, &shader(sum_words), &cases, None).expect("run sum");
        let olds = run(&host, &shader(old_words), &cases, None).expect("run old");
        for (i, &c) in cases.iter().enumerate() {
            assert_eq!(sums[i], c[0].wrapping_add(c[1]), "ds_add_rtn sum case {i}: {c:?}");
            assert_eq!(olds[i], c[0], "ds_add_rtn old value case {i}: {c:?}");
        }
        eprintln!("ds_add_rtn_u32: {} cases", cases.len());
    }

    /// SOPK immediate compares: `s_cmpk_eq_i32` / `s_cmpk_eq_u32` put the
    /// compared value in the instruction word, so one program per immediate;
    /// SCC turns into s6 via `s_cselect_b32 s6, 1, 0`. Expected values come
    /// from `rj_arith_run alu` (`ISADIFF_SOPKC_CASES` / `_EXPECTED`).
    #[cfg(feature = "difftest")]
    #[test]
    fn sopk_compare_matches_rj_arith() {
        let cases_path = std::env::var("ISADIFF_SOPKC_CASES").expect("ISADIFF_SOPKC_CASES");
        let expected_path =
            std::env::var("ISADIFF_SOPKC_EXPECTED").expect("ISADIFF_SOPKC_EXPECTED");
        let hx = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
        let mut expected: std::collections::HashMap<(String, u32, u32), u32> =
            std::collections::HashMap::new();
        for line in std::fs::read_to_string(&expected_path).expect("read expected").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 6 || f[0].trim_start_matches('\u{feff}').starts_with('#') {
                continue;
            }
            expected.insert((f[0].to_string(), hx(f[1]), hx(f[2])), hx(f[4]));
        }
        let mut by_op: std::collections::BTreeMap<(String, u32), Vec<u32>> =
            std::collections::BTreeMap::new();
        for line in std::fs::read_to_string(&cases_path).expect("read cases").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 4 || f[0].starts_with('#') {
                continue;
            }
            by_op
                .entry((f[0].to_string(), hx(f[2])))
                .or_default()
                .push(hx(f[1]));
        }
        let host = device(false).expect("a D3D12 device");
        let mut total = 0usize;
        let mut matched = 0usize;
        let mut bad = Vec::new();
        for ((op, imm), words) in &by_op {
            let op_num = match op.as_str() {
                "s_cmpk_eq_i32" => 0x003u32,
                "s_cmpk_eq_u32" => 0x009,
                "s_cmpk_gt_u32" => 0x00B,
                other => panic!("unknown SOPK compare {other}"),
            };
            let word = 0xB000_0000 | op_num << 23 | 6 << 16 | (imm & 0xFFFF);
            let body = [
                0xBE86_0300u32, // s_mov_b32 s6, s0
                word,
                0x8506_8081, // s_cselect_b32 s6, 1, 0 (SCC)
                0x7E00_0206, // v_mov_b32 v0, s6
            ];
            let shader = build_valu_cs(&body);
            let cases: Vec<[u32; 4]> = words.iter().map(|&a| [a, 0, 0, 0]).collect();
            let got = run(&host, &shader, &cases, None).expect("run");
            for (i, &a) in words.iter().enumerate() {
                let want = expected[&(op.clone(), a, *imm)];
                total += 1;
                if got[i] == want {
                    matched += 1;
                } else if bad.len() < 20 {
                    bad.push(format!(
                        "{op} {a:08x} imm={imm:08x}: gpu={:08x} want={want:08x}",
                        got[i]
                    ));
                }
            }
        }
        eprintln!("SOPK compare batch: {matched} bit-exact, {} bad, {total} total", bad.len());
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// Mixed FP16/FP32 FMA batch: VOP3P `op_sel` picks the half and
    /// `op_sel_hi` says the source is f16; the host GPU's result is compared
    /// with rj_arith's model. A replaced half that is NaN is compared by
    /// class (the converted payloads differ), everything else bit-exactly.
    #[cfg(feature = "difftest")]
    #[test]
    fn mix_batch_matches_rj_arith() {
        let cases_path = std::env::var("ISADIFF_MIX_CASES").expect("ISADIFF_MIX_CASES");
        let expected_path = std::env::var("ISADIFF_MIX_EXPECTED").expect("ISADIFF_MIX_EXPECTED");
        let hx = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
        let mut expected: std::collections::HashMap<
            (String, u32, u32, u32, u32, u32, u32),
            (u32, u32),
        > = std::collections::HashMap::new();
        for line in std::fs::read_to_string(&expected_path).expect("read expected").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 9 || f[0].starts_with('#') {
                continue;
            }
            expected.insert(
                (f[0].to_string(), hx(f[1]), hx(f[2]), hx(f[3]), hx(f[4]), hx(f[5]), hx(f[6])),
                (hx(f[7]), hx(f[8])),
            );
        }
        let mut by_group: std::collections::BTreeMap<(String, u32, u32), Vec<[u32; 4]>> =
            std::collections::BTreeMap::new();
        for line in std::fs::read_to_string(&cases_path).expect("read cases").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 7 || f[0].starts_with('#') {
                continue;
            }
            by_group
                .entry((f[0].to_string(), hx(f[5]), hx(f[6])))
                .or_default()
                .push([hx(f[1]), hx(f[2]), hx(f[3]), hx(f[4])]);
        }
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let is_nan32 = |x: u32| (x & 0x7F80_0000) == 0x7F80_0000 && (x & 0x007F_FFFF) != 0;
        let is_nan16 = |x: u32| (x & 0x7C00) == 0x7C00 && (x & 0x03FF) != 0;
        let mut total = 0usize;
        let mut matched = 0usize;
        let mut nan_class = 0usize;
        let mut bad = Vec::new();
        for ((op, ops, opshi), cases) in &by_group {
            let opcode = match op.as_str() {
                "v_fma_mix_f32" => 0x020u32,
                "v_fma_mixlo_f16" => 0x021,
                "v_fma_mixhi_f16" => 0x022,
                other => panic!("unknown mix op {other}"),
            };
            // v0 is the destination and starts as the case's seed (v4).
            let body = vec![
                0x7E00_0304, // v_mov_b32 v0, v4
                0xCC00_0000 | opcode << 16 | (ops << 11) | ((opshi >> 2) << 14),
                0x101 | 0x102 << 9 | 0x103 << 18 | ((opshi & 3) << 27),
            ];
            let shader = build_valu_cs(&body);
            let got = run(&host, &shader, cases, None).expect("run");
            let fits = |g: u32, w: u32| -> bool {
                if op == "v_fma_mix_f32" {
                    g == w || (is_nan32(g) && is_nan32(w))
                } else if op == "v_fma_mixhi_f16" {
                    (g & 0xFFFF) == (w & 0xFFFF)
                        && ((g & 0xFFFF_0000) == (w & 0xFFFF_0000)
                            || (is_nan16(g >> 16) && is_nan16(w >> 16)))
                } else {
                    (g & 0xFFFF_0000) == (w & 0xFFFF_0000)
                        && ((g & 0xFFFF) == (w & 0xFFFF)
                            || (is_nan16(g & 0xFFFF) && is_nan16(w & 0xFFFF)))
                }
            };
            for (i, &[a, b, c, seed]) in cases.iter().enumerate() {
                let (w0, w1) = *expected
                    .get(&(op.clone(), a, b, c, seed, *ops, *opshi))
                    .unwrap_or_else(|| panic!("no oracle result for {op} {a:08x} {b:08x} {c:08x} {seed:08x}"));
                total += 1;
                let g = got[i];
                // The host may flush denormals (D3D12's default), so either the
                // preserving or the flushing oracle result counts.
                if g == w0 || g == w1 {
                    matched += 1;
                } else if fits(g, w0) || fits(g, w1) {
                    nan_class += 1;
                } else if bad.len() < 20 {
                    bad.push(format!(
                        "{op} ops={ops} opshi={opshi} A={a:08x} B={b:08x} C={c:08x} seed={seed:08x}: gpu={g:08x} want={w0:08x}/{w1:08x}"
                    ));
                }
            }
        }
        eprintln!("MIX batch: {matched} bit-exact, {nan_class} NaN-class, {} bad, {total} total", bad.len());
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    /// Scheduling hints must not change a program's arithmetic result. Each
    /// hint is inserted before `s_add_u32 s6, s0, s1` and the same cases are
    /// compared with the hint-free program. This checks larp's `DROPPED`
    /// treatment of the hints; it does not model memory-ordering semantics.
    #[cfg(feature = "difftest")]
    #[test]
    fn hint_batch_is_transparent() {
        let vals = [
            0x3FC00000u32, 0xBF800000, 0x00000000, 0x80000000, 0x7FC00000, 0xFFC00000,
            0x7F800001, 0x00001C04, 0x00000001, 0xFFFFFFFF, 0x7F800000, 0x7F7FFFFF,
        ];
        let cases: Vec<[u32; 4]> = vals.iter().map(|&a| [a, 0x3FC00000, 0, 0]).collect();
        let host = device(false).expect("a D3D12 device");
        let base = build_valu_cs(&[0x8006_0100, 0x7E00_0206]); // s_add s6,s0,s1; v_mov v0,s6
        let want = run(&host, &base, &cases, None).expect("baseline");
        for hint in [0xBF8C_0000u32, 0xBFA1_0001, 0xBF8F_0001, 0xBFA3_0000, 0xBFA3_1010] {
            let shader = build_valu_cs(&[hint, 0x8006_0100, 0x7E00_0206]);
            let got = run(&host, &shader, &cases, None).expect("hint");
            assert_eq!(got, want, "hint {hint:08x} changed the result");
        }
        eprintln!("hint batch: 5 hints x {} cases transparent", cases.len());
    }

    /// Minimal scalar memory test: store A to the host-bound buffer, load it
    /// back with `s_load_dwordx4`, and export the loaded dword. The expected
    /// value is the host-provided A, not an ISA oracle; this checks the
    /// descriptor/offset lowering and the load/store path.
    #[cfg(feature = "difftest")]
    #[ignore = "UAV table descriptor: larp rejects a descriptor address read as data; real SMEM needs a CBV/SRV binding"]
    #[test]
    fn s_load_dwordx4_reads_the_buffer() {
        let vals = [
            0x3FC00000u32, 0xBF800000, 0x00000000, 0x80000000, 0x7FC00000, 0xFFC00000,
            0x7F800001, 0x00001C04, 0x00000001, 0xFFFFFFFF, 0x7F800000, 0x7F7FFFFF,
        ];
        let cases: Vec<[u32; 4]> = vals.iter().map(|&a| [a, 0, 0, 0]).collect();
        let body = [
            0x7E02_0200,             // v_mov_b32 v1, s0
            0xE070_0000, 0x8002_0100, // buffer_store_dword v1, off, s[8:11], 0
            0xF408_0304, 0xFA00_0000, // s_load_dwordx4 s[12:15], s[8:9], 0
            0x7E00_020C,             // v_mov_b32 v0, s12
        ];
        let shader = build_valu_cs(&body);
        let host = device(false).expect("a D3D12 device");
        let got = run(&host, &shader, &cases, None).expect("run");
        assert_eq!(got, vals, "s_load_dwordx4 did not return the stored dword");
        eprintln!("s_load_dwordx4: {} cases read back", cases.len());
    }

    /// MUBUF loads from the host-bound buffer: store A, load it with
    /// `buffer_load_dword{,x2,x4}`, and export the loaded dword. Same
    /// host-buffer reference as the scalar-load test; checks the descriptor,
    /// offset and vector-data lowering.
    #[cfg(feature = "difftest")]
    #[test]
    fn buffer_load_dword_variants_read_the_buffer() {
        let vals = [
            0x3FC00000u32, 0xBF800000, 0x00000000, 0x80000000, 0x7FC00000, 0xFFC00000,
            0x7F800001, 0x00001C04, 0x00000001, 0xFFFFFFFF, 0x7F800000, 0x7F7FFFFF,
        ];
        let cases: Vec<[u32; 4]> = vals.iter().map(|&a| [a, 0, 0, 0]).collect();
        let bodies: [(&str, Vec<u32>); 4] = [
            (
                "buffer_load_dword",
                vec![0x7E02_0200, 0xE070_0000, 0x8002_0100, 0xE030_0000, 0x8002_0000],
            ),
            (
                "buffer_load_dwordx2",
                vec![0x7E02_0200, 0xE070_0000, 0x8002_0100, 0xE034_0000, 0x8002_0000],
            ),
            (
                "buffer_load_dwordx3",
                vec![0x7E02_0200, 0xE070_0000, 0x8002_0100, 0xE03C_0000, 0x8002_0000],
            ),
            (
                "buffer_load_dwordx4",
                vec![0x7E02_0200, 0xE070_0000, 0x8002_0100, 0xE038_0000, 0x8002_0000],
            ),
        ];
        let host = device(false).expect("a D3D12 device");
        for (name, body) in bodies {
            let shader = build_valu_cs(&body);
            let got = run(&host, &shader, &cases, None).expect("run");
            assert_eq!(got, vals, "{name} did not return the stored dword");
        }
        eprintln!("buffer_load_dword/x2/x4: {} cases read back", cases.len());
    }

    /// A compute program whose SMEM loads read the cases' source words: table
    /// entry 0 is the output buffer, entry 1 (console dwords 8..15) the source,
    /// bound by [`run_with_source`]. `s_load_dwordx4` takes both descriptors out
    /// of the table, `s_lshl_b32 s5, s0, shift` is the case's byte offset,
    /// `load` reads the source through entry 1's descriptor, and `v0` (dword
    /// `select` of it) is stored through entry 0's.
    #[cfg(feature = "difftest")]
    fn smem_source_cs(source_desc: &[u32], extra: &[u32], select: u8) -> HostShader {
        let mut words = vec![s_mov_b32(5, 0x80)]; // the table address's high half
        words.extend_from_slice(&s_load_dwordx4(8, 4)); // output descriptor, entry 0
        words.extend_from_slice(source_desc); // source descriptor, entry 1 (console dword 8)
        words.extend_from_slice(extra);
        words.push(vop1(0x001, 0, sgpr(select)));
        words.extend_from_slice(&buffer_store_dword(0, 8, 0));
        words.push(S_ENDPGM);
        build_cs_parts(
            words,
            1,
            vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            vec![
                UsedResource { kind: ResourceType::Uav, root: RootType::Table, table_offset_dwords: 0, lower_bound: 0, stride: 0, dwords: 4, user_data: 4, slot: 1 },
                UsedResource { kind: ResourceType::Srv, root: RootType::Table, table_offset_dwords: 8, lower_bound: 0, stride: 0, dwords: 4, user_data: 4, slot: 1 },
            ],
            StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [1, 1, 1] }),
        )
    }

    /// SMEM `s_buffer_load_dword` through a table descriptor: each case reads
    /// the source word at its own byte offset (root constant `s0` << 2).
    #[cfg(feature = "difftest")]
    #[test]
    fn s_buffer_load_dword_reads_the_buffer() {
        let vals = [
            0x3FC00000u32, 0xBF800000, 0x00000000, 0x80000000, 0x7FC00000, 0xFFC00000,
            0x7F800001, 0x00001C04, 0x00000001, 0xFFFFFFFF, 0x7F800000, 0x7F7FFFFF,
        ];
        let cases: Vec<[u32; 4]> = (0..vals.len() as u32).map(|i| [i, 0, 0, 0]).collect();
        let load = s_buffer_load_dword(16, 12, 5);
        let extra = [0x8F05_8200, load[0], load[1]]; // s_lshl s5,s0,2; s_buffer_load_dword s16
        let shader = smem_source_cs(&s_load_dwordx4_off(12, 4, 32), &extra, 16);
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let got = run_with_source(&host, &shader, &cases, None, &vals).expect("run");
        assert_eq!(got, vals, "s_buffer_load_dword did not return the source dword");
        eprintln!("s_buffer_load_dword: {} cases read back", cases.len());
    }

    /// SMEM `s_buffer_load_dwordx4` through a table descriptor: each case reads
    /// four source words, one per run of `select` (0..3).
    #[cfg(feature = "difftest")]
    #[test]
    fn s_buffer_load_dwordx4_reads_the_buffer() {
        let vals = [
            0x3FC00000u32, 0xBF800000, 0x00000000, 0x80000000, 0x7FC00000, 0xFFC00000,
            0x7F800001, 0x00001C04, 0x00000001, 0xFFFFFFFF, 0x7F800000, 0x7F7FFFFF,
            0x7F800001, 0x00000000, 0x80000000, 0x3FC00000,
        ];
        let cases: Vec<[u32; 4]> = (0..4u32).map(|i| [i, 0, 0, 0]).collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        for k in 0..4u8 {
            let load = s_buffer_load_dwordx4(16, 12, 5);
            let extra = [0x8F05_8400, load[0], load[1]]; // s_lshl s5,s0,4; s_buffer_load_dwordx4
            let shader = smem_source_cs(&s_load_dwordx4_off(12, 4, 32), &extra, 16 + k);
            let got = run_with_source(&host, &shader, &cases, None, &vals).expect("run");
            let want: Vec<u32> = (0..4).map(|i| vals[4 * i + k as usize]).collect();
            assert_eq!(got, want, "s_buffer_load_dwordx4 dword {k}");
        }
        eprintln!("s_buffer_load_dwordx4: 4 dwords x {} cases read back", cases.len());
    }

    /// `n` distinct source words for the SMEM width tests.
    #[cfg(feature = "difftest")]
    fn smem_words(n: usize) -> Vec<u32> {
        (0..n as u32).map(|i| 0x3F80_0000u32.wrapping_add(i.wrapping_mul(0x0001_0001))).collect()
    }

    /// SMEM `s_load_dwordx8` of the source descriptor: its first four dwords
    /// are still the buffer, and `s_buffer_load_dword` reads through them.
    #[cfg(feature = "difftest")]
    #[test]
    fn s_load_dwordx8_descriptor_reads_the_buffer() {
        let vals = smem_words(12);
        let cases: Vec<[u32; 4]> = (0..12u32).map(|i| [i, 0, 0, 0]).collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let load = s_buffer_load_dword(24, 16, 5);
        let extra = [0x8F05_8200, load[0], load[1]]; // s_lshl s5,s0,2; s_buffer_load_dword s24
        let shader = smem_source_cs(&s_load_wide_off(3, 16, 4, 32), &extra, 24);
        let got = run_with_source(&host, &shader, &cases, None, &vals).expect("run");
        assert_eq!(got, vals, "s_load_dwordx8 descriptor did not read the source");
        eprintln!("s_load_dwordx8 descriptor: {} cases read back", cases.len());
    }

    /// SMEM `s_load_dwordx16` of the source descriptor (entries 1 and 2).
    #[cfg(feature = "difftest")]
    #[test]
    fn s_load_dwordx16_descriptor_reads_the_buffer() {
        let vals = smem_words(12);
        let cases: Vec<[u32; 4]> = (0..12u32).map(|i| [i, 0, 0, 0]).collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let load = s_buffer_load_dword(32, 16, 5);
        let extra = [0x8F05_8200, load[0], load[1]]; // s_lshl s5,s0,2; s_buffer_load_dword s32
        let shader = smem_source_cs(&s_load_wide_off(4, 16, 4, 32), &extra, 32);
        let got = run_with_source(&host, &shader, &cases, None, &vals).expect("run");
        assert_eq!(got, vals, "s_load_dwordx16 descriptor did not read the source");
        eprintln!("s_load_dwordx16 descriptor: {} cases read back", cases.len());
    }

    /// SMEM `s_buffer_load_dwordx2`: two source words per case, one per run
    /// of `select` (0..1).
    #[cfg(feature = "difftest")]
    #[test]
    fn s_buffer_load_dwordx2_reads_the_buffer() {
        let vals = smem_words(12);
        let cases: Vec<[u32; 4]> = (0..6u32).map(|i| [i, 0, 0, 0]).collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        for k in 0..2u8 {
            let load = s_buffer_load_wide(9, 16, 12, 5);
            let extra = [0x8F05_8300, load[0], load[1]]; // s_lshl s5,s0,3; s_buffer_load_dwordx2
            let shader = smem_source_cs(&s_load_dwordx4_off(12, 4, 32), &extra, 16 + k);
            let got = run_with_source(&host, &shader, &cases, None, &vals).expect("run");
            let want: Vec<u32> = (0..6).map(|i| vals[2 * i + k as usize]).collect();
            assert_eq!(got, want, "s_buffer_load_dwordx2 dword {k}");
        }
        eprintln!("s_buffer_load_dwordx2: 2 dwords x {} cases read back", cases.len());
    }

    /// SMEM `s_buffer_load_dwordx8`: eight source words per case.
    #[cfg(feature = "difftest")]
    #[test]
    fn s_buffer_load_dwordx8_reads_the_buffer() {
        let vals = smem_words(24);
        let cases: Vec<[u32; 4]> = (0..3u32).map(|i| [i, 0, 0, 0]).collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        for k in 0..8u8 {
            let load = s_buffer_load_wide(11, 16, 12, 5);
            let extra = [0x8F05_8500, load[0], load[1]]; // s_lshl s5,s0,5; s_buffer_load_dwordx8
            let shader = smem_source_cs(&s_load_dwordx4_off(12, 4, 32), &extra, 16 + k);
            let got = run_with_source(&host, &shader, &cases, None, &vals).expect("run");
            let want: Vec<u32> = (0..3).map(|i| vals[8 * i + k as usize]).collect();
            assert_eq!(got, want, "s_buffer_load_dwordx8 dword {k}");
        }
        eprintln!("s_buffer_load_dwordx8: 8 dwords x {} cases read back", cases.len());
    }

    /// SMEM `s_buffer_load_dwordx16`: sixteen source words per case.
    #[cfg(feature = "difftest")]
    #[test]
    fn s_buffer_load_dwordx16_reads_the_buffer() {
        let vals = smem_words(32);
        let cases: Vec<[u32; 4]> = (0..2u32).map(|i| [i, 0, 0, 0]).collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        for k in 0..16u8 {
            let load = s_buffer_load_wide(12, 16, 12, 5);
            let extra = [0x8F05_8600, load[0], load[1]]; // s_lshl s5,s0,6; s_buffer_load_dwordx16
            let shader = smem_source_cs(&s_load_dwordx4_off(12, 4, 32), &extra, 16 + k);
            let got = run_with_source(&host, &shader, &cases, None, &vals).expect("run");
            let want: Vec<u32> = (0..2).map(|i| vals[16 * i + k as usize]).collect();
            assert_eq!(got, want, "s_buffer_load_dwordx16 dword {k}");
        }
        eprintln!("s_buffer_load_dwordx16: 16 dwords x {} cases read back", cases.len());
    }

    /// `width`鑴砢height` texels with distinct channels, row major (`y` rows).
    /// Branch batch: `s_branch`, `s_cbranch_scc0/scc1` and `s_cbranch_vccz`
    /// each pick one of two moves; the stored value says which.
    /// (`s_cbranch_execz` is absent: in a compute program larp's mask ballot
    /// refuses the EXEC masks it can be written from.)
    #[cfg(feature = "difftest")]
    #[test]
    fn branch_batch_selects_the_right_path() {
        let cases: Vec<[u32; 4]> = [
            (0u32, 0u32),
            (1, 0),
            (5, 5),
            (5, 6),
            (0xFFFF_FFFF, 0xFFFF_FFFF),
            (0, 0x8000_0000),
            (7, 7),
            (7, 8),
            (0x1234_5678, 0x1234_5678),
            (0x1234_5678, 0x1234_5679),
            (1, 1),
            (2, 1),
        ]
        .map(|(a, b)| [a, b, 0, 0])
        .to_vec();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mov = |v: u32| 0xBE86_0380 | v; // s_mov_b32 s6, v (inline 128+v)
        let cmp = 0xBF06_0100u32; // s_cmp_eq_u32 s0, s1
        let vmov = 0x7E00_0206u32; // v_mov_b32 v0, s6
        let equal = |c: &[u32; 4]| c[0] == c[1];

        // s_branch skips the second move.
        let body = vec![mov(1), 0xBF82_0001, mov(2), vmov];
        let got = run(&host, &build_valu_cs(&body), &cases, None).expect("s_branch");
        assert!(got.iter().all(|&x| x == 1), "s_branch: {got:08x?}");

        // s_cbranch_scc0: SCC=0 (not equal) takes the second move.
        let body = vec![cmp, 0xBF84_0002, mov(1), 0xBF82_0001, mov(2), vmov];
        let got = run(&host, &build_valu_cs(&body), &cases, None).expect("scc0");
        let want: Vec<u32> = cases.iter().map(|c| if equal(c) { 1 } else { 2 }).collect();
        assert_eq!(got, want, "s_cbranch_scc0");

        // s_cbranch_scc1: the equal path takes the second move.
        let body = vec![cmp, 0xBF85_0002, mov(1), 0xBF82_0001, mov(2), vmov];
        let got = run(&host, &build_valu_cs(&body), &cases, None).expect("scc1");
        let want: Vec<u32> = cases.iter().map(|c| if equal(c) { 2 } else { 1 }).collect();
        assert_eq!(got, want, "s_cbranch_scc1");

        // v_cmp_eq_u32 vcc, v1, v2: VCC==0 (not equal) takes the second move.
        let body = vec![
            0x7D84_0501, // v_cmp_eq_u32 vcc, v1, v2
            0xBF86_0002, // s_cbranch_vccz
            mov(1),
            0xBF82_0001,
            mov(2),
            vmov,
        ];
        let got = run(&host, &build_cs_with(&body, false, [32, 1, 1], false, true), &cases, None)
            .expect("vccz");
        let want: Vec<u32> = cases.iter().map(|c| if equal(c) { 1 } else { 2 }).collect();
        assert_eq!(got, want, "s_cbranch_vccz");

        eprintln!("branch batch: 4 programs x {} cases", cases.len());
    }

    /// EXEC mask ops on the GPU: `s_and_saveexec_b32/b64` narrows EXEC to the
    /// lanes a `v_cmp` selected, `s_or_saveexec_b64` unions two such masks,
    /// and `s_cbranch_execz` picks the path when nothing is left. The program
    /// first stores the sentinel 9 with every lane, then in the fall-through
    /// path stores 1; when the branch is taken no lane is left, so dword 0
    /// keeps the sentinel (the saved mask is never read back as data, which
    /// larp refuses). Cases compare uniformly. The wave64 programs run with 32
    /// threads and `(a==b)`: VCC holds only the present lanes.
    #[cfg(feature = "difftest")]
    #[test]
    fn exec_mask_batch_follows_saveexec_and_execz() {
        let cases: Vec<[u32; 4]> = [
            (0u32, 0u32, 1u32, 1u32),
            (5, 5, 5, 5),
            (5, 6, 1, 1),
            (0, 1, 2, 2),
            (0xFFFF_FFFF, 0xFFFF_FFFF, 0, 0),
            (7, 8, 7, 8),
            (1, 1, 2, 3),
            (9, 10, 0, 0),
            (9, 10, 0, 5),
        ]
        .map(|(a, b, c, d)| [a, b, c, d])
        .to_vec();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mov = |v: u32| 0xBE86_0380 | v; // s_mov_b32 s6, v (inline 128+v)
        let vmov = 0x7E00_0206u32; // v_mov_b32 v0, s6
        let cmp12 = 0x7D84_0501u32; // v_cmp_eq_u32 vcc, v1, v2
        let cmp34 = 0x7D84_0903u32; // v_cmp_eq_u32 vcc, v3, v4
        // Sentinel 9 under every lane, then `ops` narrow (or union) EXEC, then
        // the branch skips the 1 under EXEC=0 (4 dwords over the fall-through
        // path).
        let prologue = |ops: &[u32]| {
            let mut b = vec![mov(9), vmov];
            b.extend_from_slice(&buffer_store_dword(0, 8, 0));
            b.push(cmp12);
            b.extend_from_slice(ops);
            b.push(s_cbranch_execz(4));
            b.push(mov(1));
            b.push(vmov);
            b.extend_from_slice(&buffer_store_dword(0, 8, 0));
            b
        };
        let run_body = |body: Vec<u32>, threads: [u32; 3], wave64: bool| {
            run(&host, &build_cs_with(&body, false, threads, wave64, true), &cases, None)
        };

        let got = run_body(prologue(&[s_and_saveexec_vcc(20)]), [32, 1, 1], false)
            .expect("and_saveexec_b32");
        let want: Vec<u32> = cases.iter().map(|c| if c[0] == c[1] { 1 } else { 9 }).collect();
        assert_eq!(got, want, "s_and_saveexec_b32 + s_cbranch_execz");

        let got = run_body(prologue(&[s_and_saveexec_vcc64(20)]), [32, 1, 1], true)
            .expect("and_saveexec_b64");
        assert_eq!(got, want, "s_and_saveexec_b64 + s_cbranch_execz");

        // s_or_saveexec_b64 s21, vcc after the first narrow: the union of the
        // two comparisons. Empty only when the first mask was empty.
        let or_saveexec64 = 0xBE80_0000u32 | 21 << 16 | 0x25 << 8 | VCC_LO;
        let got = run_body(
            prologue(&[s_and_saveexec_vcc64(20), cmp34, or_saveexec64]),
            [32, 1, 1],
            true,
        )
        .expect("or_saveexec_b64");
        assert_eq!(got, want, "s_or_saveexec_b64 + s_cbranch_execz");

        // s_andn2_wrexec_b32 sets EXEC = S & ~EXEC (S is the source, not the
        // mask that survives): after the compare narrowed EXEC, any nonzero S
        // outside it keeps the wave.
        let wenable: Vec<u32> =
            cases.iter().map(|c| if c[0] != c[1] && c[2] != 0 { 1 } else { 9 }).collect();
        let wrexec32 = 0xBE80_0000u32 | 24 << 16 | 0x47 << 8 | 2; // s_andn2_wrexec_b32 s24, s2
        let mut wbody = vec![0xBE86_0389u32, 0x7E00_0206];
        wbody.extend_from_slice(&buffer_store_dword(0, 8, 0));
        wbody.extend_from_slice(&[0x7DA4_0501, wrexec32, s_cbranch_execz(4), 0xBE86_0381, 0x7E00_0206]);
        wbody.extend_from_slice(&buffer_store_dword(0, 8, 0));
        let got = run_body(wbody, [32, 1, 1], false).expect("andn2_wrexec_b32");
        assert_eq!(got, wenable, "s_andn2_wrexec_b32 + s_cbranch_execz");

        eprintln!("exec mask batch: 4 programs x {} cases", cases.len());
    }

    /// `s_andn2_wrexec_b64` in the shape the corpus uses: both register fields
    /// name the mask pair (`s6, s6`), EXEC becomes S & ~EXEC. With S all ones
    /// and EXEC full this empties EXEC, so the branch skips the 1 and the
    /// sentinel 9 stays. A mask that leaves lanes alive needs a 64-lane host
    /// wave (this device's maximum is 32), so only the emptying path runs
    /// here.
    #[cfg(feature = "difftest")]
    #[test]
    fn s_andn2_wrexec_b64_zeroes_exec_for_a_full_mask() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut body = vec![
            0xBE86_0389u32, // s_mov_b32 s6, 9 (sentinel)
            0x7E00_0206,    // v_mov_b32 v0, s6
        ];
        body.extend_from_slice(&buffer_store_dword(0, 8, 0));
        body.extend_from_slice(&[
            0xBE86_03C1, // s_mov_b32 s6, -1
            0xBE87_03C1, // s_mov_b32 s7, -1
            0xBE94_2406, // s_and_saveexec_b64 s[20:21], s[6:7] (EXEC stays full)
            0xBE86_3A06, // s_andn2_wrexec_b64 s6, s6 -> EXEC empty
            s_cbranch_execz(4),
            0xBE86_0381, // s_mov_b32 s6, 1
            0x7E00_0206, // v_mov_b32 v0, s6
        ]);
        body.extend_from_slice(&buffer_store_dword(0, 8, 0));
        let shader = build_cs_with(&body, false, [32, 1, 1], true, true);
        let got = run(&host, &shader, &[[0, 0, 0, 0]], None).expect("andn2_wrexec_b64");
        assert_eq!(got, [9], "s_andn2_wrexec_b64 + s_cbranch_execz");
        eprintln!("s_andn2_wrexec_b64: full mask empties EXEC");
    }

    /// `s_flbit_i32_b64`, `s_cmovk_i32` and `s_bitreplicate_b64_b32` against
    /// their models: the first set bit from the top of the pair (-1 for
    /// zero), the immediate conditional on SCC, and the source word in both
    /// dwords of the pair.
    #[cfg(feature = "difftest")]
    #[test]
    fn scalar_b64_and_immediate_ops_match_their_models() {
        let cases: Vec<[u32; 4]> = [
            (0u32, 0u32, 0x1234_5678u32, 0),
            (0, 1, 0xFFFF_FFFF, 0),
            (1, 0, 0x8000_0000, 0),
            (0x8000_0000, 0x8000_0000, 0x0000_0001, 0),
            (0xFFFF_FFFF, 0x7FFF_FFFF, 0xAAAA_AAAA, 0),
            (0x0000_1000, 0, 0x5555_5555, 0),
            (0, 0x4000_0000, 0, 0),
        ]
        .map(|(a, b, c, d)| [a, b, c, d])
        .to_vec();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let run_of = |body: Vec<u32>| {
            run(&host, &build_cs_with(&body, false, [1, 1, 1], false, true), &cases, None)
                .expect("run")
        };

        // s_flbit_i32_b64 s6, s[0:1]; v_mov v0, s6
        let got = run_of(vec![0xBE86_1600, 0x7E00_0206]);
        for (i, &c) in cases.iter().enumerate() {
            let x = u64::from(c[0]) | u64::from(c[1]) << 32;
            let want = if x == 0 { u32::MAX } else { x.leading_zeros() };
            assert_eq!(got[i], want, "s_flbit_i32_b64 case {i}: {x:#018x}");
        }

        // s_mov s6, 33; s_cmp_eq_i32 s0, s1; s_cmovk_i32 s6, -100; v_mov v0, s6
        let got = run_of(vec![0xBE86_03A1, 0xBF00_0100, 0xB106_FF9C, 0x7E00_0206]);
        for (i, &c) in cases.iter().enumerate() {
            let want = if c[0] == c[1] { 0xFFFF_FF9C } else { 33 };
            assert_eq!(got[i], want, "s_cmovk_i32 case {i}");
        }

        // s_bitreplicate_b64_b32 s[6:7], s2; v_mov v0, s6 (then s7)
        let low = run_of(vec![0xBE86_3B02, 0x7E00_0206]);
        let high = run_of(vec![0xBE86_3B02, 0x7E00_0207]);
        for (i, &c) in cases.iter().enumerate() {
            assert_eq!(low[i], c[2], "s_bitreplicate low case {i}");
            assert_eq!(high[i], c[2], "s_bitreplicate high case {i}");
        }
        eprintln!("flbit_b64/cmovk/bitreplicate: {} cases", cases.len());
    }

    /// `v_cvt_pk_u16_u32` (saturate each source to 16 bits, pack) and
    /// `v_cvt_pknorm_i16_f32` (the vendor recompiler's model: clamp to
    /// [-1, 1], NaN as 0, times 32767, rounded, two's complement) against
    /// that model.
    #[cfg(feature = "difftest")]
    #[test]
    fn v_cvt_pk_conversions_match_their_models() {
        let vals = [
            0x0000_0000u32, 0x8000_0000, 0x3F80_0000, 0xBF80_0000, 0x3F00_0000,
            0xBF00_0000, 0x4000_0000, 0xC000_0000, 0x7FC0_0000, 0x7F80_0000,
            0xFF80_0000, 0x7F7F_FFFF, 0x0000_0001, 0x3E80_0000, 0x3F7F_FFFF,
            0xBF7F_FFFF,
        ];
        let cases: Vec<[u32; 4]> = vals
            .iter()
            .flat_map(|&a| vals.iter().map(move |&b| [a, b, 0, 0]))
            .collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let run_of = |word0: u32| {
            let body = vec![
                vop1(0x001, 1, sgpr(0)),
                vop1(0x001, 2, sgpr(1)),
                word0, // v_cvt_pk_* v0, v1, v2
                0x0002_0501,
            ];
            run(&host, &build_cs_with(&body, false, [1, 1, 1], false, true), &cases, None)
                .expect("run")
        };
        let snorm = |f: u32| -> u32 {
            let x = f32::from_bits(f);
            let y = if x.is_nan() { 0.0 } else { x.clamp(-1.0, 1.0) };
            ((y * 32767.0).round() as i32 as u32) & 0xFFFF
        };
        let u16s = run_of(0xD76A_0000);
        let norms = run_of(0xD768_0000);
        for (i, &c) in cases.iter().enumerate() {
            let want = c[0].min(0xFFFF) | c[1].min(0xFFFF) << 16;
            assert_eq!(u16s[i], want, "v_cvt_pk_u16_u32 case {i}: {c:08x?}");
            let want = snorm(c[0]) | snorm(c[1]) << 16;
            assert_eq!(norms[i], want, "v_cvt_pknorm_i16_f32 case {i}: {c:08x?}");
        }
        eprintln!("v_cvt_pk conversions: {} cases", cases.len());
    }

    /// `v_cmpx_ne_i64` (a VOPC-encoded 64-bit compare in the corpus):
    /// EXEC keeps the lanes whose scalar pair differs from the vector pair.
    /// The program's sentinel stays 9 when the compare empties EXEC.
    #[cfg(feature = "difftest")]
    #[test]
    fn v_cmpx_ne_i64_compares_the_pairs() {
        let cases: Vec<[u32; 4]> = [
            (0u32, 0u32, 0u32, 0u32),
            (0, 0, 1, 0),
            (1, 1, 1, 1),
            (0xFFFF_FFFF, 0, 0xFFFF_FFFF, 0),
            (0, 0, 0, 1),
            (0xFFFF_FFFF, 0xFFFF_FFFF, 0xFFFF_FFFF, 0xFFFF_FFFF),
            (0x8000_0000, 0x7FFF_FFFF, 0x8000_0000, 0x7FFF_FFFF),
        ]
        .map(|(a, b, c, d)| [a, b, c, d])
        .to_vec();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut body = vec![
            0xBE86_0389u32, // s_mov_b32 s6, 9 (sentinel)
            0x7E00_0206,    // v_mov_b32 v0, s6
        ];
        body.extend_from_slice(&buffer_store_dword(0, 8, 0));
        body.extend_from_slice(&[
            0xBE8C_0300, // s_mov_b32 s12, s0
            0xBE8D_0301, // s_mov_b32 s13, s1
            vop1(0x001, 4, sgpr(2)), // v4 = c
            vop1(0x001, 5, sgpr(3)), // v5 = d
            0x7D6A_080C, // v_cmpx_ne_i64 s[12:13], v[4:5]
            s_cbranch_execz(4),
            0xBE86_0381, // s_mov_b32 s6, 1
            0x7E00_0206, // v_mov_b32 v0, s6
        ]);
        body.extend_from_slice(&buffer_store_dword(0, 8, 0));
        let got = run(&host, &build_cs_with(&body, false, [1, 1, 1], false, true), &cases, None)
            .expect("run");
        for (i, &c) in cases.iter().enumerate() {
            let a = u64::from(c[0]) | u64::from(c[1]) << 32;
            let b = u64::from(c[2]) | u64::from(c[3]) << 32;
            let want = if a != b { 1 } else { 9 };
            assert_eq!(got[i], want, "v_cmpx_ne_i64 case {i}: {a:#x} vs {b:#x}");
        }
        eprintln!("v_cmpx_ne_i64: {} cases", cases.len());
    }

    /// LDS round trip: `ds_write_b32` stores the case's word at LDS[0] and
    /// `ds_read_b32` reads it back (one thread, same address).
    #[cfg(feature = "difftest")]
    #[test]
    fn ds_read_write_roundtrip() {
        let vals = [
            0x3FC00000u32, 0xBF800000, 0x00000000, 0x80000000, 0x7FC00000, 0xFFC00000,
            0x7F800001, 0x00001C04, 0x00000001, 0xFFFFFFFF, 0x7F800000, 0x7F7FFFFF,
        ];
        let cases: Vec<[u32; 4]> = vals.iter().map(|&a| [a, 0, 0, 0]).collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        // v0 = 0 (address); ds_write_b32 v0, v1; ds_read_b32 v0, v0.
        let body = vec![
            vop1(0x001, 0, 0x80), // v_mov_b32 v0, 0 (inline 0)
            0xD834_0000,          // ds_write_b32 v0, v1, offset 0
            0x0000_0100,
            0xD8D8_0000, // ds_read_b32 v0, v0, offset 0
            0x0000_0000,
        ];
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        for i in 0..4u8 {
            words.push(vop1(0x001, i + 1, sgpr(i)));
        }
        words.extend(body);
        words.extend_from_slice(&buffer_store_dword(0, 8, 0));
        words.push(S_ENDPGM);
        let shader = build_cs_parts(
            words,
            8,
            vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            vec![image_used(ResourceType::Uav, 0, 4)],
            // 512 bytes of LDS (one granule): `rsrc2` bits 15..23.
            StageIo::Cs(ComputeIo { rsrc2: (5 << 1) | (1 << 15), threads: [1, 1, 1] }),
        );
        let got = run(&host, &shader, &cases, None).expect("run");
        assert_eq!(got, vals, "ds_write/ds_read did not round-trip");
        eprintln!("ds_read/write_b32: {} cases", cases.len());
    }

    /// A [`ds_read_write_roundtrip`]-style program with `update` as the
    /// read-modify-write opcode word: write A to LDS[0], update with B, read
    /// back. The expected word is `want(A, B)`.
    #[cfg(feature = "difftest")]
    fn ds_update_matches(want: impl Fn(u32, u32) -> u32, update: u32, name: &str) {
        let vals = [
            0x00000000u32, 0xFFFFFFFF, 0x80000000, 0x7FFFFFFF, 0x0000FFFF,
            0xFFFF0000, 0xAAAAAAAA, 0x55555555, 0x01234567, 0x89ABCDEF,
        ];
        let cases: Vec<[u32; 4]> = vals
            .iter()
            .flat_map(|&a| vals.iter().map(move |&b| [a, b, 0, 0]))
            .collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        for i in 0..4u8 {
            words.push(vop1(0x001, i + 1, sgpr(i)));
        }
        words.extend([
            vop1(0x001, 0, 0x80), // v_mov_b32 v0, 0 (address)
            0xD834_0000,          // ds_write_b32 v0, v1, offset 0
            0x0000_0100,
            update, // read-modify-write v0, v2
            0x0000_0200,
            0xD8D8_0000, // ds_read_b32 v0, v0
            0x0000_0000,
        ]);
        words.extend_from_slice(&buffer_store_dword(0, 8, 0));
        words.push(S_ENDPGM);
        let shader = build_cs_parts(
            words,
            8,
            vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            vec![image_used(ResourceType::Uav, 0, 4)],
            StageIo::Cs(ComputeIo { rsrc2: (5 << 1) | (1 << 15), threads: [1, 1, 1] }),
        );
        let got = run(&host, &shader, &cases, None).expect("run");
        for (i, &c) in cases.iter().enumerate() {
            assert_eq!(got[i], want(c[0], c[1]), "{name} case {i}: {c:?}");
        }
        eprintln!("{name}: {} cases", cases.len());
    }

    #[cfg(feature = "difftest")]
    #[test]
    fn ds_add_u32_updates_the_value() {
        ds_update_matches(u32::wrapping_add, 0xD800_0000, "ds_add_u32");
    }

    #[cfg(feature = "difftest")]
    #[test]
    fn ds_or_u32_updates_the_value() {
        ds_update_matches(|a, b| a | b, 0xD828_0000, "ds_or_u32");
    }

    #[cfg(feature = "difftest")]
    #[test]
    fn ds_max_and_u32_update_the_value() {
        ds_update_matches(|a, b| a.max(b), 0xD820_0000, "ds_max_u32");
        ds_update_matches(|a, b| a & b, 0xD824_0000, "ds_and_b32");
    }

    /// `ds_write2_b32` at offsets 0/4, then `ds_read2_b32` with the same
    /// offsets: the pair comes back in v0/v1, stored as two separate programs.
    #[cfg(feature = "difftest")]
    #[test]
    fn ds_write2_read2_roundtrip() {
        let vals = [
            0x3FC00000u32, 0xBF800000, 0x00000000, 0x80000000, 0x7FC00000,
            0xFFC00000, 0x7F800001, 0x00001C04, 0xFFFFFFFF, 0x7F7FFFFF,
        ];
        let cases: Vec<[u32; 4]> = vals
            .iter()
            .flat_map(|&a| vals.iter().map(move |&b| [a, b, 0, 0]))
            .collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut out = Vec::new();
        for pick_second in [false, true] {
            let mut words = vec![s_mov_b32(5, 0x80)];
            words.extend_from_slice(&s_load_dwordx4(8, 4));
            for i in 0..4u8 {
                words.push(vop1(0x001, i + 1, sgpr(i)));
            }
            words.extend([
                vop1(0x001, 0, 0x80), // v_mov_b32 v0, 0 (address)
                0xD838_0400,          // ds_write2_b32 v0, v1, v2 (offsets 0, 4)
                0x0002_0100,
                0xD8DC_0400, // ds_read2_b32 v0, v0 (offsets 0, 4) -> v0, v1
                0x0000_0000,
            ]);
            if pick_second {
                words.push(vop1(0x001, 0, 0x101)); // v_mov_b32 v0, v1
            }
            words.extend_from_slice(&buffer_store_dword(0, 8, 0));
            words.push(S_ENDPGM);
            let shader = build_cs_parts(
                words,
                8,
                vec![
                    RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                    RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
                ],
                vec![image_used(ResourceType::Uav, 0, 4)],
                StageIo::Cs(ComputeIo { rsrc2: (5 << 1) | (1 << 15), threads: [1, 1, 1] }),
            );
            out.push(run(&host, &shader, &cases, None).expect("run"));
        }
        for (i, &c) in cases.iter().enumerate() {
            assert_eq!(out[0][i], c[0], "write2/read2 first word, case {i}");
            assert_eq!(out[1][i], c[1], "write2/read2 second word, case {i}");
        }
        eprintln!("ds_write2/read2_b32: {} cases", cases.len());
    }

    /// A compute program with the case words in v1..v4 and the target UAV in
    /// s8, whose `body` runs at LDS address 0.
    #[cfg(feature = "difftest")]
    fn ds_program(body: Vec<u32>, vgprs: u16) -> HostShader {
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        for i in 0..4u8 {
            words.push(vop1(0x001, i + 1, sgpr(i)));
        }
        words.extend(body);
        words.extend_from_slice(&buffer_store_dword(0, 8, 0));
        words.push(S_ENDPGM);
        build_cs_parts(
            words,
            vgprs,
            vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            vec![image_used(ResourceType::Uav, 0, 4)],
            StageIo::Cs(ComputeIo { rsrc2: (5 << 1) | (1 << 15), threads: [1, 1, 1] }),
        )
    }

    /// `ds_read_b64` returns the two words `ds_write2_b32` put at 0 and 4.
    #[cfg(feature = "difftest")]
    #[test]
    fn ds_read_b64_returns_the_pair() {
        let cases: Vec<[u32; 4]> = [
            (0x1111_1111u32, 0x2222_2222u32, 0, 0),
            (0xDEAD_BEEF, 0xCAFE_BABE, 0, 0),
            (0, 0xFFFF_FFFF, 0, 0),
            (0x8000_0000, 0x0000_0001, 0, 0),
        ]
        .map(|(a, b, c, d)| [a, b, c, d])
        .to_vec();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut out = Vec::new();
        for high in [false, true] {
            let mut body = vec![
                vop1(0x001, 0, 0x80), // v0 = 0 (address)
                0xD838_0100,          // ds_write2_b32 v0, v1, v2 (dwords 0, 1)
                0x0002_0100,
                0xD9D8_0000, // ds_read_b64 v[0:1], v0
                0x0000_0000,
            ];
            if high {
                body.push(vop1(0x001, 0, 0x101)); // v0 = v1
            }
            out.push(run(&host, &ds_program(body, 8), &cases, None).expect("run"));
        }
        for (i, &c) in cases.iter().enumerate() {
            assert_eq!(out[0][i], c[0], "ds_read_b64 low, case {i}");
            assert_eq!(out[1][i], c[1], "ds_read_b64 high, case {i}");
        }
        eprintln!("ds_read_b64: {} cases", cases.len());
    }

    /// `ds_write_b96` stores v1..v3 at byte offsets 0, 4 and 8.
    #[cfg(feature = "difftest")]
    #[test]
    fn ds_write_b96_stores_three_words() {
        let cases: Vec<[u32; 4]> = [
            (0x1111_1111u32, 0x2222_2222u32, 0x3333_3333u32, 0),
            (0xDEAD_BEEF, 0xCAFE_BABE, 0x0BAD_F00D, 0),
            (0, 0xFFFF_FFFF, 0x8000_0000, 0),
        ]
        .map(|(a, b, c, d)| [a, b, c, d])
        .to_vec();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut out = Vec::new();
        for offset in [0u32, 4, 8] {
            let body = vec![
                vop1(0x001, 0, 0x80), // v0 = 0 (address)
                0xDB78_0000,          // ds_write_b96 v0, v[1:3]
                0x0000_0100,
                0xD8D8_0000 | offset, // ds_read_b32 v0, v0
                0x0000_0000,
            ];
            out.push(run(&host, &ds_program(body, 8), &cases, None).expect("run"));
        }
        for (i, &c) in cases.iter().enumerate() {
            for (k, &o) in [0u32, 4, 8].iter().enumerate() {
                assert_eq!(out[k][i], c[k], "ds_write_b96 word {k}, case {i}, offset {o}");
            }
        }
        eprintln!("ds_write_b96: {} cases", cases.len());
    }

    /// `ds_write2st64_b32` scales its second offset by 256 bytes: v1 lands at
    /// 0 and v2 at 256.
    #[cfg(feature = "difftest")]
    #[test]
    fn ds_write2st64_b32_scales_the_second_offset() {
        let cases: Vec<[u32; 4]> = [
            (0x1111_1111u32, 0x2222_2222u32, 0, 0),
            (0xDEAD_BEEF, 0xCAFE_BABE, 0, 0),
        ]
        .map(|(a, b, c, d)| [a, b, c, d])
        .to_vec();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut out = Vec::new();
        for (read, pick) in [(0u32, 0usize), (0x100, 1)] {
            let body = vec![
                vop1(0x001, 0, 0x80), // v0 = 0 (address)
                0xD83C_0100,          // ds_write2st64_b32 v0, v1, v2 (0, 1*256)
                0x0002_0100,
                0xD8D8_0000 | read, // ds_read_b32 v0, v0
                0x0000_0000,
            ];
            out.push((pick, run(&host, &ds_program(body, 8), &cases, None).expect("run")));
        }
        for (i, &c) in cases.iter().enumerate() {
            assert_eq!(out[0].1[i], c[0], "ds_write2st64 first word, case {i}");
            assert_eq!(out[1].1[i], c[1], "ds_write2st64 second word, case {i}");
        }
        eprintln!("ds_write2st64_b32: {} cases", cases.len());
    }

    /// `buffer_atomic_add` on the output UAV: the program stores A at element
    /// 0, atomically adds B, and the harness copies element 0 back (one thread,
    /// one dispatch per case, so nothing leaks between cases).
    #[cfg(feature = "difftest")]
    #[test]
    fn buffer_atomic_add_updates_the_element() {
        let vals = [
            0x00000000u32, 0x00000001, 0xFFFFFFFF, 0x80000000, 0x7FFFFFFF,
            0x0000FFFF, 0xFFFF0000, 0xAAAAAAAA, 0x55555555, 0x01234567,
        ];
        let cases: Vec<[u32; 4]> = vals
            .iter()
            .flat_map(|&a| vals.iter().map(move |&b| [a, b, 0, 0]))
            .collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        for i in 0..4u8 {
            words.push(vop1(0x001, i + 1, sgpr(i)));
        }
        words.push(vop1(0x001, 0, 0x80)); // v_mov_b32 v0, 0 (address)
        words.extend_from_slice(&buffer_store_dword(1, 8, 0)); // [0] = A
        words.extend_from_slice(&mubuf(0x032, 2, 0, 8, false, 0)); // atomic_add v2 at [v0]
        words.push(S_ENDPGM);
        let shader = build_cs_parts(
            words,
            8,
            vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            vec![image_used(ResourceType::Uav, 0, 4)],
            StageIo::Cs(ComputeIo { rsrc2: (5 << 1) | (1 << 15), threads: [1, 1, 1] }),
        );
        let got = run(&host, &shader, &cases, None).expect("run");
        for (i, &c) in cases.iter().enumerate() {
            assert_eq!(got[i], c[0].wrapping_add(c[1]), "atomic add case {i}: {c:?}");
        }
        eprintln!("buffer_atomic_add: {} cases", cases.len());
    }

    /// `v_mbcnt_lo_u32_b32` / `v_mbcnt_hi_u32_b32` over a full wave32: every
    /// lane adds its count into output element 0 with `buffer_atomic_add`, so
    /// the sums are 0+...+31 = 496 for the low mask and 0 for the high one
    /// (wave32 leaves EXEC_HI empty).
    #[cfg(feature = "difftest")]
    #[test]
    fn v_mbcnt_counts_the_lanes_below() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut sums = Vec::new();
        for op in [0x365u32, 0x366] {
            let mut body = vec![
                vop1(0x001, 0, 0x80),    // v_mov_b32 v0, 0 (address)
                vop1(0x037, 1, vgpr(2)), // v_not_b32 v1, v2 (all ones)
                0xD400_0003 | op << 16,  // v_mbcnt_*_u32_b32 v3, v1, v2
                0x0002_0501,
            ];
            body.extend_from_slice(&mubuf(0x032, 3, 0, 8, false, 0));
            body.push(S_ENDPGM);
            let shader = build_cs_with(&body, false, [32, 1, 1], false, false);
            let got = run(&host, &shader, &[[0, 0, 0, 0]], None).expect("run");
            sums.push(got[0]);
        }
        assert_eq!(sums[0], 496, "mbcnt_lo lane sum");
        assert_eq!(sums[1], 0, "mbcnt_hi lane sum in wave32");
        eprintln!("v_mbcnt sums: lo {}, hi {}", sums[0], sums[1]);
    }

    /// `v_readlane_b32`: v1 holds each lane's index (from `v_mbcnt_lo`), the
    /// scalar case word picks the lane to read, and every lane adds that
    /// value into output element 0. Case `i` reads lane `i`, so the target
    /// accumulates 32·i per dispatch; the harness copies after each, giving
    /// 32·(0+…+i) = 16·i·(i+1).
    #[cfg(feature = "difftest")]
    #[test]
    fn v_readlane_reads_the_selected_lane() {
        let cases: Vec<[u32; 4]> = (0..32u32).map(|i| [i, 0, 0, 0]).collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut body = vec![
            vop1(0x001, 0, 0x80),    // v_mov_b32 v0, 0 (address)
            vop1(0x037, 5, vgpr(0)), // v_not_b32 v5, v0 (all ones)
            0xD765_0001,             // v_mbcnt_lo_u32_b32 v1, v5, v0
            0x0002_0105,
            0xD760_0006, // v_readlane_b32 s6, v1, s0
            0x0000_0101,
            vop1(0x001, 3, sgpr(6)), // v_mov_b32 v3, s6
        ];
        body.extend_from_slice(&mubuf(0x032, 3, 0, 8, false, 0));
        body.push(S_ENDPGM);
        let shader = build_cs_with(&body, false, [32, 1, 1], false, false);
        let got = run(&host, &shader, &cases, None).expect("run");
        for (i, &word) in got.iter().enumerate() {
            assert_eq!(word, 16 * (i as u32) * (i as u32 + 1), "case {i}");
        }
        eprintln!("v_readlane_b32: 32 lanes");
    }

    /// `v_permlane16_b32` / `v_permlanex16_b32`: the 64-bit selector nibbles
    /// are `i` (0..15), so every lane picks its own column. Lanes 0-15 hold
    /// their index, 16-31 hold index+1000; only lanes 16-31 add their read
    /// value. `permlane16` reads its own row (1016+0..15), `permlanex16` the
    /// other row of the half (0..15).
    #[cfg(feature = "difftest")]
    #[test]
    fn v_permlane_picks_within_the_row() {
        let cases = [[0x7654_3210u32, 0xFEDC_BA98, 0, 0]];
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut sums = Vec::new();
        for op in [0x377u32, 0x378] {
            let mut body = vec![
                vop1(0x001, 0, 0x80),    // v_mov_b32 v0, 0
                vop1(0x037, 1, vgpr(0)), // v_not_b32 v1, v0 (all ones)
                0xD765_0001,             // v_mbcnt_lo_u32_b32 v1, v1, v0
                0x0002_0101,
                vop1(0x001, 6, 0xFF), // v_mov_b32 v6, 1000
                0x0000_03E8,
                0x4A0E_0D01, // v_add_nc_u32 v7, v1, v6
                vop1(0x001, 5, 0xFF), // v_mov_b32 v5, 16
                0x0000_0010,
                0x7D8C_0B01, // v_cmp_ge_u32 vcc, v1, v5
                0x0204_0F01, // v_cndmask_b32 v2, v1, v7, vcc
                0xD400_0004 | op << 16, // v_permlane* v4, v2, s0, s1
                0x0004_0102,
                0x0208_0900, // v_cndmask_b32 v4, v0, v4, vcc (lane >= 16 only)
            ];
            body.extend_from_slice(&mubuf(0x032, 4, 0, 8, false, 0));
            body.push(S_ENDPGM);
            let shader = build_cs_with(&body, false, [32, 1, 1], false, false);
            let got = run(&host, &shader, &cases, None).expect("run");
            sums.push(got[0]);
        }
        assert_eq!(sums[0], 16376, "permlane16 sum");
        assert_eq!(sums[1], 120, "permlanex16 sum");
        eprintln!("v_permlane sums: 16 {}, x16 {}", sums[0], sums[1]);
    }

    /// MUBUF stores of 1 to 4 dwords: the root constants are stored, then
    /// each dword is read back with a plain load.
    #[cfg(feature = "difftest")]
    #[test]
    fn buffer_store_variants_write_the_buffer() {
        let cases: Vec<[u32; 4]> = [
            0x3FC00000u32, 0xBF800000, 0x00000000, 0x80000000, 0x7FC00000, 0xFFC00000,
            0x7F800001, 0x00001C04, 0x00000001, 0xFFFFFFFF, 0x7F800000, 0x7F7FFFFF,
        ]
        .iter()
        .map(|&a| [a, a ^ 0x5555_5555, a.wrapping_add(1), !a])
        .collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        for (name, op, dwords) in [
            ("buffer_store_dword", 0x1Cu8, 1u8),
            ("buffer_store_dwordx2", 0x1D, 2),
            ("buffer_store_dwordx4", 0x1E, 4),
            ("buffer_store_dwordx3", 0x1F, 3),
        ] {
            // `v1`.. hold the case's dwords; each variant stores its count,
            // then `buffer_load_dwordx4` at offset 0 reads all four back and
            // the k-th of them is stored to the output.
            for k in 0..dwords {
                let mut words = vec![
                    0x38u32 << 26 | (op as u32) << 18,
                    0x80 << 24 | (8 >> 2) << 16 | 1 << 8,
                ];
                words.extend_from_slice(&mubuf(0x0E, 4, 0, 8, false, 0)); // load x4 -> v4..v7
                words.push(vop1(0x001, 0, vgpr(4 + k))); // v_mov_b32 v0, v4+k
                let shader = build_valu_cs(&words);
                let got = run(&host, &shader, &cases, None).expect(name);
                let want: Vec<u32> = cases.iter().map(|c| c[k as usize]).collect();
                assert_eq!(got, want, "{name} dword {k}");
            }
        }
        eprintln!("buffer_store variants: 4 opcodes x up to 4 dwords");
    }

    /// `tbuffer_load_format_x/xy/xyz/xyzw` of the formats those opcodes
    /// carry (one more channel each): every channel converts as the
    /// console's buffer unit does (nearest quotient; signed codes
    /// sign-extended with the -1.0 ends; the 10/11-bit floats widened).
    #[cfg(feature = "difftest")]
    #[test]
    fn tbuffer_load_format_variants_convert_channels() {
        let cases: Vec<[u32; 4]> = vec![
            [0x0000_0000, 0x0000_0000, 0x0000_0000, 0x0000_0000],
            [0xFFFF_FFFF, 0xFFFF_FFFF, 0xFFFF_FFFF, 0xFFFF_FFFF],
            [0x7F80_81FE, 0x0102_0304, 0xFEFF_0080, 0x7F7F_7F7F],
            [0x8080_8080, 0x00FF_00FF, 0x3C00_BC00, 0x1234_5678],
            [0x0102_03FF, 0x81FE_7F00, 0x8001_FFFF, 0x0042_00C3],
        ];
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        fn unorm(code: u32, w: u32) -> u32 {
            let d = (1u32 << w) - 1;
            if code == d { 1.0f32.to_bits() } else { super::nearest(code, d) }
        }
        fn snorm(code: u32, w: u32) -> u32 {
            let top = (1i32 << (w - 1)) - 1;
            let s = (((code << (32 - w)) as i32) >> (32 - w)).max(-top);
            let m = s.unsigned_abs();
            let q = if m == top as u32 { 1.0f32.to_bits() } else { super::nearest(m, top as u32) };
            if s < 0 { q | 0x8000_0000 } else { q }
        }
        // R11G11B10_FLOAT: unsigned floats, 5-bit exponent, no sign.
        fn ufloat(code: u32, width: u32) -> u32 {
            let mantissa = width - 5;
            let (e, m) = (code >> mantissa, code & ((1 << mantissa) - 1));
            let scale = (1u64 << mantissa) as f64;
            let v = if e == 0 {
                m as f64 / scale * 2f64.powi(-14)
            } else {
                (1.0 + m as f64 / scale) * 2f64.powi(e as i32 - 15)
            };
            (v as f32).to_bits()
        }
        // (opcode, format, channel widths low bits up, conversion)
        let matrix: &[(u8, u8, &[u32], fn(u32, u32) -> u32)] = &[
            (0, 1, &[8], unorm),
            (0, 2, &[8], snorm),
            (0, 7, &[16], unorm),
            (0, 8, &[16], snorm),
            (1, 14, &[8, 8], unorm),
            (1, 15, &[8, 8], snorm),
            (1, 23, &[16, 16], unorm),
            (1, 24, &[16, 16], snorm),
            (2, 36, &[11, 11, 10], ufloat),
            (3, 56, &[8, 8, 8, 8], unorm),
            (3, 57, &[8, 8, 8, 8], snorm),
            (3, 65, &[16, 16, 16, 16], unorm),
            (3, 66, &[16, 16, 16, 16], snorm),
            (3, 75, &[32, 32, 32, 32], |code, _| code),
            (3, 77, &[32, 32, 32, 32], |code, _| code),
        ];
        for &(op, format, widths, conv) in matrix {
            assert_eq!(usize::from(op) + 1, widths.len(), "op {op} format {format}");
            for k in 0..widths.len() {
                // The case's four dwords are the element: stored at byte 0,
                // then loaded as the format into v4..; channel `k` is moved
                // to v0 and stored as the result.
                let mut body = vec![
                    0x38u32 << 26 | 0x1E << 18, // buffer_store_dwordx4 v1..v4, off
                    0x80 << 24 | (8 >> 2) << 16 | 1 << 8,
                ];
                body.extend_from_slice(&mtbuf(op, 4, 8, format));
                body.push(vop1(0x001, 0, vgpr(4 + k as u8)));
                let shader = build_valu_cs(&body);
                let got = run(&host, &shader, &cases, None).expect("run");
                let bit: u32 = widths[..k].iter().sum();
                let w = widths[k];
                let m = if w == 32 { u32::MAX } else { (1u32 << w) - 1 };
                for (i, d) in cases.iter().enumerate() {
                    let code = d[(bit / 32) as usize] >> (bit % 32) & m;
                    // The 10/11-bit formats' top exponent (a number in D3D's
                    // model, infinity as f16) is left out: the console's
                    // fixed-function conversion there is uncharted, and larp
                    // widens these formats through f16.
                    if format == 36 && code >> (w - 5) == 31 {
                        eprintln!("tbuffer_load_format format 36 channel {k} of {d:08x?}: top exponent, skipped");
                        continue;
                    }
                    let want = conv(code, w);
                    assert_eq!(
                        got[i], want,
                        "tbuffer_load_format op {op} format {format} channel {k} of {d:08x?}: {:#010x} != {want:#010x}",
                        got[i]
                    );
                }
            }
        }
        eprintln!("tbuffer_load_format variants: {}, formats paired with their opcode", matrix.len());
    }

    /// `buffer_load_format_x/xy/xyzw` of a typed view the program picks from
    /// the view heap (`R32G32B32A32_FLOAT`): the format comes from the
    /// descriptor, so the vaddr is the element, whose channels come back as
    /// the view's floats.
    #[cfg(feature = "difftest")]
    #[test]
    fn buffer_load_format_channels_of_a_typed_view() {
        let data: Vec<u32> = (0..16u32).map(|i| 0x3F80_0000 + 0x100 * i).collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let slot = 2u32;
        for (op, channels) in [(0x00u8, 1u32), (0x01, 2), (0x03, 4)] {
            for element in 0..4u32 {
                for k in 0..channels {
                    let mut body = vec![s_mov_b32(7, 0x80), vop1(0x001, 5, vgpr(1))]; // the vaddr is the element
                    body.extend_from_slice(&s_load_dwordx4_off(12, 6, 32 * slot));
                    body.extend(mubuf(op, 4, 5, 12, true, 0));
                    body.push(vop1(0x001, 0, vgpr(4 + k as u8)));
                    let shader = build_cs(&body, true);
                    let typed =
                        Typed { slot, format: DXGI_FORMAT_R32G32B32A32_FLOAT, stride: 0, read: Some(&data) };
                    let got = run(&host, &shader, &[[element, 0, 0, 0]], Some(typed)).expect("run");
                    let want = data[(4 * element + k) as usize];
                    assert_eq!(
                        got[0], want,
                        "buffer_load_format {op:#04x} element {element} channel {k}: {:#010x} != {want:#010x}",
                        got[0]
                    );
                }
            }
        }
        eprintln!("buffer_load_format_x/xy/xyzw of a typed view: 4 elements, every channel");
    }

    /// `buffer_store_format_xyzw` of a typed view (`R32G32B32A32_FLOAT`) the
    /// program picks from the view heap: the element's four channels are the
    /// four dwords, read back raw from where the view starts (element 8).
    #[cfg(feature = "difftest")]
    #[test]
    fn buffer_store_format_xyzw_writes_a_typed_view() {
        let data = [0x3F80_0000u32, 0x4040_0000, 0xC020_0000, 0x3DCC_CCCD];
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let slot = 1u32;
        for k in 0..4 {
            let mut body = vec![s_mov_b32(7, 0x80), vop1(0x001, 5, 128)]; // element 0
            body.extend_from_slice(&s_load_dwordx4_off(12, 6, 32 * slot));
            body.extend(mubuf(0x07, 1, 5, 12, true, 0)); // store v1..v4
            body.extend(mubuf(0x0E, 4, 0, 8, false, 8 * 16)); // read the element back
            body.push(vop1(0x001, 0, vgpr(4 + k as u8)));
            let shader = build_cs(&body, true);
            let typed = Typed { slot, format: DXGI_FORMAT_R32G32B32A32_FLOAT, stride: 0, read: None };
            let got = run(&host, &shader, &[data], Some(typed)).expect("run");
            assert_eq!(got[0], data[k], "buffer_store_format_xyzw channel {k}: {:#010x}", got[0]);
        }
        eprintln!("buffer_store_format_xyzw of a typed view: four channels");
    }

    /// `buffer_store_format_xy` of the same typed view: only the first two
    /// channels are written, the element's other two keep their data.
    #[cfg(feature = "difftest")]
    #[test]
    fn buffer_store_format_xy_writes_two_channels() {
        let data = [0x3F80_0000u32, 0x4040_0000, 0xC020_0000, 0x3DCC_CCCD];
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let slot = 1u32;
        for k in 0..2 {
            let mut body = vec![s_mov_b32(7, 0x80), vop1(0x001, 5, 128)]; // element 0
            body.extend_from_slice(&s_load_dwordx4_off(12, 6, 32 * slot));
            body.extend(mubuf(0x05, 1, 5, 12, true, 0)); // store v1, v2
            body.extend(mubuf(0x0E, 4, 0, 8, false, 8 * 16)); // read the element back
            body.push(vop1(0x001, 0, vgpr(4 + k as u8)));
            let shader = build_cs(&body, true);
            let typed = Typed { slot, format: DXGI_FORMAT_R32G32B32A32_FLOAT, stride: 0, read: None };
            let got = run(&host, &shader, &[data], Some(typed)).expect("run");
            assert_eq!(got[0], data[k as usize], "buffer_store_format_xy channel {k}: {:#010x}", got[0]);
        }
        eprintln!("buffer_store_format_xy of a typed view: two channels");
    }

    /// `buffer_atomic_cmpswap` on the output UAV: the program stores A at
    /// element 0, then swaps in B against comparand A, so the element holds B
    /// (VDATA[0] is the replacement, VDATA[1] the comparand).
    #[cfg(feature = "difftest")]
    #[test]
    fn buffer_atomic_cmpswap_updates_the_element() {
        let vals = [
            0x0000_0000u32, 0x0000_0001, 0xFFFF_FFFF, 0x8000_0000, 0x7FFF_FFFF,
            0x0000_FFFF, 0xFFFF_0000, 0xAAAA_AAAA, 0x5555_5555, 0x0123_4567,
        ];
        let cases: Vec<[u32; 4]> = vals
            .iter()
            .flat_map(|&a| vals.iter().map(move |&b| [a, b, 0, 0]))
            .collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_dwordx4(8, 4));
        for i in 0..4u8 {
            words.push(vop1(0x001, i + 1, sgpr(i)));
        }
        words.push(vop1(0x001, 0, 0x80)); // v0 = 0 (address)
        words.extend_from_slice(&buffer_store_dword(1, 8, 0)); // [0] = A
        words.push(vop1(0x001, 3, vgpr(1))); // v3 = A (the comparand)
        words.extend_from_slice(&mubuf(0x031, 2, 0, 8, false, 0)); // cmpswap v2 (src B), v3 (cmp A)
        words.extend_from_slice(&mubuf(0x00C, 4, 0, 8, false, 0)); // read it back
        words.push(vop1(0x001, 0, vgpr(4)));
        words.push(S_ENDPGM);
        let shader = build_cs_parts(
            words,
            8,
            vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            vec![image_used(ResourceType::Uav, 0, 4)],
            StageIo::Cs(ComputeIo { rsrc2: (5 << 1) | (1 << 15), threads: [1, 1, 1] }),
        );
        let got = run(&host, &shader, &cases, None).expect("run");
        for (i, &c) in cases.iter().enumerate() {
            assert_eq!(got[i], c[1], "cmpswap case {i}: {c:?}");
        }
        eprintln!("buffer_atomic_cmpswap: {} cases", cases.len());
    }

    /// `buffer_store_format_d16_x` of a typed `R16_FLOAT` view writes the
    /// VGPR's low half (an f16) to the element.
    #[cfg(feature = "difftest")]
    #[test]
    fn buffer_store_format_d16_x_writes_one_half() {
        let halves = [0x3C00u32, 0xBC00, 0x3555, 0x4000, 0x7BFF, 0x0001];
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let slot = 1u32;
        let mut body = vec![s_mov_b32(7, 0x80), vop1(0x001, 5, 128)]; // element 0
        body.extend_from_slice(&s_load_dwordx4_off(12, 6, 32 * slot));
        body.extend(mubuf(0x84, 1, 5, 12, true, 0)); // store the low half of v1
        body.extend(mubuf(0x0C, 0, 0, 8, false, 8 * 2)); // read the element back raw
        let shader = build_cs(&body, true);
        let typed = Typed { slot, format: DXGI_FORMAT_R16_FLOAT, stride: 0, read: None };
        let cases: Vec<[u32; 4]> = halves.iter().map(|&h| [h, 0, 0, 0]).collect();
        let got = run(&host, &shader, &cases, Some(typed)).expect("run");
        for (i, &h) in halves.iter().enumerate() {
            assert_eq!(got[i], h & 0xFFFF, "buffer_store_format_d16_x of {h:#06x}: {:#010x}", got[i]);
        }
        eprintln!("buffer_store_format_d16_x of a typed view: six halves");
    }

    /// `s_movk_i32` sign-extends its 16-bit immediate (which sits in the
    /// instruction word, so one program per immediate).
    #[cfg(feature = "difftest")]
    #[test]
    fn s_movk_immediates_sign_extend() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        for imm in [0u16, 1, 0x7FFF, 0x8000, 0xFFFF, 0xFFFE, 0x1234, 0x0100, 0x00FF, 0x8888] {
            let word = 0xB006_0000u32 | imm as u32; // s_movk_i32 s6, imm
            let shader = build_valu_cs(&[word, 0x7E00_0206]); // v_mov_b32 v0, s6
            let got = run(&host, &shader, &[[0, 0, 0, 0]], None).expect("run");
            assert_eq!(got[0], (imm as i16 as i32) as u32, "s_movk_i32 {imm:#06x}");
        }
        eprintln!("s_movk_i32: immediates sign-extend");
    }

    /// `s_nop` and `s_barrier` must not change a program's arithmetic result.
    /// Inserted between an add and the move that stores it, the same cases
    /// give the same dwords as the program without them (the barrier runs in
    /// a wave of 32 threads, where it is a group barrier).
    #[cfg(feature = "difftest")]
    #[test]
    fn noop_and_barrier_are_transparent() {
        let vals = [
            0x3FC00000u32, 0xBF800000, 0x00000000, 0x80000000, 0x7FC00000, 0xFFC00000,
            0x7F800001, 0x00001C04, 0x00000001, 0xFFFFFFFF, 0x7F800000, 0x7F7FFFFF,
        ];
        let cases: Vec<[u32; 4]> = vals.iter().map(|&a| [a, 0x3FC00000, 0, 0]).collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let base = build_cs_with(
            &[0x8006_0100, 0x7E00_0206], // s_add_u32 s6, s0, s1; v_mov_b32 v0, s6
            false,
            [32, 1, 1],
            false,
            true,
        );
        let want = run(&host, &base, &cases, None).expect("baseline");
        for (name, word) in [("s_nop", 0xBF80_0000u32), ("s_barrier", 0xBFA0_0000)] {
            let shader = build_cs_with(
                &[0x8006_0100, word, 0x7E00_0206],
                false,
                [32, 1, 1],
                false,
                true,
            );
            let got = run(&host, &shader, &cases, None).expect(name);
            assert_eq!(got, want, "{name} changed the result");
        }
        eprintln!("s_nop/s_barrier: transparent over {} cases", cases.len());
    }

    /// The approximation instructions against the exact real result, within
    /// a ULP bound: AMD defines these by their error, not bit-exactly, so the
    /// harness compares the host's result with the correctly rounded value.
    #[cfg(feature = "difftest")]
    #[test]
    fn math_batch_approximates() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        // Ordered comparison of floats by their bits.
        let key = |x: u32| if x & 0x8000_0000 != 0 { !x } else { x | 0x8000_0000 };
        let f = |x: f32| x.to_bits();
        let cases: Vec<f32> = vec![
            0.5, 2.0, 3.0, 7.0, 1.0e-3, 1.0e3, -0.5, -3.0, 12345.0, 0.0001, 1.5, 999.99,
        ];
        let exp_cases: Vec<f32> = vec![
            -20.0, -10.0, -3.0, -1.0, 0.0, 0.5, 1.0, 2.0, 3.5, 10.0, 20.0, 0.25,
        ];
        let trig_cases: Vec<f32> = vec![
            0.123, 0.37, 0.61, 0.89, 2.13, -0.27, -0.83, 3.71, 7.31, 100.7, 0.05, -0.42,
        ];
        // (opcode, name, inputs, exact function, ULP bound)
        let ops: Vec<(u16, &str, Vec<f32>, fn(f32) -> f64, u32)> = vec![
            (0x02A, "v_rcp_f32", cases.clone(), |x| 1.0 / x as f64, 2),
            (
                0x02E,
                "v_rsq_f32",
                cases.iter().copied().filter(|&x| x > 0.0).collect(),
                |x| 1.0 / (x as f64).sqrt(),
                2,
            ),
            (0x025, "v_exp_f32", exp_cases.clone(), |x| (2.0f64).powf(x as f64), 2),
            (
                0x027,
                "v_log_f32",
                cases.iter().copied().filter(|&x| x > 0.0).collect(),
                |x| (x as f64).log2(),
                2,
            ),
            // The host's sin/cos take the revolution scaled by 2π in f32,
            // which alone costs a few ULP; the bound is a sanity check, not
            // bit-exactness (the hardware's own polynomial is an approximation).
            (0x035, "v_sin_f32", trig_cases.clone(), |x| (std::f64::consts::TAU * x as f64).sin(), 16),
            (0x036, "v_cos_f32", trig_cases, |x| (std::f64::consts::TAU * x as f64).cos(), 16),
        ];
        for (opcode, name, values, exact, bound) in ops {
            let shader = build_valu_cs(&[vop1(opcode, 0, sgpr(0))]);
            let cases: Vec<[u32; 4]> = values.iter().map(|&x| [f(x), 0, 0, 0]).collect();
            let got = run(&host, &shader, &cases, None).expect(name);
            let mut worst = 0u32;
            let mut bad = Vec::new();
            for (i, &x) in values.iter().enumerate() {
                let want = exact(x) as f32;
                let d = key(got[i]).abs_diff(key(want.to_bits()));
                worst = worst.max(d);
                if d > bound {
                    bad.push(format!("{name}({x}) = {:08x}, want {:08x} ({d} ulp)", got[i], want.to_bits()));
                }
            }
            eprintln!("{name}: worst {worst} ulp (bound {bound})");
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        }
    }

    /// The nearest IEEE half to `x` (normal inputs only), as bits and as the
    /// exact value it denotes.
    #[cfg(feature = "difftest")]
    fn half_round(x: f32) -> (u16, f64) {
        let b = x.to_bits();
        let sign = ((b >> 16) & 0x8000) as u16;
        let exp = ((b >> 23) & 0xFF) as i32;
        let mant = b & 0x7F_FFFF;
        if exp == 0 && mant == 0 {
            return (sign, if sign != 0 { -0.0 } else { 0.0 });
        }
        assert!(exp > 0 && exp < 0xFF, "half_round: a normal input");
        let mut he = exp - 127 + 15;
        let mut m = mant >> 13;
        let round = (mant >> 12) & 1;
        let sticky = mant & 0xFFF;
        if round == 1 && (sticky != 0 || m & 1 == 1) {
            m += 1;
            if m == 0x400 {
                m = 0;
                he += 1;
            }
        }
        assert!((1..0x1F).contains(&he), "half_round: a normal result");
        let bits = sign | ((he as u16) << 10) | m as u16;
        let mag = (1.0 + m as f64 / 1024.0) * 2f64.powi(he - 15);
        (bits, if sign != 0 { -mag } else { mag })
    }

    /// The half nearest to `v`, through f32 as the lowering computes there.
    #[cfg(feature = "difftest")]
    fn half_bits(v: f64) -> u16 {
        half_round(v as f32).0
    }

    /// The 16-bit approximation instructions, against the exact real result in
    /// f16 ULP: as with [`math_batch_approximates`], AMD defines these by their
    /// error, and the case word carries the half in its low bits.
    #[cfg(feature = "difftest")]
    #[test]
    fn f16_math_batch_approximates() {
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let rcp_cases: Vec<f32> = vec![
            0.5, 2.0, 3.0, 7.0, 1.0e-3, 1.0e3, -0.5, -3.0, 12345.0, 0.0001, 1.5, 999.99,
        ];
        let exp_cases: Vec<f32> =
            vec![-10.0, -3.0, -1.0, 0.0, 0.5, 1.0, 2.0, 3.5, 10.0, 0.25, -0.5];
        // (opcode, name, inputs, exact function, ULP bound)
        let ops: Vec<(u16, &str, Vec<f32>, fn(f64) -> f64, u32)> = vec![
            (0x054, "v_rcp_f16", rcp_cases, |x| 1.0 / x, 2),
            (0x058, "v_exp_f16", exp_cases, |x| 2f64.powf(x), 2),
        ];
        for (opcode, name, values, exact, bound) in ops {
            let shader = build_valu_cs(&[vop1(opcode, 0, sgpr(0))]);
            let inputs: Vec<(u16, f64)> = values.iter().map(|&x| half_round(x)).collect();
            let cases: Vec<[u32; 4]> =
                inputs.iter().map(|&(b, _)| [b as u32, 0, 0, 0]).collect();
            let got = run(&host, &shader, &cases, None).expect(name);
            let key = |b: u16| if b & 0x8000 != 0 { !b } else { b | 0x8000 };
            let mut worst = 0u16;
            let mut bad = Vec::new();
            for (i, &(_, xin)) in inputs.iter().enumerate() {
                let want = half_bits(exact(xin));
                let g = got[i] as u16;
                let d = key(g).abs_diff(key(want));
                worst = worst.max(d);
                if d > bound as u16 {
                    bad.push(format!("{name}({xin}) = {g:04x}, want {want:04x} ({d} ulp16)"));
                }
            }
            eprintln!("{name}: worst {worst} f16 ulp (bound {bound})");
            assert!(bad.is_empty(), "{}", bad.join("\n"));
        }
    }

    /// EXEC-masked compares (`v_cmpx_*`): the compare sets EXEC, then a
    /// guarded move writes the case's A only where the lane's bit is set;
    /// the store is masked the same way, so the target keeps zero otherwise.
    #[cfg(feature = "difftest")]
    #[test]
    fn cmpx_batch_masks_the_store() {
        let cases_path = std::env::var("ISADIFF_CMPX_CASES").expect("ISADIFF_CMPX_CASES");
        let expected_path = std::env::var("ISADIFF_CMPX_EXPECTED").expect("ISADIFF_CMPX_EXPECTED");
        let hx = |s: &str| u32::from_str_radix(s.trim_start_matches("0x"), 16).expect("hex");
        let mut expected: std::collections::HashMap<(String, u32, u32, u32), (u32, u32)> =
            std::collections::HashMap::new();
        for line in std::fs::read_to_string(&expected_path).expect("read expected").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 6 || f[0].trim_start_matches('\u{feff}').starts_with('#') {
                continue;
            }
            expected.insert((f[0].to_string(), hx(f[1]), hx(f[2]), hx(f[3])), (hx(f[4]), hx(f[5])));
        }
        let mut by_op: std::collections::BTreeMap<String, Vec<[u32; 4]>> =
            std::collections::BTreeMap::new();
        for line in std::fs::read_to_string(&cases_path).expect("read cases").lines() {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 4 || f[0].starts_with('#') {
                continue;
            }
            by_op.entry(f[0].to_string()).or_default().push([hx(f[1]), hx(f[2]), hx(f[3]), 0]);
        }
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = device(false).expect("a D3D12 device");
        let mut total = 0usize;
        let mut matched = 0usize;
        let mut bad = Vec::new();
        for (op, cases) in &by_op {
            let opcode = match op.as_str() {
                "v_cmpx_nlt_f32" => 0x01Eu32,
                "v_cmpx_ngt_f32" => 0x01B,
                "v_cmpx_lt_f32" => 0x011,
                "v_cmpx_gt_u32" => 0x0D4,
                "v_cmpx_le_u32" => 0x0D3,
                "v_cmpx_lt_u32" => 0x0D1,
                "v_cmpx_eq_i32" => 0x092,
                "v_cmpx_ne_i32" => 0x095,
                "v_cmpx_eq_f32" => 0x012,
                "v_cmpx_neq_f32" => 0x01D,
                "v_cmpx_gt_f32" => 0x014,
                "v_cmpx_ge_f32" => 0x016,
                "v_cmpx_nge_f32" => 0x019,
                "v_cmpx_ge_i32" => 0x096,
                "v_cmpx_gt_i32" => 0x094,
                "v_cmpx_lt_i32" => 0x091,
                "v_cmpx_ge_u32" => 0x0D6,
                other => panic!("unknown cmpx op {other}"),
            };
            let mut body = vec![
                0x7E00_0280,                                // v_mov_b32 v0, 0
            ];
            body.extend_from_slice(&buffer_store_dword(0, 8, 0)); // seed target[0] = 0
            body.push(0x7C00_0000 | opcode << 17 | 0x400 | 0x101); // v_cmpx_* v1, v2 (EXEC)
            body.push(0x7E00_0301); // v_mov_b32 v0, v1
            body.extend_from_slice(&buffer_store_dword(0, 8, 0)); // guarded store
            let shader = build_valu_cs(&body);
            let got = run(&host, &shader, cases, None).expect("run");
            for (i, &[a, b, c, _]) in cases.iter().enumerate() {
                let (p, z) = expected[&(op.clone(), a, b, c)];
                let (want0, want1) = (if p & 1 != 0 { a } else { 0 }, if z & 1 != 0 { a } else { 0 });
                total += 1;
                if got[i] == want0 || got[i] == want1 {
                    matched += 1;
                } else if bad.len() < 20 {
                    bad.push(format!("{op} A={a:08x} B={b:08x}: gpu={:08x} want={want0:08x}/{want1:08x}", got[i]));
                }
            }
        }
        eprintln!("cmpx batch: {matched} matched, {} bad, {total} total", bad.len());
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }

    #[cfg(feature = "difftest")]
    fn texture_texels(width: u32, height: u32) -> Vec<[u32; 4]> {
        (0..width * height)
            .map(|i| [0x3F80_0000 + i, 0x4000_0000 + i, 0x4040_0000 + i, 0x4080_0000 + i])
            .collect()
    }

    /// A compute program on a texture: the constant table in `s0..s3`, the
    /// table address in `s4` (high half written by the program).
    #[cfg(feature = "difftest")]
    fn texture_cs(words: Vec<u32>, vgprs: u16, used: Vec<UsedResource>) -> HostShader {
        build_cs_parts(
            words,
            vgprs,
            vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            used,
            StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [1, 1, 1] }),
        )
    }

    #[cfg(feature = "difftest")]
    fn image_used(kind: ResourceType, table_offset_dwords: u32, dwords: u8) -> UsedResource {
        UsedResource {
            kind,
            root: RootType::Table,
            table_offset_dwords,
            lower_bound: 0,
            stride: 0,
            dwords,
            user_data: 4,
            slot: 1,
        }
    }

    /// SMEM image descriptor (entry 0's eight dwords) + `image_load` of the
    /// texel at integer (u, v), stored through entry 2's raw buffer.
    #[cfg(feature = "difftest")]
    #[test]
    fn image_load_reads_the_texel() {
        let (w, h) = (4u32, 4u32);
        let texels = texture_texels(w, h);
        let cases: Vec<[u32; 4]> = (0..w * h).map(|i| [i % w, i / w, 0, 0]).collect();
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_wide_off(3, 8, 4, 0)); // image descriptor, entry 0
        words.extend_from_slice(&s_load_dwordx4_off(20, 4, 64)); // output buffer, entry 2 (byte 64)
        words.push(vop1(0x001, 1, sgpr(0))); // v1 = u
        words.push(vop1(0x001, 2, sgpr(1))); // v2 = v
        words.push(0xF000_0108); // image_load v0, v[1], s[8:15], dmask x
        words.push(0x0002_0001);
        words.extend_from_slice(&buffer_store_dword(0, 20, 0));
        words.push(S_ENDPGM);
        let shader = texture_cs(
            words,
            2,
            vec![image_used(ResourceType::Srv, 0, 8), image_used(ResourceType::Uav, 16, 4)],
        );
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = checked_device(false).expect("a D3D12 device");
        let got = run_textured(&host, &shader, &cases, &texels, w, h, false).expect("run");
        let want: Vec<u32> = texels.iter().map(|t| t[0]).collect();
        assert_eq!(got, want, "image_load did not return the texel");
        eprintln!("image_load: {} texels read back", cases.len());
    }

    /// `image_sample_lz` at each texel's centre with a point, clamp sampler:
    /// the sampled x is the texel's.
    #[cfg(feature = "difftest")]
    #[test]
    fn image_sample_lz_reads_the_texel() {
        let (w, h) = (4u32, 4u32);
        let texels = texture_texels(w, h);
        let cases: Vec<[u32; 4]> = (0..w * h)
            .map(|i| {
                let u = (i % w) as f32 + 0.5;
                let v = (i / w) as f32 + 0.5;
                [(u / w as f32).to_bits(), (v / h as f32).to_bits(), 0, 0]
            })
            .collect();
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_wide_off(3, 8, 4, 0)); // image descriptor, entry 0
        words.extend_from_slice(&s_load_dwordx4_off(20, 4, 64)); // output buffer, entry 2 (byte 64)
        // Console sampler words: point mag/min/mip, clamp on x/y/z.
        for (dst, value) in [(16u8, 0x0000_00C9u32), (17, 0), (18, 0), (19, 0)] {
            words.push(0xBE80_0000 | (dst as u32) << 16 | 0x03 << 8 | 0xFF);
            words.push(value);
        }
        words.push(vop1(0x001, 1, sgpr(0))); // v1 = u (f32 bits)
        words.push(vop1(0x001, 2, sgpr(1))); // v2 = v
        words.push(vop1(0x001, 3, sgpr(2))); // v3 = level of detail
        words.push(0xF09C_0108); // image_sample_lz v0, v[1], s[8:15], s[16:19]
        words.push(0x0082_0001);
        words.extend_from_slice(&buffer_store_dword(0, 20, 0));
        words.push(S_ENDPGM);
        let shader = texture_cs(
            words,
            4,
            vec![image_used(ResourceType::Srv, 0, 8), image_used(ResourceType::Uav, 16, 4)],
        );
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = checked_device(false).expect("a D3D12 device");
        let got = run_textured(&host, &shader, &cases, &texels, w, h, false).expect("run");
        let want: Vec<u32> = texels.iter().map(|t| t[0]).collect();
        assert_eq!(got, want, "image_sample_lz did not return the texel");
        eprintln!("image_sample_lz: {} texels sampled", cases.len());
    }

    /// `image_gather4_lz` at level 0: the four texels of the 2×2 footprint
    /// around each texel centre, channel x. Their order is the host gather
    /// order, so the four are compared as a multiset.
    #[cfg(feature = "difftest")]
    #[test]
    fn image_gather4_lz_reads_the_texels() {
        let (w, h) = (4u32, 4u32);
        let texels = texture_texels(w, h);
        let cases: Vec<[u32; 4]> = (0..w * h)
            .map(|i| {
                let u = (i % w) as f32 + 0.5;
                let v = (i / w) as f32 + 0.5;
                [(u / w as f32).to_bits(), (v / h as f32).to_bits(), 0, 0]
            })
            .collect();
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_wide_off(3, 8, 4, 0));
        words.extend_from_slice(&s_load_dwordx4_off(20, 4, 64));
        for (dst, value) in [(16u8, 0x0000_00C9u32), (17, 0), (18, 0), (19, 0)] {
            words.push(0xBE80_0000 | (dst as u32) << 16 | 0x03 << 8 | 0xFF);
            words.push(value);
        }
        words.push(vop1(0x001, 1, sgpr(0)));
        words.push(vop1(0x001, 2, sgpr(1)));
        words.push(vop1(0x001, 3, sgpr(2)));
        words.push(0xF11C_0108); // image_gather4_lz v[0:3], v[1], s[8:15], s[16:19]
        words.push(0x0082_0001);
        words.push(0x38 << 26 | 0x1E << 18); // buffer_store_dwordx4 v0, 0, s[20:23]
        words.push(0x80 << 24 | (20 >> 2) << 16);
        words.push(S_ENDPGM);
        let shader = texture_cs(
            words,
            4,
            vec![image_used(ResourceType::Srv, 0, 8), image_used(ResourceType::Uav, 16, 4)],
        );
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = checked_device(false).expect("a D3D12 device");
        let got = run_textured_n(&host, &shader, &cases, &texels, w, h, false, 4).expect("run");
        for i in 0..cases.len() {
            let (x, y) = (i as u32 % w, i as u32 / w);
            let (x1, y1) = ((x + 1).min(w - 1), (y + 1).min(h - 1));
            let mut want = vec![
                texels[(x + y * w) as usize][0],
                texels[(x1 + y * w) as usize][0],
                texels[(x + y1 * w) as usize][0],
                texels[(x1 + y1 * w) as usize][0],
            ];
            let mut have = got[4 * i..4 * i + 4].to_vec();
            want.sort_unstable();
            have.sort_unstable();
            assert_eq!(have, want, "gather at ({x},{y})");
        }
        eprintln!("image_gather4_lz: {} footprints", cases.len());
    }

    /// `image_sample_l`: the level of detail follows the coordinates in the
    /// address registers, as with `_lz`, so level 0 reads the texel.
    #[cfg(feature = "difftest")]
    #[test]
    fn image_sample_l_reads_the_texel() {
        let (w, h) = (4u32, 4u32);
        let texels = texture_texels(w, h);
        let cases: Vec<[u32; 4]> = (0..w * h)
            .map(|i| {
                let u = (i % w) as f32 + 0.5;
                let v = (i / w) as f32 + 0.5;
                [(u / w as f32).to_bits(), (v / h as f32).to_bits(), 0, 0]
            })
            .collect();
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_wide_off(3, 8, 4, 0));
        words.extend_from_slice(&s_load_dwordx4_off(20, 4, 64));
        for (dst, value) in [(16u8, 0x0000_00C9u32), (17, 0), (18, 0), (19, 0)] {
            words.push(0xBE80_0000 | (dst as u32) << 16 | 0x03 << 8 | 0xFF);
            words.push(value);
        }
        words.push(vop1(0x001, 1, sgpr(0)));
        words.push(vop1(0x001, 2, sgpr(1)));
        words.push(vop1(0x001, 3, sgpr(2)));
        words.push(0xF090_0108); // image_sample_l v0, v[1], s[8:15], s[16:19]
        words.push(0x0082_0001);
        words.extend_from_slice(&buffer_store_dword(0, 20, 0));
        words.push(S_ENDPGM);
        let shader = texture_cs(
            words,
            4,
            vec![image_used(ResourceType::Srv, 0, 8), image_used(ResourceType::Uav, 16, 4)],
        );
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = checked_device(false).expect("a D3D12 device");
        let got = run_textured(&host, &shader, &cases, &texels, w, h, false).expect("run");
        let want: Vec<u32> = texels.iter().map(|t| t[0]).collect();
        assert_eq!(got, want, "image_sample_l did not return the texel");
        eprintln!("image_sample_l: {} texels sampled", cases.len());
    }

    /// `image_load_mip` at level 0 (the only level of the texture): the
    /// texel at the integer coordinates.
    #[cfg(feature = "difftest")]
    #[test]
    fn image_load_mip_reads_the_texel() {
        let (w, h) = (4u32, 4u32);
        let texels = texture_texels(w, h);
        let cases: Vec<[u32; 4]> = (0..w * h).map(|i| [i % w, i / w, 0, 0]).collect();
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_wide_off(3, 8, 4, 0));
        words.extend_from_slice(&s_load_dwordx4_off(20, 4, 64));
        words.push(vop1(0x001, 1, sgpr(0))); // u
        words.push(vop1(0x001, 2, sgpr(1))); // v
        words.push(vop1(0x001, 3, sgpr(2))); // mip
        words.push(0xF004_0108); // image_load_mip v0, v[1], s[8:15], dmask x
        words.push(0x0002_0001);
        words.extend_from_slice(&buffer_store_dword(0, 20, 0));
        words.push(S_ENDPGM);
        let shader = texture_cs(
            words,
            4,
            vec![image_used(ResourceType::Srv, 0, 8), image_used(ResourceType::Uav, 16, 4)],
        );
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = checked_device(false).expect("a D3D12 device");
        let got = run_textured(&host, &shader, &cases, &texels, w, h, false).expect("run");
        let want: Vec<u32> = texels.iter().map(|t| t[0]).collect();
        assert_eq!(got, want, "image_load_mip did not return the texel");
        eprintln!("image_load_mip: {} texels read back", cases.len());
    }

    /// `image_sample` in a compute program: the four lanes of the wave's quad
    /// share the case's coordinate, so the gradients are zero and the sample
    /// is level 0 — the texel at the coordinate, as every lane writes it.
    #[cfg(feature = "difftest")]
    #[test]
    fn image_sample_reads_the_texel() {
        let (w, h) = (4u32, 4u32);
        let texels = texture_texels(w, h);
        let cases: Vec<[u32; 4]> = (0..w * h)
            .map(|i| {
                let u = (i % w) as f32 + 0.5;
                let v = (i / w) as f32 + 0.5;
                [(u / w as f32).to_bits(), (v / h as f32).to_bits(), 0, 0]
            })
            .collect();
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_wide_off(3, 8, 4, 0)); // image descriptor, entry 0
        words.extend_from_slice(&s_load_dwordx4_off(20, 4, 64)); // output buffer, entry 2
        for (dst, value) in [(16u8, 0x0000_00C9u32), (17, 0), (18, 0), (19, 0)] {
            words.push(0xBE80_0000 | (dst as u32) << 16 | 0x03 << 8 | 0xFF);
            words.push(value);
        }
        words.push(vop1(0x001, 1, sgpr(0))); // v1 = u (f32 bits)
        words.push(vop1(0x001, 2, sgpr(1))); // v2 = v
        words.push(0xF080_0108); // image_sample v0, v[1], s[8:15], s[16:19]
        words.push(0x0082_0001);
        words.extend_from_slice(&buffer_store_dword(0, 20, 0));
        words.push(S_ENDPGM);
        let shader = build_cs_parts(
            words,
            4,
            vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            vec![image_used(ResourceType::Srv, 0, 8), image_used(ResourceType::Uav, 16, 4)],
            StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [4, 1, 1] }),
        );
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = checked_device(false).expect("a D3D12 device");
        let got = run_textured(&host, &shader, &cases, &texels, w, h, false).expect("run");
        let want: Vec<u32> = texels.iter().map(|t| t[0]).collect();
        assert_eq!(got, want, "image_sample did not return the texel");
        eprintln!("image_sample: {} texels sampled", cases.len());
    }

    /// `image_sample_b` with a zero bias at each texel's centre with a point,
    /// clamp sampler: the sampled x is the texel's (level 0 stays the base
    /// level).
    #[cfg(feature = "difftest")]
    #[test]
    fn image_sample_b_reads_the_texel() {
        let (w, h) = (4u32, 4u32);
        let texels = texture_texels(w, h);
        let cases: Vec<[u32; 4]> = (0..w * h)
            .map(|i| {
                let u = (i % w) as f32 + 0.5;
                let v = (i / w) as f32 + 0.5;
                [(u / w as f32).to_bits(), (v / h as f32).to_bits(), 0, 0]
            })
            .collect();
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_wide_off(3, 8, 4, 0)); // image descriptor, entry 0
        words.extend_from_slice(&s_load_dwordx4_off(20, 4, 64)); // output buffer, entry 2
        for (dst, value) in [(16u8, 0x0000_00C9u32), (17, 0), (18, 0), (19, 0)] {
            words.push(0xBE80_0000 | (dst as u32) << 16 | 0x03 << 8 | 0xFF);
            words.push(value);
        }
        words.push(vop1(0x001, 1, 0x80)); // v1 = 0.0f (the bias comes first)
        words.push(vop1(0x001, 2, sgpr(0))); // v2 = u
        words.push(vop1(0x001, 3, sgpr(1))); // v3 = v
        words.push(0xF094_0108); // image_sample_b v0, v[1], s[8:15], s[16:19]
        words.push(0x0082_0001);
        words.extend_from_slice(&buffer_store_dword(0, 20, 0));
        words.push(S_ENDPGM);
        let shader = build_cs_parts(
            words,
            4,
            vec![
                RootParam { root: RootType::Constants, table_offset_dwords: 0, sgprs: 4, base_register: 0, user_data: 0, slot: 0 },
                RootParam { root: RootType::Table, table_offset_dwords: 0, sgprs: 1, base_register: 0, user_data: 4, slot: 1 },
            ],
            vec![image_used(ResourceType::Srv, 0, 8), image_used(ResourceType::Uav, 16, 4)],
            StageIo::Cs(ComputeIo { rsrc2: 5 << 1, threads: [4, 1, 1] }),
        );
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = checked_device(false).expect("a D3D12 device");
        let got = run_textured(&host, &shader, &cases, &texels, w, h, false).expect("run");
        let want: Vec<u32> = texels.iter().map(|t| t[0]).collect();
        assert_eq!(got, want, "image_sample_b did not return the texel");
        eprintln!("image_sample_b: {} texels sampled", cases.len());
    }

    /// `image_store` of the case's four words to texel (`s0 & 3`, `s1 & 3`),
    /// read back with `image_load` in the same program: the stored x.
    #[cfg(feature = "difftest")]
    #[test]
    fn image_store_writes_the_texel() {
        let (w, h) = (4u32, 4u32);
        let texels = texture_texels(w, h);
        let cases: Vec<[u32; 4]> = (0..16u32)
            .map(|i| [0xDEAD_0000 + i, 0xBEEF_0000 + i * 0x100, 0x1234_0000 + i, 0x5678_0000 + i])
            .collect();
        let mut words = vec![s_mov_b32(5, 0x80)];
        words.extend_from_slice(&s_load_wide_off(3, 8, 4, 32)); // UAV image descriptor, entry 1
        words.extend_from_slice(&s_load_dwordx4_off(20, 4, 64)); // output buffer, entry 2 (byte 64)
        for (dst, src) in [(4u8, 0u8), (5, 1), (6, 2), (7, 3)] {
            words.push(vop1(0x001, dst, sgpr(src)));
        }
        words.push(0x7E14_0283); // v_mov_b32 v10, 3
        words.push(0x3610_1400); // v_and_b32 v8, s0, v10
        words.push(0x3612_1400); // v_and_b32 v9, s1, v10
        words.push(0xF020_0F08); // image_store v[4], v[8], s[8:15], dmask xyzw
        words.push(0x0002_0408);
        words.push(0xF000_0108); // image_load v0, v[8], s[8:15], dmask x
        words.push(0x0002_0008);
        words.extend_from_slice(&buffer_store_dword(0, 20, 0));
        words.push(S_ENDPGM);
        let shader = texture_cs(
            words,
            11,
            vec![image_used(ResourceType::Uav, 8, 8), image_used(ResourceType::Uav, 16, 4)],
        );
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = checked_device(false).expect("a D3D12 device");
        let got = run_textured(&host, &shader, &cases, &texels, w, h, true).expect("run");
        let want: Vec<u32> = cases.iter().map(|c| c[0]).collect();
        assert_eq!(got, want, "image_store did not write the texel");
        eprintln!("image_store: {} texels written and read back", cases.len());
    }

    /// `image_atomic_umin` / `image_atomic_or` on an `R32_UINT` texel: each
    /// case atomically applies its value (s2) to texel (`s0 & 3`, `s1 & 3`),
    /// then `image_load` reads the texel back. The texels start at
    /// `0x3F80_0000 + i`, so the two operations disagree on most cases.
    #[cfg(feature = "difftest")]
    #[test]
    fn image_atomic_umin_and_or_apply_to_the_texel() {
        let (w, h) = (4u32, 4u32);
        let texels = texture_texels(w, h);
        let vals = [0u32, 0xFFFF_FFFF, 0x0000_FFFF, 0xF000_0000, 0x3F80_0000];
        let cases: Vec<[u32; 4]> = (0..w * h)
            .map(|i| [i % w, i / w, vals[i as usize % vals.len()], 0])
            .collect();
        let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
        let host = checked_device(false).expect("a D3D12 device");
        let apply: [(u32, &str, fn(u32, u32) -> u32); 3] = [
            (0xF054_0108, "umin", u32::min),
            (0xF064_0108, "or", |a, b| a | b),
            (0xF044_0108, "add", u32::wrapping_add),
        ];
        for (word, name, f) in apply {
            let mut words = vec![s_mov_b32(5, 0x80)];
            words.extend_from_slice(&s_load_wide_off(3, 8, 4, 32)); // UAV image descriptor, entry 1
            words.extend_from_slice(&s_load_dwordx4_off(20, 4, 64)); // output buffer, entry 2
            words.push(vop1(0x001, 4, sgpr(2))); // v4 = value
            words.push(vop1(0x001, 8, sgpr(0))); // v8 = u
            words.push(vop1(0x001, 9, sgpr(1))); // v9 = v
            words.push(word); // image_atomic_* v4, v[8], s[8:15]
            words.push(0x0002_0408);
            words.push(0xF000_0108); // image_load v0, v[8], s[8:15], dmask x
            words.push(0x0002_0008);
            words.extend_from_slice(&buffer_store_dword(0, 20, 0));
            words.push(S_ENDPGM);
            let shader = texture_cs(
                words,
                10,
                vec![image_used(ResourceType::Uav, 8, 8), image_used(ResourceType::Uav, 16, 4)],
            );
            let got = run_textured_fmt(
                &host,
                &shader,
                &cases,
                &texels,
                w,
                h,
                true,
                1,
                DXGI_FORMAT_R32_UINT,
            )
            .expect(name);
            let want: Vec<u32> = (0..w * h)
                .map(|i| f(texels[i as usize][0], cases[i as usize][2]))
                .collect();
            assert_eq!(got, want, "image_atomic_{name}");
        }
        eprintln!("image_atomic_umin/or: {} texels", cases.len());
    }
}

