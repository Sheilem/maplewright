//! Static file server + on-demand character asset renderer.
//!
//! The browser client cannot ship every possible character look baked into the wasm - the point
//! of a real client is that it draws whatever the server says a character looks like. So looks
//! are rendered here, on demand, straight out of Character.wz, and cached to disk.
//!
//!   assetd [port] [webroot] [Character.wz] [Base.wz] [cachedir]
//!   defaults: 8080  crates/web/dist  <wz beside the server>  .cache
//!
//! Routes:
//!   GET /<anything>                      -> static file from webroot (index.html for /)
//!   GET /char/<spec>/index.txt           -> animation manifest: `stance frame delay file fx fy`
//!   GET /char/<spec>/<name>.png          -> one composited frame
//!   GET /mob/<id>/index.txt              -> same manifest shape, for a Mob.wz monster
//!   GET /mob/<id>/<name>.png             -> one mob frame
//!
//! `<spec>` is `skin-face-hair-equip.equip.equip` (equips dot-separated, may be empty), e.g.
//!   /char/0-20000-30030-1041006.1061028.1072001/index.txt
//! Anything else in the path is rejected, so the spec can never escape the cache directory.

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use wz::mob::{self, Mobs};
use wz::paperdoll::{Doll, Look};

/// Stances baked for every look. These are the keys the client animates by, matching what
/// `wzchar` writes; the renderer still picks the *2 art for two-handed weapons behind them.
const STANCES: [&str; 5] = ["stand1", "walk1", "jump", "prone", "alert"];

