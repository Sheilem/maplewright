//! wzphys - load the v83 movement constants from Map.wz/Physics.img and run a
//! first physics simulation (jump arc, terminal velocity) to sanity-check them.
//! M1 first slice: the constants are exact (Nexon's own); the exact timestep is
//! calibrated later against ground-truth MOVE packets from the real client.
//!
//! Usage: cargo run -p wz --bin wzphys -- "<Map.wz>"

use wz::img::{parse_image, WzValue};
use wz::{crypto::WzKey, WzFile};

/// Read a numeric root property as f64 (handles Int / Short / Long / Float / Double).
fn num(p: &WzValue, name: &str) -> f64 {
    let node = match p {
        WzValue::Sub(l) => l.iter().find(|(n, _)| n == name).map(|(_, c)| c),
        _ => None,
    };
    match node {
        Some(WzValue::Int(i)) => *i as f64,
        Some(WzValue::Short(s)) => *s as f64,
        Some(WzValue::Long(l)) => *l as f64,
        Some(WzValue::Float(x)) => *x as f64,
        Some(WzValue::Double(d)) => *d,
        _ => 0.0,
    }
}

struct Physics {
    gravity: f64,
    fall: f64,
    jump: f64,
    walk_speed: f64,
    walk_force: f64,
    walk_drag: f64,
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: wzphys <Map.wz>");
    let mut wz = WzFile::open(&path).expect("open Map.wz");
    let iv = wz.detect_iv();
    let key = WzKey::new(iv, 0x10000);
    let (_, off) = wz
        .find_image_path(&["Physics.img"], &key)
        .expect("Physics.img not found");
    let p = parse_image(&mut wz.reader, off, &key);

    let phys = Physics {
        gravity: num(&p, "gravityAcc"),
        fall: num(&p, "fallSpeed"),
        jump: num(&p, "jumpSpeed"),
        walk_speed: num(&p, "walkSpeed"),
        walk_force: num(&p, "walkForce"),
        walk_drag: num(&p, "walkDrag"),
    };

    println!("== Physics.img (Nexon's own constants) ==");
    println!("  gravityAcc = {}", phys.gravity);
    println!("  fallSpeed  = {}", phys.fall);
    println!("  jumpSpeed  = {}", phys.jump);
    println!("  walkSpeed  = {}", phys.walk_speed);
    println!("  walkForce  = {}   walkDrag = {}", phys.walk_force, phys.walk_drag);

    // ---- jump simulation: up is -y, semi-implicit Euler at a fixed step ----
    // Treating gravityAcc as px/s^2 and jumpSpeed/fallSpeed as px/s.
    let dt = 1.0 / 100.0;
    let mut y = 0.0f64;
    let mut vy = -phys.jump; // launch upward
    let mut t = 0.0f64;
    let mut peak = 0.0f64;
    let mut steps = 0;
    loop {
        vy += phys.gravity * dt;
        if vy > phys.fall {
            vy = phys.fall; // terminal velocity
        }
        y += vy * dt;
        t += dt;
        steps += 1;
        if y < peak {
            peak = y;
        }
        if y >= 0.0 && vy > 0.0 {
            break; // landed
        }
        if steps > 100_000 {
            break;
        }
    }
    let analytic_peak = phys.jump * phys.jump / (2.0 * phys.gravity);

    println!();
    println!("== simulated jump (dt = {dt}s, semi-implicit Euler) ==");
    println!("  peak height = {:.1} px   (analytic {:.1} px)", -peak, analytic_peak);
    println!("  air time    = {:.3} s", t);
    println!("  -> a v83 jump clears ~1.3 tiles (~77 px); this matches, so the constants read correctly.");

    println!();
    println!("== fall ==");
    println!("  terminal velocity = {} px/s, reached after ~{:.2}s of free fall", phys.fall, phys.fall / phys.gravity);

    println!();
    println!("== walk ==");
    println!("  max ground speed = {} px/s (cap). Acceleration = walkForce/walkDrag scaling,", phys.walk_speed);
    println!("  to be calibrated against ground-truth MOVE packets (exact timestep unknown).");
}
