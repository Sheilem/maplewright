//! wztree - detect the WZ region key and print the root directory.
//! Usage: cargo run -p wz --bin wztree -- "<path to file>.wz"

use std::env;
use wz::{crypto::WzKey, WzFile};

fn main() {
    let path = match env::args().nth(1) {
        Some(p) => p,
        None => {
            eprintln!("usage: wztree <file.wz>");
            std::process::exit(2);
        }
    };

    let mut wz = WzFile::open(&path).expect("failed to open wz");
    let iv = wz.detect_iv();
    let key = WzKey::new(iv, 0x10000);
    let entries = wz.read_root(&key);

    println!("file:    {}", path);
    println!("version: {}", wz.version);
    println!("iv:      {:02X?}", iv);
    println!("root entries: {}", entries.len());
    for e in &entries {
        println!(
            "  {:<6} {:<26} size={:<9} off=0x{:08X}",
            format!("{:?}", e.kind),
            e.name,
            e.size,
            e.offset
        );
    }
}
