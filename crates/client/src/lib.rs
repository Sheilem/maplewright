//! maple-engine portable client core: map + parallax backgrounds + a physics-driven
//! character, rendered by CPU into a plain `u32` framebuffer. This crate is platform-free
//! (no window, no filesystem) so the SAME code powers the native window (`main.rs`, minifb)
//! and the browser (a wasm shell blitting the framebuffer to a `<canvas>`).
//!
//! Assets come from `wzmap`: a foreground PNG (tiles+objects, transparent elsewhere), a
//! `.fh` footholds file, and a `bg/` folder (one PNG per background layer + a `bg.txt`
//! manifest of parallax parameters). The shells just feed these in as bytes/strings.

pub mod font;
pub mod ui;

use physics::*;
use std::collections::HashMap;
use std::io::BufReader;

// Logical viewport = how much world you see, so it's gameplay, not just presentation.
// Locked to v83's classic maximum (1024x768); scale the OUTPUT for bigger screens instead.
pub const VW: usize = 1024;
pub const VH: usize = 768;
const WOFF: f64 = VW as f64 / 2.0;
const HOFF: f64 = VH as f64 / 2.0;

/// One background layer: image plus placement and parallax parameters.
pub struct Bg {
    img: Vec<u8>, // RGBA8
    w: i32,
    h: i32,
    front: i32,
    typ: i32,
    flip: bool,
    a: i32, // layer opacity 0..255
    rx: i32,
    ry: i32,
    cx: i32, // tile spacing (0 -> image size)
    cy: i32,
    bgx: i32,
    bgy: i32,
    ox: i32, // sprite origin
    oy: i32,
}

/// Decode a PNG byte buffer to (width, height, RGBA8).
pub fn decode_png(bytes: &[u8]) -> (i32, i32, Vec<u8>) {
    let dec = png::Decoder::new(BufReader::new(bytes));
    let mut reader = dec.read_info().expect("png info");
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).expect("png frame");
    let n = (info.width * info.height) as usize;
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..n * 4].to_vec(),
        png::ColorType::Rgb => {
            let mut v = vec![0u8; n * 4];
            for i in 0..n {
                v[i * 4] = buf[i * 3];
                v[i * 4 + 1] = buf[i * 3 + 1];
                v[i * 4 + 2] = buf[i * 3 + 2];
                v[i * 4 + 3] = 255;
            }
            v
        }
        _ => buf,
    };
    (info.width as i32, info.height as i32, rgba)
}

/// Parse a `.fh` footholds file: header `offx offy w h`, then `id x1 y1 x2 y2 prev next`.
pub fn parse_fh(txt: &str) -> (i32, i32, Vec<Foothold>) {
    let mut lines = txt.lines();
    let hdr: Vec<i32> = lines
        .next()
        .unwrap_or("0 0 0 0")
        .split_whitespace()
        .map(|s| s.parse().unwrap_or(0))
        .collect();
    let mut fhs = Vec::new();
    for l in lines {
        let p: Vec<f64> = l.split_whitespace().filter_map(|s| s.parse().ok()).collect();
        if p.len() >= 7 {
            fhs.push(Foothold {
                id: p[0] as u16,
                x1: p[1],
                y1: p[2],
                x2: p[3],
                y2: p[4],
                prev: p[5] as u16,
                next: p[6] as u16,
                layer: 0,
            });
        }
    }
    (hdr[0], hdr[1], fhs)
}

/// Parse the `bg.txt` manifest, pulling each layer's already-decoded image from `imgs`
/// (keyed by the file name in column 0, e.g. `bg_3.png`).
pub fn parse_bgs(manifest: &str, imgs: &[(String, i32, i32, Vec<u8>)]) -> Vec<Bg> {
    let mut bgs = Vec::new();
    for l in manifest.lines().skip(1) {
        let t: Vec<&str> = l.split_whitespace().collect();
        if t.len() < 13 {
            continue;
        }
        let Some((_, w, h, img)) = imgs.iter().find(|(name, _, _, _)| name == t[0]) else {
            continue;
        };
        let p = |i: usize| t[i].parse::<i32>().unwrap_or(0);
        bgs.push(Bg {
            img: img.clone(),
            w: *w,
            h: *h,
            front: p(1),
            typ: p(2),
            flip: p(3) != 0,
            a: p(4),
            rx: p(5),
            ry: p(6),
            cx: p(7),
            cy: p(8),
            bgx: p(9),
            bgy: p(10),
            ox: p(11),
            oy: p(12),
        });
    }
    bgs
}