fn mime(path: &str) -> &'static str {
    match path.rsplit('.').next().unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "png" => "image/png",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn respond(s: &mut TcpStream, code: &str, ctype: &str, body: &[u8]) {
    // no-store keeps a stale wasm from surviving a rebuild, which costs a lot of confused
    // debugging for no benefit on a local dev server.
    let head = format!(
        "HTTP/1.1 {code}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = s.write_all(head.as_bytes());
    let _ = s.write_all(body);
    let _ = s.flush();
}

fn not_found(s: &mut TcpStream, what: &str) {
    respond(s, "404 Not Found", "text/plain; charset=utf-8", format!("not found: {what}\n").as_bytes());
}

/// A look spec is `skin-face-hair-equips`, with equips dot-separated. Returns `None` unless the
/// whole string is digits, '-' and '.', which is what keeps it safe to use as a directory name.
fn parse_spec(spec: &str) -> Option<Look> {
    if spec.is_empty() || !spec.chars().all(|c| c.is_ascii_digit() || c == '-' || c == '.') {
        return None;
    }
    let mut it = spec.split('-');
    let look = Look {
        skin: it.next()?.parse().ok()?,
        face: it.next()?.parse().ok()?,
        hair: it.next()?.parse().ok()?,
        equips: match it.next() {
            None | Some("") => Vec::new(),
            Some(list) => list.split('.').filter_map(|s| s.parse().ok()).collect(),
        },
    };
    if it.next().is_some() {
        return None; // trailing junk
    }
    Some(look)
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> std::io::Result<()> {
    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(rgba).map_err(std::io::Error::other)
}

/// Render every stance of a look into `dir`, writing `index.txt` last so a half-written cache
/// entry is never mistaken for a complete one.
fn build_look(doll: &Arc<Mutex<Doll>>, look: &Look, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut manifest = String::new();
    let mut guard = doll.lock().map_err(|_| "asset renderer panicked earlier".to_string())?;
    for st in STANCES {
        // The renderer picks the *1 or *2 art; the published key stays the same either way.
        let real = match st {
            "stand1" => look.stand(),
            "walk1" => look.walk(),
            other => other,
        };
        for (i, f) in guard.render_stance(look, real).iter().enumerate() {
            let file = format!("{st}_{i}.png");
            write_png(&dir.join(&file), f.w as u32, f.h as u32, &f.rgba).map_err(|e| e.to_string())?;
            manifest += &format!("{} {} {} {} {} {}\n", st, i, f.delay, file, f.footx, f.footy);
        }
    }
    if manifest.is_empty() {
        return Err("renderer produced no frames".into());
    }
    std::fs::write(dir.join("index.txt"), manifest).map_err(|e| e.to_string())
}

struct Cfg {
    webroot: PathBuf,
    cache: PathBuf,
    doll: Arc<Mutex<Doll>>,
    mobs: Arc<Mutex<Mobs>>,
}

/// Render every stance of a mob into `dir`. Same manifest shape as a character look, so the
/// client parses both with one loader; for a mob the "foot" columns are its origin, which is
/// where the sprite touches the ground.
fn build_mob(mobs: &Arc<Mutex<Mobs>>, id: i32, dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut guard = mobs.lock().map_err(|_| "mob loader panicked earlier".to_string())?;
    if !guard.has(id) {
        return Err(format!("mob {id} is not in Mob.wz"));
    }
    let mut manifest = String::new();
    for st in mob::STANCES {
        for (i, f) in guard.stance(id, st).iter().enumerate() {
            let file = format!("{st}_{i}.png");
            write_png(&dir.join(&file), f.w as u32, f.h as u32, &f.rgba).map_err(|e| e.to_string())?;
            manifest += &format!("{} {} {} {} {} {}
", st, i, f.delay, file, f.originx, f.originy);
        }
    }
    if manifest.is_empty() {
        return Err(format!("mob {id} produced no frames"));
    }
    std::fs::write(dir.join("index.txt"), manifest).map_err(|e| e.to_string())
}

fn serve_mob(s: &mut TcpStream, cfg: &Cfg, rest: &str) {
    let mut parts = rest.splitn(2, '/');
    let (Some(idstr), Some(file)) = (parts.next(), parts.next()) else {
        return not_found(s, rest);
    };
    // Digits only, so the id can never escape the cache directory.
    if idstr.is_empty() || !idstr.chars().all(|c| c.is_ascii_digit()) {
        return respond(s, "400 Bad Request", "text/plain; charset=utf-8", b"bad mob id
");
    }
    let Ok(id) = idstr.parse::<i32>() else {
        return respond(s, "400 Bad Request", "text/plain; charset=utf-8", b"bad mob id
");
    };
    let ok_file = file == "index.txt"
        || (file.ends_with(".png") && file.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.'));
    if !ok_file {
        return not_found(s, file);
    }
    let dir = cfg.cache.join("mob").join(idstr);
    if !dir.join("index.txt").exists() {
        if let Err(e) = build_mob(&cfg.mobs, id, &dir) {
            eprintln!("[assetd] mob {id}: {e}");
            return not_found(s, &e);
        }
        println!("[assetd] rendered mob {id}");
    }
    match std::fs::read(dir.join(file)) {
        Ok(b) => respond(s, "200 OK", mime(file), &b),
        Err(_) => not_found(s, file),
    }
}

fn serve_char(s: &mut TcpStream, cfg: &Cfg, rest: &str) {
    // rest = "<spec>/<file>"
    let mut parts = rest.splitn(2, '/');
    let (Some(spec), Some(file)) = (parts.next(), parts.next()) else {
        return not_found(s, rest);
    };
    let Some(look) = parse_spec(spec) else {
        return respond(s, "400 Bad Request", "text/plain; charset=utf-8", b"bad look spec\n");
    };
    // The file name is generated by us, so restrict it to what we generate.
    let ok_file = file == "index.txt"
        || (file.ends_with(".png") && file.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.'));
    if !ok_file {
        return not_found(s, file);
    }

    let dir = cfg.cache.join("char").join(spec);
    if !dir.join("index.txt").exists() {
        if let Err(e) = build_look(&cfg.doll, &look, &dir) {
            eprintln!("[assetd] render {spec} failed: {e}");
            return respond(s, "500 Internal Server Error", "text/plain; charset=utf-8", e.as_bytes());
        }
        println!("[assetd] rendered look {spec}");
    }
    match std::fs::read(dir.join(file)) {
        Ok(b) => respond(s, "200 OK", mime(file), &b),
        Err(_) => not_found(s, file),
    }
}

fn serve_static(s: &mut TcpStream, cfg: &Cfg, path: &str) {
    let rel = if path == "/" { "index.html" } else { path.trim_start_matches('/') };
    // Reject anything that could climb out of the web root.
    if rel.contains("..") || rel.contains('\\') || rel.starts_with('/') {
        return not_found(s, rel);
    }
    let full = cfg.webroot.join(rel);
    match std::fs::read(&full) {
        Ok(b) => respond(s, "200 OK", mime(rel), &b),
        Err(_) => not_found(s, rel),
    }
}

fn handle(mut s: TcpStream, cfg: &Cfg) {
    let mut line = String::new();
    {
        let mut r = BufReader::new(match s.try_clone() {
            Ok(c) => c,
            Err(_) => return,
        });
        if r.read_line(&mut line).is_err() {
            return;
        }
        // Drain the rest of the request headers so the client is not left writing into a
        // socket nobody is reading.
        let mut h = String::new();
        while r.read_line(&mut h).map(|n| n > 0).unwrap_or(false) {
            if h == "\r\n" || h == "\n" {
                break;
            }
            h.clear();
        }
    }
    let mut it = line.split_whitespace();
    let (method, target) = (it.next().unwrap_or(""), it.next().unwrap_or("/"));
    if method != "GET" {
        return respond(&mut s, "405 Method Not Allowed", "text/plain; charset=utf-8", b"GET only\n");
    }
    let path = target.split('?').next().unwrap_or("/");
    if let Some(rest) = path.strip_prefix("/char/") {
        serve_char(&mut s, cfg, rest)
    } else if let Some(rest) = path.strip_prefix("/mob/") {
        serve_mob(&mut s, cfg, rest)
    } else {
        serve_static(&mut s, cfg, path)
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let port: u16 = a.first().and_then(|s| s.parse().ok()).unwrap_or(8080);
    let webroot = PathBuf::from(a.get(1).cloned().unwrap_or_else(|| "crates/web/dist".into()));
    // Point these at your own WZ files (see docs/ASSETS.md). Required - there is no default.
    let (char_wz, base_wz) = match (a.get(2), a.get(3)) {
        (Some(c), Some(b)) => (c.clone(), b.clone()),
        _ => {
            eprintln!("usage: assetd [port] [webroot] <Character.wz> <Base.wz> [cache dir]");
            eprintln!("  Character.wz and Base.wz are your own v83 WZ files; Mob.wz must sit beside Character.wz.");
            std::process::exit(2);
        }
    };
    // Mob.wz sits beside Character.wz.
    let mob_wz = char_wz.replace("Character.wz", "Mob.wz");
    let cache = PathBuf::from(a.get(4).cloned().unwrap_or_else(|| ".cache".into()));

    if !webroot.join("index.html").exists() {
        eprintln!("[assetd] warning: {} has no index.html", webroot.display());
    }
    println!("[assetd] opening {char_wz} ...");
    let doll = match Doll::open(&char_wz, &base_wz) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[assetd] {e}");
            std::process::exit(1);
        }
    };
    println!("[assetd] zmap loaded ({} layers)", doll.zmap_len());
    let mobs = match Mobs::open(&mob_wz) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("[assetd] {e}");
            std::process::exit(1);
        }
    };
    let cfg = Arc::new(Cfg {
        webroot,
        cache,
        doll: Arc::new(Mutex::new(doll)),
        mobs: Arc::new(Mutex::new(mobs)),
    });

    let l = match TcpListener::bind(("0.0.0.0", port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[assetd] bind :{port}: {e}");
            std::process::exit(1);
        }
    };
    println!("[assetd] serving {} on http://127.0.0.1:{port}", cfg.webroot.display());
    println!("[assetd] character looks at /char/<skin>-<face>-<hair>-<equips>/index.txt");
    println!("[assetd] monsters at /mob/<id>/index.txt");
    for conn in l.incoming() {
        let Ok(conn) = conn else { continue };
        let cfg = Arc::clone(&cfg);
        std::thread::spawn(move || handle(conn, &cfg));
    }
}

#[cfg(test)]
mod tests {
    use super::parse_spec;

    #[test]
    fn spec_parses_and_rejects() {
        let l = parse_spec("0-20000-30030-1041006.1061028").expect("valid spec");
        assert_eq!((l.skin, l.face, l.hair), (0, 20000, 30030));
        assert_eq!(l.equips, vec![1041006, 1061028]);

        assert!(parse_spec("0-20000-30030-").expect("empty equips ok").equips.is_empty());
        // Anything that could be used to walk out of the cache directory must be refused.
        assert!(parse_spec("../etc").is_none());
        assert!(parse_spec("0-20000-30030-1/2").is_none());
        assert!(parse_spec("0-20000").is_none());
        assert!(parse_spec("0-20000-30030-1-9").is_none());
    }
}
