//! Extract UI.wz assets (login screen, world/character select) to PNGs + a manifest, so the
//! client can draw real MapleStory UI without carrying a WZ reader at runtime.
//!
//!   wzui <UI.wz> <outdir>
//!
//! Writes `<name>.png` per asset and `ui.txt` lines: `name w h originx originy`.
//! Button states follow MapleStory's convention: normal / mouseOver / pressed / disabled.

use std::fs;
use std::io::BufWriter;
use wz::img::{decode_canvas, parse_image, Canvas, WzValue};
use wz::{crypto::WzKey, WzFile};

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
/// Child names of a container, in WZ order - lets us enumerate variable-length lists
/// (world buttons, channels) instead of hardcoding counts. `subs_only` keeps just the
/// children that are containers themselves, skipping stray canvases like `chBackgrn`.
fn names(root: &WzValue, path: &[&str], subs_only: bool) -> Vec<String> {
    match nav(root, path) {
        Some(WzValue::Sub(l)) => l
            .iter()
            .filter(|(_, v)| !subs_only || matches!(v, WzValue::Sub(_)))
            .map(|(n, _)| n.clone())
            .collect(),
        _ => Vec::new(),
    }
}
/// Resolve a node to a canvas, following a UOL link relative to the linking node's parent.
fn canvas_res<'a>(root: &'a WzValue, path: &[&str]) -> Option<&'a Canvas> {
    match nav(root, path)? {
        WzValue::Canvas(c) => Some(c),
        WzValue::Uol(u) => {
            let mut p: Vec<String> = path[..path.len() - 1].iter().map(|s| s.to_string()).collect();
            for seg in u.split('/') {
                if seg == ".." {
                    p.pop();
                } else {
                    p.push(seg.to_string());
                }
            }
            let refs: Vec<&str> = p.iter().map(|s| s.as_str()).collect();
            match nav(root, &refs)? {
                WzValue::Canvas(c) => Some(c),
                _ => None,
            }
        }
        _ => None,
    }
}
/// Like `canvas_res`, but tolerant of the two shapes WZ uses for a sprite slot: the node
/// is either the Canvas itself, or a container whose frame `0` holds it.
fn canvas_flex<'a>(root: &'a WzValue, path: &[&str]) -> Option<&'a Canvas> {
    if let Some(c) = canvas_res(root, path) {
        return Some(c);
    }
    let mut p: Vec<&str> = path.to_vec();
    p.push("0");
    canvas_res(root, &p)
}
/// An integer property of a canvas, if present.
fn cint(c: &Canvas, name: &str) -> Option<i32> {
    c.subs.iter().find(|(n, _)| n == name).and_then(|(_, v)| match v {
        WzValue::Int(i) => Some(*i),
        WzValue::Short(x) => Some(*x as i32),
        WzValue::Long(l) => Some(*l as i32),
        _ => None,
    })
}