/// One animation frame of the character (a pre-composited paper-doll sprite from `wzchar`).
/// `footx/footy` is where the character's feet (its world position) sit inside the image.
pub struct Frame {
    img: Vec<u8>,
    w: i32,
    h: i32,
    delay: i32,
    footx: i32,
    footy: i32,
}

/// Parse `char.txt` (`stance frame delay file footx footy`) + the decoded frame images into
/// per-stance ordered frame lists.
pub fn parse_char(manifest: &str, imgs: &[(String, i32, i32, Vec<u8>)]) -> HashMap<String, Vec<Frame>> {
    let mut by: HashMap<String, Vec<(i32, Frame)>> = HashMap::new();
    for l in manifest.lines() {
        let t: Vec<&str> = l.split_whitespace().collect();
        if t.len() < 6 {
            continue;
        }
        let Some((_, w, h, img)) = imgs.iter().find(|(name, _, _, _)| name == t[3]) else {
            continue;
        };
        let g = |i: usize| t[i].parse::<i32>().unwrap_or(0);
        by.entry(t[0].to_string()).or_default().push((
            g(1),
            Frame { img: img.clone(), w: *w, h: *h, delay: g(2).max(1), footx: g(4), footy: g(5) },
        ));
    }
    let mut out = HashMap::new();
    for (st, mut v) in by {
        v.sort_by_key(|(n, _)| *n);
        out.insert(st, v.into_iter().map(|(_, f)| f).collect());
    }
    out
}

fn spawn(fhs: &[Foothold]) -> (f64, f64) {
    let mut best = 1e9f64;
    let mut sp = (0.0, 0.0);
    for f in fhs {
        if (f.x2 - f.x1).abs() > 40.0 {
            let lx = f.x1.min(f.x2);
            if lx < best {
                best = lx;
                sp = (lx + 40.0, f.y1.min(f.y2) - 2.0);
            }
        }
    }
    sp
}

/// Alpha-blend a source colour over framebuffer pixel `idx`. `a` is 0..=255, exact (rounded),
/// so a fully opaque source reproduces its colour with no darkening.
#[inline]
pub(crate) fn blend(fb: &mut [u32], idx: usize, sr: u8, sg: u8, sb: u8, a: u32) {
    let d = fb[idx];
    let dr = (d >> 16) & 0xff;
    let dg = (d >> 8) & 0xff;
    let db = d & 0xff;
    let ia = 255 - a;
    let r = (sr as u32 * a + dr * ia + 127) / 255;
    let g = (sg as u32 * a + dg * ia + 127) / 255;
    let b = (sb as u32 * a + db * ia + 127) / 255;
    fb[idx] = (r << 16) | (g << 8) | b;
}

#[inline]
pub(crate) fn put(fb: &mut [u32], idx: usize, sr: u8, sg: u8, sb: u8) {
    fb[idx] = ((sr as u32) << 16) | ((sg as u32) << 8) | sb as u32;
}

/// Draw one background layer camera-relative, with parallax and per-type tiling.
fn draw_bg(fb: &mut [u32], bg: &Bg, wcamx: f64, wcamy: f64) {
    let cx = if bg.cx > 0 { bg.cx } else { bg.w.max(1) };
    let cy = if bg.cy > 0 { bg.cy } else { bg.h.max(1) };
    let htile = matches!(bg.typ, 1 | 3 | 4 | 6 | 7);
    let vtile = matches!(bg.typ, 2 | 3 | 5 | 6 | 7);

    let mut sx = bg.rx as f64 * (WOFF + wcamx) / 100.0 + WOFF + (bg.bgx - bg.ox) as f64;
    let mut sy = bg.ry as f64 * (HOFF + wcamy) / 100.0 + HOFF + (bg.bgy - bg.oy) as f64;
    if htile {
        while sx > 0.0 {
            sx -= cx as f64;
        }
    }
    if vtile {
        while sy > 0.0 {
            sy -= cy as f64;
        }
    }

    let xs: Vec<i32> = if htile {
        let mut v = Vec::new();
        let mut x = sx;
        while (x as i32) < VW as i32 {
            v.push(x as i32);
            x += cx as f64;
        }
        v
    } else {
        vec![sx as i32]
    };
    let ys: Vec<i32> = if vtile {
        let mut v = Vec::new();
        let mut y = sy;
        while (y as i32) < VH as i32 {
            v.push(y as i32);
            y += cy as f64;
        }
        v
    } else {
        vec![sy as i32]
    };

    let la = bg.a.clamp(0, 255) as u32;
    for &by in &ys {
        for &bx in &xs {
            for row in 0..bg.h {
                let py = by + row;
                if py < 0 || py >= VH as i32 {
                    continue;
                }
                let base = (py as usize) * VW;
                for col in 0..bg.w {
                    let px = bx + col;
                    if px < 0 || px >= VW as i32 {
                        continue;
                    }
                    let scol = if bg.flip { bg.w - 1 - col } else { col };
                    let si = ((row * bg.w + scol) * 4) as usize;
                    let a = (bg.img[si + 3] as u32 * la + 127) / 255;
                    if a == 0 {
                        continue;
                    }
                    let idx = base + px as usize;
                    if a >= 255 {
                        put(fb, idx, bg.img[si], bg.img[si + 1], bg.img[si + 2]);
                    } else {
                        blend(fb, idx, bg.img[si], bg.img[si + 1], bg.img[si + 2], a);
                    }
                }
            }
        }
    }
}

