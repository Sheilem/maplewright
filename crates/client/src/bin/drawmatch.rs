//! Turn a captured Direct3D draw list into a `.layout` file.
//!
//! `d3dhook` records every quad the real client draws: which texture, which sub-rectangle of it,
//! and where on the 800x600 back buffer it landed. This reads that back, works out *which sprite*
//! each quad is by comparing the pixels against the ones `wzui` extracts, and writes the same
//! `name x y err` file `uimatch` produces - so the client reads the result without any change.
//!
//!   drawmatch <frames/x.log> [uidir] [out.layout]
//!
//! Three things make this more than a straight translation:
//!
//! - **Tiles.** The client cuts anything wider or taller than a texture page into pieces and draws
//!   them side by side. A 368-pixel sprite arrives as 256 + 112. Adjacent quads are stitched back
//!   into one image before matching, or nothing would ever match.
//! - **Quantisation.** Textures are uploaded as A4R4G4B4, four bits a channel, so a match is never
//!   bit-exact against our eight-bit PNGs. Comparison allows for exactly that much loss and no
//!   more.
//! - **Repeats.** Every frame redraws everything, so the same sprite is matched hundreds of times.
//!   Results are cached on the composited pixels, and the reported position is the one the sprite
//!   held in the most frames - which also makes animation visible, as a sprite with many positions.

use std::collections::HashMap;

use client::decode_png;

/// One texture as the hook dumped it: a tiny header, then tightly packed rows.
struct Tex {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

/// A UI sprite as `wzui` extracted it.
struct Sprite {
    name: String,
    w: i32,
    h: i32,
    rgba: Vec<u8>,
}

#[derive(Clone, Copy)]
struct Quad {
    tex: i64,
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    u0: f32,
    v0: f32,
    u1: f32,
    v1: f32,
    col: u32,
    blend: (u32, u32, u32),
}

impl Quad {
    /// The client offsets vertices by half a pixel so texels land on pixel centres; undo that to
    /// get back to whole pixels.
    fn dest(&self) -> (i32, i32, i32, i32) {
        (
            (self.x0 + 0.5).round() as i32,
            (self.y0 + 0.5).round() as i32,
            (self.x1 - self.x0).round() as i32,
            (self.y1 - self.y0).round() as i32,
        )
    }
    fn src(&self, t: &Tex) -> (i32, i32, i32, i32) {
        let sx = (self.u0 * t.w as f32).round() as i32;
        let sy = (self.v0 * t.h as f32).round() as i32;
        let sw = ((self.u1 - self.u0) * t.w as f32).round() as i32;
        let sh = ((self.v1 - self.v0) * t.h as f32).round() as i32;
        (sx, sy, sw, sh)
    }
}

fn expand4(v: u16, shift: u32) -> u8 {
    // 0..15 spread over 0..255 the way a 4-bit channel is meant to be widened: 0xF -> 0xFF.
    (((v >> shift) & 0xF) as u8) * 17
}

fn load_tex(path: &std::path::Path) -> Option<Tex> {
    let b = std::fs::read(path).ok()?;
    if b.len() < 16 || &b[0..4] != b"D3TX" {
        return None;
    }
    let w = u32::from_le_bytes(b[4..8].try_into().ok()?);
    let h = u32::from_le_bytes(b[8..12].try_into().ok()?);
    let fmt = u32::from_le_bytes(b[12..16].try_into().ok()?);
    let px = &b[16..];
    let n = (w * h) as usize;
    let mut rgba = vec![0u8; n * 4];
    match fmt {
        // A4R4G4B4 - what the client uses for anything with transparency.
        26 => {
            if px.len() < n * 2 {
                return None;
            }
            for i in 0..n {
                let v = u16::from_le_bytes([px[i * 2], px[i * 2 + 1]]);
                rgba[i * 4] = expand4(v, 8);
                rgba[i * 4 + 1] = expand4(v, 4);
                rgba[i * 4 + 2] = expand4(v, 0);
                rgba[i * 4 + 3] = expand4(v, 12);
            }
        }
        // R5G6B5 - opaque art, typically the map background.
        23 => {
            if px.len() < n * 2 {
                return None;
            }
            for i in 0..n {
                let v = u16::from_le_bytes([px[i * 2], px[i * 2 + 1]]);
                let r = ((v >> 11) & 0x1F) as u32;
                let g = ((v >> 5) & 0x3F) as u32;
                let b5 = (v & 0x1F) as u32;
                rgba[i * 4] = ((r * 255 + 15) / 31) as u8;
                rgba[i * 4 + 1] = ((g * 255 + 31) / 63) as u8;
                rgba[i * 4 + 2] = ((b5 * 255 + 15) / 31) as u8;
                rgba[i * 4 + 3] = 255;
            }
        }
        // A1R5G5B5 / X1R5G5B5
        24 | 25 => {
            if px.len() < n * 2 {
                return None;
            }
            for i in 0..n {
                let v = u16::from_le_bytes([px[i * 2], px[i * 2 + 1]]);
                let r = ((v >> 10) & 0x1F) as u32;
                let g = ((v >> 5) & 0x1F) as u32;
                let b5 = (v & 0x1F) as u32;
                rgba[i * 4] = ((r * 255 + 15) / 31) as u8;
                rgba[i * 4 + 1] = ((g * 255 + 15) / 31) as u8;
                rgba[i * 4 + 2] = ((b5 * 255 + 15) / 31) as u8;
                rgba[i * 4 + 3] = if fmt == 25 && v & 0x8000 == 0 { 0 } else { 255 };
            }
        }
        // A8R8G8B8 / X8R8G8B8, stored blue first.
        21 | 22 => {
            if px.len() < n * 4 {
                return None;
            }
            for i in 0..n {
                rgba[i * 4] = px[i * 4 + 2];
                rgba[i * 4 + 1] = px[i * 4 + 1];
                rgba[i * 4 + 2] = px[i * 4];
                rgba[i * 4 + 3] = if fmt == 21 { px[i * 4 + 3] } else { 255 };
            }
        }
        _ => return None,
    }
    Some(Tex { w, h, rgba })
}

fn load_sprites(dir: &str) -> Vec<Sprite> {
    let mut out = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        eprintln!("cannot read {dir}");
        return out;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(stem) = name.strip_suffix(".png") else { continue };
        let Ok(bytes) = std::fs::read(e.path()) else { continue };
        let (w, h, rgba) = decode_png(&bytes);
        if w > 0 && h > 0 {
            out.push(Sprite { name: stem.to_string(), w, h, rgba });
        }
    }
    out
}

