//! v83 paper-doll compositor: turn a character's *look* (skin, face, hair, equipped item ids)
//! into finished RGBA frames.
//!
//! The v83 data model is uniform once you see it, and this module leans on that rather than on
//! any hardcoded table of body parts:
//!
//!   * Every drawable layer is a Canvas that carries its own `z` string - the name of its
//!     z-layer - and a `map` of named anchor points (`navel`, `hand`, `brow`, `neck`).
//!   * `Base.wz/zmap.img` is an ordered list of every z-layer name, FRONT-most first. That list
//!     is the ground truth for draw order, so nothing here guesses at layering.
//!   * Anchor points are ORIGIN-relative, so a layer's top-left is
//!     `charAnchor - layerAnchor - layerOrigin`.
//!
//! The character reference point (the spot that sits on the ground) is (0, 0) in character
//! space; `Frame::footx/footy` say where that lands inside the rendered image.

use crate::img::{decode_canvas, parse_image, Canvas, WzValue};
use crate::{crypto::WzKey, WzFile};
use std::collections::HashMap;

// ---------------------------------------------------------------------------
// Small WZ navigation helpers
// ---------------------------------------------------------------------------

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

/// Resolve a node, following UOL links (e.g. `"../../default/default"`) relative to the linking
/// node's PARENT. Many stances and most caps reuse another node this way, and links can chain,
/// so follow up to a small fixed number of hops rather than exactly one.
fn resolve<'a>(root: &'a WzValue, path: &[&str]) -> Option<&'a WzValue> {
    let mut cur: Vec<String> = path.iter().map(|s| s.to_string()).collect();
    for _ in 0..8 {
        let refs: Vec<&str> = cur.iter().map(|s| s.as_str()).collect();
        match nav(root, &refs)? {
            WzValue::Uol(u) => {
                cur.pop(); // links are relative to the linking node's parent
                for seg in u.split('/') {
                    if seg == ".." {
                        cur.pop();
                    } else {
                        cur.push(seg.to_string());
                    }
                }
            }
            _ => {
                // Borrow again now that the path is final; the loop above only walked names.
                let refs: Vec<&str> = cur.iter().map(|s| s.as_str()).collect();
                return nav(root, &refs);
            }
        }
    }
    None
}

fn canvas_at<'a>(root: &'a WzValue, path: &[&str]) -> Option<&'a Canvas> {
    match resolve(root, path)? {
        WzValue::Canvas(c) => Some(c),
        _ => None,
    }
}

fn int_of(v: &WzValue) -> Option<i32> {
    match v {
        WzValue::Int(i) => Some(*i),
        WzValue::Short(s) => Some(*s as i32),
        WzValue::Long(l) => Some(*l as i32),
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

/// The canvas's `map` table of named anchor points.
fn anchors(c: &Canvas) -> Vec<(String, (i32, i32))> {
    for (n, v) in &c.subs {
        if n == "map" {
            if let WzValue::Sub(m) = v {
                return m
                    .iter()
                    .filter_map(|(pn, pv)| match pv {
                        WzValue::Vector(x, y) => Some((pn.clone(), (*x, *y))),
                        _ => None,
                    })
                    .collect();
            }
        }
    }
    Vec::new()
}

fn anchor(c: &Canvas, name: &str) -> Option<(i32, i32)> {
    anchors(c).into_iter().find(|(n, _)| n == name).map(|(_, p)| p)
}

/// The canvas's `z` property - its z-layer name. Falls back to the node name, which is already
/// correct for body/arm/head/face and the hair layers.
fn zname(c: &Canvas, node: &str) -> String {
    for (n, v) in &c.subs {
        if n == "z" {
            match v {
                WzValue::Str(s) => return s.clone(),
                // A few layers store z as a bare number; those sort behind everything named.
                other => {
                    if let Some(i) = int_of(other) {
                        return format!("#{i}");
                    }
                }
            }
        }
    }
    node.to_string()
}

// ---------------------------------------------------------------------------
// Look
// ---------------------------------------------------------------------------

/// What to draw. Mirrors `net::proto::Look` but stays independent of the net crate.
#[derive(Debug, Clone, Default)]
pub struct Look {
    pub skin: i32,
    pub face: i32,
    pub hair: i32,
    /// Equipped item ids, in any order.
    pub equips: Vec<i32>,
}

impl Look {
    /// The look a fresh v83 beginner has, useful as a fallback and for tests.
    pub fn beginner() -> Look {
        Look { skin: 0, face: 20000, hair: 30030, equips: vec![1040036, 1060026, 1072001] }
    }
    fn weapon(&self) -> Option<i32> {
        self.equips.iter().copied().find(|id| (1300000..1800000).contains(id))
    }
    /// Two-handed weapons put the body in `stand2`/`walk2`; everything else uses `stand1`.
    /// (v83 weapon type = id / 10000: 140..=149 are the two-handed families.)
    pub fn stand(&self) -> &'static str {
        match self.weapon().map(|w| w / 10000) {
            Some(t) if (140..=149).contains(&t) => "stand2",
            _ => "stand1",
        }
    }
    pub fn walk(&self) -> &'static str {
        match self.weapon().map(|w| w / 10000) {
            Some(t) if (140..=149).contains(&t) => "walk2",
            _ => "walk1",
        }
    }
}