/// `blend = 1` lives on the animation node, beside the frames, not on the frame itself.
fn parent_blend(root: &WzValue, path: &[&str]) -> bool {
    if path.len() < 2 {
        return false;
    }
    match nav(root, &path[..path.len() - 1]) {
        Some(WzValue::Sub(ch)) => ch.iter().any(|(n, v)| {
            n == "blend"
                && matches!(v, WzValue::Int(1))
        }),
        _ => false,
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
fn write_png(path: &str, w: u32, h: u32, rgba: &[u8]) {
    let file = fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgba).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.len() < 2 {
        eprintln!("usage: wzui <UI.wz> <outdir>");
        std::process::exit(2);
    }
    let (wz_path, outdir) = (&args[0], &args[1]);
    fs::create_dir_all(outdir).ok();

    let mut wz = WzFile::open(wz_path).expect("open UI.wz");
    let iv = wz.detect_iv();
    let key = WzKey::new(iv, 0x40000);
    let (_, off) = wz.find_image_path(&["Login.img"], &key).expect("Login.img");
    let login = parse_image(&mut wz.reader, off, &key);
    // The mouse cursor lives in Basic.img, not Login.img - it is shared by every screen.
    let basic = wz
        .find_image_path(&["Basic.img"], &key)
        .map(|(_, o)| parse_image(&mut wz.reader, o, &key));
    let data = wz.reader.all();

    const STATES: [&str; 4] = ["normal", "mouseOver", "pressed", "disabled"];
    let p = |parts: &[&str]| -> Vec<String> { parts.iter().map(|s| s.to_string()).collect() };

    // (output name, path inside Login.img)
    // Assets that may legitimately be absent - extra animation frames, mostly. These do
    // not count as missing, so the "0 missing" check stays meaningful.
    let mut optional: Vec<(String, Vec<String>)> = Vec::new();
    let mut wanted: Vec<(String, Vec<String>)> = vec![
        ("title".into(), p(&["Title", "MSTitle"])),
        ("signboard".into(), p(&["Common", "selectWorld"])),
        ("frame".into(), p(&["Common", "frame"])),
        ("loginlocation".into(), p(&["Common", "loginlocation", "0"])),
        // World select stage: signboard, step ribbons, channel-list backdrop
        ("selectworld".into(), p(&["Common", "selectWorld"])),
        ("chbackgrn".into(), p(&["WorldSelect", "BtWorld", "chBackgrn"])),
        // Character select stage: stat panel, page arrows, new-char badge
        ("charinfo".into(), p(&["CharSelect", "charInfo"])),
        ("pagel".into(), p(&["CharSelect", "pageL", "0", "0"])),
        ("pager".into(), p(&["CharSelect", "pageR", "0", "0"])),
        ("iconnew".into(), p(&["CharSelect", "icon", "new"])),
    ];
    // Character-select effects: the ring that pulses on the ground under a character, the
    // aura that rises off the selected one, and the beam when one is chosen.
    for f in 0..8 {
        wanted.push((format!("csring_{f}"), p(&["CharSelect", "character", "0", &f.to_string()])));
    }
    wanted.push(("cshalo".into(), p(&["CharSelect", "character", "1", "0"])));
    for f in 0..6 {
        wanted.push((format!("csaura_{f}"), p(&["CharSelect", "effect", "0", &f.to_string()])));
    }
    for f in 0..5 {
        wanted.push((format!("csbeam_{f}"), p(&["CharSelect", "effect", "1", &f.to_string()])));
    }
    // The login screen's slow additive light shafts - six independent sets.
    for set in 0..6 {
        for f in 0..3 {
            wanted.push((
                format!("titlefx_{set}_{f}"),
                p(&["Title", "effect", &set.to_string(), &f.to_string()]),
            ));
        }
    }
    // The "Save login ID" tick.
    for f in 0..2 {
        wanted.push((format!("check_{f}"), p(&["Title", "check", &f.to_string()])));
    }

    // Scroll unroll / roll-up animations. The world-select parchment and the character-select
    // panel are not static art: they physically unfurl when a screen opens and roll back up
    // when it closes. Set 0 unrolls and set 1 rolls up; character select has a second, taller
    // pair (sets 2 and 3).
    for (set, tag) in [("0", "wsopen"), ("1", "wsclose")] {
        for f in 0..4 {
            wanted.push((
                format!("scroll_{tag}_{f}"),
                p(&["WorldSelect", "scroll", set, &f.to_string()]),
            ));
        }
    }
    for (set, tag) in [("0", "csopen"), ("1", "csclose")] {
        for f in 0..4 {
            wanted.push((
                format!("scroll_{tag}_{f}"),
                p(&["CharSelect", "scroll", set, &f.to_string()]),
            ));
        }
    }

    for i in 1..=5 {
        wanted.push((format!("step_{i}"), p(&["Common", "step", &i.to_string()])));
    }
    // Name tag is a 3-slice: left cap, stretchable middle, right cap
    for i in 0..3 {
        wanted.push((format!("nametag_{i}"), p(&["CharSelect", "nameTag", "0", &i.to_string()])));
    }
    for i in 0..5 {
        wanted.push((format!("iconjob_{i}"), p(&["CharSelect", "icon", "job", &i.to_string()])));
    }

    // Buttons: each has normal/mouseOver/pressed/disabled -> frame "0"
    // (CharSelect's BtNew is emitted as `btcharnew` so it does not collide with the
    //  login screen's BtNew, which is the Register button.)
    let buttons: [(&str, &[&str]); 17] = [
        ("btlogin", &["Title", "BtLogin"]),
        ("btquit", &["Title", "BtQuit"]),
        ("btnew", &["Title", "BtNew"]),
        ("btstart", &["Common", "BtStart"]),
        ("btexit", &["Common", "BtExit"]),
        ("btwselect", &["Common", "BtWselect"]),
        ("btidsave", &["Title", "BtLoginIDSave"]),
        ("btidlost", &["Title", "BtLoginIDLost"]),
        ("btpwlost", &["Title", "BtPasswdLost"]),
        ("bthomepage", &["Title", "BtHomePage"]),
        ("btstart2", &["Common", "BtStart2"]),
        ("btgoworld", &["WorldSelect", "BtGoworld"]),
        ("btviewall", &["WorldSelect", "BtViewAll"]),
        ("btviewchoice", &["WorldSelect", "BtViewChoice"]),
        ("btselect", &["CharSelect", "BtSelect"]),
        ("btcharnew", &["CharSelect", "BtNew"]),
        ("btdelete", &["CharSelect", "BtDelete"]),
    ];
    for (name, base) in buttons {
        for state in STATES {
            let mut path: Vec<&str> = base.to_vec();
            path.push(state);
            wanted.push((format!("{name}_{state}"), p(&path)));
            // Button states are often ANIMATIONS, not stills - "Enter Channel" pulses on a
            // 80/100/100/2000ms cycle and the world ribbons bounce on hover. Frame 0 keeps the
            // plain `<name>_<state>` name so nothing breaks; the rest are numbered and
            // optional, since most states really are a single frame.
            for f in 1..6 {
                let mut fp: Vec<&str> = base.to_vec();
                fp.push(state);
                let mut path = p(&fp);
                path.push(f.to_string());
                optional.push((format!("{name}_{state}_{f}"), path));
            }
        }
    }

    // The selected-channel marker, which grows into place, and the event badge that bobs.
    for f in 0..4 {
        optional.push((
            format!("chselect_{f}"),
            p(&["WorldSelect", "channel", "chSelect", &f.to_string()]),
        ));
    }
    for f in 0..12 {
        optional.push((
            format!("chevent_{f}"),
            p(&["WorldSelect", "channel", "chEvent", &f.to_string()]),
        ));
    }
    optional.push(("chgauge".into(), p(&["WorldSelect", "channel", "chgauge"])));

    // World name plates and world buttons - counts vary by version, so enumerate the
    // nodes actually present (world/ is flat canvases, BtWorld/ holds a folder per world).
    for n in names(&login, &["WorldSelect", "world"], false) {
        wanted.push((format!("world_{n}"), p(&["WorldSelect", "world", &n])));
    }
    for n in names(&login, &["WorldSelect", "BtWorld"], true) {
        for state in STATES {
            wanted.push((
                format!("btworld_{n}_{state}"),
                p(&["WorldSelect", "BtWorld", &n, state]),
            ));
        }
    }
    // channel/ also carries chSelect / chgauge / chEvent - keep only the numbered channels
    for n in names(&login, &["WorldSelect", "channel"], true) {
        if !n.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        for state in ["normal", "disabled"] {
            wanted.push((
                format!("channel_{n}_{state}"),
                p(&["WorldSelect", "channel", &n, state]),
            ));
        }
    }

    let mut manifest = String::new();
    let (mut ok, mut miss) = (0, 0);
    for (name, path) in wanted.iter().chain(optional.iter()) {
        let is_optional = !wanted.iter().any(|(n, _)| n == name);
        let path: Vec<&str> = path.iter().map(|s| s.as_str()).collect();
        match canvas_flex(&login, &path) {
            Some(c) => match decode_canvas(data, c, &key) {
                Some((w, h, rgba)) => {
                    let (ox, oy) = origin(c);
                    write_png(&format!("{}/{}.png", outdir, name), w, h, &rgba);
                    // Columns after the origin carry the animation timing the WZ specifies, so
                    // the client no longer has to hardcode delay tables. -1 means absent, which
                    // for `delay` marks a resting frame that holds rather than advancing.
                    let delay = cint(c, "delay").unwrap_or(-1);
                    let a0 = cint(c, "a0").unwrap_or(-1);
                    let a1 = cint(c, "a1").unwrap_or(-1);
                    let blend = i32::from(parent_blend(&login, &path));
                    manifest +=
                        &format!("{name} {w} {h} {ox} {oy} {delay} {a0} {a1} {blend}\n");
                    ok += 1;
                }
                None => {
                    eprintln!("decode failed: {name}");
                    miss += 1;
                }
            },
            None => {
                if !is_optional {
                    eprintln!("not found: {name} ({})", path.join("/"));
                    miss += 1;
                }
            }
        }
    }
    // ---- cursor (Basic.img) ----
    // MapleStory draws its own pointer, so the page hides the system one and blits this.
    // State 0 is the resting glove; state 2 is the animated "this is clickable" hand.
    if let Some(basic) = &basic {
        let mut cursors: Vec<(String, Vec<String>)> = vec![(
            "cursor".into(),
            ["Cursor", "0", "0"].iter().map(|s| s.to_string()).collect(),
        )];
        for f in 0..8 {
            cursors.push((
                format!("cursor_over_{f}"),
                ["Cursor", "2", &f.to_string()].iter().map(|s| s.to_string()).collect(),
            ));
        }
        for (name, path) in &cursors {
            let path: Vec<&str> = path.iter().map(|s| s.as_str()).collect();
            if let Some(c) = canvas_flex(basic, &path) {
                if let Some((w, h, rgba)) = decode_canvas(data, c, &key) {
                    let (ox, oy) = origin(c);
                    let delay = cint(c, "delay").unwrap_or(-1);
                    write_png(&format!("{}/{}.png", outdir, name), w, h, &rgba);
                    manifest += &format!("{name} {w} {h} {ox} {oy} {delay} -1 -1 0
");
                    ok += 1;
                }
            }
        }
    }

    fs::write(format!("{}/ui.txt", outdir), manifest).unwrap();
    println!("wrote {ok} assets ({miss} missing, optional frames skipped silently) + ui.txt to {outdir}");
}