fn parse_kv(tok: &str, key: &str) -> Option<f32> {
    tok.strip_prefix(key)?.parse().ok()
}

fn parse_frames(text: &str) -> Vec<Vec<Quad>> {
    let mut frames: Vec<Vec<Quad>> = Vec::new();
    for line in text.lines() {
        if line.starts_with("FRAME") {
            frames.push(Vec::new());
            continue;
        }
        if !line.starts_with("Q ") {
            continue;
        }
        let Some(cur) = frames.last_mut() else { continue };
        let mut q = Quad {
            tex: -1,
            x0: 0.0,
            y0: 0.0,
            x1: 0.0,
            y1: 0.0,
            u0: 0.0,
            v0: 0.0,
            u1: 1.0,
            v1: 1.0,
            col: 0xFFFF_FFFF,
            blend: (0, 0, 0),
        };
        for tok in line.split_whitespace().skip(1) {
            if let Some(v) = tok.strip_prefix("t=") {
                q.tex = v.parse().unwrap_or(-1);
            } else if let Some(v) = parse_kv(tok, "x0=") {
                q.x0 = v;
            } else if let Some(v) = parse_kv(tok, "y0=") {
                q.y0 = v;
            } else if let Some(v) = parse_kv(tok, "x1=") {
                q.x1 = v;
            } else if let Some(v) = parse_kv(tok, "y1=") {
                q.y1 = v;
            } else if let Some(v) = parse_kv(tok, "u0=") {
                q.u0 = v;
            } else if let Some(v) = parse_kv(tok, "v0=") {
                q.v0 = v;
            } else if let Some(v) = parse_kv(tok, "u1=") {
                q.u1 = v;
            } else if let Some(v) = parse_kv(tok, "v1=") {
                q.v1 = v;
            } else if let Some(v) = tok.strip_prefix("col=") {
                q.col = u32::from_str_radix(v, 16).unwrap_or(0xFFFF_FFFF);
            } else if let Some(v) = parse_kv(tok, "ab=") {
                q.blend.0 = v as u32;
            } else if let Some(v) = parse_kv(tok, "sb=") {
                q.blend.1 = v as u32;
            } else if let Some(v) = parse_kv(tok, "db=") {
                q.blend.2 = v as u32;
            }
        }
        cur.push(q);
    }
    frames
}

