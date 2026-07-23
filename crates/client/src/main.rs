//! Native shell: file I/O + a minifb window, driving the platform-free core in lib.rs.
//! Runs the real front end (login screen -> in game), and performs the actual v83 network
//! login through `net`'s TCP transport.
//!
//!   client [foreground.png map.fh bgdir chardir] [--shot out.png] [--game]
//!
//! Defaults to the bundled assets, so plain `cargo run -p client --release` works.
//! `--game` skips the login screen and goes straight to the map (handy while iterating physics).

use client::ui::{LoginAction, LoginScreen, UiAssets};
use client::{decode_png, Game, VH, VW};
use std::cell::RefCell;
use std::fs;
use std::io::BufWriter;
use std::rc::Rc;

// Load every image referenced in a manifest (column `name_col`), decoded to RGBA.
fn load_imgs(dir: &str, manifest: &str, skip_first: bool, name_col: usize) -> Vec<(String, i32, i32, Vec<u8>)> {
    let mut out = Vec::new();
    let start = if skip_first { 1 } else { 0 };
    for l in manifest.lines().skip(start) {
        let cols: Vec<&str> = l.split_whitespace().collect();
        let name = match cols.get(name_col) {
            Some(n) => *n,
            None => continue,
        };
        if let Ok(bytes) = fs::read(format!("{}/{}", dir, name)) {
            let (w, h, rgba) = decode_png(&bytes);
            out.push((name.to_string(), w, h, rgba));
        }
    }
    out
}

/// Load every UI sprite in `dir`.
///
/// The directory is scanned rather than driven off `ui.txt`, because `wzui` regenerates that
/// manifest from the WZ and would drop assets built by other tools - the login scenery comes
/// from the map renderer, and losing it silently turns the whole screen black.
fn load_ui(dir: &str) -> Vec<(String, i32, i32, Vec<u8>)> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else { return out };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".png") {
            continue;
        }
        if let Ok(bytes) = fs::read(e.path()) {
            let (w, h, rgba) = decode_png(&bytes);
            out.push((name, w, h, rgba));
        }
    }
    out
}

/// Perform the real v83 login against the server. Returns Ok(message) or Err(message).
fn do_login(addr: &str, user: &str, pass: &str) -> Result<String, String> {
    use net::tcp::Conn;
    let mut c = Conn::connect(addr, true).map_err(|e| format!("connect failed: {e}"))?;
    let mut payload = Vec::new();
    for s in [user, pass] {
        payload.extend_from_slice(&(s.len() as u16).to_le_bytes());
        payload.extend_from_slice(s.as_bytes());
    }
    payload.extend_from_slice(&[0u8; 6]); // Cosmic skips 6
    payload.extend_from_slice(&[0u8; 4]); // hwid
    c.send_packet(0x01, &payload).map_err(|e| format!("send failed: {e}"))?;
    for _ in 0..6 {
        match c.read_packet() {
            Ok((0x00, body)) if !body.is_empty() => {
                return if body[0] == 0 {
                    Ok(format!("Welcome, {user}!"))
                } else {
                    Err(format!("login rejected (status {})", body[0]))
                };
            }
            Ok(_) => continue, // ping / informational
            Err(e) => return Err(format!("no response: {e}")),
        }
    }
    Err("no login response".into())
}

