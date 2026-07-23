//! Composite the real v83 login background into one PNG.
//!
//!   wzloginbg <UI.wz> <Map.wz> <out.png>
//!
//! `UI.wz/MapLogin.img` is itself a MAP: its `back/*` entries describe the login scene, but the
//! sprites they name (`bS = "login"`) live in `Map.wz/Back/login.img`. So this reads the layer
//! list from one archive and the art from the other, then composites with the same rules the
//! map renderer uses (per-type tiling, layer alpha, flip). The login screen has no camera, so
//! layers land at `(x - origin)` and tile to fill.

use std::fs;
use std::io::BufWriter;
use wz::img::{decode_canvas, parse_image, Canvas, WzValue};
use wz::{crypto::WzKey, WzFile};

const W: i32 = 800;
const H: i32 = 600;

fn child<'a>(v: &'a WzValue, name: &str) -> Option<&'a WzValue> {
    match v {
        WzValue::Sub(l) => l.iter().find(|(n, _)| n == name).map(|(_, c)| c),
        WzValue::Canvas(c) => c.subs.iter().find(|(n, _)| n == name).map(|(_, c)| c),
        _ => None,
    }
}
fn nav<'a>(v: &'a WzValue, path: &[&str]) -> Option<&'a WzValue> {
    let mut cur = v;
    for p in path {
        cur = child(cur, p)?;
    }
    Some(cur)
}
fn gi(v: &WzValue, name: &str) -> Option<i32> {
    match child(v, name)? {
        WzValue::Int(i) => Some(*i),
        WzValue::Short(s) => Some(*s as i32),
        _ => None,
    }
}
fn gs(v: &WzValue, name: &str) -> Option<String> {
    match child(v, name)? {
        WzValue::Str(s) => Some(s.clone()),
        _ => None,
    }
}
fn origin(c: &Canvas) -> (i32, i32) {
    c.subs
        .iter()
        .find_map(|(n, v)| match (n.as_str(), v) {
            ("origin", WzValue::Vector(x, y)) => Some((*x, *y)),
            _ => None,
        })
        .unwrap_or((0, 0))
}

