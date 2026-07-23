//! wzdump - print a WZ file's header and resolved version.
//! Usage: cargo run -p wz --bin wzdump -- "<path to file>.wz"

use std::env;
use wz::WzFile;

fn main() {
    let path = match env::args().nth(1) {
        Some(p) => p,
        None => {
            eprintln!("usage: wzdump <file.wz>");
            std::process::exit(2);
        }
    };

    let wz = WzFile::open(&path).expect("failed to open wz");

    println!("file:             {}", path);
    println!("signature:        PKG1 (ok)");
    println!("file_size field:  {}", wz.file_size);
    println!("data start:       {} (0x{:X})", wz.fstart, wz.fstart);
    println!("copyright:        {:?}", wz.copyright);
    println!("enc_version:      {} (0x{:04X})", wz.enc_version, wz.enc_version);
    println!("version candidates: {:?}", wz.version_candidates());
    println!("chosen version:   {} (hash 0x{:08X})", wz.version, wz.version_hash);
}
