//! WebSocket <-> TCP bridge.
//!
//! Browsers cannot open raw TCP sockets, so the wasm client speaks the v83 protocol over a
//! WebSocket and this process relays the bytes verbatim to the game server. It is a dumb pipe:
//! it never parses or rewrites packets, so all the protocol logic stays in `crates/net` and is
//! shared by both shells.
//!
//!   wsproxy [listen_addr] [target_host] [allowed_ports...]
//!   default: 127.0.0.1:8081  ->  127.0.0.1, ports 8500,7575,7576,7577
//!
//! The target port comes from the WebSocket path, e.g. `ws://127.0.0.1:8081/8500` for login and
//! `ws://127.0.0.1:8081/7575` for channel 1 - the client already learns that port from the
//! server's migration packet.

use std::io::{ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;
use tungstenite::handshake::server::{Request, Response};
use tungstenite::{accept_hdr, Message};

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let listen = a.first().cloned().unwrap_or_else(|| "127.0.0.1:8081".into());
    let target_host = a.get(1).cloned().unwrap_or_else(|| "127.0.0.1".into());
    let allowed: Vec<u16> = if a.len() > 2 {
        a[2..].iter().filter_map(|p| p.parse().ok()).collect()
    } else {
        vec![8500, 7575, 7576, 7577]
    };

    let listener = TcpListener::bind(&listen).expect("bind");
    println!("wsproxy listening on ws://{listen}  ->  {target_host} ports {allowed:?}");
    println!("connect with e.g. ws://{listen}/8500 (login) or ws://{listen}/7575 (channel 1)");

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        let host = target_host.clone();
        let allowed = allowed.clone();
        thread::spawn(move || {
            if let Err(e) = serve(stream, &host, &allowed) {
                eprintln!("session ended: {e}");
            }
        });
    }
}

fn serve(stream: TcpStream, host: &str, allowed: &[u16]) -> Result<(), String> {
    let peer = stream.peer_addr().map(|a| a.to_string()).unwrap_or_default();
    // Grab the requested path during the WebSocket handshake; it names the target port.
    let path = Arc::new(Mutex::new(String::new()));
    let p2 = path.clone();
    let ws = accept_hdr(stream, move |req: &Request, res: Response| {
        *p2.lock().unwrap() = req.uri().path().to_string();
        Ok(res)
    })
    .map_err(|e| format!("ws handshake: {e}"))?;

    let raw = path.lock().unwrap().trim_matches('/').to_string();
    let port: u16 = raw.parse().map_err(|_| format!("bad port in path {raw:?}"))?;
    if !allowed.contains(&port) {
        return Err(format!("port {port} not allowed"));
    }

    let target = format!("{host}:{port}");
    let game = TcpStream::connect(&target).map_err(|e| format!("connect {target}: {e}"))?;
    game.set_nodelay(true).ok();
    println!("[{peer}] bridged to {target}");

    // Poll both ends: neither read may block the other, so both sides are non-blocking and
    // we sleep briefly when idle. A proxy for a handful of players does not need async.
    game.set_nonblocking(true).ok();
    let mut ws = ws;
    ws.get_mut().set_nonblocking(true).ok();
    let mut game_r = game.try_clone().map_err(|e| e.to_string())?;
    let mut game_w = game;

    let mut buf = [0u8; 16384];
    let mut sent = 0usize;
    let mut recv = 0usize;
    loop {
        let mut idle = true;

        // browser -> server
        match ws.read() {
            Ok(Message::Binary(b)) => {
                idle = false;
                sent += b.len();
                if game_w.write_all(&b).is_err() {
                    break;
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {} // ignore text/ping/pong
            Err(tungstenite::Error::Io(ref e)) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => {
                eprintln!("[{peer}] ws read: {e}");
                break;
            }
        }

        // server -> browser
        match game_r.read(&mut buf) {
            Ok(0) => break, // server closed
            Ok(n) => {
                idle = false;
                recv += n;
                if ws.send(Message::Binary(buf[..n].to_vec())).is_err() {
                    break;
                }
            }
            Err(ref e) if e.kind() == ErrorKind::WouldBlock => {}
            Err(e) => {
                eprintln!("[{peer}] tcp read: {e}");
                break;
            }
        }

        if idle {
            thread::sleep(Duration::from_millis(1));
        }
    }
    println!("[{peer}] closed ({sent} bytes up, {recv} down)");
    Ok(())
}
