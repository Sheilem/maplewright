//! Spawn into the game and report what the server actually sends, by name.
//!
//! M4 (the networked game loop) starts by knowing what already arrives rather than guessing:
//! the front-end flow ends with SET_FIELD, after which the channel server streams map state
//! continuously. This walks the full flow, then listens and tallies every opcode.
//!
//!   netgame [addr] [user] [pass] [seconds]     (default 127.0.0.1:8500 admin admin 20)
//!
//! Prints a per-opcode count with the server's own name for it, plus the first sighting's
//! payload so an unimplemented packet can be decoded from a real sample.

use net::proto::{self, op, Reader};
use net::{opcodes, tcp::Conn};
use std::collections::HashMap;
use std::time::{Duration, Instant};

fn hex(b: &[u8], max: usize) -> String {
    let n = b.len().min(max);
    let mut s: String = b[..n].iter().map(|x| format!("{x:02x} ")).collect();
    if b.len() > n {
        s.push_str("...");
    }
    s.trim_end().to_string()
}

fn read_until(c: &mut Conn, wanted: &[u16], max: usize) -> Option<(u16, Vec<u8>)> {
    for _ in 0..max {
        match c.read_packet() {
            Ok((o, b)) => {
                if wanted.contains(&o) {
                    return Some((o, b));
                }
            }
            Err(_) => return None,
        }
    }
    None
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let addr = a.first().cloned().unwrap_or_else(|| "127.0.0.1:8500".into());
    let user = a.get(1).cloned().unwrap_or_else(|| "admin".into());
    let pass = a.get(2).cloned().unwrap_or_else(|| "admin".into());
    let secs: u64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(20);

    // ---- front end, already proven by netflow; kept terse here ----
    let mut c = Conn::connect(&addr, true).expect("connect login server");
    c.send_packet(op::LOGIN_PASSWORD, &proto::req_login(&user, &pass)).unwrap();
    let (_, b) = read_until(&mut c, &[op::LOGIN_STATUS], 6).expect("LOGIN_STATUS");
    let mut status = Reader::new(&b).u8();
    // 23 = a newly auto-registered account that has not accepted the terms of service yet.
    if status == 23 {
        println!("[login] accepting terms of service for a new account");
        c.send_packet(op::ACCEPT_TOS, &[1]).unwrap();
        match read_until(&mut c, &[op::LOGIN_STATUS], 6) {
            Some((_, b2)) => status = Reader::new(&b2).u8(),
            None => {
                println!("[FAIL] no LOGIN_STATUS after accepting terms");
                std::process::exit(1);
            }
        }
    }
    if status != 0 {
        println!("[FAIL] login rejected (status {status})");
        if status == 7 {
            println!("       status 7 = already logged in; wait for the session to time out.");
        }
        std::process::exit(1);
    }
    c.send_packet(op::CHARLIST_REQ, &proto::req_charlist(0, 0)).unwrap();
    let (_, b) = read_until(&mut c, &[op::CHARLIST], 8).expect("CHARLIST");
    let mut list = proto::parse_charlist(&b);

    // Create a character when the account has none. The server puts a new adventurer in
    // Mushroom Town, which is also how two probes end up in the same map.
    if list.chars.is_empty() {
        let cname = std::env::var("NETGAME_NEWCHAR").unwrap_or_else(|_| format!("{user}1"));
        println!("[create] no characters - creating \"{cname}\"");
        // Starter adventurer: default face/hair/skin and the beginner clothes.
        c.send_packet(
            op::CREATE_CHAR,
            &proto::req_create_char(&cname, 1, 20000, 30030, 0, 0, 1040002, 1060002, 1072001, 1302000, 0),
        )
        .unwrap();
        match read_until(&mut c, &[op::ADD_NEW_CHAR_ENTRY], 8) {
            Some((_, b)) => {
                // u8 status (0 = ok) then the new character's entry.
                let mut r = Reader::new(&b);
                let st = r.u8();
                if st != 0 {
                    println!("[FAIL] character creation rejected (status {st})");
                    std::process::exit(1);
                }
                println!("[create] created");
            }
            None => {
                println!("[FAIL] no ADD_NEW_CHAR_ENTRY");
                std::process::exit(1);
            }
        }
        c.send_packet(op::CHARLIST_REQ, &proto::req_charlist(0, 0)).unwrap();
        let (_, b) = read_until(&mut c, &[op::CHARLIST], 8).expect("CHARLIST after create");
        list = proto::parse_charlist(&b);
    }

    let Some(chr) = list.chars.first().cloned() else {
        println!("[FAIL] account has no characters");
        std::process::exit(1);
    };
    c.send_packet(op::CHAR_SELECT, &proto::req_char_select(chr.id)).unwrap();
    let (_, b) = read_until(&mut c, &[op::SERVER_IP], 8).expect("SERVER_IP");
    let mig = proto::parse_migration(&b).expect("migration");

    let mut ch = Conn::connect(&mig.addr(), true).expect("connect channel server");
    ch.send_packet(op::PLAYER_LOGGEDIN, &mig.char_id.to_le_bytes()).unwrap();
    let (_, spawn) = read_until(&mut ch, &[op::SET_FIELD], 12).expect("SET_FIELD");
    let sf = proto::parse_set_field(&spawn).expect("parse SET_FIELD");

    // Full character sheet: stats, everything carried, and every skill known. Parsing the
    // inventory correctly is self-checking - the skill list sits immediately after it, so a
    // single byte of drift turns the skill count into nonsense.
    {
        match proto::parse_char_sheet(&spawn) {
            None => println!("[sheet] could not parse SET_FIELD"),
            Some(sh) => {
                println!("[sheet] {} mesos, {} item(s), {} skill(s)", sh.meso, sh.items.len(), sh.skills.len());
                for it in sh.items.iter().take(10) {
                    println!(
                        "        {:?} slot {} item {} x{}{}",
                        it.bag, it.slot, it.item_id, it.quantity,
                        if it.cash { " (cash)" } else { "" }
                    );
                }
                let bad = sh.items.iter().filter(|i| i.item_id < 1000 || i.item_id > 9_999_999).count();
                println!("        [{}] every item id is in range", if bad == 0 { "ok" } else { "FAIL" });
                println!("        [{}] skill count sane ({})", if sh.skills.len() < 400 { "ok" } else { "FAIL" }, sh.skills.len());
                for sk in sh.skills.iter().take(3) {
                    println!("        skill {} lv{}", sk.id, sk.level);
                }
            }
        }
    }

    // Tell the server the map has finished loading. Cosmic only hands out monster control in
    // response to this, and the flag it clears starts out set.
    if std::env::var("NETGAME_NO_MAPTRANSFER").is_err() {
        ch.send_packet(op::PLAYER_MAP_TRANSFER, &[]).unwrap();
    }

    println!(
        "spawned: \"{}\" lv{} in map {} on channel {}\nlistening for {secs}s...\n",
        sf.chr.name, sf.chr.level, sf.chr.map_id, sf.channel
    );

    // ---- optional movement probe ----
    // Send a legal step, then a deliberately implausible jump. The server's MovementValidator
    // only runs AFTER the movement fragment has parsed, so a warning in the server log for the
    // second one (and none for the first) proves MOVE_PLAYER is byte-correct.
    if std::env::var("NETGAME_MOVE").is_ok() {
        let (x, y) = (0i16, 0i16);
        println!("[move] sending a legal step to ({}, {})", x + 40, y);
        ch.send_packet(op::MOVE_PLAYER, &proto::req_move_player(x + 40, y, 125, 0, 0, 4, 120)).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        println!("[move] sending an implausible 9000px jump (expect a Move-validation warning)");
        ch.send_packet(op::MOVE_PLAYER, &proto::req_move_player(9000, -9000, 0, 0, 0, 4, 120)).unwrap();
        std::thread::sleep(Duration::from_millis(600));
        println!("[move] done - check the Cosmic log");
    }

    // ---- optional combat probe ----
    // Walk to a real monster, hit it, and report exactly what comes back. If the attack packet
    // were mis-shaped the server would simply ignore it, so seeing damage/death/loot/exp is the
    // proof that it is correct.
    if std::env::var("NETGAME_ATTACK").is_ok() {
        // Collect the map's monsters first.
        let scan = Instant::now() + Duration::from_secs(3);
        ch.set_read_timeout(Some(Duration::from_millis(200))).ok();
        let mut found: HashMap<i32, proto::MobSpawn> = HashMap::new();
        while Instant::now() < scan {
            if let Ok((o, body)) = ch.read_packet() {
                if o == op::PING {
                    let _ = ch.send_packet(op::PONG, &[]);
                }
                if o == op::SPAWN_MONSTER || o == op::SPAWN_MONSTER_CONTROL {
                    if let Some(m) = proto::parse_mob_spawn(&body, o == op::SPAWN_MONSTER_CONTROL) {
                        found.insert(m.oid, m);
                    }
                }
            }
        }
        let Some(target) = found.values().min_by_key(|m| m.mob_id).cloned() else {
            println!("[attack] no monsters to hit");
            return;
        };
        println!("[attack] target: oid {} mob {} at ({}, {})", target.oid, target.mob_id, target.x, target.y);

        // Stand on the monster, then swing. The server checks that we are near what we hit.
        ch.send_packet(op::MOVE_PLAYER, &proto::req_move_player(target.x, target.y, 0, 0, target.fh, 4, 120)).unwrap();
        std::thread::sleep(Duration::from_millis(400));

        let mut dead = false;
        for swing in 1..=6 {
            let t = [proto::AttackTarget { oid: target.oid, x: target.x, y: target.y, damage: 9999 }];
            ch.send_packet(op::CLOSE_RANGE_ATTACK, &proto::req_close_range_attack(&t, 4, 6, 120)).unwrap();
            let deadline = Instant::now() + Duration::from_millis(900);
            while Instant::now() < deadline {
                match ch.read_packet() {
                    Ok((o, body)) => {
                        match o {
                            op::PING => {
                                let _ = ch.send_packet(op::PONG, &[]);
                            }
                            op::SHOW_MONSTER_HP => {
                                if let Some((oid, pct)) = proto::parse_monster_hp(&body) {
                                    if oid == target.oid {
                                        println!("[attack] swing {swing}: monster at {pct}% hp");
                                    }
                                }
                            }
                            op::KILL_MONSTER => {
                                if let Some((oid, anim)) = proto::parse_kill_monster(&body) {
                                    if oid == target.oid {
                                        println!("[attack] swing {swing}: MONSTER KILLED (animation {anim})");
                                        dead = true;
                                    }
                                }
                            }
                            op::DROP_ITEM => {
                                if let Some(d) = proto::parse_drop(&body) {
                                    if d.meso {
                                        println!("[loot] {} mesos dropped at ({}, {})", d.item_id, d.x, d.y);
                                    } else {
                                        println!("[loot] item {} dropped at ({}, {})", d.item_id, d.x, d.y);
                                    }
                                    let _ = ch.send_packet(op::ITEM_PICKUP, &proto::req_pickup(d.x, d.y, d.oid));
                                }
                            }
                            op::REMOVE_ITEM => {
                                if let Some(oid) = proto::parse_remove_item(&body) {
                                    println!("[loot] drop {oid} removed from the map (picked up)");
                                }
                            }
                            op::SHOW_STATUS_INFO => {
                                println!("[exp] SHOW_STATUS_INFO {} bytes: {}", body.len(), hex(&body, 16));
                            }
                            op::STAT_CHANGED => {
                                println!("[stat] STAT_CHANGED {} bytes: {}", body.len(), hex(&body, 16));
                            }
                            _ => {}
                        }
                    }
                    Err(_) => continue,
                }
            }
            if dead {
                break;
            }
        }
        if !dead {
            println!("[attack] monster survived 6 swings - check the layout or the damage cap");
        }
        println!("[attack] done");
        return;
    }

    // ---- optional mob-control probe ----
    // v83 hands monster AI to a nearby client. Control is proximity-based and reassigned as
    // players move, so this stands next to the monster first, then walks it.
    if std::env::var("NETGAME_MOBMOVE").is_ok() {
        let scan = Instant::now() + Duration::from_secs(3);
        ch.set_read_timeout(Some(Duration::from_millis(200))).ok();
        let mut candidates: Vec<proto::MobSpawn> = Vec::new();
        while Instant::now() < scan {
            if let Ok((o, body)) = ch.read_packet() {
                if o == op::PING {
                    let _ = ch.send_packet(op::PONG, &[]);
                }
                if o == op::SPAWN_MONSTER_CONTROL {
                    if let Some(m) = proto::parse_mob_spawn(&body, true) {
                        if !candidates.iter().any(|c| c.oid == m.oid) {
                            candidates.push(m);
                        }
                    }
                }
            }
        }
        let owned = candidates.iter().filter(|m| m.controlled).count();
        println!("[mobmove] {} monster(s) offered, {} report a controller", candidates.len(), owned);

        // Are WE the controller? PlayerMapTransitionHandler sends stopControllingMonster - a
        // 5-byte SPAWN_MONSTER_CONTROL - for every monster the requesting player controls, and
        // nothing for the ones it does not. So a second map-transfer answers the question.
        ch.send_packet(op::PLAYER_MAP_TRANSFER, &[]).unwrap();
        let probe = Instant::now() + Duration::from_secs(3);
        let (mut stop_ctl, mut other_ctl) = (0u32, 0u32);
        while Instant::now() < probe {
            if let Ok((o, body)) = ch.read_packet() {
                if o == op::PING {
                    let _ = ch.send_packet(op::PONG, &[]);
                }
                if o == op::SPAWN_MONSTER_CONTROL {
                    if body.len() == 5 {
                        stop_ctl += 1;
                    } else {
                        other_ctl += 1;
                    }
                }
            }
        }
        println!(
            "[mobmove] second map-transfer: {stop_ctl} stop-controlling, {other_ctl} control packets"
        );
        println!(
            "[mobmove] => we {} the controller",
            if stop_ctl > 0 { "ARE" } else { "are NOT" }
        );
        // Prefer ones the server says are actually owned.
        candidates.sort_by_key(|m| !m.controlled);

        let mut acked = 0;
        for m in candidates.iter().take(4) {
            // Stand on it, then give the server a moment to hand us control.
            ch.send_packet(op::MOVE_PLAYER, &proto::req_move_player(m.x, m.y, 0, 0, m.fh, 4, 120)).unwrap();
            let settle = Instant::now() + Duration::from_millis(700);
            while Instant::now() < settle {
                if let Ok((o, _)) = ch.read_packet() {
                    if o == op::PING {
                        let _ = ch.send_packet(op::PONG, &[]);
                    }
                }
            }
            ch.send_packet(
                op::MOVE_LIFE,
                &proto::req_move_life(m.oid, 0, (m.x, m.y), (m.x + 30, m.y), 40, m.fh, 2, 300),
            )
            .unwrap();
            let deadline = Instant::now() + Duration::from_millis(900);
            let mut got = false;
            while Instant::now() < deadline {
                if let Ok((o, body)) = ch.read_packet() {
                    if o == op::PING {
                        let _ = ch.send_packet(op::PONG, &[]);
                    }
                    if o == op::MOVE_MONSTER_RESPONSE && proto::Reader::new(&body).i32() == m.oid {
                        got = true;
                        break;
                    }
                }
            }
            if got {
                acked += 1;
                println!("[mobmove] oid {} (mob {}): server acknowledged the move", m.oid, m.mob_id);
            } else {
                println!("[mobmove] oid {} (mob {}): no acknowledgement (not our controller)", m.oid, m.mob_id);
            }
        }
        if acked > 0 {
            println!("[mobmove] {acked} monster(s) moved under our control - MOVE_LIFE is correct");
        } else {
            println!("[mobmove] nothing acknowledged");
            std::process::exit(1);
        }
        return;
    }

    // ---- listen ----
    // A read timeout keeps this from blocking forever when the map goes quiet.
    ch.set_read_timeout(Some(Duration::from_millis(250))).ok();
    let until = Instant::now() + Duration::from_secs(secs);
    let mut seen: HashMap<u16, (usize, Vec<u8>)> = HashMap::new();
    let mut total = 0usize;
    // Distinct mobs, so a re-sent spawn does not look like a new monster.
    let mut mobs: HashMap<i32, proto::MobSpawn> = HashMap::new();
    while Instant::now() < until {
        match ch.read_packet() {
            Ok((o, body)) => {
                total += 1;
                let e = seen.entry(o).or_insert_with(|| (0, body.clone()));
                e.0 += 1;
                // Answer the keepalive, or the server drops us mid-observation.
                if o == op::PING {
                    let _ = ch.send_packet(op::PONG, &[]);
                }
                if o == op::SPAWN_MONSTER || o == op::SPAWN_MONSTER_CONTROL {
                    if let Some(m) = proto::parse_mob_spawn(&body, o == op::SPAWN_MONSTER_CONTROL) {
                        mobs.entry(m.oid).or_insert(m);
                    }
                }
                if o == op::SPAWN_PLAYER {
                    match proto::parse_player_spawn(&body) {
                        Some(pl) => println!(
                            "[player] \"{}\" (id {}) lv{} job {} at ({}, {}) look face {} hair {} equips {:?}",
                            pl.name, pl.char_id, pl.level, pl.job, pl.x, pl.y,
                            pl.look.face, pl.look.hair, pl.look.equips
                        ),
                        None => println!("[player] SPAWN_PLAYER failed to parse ({} bytes): {}", body.len(), hex(&body, 130)),
                    }
                }
                if o == op::MOVE_PLAYER_BROADCAST {
                    if let Some((id, pos, st)) = proto::parse_player_move(&body) {
                        println!("[player] {id} moved to {pos:?} stance {st}");
                    }
                }
                if o == op::REMOVE_PLAYER {
                    if let Some(id) = proto::parse_player_remove(&body) {
                        println!("[player] {id} left the map");
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut || e.kind() == std::io::ErrorKind::WouldBlock => {}
            Err(e) => {
                println!("[disconnected] {e}");
                break;
            }
        }
    }

    let mut rows: Vec<(u16, usize, Vec<u8>)> =
        seen.into_iter().map(|(o, (n, s))| (o, n, s)).collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    println!("{total} packet(s) in {secs}s, {} distinct opcode(s):\n", rows.len());
    println!("{:>5}  {:>6}  {:<34} {}", "op", "count", "name", "first payload");
    for (o, n, sample) in &rows {
        println!(
            "0x{o:03X}  {n:>6}  {:<34} [{}] {}",
            opcodes::s2c(*o).unwrap_or("<unknown in this build>"),
            sample.len(),
            hex(sample, 24)
        );
    }

    if mobs.is_empty() {
        return;
    }
    // Decoding live spawns is the real check on the layout: a slip shows up immediately as a
    // mob id that is not a real Mob.wz id, or a position nowhere near the map.
    let mut list: Vec<&proto::MobSpawn> = mobs.values().collect();
    list.sort_by_key(|m| m.oid);
    println!("
{} distinct monster(s) on this map:", list.len());
    for m in &list {
        println!(
            "  oid {} mob {} at ({}, {}) fh {} stance {}{}",
            m.oid,
            m.mob_id,
            m.x,
            m.y,
            m.fh,
            m.stance,
            if m.controlled { " [we control it]" } else { "" }
        );
    }
    let bad: Vec<i32> = list.iter().map(|m| m.mob_id).filter(|id| !(100..=999_9999).contains(id)).collect();
    if bad.is_empty() {
        println!("[ok] every decoded mob id is in Mob.wz range");
    } else {
        println!("[FAIL] implausible mob ids: {bad:?}");
        std::process::exit(1);
    }
}
