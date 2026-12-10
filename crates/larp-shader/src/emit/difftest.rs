//! ISA differential harness: translate the COMPR=0 records of the real-game
//! corpus to DXIL for `Project-Leonida`'s `batch_exec` runner.
//!
//! Test-only and behind the non-default `difftest` feature: the production
//! translation path and `cargo test -p larp-shader --release` are unchanged.
//!
//! Input (env `ISADIFF_MANIFEST`): one record per line
//!   id \t hex-code \t exp-dword-index \t en \t compr \t dwords
//! Output (env `ISADIFF_OUT`): `<id>.dxil` for every record that translates.
//!
//! The EXP target is moved from mrt0 to mrt1 (TGT bits [9:4]) so the export
//! lands on the `R32G32B32A32_UINT` mirror that `batch_exec` compares; the
//! channel bits are unchanged.
#![cfg(all(test, feature = "difftest", windows))]

use super::container::SigElement;
use crate::native::{HwStage, NativeProgram, StageIo};
use crate::{io, ir, resource, structure};

fn parse_hex(hex: &str) -> Vec<u8> {
    let bytes = hex.as_bytes();
    assert!(bytes.len() % 8 == 0, "hex length is not whole dwords");
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for i in (0..bytes.len()).step_by(2) {
        out.push(u8::from_str_radix(&hex[i..i + 2], 16).expect("hex byte"));
    }
    out
}

fn target1() -> SigElement {
    SigElement {
        name: "SV_Target".to_string(),
        index: 1,
        kind: 16,
        comp: 5,
        interp: 0,
        row: Some(1),
        col: 0,
        cols: 4,
        usage: 0xF,
        half: false,
    }
}

#[test]
fn emit_dxil_for_isadiff() {
    let manifest = std::env::var("ISADIFF_MANIFEST").expect("ISADIFF_MANIFEST");
    let outdir = std::env::var("ISADIFF_OUT").expect("ISADIFF_OUT");
    std::fs::create_dir_all(&outdir).expect("create outdir");
    let text = std::fs::read_to_string(&manifest).expect("read manifest");

    let mut ok = 0usize;
    let mut err = 0usize;
    let refused: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let f: Vec<&str> = line.split('\t').collect();
        if f.len() < 6 {
            eprintln!("MALFORMED {line}");
            err += 1;
            continue;
        }
        let id = f[0];
        let exp_dword: usize = f[2].parse().expect("exp dword");
        let en: u32 = f[3].parse().expect("en");
        let compr: u32 = f[4].parse().expect("compr");
        let mut code = parse_hex(f[1]);
        // TGT bits [9:4] -> mrt1, leaving EN/COMPR/DONE/VM untouched.
        let at = exp_dword * 4;
        let w = u32::from_le_bytes(code[at..at + 4].try_into().unwrap());
        let w = (w & !0x3F0) | (1 << 4);
        code[at..at + 4].copy_from_slice(&w.to_le_bytes());

        let native = NativeProgram {
            stage: HwStage::Ps,
            wave64: false,
            vgprs: 1,
            layout: Vec::new(),
            used: Vec::new(),
            io: StageIo::Ps {
                inputs: Vec::new(),
                input_addr: 0,
                db_shader_control: 0,
                patches: Vec::new(),
            },
            code,
        };

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let p = ir::build(&native.code, native.wave64, native.vgprs)?;
            let st = structure::structure(&p)?;
            let res = resource::track(&p, &native.layout, native.stage, Some(&st))?;
            let io = io::raise(&p, &native)?;
            let l = super::lower::lower(&super::lower::Parts {
                native: &native,
                p: &p,
                st: &st,
                io: &io,
                res: &res,
                inputs: Vec::new(),
                outputs: vec![target1()],
                prims: Vec::new(),
                mesh_stride: 0,
            })?;
            Ok::<_, crate::ShaderError>(l.dxil)
        }));

        match result {
            Ok(Ok(dxil)) => {
                std::fs::write(format!("{outdir}/{id}.dxil"), &dxil).expect("write dxil");
                println!("OK {id} en={en} compr={compr} bytes={}", dxil.len());
                ok += 1;
            }
            Ok(Err(e)) => {
                println!("ERR {id} {e}");
                err += 1;
            }
            Err(_) => {
                println!("PANIC {id}");
                err += 1;
            }
        }
    }
    for r in &refused {
        println!("REFUSED {r}");
    }
    println!("SUMMARY ok={ok} err={err} refused={}", refused.len());
    assert_eq!(err, 0, "some records failed to translate");
}