/// Blit the foreground (tiles + objects) 1:1 with the camera, honouring transparency.
fn draw_fg(fb: &mut [u32], fg: &[u8], fw: i32, fh: i32, camx: i32, camy: i32) {
    for sy in 0..VH {
        let my = camy + sy as i32;
        if my < 0 || my >= fh {
            continue;
        }
        let drow = sy * VW;
        for sx in 0..VW {
            let mx = camx + sx as i32;
            if mx < 0 || mx >= fw {
                continue;
            }
            let i = ((my * fw + mx) * 4) as usize;
            let a = fg[i + 3] as u32;
            if a == 0 {
                continue;
            }
            let idx = drow + sx;
            if a >= 255 {
                put(fb, idx, fg[i], fg[i + 1], fg[i + 2]);
            } else {
                blend(fb, idx, fg[i], fg[i + 1], fg[i + 2], a);
            }
        }
    }
}

fn cam(cix: i32, ciy: i32, mw: i32, mh: i32) -> (i32, i32) {
    let camx = (cix - VW as i32 / 2).clamp(0, (mw - VW as i32).max(0));
    let camy = (ciy - VH as i32 / 2).clamp(0, (mh - VH as i32).max(0));
    (camx, camy)
}

/// Draw a character frame so its foot point lands at (feet_sx, feet_sy); mirror when facing right.
fn draw_sprite(fb: &mut [u32], fr: &Frame, feet_sx: i32, feet_sy: i32, flip: bool) {
    let footx = if flip { fr.w - fr.footx } else { fr.footx };
    let tlx = feet_sx - footx;
    let tly = feet_sy - fr.footy;
    for y in 0..fr.h {
        let py = tly + y;
        if py < 0 || py >= VH as i32 {
            continue;
        }
        let drow = (py as usize) * VW;
        for x in 0..fr.w {
            let px = tlx + x;
            if px < 0 || px >= VW as i32 {
                continue;
            }
            let sx = if flip { fr.w - 1 - x } else { x };
            let si = ((y * fr.w + sx) * 4) as usize;
            let a = fr.img[si + 3] as u32;
            if a == 0 {
                continue;
            }
            let idx = drow + px as usize;
            if a >= 255 {
                put(fb, idx, fr.img[si], fr.img[si + 1], fr.img[si + 2]);
            } else {
                blend(fb, idx, fr.img[si], fr.img[si + 1], fr.img[si + 2], a);
            }
        }
    }
}

/// The whole playable world + character, updated by real elapsed time and rendered to `fb`.
/// Both shells drive this identically: feed `update(dt, dir, jump, down)` then read `fb`.
pub struct Game {
    fg: Vec<u8>,
    fw: i32,
    fh: i32,
    bgs: Vec<Bg>,
    tree: FootholdTree,
    offx: i32,
    offy: i32,
    stats: Stats,
    b: Body,
    sp: (f64, f64),
    wall_l: f64,
    wall_r: f64,
    floor_y: f64,
    camfx: f64,
    camfy: f64,
    acc: f64,
    jump_latch: bool,
    sub: f64,
    chr: HashMap<String, Vec<Frame>>,
    stance: String,
    frame: usize,
    frame_ms: f64,
    facing: f64, // -1 = left (sprites' native orientation), +1 = right (mirrored)
    /// Live monsters, keyed by the server's object id inside each entry.
    mobs: Vec<Mob>,
    /// Sprite sets by monster type, shared across every instance of that type.
    mob_art: HashMap<i32, HashMap<String, Vec<Frame>>>,
    /// Items lying on the map.
    drops: Vec<DropItem>,
    /// Other characters in the map, and their sprite sets.
    peers: Vec<Peer>,
    peer_art: HashMap<i32, HashMap<String, Vec<Frame>>>,
    pub fb: Vec<u32>,
}