/// Character.wz directory for an equip item id, or `None` if it is not a drawable equip.
fn category(id: i32) -> Option<&'static str> {
    match id / 10000 {
        100 => Some("Cap"),
        101 | 102 | 103 | 112 | 113 | 114 => Some("Accessory"),
        104 => Some("Coat"),
        105 => Some("Longcoat"),
        106 => Some("Pants"),
        107 => Some("Shoes"),
        108 => Some("Glove"),
        109 => Some("Shield"),
        110 => Some("Cape"),
        111 => Some("Ring"),
        t if (130..=170).contains(&t) => Some("Weapon"),
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Renderer
// ---------------------------------------------------------------------------

/// One composited animation frame.
pub struct Frame {
    pub w: i32,
    pub h: i32,
    pub rgba: Vec<u8>,
    /// Where the character reference point (0, 0) sits inside the image.
    pub footx: i32,
    pub footy: i32,
    /// Frame duration in milliseconds.
    pub delay: i32,
}

/// A layer staged for compositing.
struct Layer {
    rgba: Vec<u8>,
    w: i32,
    h: i32,
    tlx: i32,
    tly: i32,
    z: usize,
}

pub struct Doll {
    wz: WzFile,
    key: WzKey,
    /// z-layer name -> draw priority. Lower index = closer to the viewer, so layers are drawn
    /// in DESCENDING index order.
    zmap: HashMap<String, usize>,
    /// Parsed images, keyed by their WZ path, so repeated renders stay cheap.
    cache: HashMap<String, Option<WzValue>>,
}

impl Doll {
    /// Open Character.wz and load the z-order table from Base.wz (which sits beside it).
    pub fn open(character_wz: &str, base_wz: &str) -> Result<Doll, String> {
        let mut wz = WzFile::open(character_wz).map_err(|e| format!("open {character_wz}: {e}"))?;
        let iv = wz.detect_iv();
        let key = WzKey::new(iv, 0x40000);

        let mut zmap = HashMap::new();
        let mut base = WzFile::open(base_wz).map_err(|e| format!("open {base_wz}: {e}"))?;
        let bkey = WzKey::new(base.detect_iv(), 0x40000);
        let (_, off) = base
            .find_image_path(&["zmap.img"], &bkey)
            .ok_or_else(|| "zmap.img not found in Base.wz".to_string())?;
        if let WzValue::Sub(list) = parse_image(&mut base.reader, off, &bkey) {
            for (i, (name, _)) in list.iter().enumerate() {
                zmap.insert(name.clone(), i);
            }
        }
        if zmap.is_empty() {
            return Err("zmap.img was empty - cannot order character layers".into());
        }
        Ok(Doll { wz, key, zmap, cache: HashMap::new() })
    }

    pub fn zmap_len(&self) -> usize {
        self.zmap.len()
    }

    /// Parse (and cache) a Character.wz image by path, e.g. `["Coat", "01041006.img"]`.
    fn image(&mut self, segs: &[&str]) -> Option<&WzValue> {
        let path = segs.join("/");
        if !self.cache.contains_key(&path) {
            let parsed = self
                .wz
                .find_image_path(segs, &self.key)
                .map(|(_, off)| parse_image(&mut self.wz.reader, off, &self.key));
            self.cache.insert(path.clone(), parsed);
        }
        self.cache.get(&path).and_then(|v| v.as_ref())
    }

    fn img_for_item(&mut self, id: i32) -> Option<&WzValue> {
        let dir = category(id)?;
        let file = format!("{:08}.img", id);
        self.image(&[dir, &file])
    }

    /// Composite one frame. Returns `None` if the stance/frame does not exist.
    ///
    /// Every WZ image is parsed up front so that the pixel-decoding pass below can hold the
    /// archive's backing buffer without fighting the parse cache for the borrow.
    pub fn render(&mut self, look: &Look, stance: &str, frame: i32) -> Option<Frame> {
        let fkey = frame.to_string();
        let body_file = format!("000020{:02}.img", look.skin);
        let head_file = format!("000120{:02}.img", look.skin);

        let body_img = self.image(&[&body_file])?.clone();
        let head_img = self.image(&[&head_file])?.clone();
        let face_img = match look.face {
            0 => None,
            f => self.image(&["Face", &format!("{f:08}.img")]).cloned(),
        };
        let hair_img = match look.hair {
            0 => None,
            h => self.image(&["Hair", &format!("{h:08}.img")]).cloned(),
        };
        let equip_imgs: Vec<WzValue> =
            look.equips.iter().filter_map(|id| self.img_for_item(*id).cloned()).collect();

        // ---- body: the anchor source for everything else ----
        let body_c = canvas_at(&body_img, &[stance, &fkey, "body"])?.clone();
        let bnavel = anchor(&body_c, "navel").unwrap_or((0, 0));
        let bneck = anchor(&body_c, "neck").unwrap_or((0, 0));
        let delay = nav(&body_img, &[stance, &fkey])
            .and_then(|n| child(n, "delay"))
            .and_then(int_of)
            .unwrap_or(120)
            .max(1);

        // ---- head: gives the brow anchor that face, hair and caps hang off ----
        let head_c = canvas_at(&head_img, &["front", "head"]).cloned();
        let (hneck, hbrow) = match &head_c {
            Some(h) => (anchor(h, "neck").unwrap_or((0, 0)), anchor(h, "brow").unwrap_or((0, 0))),
            None => ((0, 0), (0, 0)),
        };
        let brow = (bneck.0 - hneck.0 + hbrow.0, bneck.1 - hneck.1 + hbrow.1);

        // ---- hand: from the arm, which is itself navel-aligned ----
        let arm_c = canvas_at(&body_img, &[stance, &fkey, "arm"]).cloned();
        let hand = arm_c
            .as_ref()
            .and_then(|a| anchor(a, "hand"))
            .map(|(hx, hy)| {
                let an = arm_c.as_ref().and_then(|a| anchor(a, "navel")).unwrap_or((0, 0));
                (bnavel.0 - an.0 + hx, bnavel.1 - an.1 + hy)
            })
            .unwrap_or(bnavel);

        let char_anchors = CharAnchors { navel: bnavel, neck: bneck, brow, hand };
        let data: &[u8] = self.wz.reader.all();
        let mut layers: Vec<Layer> = Vec::new();

        let z = &self.zmap;
        let key = &self.key;
        // Body and arm come straight from the body image, so collect that node wholesale -
        // it also picks up any extra skin layers a stance happens to define.
        collect(&body_img, &[stance, &fkey], data, key, z, &char_anchors, &mut layers);
        // Head is a single canvas outside the stance tree.
        if let Some(h) = &head_c {
            push_layer(h, "head", data, key, z, &char_anchors, &mut layers);
        }

        // ---- face ----
        if let Some(fimg) = &face_img {
            if let Some(c) = canvas_at(fimg, &["default", "face"]) {
                push_layer(c, "face", data, key, z, &char_anchors, &mut layers);
            }
        }

        // ---- hair: per-stance node if present, else the default set ----
        if let Some(himg) = &hair_img {
            if resolve(himg, &[stance, &fkey]).is_some() {
                collect(himg, &[stance, &fkey], data, key, z, &char_anchors, &mut layers);
            } else {
                collect(himg, &["default"], data, key, z, &char_anchors, &mut layers);
            }
            // backDefault holds the layers that sit behind the body.
            collect(himg, &["backDefault"], data, key, z, &char_anchors, &mut layers);
        }

        // ---- equips ----
        // Weapons and a few other equips only define the stance family they support, so fall
        // back to the sibling stance rather than dropping the layer entirely.
        let alt = alt_stance(stance);
        for eimg in &equip_imgs {
            if resolve(eimg, &[stance, &fkey]).is_some() {
                collect(eimg, &[stance, &fkey], data, key, z, &char_anchors, &mut layers);
            } else {
                collect(eimg, &[alt, &fkey], data, key, z, &char_anchors, &mut layers);
            }
        }

        if layers.is_empty() {
            return None;
        }
        // Draw back to front: higher zmap index is further back.
        layers.sort_by(|a, b| b.z.cmp(&a.z));

        let minx = layers.iter().map(|l| l.tlx).min().unwrap();
        let miny = layers.iter().map(|l| l.tly).min().unwrap();
        let maxx = layers.iter().map(|l| l.tlx + l.w).max().unwrap();
        let maxy = layers.iter().map(|l| l.tly + l.h).max().unwrap();
        let (w, h) = ((maxx - minx).max(1), (maxy - miny).max(1));
        let mut rgba = vec![0u8; (w * h * 4) as usize];
        for l in &layers {
            over(&mut rgba, w, h, l, -minx, -miny);
        }
        Some(Frame { w, h, rgba, footx: -minx, footy: -miny, delay })
    }

    /// Render a whole stance, stopping at the first missing frame.
    pub fn render_stance(&mut self, look: &Look, stance: &str) -> Vec<Frame> {
        let mut out = Vec::new();
        for f in 0..32 {
            match self.render(look, stance, f) {
                Some(fr) => out.push(fr),
                None => break,
            }
        }
        out
    }
}

fn alt_stance(s: &str) -> &'static str {
    match s {
        "stand1" => "stand2",
        "stand2" => "stand1",
        "walk1" => "walk2",
        "walk2" => "walk1",
        _ => "stand1",
    }
}

