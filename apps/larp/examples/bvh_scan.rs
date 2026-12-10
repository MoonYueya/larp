// Read-only: per program, how many `image_bvh64_intersect_ray` it holds.
// Reads containers, decodes the native GFX10 code, prints one CSV line per program:
// hash,stage,count,instructions,name

use larp_shader::{Container, FourCC, gfx10, native_programs};

fn is_hex(b: u8) -> bool {
    b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
}

fn name_of(bytes: &[u8]) -> String {
    const SUFFIX: &[u8] = b"_Wrapped";
    let mut i = 0;
    while i + SUFFIX.len() <= bytes.len() {
        if &bytes[i..i + SUFFIX.len()] == SUFFIX {
            if i >= 9 && bytes[i - 9] == b'_' && (i - 8..i).all(|k| is_hex(bytes[k])) {
                let end = i - 9;
                let mut start = end;
                while start > 0 {
                    let b = bytes[start - 1];
                    if b.is_ascii_alphanumeric() || b == b'_' {
                        start -= 1;
                    } else {
                        break;
                    }
                }
                let name = &bytes[start..end];
                if name.len() >= 3 && name[0].is_ascii_alphabetic() {
                    return String::from_utf8_lossy(name).into_owned();
                }
            }
        }
        i += 1;
    }
    String::new()
}

fn main() {
    let dir = std::env::args().nth(1).expect("corpus dir");
    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("read dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    for path in files {
        let Ok(bytes) = std::fs::read(&path) else { continue };
        let hash = blake3::hash(&bytes).to_hex()[..16].to_owned();
        let name = name_of(&bytes);
        let Ok(container) = Container::parse(&bytes) else { continue };
        let Some(dxil) = container.part(FourCC::DXIL).map(|p| p.data) else { continue };
        let Ok(programs) = native_programs(dxil) else { continue };
        for p in programs {
            let Ok(insts) = gfx10::decode(&p.code) else { continue };
            let n = insts.iter().filter(|i| i.name() == Some("image_bvh64_intersect_ray")).count();
            println!("{hash},{:?},{n},{},{}", p.stage, insts.len(), name);
        }
    }
}