impl Game {
    /// Build from raw asset bytes. `bg_imgs` = (fileName, w, h, rgba) per background layer.
    pub fn new(
        fg_png: &[u8],
        fh_txt: &str,
        bg_manifest: &str,
        bg_imgs: &[(String, i32, i32, Vec<u8>)],
        chr_manifest: &str,
        chr_imgs: &[(String, i32, i32, Vec<u8>)],
    ) -> Game {
        let (fw, fh, fg) = decode_png(fg_png);
        let (offx, offy, fhs) = parse_fh(fh_txt);
        let bgs = parse_bgs(bg_manifest, bg_imgs);
        let chr = parse_char(chr_manifest, chr_imgs);
        let tree = FootholdTree::new(&fhs);
        let sp = spawn(&fhs);
        let b = Body { x: sp.0, y: sp.1, grounded: true, ..Default::default() };
        let wall_l = fhs.iter().map(|f| f.x1.min(f.x2)).fold(f64::INFINITY, f64::min) + 6.0;
        let wall_r = fhs.iter().map(|f| f.x1.max(f.x2)).fold(f64::NEG_INFINITY, f64::max) - 6.0;
        let floor_y = fhs.iter().map(|f| f.y1.max(f.y2)).fold(f64::NEG_INFINITY, f64::max);
        let (icx, icy) = cam(b.x as i32 + offx, b.y as i32 + offy, fw, fh);
        Game {
            fg,
            fw,
            fh,
            bgs,
            tree,
            offx,
            offy,
            stats: Stats { speed_pct: 103.0, jump_pct: 100.0 },
            b,
            sp,
            wall_l,
            wall_r,
            floor_y,
            camfx: icx as f64,
            camfy: icy as f64,
            acc: 0.0,
            jump_latch: false,
            sub: 1.0 / 120.0,
            chr,
            stance: "stand1".to_string(),
            frame: 0,
            frame_ms: 0.0,
            facing: -1.0,
            mobs: Vec::new(),
            mob_art: HashMap::new(),
            drops: Vec::new(),
            peers: Vec::new(),
            peer_art: HashMap::new(),
            fb: vec![0u32; VW * VH],
        }
    }

    /// Advance by real elapsed time `dt` (seconds) in fixed sub-steps, then ease the camera.
    /// `jump` is an edge (true only on the frame the key was pressed); it's latched internally.
    pub fn update(&mut self, dt: f64, dir: f64, jump: bool, down: bool) {
        self.step_mobs(dt);
        self.step_peers(dt);
        if jump {
            self.jump_latch = true;
        }
        self.acc += dt.min(0.1);
        while self.acc >= self.sub {
            let j = self.jump_latch;
            self.jump_latch = false;
            step(&mut self.b, &self.tree, &self.stats, &Input { dir, jump: j, down }, self.sub);
            self.b.x = self.b.x.clamp(self.wall_l, self.wall_r);
            if self.b.y > self.floor_y + 250.0 {
                self.b = Body { x: self.sp.0, y: self.sp.1, grounded: true, ..Default::default() };
                let (rx, ry) = cam(self.b.x as i32 + self.offx, self.b.y as i32 + self.offy, self.fw, self.fh);
                self.camfx = rx as f64;
                self.camfy = ry as f64;
            }
            self.acc -= self.sub;
        }
        let cix = (self.b.x + self.offx as f64).round() as i32;
        let ciy = (self.b.y + self.offy as f64).round() as i32;
        let (tcx, tcy) = cam(cix, ciy, self.fw, self.fh);
        // Horizontal follows tightly; vertical is much softer so a jump only nudges the camera
        // (it still eases to a new level when you actually change platforms).
        self.camfx += (tcx as f64 - self.camfx) * (10.8 * dt).min(1.0);
        self.camfy += (tcy as f64 - self.camfy) * (2.5 * dt).min(1.0);

        // ---- character animation ----
        let moving = self.b.vx.abs() > 8.0;
        // Ducking = Down held, on the ground, no direction (HeavenClient PlayerProneState).
        let mut want = if !self.b.grounded {
            "jump"
        } else if moving {
            "walk1"
        } else if down && dir == 0.0 {
            "prone"
        } else {
            "stand1"
        };
        if !self.chr.contains_key(want) {
            want = "stand1"; // fall back if that stance wasn't extracted
        }
        if want != self.stance {
            self.stance = want.to_string();
            self.frame = 0;
            self.frame_ms = 0.0;
        }
        if self.b.vx > 1.0 {
            self.facing = 1.0;
        } else if self.b.vx < -1.0 {
            self.facing = -1.0;
        }
        if let Some(frames) = self.chr.get(&self.stance) {
            if frames.len() > 1 {
                self.frame_ms += dt * 1000.0;
                let d = frames[self.frame.min(frames.len() - 1)].delay as f64;
                if self.frame_ms >= d {
                    self.frame_ms -= d;
                    self.frame = (self.frame + 1) % frames.len();
                }
            } else {
                self.frame = 0;
            }
        }
    }

