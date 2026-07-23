//! Raw wire diagnostic: connect, dump exactly what the server sends and what we send,
//! before any interpretation. Used to debug the live handshake/login against Cosmic.

use net::*;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

fn hx(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect::<Vec<_>>().join(" ")
}

fn main() {
    let addr = std::env::args().nth(1).unwrap_or_else(|| "127.0.0.1:8500".into());
    let mut s = TcpStream::connect(&addr).expect("connect");
    s.set_nodelay(true).ok();
    s.set_read_timeout(Some(Duration::from_millis(6000))).ok();

    // 1. everything the server sends unprompted
    let mut buf = [0u8; 512];
    let n = s.read(&mut buf).unwrap_or(0);
    println!("server sent {n} bytes on connect:\n  {}", hx(&buf[..n]));
    let hs = parse_handshake(&buf[..n]).expect("handshake");
    println!(
        "  parsed: v{} patch {:?} c2s={} s2c={} locale={} consumed={} (extra bytes after: {})",
        hs.version,
        hs.patch,
        hx(&hs.iv_c2s),
        hx(&hs.iv_s2c),
        hs.locale,
        hs.consumed,
        n - hs.consumed
    );

    // 2. build a login packet exactly as Cosmic expects and show the wire bytes
    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(&0x01u16.to_le_bytes()); // LOGIN_PASSWORD
    for s2 in ["admin", "admin"] {
        body.extend_from_slice(&(s2.len() as u16).to_le_bytes());
        body.extend_from_slice(s2.as_bytes());
    }
    body.extend_from_slice(&[0u8; 6]); // Cosmic skips 6 bytes
    body.extend_from_slice(&[0u8; 4]); // hwid
    let plain = body.clone();

    let mut send = Cipher::new(hs.iv_c2s); // client->server, Shanda on (Cosmic)
    let mut hdr = encode_header(body.len(), send.iv, hs.version, true);
    if std::env::var("NETRAW_BADHDR").is_ok() {
        hdr[0] ^= 0xFF; // deliberately invalid -> server should reject/close if decoder is live
        println!("  (sending DELIBERATELY BAD header)");
    }
    send.encrypt(&mut body);
    println!("\nwe send:");
    println!("  plaintext ({} bytes): {}", plain.len(), hx(&plain));
    println!("  header: {}   (server wants h0=iv[2]={:02x}, h1=iv[3]^0x53={:02x})",
        hx(&hdr), hs.iv_c2s[2], hs.iv_c2s[3] ^ 0x53);
    println!("  encrypted body: {}", hx(&body[..body.len().min(32)]));
    let mut wire = Vec::new();
    wire.extend_from_slice(&hdr);
    wire.extend_from_slice(&body);
    match s.write_all(&wire) {
        Ok(()) => println!("  wrote {} bytes in one write", wire.len()),
        Err(e) => println!("  WRITE FAILED: {e}"),
    }
    s.flush().unwrap();

    // 3. raw response
    let mut resp = Vec::new();
    let mut tmp = [0u8; 1024];
    for _ in 0..8 {
        match s.read(&mut tmp) {
            Ok(0) => {
                println!("\nserver closed the connection");
                break;
            }
            Ok(k) => resp.extend_from_slice(&tmp[..k]),
            Err(_) => break,
        }
    }
    println!("\nserver replied {} bytes:\n  {}", resp.len(), hx(&resp[..resp.len().min(64)]));
    if resp.len() >= 4 {
        let len = decode_len(&resp[0..4]);
        println!("  header decodes to length {len} (have {} body bytes)", resp.len() - 4);
        if len > 0 && resp.len() >= 4 + len {
            let mut b = resp[4..4 + len].to_vec();
            let mut recv = Cipher::new(hs.iv_s2c);
            recv.decrypt(&mut b);
            println!("  decrypted (AES+Shanda): {}", hx(&b[..b.len().min(32)]));
            let mut b2 = resp[4..4 + len].to_vec();
            let mut recv2 = Cipher::new_aes_only(hs.iv_s2c);
            recv2.decrypt(&mut b2);
            println!("  decrypted (AES only)  : {}", hx(&b2[..b2.len().min(32)]));
        }
    }
}