struct CharAnchors {
    navel: (i32, i32),
    neck: (i32, i32),
    brow: (i32, i32),
    hand: (i32, i32),
}

impl CharAnchors {
    /// Pick the character-space point a layer should align to, based on which anchor the layer
    /// itself declares. Layers with no `map` fall back to the navel, which is the body root.
    fn point_for(&self, c: &Canvas) -> ((i32, i32), (i32, i32)) {
        for (name, p) in anchors(c) {
            match name.as_str() {
                "navel" => return (self.navel, p),
                "hand" => return (self.hand, p),
                "brow" => return (self.brow, p),
                "neck" => return (self.neck, p),
                _ => {}
            }
        }
        (self.navel, (0, 0))
    }
}

/// Stage every drawable child of the container at `path` as a layer.
///
/// Children are looked up BY PATH rather than walked directly, because a great many of them are
/// UOL links (`Cap/.../stand1/0/default -> "../../default/default"`, most hair stances, whole
/// prone/alert frames) and a link can only be resolved relative to its own parent. Walking the
/// values directly silently drops every linked layer - which shows up as a bald, hatless,
/// weaponless character.
fn collect(
    root: &WzValue,
    path: &[&str],
    data: &[u8],
    key: &WzKey,
    zmap: &HashMap<String, usize>,
    ca: &CharAnchors,
    out: &mut Vec<Layer>,
) {
    let Some(node) = resolve(root, path) else { return };
    let names: Vec<String> = match node {
        WzValue::Sub(l) => l.iter().map(|(n, _)| n.clone()).collect(),
        _ => return,
    };
    for name in &names {
        let mut p: Vec<&str> = path.to_vec();
        p.push(name);
        match resolve(root, &p) {
            Some(WzValue::Canvas(c)) => push_layer(c, name, data, key, zmap, ca, out),
            // `hairShade` and some cash items nest one level of colour variants.
            Some(WzValue::Sub(_)) => {
                let mut q = p.clone();
                q.push("0");
                if let Some(WzValue::Canvas(c)) = resolve(root, &q) {
                    push_layer(c, name, data, key, zmap, ca, out);
                }
            }
            _ => {}
        }
    }
}

