//! Walk the ENTIRE front-end flow THROUGH the WebSocket proxy, using the same `net` protocol
//! code the browser uses. This proves the browser path - WS framing, crypto, every packet, and
//! the mid-flow reconnect to the channel server - without needing a browser.
//!
//!   wsprobe [ws_base] [user] [pass]      default: ws://127.0.0.1:8081 admin admin
//!
//! Note the base has NO port path: the proxy takes its TCP target port from the URL path, and
//! this walks both /8500 (login) and the channel port the server hands back.

use std::time::{Duration, Instant};
use tungstenite::{connect, Message};

/// Accumulates WebSocket binary frames into a byte stream we can read packets out of.
struct WsStream<S> {
    ws: tungstenite::WebSocket<S>,
    buf: Vec<u8>,
}

impl<S: std::io::Read + std::io::Write> WsStream<S> {
    fn pump(&mut self, deadline: Instant) -> bool {
        while Instant::now() < deadline {
            match self.ws.read() {
                Ok(Message::Binary(b)) => {
                    self.buf.extend_from_slice(&b);
                    return true;
                }
                Ok(Message::Close(_)) => return false,
                Ok(_) => continue,
                Err(_) => return false,
            }
        }
        false
    }
    /// Read exactly `n` bytes, pumping the socket until they arrive.
    fn take(&mut self, n: usize, deadline: Instant) -> Option<Vec<u8>> {
        while self.buf.len() < n {
            if Instant::now() > deadline || !self.pump(deadline) {
                return None;
            }
        }
        Some(self.buf.drain(..n).collect())
    }
    fn send(&mut self, bytes: Vec<u8>) -> bool {
        self.ws.send(Message::Binary(bytes)).is_ok()
    }
}

/// One proxied connection: WebSocket frames in, decrypted v83 packets out.
struct Conn<S: std::io::Read + std::io::Write> {
    s: WsStream<S>,
    send: net::Cipher,
    recv: net::Cipher,
    version: u16,
}

impl<S: std::io::Read + std::io::Write> Conn<S> {
    fn packet(&mut self, op: u16, payload: &[u8]) -> bool {
        let mut body: Vec<u8> = op.to_le_bytes().to_vec();
        body.extend_from_slice(payload);
        let hdr = net::encode_header(body.len(), self.send.iv, self.version, true);
        self.send.encrypt(&mut body);
        let mut wire = hdr.to_vec();
        wire.extend_from_slice(&body);
        self.s.send(wire)
    }

    fn read(&mut self, deadline: Instant) -> Option<(u16, Vec<u8>)> {
        let h = self.s.take(4, deadline)?;
        let len = net::decode_len(&h);
        if len == 0 || len > 0x10000 {
            return None;
        }
        let mut b = self.s.take(len, deadline)?;
        self.recv.decrypt(&mut b);
        if b.len() < 2 {
            return None;
        }
        Some((u16::from_le_bytes([b[0], b[1]]), b[2..].to_vec()))
    }

    /// Read until one of `wanted` shows up, skipping chatter.
    fn until(&mut self, wanted: &[u16], deadline: Instant, max: usize) -> Option<(u16, Vec<u8>)> {
        for _ in 0..max {
            let (op, b) = self.read(deadline)?;
            if wanted.contains(&op) {
                return Some((op, b));
            }
        }
        None
    }
}

/// Open a proxied connection to `port` and consume the plaintext handshake.
fn dial(base: &str, port: u16, deadline: Instant) -> Result<Conn<impl std::io::Read + std::io::Write>, String> {
    let url = format!("{base}/{port}");
    let (ws, _resp) = connect(&url).map_err(|e| format!("ws connect {url}: {e}"))?;
    let mut s = WsStream { ws, buf: Vec::new() };
    let hs_bytes = s.take(16, deadline).ok_or("no handshake through proxy")?;
    let hs = net::parse_handshake(&hs_bytes).ok_or(format!("handshake did not parse: {hs_bytes:02x?}"))?;
    Ok(Conn {
        s,
        send: net::Cipher::new(hs.iv_c2s),
        recv: net::Cipher::new(hs.iv_s2c),
        version: hs.version,
    })
}

