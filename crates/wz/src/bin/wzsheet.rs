//! wzsheet - decode every canvas in an image and composite them into one PNG sheet.
//! An early compositing primitive: alpha-blit many sprites onto a shared RGBA buffer.
//! Usage: cargo run -p wz --bin wzsheet -- "<file>.wz" <Image.img> [out.png]

use std::env;
use std::fs::File;
use std::io::BufWriter;
use wz::img::{collect_canvases, decode_canvas, parse_image};
use wz::{crypto::WzKey, Kind, WzFile};

fn main() {
    let mut a = env::args().skip(1);
    let path = a.next().expect("usage: wzsheet <file.wz> <Image.img> [out.png]");
    let img = a.next().expect("need an image name");
    let out = a.next().unwrap_or_else(|| "sheet.png".to_string());

    let mut wz = WzFile::open(&path).expect("open");
    let iv = wz.detect_iv();
    let key = WzKey::new(iv, 0x20000);
    let root = wz.read_root(&key);
    let e = root
        .iter()
        .find(|e| e.name == img && e.kind == Kind::Image)
        .expect("image not found in root");
    let off = e.offset as usize;

    let val = parse_image(&mut wz.reader, off, &key);
    let mut canvases = Vec::new();
    collect_canvases(&val, &mut canvases);

    let data = wz.reader.all();
    let mut sprites: Vec<(u32, u32, Vec<u8>)> = Vec::new();
    for c in &canvases {
        if let Some(s) = decode_canvas(data, c, &key) {
            sprites.push(s);
        }
    }
    println!("{img}: {} canvases, {} decoded", canvases.len(), sprites.len());
    if sprites.is_empty() {
        println!("nothing to draw");
        return;
    }

    let n = sprites.len() as u32;
    let cols = (n as f64).sqrt().ceil() as u32;
    let rows = (n + cols - 1) / cols;
    let cellw = sprites.iter().map(|(w, _, _)| *w).max().unwrap() + 10;
    let cellh = sprites.iter().map(|(_, h, _)| *h).max().unwrap() + 10;
    let sw = cols * cellw;
    let sh = rows * cellh;

    let mut buf = vec![0u8; (sw * sh * 4) as usize];
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&[34, 32, 40, 255]); // dark ground so alpha shows
    }
    for (i, (w, h, rgba)) in sprites.iter().enumerate() {
        let i = i as u32;
        let cx = (i % cols) * cellw;
        let cy = (i / cols) * cellh;
        let ox = cx + (cellw - w) / 2;
        let oy = cy + (cellh - h) / 2;
        blit(&mut buf, sw, sh, rgba, *w, *h, ox, oy);
    }

    write_png(&out, sw, sh, &buf).expect("write png");
    println!("wrote {out} ({sw}x{sh}, {cols}x{rows} grid)");
}

/// Alpha-over blit a sprite onto the destination buffer at (ox, oy).
fn blit(dst: &mut [u8], dw: u32, dh: u32, src: &[u8], sw: u32, sh: u32, ox: u32, oy: u32) {
    for y in 0..sh {
        for x in 0..sw {
            let (dx, dy) = (ox + x, oy + y);
            if dx >= dw || dy >= dh {
                continue;
            }
            let si = ((y * sw + x) * 4) as usize;
            let di = ((dy * dw + dx) * 4) as usize;
            let a = src[si + 3] as u32;
            if a == 0 {
                continue;
            }
            for c in 0..3 {
                let s = src[si + c] as u32;
                let d = dst[di + c] as u32;
                dst[di + c] = ((s * a + d * (255 - a)) / 255) as u8;
            }
            dst[di + 3] = 255;
        }
    }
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