    /// Composite the current frame into `self.fb` (backgrounds, foreground, character).
    pub fn render(&mut self) {
        self.fb.iter_mut().for_each(|p| *p = 0x000000);
        let camx = self.camfx.round() as i32;
        let camy = self.camfy.round() as i32;
        let (wcamx, wcamy) = ((camx - self.offx) as f64, (camy - self.offy) as f64);
        for bg in self.bgs.iter().filter(|b| b.front == 0) {
            draw_bg(&mut self.fb, bg, wcamx, wcamy);
        }
        draw_fg(&mut self.fb, &self.fg, self.fw, self.fh, camx, camy);
        self.draw_mobs(camx, camy);
        self.draw_peers(camx, camy);
        // character sprite: feet at the physics position, mirrored when facing right.
        let cix = (self.b.x + self.offx as f64).round() as i32;
        let ciy = (self.b.y + self.offy as f64).round() as i32;
        if let Some(frames) = self.chr.get(&self.stance) {
            if let Some(fr) = frames.get(self.frame.min(frames.len().saturating_sub(1))) {
                draw_sprite(&mut self.fb, fr, cix - camx, ciy - camy, self.facing > 0.0);
            }
        }
        for bg in self.bgs.iter().filter(|b| b.front == 1) {
            draw_bg(&mut self.fb, bg, wcamx, wcamy);
        }
    }

    pub fn framebuffer(&self) -> &[u32] {
        &self.fb
    }
}

// ---------------------------------------------------------------------------
// Monsters
// ---------------------------------------------------------------------------

/// One live monster on the map, as the server described it.
///
/// Positions arrive in MAP coordinates (the same space footholds use), which is why they are
/// offset by the map origin at draw time exactly like the player is.
/// A monster move to report to the server.
pub struct MobMove {
    pub oid: i32,
    pub move_id: u16,
    pub from: (i16, i16),
    pub to: (i16, i16),
    pub vx: i16,
    pub fh: i16,
    pub stance: u8,
}

pub struct Mob {
    pub oid: i32,
    pub mob_id: i32,
    /// Foothold it stands on, which bounds its patrol.
    pub fh: i16,
    pub x: f64,
    pub y: f64,
    pub stance: String,
    /// Face left by default, which is the sprites' native orientation.
    pub facing: f64,
    /// Remaining health as a percentage, as last reported by the server.
    pub hp_pct: u8,
    /// True when the server handed this monster's movement to us.
    pub controlled: bool,
    /// Where it is walking, and how long until it changes its mind.
    dir: f64,
    think_ms: f64,
    /// Incremented per move we report, echoed back by the server.
    move_id: u16,
    /// Position last reported, so an unchanged monster is not re-sent.
    sent: (i16, i16),
    /// Time since the last report, so a busy map does not flood the server.
    report_ms: f64,
    frame: usize,
    frame_ms: f64,
}

impl Mob {
    pub fn new(oid: i32, mob_id: i32, x: f64, y: f64, fh: i16) -> Mob {
        Mob {
            oid,
            mob_id,
            fh,
            x,
            y,
            stance: "stand".into(),
            facing: -1.0,
            hp_pct: 100,
            controlled: false,
            dir: -1.0,
            think_ms: 0.0,
            move_id: 0,
            sent: (i16::MAX, i16::MAX),
            report_ms: 0.0,
            frame: 0,
            frame_ms: 0.0,
        }
    }
}