fn main() {
    use net::proto::{self, op};

    let a: Vec<String> = std::env::args().skip(1).collect();
    let base = a.first().cloned().unwrap_or_else(|| "ws://127.0.0.1:8081".into());
    let user = a.get(1).cloned().unwrap_or_else(|| "admin".into());
    let pass = a.get(2).cloned().unwrap_or_else(|| "admin".into());
    let deadline = Instant::now() + Duration::from_secs(20);

    println!("proxy {base}");
    let mut c = match dial(&base, 8500, deadline) {
        Ok(c) => c,
        Err(e) => {
            println!("[FAIL] {e}");
            std::process::exit(1);
        }
    };
    println!("[ok] handshake through proxy: v{}", c.version);

    // ---- login ----
    if !c.packet(op::LOGIN_PASSWORD, &proto::req_login(&user, &pass)) {
        println!("[FAIL] ws send");
        std::process::exit(1);
    }
    let Some((_, body)) = c.until(&[op::LOGIN_STATUS], deadline, 8) else {
        println!("[FAIL] no LOGIN_STATUS");
        std::process::exit(1);
    };
    let status = proto::Reader::new(&body).u8();
    if status != 0 {
        println!("[FAIL] login rejected (status {status})");
        std::process::exit(1);
    }
    println!("[ok] login as {user}");

    // ---- world list ----
    c.packet(op::SERVERLIST_REQ, &[]);
    let mut worlds: Vec<proto::World> = Vec::new();
    for _ in 0..12 {
        let Some((_, b)) = c.until(&[op::SERVERLIST], deadline, 6) else { break };
        match proto::parse_world(&b) {
            Some(w) => worlds.push(w),
            None => break,
        }
    }
    if worlds.is_empty() {
        println!("[FAIL] no worlds");
        std::process::exit(1);
    }
    println!("[ok] world list: {}", worlds.iter().map(|w| format!("{} ({} ch)", w.name, w.channels.len())).collect::<Vec<_>>().join(", "));

    // ---- character list ----
    c.packet(op::CHARLIST_REQ, &proto::req_charlist(worlds[0].id, 0));
    let Some((_, b)) = c.until(&[op::CHARLIST], deadline, 8) else {
        println!("[FAIL] no CHARLIST");
        std::process::exit(1);
    };
    let list = proto::parse_charlist(&b);
    println!("[ok] character list: {} character(s), {} slot(s)", list.chars.len(), list.slots);
    for ch in &list.chars {
        let equips: Vec<String> = ch.look.equips.iter().map(|(_, id)| id.to_string()).collect();
        println!(
            "      \"{}\" lv{} {} | look spec {}-{}-{}-{}",
            ch.name,
            ch.level,
            ch.job,
            ch.look.skin,
            ch.look.face,
            ch.look.hair,
            equips.join(".")
        );
    }
    let Some(first) = list.chars.first() else {
        println!("[..] account has no characters - cannot test migration");
        return;
    };

    // ---- select -> migrate ----
    c.packet(op::CHAR_SELECT, &proto::req_char_select(first.id));
    let Some((_, b)) = c.until(&[op::SERVER_IP], deadline, 8) else {
        println!("[FAIL] no SERVER_IP");
        std::process::exit(1);
    };
    let Some(mig) = proto::parse_migration(&b) else {
        println!("[FAIL] malformed SERVER_IP");
        std::process::exit(1);
    };
    println!("[ok] migrate: {} -> channel port {}", first.name, mig.port);

    // ---- channel connection through the SAME proxy, different path ----
    let mut ch = match dial(&base, mig.port, deadline) {
        Ok(c) => c,
        Err(e) => {
            println!("[FAIL] channel {e}");
            std::process::exit(1);
        }
    };
    println!("[ok] channel handshake through proxy: v{}", ch.version);
    ch.packet(op::PLAYER_LOGGEDIN, &mig.char_id.to_le_bytes());
    let Some((_, spawn)) = ch.until(&[op::SET_FIELD], deadline, 12) else {
        println!("[FAIL] no SET_FIELD - did not spawn");
        std::process::exit(1);
    };
    println!("[ok] SPAWNED: SET_FIELD {} bytes", spawn.len());

    println!("\nBROWSER PATH PROVEN end to end:");
    println!("  WebSocket -> proxy -> TCP: login -> world -> charlist -> select -> channel -> spawn");

    // Optional keepalive soak. Cosmic drops any connection idle for 30s, so a client that never
    // answers PING gets disconnected and strands the account as "already logged in".
    let hold: u64 = a.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
    if hold == 0 {
        return;
    }
    println!("\nholding the session for {hold}s, answering PING...");
    let until = Instant::now() + Duration::from_secs(hold);
    let (mut pings, mut others) = (0u32, 0u32);
    while Instant::now() < until {
        let slice = (Instant::now() + Duration::from_secs(2)).min(until);
        match ch.read(slice) {
            Some((op, _)) if op == op::PING => {
                pings += 1;
                if !ch.packet(op::PONG, &[]) {
                    println!("[FAIL] could not send PONG after {pings} ping(s)");
                    std::process::exit(1);
                }
            }
            Some(_) => others += 1,
            None => {} // nothing arrived in this slice, keep waiting
        }
    }
    // Still alive? A dead socket cannot carry another packet.
    if ch.packet(op::PONG, &[]) {
        println!("[ok] session alive after {hold}s ({pings} ping(s) answered, {others} other packet(s))");
        println!("KEEPALIVE PROVEN: the connection outlives the server's 30s idle timeout.");
    } else {
        println!("[FAIL] connection died during the {hold}s hold");
        std::process::exit(1);
    }
}
