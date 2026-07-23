//! Walk the entire v83 front-end flow against a live server, headless:
//!   login -> world list -> character list -> character select (-> channel migration)
//!
//! This proves the M3 protocol path before any UI is built on top of it, and it is also the
//! ground-truth check for `net::proto`: the structured parsers are exercised against a real
//! server here, so a layout mistake shows up as nonsense values rather than passing quietly.
//!
//!   netflow [addr] [user] [pass]     (default 127.0.0.1:8500 admin admin)

use net::proto::{self, op, Reader};
use net::tcp::Conn;

/// Read packets until one of `wanted` arrives, skipping informational chatter
/// (PING 0x11, LAST_CONNECTED_WORLD 0x1A, RECOMMENDED_WORLD_MESSAGE 0x1B, CHECK_CRC 0x19).
fn read_until(c: &mut Conn, wanted: &[u16], max: usize) -> Option<(u16, Vec<u8>)> {
    const SKIP: [u16; 4] = [0x11, 0x1A, 0x1B, 0x19];
    for _ in 0..max {
        match c.read_packet() {
            Ok((op, body)) => {
                if wanted.contains(&op) {
                    return Some((op, body));
                }
                if !SKIP.contains(&op) {
                    println!("[..]  (skipping unexpected opcode 0x{op:02x}, {} bytes)", body.len());
                }
            }
            Err(e) => {
                println!("[FAIL] read: {e}");
                return None;
            }
        }
    }
    None
}