fn blit(dst: &mut [u8], src: &[u8], sw: i32, sh: i32, x0: i32, y0: i32, alpha: u32, flip: bool) {
    for row in 0..sh {
        let dy = y0 + row;
        if dy < 0 || dy >= H {
            continue;
        }
        for col in 0..sw {
            let dx = x0 + col;
            if dx < 0 || dx >= W {
                continue;
            }
            let scol = if flip { sw - 1 - col } else { col };
            let si = ((row * sw + scol) * 4) as usize;
            let a = (src[si + 3] as u32 * alpha + 127) / 255;
            if a == 0 {
                continue;
            }
            let di = ((dy * W + dx) * 4) as usize;
            let da = dst[di + 3] as u32;
            let oa = a + da * (255 - a) / 255;
            if oa == 0 {
                continue;
            }
            for c in 0..3 {
                let s = src[si + c] as u32;
                let d = dst[di + c] as u32;
                dst[di + c] = ((s * a + d * da * (255 - a) / 255) / oa) as u8;
            }
            dst[di + 3] = oa as u8;
        }
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    if a.len() < 3 {
        eprintln!("usage: wzloginbg <UI.wz> <Map.wz> <out.png>");
        std::process::exit(2);
    }

    // --- layer list from UI.wz/MapLogin.img ---
    let mut ui = WzFile::open(&a[0]).expect("open UI.wz");
    let ukey = WzKey::new(ui.detect_iv(), 0x40000);
    let (_, uoff) = ui.find_image_path(&["MapLogin.img"], &ukey).expect("MapLogin.img");
    let maplogin = parse_image(&mut ui.reader, uoff, &ukey);

    // --- sprites from Map.wz/Back/login.img ---
    let mut mp = WzFile::open(&a[1]).expect("open Map.wz");
    let mkey = WzKey::new(mp.detect_iv(), 0x40000);
    let (_, moff) = mp
        .find_image_path(&["Back", "login.img"], &mkey)
        .expect("Back/login.img in Map.wz");
    let backimg = parse_image(&mut mp.reader, moff, &mkey);
    let mdata = mp.reader.all();

    // Optional view offset (the login scene uses map coordinates, so the visible window
    // has to be positioned over it). Defaults chosen from the layer bounds printed below.
    let offx: i32 = a.get(3).and_then(|v| v.parse().ok()).unwrap_or(0);
    let offy: i32 = a.get(4).and_then(|v| v.parse().ok()).unwrap_or(0);
    let verbose = std::env::var("LOGINBG_VERBOSE").is_ok();
    let mut out = vec![0u8; (W * H * 4) as usize];
    let mut drawn = 0;
    let (mut bx0, mut by0, mut bx1, mut by1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);

    let backs = child(&maplogin, "back").expect("back list");
    let entries: Vec<(String, &WzValue)> = match backs {
        WzValue::Sub(l) => l.iter().map(|(n, v)| (n.clone(), v)).collect(),
        _ => Vec::new(),
    };
    // numeric order matters (draw back-to-front)
    let mut order: Vec<(i32, &WzValue)> = entries
        .iter()
        .filter_map(|(n, v)| n.parse::<i32>().ok().map(|i| (i, *v)))
        .collect();
    order.sort_by_key(|(i, _)| *i);

    for (idx, b) in order {
        let bs = gs(b, "bS").unwrap_or_default();
        if bs.is_empty() {
            continue;
        }
        let no = gi(b, "no").unwrap_or(0);
        let ani = gi(b, "ani").unwrap_or(0);
        let (x, y) = (gi(b, "x").unwrap_or(0), gi(b, "y").unwrap_or(0));
        let typ = gi(b, "type").unwrap_or(0);
        let alpha = gi(b, "a").unwrap_or(255).clamp(0, 255) as u32;
        let flip = gi(b, "f").unwrap_or(0) != 0;
        let (cxo, cyo) = (gi(b, "cx").unwrap_or(0), gi(b, "cy").unwrap_or(0));

        let nostr = no.to_string();
        let node = if ani == 1 {
            nav(&backimg, &["ani", nostr.as_str(), "0"])
        } else {
            nav(&backimg, &["back", nostr.as_str()])
        };
        let Some(WzValue::Canvas(c)) = node else {
            eprintln!("layer {idx}: missing {bs}/{no} (ani={ani})");
            continue;
        };
        let Some((sw, sh, rgba)) = decode_canvas(mdata, c, &mkey) else {
            eprintln!("layer {idx}: decode failed");
            continue;
        };
        let (ox, oy) = origin(c);
        let (sw, sh) = (sw as i32, sh as i32);
        let cx = if cxo > 0 { cxo } else { sw.max(1) };
        let cy = if cyo > 0 { cyo } else { sh.max(1) };
        let htile = matches!(typ, 1 | 3 | 4 | 6 | 7);
        let vtile = matches!(typ, 2 | 3 | 5 | 6 | 7);

        // No camera on the login screen: the layer sits at (x - origin), tiling to fill.
        let mut sx = x - ox + offx;
        let mut sy = y - oy + offy;
        bx0 = bx0.min(sx);
        by0 = by0.min(sy);
        bx1 = bx1.max(sx + sw);
        by1 = by1.max(sy + sh);
        if verbose {
            println!(
                "layer {idx:2}: no={no} type={typ} a={alpha} size={sw}x{sh} origin=({ox},{oy}) pos=({sx},{sy})"
            );
        }
        if htile {
            while sx > 0 {
                sx -= cx;
            }
        }
        if vtile {
            while sy > 0 {
                sy -= cy;
            }
        }
        let xs: Vec<i32> = if htile {
            (0..).map(|i| sx + i * cx).take_while(|&v| v < W).collect()
        } else {
            vec![sx]
        };
        let ys: Vec<i32> = if vtile {
            (0..).map(|i| sy + i * cy).take_while(|&v| v < H).collect()
        } else {
            vec![sy]
        };
        for &yy in &ys {
            for &xx in &xs {
                blit(&mut out, &rgba, sw, sh, xx, yy, alpha, flip);
            }
        }
        drawn += 1;
    }

    let file = fs::File::create(&a[2]).unwrap();
    let mut enc = png::Encoder::new(BufWriter::new(file), W as u32, H as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&out).unwrap();
    println!("composited {drawn} login background layers -> {}", a[2]);
    println!("layer bounds: x {bx0}..{bx1}  y {by0}..{by1}  (canvas is {W}x{H}, offset {offx},{offy})");
}