/// Stitch runs of adjacent quads back into whole sprites.
///
/// A run is a sprite when its quads exactly fill their own bounding box: no gaps, no overlap. That
/// is true of the client's tiling and of nothing else, so this will not glue two unrelated sprites
/// together just because they happen to touch - two images drawn at the same place overlap, which
/// doubles the area and fails the test.
///
/// The check has to be on the *longest* prefix that fills its box, not on every step. A sprite
/// taller than one texture page arrives row by row, and a half-finished second row does not fill
/// anything: stopping at the first failure would cut every tall sprite into single rows.
fn merge_tiles(quads: &[Quad]) -> Vec<Vec<usize>> {
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut i = 0;
    while i < quads.len() {
        let (mut bx0, mut by0, w0, h0) = quads[i].dest();
        let (mut bx1, mut by1) = (bx0 + w0, by0 + h0);
        let mut area = (w0 * h0) as i64;
        let mut best_end = i + 1; // last index where the run filled its bounding box
        let mut j = i + 1;
        while j < quads.len() {
            let q = &quads[j];
            if q.col != quads[i].col || q.blend != quads[i].blend || q.tex < 0 {
                break;
            }
            let (x, y, w, h) = q.dest();
            if w <= 0 || h <= 0 {
                break;
            }
            let (nx0, ny0) = (bx0.min(x), by0.min(y));
            let (nx1, ny1) = (bx1.max(x + w), by1.max(y + h));
            let narea = area + (w * h) as i64;
            let bbox = (nx1 - nx0) as i64 * (ny1 - ny0) as i64;
            // Overlap means these are separate sprites, not tiles of one.
            if narea > bbox {
                break;
            }
            bx0 = nx0;
            by0 = ny0;
            bx1 = nx1;
            by1 = ny1;
            area = narea;
            j += 1;
            if narea == bbox {
                best_end = j;
            }
        }
        groups.push((i..best_end).collect());
        i = best_end;
    }
    groups
}

/// Paint a merged run into one RGBA image, and return it with its top-left corner.
fn composite(quads: &[Quad], idx: &[usize], texs: &HashMap<i64, Tex>) -> Option<(i32, i32, i32, i32, Vec<u8>)> {
    let (mut bx0, mut by0) = (i32::MAX, i32::MAX);
    let (mut bx1, mut by1) = (i32::MIN, i32::MIN);
    for &k in idx {
        let (x, y, w, h) = quads[k].dest();
        bx0 = bx0.min(x);
        by0 = by0.min(y);
        bx1 = bx1.max(x + w);
        by1 = by1.max(y + h);
    }
    let (w, h) = (bx1 - bx0, by1 - by0);
    if w <= 0 || h <= 0 || w > 2048 || h > 2048 {
        return None;
    }
    let mut out = vec![0u8; (w * h * 4) as usize];
    for &k in idx {
        let q = &quads[k];
        let t = texs.get(&q.tex)?;
        let (sx, sy, sw, sh) = q.src(t);
        let (dx, dy, dw, dh) = q.dest();
        // Anything scaled is not a sprite blit and cannot be matched pixel for pixel.
        if sw != dw || sh != dh {
            return None;
        }
        for row in 0..dh {
            let ty = sy + row;
            if ty < 0 || ty >= t.h as i32 {
                continue;
            }
            for col in 0..dw {
                let tx = sx + col;
                if tx < 0 || tx >= t.w as i32 {
                    continue;
                }
                let s = ((ty * t.w as i32 + tx) * 4) as usize;
                let d = (((dy - by0 + row) * w + (dx - bx0 + col)) * 4) as usize;
                out[d..d + 4].copy_from_slice(&t.rgba[s..s + 4]);
            }
        }
    }
    Some((bx0, by0, w, h, out))
}

