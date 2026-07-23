//! Find where every UI sprite sits in a screenshot of the real client, and print the exact
//! coordinates to paste into the layout.
//!
//! v83 stores no layout data in the WZ - the original hardcodes it - so the positions have to
//! come from somewhere. Eyeballing a screenshot gets close and stays subtly wrong. But we have
//! the exact sprites the original draws, so each one can simply be *found* in a screenshot by
//! alpha-masked template matching, to the pixel. That is how the world-select parchment was
//! located (0.1 average error per channel); this does it for everything at once.
//!
//!   uimatch <screenshot.png> [uidir] [name-filter] [out.layout]
//!
//! Prints, per sprite, its position in FRAME coordinates - the same 800x600 space `ui.rs` uses -
//! so the output is copy-paste. Sprites that are not on screen are reported as not found rather
//! than placed somewhere plausible.
//!
//! The screenshot may be any size: the scale is recovered by sweeping until the storybook frame
//! matches, which also fixes the origin.

use client::decode_png;
use std::collections::HashMap;

struct Img {
    w: i32,
    h: i32,
    /// RGBA, row-major.
    px: Vec<u8>,
}

impl Img {
    fn rgb(&self, x: i32, y: i32) -> (i32, i32, i32) {
        let i = ((y * self.w + x) * 4) as usize;
        (self.px[i] as i32, self.px[i + 1] as i32, self.px[i + 2] as i32)
    }
    fn alpha(&self, x: i32, y: i32) -> u8 {
        self.px[((y * self.w + x) * 4 + 3) as usize]
    }

    /// Box-filter downscale to `nw` x `nh`. Used both to normalise the screenshot's scale and
    /// for the coarse pass of the search.
    fn resize(&self, nw: i32, nh: i32) -> Img {
        let mut out = vec![0u8; (nw * nh * 4) as usize];
        for y in 0..nh {
            let (y0, y1) = (y * self.h / nh, (((y + 1) * self.h / nh).max(y * self.h / nh + 1)).min(self.h));
            for x in 0..nw {
                let (x0, x1) = (x * self.w / nw, (((x + 1) * self.w / nw).max(x * self.w / nw + 1)).min(self.w));
                let (mut r, mut g, mut b, mut a, mut n) = (0u32, 0u32, 0u32, 0u32, 0u32);
                for sy in y0..y1 {
                    for sx in x0..x1 {
                        let i = ((sy * self.w + sx) * 4) as usize;
                        r += self.px[i] as u32;
                        g += self.px[i + 1] as u32;
                        b += self.px[i + 2] as u32;
                        a += self.px[i + 3] as u32;
                        n += 1;
                    }
                }
                let n = n.max(1);
                let o = ((y * nw + x) * 4) as usize;
                out[o] = (r / n) as u8;
                out[o + 1] = (g / n) as u8;
                out[o + 2] = (b / n) as u8;
                out[o + 3] = (a / n) as u8;
            }
        }
        Img { w: nw, h: nh, px: out }
    }
}

fn load(path: &str) -> Option<Img> {
    let bytes = std::fs::read(path).ok()?;
    let (w, h, px) = decode_png(&bytes);
    (w > 0 && h > 0).then_some(Img { w, h, px })
}

/// Opaque sample points of a sprite, at most `budget` of them, spread evenly.
fn samples(sp: &Img, budget: usize) -> Vec<(i32, i32)> {
    let mut all = Vec::new();
    for y in 0..sp.h {
        for x in 0..sp.w {
            if sp.alpha(x, y) > 200 {
                all.push((x, y));
            }
        }
    }
    if all.len() <= budget {
        return all;
    }
    let step = all.len() / budget;
    all.into_iter().step_by(step.max(1)).take(budget).collect()
}

/// Mean absolute per-channel difference of `sp` placed at (ox, oy) in `bg`, or `None` when the
/// running total already exceeds `cutoff` (which makes the search far cheaper).
fn score_at(bg: &Img, sp: &Img, pts: &[(i32, i32)], ox: i32, oy: i32, cutoff: i64) -> Option<i64> {
    let mut total: i64 = 0;
    for (x, y) in pts {
        let (bx, by) = (ox + x, oy + y);
        if bx < 0 || by < 0 || bx >= bg.w || by >= bg.h {
            return None;
        }
        let (r1, g1, b1) = bg.rgb(bx, by);
        let (r2, g2, b2) = sp.rgb(*x, *y);
        total += ((r1 - r2).abs() + (g1 - g2).abs() + (b1 - b2).abs()) as i64;
        if total > cutoff {
            return None;
        }
    }
    Some(total)
}

