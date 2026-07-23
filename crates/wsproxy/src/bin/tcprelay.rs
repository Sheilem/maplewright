//! A plain TCP port forwarder, so the real v83 client can reach this server.
//!
//! `HeavenMS-localhost-WINDOW.exe` connects to 127.0.0.1:8484, but this Cosmic build serves
//! login on 8500 ("trainer proxy fronts 8484"). Rather than patch either side, relay one to the
//! other. Channel connections need nothing: the server hands the client a real port (7575) that
//! it is already listening on.
//!
//!   tcprelay [listen] [target]        default 127.0.0.1:8484 -> 127.0.0.1:8500
//!
//! Deliberately a dumb byte pipe - it never looks at the protocol, so nothing about the v83
//! handshake or crypto has to be understood here, and a capture taken through it is unaltered.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::thread;

fn pump(mut from: TcpStream, mut to: TcpStream, label: &'static str) {
    let mut buf = [0u8; 16 * 1024];
    loop {
        match from.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                if to.write_all(&buf[..n]).is_err() {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    // Closing both halves stops the peer thread from blocking on a dead socket.
    let _ = from.shutdown(Shutdown::Both);
    let _ = to.shutdown(Shutdown::Both);
    let _ = label;
}

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let listen = a.first().cloned().unwrap_or_else(|| "127.0.0.1:8484".into());
    let target = a.get(1).cloned().unwrap_or_else(|| "127.0.0.1:8500".into());

    let l = match TcpListener::bind(&listen) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[tcprelay] bind {listen}: {e}");
            std::process::exit(1);
        }
    };
    println!("[tcprelay] {listen} -> {target}");
    for conn in l.incoming() {
        let Ok(client) = conn else { continue };
        let target = target.clone();
        thread::spawn(move || {
            let peer = client.peer_addr().map(|p| p.to_string()).unwrap_or_default();
            let server = match TcpStream::connect(&target) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("[tcprelay] {peer}: cannot reach {target}: {e}");
                    return;
                }
            };
            println!("[tcprelay] {peer} connected");
            let (c2, s2) = match (client.try_clone(), server.try_clone()) {
                (Ok(c), Ok(s)) => (c, s),
                _ => return,
            };
            let up = thread::spawn(move || pump(client, server, "c->s"));
            pump(s2, c2, "s->c");
            let _ = up.join();
            println!("[tcprelay] {peer} closed");
        });
    }
}
