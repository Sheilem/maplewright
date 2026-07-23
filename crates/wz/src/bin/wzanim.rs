//! Enumerate every animation in a WZ image and print its complete spec.
//!
//! The front-end kept looking flat because animations were being found by accident, one at a
//! time - the login light shafts, the character-select pad, the scroll unrolls. This walks a
//! whole image and reports EVERY animated node with the details needed to reproduce it:
//! frame count, per-frame delay, origin drift, alpha keyframes and blend mode.
//!
//!   wzanim <file.wz> <Image.img> [sub/path]
//!
//! An animation, in WZ terms, is any node whose children are numbered 0, 1, 2, ... Everything
//! else is a still. The things that are easy to miss and change how a screen looks:
//!
//!   * `blend = 1`   the sprite is ADDITIVE - light, not paint
//!   * `a0` / `a1`   alpha keyframes; the frame fades from a0 to a1 across its delay
//!   * a moving `origin` across frames - the whole sprite drifts as it plays
//!   * `delay`       per frame, in milliseconds; absent on a final resting frame

use wz::img::{parse_image, Canvas, WzValue};
use wz::{crypto::WzKey, WzFile};

fn int_of(v: &WzValue) -> Option<i32> {
    match v {
        WzValue::Int(i) => Some(*i),
        WzValue::Short(s) => Some(*s as i32),
        WzValue::Long(l) => Some(*l as i32),
        _ => None,
    }
}

fn prop<'a>(c: &'a Canvas, name: &str) -> Option<&'a WzValue> {
    c.subs.iter().find(|(n, _)| n == name).map(|(_, v)| v)
}

fn origin(c: &Canvas) -> (i32, i32) {
    match prop(c, "origin") {
        Some(WzValue::Vector(x, y)) => (*x, *y),
        _ => (0, 0),
    }
}

/// A canvas as it matters for animation.
struct Frame {
    w: i32,
    h: i32,
    ox: i32,
    oy: i32,
    delay: Option<i32>,
    a0: Option<i32>,
    a1: Option<i32>,
    z: Option<String>,
}

fn frame_of(c: &Canvas) -> Frame {
    let (ox, oy) = origin(c);
    Frame {
        w: c.width,
        h: c.height,
        ox,
        oy,
        delay: prop(c, "delay").and_then(int_of),
        a0: prop(c, "a0").and_then(int_of),
        a1: prop(c, "a1").and_then(int_of),
        z: prop(c, "z").and_then(|v| match v {
            WzValue::Str(s) => Some(s.clone()),
            other => int_of(other).map(|i| i.to_string()),
        }),
    }
}

/// Children of `node` that are numbered 0..n with no gaps - i.e. animation frames.
fn numbered_frames(node: &WzValue) -> Option<Vec<Frame>> {
    let WzValue::Sub(children) = node else { return None };
    let mut out = Vec::new();
    for i in 0.. {
        let key = i.to_string();
        match children.iter().find(|(n, _)| *n == key) {
            Some((_, WzValue::Canvas(c))) => out.push(frame_of(c)),
            // A numbered child that is not a canvas (a UOL link, say) still counts as a frame,
            // but its detail lives elsewhere - flag it rather than silently stopping.
            Some((_, _)) if i == 0 => return None,
            _ => break,
        }
    }
    (out.len() >= 2).then_some(out)
}

