//! Identify every sprite in a `d3dhook` capture against the WZ itself, and write a `.layout`.
//!
//!   wzlayout <capture dir> <frames/x.log> [WZ files...] [-o out.layout]
//!
//! The hook records *where* the real client drew each sprite and *what it looked like*. This
//! supplies the missing third thing - its name - by searching the WZ for a canvas whose pixels
//! match. The result is `wz/path x y`: the client's own layout, in terms of assets we can load.
//!
//! ## Why search the whole WZ rather than the assets we already extract
//!
//! Matching against our extracted set can only ever confirm what we already believed. The first
//! run of this pipeline found a 397x219 sprite on the login screen that is exactly the size of the
//! `title` we ship - and does not match it, because we had been drawing `Title/MSTitle` (the beta
//! wordmark) where the client draws something else. A search over every canvas answers "what *is*
//! this" instead of "is this what I expected", which is the only version that can correct us.
//!
//! It also makes in-game windows free: nothing has to be extracted ahead of time for the inventory
//! or the stat window to resolve.
//!
//! ## What it has to undo
//!
//! - **Tiling.** Anything larger than a texture page is drawn as several quads; adjacent ones are
//!   stitched back into a single image first.
//! - **Quantisation.** Textures are uploaded as A4R4G4B4, four bits a channel, so a match is never
//!   bit-exact. Comparison allows exactly that much loss.
//! - **Repetition.** Every frame redraws everything, so results are cached on the composited
//!   pixels, and the position reported is the one held in the most frames.

use std::collections::HashMap;

use wz::crypto::WzKey;
use wz::img::{decode_canvas, parse_image, Canvas, WzValue};
use wz::{Kind, WzFile};

// ---------------------------------------------------------------------------
// The capture
// ---------------------------------------------------------------------------

struct Tex {
    w: u32,
    h: u32,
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
    /// The client offsets vertices by half a pixel so texels land on pixel centres; undo that.
    fn dest(&self) -> (i32, i32, i32, i32) {
        (
            (self.x0 + 0.5).round() as i32,
            (self.y0 + 0.5).round() as i32,
            (self.x1 - self.x0).round() as i32,
            (self.y1 - self.y0).round() as i32,
        )
    }
    fn src(&self, t: &Tex) -> (i32, i32, i32, i32) {
        (
            (self.u0 * t.w as f32).round() as i32,
            (self.v0 * t.h as f32).round() as i32,
            ((self.u1 - self.u0) * t.w as f32).round() as i32,
            ((self.v1 - self.v0) * t.h as f32).round() as i32,
        )
    }
}

