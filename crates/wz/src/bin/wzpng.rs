//! wzpng - decode the first decodable canvas inside a top-level image to a PNG.
//! Usage: cargo run -p wz --bin wzpng -- "<file>.wz" [Image.img] [out.png]

use std::env;
use std::fs::File;
use std::io::BufWriter;
use wz::img::{collect_canvases, decode_canvas, parse_image};
use wz::{crypto::WzKey, Kind, WzFile};

fn main() {
    let mut a = env::args().skip(1);
    let path = a.next().expect("usage: wzpng <file.wz> [Image.img] [out.png]");
    let img_name = a.next();
    let out = a.next().unwrap_or_else(|| "out.png".to_string());

    let mut wz = WzFile::open(&path).expect("failed to open wz");
    let iv = wz.detect_iv();
    let key = WzKey::new(iv, 0x20000);
    let root = wz.read_root(&key);

    let (name, off) = match &img_name {
        Some(n) if n.contains('/') => {
            let segs: Vec<&str> = n.split('/').collect();
            wz.find_image_path(&segs, &key).expect("path not found")
        }
        Some(n) => {
            let e = root.iter().find(|e| &e.name == n).expect("image not found");
            (e.name.clone(), e.offset as usize)
        }
        None => {
            let e = root.iter().find(|e| e.kind == Kind::Image).expect("no image in root");
            (e.name.clone(), e.offset as usize)
        }
    };
    println!("image: {name} @ 0x{off:X}");

    let val = parse_image(&mut wz.reader, off, &key);
    let mut canvases = Vec::new();
    collect_canvases(&val, &mut canvases);
    println!("canvases in tree: {}", canvases.len());

    for c in &canvases {
        if let Some((w, h, rgba)) = decode_canvas(wz.reader.all(), c, &key) {
            println!("decoded: {w}x{h}  format={}  ({} RGBA bytes)", c.format, rgba.len());
            write_png(&out, w, h, &rgba).expect("write png");
            println!("wrote {out}");
            return;
        }
    }
    println!("no decodable canvas found (formats present may be unsupported yet)");
}

fn write_png(path: &str, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<()> {
    let file = File::create(path)?;
    let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc
        .write_header()
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    wr.write_image_data(rgba)
        .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;
    Ok(())
}