impl Game {
    /// Register the sprite set for a monster type. Frames are shared by every instance of it.
    pub fn add_mob_sprites(&mut self, mob_id: i32, frames: HashMap<String, Vec<Frame>>) {
        self.mob_art.insert(mob_id, frames);
    }

    pub fn has_mob_sprites(&self, mob_id: i32) -> bool {
        self.mob_art.contains_key(&mob_id)
    }

    /// Add or move a monster. The server re-sends spawns, so this is an upsert rather than
    /// a push - otherwise the same snail accumulates as dozens of overlapping copies.
    /// Mark a monster as ours to move. v83 runs monster AI on a nearby client, not the server.
    pub fn set_mob_controlled(&mut self, oid: i32, controlled: bool) {
        if let Some(m) = self.mobs.iter_mut().find(|m| m.oid == oid) {
            m.controlled = controlled;
        }
    }

    pub fn upsert_mob(&mut self, oid: i32, mob_id: i32, x: f64, y: f64, fh: i16) {
        match self.mobs.iter_mut().find(|m| m.oid == oid) {
            Some(m) => {
                // Once we control a monster its position is ours to decide; the server
                // re-sends spawns constantly and they would otherwise yank it back.
                if !m.controlled {
                    if m.x != x {
                        m.facing = if x > m.x { 1.0 } else { -1.0 };
                        m.stance = "move".into();
                    }
                    m.x = x;
                    m.y = y;
                }
            }
            None => self.mobs.push(Mob::new(oid, mob_id, x, y, fh)),
        }
    }

    pub fn remove_mob(&mut self, oid: i32) {
        self.mobs.retain(|m| m.oid != oid);
    }

    pub fn mob_count(&self) -> usize {
        self.mobs.len()
    }

    /// Mob ids currently on the map whose art has not been loaded yet.
    pub fn missing_mob_art(&self) -> Vec<i32> {
        let mut want: Vec<i32> = self
            .mobs
            .iter()
            .map(|m| m.mob_id)
            .filter(|id| !self.mob_art.contains_key(id))
            .collect();
        want.sort_unstable();
        want.dedup();
        want
    }

    /// Walk the monsters we control along their foothold, and collect the moves to report.
    ///
    /// Deliberately simple: pace back and forth, turn at the foothold's edge, and reconsider
    /// every couple of seconds. The server accepts the position we claim, so this is where a
    /// real aggro model would eventually live.
    pub fn step_mob_ai(&mut self, dt: f64) -> Vec<MobMove> {
        const MOB_SPEED: f64 = 40.0;
        let mut out = Vec::new();
        for m in &mut self.mobs {
            if !m.controlled {
                continue;
            }
            m.think_ms += dt * 1000.0;
            if m.think_ms > 2200.0 {
                m.think_ms = 0.0;
                m.dir = -m.dir;
            }
            let from = (m.x.round() as i16, m.y.round() as i16);
            let nx = m.x + m.dir * MOB_SPEED * dt;
            // Stay on the foothold it was spawned on; turn round at either end.
            match self.tree.get(m.fh as u16) {
                Some(fh) if nx > fh.l() && nx < fh.r() => m.x = nx,
                Some(_) => m.dir = -m.dir,
                None => m.x = nx,
            }
            m.facing = m.dir;
            m.stance = "move".into();
            // One report per monster every 250ms. The server relays each of these to everyone
            // in the map, so a per-frame stream would be a hundred times the traffic for no
            // extra fidelity - the client is animating the walk locally either way.
            m.report_ms += dt * 1000.0;
            let to = (m.x.round() as i16, m.y.round() as i16);
            if m.report_ms >= 250.0 && to != m.sent && to != from {
                m.report_ms = 0.0;
                m.sent = to;
                m.move_id = m.move_id.wrapping_add(1);
                out.push(MobMove {
                    oid: m.oid,
                    move_id: m.move_id,
                    from,
                    to,
                    vx: (m.dir * MOB_SPEED) as i16,
                    fh: m.fh,
                    // Monster stances are the walk state, mirrored by the low bit.
                    stance: 2 | u8::from(m.dir > 0.0),
                });
            }
        }
        out
    }

