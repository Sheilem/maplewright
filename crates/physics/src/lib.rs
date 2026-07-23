//! v83 movement physics.
//!
//! Constants are px/s and px/s^2, ground-truth-confirmed against real MOVE packets
//! (see maple-engine/DEVLOG.md): walk 125, jump 555, terminal fall 670, gravity 2000.
//! Effective speed = base * speed%/100 (walk) or jump%/100 (jump), clamped to this
//! client's custom caps. The terrain/collision (foothold chains, slopes, walls, the
//! 600px down-jump gate) is adapted from HeavenClient's FootholdTree - see foothold.rs.
//!
//! y grows DOWNWARD (MapleStory): jumping makes vy negative.

pub mod foothold;
pub use foothold::{Foothold, FootholdTree, DOWNJUMP_RANGE};

pub const WALK_SPEED: f64 = 125.0; // px/s at 100% speed
pub const JUMP_SPEED: f64 = 555.0; // px/s launch at 100% jump
pub const FALL_SPEED: f64 = 670.0; // px/s terminal velocity
pub const GRAVITY: f64 = 2000.0; // px/s^2

/// Upward launch of a down-jump, px/s. Ground truth from a real v83 capture
/// (`downjump.jsonl`): 90 ms after launch the client reports vy = -16, so with g = 2000 the
/// launch was -16 - 2000*0.09 = -196 px/s (a ~9.6 px hop). The character then falls THROUGH
/// the platform it was standing on. NOTE: HeavenClient gets this wrong - it teleports the body
/// below the platform with no hop.
pub const DOWNJUMP_LAUNCH: f64 = 196.0;

/// This client's custom caps (Gal): on foot only.
pub const SPEED_CAP: f64 = 165.0;
pub const JUMP_CAP: f64 = 130.0;

#[derive(Clone, Copy, Default)]
pub struct Body {
    pub x: f64,
    pub y: f64,
    pub vx: f64,
    pub vy: f64,
    pub grounded: bool,
    pub fhid: u16,
    pub fhslope: f64,
    pub enablejd: bool, // may down-jump (a platform is within range below)
    pub drop_fh: u16,   // foothold we're currently falling THROUGH (down-jump); 0 = none
}

#[derive(Clone, Copy)]
pub struct Stats {
    pub speed_pct: f64,
    pub jump_pct: f64,
}

impl Default for Stats {
    fn default() -> Self {
        Stats {
            speed_pct: 100.0,
            jump_pct: 100.0,
        }
    }
}

impl Stats {
    pub fn walk_top(&self) -> f64 {
        WALK_SPEED * self.speed_pct.min(SPEED_CAP) / 100.0
    }
    pub fn jump_vel(&self) -> f64 {
        JUMP_SPEED * self.jump_pct.min(JUMP_CAP) / 100.0
    }
}

/// Per-tick input. `dir` is -1 / 0 / +1. `down` + `jump` together = down-jump.
pub struct Input {
    pub dir: f64,
    pub jump: bool,
    pub down: bool,
}

/// Determine the current foothold, its slope, whether we're on the ground, and
/// whether a down-jump is possible (a platform within DOWNJUMP_RANGE below).
fn update_fh(b: &mut Body, tree: &FootholdTree) {
    if b.grounded {
        if let Some(cur) = tree.get(b.fhid) {
            // Cross into a chain-linked neighbour (a continuous surface built of segments).
            if b.x.floor() > cur.r() {
                b.fhid = cur.next;
            } else if b.x.ceil() < cur.l() {
                b.fhid = cur.prev;
            }
            // Walked off the end of the chain (no linked neighbour) = a real ledge: go airborne
            // so gravity arcs us down, instead of snapping onto whatever platform is below.
            if b.fhid == 0 {
                b.grounded = false;
                b.fhid = tree.fhid_below(b.x, b.y);
            }
        } else {
            // No current foothold (just spawned / landed without an id): acquire ground below.
            b.fhid = tree.fhid_below(b.x, b.y - 1.0);
        }
    } else {
        b.fhid = tree.fhid_below(b.x, b.y);
    }

    b.fhslope = tree.get(b.fhid).map_or(0.0, |f| f.slope());

    b.enablejd = false;
    if let Some(cur) = tree.get(b.fhid) {
        let ground = cur.ground_below(b.x);
        let belowid = tree.fhid_below(b.x, ground + 1.0);
        if belowid > 0 {
            let nextground = tree.get(belowid).unwrap().ground_below(b.x);
            b.enablejd = (nextground - ground) < DOWNJUMP_RANGE;
        }
    }
}

