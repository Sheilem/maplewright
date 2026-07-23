//! Foothold terrain + collision, adapted from HeavenClient's FootholdTree
//! (Journey/HeavenClient, AGPL). This is the geometry only - ground-below queries,
//! contiguous foothold chains (prev/next), slopes, walls, and the down-jump range
//! rule (a platform must be within 600 px below). Our own physics constants stay
//! in lib.rs; this file never touches them.

use std::collections::HashMap;

#[derive(Clone, Copy, Default)]
pub struct Foothold {
    pub id: u16,
    pub x1: f64,
    pub y1: f64,
    pub x2: f64,
    pub y2: f64,
    pub prev: u16,
    pub next: u16,
    pub layer: u8,
}

impl Foothold {
    pub fn l(&self) -> f64 {
        self.x1.min(self.x2)
    }
    pub fn r(&self) -> f64 {
        self.x1.max(self.x2)
    }
    pub fn t(&self) -> f64 {
        self.y1.min(self.y2)
    }
    pub fn b(&self) -> f64 {
        self.y1.max(self.y2)
    }
    pub fn is_wall(&self) -> bool {
        (self.x1 - self.x2).abs() < 1e-6
    }
    /// Slope as vertical/horizontal (0 for a flat floor).
    pub fn slope(&self) -> f64 {
        if self.is_wall() {
            0.0
        } else {
            (self.y1 - self.y2) / (self.x1 - self.x2)
        }
    }
    pub fn hcontains(&self, x: f64) -> bool {
        x >= self.l() && x <= self.r()
    }
    /// The ground y on this foothold directly below x.
    pub fn ground_below(&self, x: f64) -> f64 {
        if self.is_wall() {
            self.b()
        } else {
            self.y1 + (x - self.x1) / (self.x2 - self.x1) * (self.y2 - self.y1)
        }
    }
    /// Does this (wall) foothold block the vertical span [v0, v1]?
    pub fn is_blocking(&self, v0: f64, v1: f64) -> bool {
        self.is_wall() && self.t() <= v1 && self.b() >= v0
    }
}

/// Down-jump only fires if a platform below is within this many px (HeavenClient).
pub const DOWNJUMP_RANGE: f64 = 600.0;

pub struct FootholdTree {
    fhs: HashMap<u16, Foothold>,
    by_x: HashMap<i32, Vec<u16>>,
    pub left_wall: f64,
    pub right_wall: f64,
    pub top_border: f64,
    pub bot_border: f64,
}

impl FootholdTree {
    pub fn new(list: &[Foothold]) -> Self {
        let mut fhs = HashMap::new();
        let mut by_x: HashMap<i32, Vec<u16>> = HashMap::new();
        let (mut lw, mut rw, mut bb, mut tb) = (30000.0f64, -30000.0f64, -30000.0f64, 30000.0f64);
        for fh in list {
            fhs.insert(fh.id, *fh);
            lw = lw.min(fh.l());
            rw = rw.max(fh.r());
            bb = bb.max(fh.b());
            tb = tb.min(fh.t());
            if fh.is_wall() {
                continue;
            }
            for i in (fh.l() as i32)..=(fh.r() as i32) {
                by_x.entry(i).or_default().push(fh.id);
            }
        }
        FootholdTree {
            fhs,
            by_x,
            left_wall: lw + 25.0,
            right_wall: rw - 25.0,
            top_border: tb - 300.0,
            bot_border: bb + 100.0,
        }
    }

    pub fn get(&self, id: u16) -> Option<&Foothold> {
        self.fhs.get(&id)
    }

    /// The id of the foothold directly below (x, y) - nearest ground at or below y.
    pub fn fhid_below(&self, x: f64, y: f64) -> u16 {
        let mut ret = 0u16;
        let mut comp = self.bot_border;
        if let Some(ids) = self.by_x.get(&(x as i32)) {
            for &id in ids {
                let fh = &self.fhs[&id];
                let yc = fh.ground_below(x);
                if comp >= yc && yc >= y {
                    comp = yc;
                    ret = id;
                }
            }
        }
        ret
    }

    pub fn y_below(&self, x: f64, y: f64) -> f64 {
        let id = self.fhid_below(x, y);
        if id > 0 {
            self.fhs[&id].ground_below(x)
        } else {
            self.bot_border
        }
    }

    /// The x a horizontally-moving body is blocked at, given the foothold it's on (`curid`),
    /// its direction (`left`), and its feet y. If the chain neighbour in that direction is a
    /// wall foothold tall enough to block the body span [fy-50, fy-1], you stop at the current
    /// foothold's edge (so you must jump the step); otherwise the map's outer wall. Ported from
    /// HeavenClient FootholdTree::get_wall.
    pub fn get_wall(&self, curid: u16, left: bool, fy: f64) -> f64 {
        let (v0, v1) = (fy - 50.0, fy - 1.0);
        let cur = match self.get(curid) {
            Some(f) => f,
            None => return if left { self.left_wall } else { self.right_wall },
        };
        if left {
            if let Some(prev) = self.get(cur.prev) {
                if prev.is_blocking(v0, v1) {
                    return cur.l();
                }
                if let Some(pp) = self.get(prev.prev) {
                    if pp.is_blocking(v0, v1) {
                        return prev.l();
                    }
                }
            }
            self.left_wall
        } else {
            if let Some(next) = self.get(cur.next) {
                if next.is_blocking(v0, v1) {
                    return cur.r();
                }
                if let Some(nn) = self.get(next.next) {
                    if nn.is_blocking(v0, v1) {
                        return next.r();
                    }
                }
            }
            self.right_wall
        }
    }
}
