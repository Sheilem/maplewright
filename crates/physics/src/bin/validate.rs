//! Validate the physics stepper against captured ground truth + ported behaviors:
//!   jump peak ~77 px, terminal fall 670 px/s, walk 125*speed%, slope-follow,
//!   and the 600px-gated down-jump.

use physics::*;

fn fh(id: u16, x1: f64, y1: f64, x2: f64, y2: f64, prev: u16, next: u16) -> Foothold {
    Foothold { id, x1, y1, x2, y2, prev, next, layer: 0 }
}
fn ok(c: bool) -> &'static str {
    if c { "ok" } else { "FAIL" }
}
fn run(tree: &FootholdTree, s: &Stats, inp: &Input, mut b: Body, n: usize, dt: f64) -> Body {
    for _ in 0..n {
        step(&mut b, tree, s, inp, dt);
    }
    b
}

fn main() {
    let dt = 0.001;
    let none = Input { dir: 0.0, jump: false, down: false };

    // ---- jump peak (flat ground) ----
    let flat = FootholdTree::new(&[fh(1, -2000.0, 0.0, 2000.0, 0.0, 0, 0)]);
    let s = Stats::default();
    let mut b = Body { grounded: true, ..Default::default() };
    step(&mut b, &flat, &s, &Input { dir: 0.0, jump: true, down: false }, dt);
    let mut peak = 0.0f64;
    for _ in 0..5000 {
        step(&mut b, &flat, &s, &none, dt);
        peak = peak.min(b.y);
        if b.grounded {
            break;
        }
    }
    println!("[{}] jump peak      = {:.1} px    (~77)", ok((-peak - 77.0).abs() < 2.0), -peak);

    // ---- terminal fall (ground far below) ----
    let deep = FootholdTree::new(&[fh(1, -2000.0, 1e5, 2000.0, 1e5, 0, 0)]);
    let b = run(&deep, &s, &none, Body { grounded: false, ..Default::default() }, 3000, dt);
    println!("[{}] fall terminal  = {:.0} px/s  (670)", ok((b.vy - 670.0).abs() < 0.5), b.vy);

    // ---- walk @103% ----
    let s103 = Stats { speed_pct: 103.0, jump_pct: 100.0 };
    let b = run(&flat, &s103, &Input { dir: 1.0, jump: false, down: false }, Body { grounded: true, ..Default::default() }, 500, dt);
    println!("[{}] walk @103%     = {:.2} px/s (128.75)", ok((b.vx - 128.75).abs() < 0.5), b.vx);

    // ---- walk request 200%, clamped to 165% cap ----
    let s200 = Stats { speed_pct: 200.0, jump_pct: 100.0 };
    let b = run(&flat, &s200, &Input { dir: 1.0, jump: false, down: false }, Body { grounded: true, ..Default::default() }, 500, dt);
    println!("[{}] walk cap 165%  = {:.2} px/s (206.25)", ok((b.vx - 206.25).abs() < 0.5), b.vx);

    // ---- slope-follow: 45-degree slope, walk right -> y tracks x ----
    let slope = FootholdTree::new(&[fh(1, 0.0, 0.0, 400.0, 400.0, 0, 0)]);
    let b = run(&slope, &s, &Input { dir: 1.0, jump: false, down: false }, Body { x: 10.0, y: 10.0, grounded: true, ..Default::default() }, 1000, dt);
    println!("[{}] slope-follow   = ({:.0},{:.0})  (y==x on 45deg)", ok((b.x - b.y).abs() < 2.0 && b.x > 100.0), b.x, b.y);

    // ---- down-jump: platform 200px below (< 600) -> drops through ----
    let dj_near = FootholdTree::new(&[fh(1, -300.0, 0.0, 300.0, 0.0, 0, 0), fh(2, -300.0, 200.0, 300.0, 200.0, 0, 0)]);
    let b = run(&dj_near, &s, &Input { dir: 0.0, jump: true, down: true }, Body { x: 0.0, y: 0.0, grounded: true, ..Default::default() }, 1000, dt);
    println!("[{}] downjump <600  = landed y={:.0} (200; dropped through)", ok((b.y - 200.0).abs() < 2.0 && b.grounded), b.y);

    // ---- down-jump: platform 1000px below (> 600) -> blocked, stays put ----
    let dj_far = FootholdTree::new(&[fh(1, -300.0, 0.0, 300.0, 0.0, 0, 0), fh(2, -300.0, 1000.0, 300.0, 1000.0, 0, 0)]);
    let b = run(&dj_far, &s, &Input { dir: 0.0, jump: true, down: true }, Body { x: 0.0, y: 0.0, grounded: true, ..Default::default() }, 300, dt);
    println!("[{}] downjump >600  = stayed y={:.0} (0; no platform in range)", ok((b.y - 0.0).abs() < 2.0 && b.grounded), b.y);

    // ---- down-jump HOP, locked to the real v83 capture (downjump.jsonl) ----
    // The client hops UP ~9.6px (launch -196 px/s) and falls THROUGH the platform.
    // Capture: y 365 -> 364 (detach) -> 354 @ vy=-16 after 90ms -> lands 425 on the one below.
    let mut b = Body { x: 0.0, y: 0.0, grounded: true, ..Default::default() };
    let dj_in = Input { dir: 0.0, jump: true, down: true };
    let mut peak = 0.0f64;
    let mut vy_at_90ms = 0.0f64;
    let n90 = (0.090 / dt).round() as usize; // capture samples vy 90ms after launch
    for i in 0..2000 {
        let inp = if i == 0 { &dj_in } else { &none };
        step(&mut b, &dj_near, &s, inp, dt);
        peak = peak.min(b.y);
        if i + 1 == n90 {
            vy_at_90ms = b.vy;
        }
        if b.grounded && i > 5 {
            break;
        }
    }
    println!(
        "[{}] downjump hop   = {:.1} px up (10.6), vy@90ms = {:.0} (-16), landed y={:.0} (200)",
        ok((-peak - 10.6).abs() < 1.0 && (vy_at_90ms + 16.0).abs() < 4.0 && (b.y - 200.0).abs() < 2.0),
        -peak,
        vy_at_90ms,
        b.y
    );
}