/// Sanity-check a decoded field. A layout slip usually shows up as an absurd number long before
/// it shows up as a crash, so assert the ranges the server can actually produce.
fn check(label: &str, ok: bool, fails: &mut usize) {
    if ok {
        println!("        [ok] {label}");
    } else {
        println!("        [FAIL] {label}");
        *fails += 1;
    }
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let addr = a.first().cloned().unwrap_or_else(|| "127.0.0.1:8500".into());
    let user = a.get(1).cloned().unwrap_or_else(|| "admin".into());
    let pass = a.get(2).cloned().unwrap_or_else(|| "admin".into());
    let mut fails = 0usize;

    let mut c = match Conn::connect(&addr, true) {
        Ok(c) => c,
        Err(e) => {
            println!("[FAIL] connect {addr}: {e}");
            std::process::exit(1);
        }
    };
    println!("[ok]  handshake  v{} patch {:?}", c.handshake.version, c.handshake.patch);

    // ---- 1. login ----
    c.send_packet(op::LOGIN_PASSWORD, &proto::req_login(&user, &pass)).expect("send login");
    let mut logged_in = false;
    for _ in 0..4 {
        match c.read_packet() {
            Ok((op::LOGIN_STATUS, body)) => {
                let status = Reader::new(&body).u8();
                if status == 0 {
                    logged_in = true;
                    println!("[ok]  login      SUCCESS as {user}");
                } else {
                    println!("[FAIL] login     rejected, status {status}");
                }
                break;
            }
            Ok((op::PING, _)) => continue,
            Ok((op, _)) => {
                println!("[..]  login      unexpected opcode 0x{op:02x}");
                break;
            }
            Err(e) => {
                println!("[FAIL] login     {e}");
                std::process::exit(1);
            }
        }
    }
    if !logged_in {
        std::process::exit(1);
    }

    // ---- 2. world list ----
    c.send_packet(op::SERVERLIST_REQ, &[]).expect("send serverlist req");
    let mut worlds: Vec<proto::World> = Vec::new();
    while let Some((_, body)) = read_until(&mut c, &[op::SERVERLIST], 12) {
        match proto::parse_world(&body) {
            None => break, // 0xFF end-of-list
            Some(w) => worlds.push(w),
        }
    }
    if worlds.is_empty() {
        println!("[FAIL] worldlist no worlds returned");
        std::process::exit(1);
    }
    for w in &worlds {
        println!(
            "[ok]  world      id {} \"{}\" flag {} msg {:?}, {} channel(s)",
            w.id,
            w.name,
            w.flag,
            w.event_msg,
            w.channels.len()
        );
        for ch in w.channels.iter().take(3) {
            println!("        - ch {} \"{}\" capacity {}", ch.id, ch.name, ch.capacity);
        }
        check(
            "channel ids are 0-based and sequential",
            w.channels.iter().enumerate().all(|(i, c)| c.id as usize == i),
            &mut fails,
        );
        check(
            "channel names carry the world name",
            w.channels.iter().all(|c| c.name.starts_with(&w.name)),
            &mut fails,
        );
    }

    // ---- 3. character list (world 0, channel 0) ----
    c.send_packet(op::CHARLIST_REQ, &proto::req_charlist(0, 0)).expect("send charlist req");
    let list = match read_until(&mut c, &[op::CHARLIST], 8) {
        Some((_, body)) => proto::parse_charlist(&body),
        None => {
            println!("[FAIL] charlist  no CHARLIST packet");
            std::process::exit(1);
        }
    };
    println!(
        "[ok]  charlist   status {}, {} character(s), pic {}, {} slot(s)",
        list.status,
        list.chars.len(),
        list.pic,
        list.slots
    );
    for ch in &list.chars {
        println!(
            "        - id {} \"{}\" lv{} job {} map {} | str {} dex {} int {} luk {} | hp {}/{} mp {}/{}",
            ch.id, ch.name, ch.level, ch.job, ch.map_id, ch.str_, ch.dex, ch.int_, ch.luk, ch.hp, ch.max_hp, ch.mp, ch.max_mp
        );
        println!(
            "          look: gender {} skin {} face {} hair {} | equips {:?} | cash weapon {}",
            ch.look.gender, ch.look.skin, ch.look.face, ch.look.hair, ch.look.equips, ch.look.cash_weapon
        );
        // A mis-parse produces values outside the game's own ranges, so these catch it.
        check("level in 1..=200", (1..=200).contains(&ch.level), &mut fails);
        check("job is a real v83 job id", ch.job <= 2218, &mut fails);
        check("hp <= maxhp and maxhp > 0", ch.max_hp > 0 && ch.hp <= ch.max_hp, &mut fails);
        check(
            "stats are sane (each <= 30000)",
            [ch.str_, ch.dex, ch.int_, ch.luk].iter().all(|&v| v <= 30000),
            &mut fails,
        );
        check("skin in 0..=9", ch.look.skin <= 9, &mut fails);
        check("face/hair are real item ids", ch.look.face >= 20000 && ch.look.hair >= 30000, &mut fails);
        check("equip slots are all < 100", ch.look.equips.iter().all(|(s, _)| *s < 100), &mut fails);
        check(
            "equip item ids look like equips (1xxxxxx)",
            ch.look.equips.iter().all(|(_, i)| *i >= 1_000_000 && *i < 2_000_000),
            &mut fails,
        );
        check("map id is plausible", ch.map_id >= 0 && ch.map_id < 1_000_000_000, &mut fails);
        check("name is non-empty ascii", !ch.name.is_empty() && ch.name.is_ascii(), &mut fails);
    }
    // The trailing fields decode correctly only if EVERY char entry consumed exactly the right
    // number of bytes, so this is the strongest single check that the layout is right.
    check("trailing slot count is sane (1..=15)", (1..=15).contains(&list.slots), &mut fails);
    check("pic flag in 0..=2", list.pic <= 2, &mut fails);

    // ---- 4. select a character -> expect channel migration (SERVER_IP 0x0C) ----
    let Some(first) = list.chars.first() else {
        println!("[..]  select     no characters on this account - create one to continue");
        std::process::exit(if fails == 0 { 0 } else { 1 });
    };
    c.send_packet(op::CHAR_SELECT, &proto::req_char_select(first.id)).expect("send char select");
    let Some((_, body)) = read_until(&mut c, &[op::SERVER_IP], 8) else {
        println!("[FAIL] select    no SERVER_IP packet");
        std::process::exit(1);
    };
    let Some(mig) = proto::parse_migration(&body) else {
        println!("[FAIL] select    malformed SERVER_IP");
        std::process::exit(1);
    };
    println!("[ok]  migrate    \"{}\" -> channel {} (charId {})", first.name, mig.addr(), mig.char_id);
    check("migration charId matches the selected character", mig.char_id == first.id, &mut fails);

    // ---- 5. connect to the CHANNEL server and actually spawn in-game ----
    println!("[..]  channel    connecting to {} ...", mig.addr());
    let mut ch = match Conn::connect(&mig.addr(), true) {
        Ok(ch) => ch,
        Err(e) => {
            println!("[FAIL] channel   {e}");
            std::process::exit(1);
        }
    };
    println!("[ok]  handshake  channel v{}", ch.handshake.version);
    ch.send_packet(op::PLAYER_LOGGEDIN, &mig.char_id.to_le_bytes()).expect("send player_loggedin");
    match read_until(&mut ch, &[op::SET_FIELD], 10) {
        Some((_, spawn)) => {
            println!("[ok]  SPAWNED    SET_FIELD received: {} bytes", spawn.len());
            match proto::parse_set_field(&spawn) {
                None => {
                    println!("[FAIL] spawn     SET_FIELD too short to parse");
                    fails += 1;
                }
                Some(sf) => {
                    println!(
                        "        channel {} | \"{}\" lv{} map {} spawnpoint {}",
                        sf.channel, sf.chr.name, sf.chr.level, sf.chr.map_id, sf.chr.spawnpoint
                    );
                    // Cross-check against the character list: the same character, the same map.
                    check("SET_FIELD name matches the selected character", sf.chr.name == first.name, &mut fails);
                    check("SET_FIELD map matches the character list", sf.chr.map_id == first.map_id, &mut fails);
                    check("SET_FIELD level matches the character list", sf.chr.level == first.level, &mut fails);
                }
            }
        }
        None => {
            println!("[FAIL] spawn     no SET_FIELD packet");
            fails += 1;
        }
    }

    if fails == 0 {
        println!("\nIN GAME. Full path: login -> world -> charlist -> select -> channel -> spawn.");
        println!("All decoded fields passed their range checks - net::proto matches the live server.");
    } else {
        println!("\n{fails} check(s) FAILED - net::proto does not match the live server.");
        std::process::exit(1);
    }
}