/// Mean per-channel error between a captured sprite and one of ours.
///
/// Colour in fully transparent pixels is meaningless - the WZ decoder and the client's uploader
/// need not agree there - so only alpha is compared where the sprite is see-through.
fn compare_parts(a: &[u8], b: &[u8]) -> (f32, f32) {
    let n = a.len() / 4;
    if n == 0 {
        return (f32::MAX, f32::MAX);
    }
    let mut alpha_err = 0.0f64;
    let mut rgb_err = 0.0f64;
    let mut rgb_n = 0usize;
    for i in 0..n {
        let (pa, pb) = (&a[i * 4..i * 4 + 4], &b[i * 4..i * 4 + 4]);
        alpha_err += (pa[3] as i32 - pb[3] as i32).unsigned_abs() as f64;
        if pa[3] > 24 && pb[3] > 24 {
            for c in 0..3 {
                rgb_err += (pa[c] as i32 - pb[c] as i32).unsigned_abs() as f64;
            }
            rgb_n += 3;
        }
    }
    (
        (alpha_err / n as f64) as f32,
        if rgb_n > 0 { (rgb_err / rgb_n as f64) as f32 } else { 0.0 },
    )
}

fn compare(a: &[u8], b: &[u8]) -> f32 {
    let (ae, ce) = compare_parts(a, b);
    0.5 * ae + 0.5 * ce
}