    /// Advance every monster's animation.
    fn step_mobs(&mut self, dt: f64) {
        for m in &mut self.mobs {
            let Some(set) = self.mob_art.get(&m.mob_id) else { continue };
            let frames = match set.get(&m.stance) {
                Some(f) if !f.is_empty() => f,
                // Fall back to standing rather than freezing on a stance we did not load.
                _ => match set.get("stand") {
                    Some(f) if !f.is_empty() => f,
                    _ => continue,
                },
            };
            m.frame_ms += dt * 1000.0;
            let cur = frames[m.frame.min(frames.len() - 1)].delay as f64;
            if m.frame_ms >= cur {
                m.frame_ms -= cur;
                m.frame = (m.frame + 1) % frames.len();
            }
        }
    }

    fn draw_mobs(&mut self, camx: i32, camy: i32) {
        for m in &self.mobs {
            let Some(set) = self.mob_art.get(&m.mob_id) else { continue };
            let frames = match set.get(&m.stance).filter(|f| !f.is_empty()) {
                Some(f) => f,
                None => match set.get("stand").filter(|f| !f.is_empty()) {
                    Some(f) => f,
                    None => continue,
                },
            };
            let fr = &frames[m.frame.min(frames.len() - 1)];
            let ix = (m.x + self.offx as f64).round() as i32;
            let iy = (m.y + self.offy as f64).round() as i32;
            draw_sprite(&mut self.fb, fr, ix - camx, iy - camy, m.facing > 0.0);
        }
    }
}

// ---------------------------------------------------------------------------
// Reporting our position to the server
// ---------------------------------------------------------------------------

/// v83 movement states, as HeavenClient's `Char::State` enumerates them. The byte on the wire
/// is the state with bit 0 set when the character faces left.
mod state {
    pub const WALK: u8 = 2;
    pub const STAND: u8 = 4;
    pub const FALL: u8 = 6;
    pub const PRONE: u8 = 10;
}

/// Everything MOVE_PLAYER needs, in the map coordinates the server speaks.
#[derive(PartialEq, Clone, Copy, Debug)]
pub struct NetPos {
    pub x: i16,
    pub y: i16,
    pub vx: i16,
    pub vy: i16,
    pub fh: i16,
    pub stance: u8,
}

impl Game {
    /// The player's current position and stance, ready to send.
    pub fn net_pos(&self) -> NetPos {
        let base = match self.stance.as_str() {
            "walk1" => state::WALK,
            "jump" => state::FALL,
            "prone" => state::PRONE,
            _ => state::STAND,
        };
        NetPos {
            x: self.b.x.round() as i16,
            y: self.b.y.round() as i16,
            vx: self.b.vx.round() as i16,
            vy: self.b.vy.round() as i16,
            fh: self.b.fhid as i16,
            // Sprites are drawn facing left natively, so `facing > 0` means mirrored to the right.
            stance: base | u8::from(self.facing <= 0.0),
        }
    }
}

// ---------------------------------------------------------------------------
// Drops and targeting
// ---------------------------------------------------------------------------

/// An item lying on the map.
pub struct DropItem {
    pub oid: i32,
    pub item_id: i32,
    pub meso: bool,
    pub x: f64,
    pub y: f64,
}

impl Game {
    pub fn add_drop(&mut self, oid: i32, item_id: i32, meso: bool, x: f64, y: f64) {
        if self.drops.iter().any(|d| d.oid == oid) {
            return;
        }
        self.drops.push(DropItem { oid, item_id, meso, x, y });
    }

    pub fn remove_drop(&mut self, oid: i32) {
        self.drops.retain(|d| d.oid != oid);
    }

    pub fn drop_count(&self) -> usize {
        self.drops.len()
    }

    /// Drops close enough to pick up, nearest first.
    pub fn drops_in_reach(&self, range: f64) -> Vec<(i32, i16, i16)> {
        let mut near: Vec<(f64, i32, i16, i16)> = self
            .drops
            .iter()
            .map(|d| ((d.x - self.b.x).hypot(d.y - self.b.y), d.oid, d.x as i16, d.y as i16))
            .filter(|(dist, _, _, _)| *dist <= range)
            .collect();
        near.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        near.into_iter().map(|(_, o, x, y)| (o, x, y)).collect()
    }

