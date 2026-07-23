//! Compare two renders pixel for pixel and say where they differ.
//!
//!   imgdiff <a.png> <b.png> [--offset-a X Y] [--offset-b X Y] [--size W H] [-o diff.png]
//!
//! Sprite positions can be checked by searching for known art, but a background cannot: it is one
//! big image, and "is it in the right place" is a question about every pixel at once. This answers
//! it by differencing a region of each file and reporting the mean error, plus the best alignment
//! found by sliding one against the other - so a misplaced backdrop reports the exact offset that
//! would fix it instead of just "looks off".

use client::decode_png;

fn write_png(path: &str, w: i32, h: i32, rgba: &[u8]) {
    if let Some(dir) = std::path::Path::new(path).parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let Ok(f) = std::fs::File::create(path) else { return };
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    if let Ok(mut wr) = enc.write_header() {
        let _ = wr.write_image_data(rgba);
    }
}

struct Img {
    w: i32,
    h: i32,
    px: Vec<u8>,
}

impl Img {
    fn at(&self, x: i32, y: i32) -> [u8; 3] {
        if x < 0 || y < 0 || x >= self.w || y >= self.h {
            return [0, 0, 0];
        }
        let i = ((y * self.w + x) * 4) as usize;
        [self.px[i], self.px[i + 1], self.px[i + 2]]
    }
}

/// Mean absolute RGB error over a region, with `b` shifted by (dx, dy).
fn error(a: &Img, ao: (i32, i32), b: &Img, bo: (i32, i32), size: (i32, i32), d: (i32, i32)) -> f64 {
    let mut sum = 0.0f64;
    let mut n = 0u64;
    // Every fourth pixel is plenty to rank alignments and is sixteen times faster.
    let step = 2;
    let mut y = 0;
    while y < size.1 {
        let mut x = 0;
        while x < size.0 {
            let pa = a.at(ao.0 + x, ao.1 + y);
            let pb = b.at(bo.0 + x + d.0, bo.1 + y + d.1);
            for c in 0..3 {
                sum += (pa[c] as i32 - pb[c] as i32).unsigned_abs() as f64;
            }
            n += 3;
            x += step;
        }
        y += step;
    }
    if n == 0 {
        f64::MAX
    } else {
        sum / n as f64
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: imgdiff <a.png> <b.png> [--offset-a X Y] [--offset-b X Y] [--size W H] [-o diff.png]");
        std::process::exit(2);
    }
    let mut ao = (0, 0);
    let mut bo = (0, 0);
    let mut size: Option<(i32, i32)> = None;
    let mut out = "diff.png".to_string();
    let mut i = 2;
    let num = |s: Option<&String>| -> i32 { s.and_then(|v| v.parse().ok()).unwrap_or(0) };
    while i < args.len() {
        match args[i].as_str() {
            "--offset-a" => {
                ao = (num(args.get(i + 1)), num(args.get(i + 2)));
                i += 3;
            }
            "--offset-b" => {
                bo = (num(args.get(i + 1)), num(args.get(i + 2)));
                i += 3;
            }
            "--size" => {
                size = Some((num(args.get(i + 1)), num(args.get(i + 2))));
                i += 3;
            }
            "-o" => {
                out = args.get(i + 1).cloned().unwrap_or(out);
                i += 2;
            }
            _ => i += 1,
        }
    }

    let load = |p: &str| -> Img {
        let bytes = std::fs::read(p).unwrap_or_else(|e| {
            eprintln!("cannot read {p}: {e}");
            std::process::exit(1);
        });
        let (w, h, px) = decode_png(&bytes);
        Img { w, h, px }
    };
    let a = load(&args[0]);
    let b = load(&args[1]);
    let size = size.unwrap_or((
        (a.w - ao.0).min(b.w - bo.0).max(0),
        (a.h - ao.1).min(b.h - bo.1).max(0),
    ));
    println!("a {}x{} at {:?}   b {}x{} at {:?}   region {:?}", a.w, a.h, ao, b.w, b.h, bo, size);

    let here = error(&a, ao, &b, bo, size, (0, 0));
    println!("mean RGB error as aligned: {here:.2}/255");

    // Slide b against a to find the alignment that would agree best. If that is not (0,0), the
    // difference is placement rather than content, and this says by how much.
    let (mut best, mut bd) = (here, (0, 0));
    for dy in -24..=24 {
        for dx in -24..=24 {
            if dx == 0 && dy == 0 {
                continue;
            }
            let e = error(&a, ao, &b, bo, size, (dx, dy));
            if e < best {
                best = e;
                bd = (dx, dy);
            }
        }
    }
    if bd == (0, 0) {
        println!("best alignment is where it already is - any difference is content, not offset");
    } else {
        println!(
            "best alignment: shift b by {:+},{:+} -> error {best:.2} (from {here:.2})",
            bd.0, bd.1
        );
    }

    let mut d = vec![0u8; (size.0 * size.1 * 4) as usize];
    for y in 0..size.1 {
        for x in 0..size.0 {
            let pa = a.at(ao.0 + x, ao.1 + y);
            let pb = b.at(bo.0 + x, bo.1 + y);
            let e = ((pa[0] as i32 - pb[0] as i32).abs()
                + (pa[1] as i32 - pb[1] as i32).abs()
                + (pa[2] as i32 - pb[2] as i32).abs())
                / 3;
            // Amplified, so a few units of difference are actually visible.
            let v = (e * 4).min(255) as u8;
            let o = ((y * size.0 + x) * 4) as usize;
            d[o] = v;
            d[o + 1] = if e < 8 { v / 3 } else { 0 };
            d[o + 2] = if e < 8 { v / 3 } else { 0 };
            d[o + 3] = 255;
        }
    }
    write_png(&out, size.0, size.1, &d);
    println!("wrote {out}");
}
