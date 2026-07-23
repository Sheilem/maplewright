//! Extract the set of CASH equips from Character.wz.
//!
//! Parsing an inventory packet needs to know, per item, whether it is a cash item, because a
//! cash item carries an extra 8-byte id and getting that wrong mis-aligns everything after it.
//! The rule (Cosmic's `ItemInformationProvider.isCash`) is arithmetic for everything except
//! equips: `5xxxxxx` is always cash, non-`1xxxxxx` never is, and an equip is cash only if its
//! WZ node has `info/cash == 1`.
//!
//! That last case is the only part that needs the archive, so it is extracted once here into a
//! plain list of ids the client can carry.
//!
//!   wzcash <Character.wz> <out.txt>

use std::collections::BTreeSet;
use wz::img::{parse_image, WzValue};
use wz::{crypto::WzKey, Kind, WzFile};

/// Directories holding equips. Everything else in Character.wz is body/face/hair art.
const EQUIP_DIRS: [&str; 11] = [
    "Accessory", "Cap", "Cape", "Coat", "Glove", "Longcoat", "Pants", "Ring", "Shield", "Shoes",
    "Weapon",
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: wzcash <Character.wz> <out.txt>");
        std::process::exit(2);
    }
    let mut wz = WzFile::open(&args[0]).expect("open Character.wz");
    let iv = wz.detect_iv();
    let key = WzKey::new(iv, 0x40000);
    let root = wz.read_root(&key);

    let mut cash: BTreeSet<i32> = BTreeSet::new();
    let mut scanned = 0usize;
    for dir in EQUIP_DIRS {
        let Some(entry) = root.iter().find(|e| e.name == dir && e.kind == Kind::Dir) else {
            eprintln!("[warn] no {dir} directory");
            continue;
        };
        let off = entry.offset as usize;
        wz.reader.seek(off);
        let children = wz.parse_directory(&key);
        let mut found = 0usize;
        for c in children.iter().filter(|c| c.kind == Kind::Image) {
            let Some(id) = c.name.strip_suffix(".img").and_then(|n| n.parse::<i32>().ok()) else {
                continue;
            };
            scanned += 1;
            let img = parse_image(&mut wz.reader, c.offset as usize, &key);
            // `info/cash` is present only on cash equips, and is 1 when set.
            let is_cash = match &img {
                WzValue::Sub(l) => l
                    .iter()
                    .find(|(n, _)| n == "info")
                    .and_then(|(_, info)| match info {
                        WzValue::Sub(props) => props.iter().find(|(n, _)| n == "cash").map(|(_, v)| v),
                        _ => None,
                    })
                    .map(|v| matches!(v, WzValue::Int(1) | WzValue::Short(1)))
                    .unwrap_or(false),
                _ => false,
            };
            if is_cash {
                cash.insert(id);
                found += 1;
            }
        }
        println!("{dir}: {found} cash equip(s) of {} image(s)", children.len());
    }

    let body: String = cash.iter().map(|id| format!("{id}\n")).collect();
    std::fs::write(&args[1], body).expect("write list");
    println!("scanned {scanned} equips, wrote {} cash ids to {}", cash.len(), args[1]);
}