/// Flat interpolation: `v_interp_mov_f32 v0..v3, p0, attr2, chan 0..3` over a
/// TEXCOORD2 nointerpolation input at signature row 3. Written as a pixel
/// shader for `batch_exec` (EXP target moved to mrt1, the uint mirror).
#[test]
fn emit_interp_mov_dxil() {
    let outdir = std::env::var("ISADIFF_INTERP_OUT").expect("ISADIFF_INTERP_OUT");
    std::fs::create_dir_all(&outdir).expect("create outdir");
    let code: Vec<u32> = vec![
        0xC802_0802, // v_interp_mov_f32 v0, p0, attr2, chan0
        0xC806_0902, // v1, chan1
        0xC80A_0A02, // v2, chan2
        0xC80E_0B02, // v3, chan3
        0xF800_181F, 0x0302_0100, // EXP mrt1, v0..v3 (EN=0xF, COMPR=0, DONE=1, VM=1)
        0xBF81_0000, // S_ENDPGM
    ];
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let native = NativeProgram {
        stage: HwStage::Ps,
        wave64: false,
        vgprs: 4,
        layout: Vec::new(),
        used: Vec::new(),
        io: StageIo::Ps {
            inputs: vec![crate::native::PsInput {
                usage: crate::native::Usage::Other(5),
                row: 3,
                mask: 0xF,
                attr: 2,
                flat: true,
                fp16: false,
                pack2: false,
                row2: 0,
            }],
            input_addr: 0,
            db_shader_control: 0,
            patches: Vec::new(),
        },
        code: bytes,
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource");
    let io = io::raise(&p, &native).expect("io::raise");
    let input = SigElement {
        name: "TEXCOORD".to_string(),
        index: 2,
        kind: 0,
        comp: 5,
        interp: 1,
        row: Some(3),
        col: 0,
        cols: 4,
        usage: 0xF,
        half: false,
    };
    let l = super::lower::lower(&super::lower::Parts {
        native: &native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: vec![input],
        outputs: vec![target1()],
        prims: Vec::new(),
        mesh_stride: 0,
    })
    .expect("lower");
    std::fs::write(format!("{outdir}/1.dxil"), &l.dxil).expect("write dxil");
    println!("INTERP OK bytes={}", l.dxil.len());
}

/// Perspective-centre interpolation: the P1/P2 pair for each channel of
/// TEXCOORD0 (signature row 1, attribute 0). Destinations are v2..v5 so the
/// barycentric sources v0/v1 are never overwritten; EXP exports v2..v5.
#[test]
fn emit_interp_p1p2_dxil() {
    let outdir = std::env::var("ISADIFF_INTERP_OUT").expect("ISADIFF_INTERP_OUT");
    std::fs::create_dir_all(&outdir).expect("create outdir");
    let code: Vec<u32> = vec![
        0xC808_0000, 0xC809_0001, // c0: P1/P2 -> v2, attr0, chan0
        0xC80C_0100, 0xC80D_0101, // c1: -> v3, chan1
        0xC810_0200, 0xC811_0201, // c2: -> v4, chan2
        0xC814_0300, 0xC815_0301, // c3: -> v5, chan3
        0xF800_181F, 0x0504_0302, // EXP mrt1, v2..v5
        0xBF81_0000, // S_ENDPGM
    ];
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let native = NativeProgram {
        stage: HwStage::Ps,
        wave64: false,
        vgprs: 6,
        layout: Vec::new(),
        used: Vec::new(),
        io: StageIo::Ps {
            inputs: vec![crate::native::PsInput {
                usage: crate::native::Usage::Other(5),
                row: 1,
                mask: 0xF,
                attr: 0,
                flat: false,
                fp16: false,
                pack2: false,
                row2: 0,
            }],
            input_addr: 2, // perspective-centre barycentrics in v0/v1
            db_shader_control: 0,
            patches: Vec::new(),
        },
        code: bytes,
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource");
    let io = io::raise(&p, &native).expect("io::raise");
    let input = SigElement {
        name: "TEXCOORD".to_string(),
        index: 0,
        kind: 0,
        comp: 9,
        interp: 2,
        row: Some(1),
        col: 0,
        cols: 4,
        usage: 0xF,
        half: false,
    };
    let l = super::lower::lower(&super::lower::Parts {
        native: &native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: vec![input],
        outputs: vec![target1()],
        prims: Vec::new(),
        mesh_stride: 0,
    })
    .expect("lower");
    std::fs::write(format!("{outdir}/1.dxil"), &l.dxil).expect("write dxil");
    println!("INTERP P1P2 OK bytes={}", l.dxil.len());
}

/// Same P1/P2 shape for TEXCOORD1 (signature row 2, attribute 1); the pixel
/// centre gives [2.5, 5, 7.5, 10] from the tombox-xshader silicon test.
#[test]
fn emit_interp_p1p2_attr1_dxil() {
    let outdir = std::env::var("ISADIFF_INTERP_OUT").expect("ISADIFF_INTERP_OUT");
    std::fs::create_dir_all(&outdir).expect("create outdir");
    let code: Vec<u32> = vec![
        0xC808_0400, 0xC809_0401, // c0: P1/P2 -> v2, attr1, chan0
        0xC80C_0500, 0xC80D_0501, // c1: -> v3, chan1
        0xC810_0600, 0xC811_0601, // c2: -> v4, chan2
        0xC814_0700, 0xC815_0701, // c3: -> v5, chan3
        0xF800_181F, 0x0504_0302, // EXP mrt1, v2..v5
        0xBF81_0000, // S_ENDPGM
    ];
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let native = NativeProgram {
        stage: HwStage::Ps,
        wave64: false,
        vgprs: 6,
        layout: Vec::new(),
        used: Vec::new(),
        io: StageIo::Ps {
            inputs: vec![crate::native::PsInput {
                usage: crate::native::Usage::Other(5),
                row: 2,
                mask: 0xF,
                attr: 1,
                flat: false,
                fp16: false,
                pack2: false,
                row2: 0,
            }],
            input_addr: 2,
            db_shader_control: 0,
            patches: Vec::new(),
        },
        code: bytes,
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource");
    let io = io::raise(&p, &native).expect("io::raise");
    let input = SigElement {
        name: "TEXCOORD".to_string(),
        index: 1,
        kind: 0,
        comp: 9,
        interp: 2,
        row: Some(2),
        col: 0,
        cols: 4,
        usage: 0xF,
        half: false,
    };
    let l = super::lower::lower(&super::lower::Parts {
        native: &native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: vec![input],
        outputs: vec![target1()],
        prims: Vec::new(),
        mesh_stride: 0,
    })
    .expect("lower");
    std::fs::write(format!("{outdir}/1.dxil"), &l.dxil).expect("write dxil");
    println!("INTERP P1P2 attr1 OK bytes={}", l.dxil.len());
}

/// 16-bit perspective-centre interpolation: a P1LL/P2_F16 pair per channel
/// of a half TEXCOORD0 (four 16-bit channels packed two per dword).
#[test]
fn emit_interp_p1ll_p2_f16_dxil() {
    let outdir = std::env::var("ISADIFF_INTERP_OUT").unwrap_or_else(|_| {
        std::env::temp_dir().join("larp-interp-f16").to_string_lossy().into_owned()
    });
    std::fs::create_dir_all(&outdir).expect("create outdir");
    let mut code: Vec<u32> = Vec::new();
    for k in 0..4u32 {
        // v_interp_p1ll_f16 v(2+k), v0, attr0.chan k
        code.push(0xD742_0000 | (2 + k));
        code.push(k << 6 | 0x100 << 9);
        // v_interp_p2_f16 v(2+k), v1, attr0.chan k, old dst v(2+k)
        code.push(0xD75A_0000 | (2 + k));
        code.push(k << 6 | 0x101 << 9 | (0x100 + 2 + k) << 18);
    }
    code.extend([0xF800_181F, 0x0504_0302, 0xBF81_0000]); // EXP mrt1, v2..v5; ENDPGM
    let bytes: Vec<u8> = code.iter().flat_map(|w| w.to_le_bytes()).collect();
    let native = NativeProgram {
        stage: HwStage::Ps,
        wave64: false,
        vgprs: 6,
        layout: Vec::new(),
        used: Vec::new(),
        io: StageIo::Ps {
            inputs: vec![crate::native::PsInput {
                usage: crate::native::Usage::Other(5),
                row: 1,
                mask: 0xF,
                attr: 0,
                flat: false,
                fp16: true,
                pack2: true,
                row2: 0,
            }],
            input_addr: 2,
            db_shader_control: 0,
            patches: Vec::new(),
        },
        code: bytes,
    };
    let p = ir::build(&native.code, native.wave64, native.vgprs).expect("ir::build");
    let st = structure::structure(&p).expect("structure");
    let res = resource::track(&p, &native.layout, native.stage, Some(&st)).expect("resource");
    let io = io::raise(&p, &native).expect("io::raise");
    let input = SigElement {
        name: "TEXCOORD".to_string(),
        index: 0,
        kind: 0,
        comp: 9,
        interp: 2,
        row: Some(1),
        col: 0,
        cols: 8,
        usage: 0xF,
        half: true,
    };
    let l = super::lower::lower(&super::lower::Parts {
        native: &native,
        p: &p,
        st: &st,
        io: &io,
        res: &res,
        inputs: vec![input],
        outputs: vec![target1()],
        prims: Vec::new(),
        mesh_stride: 0,
    })
    .expect("lower");
    std::fs::write(format!("{outdir}/1.dxil"), &l.dxil).expect("write dxil");
    println!("INTERP P1LL/P2_F16 OK bytes={}", l.dxil.len());
}
