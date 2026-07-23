//! Connect to a live v83 server, complete the handshake, and attempt a real login.
//! End-to-end proof of the net layer against an actual server.
//!
//!   netprobe [addr] [user] [pass]        (default 127.0.0.1:8500 admin admin)
//!
//! Cosmic's LoginPasswordHandler reads: [str login][str password][4 bytes hwid],
//! under RecvOpcode LOGIN_PASSWORD = 0x01.

use net::tcp::Conn;

/// MapleStory string on the wire: u16 little-endian length, then raw bytes.
fn put_str(buf: &mut Vec<u8>, s: &str) {
    buf.extend_from_slice(&(s.len() as u16).to_le_bytes());
    buf.extend_from_slice(s.as_bytes());
}

fn preview(b: &[u8], n: usize) -> String {
    b.iter().take(n).map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let addr = a.first().cloned().unwrap_or_else(|| "127.0.0.1:8500".into());
    let user = a.get(1).cloned().unwrap_or_else(|| "admin".into());
    let pass = a.get(2).cloned().unwrap_or_else(|| "admin".into());

    println!("connecting to {addr} ...");
    let mut c = match Conn::connect(&addr, true) {
        Ok(c) => c,
        Err(e) => {
            println!("[FAIL] connect: {e}");
            return;
        }
    };
    let h = c.handshake.clone();
    println!(
        "[ok] handshake: v{} patch \"{}\" c2s={:02x?} s2c={:02x?} locale={}",
        h.version, h.patch, h.iv_c2s, h.iv_s2c, h.locale
    );
    if h.version != 83 {
        println!("[warn] server is not v83 (got {})", h.version);
    }

    let mut payload = Vec::new();
    put_str(&mut payload, &user);
    put_str(&mut payload, &pass);
    payload.extend_from_slice(&[0u8; 6]); // Cosmic does p.skip(6) here
    payload.extend_from_slice(&[0u8; 4]); // hwid nibbles
    println!("sending LOGIN_PASSWORD (0x01) as {user} ...");
    if let Err(e) = c.send_packet(0x01, &payload) {
        println!("[FAIL] send: {e}");
        return;
    }

    for i in 0..6 {
        match c.read_packet() {
            Ok((op, body)) => {
                println!("[ok] recv #{i}: opcode 0x{op:02x} ({op}) len={} {}", body.len(), preview(&body, 16));
                // v83 LOGIN_STATUS = 0x00: first byte 0 means success.
                if op == 0x00 && !body.is_empty() {
                    println!(
                        "     -> login status byte = {} ({})",
                        body[0],
                        if body[0] == 0 { "SUCCESS" } else { "rejected" }
                    );
                }
            }
            Err(e) => {
                println!("[..] read stopped: {e}");
                break;
            }
        }
    }
}