/// Map a minifb Key to a character. minifb's `add_char` input callback does not fire
/// reliably on Windows, so typing is driven from the key state directly.
fn key_char(k: minifb::Key, shift: bool) -> Option<char> {
    use minifb::Key::*;
    let c = match k {
        A => 'a', B => 'b', C => 'c', D => 'd', E => 'e', F => 'f', G => 'g', H => 'h',
        I => 'i', J => 'j', K => 'k', L => 'l', M => 'm', N => 'n', O => 'o', P => 'p',
        Q => 'q', R => 'r', S => 's', T => 't', U => 'u', V => 'v', W => 'w', X => 'x',
        Y => 'y', Z => 'z',
        Key0 => '0', Key1 => '1', Key2 => '2', Key3 => '3', Key4 => '4',
        Key5 => '5', Key6 => '6', Key7 => '7', Key8 => '8', Key9 => '9',
        NumPad0 => '0', NumPad1 => '1', NumPad2 => '2', NumPad3 => '3', NumPad4 => '4',
        NumPad5 => '5', NumPad6 => '6', NumPad7 => '7', NumPad8 => '8', NumPad9 => '9',
        Minus => '-', Period => '.', Space => ' ',
        _ => return None,
    };
    Some(if shift { c.to_ascii_uppercase() } else { c })
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let explicit = args.len() >= 5 && !args[1].starts_with("--");
    let (fgp, fhp, bgdir, chardir) = if explicit {
        (args[1].clone(), args[2].clone(), args[3].clone(), args[4].clone())
    } else {
        (
            "crates/web/assets/mushroom_fg.png".to_string(),
            "crates/web/assets/mushroom.fh".to_string(),
            "crates/web/assets".to_string(),
            "crates/web/assets/char".to_string(),
        )
    };
    let fg_png = fs::read(&fgp).unwrap_or_else(|e| panic!("read {fgp}: {e}"));
    let fh_txt = fs::read_to_string(&fhp).unwrap_or_else(|e| panic!("read {fhp}: {e}"));
    let bg_manifest = fs::read_to_string(format!("{}/bg.txt", bgdir)).unwrap_or_default();
    let bg_imgs = load_imgs(&bgdir, &bg_manifest, true, 0);
    let chr_manifest = fs::read_to_string(format!("{}/char.txt", chardir)).unwrap_or_default();
    let chr_imgs = load_imgs(&chardir, &chr_manifest, false, 3);
    let mut game = Game::new(&fg_png, &fh_txt, &bg_manifest, &bg_imgs, &chr_manifest, &chr_imgs);

    // ---- headless screenshot ----
    if let Some(i) = args.iter().position(|a| a == "--shot") {
        let steps: usize = std::env::var("SHOT_STEPS").ok().and_then(|s| s.parse().ok()).unwrap_or(320);
        for s in 0..steps {
            let jump = s > 50 && s % 110 == 0;
            game.update(1.0 / 120.0, 1.0, jump, false);
        }
        game.render();
        let mut rgba = vec![0u8; VW * VH * 4];
        for (j, &p) in game.fb.iter().enumerate() {
            rgba[j * 4] = (p >> 16) as u8;
            rgba[j * 4 + 1] = (p >> 8) as u8;
            rgba[j * 4 + 2] = p as u8;
            rgba[j * 4 + 3] = 255;
        }
        let out = &args[i + 1];
        let file = fs::File::create(out).unwrap();
        let mut enc = png::Encoder::new(BufWriter::new(file), VW as u32, VH as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&rgba).unwrap();
        println!("shot -> {out}");
        return;
    }

    // ---- UI assets + screen state ----
    let uidir = "crates/web/assets/ui";
    let ui_manifest = fs::read_to_string(format!("{uidir}/ui.txt")).unwrap_or_default();
    let ui = UiAssets::new(&ui_manifest, &load_ui(uidir));
    let server = std::env::var("MAPLE_SERVER").unwrap_or_else(|_| "127.0.0.1:8500".into());
    let mut login = LoginScreen::new();
    // The native shell does not animate between screens; park the camera on the login view.
    let mut fe = client::ui::FrontEnd::new();
    fe.snap(client::ui::VIEW_LOGIN, None);

    // headless UI interaction test: simulate a click on the Log in button
    if args.iter().any(|a| a == "--testclick") {
        let mut ls = LoginScreen::new();
        ls.user = "admin".into();
        // focus switching: click each field rect and report the resulting focus
        for (px, py, what) in [(480, 400, "ID field"), (480, 430, "PW field")] {
            ls.click(&ui, px, py);
            let f = match ls.focus {
                client::ui::Field::User => "User",
                client::ui::Field::Pass => "Pass",
            };
            println!("click at ({px},{py}) [{what}] -> focus {f}");
        }
        ls.toggle_focus();
        println!("after toggle_focus -> focus {}", match ls.focus {
            client::ui::Field::User => "User",
            client::ui::Field::Pass => "Pass",
        });
        let (bw, bh) = ui.size("btlogin_normal");
        // button is placed at (FIELD_X+FIELD_W+14, USER_Y-2) = (584, 370)
        for (px, py, label) in [
            (584 + bw / 2, 370 + bh / 2, "centre of Log in"),
            (10, 10, "far away (should be None)"),
        ] {
            let act = ls.click(&ui, px, py);
            let name = match act {
                LoginAction::Submit => "Submit",
                LoginAction::Quit => "Quit",
                LoginAction::None => "None",
            };
            println!("click at ({px},{py}) [{label}] -> {name}");
        }
        return;
    }

    // headless check of the network login path + button hit rects
    if args.iter().any(|a| a == "--testlogin") {
        println!("ui assets: {}", ui.imgs.len());
        println!("btlogin_normal size: {:?}", ui.size("btlogin_normal"));
        println!("btquit_normal  size: {:?}", ui.size("btquit_normal"));
        println!("server: {server}");
        match do_login(&server, "admin", "admin") {
            Ok(m) => println!("LOGIN OK: {m}"),
            Err(e) => println!("LOGIN FAIL: {e}"),
        }
        return;
    }

    // full end-to-end: live server + baked map + real look + real monsters
    if let Some(i) = args.iter().position(|a| a == "--world") {
        let out = args.get(i + 1).cloned().unwrap_or_else(|| "world.png".into());
        let assetd = args.get(i + 2).cloned().unwrap_or_else(|| "127.0.0.1:8080".into());
        shot_world(&server, &out, &assetd);
        return;
    }

    // headless render of world select + character select, driven by live server data
    if let Some(i) = args.iter().position(|a| a == "--screens") {
        let outdir = args.get(i + 1).cloned().unwrap_or_else(|| "shots".into());
        let assetd = args.get(i + 2).cloned().unwrap_or_else(|| "127.0.0.1:8080".into());
        shot_screens(&ui, &server, &outdir, &assetd);
        return;
    }

    // headless render of the login screen (no window), for verification
    if let Some(i) = args.iter().position(|a| a == "--uishot") {
        let mut fb = vec![0u32; VW * VH];
        login.user = "admin".into();
        login.pass = "admin".into();
        login.status = "Enter your account, then press Enter".into();
        login.time = 1300.0;
        login.save_id = true;
        login.render(&mut fb, &ui, &fe, 0, 0, false);
        let mut rgba = vec![0u8; VW * VH * 4];
        for (j, &p) in fb.iter().enumerate() {
            rgba[j * 4] = (p >> 16) as u8;
            rgba[j * 4 + 1] = (p >> 8) as u8;
            rgba[j * 4 + 2] = p as u8;
            rgba[j * 4 + 3] = 255;
        }
        let out = &args[i + 1];
        let file = fs::File::create(out).unwrap();
        let mut enc = png::Encoder::new(BufWriter::new(file), VW as u32, VH as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(&rgba).unwrap();
        println!("ui shot -> {out} ({} ui assets loaded)", ui.imgs.len());
        return;
    }
    let mut in_game = args.iter().any(|a| a == "--game") || ui.imgs.is_empty();

    // ---- window ----
    use minifb::{InputCallback, Key, KeyRepeat, MouseButton, MouseMode, Window, WindowOptions};
    struct Typed(Rc<RefCell<Vec<char>>>);
    impl InputCallback for Typed {
        fn add_char(&mut self, uni: u32) {
            if let Some(c) = char::from_u32(uni) {
                self.0.borrow_mut().push(c);
            }
        }
    }
    let typed: Rc<RefCell<Vec<char>>> = Rc::new(RefCell::new(Vec::new()));

    let mut window = Window::new(
        "maple-engine - v83",
        VW,
        VH,
        WindowOptions::default(),
    )
    .expect("window");
    window.set_target_fps(60);
    window.set_input_callback(Box::new(Typed(typed.clone())));

    let mut fb = vec![0u32; VW * VH];
    let mut last = std::time::Instant::now();
    let mut prev_mouse_down = false;
    // minifb's get_keys_pressed only reports character keys reliably on Windows: Tab,
    // Backspace, arrows and Enter never show up there. Poll those with is_key_down and do
    // our own edge detection.
    let (mut p_tab, mut p_back, mut p_enter, mut p_up, mut p_dn, mut p_del) =
        (false, false, false, false, false, false);
    let mut back_held = 0.0f64;
    let mut mouse_log = 0.0f64;
    {
        let (bw, bh) = ui.size("btlogin_normal");
        println!("login button rect: x 571..{} y 393..{}", 571 + bw, 393 + bh);
    }
    println!(
        "startup: ui_assets={} in_game={} server={} (login screen {})",
        ui.imgs.len(),
        in_game,
        server,
        if in_game { "SKIPPED" } else { "shown" }
    );

    while window.is_open() && !window.is_key_down(Key::Escape) {
        let now = std::time::Instant::now();
        let dt = now.duration_since(last).as_secs_f64();
        last = now;

        if !in_game {
            // ---------- login screen ----------
            typed.borrow_mut().clear(); // callback path unused; keys are read directly
            let shift = window.is_key_down(Key::LeftShift) || window.is_key_down(Key::RightShift);
            // Characters: get_keys_pressed works for these. KeyRepeat::No = one per press.
            let pressed = window.get_keys_pressed(KeyRepeat::No);
            for k in &pressed {
                if let Some(c) = key_char(*k, shift) {
                    login.type_char(c);
                    println!("input: char '{c}'");
                }
            }
            // Special keys: manual edge detection.
            let edge = |now: bool, prev: &mut bool| -> bool {
                let fired = now && !*prev;
                *prev = now;
                fired
            };
            let d_back = window.is_key_down(Key::Backspace);
            let d_tab = window.is_key_down(Key::Tab);
            // minifb has dropped Tab/Backspace/arrows on this platform already, so try every
            // plausible confirm key and log the raw state to see which (if any) arrives.
            let raw_enter = window.is_key_down(Key::Enter);
            let raw_numenter = window.is_key_down(Key::NumPadEnter);
            let raw_space = window.is_key_down(Key::Space);
            let d_enter = raw_enter || raw_numenter;
            if raw_enter || raw_numenter || raw_space {
                println!("input: RAW enter={raw_enter} numpad={raw_numenter} space={raw_space}");
            }
            let d_up = window.is_key_down(Key::Up);
            let d_dn = window.is_key_down(Key::Down);
            let d_del = window.is_key_down(Key::Delete);

            // Backspace: fire on press, then auto-repeat after a short hold.
            if edge(d_back, &mut p_back) {
                login.backspace();
                back_held = 0.0;
                println!("input: backspace");
            } else if d_back {
                back_held += dt;
                if back_held > 0.4 {
                    back_held -= 0.06;
                    login.backspace();
                }
            } else {
                back_held = 0.0;
            }
            if edge(d_del, &mut p_del) {
                login.clear_field();
                println!("input: delete (clear field)");
            }
            if edge(d_tab, &mut p_tab) || edge(d_up, &mut p_up) || edge(d_dn, &mut p_dn) {
                login.toggle_focus();
                println!("input: focus -> {:?}", login.focus);
            }
            let enter_edge = edge(d_enter, &mut p_enter);
            let (mx, my) = window.get_mouse_pos(MouseMode::Clamp).unwrap_or((0.0, 0.0));
            let (mx, my) = (mx as i32, my as i32);
            let down = window.get_mouse_down(MouseButton::Left);
            let clicked = down && !prev_mouse_down;
            prev_mouse_down = down;
            if clicked {
                println!("input: mouse click at ({mx},{my}) -> focus {:?}", login.focus);
            }
            mouse_log += dt;
            if mouse_log > 2.0 {
                mouse_log = 0.0;
                println!("mouse state: pos=({mx},{my}) left_down={down}");
            }

            let mut action = LoginAction::None;
            if clicked {
                action = login.click(&ui, mx, my);
            }
            if enter_edge {
                println!("input: enter");
                action = LoginAction::Submit;
            }
            match action {
                LoginAction::Quit => break,
                LoginAction::Submit if !login.user.is_empty() => {
                    println!("login: submitting user={:?} to {server}", login.user);
                    login.busy = true;
                    login.render(&mut fb, &ui, &fe, mx, my, down);
                    window.update_with_buffer(&fb, VW, VH).ok();
                    match do_login(&server, &login.user.clone(), &login.pass.clone()) {
                        Ok(msg) => {
                            login.status = format!("{msg} entering world...");
                            login.busy = false;
                            login.render(&mut fb, &ui, &fe, mx, my, down);
                            window.update_with_buffer(&fb, VW, VH).ok();
                            std::thread::sleep(std::time::Duration::from_millis(700));
                            in_game = true;
                        }
                        Err(e) => {
                            login.status = e;
                            login.busy = false;
                        }
                    }
                }
                LoginAction::Submit => {
                    println!("login: submit with EMPTY user - typing not reaching the field?");
                    login.status = "Type an account name first (Tab switches field)".into();
                }
                LoginAction::None => {}
            }
            login.render(&mut fb, &ui, &fe, mx, my, down);
            window.update_with_buffer(&fb, VW, VH).unwrap();
        } else {
            // ---------- in game ----------
            let dir = if window.is_key_down(Key::Right) {
                1.0
            } else if window.is_key_down(Key::Left) {
                -1.0
            } else {
                0.0
            };
            let down_key = window.is_key_down(Key::Down);
            let jump = window.is_key_pressed(Key::LeftAlt, KeyRepeat::No)
                || window.is_key_pressed(Key::Space, KeyRepeat::No);
            game.update(dt, dir, jump, down_key);
            game.render();
            window.update_with_buffer(&game.fb, VW, VH).unwrap();
        }
    }
}

/// Minimal HTTP GET, so the native shell can pull character art from `assetd` exactly the way
/// the browser does - which makes this a real test of that contract, not a parallel path.
fn http_get(host: &str, path: &str) -> Result<Vec<u8>, String> {
    use std::io::{Read, Write};
    let mut s = std::net::TcpStream::connect(host).map_err(|e| format!("connect {host}: {e}"))?;
    let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n");
    s.write_all(req.as_bytes()).map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    s.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    let split = buf
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .ok_or_else(|| "no header terminator".to_string())?;
    let head = String::from_utf8_lossy(&buf[..split]).to_string();
    if !head.starts_with("HTTP/1.1 200") {
        return Err(head.lines().next().unwrap_or("bad status").to_string());
    }
    Ok(buf[split + 4..].to_vec())
}

/// Fetch a look's `stand` frames from assetd and decode them into core `Frame`s.
fn fetch_look(host: &str, spec: &str) -> Result<Vec<client::Frame>, String> {
    let manifest = String::from_utf8_lossy(&http_get(host, &format!("/char/{spec}/index.txt"))?).to_string();
    let mut imgs = Vec::new();
    for l in manifest.lines() {
        let cols: Vec<&str> = l.split_whitespace().collect();
        if cols.first() != Some(&"stand1") || cols.len() < 6 {
            continue;
        }
        let file = cols[3];
        let bytes = http_get(host, &format!("/char/{spec}/{file}"))?;
        let (w, h, rgba) = decode_png(&bytes);
        imgs.push((file.to_string(), w, h, rgba));
    }
    let mut by = client::parse_char(&manifest, &imgs);
    Ok(by.remove("stand1").unwrap_or_default())
}

fn save_shot(fb: &[u32], out: &str) {
    let mut rgba = vec![0u8; VW * VH * 4];
    for (j, &p) in fb.iter().enumerate() {
        rgba[j * 4] = (p >> 16) as u8;
        rgba[j * 4 + 1] = (p >> 8) as u8;
        rgba[j * 4 + 2] = p as u8;
        rgba[j * 4 + 3] = 255;
    }
    let file = fs::File::create(out).unwrap();
    let mut enc = png::Encoder::new(BufWriter::new(file), VW as u32, VH as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(&rgba).unwrap();
}

/// Render the world-select and character-select screens headlessly, driven by REAL data
/// pulled from the live server - so this checks the screens and the protocol together.
///
///   client --screens <outdir> [assetd host]
fn shot_screens(ui: &UiAssets, server: &str, outdir: &str, assetd: &str) {
    use net::proto::{self, op, Reader};
    use net::tcp::Conn;

    fs::create_dir_all(outdir).ok();
    let mut c = match Conn::connect(server, true) {
        Ok(c) => c,
        Err(e) => return println!("[FAIL] connect {server}: {e}"),
    };
    c.send_packet(op::LOGIN_PASSWORD, &proto::req_login("admin", "admin")).ok();
    let mut ok = false;
    for _ in 0..4 {
        match c.read_packet() {
            Ok((op::LOGIN_STATUS, b)) => {
                ok = Reader::new(&b).u8() == 0;
                break;
            }
            Ok(_) => continue,
            Err(e) => return println!("[FAIL] login read: {e}"),
        }
    }
    if !ok {
        return println!("[FAIL] login rejected");
    }

    // ---- world select ----
    c.send_packet(op::SERVERLIST_REQ, &[]).ok();
    let mut worlds = Vec::new();
    for _ in 0..12 {
        match c.read_packet() {
            Ok((op::SERVERLIST, b)) => match proto::parse_world(&b) {
                None => break,
                Some(w) => worlds.push(w),
            },
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    println!("worlds: {}", worlds.len());
    let rows: Vec<client::ui::WorldRow> = worlds
        .iter()
        .map(|w| client::ui::WorldRow { id: w.id, name: w.name.clone(), channels: w.channels.len() })
        .collect();
    let mut ws = client::ui::WorldSelect::new(rows);
    // The headless shot shows step two, where the channel scroll has unrolled.
    ws.stage = client::ui::WorldStage::PickChannel;
    ws.time = 400.0;
    let mut fe = client::ui::FrontEnd::new();
    fe.snap(client::ui::VIEW_WORLD, Some("scroll_wsopen"));
    fe.update(2.0, ui);
    let mut fb = vec![0u32; VW * VH];
    ws.render(&mut fb, ui, &fe, 0, 0, false);
    save_shot(&fb, &format!("{outdir}/worldselect.png"));
    println!("wrote {outdir}/worldselect.png ({} channels)", ws.channels());

    // ---- character select ----
    c.send_packet(op::CHARLIST_REQ, &proto::req_charlist(0, 0)).ok();
    let mut list = None;
    for _ in 0..8 {
        match c.read_packet() {
            Ok((op::CHARLIST, b)) => {
                list = Some(proto::parse_charlist(&b));
                break;
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    let Some(list) = list else { return println!("[FAIL] no charlist") };
    let mut rows = Vec::new();
    for ch in &list.chars {
        // The look spec is exactly what assetd expects: skin-face-hair-equips.
        let equips: Vec<String> = ch.look.equips.iter().map(|(_, id)| id.to_string()).collect();
        let spec = format!("{}-{}-{}-{}", ch.look.skin, ch.look.face, ch.look.hair, equips.join("."));
        let frames = match fetch_look(assetd, &spec) {
            Ok(f) => {
                println!("look {spec} -> {} stand frame(s)", f.len());
                f
            }
            Err(e) => {
                println!("[warn] look {spec}: {e}");
                Vec::new()
            }
        };
        rows.push(client::ui::CharRow {
            id: ch.id,
            name: ch.name.clone(),
            level: ch.level,
            job: ch.job,
            str_: ch.str_,
            dex: ch.dex,
            int_: ch.int_,
            luk: ch.luk,
            frames,
        });
    }
    let mut cs = client::ui::CharSelect::new(rows);
    cs.time = 700.0;
    let mut fe = client::ui::FrontEnd::new();
    fe.snap(client::ui::VIEW_CHAR, Some("scroll_csopen"));
    fe.update(2.0, ui);
    let mut fb = vec![0u32; VW * VH];
    cs.render(&mut fb, ui, &fe, 0, 0, false);
    save_shot(&fb, &format!("{outdir}/charselect.png"));
    println!("wrote {outdir}/charselect.png ({} character(s))", cs.chars.len());
}

/// Full end-to-end check: log in, spawn, load the server's map, the character's real look and
/// every monster the server reports, then render one frame.
///
///   client --world <out.png> [assetd host]
///
/// This is the native mirror of what the browser does, so a break shows up here first.
fn shot_world(server: &str, out: &str, assetd: &str) {
    use net::proto::{self, op, Reader};
    use net::tcp::Conn;
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    // ---- front end ----
    let mut c = match Conn::connect(server, true) {
        Ok(c) => c,
        Err(e) => return println!("[FAIL] connect {server}: {e}"),
    };
    c.send_packet(op::LOGIN_PASSWORD, &proto::req_login("admin", "admin")).ok();
    let mut ok = false;
    for _ in 0..6 {
        match c.read_packet() {
            Ok((op::LOGIN_STATUS, b)) => {
                let st = Reader::new(&b).u8();
                if st != 0 {
                    return println!("[FAIL] login rejected (status {st})");
                }
                ok = true;
                break;
            }
            Ok(_) => continue,
            Err(e) => return println!("[FAIL] login read: {e}"),
        }
    }
    if !ok {
        return println!("[FAIL] no LOGIN_STATUS");
    }
    c.send_packet(op::CHARLIST_REQ, &proto::req_charlist(0, 0)).ok();
    let mut list = None;
    for _ in 0..8 {
        match c.read_packet() {
            Ok((op::CHARLIST, b)) => {
                list = Some(proto::parse_charlist(&b));
                break;
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    let Some(list) = list else { return println!("[FAIL] no CHARLIST") };
    let Some(chr) = list.chars.first().cloned() else { return println!("[FAIL] no characters") };
    c.send_packet(op::CHAR_SELECT, &proto::req_char_select(chr.id)).ok();
    let mut mig = None;
    for _ in 0..8 {
        match c.read_packet() {
            Ok((op::SERVER_IP, b)) => {
                mig = proto::parse_migration(&b);
                break;
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    let Some(mig) = mig else { return println!("[FAIL] no SERVER_IP") };
    let mut ch = match Conn::connect(&mig.addr(), true) {
        Ok(c) => c,
        Err(e) => return println!("[FAIL] channel {e}"),
    };
    ch.send_packet(op::PLAYER_LOGGEDIN, &mig.char_id.to_le_bytes()).ok();
    let mut sf = None;
    for _ in 0..12 {
        match ch.read_packet() {
            Ok((op::SET_FIELD, b)) => {
                sf = proto::parse_set_field(&b);
                break;
            }
            Ok(_) => continue,
            Err(_) => break,
        }
    }
    let Some(sf) = sf else { return println!("[FAIL] no SET_FIELD") };
    println!("spawned \"{}\" in map {}", sf.chr.name, sf.chr.map_id);

    // ---- collect monsters for a few seconds ----
    ch.set_read_timeout(Some(Duration::from_millis(200))).ok();
    let until = Instant::now() + Duration::from_secs(6);
    let mut mobs: HashMap<i32, proto::MobSpawn> = HashMap::new();
    while Instant::now() < until {
        match ch.read_packet() {
            Ok((o, body)) => {
                if o == op::PING {
                    let _ = ch.send_packet(op::PONG, &[]);
                }
                if o == op::SPAWN_MONSTER || o == op::SPAWN_MONSTER_CONTROL {
                    if let Some(m) = proto::parse_mob_spawn(&body, o == op::SPAWN_MONSTER_CONTROL) {
                        mobs.insert(m.oid, m);
                    }
                }
                if o == op::KILL_MONSTER {
                    mobs.remove(&Reader::new(&body).i32());
                }
            }
            Err(_) => continue,
        }
    }
    println!("{} monster(s) reported", mobs.len());

    // ---- assets: the baked map, the real look, and each monster type ----
    let dir = format!("crates/web/dist/maps/{}", sf.chr.map_id);
    let (Ok(fg), Ok(fh), Ok(bgman)) = (
        fs::read(format!("{dir}/fg.png")),
        fs::read_to_string(format!("{dir}/map.fh")),
        fs::read_to_string(format!("{dir}/bg.txt")),
    ) else {
        return println!("[FAIL] map {} is not baked in {dir}", sf.chr.map_id);
    };
    let bgimgs = load_imgs(&dir, &bgman, true, 0);
    let equips: Vec<String> = chr.look.equips.iter().map(|(_, id)| id.to_string()).collect();
    let spec = format!("{}-{}-{}-{}", chr.look.skin, chr.look.face, chr.look.hair, equips.join("."));
    let (cman, cimgs) = match fetch_look_all(assetd, &spec) {
        Ok(v) => v,
        Err(e) => {
            println!("[warn] look {spec}: {e} - falling back to the bundled sprite");
            let d = "crates/web/assets/char";
            let m = fs::read_to_string(format!("{d}/char.txt")).unwrap_or_default();
            let i = load_imgs(d, &m, false, 3);
            (m, i)
        }
    };
    let mut game = Game::new(&fg, &fh, &bgman, &bgimgs, &cman, &cimgs);

    for m in mobs.values() {
        game.upsert_mob(m.oid, m.mob_id, m.x as f64, m.y as f64, m.fh);
    }
    let mut loaded = 0;
    for id in game.missing_mob_art() {
        match fetch_mob(assetd, id) {
            Ok(frames) => {
                game.add_mob_sprites(id, frames);
                loaded += 1;
            }
            Err(e) => println!("[warn] mob {id}: {e}"),
        }
    }
    println!("{} monster sprite set(s) loaded, {} mob(s) placed", loaded, game.mob_count());

    // Claim the monsters now the map is loaded, then walk the ones the server hands us. The
    // server answers each move, so counting the answers proves client-side AI end to end.
    ch.send_packet(op::PLAYER_MAP_TRANSFER, &[]).ok();
    let claim = Instant::now() + Duration::from_secs(3);
    let mut controlled = 0usize;
    while Instant::now() < claim {
        if let Ok((o, body)) = ch.read_packet() {
            if o == op::PING {
                let _ = ch.send_packet(op::PONG, &[]);
            }
            if o == op::SPAWN_MONSTER_CONTROL && body.len() > 5 {
                if let Some(m) = proto::parse_mob_spawn(&body, true) {
                    game.upsert_mob(m.oid, m.mob_id, m.x as f64, m.y as f64, m.fh);
                    game.set_mob_controlled(m.oid, true);
                    controlled += 1;
                }
            }
        }
    }
    println!("{controlled} monster(s) handed to us to move");

    let mut sent = 0usize;
    let mut acked = 0usize;
    for _ in 0..90 {
        for mv in game.step_mob_ai(1.0 / 30.0) {
            let p = proto::req_move_life(mv.oid, mv.move_id, mv.from, mv.to, mv.vx, mv.fh, mv.stance, 300);
            if ch.send_packet(op::MOVE_LIFE, &p).is_ok() {
                sent += 1;
            }
        }
        let slice = Instant::now() + Duration::from_millis(30);
        while Instant::now() < slice {
            match ch.read_packet() {
                Ok((op::MOVE_MONSTER_RESPONSE, _)) => acked += 1,
                Ok((op::PING, _)) => {
                    let _ = ch.send_packet(op::PONG, &[]);
                }
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
    println!("[mob AI] sent {sent} move(s), server acknowledged {acked}");

    // Settle the camera on the player, then draw.
    for _ in 0..120 {
        game.update(1.0 / 120.0, 0.0, false, false);
    }
    game.render();
    save_shot(&game.fb, out);
    println!("wrote {out}");
}

/// Fetch every stance of a look from assetd.
#[allow(clippy::type_complexity)]
fn fetch_look_all(host: &str, spec: &str) -> Result<(String, Vec<(String, i32, i32, Vec<u8>)>), String> {
    let manifest = String::from_utf8_lossy(&http_get(host, &format!("/char/{spec}/index.txt"))?).to_string();
    let mut imgs = Vec::new();
    for l in manifest.lines() {
        let c: Vec<&str> = l.split_whitespace().collect();
        if c.len() < 6 {
            continue;
        }
        let (w, h, rgba) = decode_png(&http_get(host, &format!("/char/{spec}/{}", c[3]))?);
        imgs.push((c[3].to_string(), w, h, rgba));
    }
    Ok((manifest, imgs))
}

/// Fetch a monster's sprite set from assetd.
fn fetch_mob(host: &str, id: i32) -> Result<std::collections::HashMap<String, Vec<client::Frame>>, String> {
    let manifest = String::from_utf8_lossy(&http_get(host, &format!("/mob/{id}/index.txt"))?).to_string();
    let mut imgs = Vec::new();
    for l in manifest.lines() {
        let c: Vec<&str> = l.split_whitespace().collect();
        if c.len() < 6 {
            continue;
        }
        let (w, h, rgba) = decode_png(&http_get(host, &format!("/mob/{id}/{}", c[3]))?);
        imgs.push((c[3].to_string(), w, h, rgba));
    }
    Ok(client::parse_char(&manifest, &imgs))
}