/// Best position of `sp` in `bg`, as (x, y, mean per-channel error).
///
/// Coarse-to-fine: a quarter-scale pass narrows it down, then a small full-resolution window
/// around each promising spot picks the exact pixel.
fn find(bg: &Img, bg4: &Img, sp: &Img) -> Option<(i32, i32, f64)> {
    if sp.w > bg.w || sp.h > bg.h || sp.w < 3 || sp.h < 3 {
        return None;
    }
    let sp4 = sp.resize((sp.w / 4).max(1), (sp.h / 4).max(1));
    let pts4 = samples(&sp4, 90);
    if pts4.len() < 6 {
        return None;
    }

    // Keep several coarse candidates: the true spot is not always the coarse winner.
    let mut cands: Vec<(i64, i32, i32)> = Vec::new();
    let mut worst = i64::MAX;
    for oy in 0..=(bg4.h - sp4.h) {
        for ox in 0..=(bg4.w - sp4.w) {
            if let Some(s) = score_at(bg4, &sp4, &pts4, ox, oy, worst) {
                cands.push((s, ox, oy));
                if cands.len() > 4096 {
                    cands.sort_unstable();
                    cands.truncate(64);
                    worst = cands.last().map(|c| c.0).unwrap_or(i64::MAX);
                }
            }
        }
    }
    cands.sort_unstable();
    cands.truncate(24);
    if cands.is_empty() {
        return None;
    }

    let pts = samples(sp, 400);
    let mut best: Option<(i64, i32, i32)> = None;
    for (_, cx, cy) in &cands {
        for dy in -4..=4 {
            for dx in -4..=4 {
                let (ox, oy) = (cx * 4 + dx, cy * 4 + dy);
                let cut = best.map(|b| b.0).unwrap_or(i64::MAX);
                if let Some(s) = score_at(bg, sp, &pts, ox, oy, cut) {
                    if best.is_none_or(|b| s < b.0) {
                        best = Some((s, ox, oy));
                    }
                }
            }
        }
    }
    let (s, x, y) = best?;
    Some((x, y, s as f64 / (pts.len() * 3) as f64))
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.is_empty() {
        eprintln!("usage: uimatch <screenshot.png> [uidir] [name-filter]");
        std::process::exit(2);
    }
    let dir = a.get(1).cloned().unwrap_or_else(|| "crates/web/assets/ui".into());
    let filter = a.get(2).cloned().unwrap_or_default();
    // Fourth argument: write the whole screen out as a layout file instead of just printing.
    let layout_out = a.get(3).cloned();

    let Some(shot) = load(&a[0]) else {
        eprintln!("could not read {}", a[0]);
        std::process::exit(1);
    };
    println!("screenshot: {}x{}", shot.w, shot.h);

    // ---- load sprites ----
    let mut sprites: HashMap<String, Img> = HashMap::new();
    let Ok(entries) = std::fs::read_dir(&dir) else {
        eprintln!("could not read {dir}");
        std::process::exit(1);
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some(stem) = name.strip_suffix(".png") else { continue };
        if let Some(img) = load(&e.path().to_string_lossy()) {
            sprites.insert(stem.to_string(), img);
        }
    }
    println!("{} sprite(s) in {dir}", sprites.len());

    // ---- recover the screenshot's scale from the storybook frame ----
    // The frame is 800x600 and always on screen, so the scale that makes it match is the
    // screenshot's scale, and where it matches is the frame origin.
    let Some(frame) = sprites.get("frame") else {
        eprintln!("no 'frame' sprite - cannot establish scale");
        std::process::exit(1);
    };
    let mut best_scale: Option<(f64, f64, i32, i32, Img)> = None;
    let mut scale = 0.80;
    while scale <= 2.60 {
        let (nw, nh) = ((shot.w as f64 / scale) as i32, (shot.h as f64 / scale) as i32);
        if nw >= frame.w && nh >= frame.h {
            let norm = shot.resize(nw, nh);
            let n4 = norm.resize((nw / 4).max(1), (nh / 4).max(1));
            if let Some((x, y, err)) = find(&norm, &n4, frame) {
                if best_scale.as_ref().is_none_or(|b| err < b.1) {
                    best_scale = Some((scale, err, x, y, norm));
                }
            }
        }
        scale += 0.05;
    }
    let Some((scale, err, fx0, fy0, norm)) = best_scale else {
        eprintln!("could not locate the storybook frame in this screenshot");
        std::process::exit(1);
    };
    println!(
        "scale {:.2} (frame found at {},{} with mean error {:.1}/255)",
        scale, fx0, fy0, err
    );
    if err > 24.0 {
        println!("[warn] the frame match is poor - is this a screenshot of the v83 client?");
    }
    let norm4 = norm.resize((norm.w / 4).max(1), (norm.h / 4).max(1));

    // ---- locate every sprite ----
    let mut names: Vec<&String> = sprites
        .keys()
        .filter(|n| *n != "frame" && (filter.is_empty() || n.contains(&filter)))
        .collect();
    names.sort();

    let mut hits: Vec<(String, i32, i32, f64)> = Vec::new();
    let mut missed = 0usize;
    for n in &names {
        let sp = &sprites[*n];
        match find(&norm, &norm4, sp) {
            // Above this the "match" is coincidence, not the sprite being on screen.
            Some((x, y, e)) if e <= 12.0 => hits.push((n.to_string(), x - fx0, y - fy0, e)),
            _ => missed += 1,
        }
    }
    hits.sort_by(|a, b| a.3.partial_cmp(&b.3).unwrap_or(std::cmp::Ordering::Equal));

    println!("\n{} sprite(s) located, {missed} not on screen\n", hits.len());
    println!("{:<24} {:>6} {:>6}   {:>7}  {}", "sprite", "frameX", "frameY", "err", "confidence");
    for (n, x, y, e) in &hits {
        let conf = if *e < 2.0 {
            "exact"
        } else if *e < 6.0 {
            "good"
        } else {
            "weak - check"
        };
        println!("{n:<24} {x:>6} {y:>6}   {e:>7.2}  {conf}");
    }

    // ---- write a layout file ----
    //
    // Pasting coordinates into source by hand is the thing that keeps going wrong: it invites
    // nudging one number at a time and never converges. Instead the whole screen is written out
    // as data the client reads, so a screen is corrected by re-running this against a fresh
    // screenshot rather than by editing code.
    //
    // Only one state of each button is kept (the drawn one), and duplicates at the same spot are
    // dropped, because a screenshot cannot tell `_normal` from `_mouseOver` when they are nearly
    // identical.
    if let Some(out) = layout_out {
        let mut chosen: Vec<(String, i32, i32, f64)> = Vec::new();
        for (n, x, y, e) in hits.iter().filter(|h| h.3 < 6.0) {
            let base = n
                .rsplit_once('_')
                .filter(|(_, st)| {
                    matches!(*st, "normal" | "mouseOver" | "pressed" | "disabled" | "keyFocused")
                })
                .map(|(b, _)| b.to_string())
                .unwrap_or_else(|| n.clone());
            // Keep the best-scoring entry per underlying sprite.
            match chosen.iter_mut().find(|c| c.0 == base) {
                Some(prev) if prev.3 <= *e => continue,
                Some(prev) => *prev = (base, *x, *y, *e),
                None => chosen.push((base, *x, *y, *e)),
            }
        }
        chosen.sort_by(|a, b| a.0.cmp(&b.0));
        let mut body = String::new();
        body += "# Generated by uimatch from a screenshot of the real client.
";
        body += "# Frame coordinates (the 800x600 space ui.rs uses). Do not hand-edit: re-run
";
        body += "# uimatch against a fresh screenshot instead.
";
        body += "# name x y err
";
        for (n, x, y, e) in &chosen {
            body += &format!("{n} {x} {y} {e:.2}
");
        }
        match std::fs::write(&out, body) {
            Ok(()) => println!("
wrote {} entries to {out}", chosen.len()),
            Err(e) => println!("
could not write {out}: {e}"),
        }
    } else {
        println!(
            "
Pass a fourth argument to write a layout file, e.g.
               uimatch shot.png crates/web/assets/ui \"\" crates/web/assets/ui/worldselect.layout"
        );
    }
}