    /// Monsters within melee reach, in the direction the character faces.
    pub fn mobs_in_reach(&self, range: f64) -> Vec<(i32, i16, i16)> {
        self.mobs
            .iter()
            .filter(|m| {
                let dx = m.x - self.b.x;
                (dy_ok(m.y - self.b.y)) && dx.abs() <= range && (dx * self.facing >= -12.0)
            })
            .map(|m| (m.oid, m.x as i16, m.y as i16))
            .collect()
    }

    /// Remaining health of a monster, as the server last reported it (0..=100).
    pub fn set_mob_hp(&mut self, oid: i32, pct: u8) {
        if let Some(m) = self.mobs.iter_mut().find(|m| m.oid == oid) {
            m.hp_pct = pct;
        }
    }
}

/// Melee only reaches monsters at roughly the character's own height.
fn dy_ok(dy: f64) -> bool {
    dy.abs() <= 80.0
}

// ---------------------------------------------------------------------------
// Other players
// ---------------------------------------------------------------------------

/// Another character in the map. Their sprite set is per-character rather than per-type,
/// because every look is different.
pub struct Peer {
    pub char_id: i32,
    pub name: String,
    pub x: f64,
    pub y: f64,
    pub facing: f64,
    pub stance: String,
    frame: usize,
    frame_ms: f64,
}

impl Game {
    pub fn upsert_player(&mut self, char_id: i32, name: &str, x: f64, y: f64) {
        match self.peers.iter_mut().find(|p| p.char_id == char_id) {
            Some(p) => {
                if p.x != x {
                    p.facing = if x > p.x { 1.0 } else { -1.0 };
                    p.stance = "walk1".into();
                } else {
                    p.stance = "stand1".into();
                }
                p.x = x;
                p.y = y;
                p.name = name.to_string();
            }
            None => self.peers.push(Peer {
                char_id,
                name: name.to_string(),
                x,
                y,
                facing: -1.0,
                stance: "stand1".into(),
                frame: 0,
                frame_ms: 0.0,
            }),
        }
    }

    pub fn has_player(&self, char_id: i32) -> bool {
        self.peers.iter().any(|p| p.char_id == char_id)
    }

    /// Update just the position of a character already on screen.
    pub fn move_player(&mut self, char_id: i32, x: f64, y: f64) {
        if let Some(p) = self.peers.iter_mut().find(|p| p.char_id == char_id) {
            if (p.x - x).abs() > 0.5 {
                p.facing = if x > p.x { 1.0 } else { -1.0 };
                p.stance = "walk1".into();
            } else {
                p.stance = "stand1".into();
            }
            p.x = x;
            p.y = y;
        }
    }

    pub fn remove_player(&mut self, char_id: i32) {
        self.peers.retain(|p| p.char_id != char_id);
        self.peer_art.remove(&char_id);
    }

    pub fn add_player_sprites(&mut self, char_id: i32, frames: HashMap<String, Vec<Frame>>) {
        self.peer_art.insert(char_id, frames);
    }

    pub fn peer_count(&self) -> usize {
        self.peers.len()
    }

    /// Characters on screen whose art has not arrived yet.
    pub fn missing_peer_art(&self) -> Vec<i32> {
        self.peers
            .iter()
            .map(|p| p.char_id)
            .filter(|id| !self.peer_art.contains_key(id))
            .collect()
    }

    fn step_peers(&mut self, dt: f64) {
        for p in &mut self.peers {
            let Some(set) = self.peer_art.get(&p.char_id) else { continue };
            let Some(frames) = set.get(&p.stance).filter(|f| !f.is_empty()) else { continue };
            p.frame_ms += dt * 1000.0;
            let cur = frames[p.frame.min(frames.len() - 1)].delay as f64;
            if p.frame_ms >= cur {
                p.frame_ms -= cur;
                p.frame = (p.frame + 1) % frames.len();
            }
        }
    }

    fn draw_peers(&mut self, camx: i32, camy: i32) {
        for p in &self.peers {
            let Some(set) = self.peer_art.get(&p.char_id) else { continue };
            let frames = match set.get(&p.stance).filter(|f| !f.is_empty()) {
                Some(f) => f,
                None => match set.get("stand1").filter(|f| !f.is_empty()) {
                    Some(f) => f,
                    None => continue,
                },
            };
            let fr = &frames[p.frame.min(frames.len() - 1)];
            let ix = (p.x + self.offx as f64).round() as i32;
            let iy = (p.y + self.offy as f64).round() as i32;
            draw_sprite(&mut self.fb, fr, ix - camx, iy - camy, p.facing > 0.0);
        }
    }
}