fn expand4(v: u16, shift: u32) -> u8 {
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
        26 => {
            // A4R4G4B4 - what the client uses for anything with transparency.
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
        23 => {
            // R5G6B5 - opaque art.
            if px.len() < n * 2 {
                return None;
            }
            for i in 0..n {
                let v = u16::from_le_bytes([px[i * 2], px[i * 2 + 1]]);
                rgba[i * 4] = ((((v >> 11) & 0x1F) as u32 * 255 + 15) / 31) as u8;
                rgba[i * 4 + 1] = ((((v >> 5) & 0x3F) as u32 * 255 + 31) / 63) as u8;
                rgba[i * 4 + 2] = (((v & 0x1F) as u32 * 255 + 15) / 31) as u8;
                rgba[i * 4 + 3] = 255;
            }
        }
        24 | 25 => {
            if px.len() < n * 2 {
                return None;
            }
            for i in 0..n {
                let v = u16::from_le_bytes([px[i * 2], px[i * 2 + 1]]);
                rgba[i * 4] = ((((v >> 10) & 0x1F) as u32 * 255 + 15) / 31) as u8;
                rgba[i * 4 + 1] = ((((v >> 5) & 0x1F) as u32 * 255 + 15) / 31) as u8;
                rgba[i * 4 + 2] = (((v & 0x1F) as u32 * 255 + 15) / 31) as u8;
                rgba[i * 4 + 3] = if fmt == 25 && v & 0x8000 == 0 { 0 } else { 255 };
            }
        }
        21 | 22 => {
            // A8R8G8B8 / X8R8G8B8, stored blue first.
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
            } else if let Some(v) = tok.strip_prefix("col=") {
                q.col = u32::from_str_radix(v, 16).unwrap_or(0xFFFF_FFFF);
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

/// Every run starting at `i` whose quads exactly fill their own bounding box, shortest first.
///
/// A sprite bigger than one texture page is drawn as several adjacent quads, and stitching them
/// back together is the only way it can be matched. But adjacency alone is not proof: three
/// buttons in a row also tile a rectangle perfectly, and gluing them produces an image that exists
/// nowhere in the WZ. So this returns every plausible split rather than committing to one, and the
/// caller decides by asking which of them the WZ actually contains.
///
/// Two images drawn at the same place overlap, which makes the area exceed the bounding box - that
/// ends the run, so unrelated sprites in different places are never considered together.
fn fill_points(quads: &[Quad], i: usize) -> Vec<usize> {
    let (mut bx0, mut by0, w0, h0) = quads[i].dest();
    let (mut bx1, mut by1) = (bx0 + w0, by0 + h0);
    let mut area = (w0 * h0) as i64;
    let mut ends = vec![i + 1];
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
            ends.push(j);
        }
    }
    ends
}

/// Paint a merged run into one RGBA image, with its top-left corner.
fn composite(
    quads: &[Quad],
    idx: &[usize],
    texs: &HashMap<i64, Tex>,
) -> Option<(i32, i32, i32, i32, Vec<u8>)> {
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

// ---------------------------------------------------------------------------
// The WZ side
// ---------------------------------------------------------------------------

/// Every canvas in a WZ file, keyed by size so a lookup only decodes plausible candidates.
struct CanvasIndex {
    /// (w, h) -> paths
    by_size: HashMap<(i32, i32), Vec<usize>>,
    paths: Vec<String>,
    canvases: Vec<Canvas>,
    data: Vec<u8>,
    key: WzKey,
    /// Decoding is the expensive part, so each canvas is decoded at most once.
    cache: HashMap<usize, Option<Vec<u8>>>,
}

fn walk(v: &WzValue, prefix: &str, out: &mut Vec<(String, Canvas)>) {
    match v {
        WzValue::Sub(list) => {
            for (name, child) in list {
                let p = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
                walk(child, &p, out);
            }
        }
        WzValue::Canvas(c) => {
            if c.width > 0 && c.height > 0 {
                out.push((prefix.to_string(), c.clone()));
            }
            for (name, child) in &c.subs {
                walk(child, &format!("{prefix}/{name}"), out);
            }
        }
        WzValue::Convex(items) => {
            for (i, child) in items.iter().enumerate() {
                walk(child, &format!("{prefix}/{i}"), out);
            }
        }
        _ => {}
    }
}

impl CanvasIndex {
    fn build(wz_paths: &[String], only: &[String]) -> CanvasIndex {
        let mut paths = Vec::new();
        let mut canvases = Vec::new();
        let mut data = Vec::new();
        let mut key = WzKey::new(wz::crypto::IV_GMS, 0x40000);

        for wp in wz_paths {
            let Ok(mut wz) = WzFile::open(wp) else {
                eprintln!("cannot open {wp}");
                continue;
            };
            let iv = wz.detect_iv();
            key = WzKey::new(iv, 0x40000);
            let file_tag = std::path::Path::new(wp)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();

            // Images can sit in nested directories, so collect them breadth-first rather than
            // assuming a flat root.
            let mut todo: Vec<(String, u32)> = Vec::new();
            for e in wz.read_root(&key) {
                todo.push((e.name.clone(), e.offset));
                if e.kind == Kind::Dir {
                    // recorded below when popped
                }
            }
            let mut queue: Vec<(String, u32, Kind)> = wz
                .read_root(&key)
                .into_iter()
                .map(|e| (e.name, e.offset, e.kind))
                .collect();
            todo.clear();
            let base = data.len();
            while let Some((name, off, kind)) = queue.pop() {
                match kind {
                    Kind::Dir => {
                        wz.reader.seek(off as usize);
                        for e in wz.parse_directory(&key) {
                            queue.push((format!("{name}/{}", e.name), e.offset, e.kind));
                        }
                    }
                    Kind::Image => {
                        if !only.is_empty() && !only.iter().any(|o| name.starts_with(o.as_str())) {
                            continue;
                        }
                        let v = parse_image(&mut wz.reader, off as usize, &key);
                        let mut found = Vec::new();
                        walk(&v, "", &mut found);
                        for (p, mut c) in found {
                            // Offsets are into this file's bytes; shift them into the shared buffer.
                            c.data_off += base;
                            paths.push(format!("{file_tag}/{name}/{p}"));
                            canvases.push(c);
                        }
                    }
                }
            }
            data.extend_from_slice(wz.reader.all());
        }

        let mut by_size: HashMap<(i32, i32), Vec<usize>> = HashMap::new();
        for (i, c) in canvases.iter().enumerate() {
            by_size.entry((c.width, c.height)).or_default().push(i);
        }
        CanvasIndex { by_size, paths, canvases, data, key, cache: HashMap::new() }
    }

    fn pixels(&mut self, i: usize) -> Option<&Vec<u8>> {
        let key = &self.key;
        let data = &self.data;
        let c = &self.canvases[i];
        self.cache
            .entry(i)
            .or_insert_with(|| decode_canvas(data, c, key).map(|(_, _, rgba)| rgba))
            .as_ref()
    }
}

/// Mean per-channel error between a captured sprite and a WZ canvas.
///
/// Colour in fully transparent pixels is meaningless - the WZ decoder and the client's uploader
/// need not agree there - so only alpha is compared where the sprite is see-through.
fn compare(a: &[u8], b: &[u8]) -> f32 {
    let n = a.len() / 4;
    if n == 0 || b.len() < a.len() {
        return f32::MAX;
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
    let a_err = (alpha_err / n as f64) as f32;
    let c_err = if rgb_n > 0 { (rgb_err / rgb_n as f64) as f32 } else { 0.0 };
    0.5 * a_err + 0.5 * c_err
}

/// Save an unmatched composite so a gap can be looked at rather than guessed about.
fn write_png(path: &str, w: i32, h: i32, rgba: &[u8]) {
    let Ok(f) = std::fs::File::create(path) else { return };
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    if let Ok(mut wr) = enc.write_header() {
        let _ = wr.write_image_data(rgba);
    }
}

/// The sprites `wzui` has already extracted, so a captured position can be reported under the name
/// the client actually uses.
///
/// Matching by pixels rather than by translating WZ paths is deliberate: the extractor renames and
/// flattens things (`Title/effect/2/0` becomes `titlefx_2_0`), and a path table would have to be
/// kept in step with it by hand. The pixels cannot drift.
struct OurSprites {
    names: Vec<String>,
    pixels: Vec<Vec<u8>>,
    dims: Vec<(i32, i32)>,
    by_size: HashMap<(i32, i32), Vec<usize>>,
}

fn load_ours(dir: &str) -> OurSprites {
    let mut s = OurSprites {
        names: Vec::new(),
        pixels: Vec::new(),
        dims: Vec::new(),
        by_size: HashMap::new(),
    };
    let Ok(rd) = std::fs::read_dir(dir) else {
        eprintln!("cannot read {dir}");
        return s;
    };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(stem) = name.strip_suffix(".png") else { continue };
        let Ok(bytes) = std::fs::read(e.path()) else { continue };
        let dec = png::Decoder::new(std::io::Cursor::new(&bytes));
        let Ok(mut reader) = dec.read_info() else { continue };
        let mut buf = vec![0u8; reader.output_buffer_size()];
        let Ok(info) = reader.next_frame(&mut buf) else { continue };
        if info.color_type != png::ColorType::Rgba {
            continue;
        }
        let (w, h) = (info.width as i32, info.height as i32);
        s.by_size.entry((w, h)).or_default().push(s.names.len());
        s.names.push(stem.to_string());
        s.pixels.push(buf[..info.buffer_size()].to_vec());
        s.dims.push((w, h));
    }
    s
}

impl OurSprites {
    /// Find our sprites *inside* a larger image, and return each with its offset.
    ///
    /// This is what recovers the widgets the client assembles off-screen: the login buttons and
    /// the whole channel grid arrive as one pre-rendered picture, so they have no draw of their
    /// own to read a position from. But the picture is exact - it is the client's own output, not
    /// a screenshot - so a sprite either sits in it bit for bit or it does not.
    ///
    /// Brute force over every position would be minutes. Instead each candidate is anchored on one
    /// distinctive opaque pixel: only positions where that exact colour occurs are worth testing,
    /// which is a handful rather than tens of thousands.
    fn find_inside(&self, cw: i32, ch: i32, canvas: &[u8]) -> Vec<(String, i32, i32)> {
        let mut out = Vec::new();
        for (i, name) in self.names.iter().enumerate() {
            let px = &self.pixels[i];
            let (sw, sh) = match self.dims.get(i) {
                Some(&d) => d,
                None => continue,
            };
            if sw < 4 || sh < 4 || sw > cw || sh > ch {
                continue;
            }
            // Anchor on a pixel that is opaque and not a near-duplicate of the top-left corner,
            // so a large flat area does not produce thousands of candidate positions.
            let mut anchor = None;
            for k in 0..(sw * sh) as usize {
                let p = &px[k * 4..k * 4 + 4];
                if p[3] == 255 {
                    anchor = Some((k as i32 % sw, k as i32 / sw, [p[0], p[1], p[2]]));
                    break;
                }
            }
            let Some((ax, ay, ac)) = anchor else { continue };

            // Every hit, not just the best one. The same sprite is used many times over: the rail
            // hangs a dozen identical empty world plaques, the channel grid repeats one plate
            // twenty times. Reporting a single position makes a row of things look like one thing.
            let mut hits: Vec<(i32, i32, f32)> = Vec::new();
            for cy in 0..=(ch - sh) {
                for cx in 0..=(cw - sw) {
                    let a = (((cy + ay) * cw + cx + ax) * 4) as usize;
                    // Four bits a channel is what the client stored, so compare at that precision.
                    if (canvas[a] >> 4) != (ac[0] >> 4)
                        || (canvas[a + 1] >> 4) != (ac[1] >> 4)
                        || (canvas[a + 2] >> 4) != (ac[2] >> 4)
                        || canvas[a + 3] < 200
                    {
                        continue;
                    }
                    let mut crop = vec![0u8; (sw * sh * 4) as usize];
                    for row in 0..sh {
                        let s = (((cy + row) * cw + cx) * 4) as usize;
                        let d = (row * sw * 4) as usize;
                        crop[d..d + (sw * 4) as usize]
                            .copy_from_slice(&canvas[s..s + (sw * 4) as usize]);
                    }
                    // Stricter than the whole-sprite threshold. Inside a panel there is no size
                    // filter to narrow candidates, and MapleStory's buttons are the same wooden
                    // plank with different words on it - at 12 they match each other, and three
                    // different buttons came back stacked at one position. Four-bit quantisation
                    // only costs about 8 per channel on the pixels that differ, so a genuine match
                    // scores far below this.
                    let e = compare(&crop, px);
                    if e < 4.0 {
                        hits.push((cx, cy, e));
                    }
                }
            }
            // A good match also matches a pixel or two either side of itself, so collapse each
            // cluster to its best member. Anything further apart than half a sprite is a genuinely
            // separate copy.
            hits.sort_by(|a, b| a.2.partial_cmp(&b.2).unwrap());
            let mut kept: Vec<(i32, i32)> = Vec::new();
            for (x, y, _) in hits {
                if kept
                    .iter()
                    .any(|(kx, ky)| (kx - x).abs() * 2 < sw && (ky - y).abs() * 2 < sh)
                {
                    continue;
                }
                kept.push((x, y));
                out.push((name.clone(), x, y));
            }
        }
        out
    }

    fn find(&self, w: i32, h: i32, rgba: &[u8]) -> Option<&str> {
        let cands = self.by_size.get(&(w, h))?;
        let mut best: Option<(usize, f32)> = None;
        for &i in cands {
            let e = compare(rgba, &self.pixels[i]);
            if best.map_or(true, |(_, be)| e < be) {
                best = Some((i, e));
            }
        }
        best.filter(|(_, e)| *e < 12.0).map(|(i, _)| self.names[i].as_str())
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
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut positional = Vec::new();
    let mut out_path = None;
    let mut only = Vec::new();
    let mut max_frames = usize::MAX;
    let mut names_dir: Option<String> = None;
    let mut in_image: Option<String> = None;
    let mut origin = (0i32, 0i32);
    let dump = args.iter().any(|s| s == "--dump");
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--dump" => i += 1,
            "-o" => {
                out_path = args.get(i + 1).cloned();
                i += 2;
            }
            // Restricting to a few images makes an iteration take seconds instead of minutes.
            "--only" => {
                only = args.get(i + 1).cloned().unwrap_or_default().split(',').map(String::from).collect();
                i += 2;
            }
            // Identifying a screen needs one frame; the rest only add confidence about which
            // position a sprite holds most often, and cost minutes.
            "--frames" => {
                max_frames = args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(usize::MAX);
                i += 2;
            }
            // Also write a `.layout` the client can read as-is, naming sprites the way `wzui`
            // does. Without this the capture produces knowledge nobody consumes.
            "--names" => {
                names_dir = args.get(i + 1).cloned();
                i += 2;
            }
            // Find our sprites in an arbitrary PNG instead of in a capture. Pointed at our own
            // render it says where *we* put things, which is the only way to diff our output
            // against the client's own numbers sprite by sprite instead of by eye.
            "--in-image" => {
                in_image = args.get(i + 1).cloned();
                i += 2;
            }
            // Frame origin inside that PNG. Our renders are 1024x768 with the 800x600 frame
            // centred, so results have to be shifted back into frame coordinates to compare.
            "--origin" => {
                origin = (
                    args.get(i + 1).and_then(|s| s.parse().ok()).unwrap_or(0),
                    args.get(i + 2).and_then(|s| s.parse().ok()).unwrap_or(0),
                );
                i += 3;
            }
            s => {
                positional.push(s.to_string());
                i += 1;
            }
        }
    }
    // Image mode short-circuits the whole capture pipeline: no WZ, no draw log, just "which of our
    // sprites are in this picture and where".
    if let Some(img) = &in_image {
        let Some(dir) = &names_dir else {
            eprintln!("--in-image needs --names <uidir>");
            std::process::exit(2);
        };
        let Ok(bytes) = std::fs::read(img) else {
            eprintln!("cannot read {img}");
            std::process::exit(1);
        };
        let dec = png::Decoder::new(std::io::Cursor::new(&bytes));
        let (w, h, rgba) = match dec.read_info() {
            Ok(mut r) => {
                let mut buf = vec![0u8; r.output_buffer_size()];
                match r.next_frame(&mut buf) {
                    Ok(info) => {
                        let n = (info.width * info.height) as usize;
                        // The renders come out RGB or RGBA; normalise so the comparison, which
                        // ignores colour where a sprite is transparent, behaves the same either way.
                        let px = match info.color_type {
                            png::ColorType::Rgba => buf[..n * 4].to_vec(),
                            png::ColorType::Rgb => {
                                let mut o = Vec::with_capacity(n * 4);
                                for p in buf[..n * 3].chunks_exact(3) {
                                    o.extend_from_slice(&[p[0], p[1], p[2], 255]);
                                }
                                o
                            }
                            _ => {
                                eprintln!("unsupported PNG colour type in {img}");
                                std::process::exit(1);
                            }
                        };
                        (info.width as i32, info.height as i32, px)
                    }
                    Err(e) => {
                        eprintln!("cannot decode {img}: {e}");
                        std::process::exit(1);
                    }
                }
            }
            Err(e) => {
                eprintln!("cannot read {img}: {e}");
                std::process::exit(1);
            }
        };
        let ours = load_ours(dir);
        let found = ours.find_inside(w, h, &rgba);
        let mut rows: Vec<_> = found
            .into_iter()
            .map(|(n, x, y)| (n, x - origin.0, y - origin.1))
            .collect();
        rows.sort();
        let mut t = String::new();
        t.push_str(&format!("# Sprites found inside {img} (frame origin {},{}).\n", origin.0, origin.1));
        t.push_str("# name x y err\n");
        for (n, x, y) in &rows {
            t.push_str(&format!("{n} {x} {y} 0\n"));
        }
        let op = out_path.unwrap_or_else(|| "found.layout".into());
        match std::fs::write(&op, &t) {
            Ok(()) => println!("{} sprite(s) found in {img} -> {op}", rows.len()),
            Err(e) => eprintln!("cannot write {op}: {e}"),
        }
        return;
    }

    if positional.len() < 2 {
        eprintln!("usage: wzlayout <frames/x.log> <UI.wz> [more.wz...] [--only Login.img] [-o out.layout]");
        eprintln!("       wzlayout --in-image <png> --names <uidir> [--origin X Y] [-o out.layout]");
        std::process::exit(2);
    }
    let log_path = positional[0].clone();
    let wz_paths: Vec<String> = positional[1..].to_vec();

    let log = std::path::Path::new(&log_path);
    let tex_dir = log
        .parent()
        .and_then(|p| p.parent())
        .unwrap_or(std::path::Path::new("."))
        .join("tex");

    let Ok(text) = std::fs::read_to_string(log) else {
        eprintln!("cannot read {log_path}");
        std::process::exit(1);
    };
    let mut frames = parse_frames(&text);
    if frames.is_empty() {
        eprintln!("{log_path} has no frames");
        std::process::exit(1);
    }
    // Take frames from the END: a capture usually opens mid-transition, and the settled screen is
    // the one worth naming.
    if frames.len() > max_frames {
        frames.drain(..frames.len() - max_frames);
    }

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

    eprintln!("indexing {} WZ file(s)...", wz_paths.len());
    let mut index = CanvasIndex::build(&wz_paths, &only);
    println!(
        "{} frames, {} textures, {} WZ canvases",
        frames.len(),
        texs.len(),
        index.canvases.len()
    );

    let ours = names_dir.as_deref().map(load_ours);
    if let Some(o) = &ours {
        println!("{} of our own sprites available for naming", o.names.len());
    }
    let mut our_cache: HashMap<u64, Option<String>> = HashMap::new();
    let mut seen_ours: HashMap<String, HashMap<(i32, i32), u32>> = HashMap::new();

    let mut cache: HashMap<u64, Option<(String, f32)>> = HashMap::new();
    let mut seen: HashMap<String, HashMap<(i32, i32), u32>> = HashMap::new();
    let mut unmatched: HashMap<(i32, i32), u32> = HashMap::new();
    /// Assembled panels: (x, y, w, h) -> pixel hash.
    let mut composites: std::collections::HashMap<(i32, i32, i32, i32), u64> = HashMap::new();
    let (mut total, mut matched) = (0u32, 0u32);

    // Look a composited image up in the WZ, remembering the answer: every frame redraws the same
    // sprites, and decoding candidates is by far the slowest thing here.
    let mut lookup = |index: &mut CanvasIndex,
                      cache: &mut HashMap<u64, Option<(String, f32)>>,
                      w: i32,
                      h: i32,
                      rgba: &[u8]|
     -> Option<(String, f32)> {
        let key = fnv(rgba);
        if !cache.contains_key(&key) {
            let cands = index.by_size.get(&(w, h)).cloned().unwrap_or_default();
            let mut best: Option<(String, f32)> = None;
            for ci in cands {
                let name = index.paths[ci].clone();
                let Some(px) = index.pixels(ci) else { continue };
                let e = compare(rgba, px);
                if best.as_ref().map_or(true, |(_, be)| e < *be) {
                    best = Some((name, e));
                }
            }
            // Four-bit quantisation costs at most 8 per channel; past about 12 it is a different
            // picture, not the same one stored coarsely.
            cache.insert(key, best.filter(|(_, e)| *e < 12.0));
        }
        cache[&key].clone()
    };

    for quads in &frames {
        let mut i = 0;
        while i < quads.len() {
            // Prefer the largest stitching that the WZ actually knows about. Trying long before
            // short is what keeps a genuinely tiled sprite whole, while falling back to short is
            // what stops a row of buttons being fused into one nonexistent image.
            let ends = fill_points(quads, i);
            let mut done = false;
            for &end in ends.iter().rev() {
                let idx: Vec<usize> = (i..end).collect();
                let Some((x, y, w, h, rgba)) = composite(quads, &idx, &texs) else { continue };
                if let Some((name, _)) = lookup(&mut index, &mut cache, w, h, &rgba) {
                    total += 1;
                    matched += 1;
                    *seen.entry(name).or_default().entry((x, y)).or_insert(0) += 1;
                    if let Some(o) = &ours {
                        let n = our_cache
                            .entry(fnv(&rgba))
                            .or_insert_with(|| o.find(w, h, &rgba).map(String::from));
                        if let Some(n) = n {
                            *seen_ours.entry(n.clone()).or_default().entry((x, y)).or_insert(0) += 1;
                        }
                    }
                    i = end;
                    done = true;
                    break;
                }
            }
            if !done {
                // Nothing here is in the WZ, which on some screens is the truth rather than a
                // failure: the client assembles part of its UI into an off-screen surface and
                // blits that, so what arrives is a picture of several widgets at once and exists
                // nowhere as an asset. Record the largest such run with its screen position - the
                // panel's placement is real information, and the widgets inside it can be found
                // afterwards by template-matching the dumped image.
                let end = *ends.last().unwrap_or(&(i + 1));
                if let Some((x, y, w, h, rgba)) = composite(quads, &(i..end).collect::<Vec<_>>(), &texs) {
                    total += 1;
                    *unmatched.entry((w, h)).or_insert(0) += 1;
                    let key = fnv(&rgba);
                    // Look inside an assembled panel once, the first time it is seen. This is the
                    // only way to place the widgets the client pre-renders - the login buttons and
                    // the whole channel grid - because they have no draw of their own.
                    if let Some(o) = &ours {
                        if composites.insert((x, y, w, h), key).is_none() && w >= 24 && h >= 12 {
                            for (name, ox, oy) in o.find_inside(w, h, &rgba) {
                                *seen_ours
                                    .entry(name)
                                    .or_default()
                                    .entry((x + ox, y + oy))
                                    .or_insert(0) += 1;
                            }
                        }
                    } else {
                        composites.insert((x, y, w, h), key);
                    }
                    if dump && unmatched[&(w, h)] == 1 {
                        let _ = std::fs::create_dir_all("_d3dcap/unmatched");
                        write_png(
                            &format!("_d3dcap/unmatched/{w}x{h}_at{x}_{y}.png"),
                            w,
                            h,
                            &rgba,
                        );
                    }
                }
                i = end;
            }
        }
    }

    let mut rows: Vec<(String, i32, i32, usize)> = seen
        .into_iter()
        .map(|(name, pos)| {
            let n_pos = pos.len();
            let (&(x, y), _) = pos.iter().max_by_key(|(_, &c)| c).unwrap();
            (name, x, y, n_pos)
        })
        .collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));

    let mut out = String::new();
    out.push_str("# Generated by wzlayout from a d3dhook capture of the real client.\n");
    out.push_str("# The client's own draw positions, named by searching the WZ for the pixels it\n");
    out.push_str("# actually uploaded. Not a measurement of a screenshot, and not a guess.\n");
    out.push_str(&format!("# source: {log_path}\n"));
    out.push_str("# wz-path x y\n");
    for (name, x, y, n_pos) in &rows {
        if *n_pos > 1 {
            out.push_str(&format!("# {name} was drawn at {n_pos} positions (animated)\n"));
        }
        out.push_str(&format!("{name} {x} {y}\n"));
    }
    if !composites.is_empty() {
        out.push_str(
            "\n# Assembled panels: the client built these out of several widgets off-screen and\n\
             # blitted the result, so they are not WZ assets and have no name. The rectangle is\n\
             # real though, and _d3dcap/unmatched/<w>x<h>_at<x>_<y>.png holds the exact pixels -\n\
             # run uimatch on one to place the widgets inside it.\n",
        );
        let mut c: Vec<_> = composites.into_iter().collect();
        c.sort_by_key(|((x, y, w, h), _)| (-(*w * *h), *x, *y));
        for ((x, y, w, h), _) in c.iter().take(24) {
            out.push_str(&format!("#composite {w}x{h} at {x} {y}\n"));
        }
    }
    let default_out = format!("{}.wzlayout", log.file_stem().unwrap_or_default().to_string_lossy());
    let out_path = out_path.unwrap_or(default_out);
    if let Err(e) = std::fs::write(&out_path, &out) {
        eprintln!("cannot write {out_path}: {e}");
        std::process::exit(1);
    }

    // The drop-in `.layout`: same format `uimatch` writes, so the client reads it unchanged.
    if ours.is_some() {
        let lp =
            out_path.replace(".wzlayout", "").trim_end_matches(".layout").to_string() + ".layout";

        // Merge rather than replace. The existing files were measured from real screenshots and
        // cover things this capture cannot see - the login and channel widgets the client
        // composites off-screen - so overwriting them would lose real work. Where both have a
        // sprite, the capture wins: it is the client's own number rather than a measurement of a
        // picture of it.
        let mut merged: HashMap<String, (i32, i32, String)> = HashMap::new();
        let mut kept = 0;
        if let Ok(prev) = std::fs::read_to_string(&lp) {
            for line in prev.lines() {
                let l = line.trim();
                if l.is_empty() || l.starts_with('#') {
                    continue;
                }
                let t: Vec<&str> = l.split_whitespace().collect();
                if t.len() >= 3 {
                    if let (Ok(x), Ok(y)) = (t[1].parse(), t[2].parse()) {
                        let err = t.get(3).copied().unwrap_or("0").to_string();
                        merged.insert(t[0].to_string(), (x, y, err));
                        kept += 1;
                    }
                }
            }
        }
        let mut added = 0;
        for (name, pos) in seen_ours {
            // The cursor is wherever the mouse happened to be. It is not a layout fact.
            if name == "cursor" {
                continue;
            }
            let (&(x, y), _) = pos.iter().max_by_key(|(_, &c)| c).unwrap();
            if merged.insert(name, (x, y, "0".into())).is_none() {
                added += 1;
            }
        }

        let mut lay: Vec<_> = merged.into_iter().collect();
        lay.sort();
        let mut t = String::new();
        t.push_str("# Sprite positions for one screen, as `name x y err`.\n");
        t.push_str("# Entries with err 0 come from wzlayout: the real client's own draw list, via\n");
        t.push_str("# a d3dhook capture. Entries with a non-zero err come from uimatch measuring a\n");
        t.push_str("# screenshot. Re-run those tools rather than editing this by hand.\n");
        t.push_str("# name x y err\n");
        for (name, (x, y, err)) in &lay {
            t.push_str(&format!("{name} {x} {y} {err}\n"));
        }
        match std::fs::write(&lp, &t) {
            Ok(()) => println!("{lp}: {kept} kept, {added} new, {} total", lay.len()),
            Err(e) => eprintln!("cannot write {lp}: {e}"),
        }
    }

    println!(
        "matched {matched}/{total} draws ({:.0}%), {} distinct sprites -> {out_path}",
        100.0 * matched as f32 / total.max(1) as f32,
        rows.len()
    );
    if !unmatched.is_empty() {
        let mut u: Vec<_> = unmatched.into_iter().collect();
        u.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
        println!("unmatched sizes (draws):");
        for ((w, h), c) in u.iter().take(12) {
            let have = index.by_size.get(&(*w, *h)).map_or(0, |v| v.len());
            println!("  {w}x{h} x{c}   ({have} WZ canvas(es) that size)");
        }
    }
}