/// Advance the body one fixed step of `dt` seconds against the foothold tree.
pub fn step(b: &mut Body, tree: &FootholdTree, s: &Stats, inp: &Input, dt: f64) {
    update_fh(b, tree);

    if b.grounded {
        // Down-jump fires whenever Down is held and a platform is in range - INCLUDING while
        // walking (Gal: you can hold Down + Left/Right, keep walking, and jump straight down).
        // HeavenClient gates this behind its PRONE state; the real client does not.
        if inp.down && inp.jump && b.enablejd {
            // Down-jump fires only from a true duck (Down held, no direction), matching
            // HeavenClient's PlayerProneState: drop through toward the platform below.
            // Real v83 behaviour (capture `downjump.jsonl`, identical across 3 runs): the body
            // steps 1px UP off the platform, detaches from the foothold, is launched upward at
            // DOWNJUMP_LAUNCH, and then falls THROUGH that platform onto the one below.
            if let Some(cur) = tree.get(b.fhid) {
                b.y = cur.ground_below(b.x) - 1.0;
            }
            b.drop_fh = b.fhid; // ignore this platform's collision until we're past it
            b.fhid = 0;
            b.grounded = false;
            b.vy = -DOWNJUMP_LAUNCH;
        } else {
            // Walk: near-instant acceleration toward the target speed. A held direction WINS
            // over Down (HeavenClient exits prone straight into WALK), so Down only roots you
            // when no direction is pressed - that is the duck.
            let top = s.walk_top();
            let target = if inp.dir != 0.0 {
                inp.dir.signum() * top
            } else {
                0.0
            };
            let accel = top / 0.02;
            if b.vx < target {
                b.vx = (b.vx + accel * dt).min(target);
            } else if b.vx > target {
                b.vx = (b.vx - accel * dt).max(target);
            }
            // Ducking (Down, no direction) suppresses a normal jump; that combo is the
            // down-jump above, and if there's nothing below you simply stay crouched.
            if inp.jump && !(inp.down && inp.dir == 0.0) {
                b.vy = -s.jump_vel();
                b.grounded = false;
            }
        }
    }

    if !b.grounded {
        b.vy = (b.vy + GRAVITY * dt).min(FALL_SPEED);
    }

    // Horizontal move, blocked by wall footholds (steps you must jump up) and the map edges.
    let nx = b.x + b.vx * dt;
    if b.vx != 0.0 {
        let left = b.vx < 0.0;
        let wall = tree.get_wall(b.fhid, left, b.y);
        let hit = if left { b.x >= wall && nx <= wall } else { b.x <= wall && nx >= wall };
        if hit {
            b.x = wall;
            b.vx = 0.0;
        } else {
            b.x = nx;
        }
    } else {
        b.x = nx;
    }

    if b.grounded {
        if let Some(fh) = tree.get(b.fhid) {
            if fh.hcontains(b.x) {
                let ground = fh.ground_below(b.x);
                if fh.slope() != 0.0 || (ground - b.y).abs() <= 1.0 {
                    // A slope, or a flat continuation at our level: track the surface smoothly.
                    b.y = ground;
                } else if ground > b.y {
                    // A flat foothold BELOW our feet (a step down): walk off the edge and fall
                    // onto it in an arc, rather than teleporting straight down to it.
                    b.grounded = false;
                } else {
                    b.y = ground;
                }
            } else if tree.fhid_below(b.x, b.y - 1.0) == 0 {
                b.grounded = false; // walked off the end into open air
            }
        }
    } else {
        // Once we've fallen past the platform we're dropping through, it can catch us again.
        if b.drop_fh > 0 {
            match tree.get(b.drop_fh) {
                Some(f) if b.y <= f.ground_below(b.x) => {}
                _ => b.drop_fh = 0,
            }
        }
        let ny = b.y + b.vy * dt;
        if b.vy > 0.0 {
            let mut gid = tree.fhid_below(b.x, b.y);
            // Skip the platform we're dropping through and look for the next one below it.
            if gid > 0 && gid == b.drop_fh {
                let dg = tree.get(gid).unwrap().ground_below(b.x);
                gid = tree.fhid_below(b.x, dg + 1.0);
            }
            if gid > 0 {
                let g = tree.get(gid).unwrap().ground_below(b.x);
                if b.y <= g && ny >= g {
                    b.y = g;
                    b.vy = 0.0;
                    b.grounded = true;
                    b.fhid = gid;
                    b.drop_fh = 0;
                    return;
                }
            }
        }
        b.y = ny;
    }
}
