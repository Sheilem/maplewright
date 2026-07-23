//! Mob sprite loader: turn a Mob.wz id into finished RGBA animation frames.
//!
//! Mobs are far simpler than the character paper-doll - each stance is a flat list of numbered
//! canvases - but the same two rules apply, so the same care is needed:
//!
//!   * frames are frequently UOL links to another stance (`"../../stand/0"`), resolved relative
//!     to the linking node's PARENT;
//!   * `origin` is the sprite's anchor, and it is the mob's FEET, so a frame is drawn at
//!     `(x - origin.x, y - origin.y)` with (x, y) being the mob's position on its foothold.
//!
//! Images are named by a 7-digit id, e.g. mob 100101 lives in `0100101.img`.

use crate::img::{decode_canvas, parse_image, Canvas, WzValue};
use crate::{crypto::WzKey, WzFile};
use std::collections::HashMap;

/// Stances worth shipping. `stand` and `move` are what a live map needs; the rest matter once
/// combat lands.
pub const STANCES: [&str; 4] = ["stand", "move", "hit1", "die1"];

/// One animation frame, ready to blit.
pub struct Frame {
    pub w: i32,
    pub h: i32,
    pub rgba: Vec<u8>,
    /// The sprite's anchor, which for a mob is where it touches the ground.
    pub originx: i32,
    pub originy: i32,
    /// Frame duration in milliseconds.
    pub delay: i32,
}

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

/// Resolve a node, following UOL links relative to the linking node's parent.
fn resolve<'a>(root: &'a WzValue, path: &[&str]) -> Option<&'a WzValue> {
    let mut cur: Vec<String> = path.iter().map(|s| s.to_string()).collect();
    for _ in 0..8 {
        let refs: Vec<&str> = cur.iter().map(|s| s.as_str()).collect();
        match nav(root, &refs)? {
            WzValue::Uol(u) => {
                cur.pop();
                for seg in u.split('/') {
                    if seg == ".." {
                        cur.pop();
                    } else {
                        cur.push(seg.to_string());
                    }
                }
            }
            _ => {
                let refs: Vec<&str> = cur.iter().map(|s| s.as_str()).collect();
                return nav(root, &refs);
            }
        }
    }
    None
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

fn delay_of(c: &Canvas) -> i32 {
    c.subs
        .iter()
        .find_map(|(n, v)| match (n.as_str(), v) {
            ("delay", WzValue::Int(i)) => Some(*i),
            ("delay", WzValue::Short(s)) => Some(*s as i32),
            _ => None,
        })
        .unwrap_or(180)
        .max(1)
}

pub struct Mobs {
    wz: WzFile,
    key: WzKey,
    cache: HashMap<i32, Option<WzValue>>,
}

impl Mobs {
    pub fn open(mob_wz: &str) -> Result<Mobs, String> {
        let mut wz = WzFile::open(mob_wz).map_err(|e| format!("open {mob_wz}: {e}"))?;
        let iv = wz.detect_iv();
        let key = WzKey::new(iv, 0x40000);
        Ok(Mobs { wz, key, cache: HashMap::new() })
    }

    fn image(&mut self, id: i32) -> Option<&WzValue> {
        if !self.cache.contains_key(&id) {
            let file = format!("{id:07}.img");
            let parsed = self
                .wz
                .find_image_path(&[&file], &self.key)
                .map(|(_, off)| parse_image(&mut self.wz.reader, off, &self.key));
            self.cache.insert(id, parsed);
        }
        self.cache.get(&id).and_then(|v| v.as_ref())
    }

    /// True if this mob exists in the archive.
    pub fn has(&mut self, id: i32) -> bool {
        self.image(id).is_some()
    }

    /// Decode one stance, stopping at the first missing frame.
    pub fn stance(&mut self, id: i32, stance: &str) -> Vec<Frame> {
        let Some(img) = self.image(id).cloned() else { return Vec::new() };
        let data: &[u8] = self.wz.reader.all();
        let mut out = Vec::new();
        for i in 0..32 {
            let k = i.to_string();
            let Some(WzValue::Canvas(c)) = resolve(&img, &[stance, &k]) else { break };
            let Some((w, h, rgba)) = decode_canvas(data, c, &self.key) else { break };
            if w == 0 || h == 0 {
                break;
            }
            let (ox, oy) = origin(c);
            out.push(Frame {
                w: w as i32,
                h: h as i32,
                rgba,
                originx: ox,
                originy: oy,
                delay: delay_of(c),
            });
        }
        out
    }

    /// The mob's display name, if the archive carries one.
    pub fn level(&mut self, id: i32) -> Option<i32> {
        match nav(self.image(id)?, &["info", "level"])? {
            WzValue::Int(i) => Some(*i),
            WzValue::Short(s) => Some(*s as i32),
            _ => None,
        }
    }
}
