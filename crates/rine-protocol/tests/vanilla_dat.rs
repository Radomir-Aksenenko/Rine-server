//! Re-encoding files written by the vanilla 26.3 server must give the same
//! bytes (key order of the Java HashMap included). Skips when the vanilla
//! run folder is absent.

use rine_protocol::nbt::{io, Accounter};
use std::io::Read;

fn check_dir(dir: &std::path::Path, seen: &mut usize) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            check_dir(&p, seen);
            continue;
        }
        if p.extension().and_then(|s| s.to_str()) != Some("dat") {
            continue;
        }
        let gz = std::fs::read(&p).unwrap();
        let mut raw = Vec::new();
        if flate2::read::GzDecoder::new(&gz[..]).read_to_end(&mut raw).is_err() {
            continue;
        }
        let tag = io::read(&raw, &mut Accounter::unlimited()).unwrap();
        assert!(io::write(&tag) == raw, "bytes differ after re-encoding {}", p.display());
        *seen += 1;
    }
}

#[test]
fn vanilla_dat_files_reencode_byte_identical() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../vanilla-data/run/world");
    let mut seen = 0;
    check_dir(&root, &mut seen);
    eprintln!("checked {seen} vanilla .dat files");
}
