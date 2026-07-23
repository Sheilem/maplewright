//! wzmap - assemble real maps from Map.wz and composite them to PNGs.
//! The M0 "throwaway renderer": resolve every tile/object/background cross-reference
//! to a sprite and blit them in layer/z order.
//!
//! Single:  wzmap <Map.wz> out.png  Map/Map0/000010000.img
//! Batch:   wzmap <Map.wz> <outdir> Map/Map1/100000000.img Map/Map1/101000000.img ...
//!          (loads Map.wz once; shared tilesets are cached across maps)

use std::collections::HashMap;
use std::fs::File;
use std::io::BufWriter;
use wz::img::{decode_canvas, parse_image, Canvas, WzValue};
use wz::{crypto::WzKey, WzFile};

// ---- WzValue tree helpers ----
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
fn as_i32(v: &WzValue) -> Option<i32> {
    match v {
        WzValue::Int(i) => Some(*i),
        WzValue::Short(s) => Some(*s as i32),
        WzValue::Long(l) => Some(*l as i32),
        WzValue::Str(s) => s.trim().parse().ok(),
        _ => None,
    }
}
fn gi(v: &WzValue, name: &str) -> Option<i32> {
    child(v, name).and_then(as_i32)
}
fn gs(v: &WzValue, name: &str) -> Option<String> {
    match child(v, name) {
        Some(WzValue::Str(s)) => Some(s.clone()),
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
fn canvas_z(c: &Canvas) -> i32 {
    c.subs
        .iter()
        .find_map(|(n, v)| if n == "z" { as_i32(v) } else { None })
        .unwrap_or(0)
}

struct TileP {
    ts: String,
    u: String,
    no: i32,
    x: i32,
    y: i32,
    layer: usize,
}
struct ObjP {
    os: String,
    l0: String,
    l1: String,
    l2: String,
    x: i32,
    y: i32,
    z: i32,
    f: i32,
    layer: usize,
}
struct BackP {
    bs: String,
    no: i32,
    x: i32,
    y: i32,
    typ: i32,
    a: i32,
    front: i32,
    ani: i32,
    rx: i32,
    ry: i32,
    cx: i32,
    cy: i32,
    f: i32,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: wzmap <Map.wz> <out.png|outdir> <mappath...>");
        std::process::exit(2);
    }
    let wz_path = &args[0];
    let out = &args[1];
    let maps = &args[2..];

    let mut wz = WzFile::open(wz_path).expect("open Map.wz");
    let iv = wz.detect_iv();
    let key = WzKey::new(iv, 0x40000);
    let mut cache: HashMap<String, WzValue> = HashMap::new();

    let single = maps.len() == 1 && out.ends_with(".png");
    for mp in maps {
        let outfile = if single {
            out.clone()
        } else {
            let base = mp.rsplit('/').next().unwrap_or(mp).trim_end_matches(".img");
            format!("{}/{}.png", out.trim_end_matches('/'), base)
        };
        match render_map(&mut wz, &key, &mut cache, mp, &outfile, wz_path) {
            Ok((w, h, d, s)) => println!("OK   {mp} -> {outfile}  {w}x{h}  drawn={d} skip={s}"),
            Err(e) => println!("FAIL {mp}: {e}"),
        }
    }
}

fn render_map(
    wz: &mut WzFile,
    key: &WzKey,
    cache: &mut HashMap<String, WzValue>,
    map_path: &str,
    out: &str,
    wz_path: &str,
) -> Result<(i32, i32, usize, usize), String> {
    let segs: Vec<&str> = map_path.split('/').collect();
    // WZMAP_IMGSRC lets the map IMAGE come from a different archive than its art. UI.wz's
    // MapLogin.img (the login screen scene) is a real map whose Back/Tile/Obj sets live in
    // Map.wz, so: WZMAP_IMGSRC=UI.wz wzmap Map.wz out.png MapLogin.img
    let map = match std::env::var("WZMAP_IMGSRC") {
        Ok(src) => {
            let mut other = WzFile::open(&src).map_err(|e| e.to_string())?;
            let okey = WzKey::new(other.detect_iv(), 0x40000);
            let (_, ooff) = other
                .find_image_path(&segs, &okey)
                .ok_or("map image not found in WZMAP_IMGSRC")?;
            parse_image(&mut other.reader, ooff, &okey)
        }
        Err(_) => {
            let (_, off) = wz.find_image_path(&segs, key).ok_or("map image not found")?;
            parse_image(&mut wz.reader, off, key)
        }
    };

    // ---- collect placements ----
    let mut backs = Vec::new();
    if let Some(WzValue::Sub(list)) = child(&map, "back") {
        for (_, b) in list {
            if let Some(bs) = gs(b, "bS") {
                if bs.is_empty() {
                    continue;
                }
                backs.push(BackP {
                    bs,
                    no: gi(b, "no").unwrap_or(0),
                    x: gi(b, "x").unwrap_or(0),
                    y: gi(b, "y").unwrap_or(0),
                    typ: gi(b, "type").unwrap_or(0),
                    a: gi(b, "a").unwrap_or(255),
                    front: gi(b, "front").unwrap_or(0),
                    ani: gi(b, "ani").unwrap_or(0),
                    rx: gi(b, "rx").unwrap_or(0),
                    ry: gi(b, "ry").unwrap_or(0),
                    cx: gi(b, "cx").unwrap_or(0),
                    cy: gi(b, "cy").unwrap_or(0),
                    f: gi(b, "f").unwrap_or(0),
                });
            }
        }
    }
    let mut tiles = Vec::new();
    let mut objs = Vec::new();
    for li in 0..8usize {
        let ln = li.to_string();
        let layer = match child(&map, &ln) {
            Some(l) => l,
            None => continue,
        };
        let ts = child(layer, "info").and_then(|i| gs(i, "tS"));
        if let (Some(ts), Some(WzValue::Sub(tl))) = (&ts, child(layer, "tile")) {
            for (_, t) in tl {
                tiles.push(TileP {
                    ts: ts.clone(),
                    u: gs(t, "u").unwrap_or_default(),
                    no: gi(t, "no").unwrap_or(0),
                    x: gi(t, "x").unwrap_or(0),
                    y: gi(t, "y").unwrap_or(0),
                    layer: li,
                });
            }
        }
        if let Some(WzValue::Sub(ol)) = child(layer, "obj") {
            for (_, o) in ol {
                objs.push(ObjP {
                    os: gs(o, "oS").unwrap_or_default(),
                    l0: gs(o, "l0").unwrap_or_default(),
                    l1: gs(o, "l1").unwrap_or_default(),
                    l2: gs(o, "l2").unwrap_or_default(),
                    x: gi(o, "x").unwrap_or(0),
                    y: gi(o, "y").unwrap_or(0),
                    z: gi(o, "z").unwrap_or(0),
                    f: gi(o, "f").unwrap_or(0),
                    layer: li,
                });
            }
        }
    }

    // ---- bounds: VR, else miniMap, else tile/object extents ----
    let info = child(&map, "info").ok_or("no info node")?;
    let mut vl = gi(info, "VRLeft").unwrap_or(0);
    let mut vt = gi(info, "VRTop").unwrap_or(0);
    let mut vr = gi(info, "VRRight").unwrap_or(0);
    let mut vb = gi(info, "VRBottom").unwrap_or(0);
    if vr - vl <= 0 || vb - vt <= 0 {
        if let Some(mm) = child(&map, "miniMap") {
            let cx = gi(mm, "centerX").unwrap_or(0);
            let cy = gi(mm, "centerY").unwrap_or(0);
            let mw = gi(mm, "width").unwrap_or(0);
            let mh = gi(mm, "height").unwrap_or(0);
            if mw > 0 && mh > 0 {
                vl = -cx;
                vt = -cy;
                vr = mw - cx;
                vb = mh - cy;
            }
        }
    }
    if vr - vl <= 0 || vb - vt <= 0 {
        let xs: Vec<i32> = tiles.iter().map(|t| t.x).chain(objs.iter().map(|o| o.x)).collect();
        let ys: Vec<i32> = tiles.iter().map(|t| t.y).chain(objs.iter().map(|o| o.y)).collect();
        if xs.is_empty() {
            return Err("no VR / miniMap / tiles to bound the map".into());
        }
        vl = xs.iter().min().unwrap() - 250;
        vr = xs.iter().max().unwrap() + 250;
        vt = ys.iter().min().unwrap() - 300;
        vb = ys.iter().max().unwrap() + 300;
    }
    let (w, h) = (vr - vl, vb - vt);
    if w <= 0 || h <= 0 || w > 12000 || h > 12000 {
        return Err(format!("unbounded map {w}x{h}"));
    }
    let (offx, offy) = (-vl, -vt);

    // ---- ensure needed set-images are parsed into the shared cache ----
    let mut want: Vec<String> = Vec::new();
    for t in &tiles {
        want.push(format!("Tile/{}.img", t.ts));
    }
    for o in &objs {
        want.push(format!("Obj/{}.img", o.os));
    }
    for b in &backs {
        want.push(format!("Back/{}.img", b.bs));
    }
    want.sort();
    want.dedup();
    for p in &want {
        if cache.contains_key(p) {
            continue;
        }
        let ps: Vec<&str> = p.split('/').collect();
        if let Some((_, off)) = wz.find_image_path(&ps, key) {
            let v = parse_image(&mut wz.reader, off, key);
            cache.insert(p.clone(), v);
        }
    }

    // ---- render ----
    let data = wz.reader.all();
    let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
    let mut stats = (0usize, 0usize);

    // In background-dump mode the client draws backgrounds live (parallax), so the baked
    // PNG must stay a transparent FOREGROUND (tiles + objects only) with no baked backdrop.
    let bgdump = std::env::var("WZMAP_BGDUMP").ok();

    if bgdump.is_none() {
        for b in backs.iter().filter(|b| b.front == 0) {
            draw_back(&mut buf, w, h, data, key, cache, b, offx, offy, &mut stats);
        }
    }
    for li in 0..8usize {
        let mut lt: Vec<&TileP> = tiles.iter().filter(|t| t.layer == li).collect();
        lt.sort_by_key(|t| {
            let no = t.no.to_string();
            cache
                .get(&format!("Tile/{}.img", t.ts))
                .and_then(|tree| nav(tree, &[t.u.as_str(), no.as_str()]))
                .and_then(|v| if let WzValue::Canvas(c) = v { Some(canvas_z(c)) } else { None })
                .unwrap_or(0)
        });
        for t in lt {
            let no = t.no.to_string();
            if let Some(tree) = cache.get(&format!("Tile/{}.img", t.ts)) {
                if let Some(WzValue::Canvas(c)) = nav(tree, &[t.u.as_str(), no.as_str()]) {
                    place(&mut buf, w, h, data, key, c, t.x, t.y, offx, offy, false, 255, &mut stats);
                    continue;
                }
            }
            stats.1 += 1;
        }
        let mut lo: Vec<&ObjP> = objs.iter().filter(|o| o.layer == li).collect();
        lo.sort_by_key(|o| o.z);
        for o in lo {
            if let Some(c) = resolve_obj(cache, o) {
                place(&mut buf, w, h, data, key, c, o.x, o.y, offx, offy, o.f == 1, 255, &mut stats);
            } else {
                stats.1 += 1;
            }
        }
    }
    if bgdump.is_none() {
        for b in backs.iter().filter(|b| b.front == 1) {
            draw_back(&mut buf, w, h, data, key, cache, b, offx, offy, &mut stats);
        }
    }

    // Optional: overlay footholds (the physics ground geometry) in red.
    if std::env::var("WZMAP_FH").is_ok() {
        let mut n = 0;
        if let Some(fh) = child(&map, "foothold") {
            for layer in kids(fh) {
                for group in kids(layer) {
                    for seg in kids(group) {
                        if let (Some(x1), Some(y1), Some(x2), Some(y2)) = (
                            gi(seg, "x1"),
                            gi(seg, "y1"),
                            gi(seg, "x2"),
                            gi(seg, "y2"),
                        ) {
                            draw_line(&mut buf, w, h, x1 + offx, y1 + offy, x2 + offx, y2 + offy, [255, 40, 40, 255]);
                            n += 1;
                        }
                    }
                }
            }
        }
        eprintln!("footholds drawn: {n}");
    }

    // Optional: simulate a character (walk + jump) and draw its trajectory in cyan.
    if std::env::var("WZMAP_SIM").is_ok() {
        let mut fhs: Vec<[f64; 4]> = Vec::new();
        if let Some(fh) = child(&map, "foothold") {
            for layer in kids(fh) {
                for group in kids(layer) {
                    for seg in kids(group) {
                        if let (Some(x1), Some(y1), Some(x2), Some(y2)) =
                            (gi(seg, "x1"), gi(seg, "y1"), gi(seg, "x2"), gi(seg, "y2"))
                        {
                            fhs.push([x1 as f64, y1 as f64, x2 as f64, y2 as f64]);
                        }
                    }
                }
            }
        }
        if let Some(start) = pick_start(&fhs) {
            let sim = Sim { gravity: 2000.0, fall: 670.0, jump: 555.0, walk: 125.0 };
            let path = simulate(&fhs, &sim, start);
            for dy in -1..=1 {
                for win in path.windows(2) {
                    draw_line(
                        &mut buf, w, h,
                        win[0].0 as i32 + offx, win[0].1 as i32 + offy + dy,
                        win[1].0 as i32 + offx, win[1].1 as i32 + offy + dy,
                        [0, 235, 255, 255],
                    );
                }
            }
            eprintln!("sim: start ({:.0},{:.0}), {} points", start.0, start.1, path.len());
        }
    }

    // A character driven by the validated `physics` crate on this map's real footholds.
    if std::env::var("WZMAP_PLAY").is_ok() {
        let fhs = load_footholds(&map);
        let tree = physics::FootholdTree::new(&fhs);
        // Spawn on the leftmost reasonably-long floor.
        let mut spawn = (0.0f64, 0.0f64);
        let mut best = 1e9f64;
        for f in &fhs {
            if (f.x2 - f.x1).abs() > 40.0 {
                let lx = f.x1.min(f.x2);
                if lx < best {
                    best = lx;
                    spawn = (lx + 40.0, f.y1.min(f.y2) - 2.0);
                }
            }
        }
        let s = physics::Stats { speed_pct: 103.0, jump_pct: 100.0 };
        let dt = 0.008;
        let mut b = physics::Body { x: spawn.0, y: spawn.1, grounded: true, ..Default::default() };
        let mut path: Vec<(f64, f64)> = Vec::new();
        let mut strobe: Vec<(f64, f64)> = Vec::new();
        for i in 0..700 {
            let t = i as f64 * dt;
            let jump = t > 0.4 && ((t + dt) % 1.4) < dt; // jump ~every 1.4 s
            physics::step(&mut b, &tree, &s, &physics::Input { dir: 1.0, jump, down: false }, dt);
            path.push((b.x, b.y));
            if i % 22 == 0 {
                strobe.push((b.x, b.y));
            }
        }
        for win in path.windows(2) {
            draw_line(&mut buf, w, h, win[0].0 as i32 + offx, win[0].1 as i32 + offy,
                      win[1].0 as i32 + offx, win[1].1 as i32 + offy, [0, 235, 255, 255]);
        }
        for &(px, py) in &strobe {
            fill_rect(&mut buf, w, h, px as i32 + offx - 8, py as i32 + offy - 30, 16, 30, [255, 150, 40, 205]);
        }

        // M2: mobs drawn as REAL snail sprites (Mob.wz) patrolling their footholds via
        // the same physics + a trivial "walk-and-turn-at-the-edges" AI.
        let mob_wz = wz_path.replace("Map.wz", "Mob.wz");
        let snail = load_mob_anim(&mob_wz, "0100100", "move");
        let mut mob_fhs: Vec<&physics::Foothold> =
            fhs.iter().filter(|f| (f.x2 - f.x1).abs() > 50.0).collect();
        mob_fhs.sort_by(|a, b| (b.x2 - b.x1).abs().partial_cmp(&(a.x2 - a.x1).abs()).unwrap());
        for (mi, mfh) in mob_fhs.iter().take(3).enumerate() {
            let lo = mfh.x1.min(mfh.x2) + 15.0;
            let hi = mfh.x1.max(mfh.x2) - 15.0;
            let mut mb = physics::Body {
                x: (lo + hi) * 0.5,
                y: mfh.y1.min(mfh.y2) - 2.0,
                grounded: true,
                ..Default::default()
            };
            let mut dir = if mi % 2 == 0 { 1.0 } else { -1.0 };
            let mstats = physics::Stats { speed_pct: 40.0, jump_pct: 100.0 };
            let mut fcount = 0usize;
            for i in 0..700 {
                if mb.x <= lo {
                    dir = 1.0;
                } else if mb.x >= hi {
                    dir = -1.0;
                }
                physics::step(&mut mb, &tree, &mstats, &physics::Input { dir, jump: false, down: false }, dt);
                mb.x = mb.x.clamp(lo, hi);
                if i % 22 == 0 {
                    if snail.is_empty() {
                        fill_rect(&mut buf, w, h, mb.x as i32 + offx - 7, mb.y as i32 + offy - 14, 14, 14, [80, 220, 90, 205]);
                    } else {
                        let (fw, fhh, rgba, ox, oy) = &snail[fcount % snail.len()];
                        let flip = dir < 0.0;
                        let mut spr = rgba.clone();
                        if flip {
                            mirror_h(&mut spr, *fw, *fhh);
                        }
                        let sx = if flip {
                            mb.x as i32 - (*fw as i32 - ox) + offx
                        } else {
                            mb.x as i32 - ox + offx
                        };
                        let sy = mb.y as i32 - oy + offy;
                        blit(&mut buf, w, h, &spr, *fw, *fhh, sx, sy, 255);
                    }
                    fcount += 1;
                }
            }
        }
        eprintln!("play: {} footholds, char + {} mobs, snail frames={}", fhs.len(), mob_fhs.len().min(3), snail.len());
    }

    // Optional: dump this map's footholds + bounds for the live client to load.
    if let Ok(fh_out) = std::env::var("WZMAP_DUMP") {
        let mut dump = format!("{} {} {} {}\n", offx, offy, w, h);
        for foot in &load_footholds(&map) {
            dump += &format!("{} {} {} {} {} {} {}\n", foot.id, foot.x1, foot.y1, foot.x2, foot.y2, foot.prev, foot.next);
        }
        let _ = std::fs::write(&fh_out, dump);
    }

    // Optional: dump backgrounds (decoded image per layer + parallax metadata) so the
    // client can draw them live, camera-relative, with parallax (see HeavenClient's
    // MapBackgrounds: shift = r*(OFFSET - view)/100 + OFFSET; r=-100 world-locked, 0 skybox).
    if let Some(dir) = &bgdump {
        let _ = std::fs::create_dir_all(dir);
        let mut man = format!("{} {}\n", offx, offy);
        for (i, b) in backs.iter().enumerate() {
            let tree = match cache.get(&format!("Back/{}.img", b.bs)) {
                Some(t) => t,
                None => continue,
            };
            let no = b.no.to_string();
            let node = if b.ani == 1 {
                nav(tree, &["ani", no.as_str(), "0"])
            } else {
                nav(tree, &["back", no.as_str()])
            };
            let c = match node {
                Some(WzValue::Canvas(c)) => c,
                _ => continue,
            };
            let (sw, sh, rgba) = match decode_canvas(data, c, key) {
                Some(v) => v,
                None => continue,
            };
            let (ox, oy) = origin(c);
            if write_png(&format!("{}/bg_{}.png", dir, i), sw, sh, &rgba).is_ok() {
                man += &format!(
                    "bg_{}.png {} {} {} {} {} {} {} {} {} {} {} {} {} {}\n",
                    i, b.front, b.typ, b.f, b.a, b.rx, b.ry, b.cx, b.cy, b.x, b.y, ox, oy, sw, sh
                );
            }
        }
        let _ = std::fs::write(format!("{}/bg.txt", dir), man);
    }

    // WZMAP_VIEW=x,y,w,h crops the result to a viewport given in MAP coordinates (the same
    // space the object `x`/`y` properties use). `MapLogin.img` needs this: it is not one
    // scene but all three front-end screens stacked vertically in one map, and each screen is
    // just a different camera position over it.
    if let Ok(spec) = std::env::var("WZMAP_VIEW") {
        let n: Vec<i32> = spec.split(',').filter_map(|s| s.trim().parse().ok()).collect();
        if n.len() != 4 || n[2] <= 0 || n[3] <= 0 {
            return Err(format!("WZMAP_VIEW wants x,y,w,h - got {spec:?}"));
        }
        let (vx, vy, vw, vh) = (n[0] + offx, n[1] + offy, n[2], n[3]);
        let mut crop = vec![0u8; (vw * vh * 4) as usize];
        for y in 0..vh {
            let sy = vy + y;
            if sy < 0 || sy >= h {
                continue;
            }
            for x in 0..vw {
                let sx = vx + x;
                if sx < 0 || sx >= w {
                    continue;
                }
                let (si, di) = (((sy * w + sx) * 4) as usize, ((y * vw + x) * 4) as usize);
                crop[di..di + 4].copy_from_slice(&buf[si..si + 4]);
            }
        }
        println!("     view map({},{}) {vw}x{vh} from {w}x{h} (map origin at pixel {offx},{offy})", n[0], n[1]);
        write_png(out, vw as u32, vh as u32, &crop).map_err(|e| e.to_string())?;
        return Ok((vw, vh, stats.0, stats.1));
    }

    println!("     map bounds x {vl}..{vr}  y {vt}..{vb}  (map origin at pixel {offx},{offy})");
    write_png(out, w as u32, h as u32, &buf).map_err(|e| e.to_string())?;
    Ok((w, h, stats.0, stats.1))
}

/// Resolve an object placement to a canvas: direct, first animation frame, or `_inlink`.
fn resolve_obj<'a>(cache: &'a HashMap<String, WzValue>, o: &ObjP) -> Option<&'a Canvas> {
    let tree = cache.get(&format!("Obj/{}.img", o.os))?;
    let node = nav(tree, &[o.l0.as_str(), o.l1.as_str(), o.l2.as_str()])?;
    match node {
        WzValue::Canvas(c) => Some(c),
        other => {
            if let Some(WzValue::Canvas(c)) = child(other, "0") {
                return Some(c);
            }
            if let WzValue::Sub(children) = other {
                for (_, cv) in children {
                    if let WzValue::Canvas(c) = cv {
                        return Some(c);
                    }
                }
            }
            if let Some(WzValue::Str(link)) = child(other, "_inlink") {
                let p: Vec<&str> = link.split('/').collect();
                if let Some(WzValue::Canvas(c)) = nav(tree, &p) {
                    return Some(c);
                }
            }
            None
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_back(
    buf: &mut [u8],
    w: i32,
    h: i32,
    data: &[u8],
    key: &WzKey,
    cache: &HashMap<String, WzValue>,
    b: &BackP,
    offx: i32,
    offy: i32,
    stats: &mut (usize, usize),
) {
    let tree = match cache.get(&format!("Back/{}.img", b.bs)) {
        Some(t) => t,
        None => {
            stats.1 += 1;
            return;
        }
    };
    let no = b.no.to_string();
    let node = if b.ani == 1 {
        nav(tree, &["ani", no.as_str(), "0"])
    } else {
        nav(tree, &["back", no.as_str()])
    };
    let c = match node {
        Some(WzValue::Canvas(c)) => c,
        _ => {
            stats.1 += 1;
            return;
        }
    };
    let (sw, sh, rgba) = match decode_canvas(data, c, key) {
        Some(v) => v,
        None => {
            stats.1 += 1;
            return;
        }
    };
    let (ox, oy) = origin(c);
    let step_x = if sw > 0 { sw as i32 } else { 1 };
    let step_y = if sh > 0 { sh as i32 } else { 1 };
    let htile = matches!(b.typ, 1 | 3 | 4 | 6 | 7);
    let vtile = matches!(b.typ, 2 | 3 | 5 | 6 | 7);
    let base_x = b.x - ox + offx;
    let base_y = b.y - oy + offy;
    let xs: Vec<i32> = if htile {
        let mut s = base_x;
        while s > 0 {
            s -= step_x;
        }
        (0..).map(|i| s + i * step_x).take_while(|&x| x < w).collect()
    } else {
        vec![base_x]
    };
    let ys: Vec<i32> = if vtile {
        let mut s = base_y;
        while s > 0 {
            s -= step_y;
        }
        (0..).map(|i| s + i * step_y).take_while(|&y| y < h).collect()
    } else {
        vec![base_y]
    };
    for &y in &ys {
        for &x in &xs {
            blit(buf, w, h, &rgba, sw, sh, x, y, b.a.clamp(0, 255) as u32);
        }
    }
    stats.0 += 1;
}

#[allow(clippy::too_many_arguments)]
fn place(
    buf: &mut [u8],
    w: i32,
    h: i32,
    data: &[u8],
    key: &WzKey,
    c: &Canvas,
    wx: i32,
    wy: i32,
    offx: i32,
    offy: i32,
    flip: bool,
    alpha: u32,
    stats: &mut (usize, usize),
) {
    let (sw, sh, mut rgba) = match decode_canvas(data, c, key) {
        Some(v) => v,
        None => {
            stats.1 += 1;
            return;
        }
    };
    let (ox, oy) = origin(c);
    let sx = if flip { wx - (sw as i32 - ox) + offx } else { wx - ox + offx };
    let sy = wy - oy + offy;
    if flip {
        mirror_h(&mut rgba, sw, sh);
    }
    blit(buf, w, h, &rgba, sw, sh, sx, sy, alpha);
    stats.0 += 1;
}

fn mirror_h(rgba: &mut [u8], w: u32, h: u32) {
    let w = w as usize;
    for y in 0..h as usize {
        let row = &mut rgba[y * w * 4..(y + 1) * w * 4];
        for x in 0..w / 2 {
            for c in 0..4 {
                row.swap(x * 4 + c, (w - 1 - x) * 4 + c);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn blit(dst: &mut [u8], dw: i32, dh: i32, src: &[u8], sw: u32, sh: u32, ox: i32, oy: i32, ga: u32) {
    for y in 0..sh as i32 {
        for x in 0..sw as i32 {
            let (dx, dy) = (ox + x, oy + y);
            if dx < 0 || dy < 0 || dx >= dw || dy >= dh {
                continue;
            }
            let si = ((y as u32 * sw + x as u32) * 4) as usize;
            let sa = src[si + 3] as u32 * ga / 255;
            if sa == 0 {
                continue;
            }
            let di = ((dy * dw + dx) * 4) as usize;
            let da = dst[di + 3] as u32;
            // Porter-Duff "over" with a correct OUTPUT alpha, so a semi-transparent source
            // (e.g. the dark tutorial-button backing) stays semi-transparent in the foreground
            // PNG instead of baking to an opaque box that later covers the live background.
            let oa = sa + da * (255 - sa) / 255;
            if oa == 0 {
                continue;
            }
            for c in 0..3 {
                let s = src[si + c] as u32;
                let d = dst[di + c] as u32;
                dst[di + c] = ((s * sa + d * da * (255 - sa) / 255) / oa) as u8;
            }
            dst[di + 3] = oa as u8;
        }
    }
}

fn kids(v: &WzValue) -> Vec<&WzValue> {
    if let WzValue::Sub(l) = v {
        l.iter().map(|(_, c)| c).collect()
    } else {
        Vec::new()
    }
}

fn draw_line(buf: &mut [u8], dw: i32, dh: i32, mut x0: i32, mut y0: i32, x1: i32, y1: i32, col: [u8; 4]) {
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    loop {
        if x0 >= 0 && y0 >= 0 && x0 < dw && y0 < dh {
            let i = ((y0 * dw + x0) * 4) as usize;
            buf[i] = col[0];
            buf[i + 1] = col[1];
            buf[i + 2] = col[2];
            buf[i + 3] = col[3];
        }
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
}

// ---- M1: foothold collision + a fixed-step character stepper (visualization) ----
struct Sim {
    gravity: f64,
    fall: f64,
    jump: f64,
    walk: f64,
}

/// Ground height on a (non-wall) foothold segment at world x, if x is within it.
fn seg_ground(fh: &[f64; 4], x: f64) -> Option<f64> {
    let (x1, y1, x2, y2) = (fh[0], fh[1], fh[2], fh[3]);
    let (lx, rx) = if x1 <= x2 { (x1, x2) } else { (x2, x1) };
    if x < lx || x > rx || (x2 - x1).abs() < 0.5 {
        return None;
    }
    Some(y1 + (x - x1) / (x2 - x1) * (y2 - y1))
}

/// The foothold under x nearest the current foot level (the one we're walking on).
fn ground_at(fhs: &[[f64; 4]], x: f64, cur_y: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    for fh in fhs {
        if let Some(gy) = seg_ground(fh, x) {
            if (gy - cur_y).abs() < 40.0 {
                best = Some(match best {
                    Some(b) if (b - cur_y).abs() <= (gy - cur_y).abs() => b,
                    _ => gy,
                });
            }
        }
    }
    best
}

/// Highest foothold crossed while falling from y0 to y1 at x (landing).
fn landing(fhs: &[[f64; 4]], x: f64, y0: f64, y1: f64) -> Option<f64> {
    let mut best: Option<f64> = None;
    for fh in fhs {
        if let Some(gy) = seg_ground(fh, x) {
            if gy > y0 && gy <= y1 {
                best = Some(match best {
                    Some(b) if b <= gy => b,
                    _ => gy,
                });
            }
        }
    }
    best
}

/// Pick a starting spot: the left end of the leftmost reasonably-long flat foothold.
fn pick_start(fhs: &[[f64; 4]]) -> Option<(f64, f64)> {
    let mut best: Option<&[f64; 4]> = None;
    for fh in fhs {
        if (fh[2] - fh[0]).abs() >= 40.0 {
            let lx = fh[0].min(fh[2]);
            best = Some(match best {
                Some(b) if b[0].min(b[2]) <= lx => b,
                _ => fh,
            });
        }
    }
    best.map(|fh| {
        let x = fh[0].min(fh[2]) + 20.0;
        (x, seg_ground(fh, x).unwrap_or(fh[1]))
    })
}

/// Walk right, jump once, integrate against footholds; return the traced path.
fn simulate(fhs: &[[f64; 4]], s: &Sim, start: (f64, f64)) -> Vec<(f64, f64)> {
    let dt = 1.0 / 120.0;
    let (mut x, mut y) = start;
    let (mut vx, mut vy) = (0.0f64, 0.0f64);
    let mut grounded = true;
    let mut path = Vec::new();
    for i in 0..600 {
        let t = i as f64 * dt;
        let jump = grounded && t > 0.5 && t < 0.5 + dt;
        if grounded {
            vx = (vx + (s.walk / 0.12) * dt).min(s.walk);
            if jump {
                vy = -s.jump;
                grounded = false;
            } else {
                x += vx * dt;
                match ground_at(fhs, x, y) {
                    Some(gy) => y = gy,
                    None => grounded = false, // walked off the edge
                }
            }
        }
        if !grounded {
            vy = (vy + s.gravity * dt).min(s.fall);
            let (nx, ny) = (x + vx * dt, y + vy * dt);
            if vy > 0.0 {
                if let Some(gy) = landing(fhs, nx, y, ny) {
                    x = nx;
                    y = gy;
                    vy = 0.0;
                    grounded = true;
                    path.push((x, y));
                    continue;
                }
            }
            x = nx;
            y = ny;
        }
        path.push((x, y));
    }
    path
}

/// Load a map's footholds into physics::Foothold (id from node name, + prev/next).
fn load_footholds(map: &WzValue) -> Vec<physics::Foothold> {
    let mut out = Vec::new();
    if let Some(WzValue::Sub(layers)) = child(map, "foothold") {
        for (_, layer) in layers {
            if let WzValue::Sub(groups) = layer {
                for (_, group) in groups {
                    if let WzValue::Sub(segs) = group {
                        for (idname, seg) in segs {
                            out.push(physics::Foothold {
                                id: idname.parse::<u16>().unwrap_or(0),
                                x1: gi(seg, "x1").unwrap_or(0) as f64,
                                y1: gi(seg, "y1").unwrap_or(0) as f64,
                                x2: gi(seg, "x2").unwrap_or(0) as f64,
                                y2: gi(seg, "y2").unwrap_or(0) as f64,
                                prev: gi(seg, "prev").unwrap_or(0).max(0) as u16,
                                next: gi(seg, "next").unwrap_or(0).max(0) as u16,
                                layer: 0,
                            });
                        }
                    }
                }
            }
        }
    }
    out
}

fn fill_rect(buf: &mut [u8], dw: i32, dh: i32, x: i32, y: i32, w: i32, h: i32, col: [u8; 4]) {
    let a = col[3] as u32;
    for yy in y..y + h {
        for xx in x..x + w {
            if xx < 0 || yy < 0 || xx >= dw || yy >= dh {
                continue;
            }
            let i = ((yy * dw + xx) * 4) as usize;
            for c in 0..3 {
                buf[i + c] = ((col[c] as u32 * a + buf[i + c] as u32 * (255 - a)) / 255) as u8;
            }
            buf[i + 3] = 255;
        }
    }
}

/// Load a mob's animation frames from Mob.wz: e.g. mob "0100100", anim "move".
/// Returns (w, h, rgba, origin_x, origin_y) per frame.
fn load_mob_anim(path: &str, mob_id: &str, anim: &str) -> Vec<(u32, u32, Vec<u8>, i32, i32)> {
    let mut mwz = match WzFile::open(path) {
        Ok(w) => w,
        Err(_) => return Vec::new(),
    };
    let iv = mwz.detect_iv();
    let key = WzKey::new(iv, 0x20000);
    let imgname = format!("{mob_id}.img");
    let (_, off) = match mwz.find_image_path(&[imgname.as_str()], &key) {
        Some(v) => v,
        None => return Vec::new(),
    };
    let root = parse_image(&mut mwz.reader, off, &key);
    let data = mwz.reader.all();
    let mut frames = Vec::new();
    if let Some(node) = child(&root, anim) {
        let mut idx = 0;
        while let Some(fnode) = child(node, &idx.to_string()) {
            if let WzValue::Canvas(c) = fnode {
                if let Some((fw, fh, rgba)) = decode_canvas(data, c, &key) {
                    let (ox, oy) = origin(c);
                    frames.push((fw, fh, rgba, ox, oy));
                }
            }
            idx += 1;
            if idx > 30 {
                break;
            }
        }
    }
    frames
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
