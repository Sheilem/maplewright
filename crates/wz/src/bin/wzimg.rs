//! wzimg - parse a top-level image out of a WZ file and print its property tree.
//! Usage: cargo run -p wz --bin wzimg -- "<file>.wz" [ImageName.img]

use std::env;
use wz::img::{parse_image, WzValue};
use wz::{crypto::WzKey, Kind, WzFile};

fn main() {
    let mut args = env::args().skip(1);
    let path = match args.next() {
        Some(p) => p,
        None => {
            eprintln!("usage: wzimg <file.wz> [ImageName.img]");
            std::process::exit(2);
        }
    };
    let want = args.next();

    let mut wz = WzFile::open(&path).expect("failed to open wz");
    let iv = wz.detect_iv();
    let key = WzKey::new(iv, 0x20000);
    let root = wz.read_root(&key);

    let (name, off) = match &want {
        Some(n) if n.contains('/') => {
            let segs: Vec<&str> = n.split('/').collect();
            wz.find_image_path(&segs, &key).expect("path not found")
        }
        Some(n) => {
            let e = root.iter().find(|e| &e.name == n).expect("image not found in root");
            (e.name.clone(), e.offset as usize)
        }
        None => {
            let e = root.iter().find(|e| e.kind == Kind::Image).expect("no image in root");
            (e.name.clone(), e.offset as usize)
        }
    };

    println!("image: {name}  (off 0x{off:X})\n");
    let val = parse_image(&mut wz.reader, off, &key);
    // WZIMG_BUDGET caps printed nodes, WZIMG_DEPTH caps nesting - handy for surveying
    // very wide trees (e.g. UI.wz Login.img) without drowning in one deep subtree.
    // WZIMG_SUB descends into a slash-separated property path first, so a single screen
    // (e.g. "CharSelect") can be surveyed in full without the siblings eating the budget.
    let mut budget: usize = std::env::var("WZIMG_BUDGET").ok().and_then(|v| v.parse().ok()).unwrap_or(300);
    let maxdepth: usize = std::env::var("WZIMG_DEPTH").ok().and_then(|v| v.parse().ok()).unwrap_or(usize::MAX);
    let (label, root_val) = match std::env::var("WZIMG_SUB") {
        Ok(sub) if !sub.is_empty() => {
            let mut cur = &val;
            for seg in sub.split('/') {
                cur = match cur {
                    WzValue::Sub(ch) => match ch.iter().find(|(n, _)| n == seg) {
                        Some((_, c)) => c,
                        None => {
                            eprintln!("sub-path segment {seg:?} not found");
                            std::process::exit(1);
                        }
                    },
                    _ => {
                        eprintln!("sub-path segment {seg:?} is not a container");
                        std::process::exit(1);
                    }
                };
            }
            (sub, cur)
        }
        _ => ("(root)".to_string(), &val),
    };
    print_val(&label, root_val, 0, &mut budget, maxdepth);
}

fn print_val(name: &str, v: &WzValue, depth: usize, budget: &mut usize, maxdepth: usize) {
    if *budget == 0 {
        return;
    }
    *budget -= 1;
    let pad = "  ".repeat(depth);
    match v {
        WzValue::Sub(children) => {
            println!("{pad}{name}/  ({} entries)", children.len());
            if depth >= maxdepth {
                return;
            }
            for (n, c) in children {
                if *budget == 0 {
                    println!("{pad}  ...(truncated)");
                    break;
                }
                print_val(n, c, depth + 1, budget, maxdepth);
            }
        }
        WzValue::Canvas(c) => {
            println!("{pad}{name}  [Canvas {}x{} fmt={}]", c.width, c.height, c.format);
            // A canvas carries its own properties (origin, z, map/*) - those decide where the
            // sprite is anchored and which z-layer it belongs to, so show them too.
            if depth < maxdepth {
                for (n, sub) in &c.subs {
                    if *budget == 0 {
                        break;
                    }
                    print_val(n, sub, depth + 1, budget, maxdepth);
                }
            }
        }
        WzValue::Convex(v) => println!("{pad}{name}  [Convex {}]", v.len()),
        WzValue::Str(s) => println!("{pad}{name} = {s:?}"),
        WzValue::Int(i) => println!("{pad}{name} = {i}"),
        WzValue::Short(i) => println!("{pad}{name} = {i}"),
        WzValue::Long(i) => println!("{pad}{name} = {i}"),
        WzValue::Float(f) => println!("{pad}{name} = {f}"),
        WzValue::Double(f) => println!("{pad}{name} = {f}"),
        WzValue::Vector(x, y) => println!("{pad}{name} = ({x}, {y})"),
        WzValue::Uol(u) => println!("{pad}{name} -> {u:?}"),
        WzValue::Sound => println!("{pad}{name}  [Sound]"),
        WzValue::Null => println!("{pad}{name} = null"),
        WzValue::UnknownExt(s) => println!("{pad}{name}  [ext {s}]"),
        WzValue::Unknown(b) => println!("{pad}{name}  [type {b}]"),
    }
}
