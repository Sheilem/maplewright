//! Character sprite assembler - a thin CLI over `wz::paperdoll`, which does the actual
//! compositing (anchor chain + `Base.wz/zmap.img` draw order).
//!
//! Emits one RGBA PNG per stance/frame plus a `char.txt` manifest the client animates:
//!   `stance frame delay file footx footy`
//!
//!   wzchar <Character.wz> <Base.wz> <outdir> [skin] [face] [hair] [equipIds,comma,separated]
//!
//! With no look arguments it renders the v83 beginner, which is what the baked-in demo
//! character uses. `footx/footy` locate the character reference point inside each image.

use std::fs;
use std::io::BufWriter;
use wz::paperdoll::{Doll, Look};

fn write_png(path: &str, w: u32, h: u32, rgba: &[u8]) {
    let file = fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 3 {
        eprintln!("usage: wzchar <Character.wz> <Base.wz> <outdir> [skin] [face] [hair] [equips]");
        std::process::exit(2);
    }
    let (char_wz, base_wz, outdir) = (&args[0], &args[1], &args[2]);
    fs::create_dir_all(outdir).ok();

    let mut look = Look::beginner();
    if let Some(v) = args.get(3).and_then(|s| s.parse().ok()) {
        look.skin = v;
    }
    if let Some(v) = args.get(4).and_then(|s| s.parse().ok()) {
        look.face = v;
    }
    if let Some(v) = args.get(5).and_then(|s| s.parse().ok()) {
        look.hair = v;
    }
    if let Some(list) = args.get(6) {
        look.equips = list.split(',').filter_map(|s| s.trim().parse().ok()).collect();
    }

    let mut doll = match Doll::open(char_wz, base_wz) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(1);
        }
    };
    println!(
        "look: skin {} face {} hair {} equips {:?}  (zmap has {} layers)",
        look.skin,
        look.face,
        look.hair,
        look.equips,
        doll.zmap_len()
    );

    // The stance set the client animates. `stand`/`walk` follow the weapon: two-handed
    // weapons put the body in the *2 variants.
    let stances = [look.stand(), look.walk(), "jump", "prone", "alert"];
    let mut manifest = String::new();
    let mut total = 0;
    for st in stances {
        let frames = doll.render_stance(&look, st);
        if frames.is_empty() {
            println!("  {st}: no frames");
            continue;
        }
        // The client keys off the generic stance names, so stand2/walk2 are written out as
        // stand1/walk1 - which variant the art came from is the renderer's business.
        let key = match st {
            "stand2" => "stand1",
            "walk2" => "walk1",
            other => other,
        };
        for (i, f) in frames.iter().enumerate() {
            let file = format!("{}_{}.png", key, i);
            write_png(&format!("{outdir}/{file}"), f.w as u32, f.h as u32, &f.rgba);
            manifest += &format!("{} {} {} {} {} {}\n", key, i, f.delay, file, f.footx, f.footy);
            total += 1;
        }
        let f0 = &frames[0];
        println!(
            "  {st} -> {key}: {} frame(s), frame0 {}x{} foot=({},{}) delay {}ms",
            frames.len(),
            f0.w,
            f0.h,
            f0.footx,
            f0.footy,
            f0.delay
        );
    }
    fs::write(format!("{outdir}/char.txt"), manifest).unwrap();
    println!("wrote {total} frames + char.txt to {outdir}");
}