fn write_png(path: &str, w: i32, h: i32, rgba: &[u8]) {
    let Ok(f) = std::fs::File::create(path) else { return };
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    if let Ok(mut wr) = enc.write_header() {
        let _ = wr.write_image_data(rgba);
    }
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let Some(log_path) = a.first() else {
        eprintln!("usage: drawmatch <frames/x.log> [uidir] [out.layout]");
        std::process::exit(2);
    };
    let uidir = a.get(1).cloned().unwrap_or_else(|| "crates/web/assets/ui".into());
    let dump = a.iter().any(|s| s == "--dump");
    let log = std::path::Path::new(log_path);
    let cap_dir = log.parent().and_then(|p| p.parent()).unwrap_or(std::path::Path::new("."));
    let tex_dir = cap_dir.join("tex");

    let Ok(text) = std::fs::read_to_string(log) else {
        eprintln!("cannot read {log_path}");
        std::process::exit(1);
    };
    let frames = parse_frames(&text);
    if frames.is_empty() {
        eprintln!("{log_path} has no frames");
        std::process::exit(1);
    }

    // Textures are loaded once and shared: a capture references the same few dozen repeatedly.
    let mut texs: HashMap<i64, Tex> = HashMap::new();
    if let Ok(rd) = std::fs::read_dir(&tex_dir) {
        for e in rd.flatten() {
            let n = e.file_name().to_string_lossy().to_string();
            if let Some(id) = n.strip_suffix(".bin").and_then(|s| s.parse::<i64>().ok()) {
                if let Some(t) = load_tex(&e.path()) {
                    texs.insert(id, t);
                }
            }
        }
    }

    let sprites = load_sprites(&uidir);
    let mut by_size: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
    for (i, s) in sprites.iter().enumerate() {
        by_size.entry((s.w, s.h)).or_default().push(i);
    }
    println!("{} frames, {} textures, {} sprites", frames.len(), texs.len(), sprites.len());

    // Matching is by far the expensive part and the same sprite reappears every frame, so results
    // are keyed on the composited pixels.
    let mut cache: HashMap<u64, Option<(String, f32)>> = HashMap::new();
    // name -> position -> how many frames it was there
    let mut seen: HashMap<String, HashMap<(i32, i32), u32>> = HashMap::new();
    let mut unmatched: HashMap<(i32, i32), u32> = HashMap::new();
    let mut total_groups = 0u32;
    let mut matched_groups = 0u32;

    for quads in &frames {
        for idx in merge_tiles(quads) {
            let Some((x, y, w, h, rgba)) = composite(quads, &idx, &texs) else { continue };
            total_groups += 1;
            let key = fnv(&rgba);
            let hit = cache.entry(key).or_insert_with(|| {
                let cands = by_size.get(&(w, h))?;
                let mut best: Option<(String, f32)> = None;
                for &i in cands {
                    let e = compare(&rgba, &sprites[i].rgba);
                    if best.as_ref().map_or(true, |(_, be)| e < *be) {
                        best = Some((sprites[i].name.clone(), e));
                    }
                }
                // Four-bit quantisation costs at most 8 per channel; past about 12 it is a
                // different picture, not the same one stored coarsely.
                best.filter(|(_, e)| *e < 12.0)
            });
            match hit {
                Some((name, _)) => {
                    matched_groups += 1;
                    *seen.entry(name.clone()).or_default().entry((x, y)).or_insert(0) += 1;
                }
                None => {
                    let n = unmatched.entry((w, h)).or_insert(0);
                    // Save one example of each unmatched shape. A size that our sprite set does
                    // have but did not match is a bug in this tool, not a gap in the assets, and
                    // the only way to tell the two apart is to look at the picture.
                    if *n == 0 && dump {
                        let _ = std::fs::create_dir_all("_d3dcap/unmatched");
                        let have = by_size.contains_key(&(w, h));
                        let tag = if have { "SIZEEXISTS" } else { "nosize" };
                        write_png(
                            &format!("_d3dcap/unmatched/{w}x{h}_{tag}_{key:016x}.png"),
                            w,
                            h,
                            &rgba,
                        );
                        // Split the error so a rejection is diagnosable: alpha disagreeing means
                        // the two sides store transparency differently, colour disagreeing means
                        // it is genuinely a different picture.
                        if let Some(cands) = by_size.get(&(w, h)) {
                            let mut scored: Vec<_> = cands
                                .iter()
                                .map(|&i| (compare_parts(&rgba, &sprites[i].rgba), &sprites[i].name))
                                .collect();
                            scored.sort_by(|x, y| {
                                (x.0 .0 + x.0 .1).partial_cmp(&(y.0 .0 + y.0 .1)).unwrap()
                            });
                            for ((ae, ce), name) in scored.iter().take(3) {
                                println!("  {w}x{h}: {name} alpha_err={ae:.1} rgb_err={ce:.1}");
                            }
                        }
                    }
                    *n += 1;
                }
            }
        }
    }

    // The reported position is the one held in the most frames; extra positions mean the sprite
    // moves, which is worth saying out loud rather than silently averaging away.
    let mut rows: Vec<(String, i32, i32, usize, u32)> = seen
        .into_iter()
        .map(|(name, pos)| {
            let n_pos = pos.len();
            let (&(x, y), &count) = pos.iter().max_by_key(|(_, &c)| c).unwrap();
            (name, x, y, n_pos, count)
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = String::new();
    out.push_str("# Generated by drawmatch from a d3dhook capture of the real client.\n");
    out.push_str("# These are the client's own draw positions, not a measurement of a picture.\n");
    out.push_str(&format!("# source: {log_path}\n"));
    out.push_str("# name x y err   (err column is 0: this is not an estimate)\n");
    for (name, x, y, n_pos, _) in &rows {
        if *n_pos > 1 {
            out.push_str(&format!("# {name} was drawn at {n_pos} different positions (animated)\n"));
        }
        out.push_str(&format!("{name} {x} {y} 0\n"));
    }

    let default_out = format!("{}.layout", log.file_stem().unwrap_or_default().to_string_lossy());
    let out_path = a.get(2).cloned().unwrap_or(default_out);
    if let Err(e) = std::fs::write(&out_path, &out) {
        eprintln!("cannot write {out_path}: {e}");
        std::process::exit(1);
    }

    println!(
        "matched {matched_groups}/{total_groups} draws ({:.0}%), {} distinct sprites -> {out_path}",
        100.0 * matched_groups as f32 / total_groups.max(1) as f32,
        rows.len()
    );
    if !unmatched.is_empty() {
        let mut u: Vec<_> = unmatched.into_iter().collect();
        u.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
        println!("unmatched sizes (draws): ");
        for ((w, h), c) in u.iter().take(12) {
            println!("  {w}x{h}  x{c}");
        }
    }
}