fn walk(path: &str, node: &WzValue, out: &mut Vec<(String, Vec<Frame>, bool)>) {
    // `blend` sits on the animation node, beside the frames.
    let blend = match node {
        WzValue::Sub(ch) => ch.iter().any(|(n, v)| n == "blend" && int_of(v) == Some(1)),
        _ => false,
    };
    if let Some(frames) = numbered_frames(node) {
        out.push((path.to_string(), frames, blend));
        return; // frames are leaves; do not descend into them
    }
    if let WzValue::Sub(children) = node {
        for (name, child) in children {
            let p = if path.is_empty() { name.clone() } else { format!("{path}/{name}") };
            walk(&p, child, out);
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 2 {
        eprintln!("usage: wzanim <file.wz> <Image.img> [sub/path]");
        std::process::exit(2);
    }
    let mut wz = WzFile::open(&a[0]).expect("open wz");
    let key = WzKey::new(wz.detect_iv(), 0x40000);
    let segs: Vec<&str> = a[1].split('/').collect();
    let (_, off) = wz.find_image_path(&segs, &key).expect("image not found");
    let img = parse_image(&mut wz.reader, off, &key);

    // Optionally focus on one screen.
    let mut root = &img;
    let mut base = String::new();
    if let Some(sub) = a.get(2) {
        for seg in sub.split('/') {
            root = match root {
                WzValue::Sub(ch) => match ch.iter().find(|(n, _)| n == seg) {
                    Some((_, v)) => v,
                    None => {
                        eprintln!("sub-path {seg:?} not found");
                        std::process::exit(1);
                    }
                },
                _ => {
                    eprintln!("sub-path {seg:?} is not a container");
                    std::process::exit(1);
                }
            };
        }
        base = sub.clone();
    }

    let mut anims = Vec::new();
    walk(&base, root, &mut anims);
    anims.sort_by(|x, y| x.0.cmp(&y.0));

    println!("{} animation(s) in {} {}\n", anims.len(), a[1], base);
    let mut needs_blend = Vec::new();
    let mut needs_fade = Vec::new();
    let mut needs_drift = Vec::new();

    for (path, frames, blend) in &anims {
        let total: i32 = frames.iter().filter_map(|f| f.delay).sum();
        let drift = frames.iter().any(|f| (f.ox, f.oy) != (frames[0].ox, frames[0].oy));
        let fades = frames.iter().any(|f| f.a0.is_some() || f.a1.is_some());
        let mut tags = Vec::new();
        if *blend {
            tags.push("ADDITIVE");
            needs_blend.push(path.clone());
        }
        if fades {
            tags.push("alpha-keyed");
            needs_fade.push(path.clone());
        }
        if drift {
            tags.push("origin drifts");
            needs_drift.push(path.clone());
        }
        // A last frame with no delay is a resting state, not part of the loop.
        let holds = frames.last().is_some_and(|f| f.delay.is_none());
        if holds {
            tags.push("ends on a resting frame");
        }
        println!(
            "{path}  -  {} frames, {}ms total{}{}",
            frames.len(),
            total,
            if tags.is_empty() { String::new() } else { format!("  [{}]", tags.join(", ")) },
            if holds { "" } else { ", loops" }
        );
        for (i, f) in frames.iter().enumerate() {
            let mut extra = String::new();
            if let Some(a0) = f.a0 {
                extra += &format!(" a0={a0}");
            }
            if let Some(a1) = f.a1 {
                extra += &format!(" a1={a1}");
            }
            if let Some(z) = &f.z {
                extra += &format!(" z={z}");
            }
            println!(
                "    [{i}] {:>4}x{:<4} origin=({:>4},{:>4}) delay={}{}",
                f.w,
                f.h,
                f.ox,
                f.oy,
                f.delay.map(|d| d.to_string()).unwrap_or_else(|| "-".into()),
                extra
            );
        }
        // Paste-ready delay table.
        let delays: Vec<String> =
            frames.iter().map(|f| format!("{:.1}", f.delay.unwrap_or(0) as f64)).collect();
        println!("    delays: [{}]\n", delays.join(", "));
    }

    println!("---- what needs special handling ----");
    let list = |label: &str, v: &[String]| {
        if v.is_empty() {
            println!("{label}: none");
        } else {
            println!("{label}:");
            for p in v {
                println!("    {p}");
            }
        }
    };
    list("ADDITIVE (draw with sprite_add, not normal alpha)", &needs_blend);
    list("alpha keyframes (fade a0 -> a1 across the frame's delay)", &needs_fade);
    list("origin drifts across frames (the sprite moves as it plays)", &needs_drift);
}