fn push_layer(
    c: &Canvas,
    node: &str,
    data: &[u8],
    key: &WzKey,
    zmap: &HashMap<String, usize>,
    ca: &CharAnchors,
    out: &mut Vec<Layer>,
) {
    let dbg = std::env::var("PAPERDOLL_DEBUG").is_ok();
    let Some((w, h, rgba)) = decode_canvas(data, c, key) else {
        if dbg {
            println!("    [drop] {node}: decode failed ({}x{} fmt {})", c.width, c.height, c.format);
        }
        return;
    };
    if w == 0 || h == 0 {
        if dbg {
            println!("    [drop] {node}: empty canvas");
        }
        return;
    }
    let (ox, oy) = origin(c);
    let (target, own) = ca.point_for(c);
    let z = zname(c, node);
    // An unknown z-layer name would otherwise sort to the front and cover the character, so
    // park it at the very back instead.
    let zi = zmap.get(&z).copied().unwrap_or(zmap.len());
    if dbg {
        let known = if zmap.contains_key(&z) { "" } else { "  <- z NOT in zmap, forced to back" };
        println!(
            "    [layer] {node:<16} z={z:<24} zi={zi:<4} {w}x{h} tl=({},{}){known}",
            target.0 - own.0 - ox,
            target.1 - own.1 - oy
        );
    }
    out.push(Layer {
        rgba,
        w: w as i32,
        h: h as i32,
        tlx: target.0 - own.0 - ox,
        tly: target.1 - own.1 - oy,
        z: zi,
    });
}

/// Porter-Duff "over", producing correct output alpha (a forced opaque alpha here is what
/// used to turn transparent sprites into black boxes).
fn over(dst: &mut [u8], dw: i32, dh: i32, l: &Layer, offx: i32, offy: i32) {
    for y in 0..l.h {
        let dy = l.tly + offy + y;
        if dy < 0 || dy >= dh {
            continue;
        }
        for x in 0..l.w {
            let dx = l.tlx + offx + x;
            if dx < 0 || dx >= dw {
                continue;
            }
            let si = ((y * l.w + x) * 4) as usize;
            let a = l.rgba[si + 3] as u32;
            if a == 0 {
                continue;
            }
            let di = ((dy * dw + dx) * 4) as usize;
            let da = dst[di + 3] as u32;
            let oa = a + da * (255 - a) / 255;
            if oa == 0 {
                continue;
            }
            for ch in 0..3 {
                let s = l.rgba[si + ch] as u32;
                let d = dst[di + ch] as u32;
                dst[di + ch] = ((s * a + d * da * (255 - a) / 255) / oa) as u8;
            }
            dst[di + 3] = oa as u8;
        }
    }
}
