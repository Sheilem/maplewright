//! v83 packet crypto and framing.
//!
//! Ported from Gal's working Python sniffer (`exodus-loot/mssniff.py`), which is proven against
//! live Exodus traffic - so this is ground truth, not a guess. Every function here is checked
//! against reference vectors produced by that Python in `bin/netvalidate.rs`.
//!
//! A v83 packet on the wire is: a 4-byte header (which encodes the length and the current IV),
//! then a body that is Shanda-encrypted and then AES-OFB'd. The IV evolves after every packet,
//! independently for each direction.

pub mod opcodes;
pub mod proto;

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockEncrypt, KeyInit};
use aes::Aes256;

/// AES-256 key = the trimmed 128-byte UserKey (bytes 0,16,...,112 land at key[0,4,...,28]).
/// Identical to the WZ archive key - MapleStory reuses it for packets.
pub const AES_KEY: [u8; 32] = [
    0x13, 0, 0, 0, 0x08, 0, 0, 0, 0x06, 0, 0, 0, 0xB4, 0, 0, 0, 0x1B, 0, 0, 0, 0x0F, 0, 0, 0,
    0x33, 0, 0, 0, 0x52, 0, 0, 0,
];

/// Substitution table used by the IV evolution.
pub const SHUFFLE: [u8; 256] = [
    0xEC, 0x3F, 0x77, 0xA4, 0x45, 0xD0, 0x71, 0xBF, 0xB7, 0x98, 0x20, 0xFC, 0x4B, 0xE9, 0xB3,
    0xE1, 0x5C, 0x22, 0xF7, 0x0C, 0x44, 0x1B, 0x81, 0xBD, 0x63, 0x8D, 0xD4, 0xC3, 0xF2, 0x10,
    0x19, 0xE0, 0xFB, 0xA1, 0x6E, 0x66, 0xEA, 0xAE, 0xD6, 0xCE, 0x06, 0x18, 0x4E, 0xEB, 0x78,
    0x95, 0xDB, 0xBA, 0xB6, 0x42, 0x7A, 0x2A, 0x83, 0x0B, 0x54, 0x67, 0x6D, 0xE8, 0x65, 0xE7,
    0x2F, 0x07, 0xF3, 0xAA, 0x27, 0x7B, 0x85, 0xB0, 0x26, 0xFD, 0x8B, 0xA9, 0xFA, 0xBE, 0xA8,
    0xD7, 0xCB, 0xCC, 0x92, 0xDA, 0xF9, 0x93, 0x60, 0x2D, 0xDD, 0xD2, 0xA2, 0x9B, 0x39, 0x5F,
    0x82, 0x21, 0x4C, 0x69, 0xF8, 0x31, 0x87, 0xEE, 0x8E, 0xAD, 0x8C, 0x6A, 0xBC, 0xB5, 0x6B,
    0x59, 0x13, 0xF1, 0x04, 0x00, 0xF6, 0x5A, 0x35, 0x79, 0x48, 0x8F, 0x15, 0xCD, 0x97, 0x57,
    0x12, 0x3E, 0x37, 0xFF, 0x9D, 0x4F, 0x51, 0xF5, 0xA3, 0x70, 0xBB, 0x14, 0x75, 0xC2, 0xB8,
    0x72, 0xC0, 0xED, 0x7D, 0x68, 0xC9, 0x2E, 0x0D, 0x62, 0x46, 0x17, 0x11, 0x4D, 0x6C, 0xC4,
    0x7E, 0x53, 0xC1, 0x25, 0xC7, 0x9A, 0x1C, 0x88, 0x58, 0x2C, 0x89, 0xDC, 0x02, 0x64, 0x40,
    0x01, 0x5D, 0x38, 0xA5, 0xE2, 0xAF, 0x55, 0xD5, 0xEF, 0x1A, 0x7C, 0xA7, 0x5B, 0xA6, 0x6F,
    0x86, 0x9F, 0x73, 0xE6, 0x0A, 0xDE, 0x2B, 0x99, 0x4A, 0x47, 0x9C, 0xDF, 0x09, 0x76, 0x9E,
    0x30, 0x0E, 0xE4, 0xB2, 0x94, 0xA0, 0x3B, 0x34, 0x1D, 0x28, 0x0F, 0x36, 0xE3, 0x23, 0xB4,
    0x03, 0xD8, 0x90, 0xC8, 0x3C, 0xFE, 0x5E, 0x32, 0x24, 0x50, 0x1F, 0x3A, 0x43, 0x8A, 0x96,
    0x41, 0x74, 0xAC, 0x52, 0x33, 0xF0, 0xD9, 0x29, 0x80, 0xB1, 0x16, 0xD3, 0xAB, 0x91, 0xB9,
    0x84, 0x7F, 0x61, 0x1E, 0xCF, 0xC5, 0xD1, 0x56, 0x3D, 0xCA, 0xF4, 0x05, 0xC6, 0xE5, 0x08,
    0x49,
];

/// Symmetric AES-OFB transform (applying it twice restores the input). The 16-byte OFB seed is
/// the 4-byte IV repeated 4x; the keystream re-seeds every 16 bytes, and the run length is
/// 0x5B0 for the first chunk then 0x5B4 thereafter (MapleStory's quirk).
pub fn maple_aes(data: &mut [u8], iv4: [u8; 4]) {
    let cipher = Aes256::new(GenericArray::from_slice(&AES_KEY));
    let (mut start, mut remaining, mut blen) = (0usize, data.len(), 0x5B0usize);
    while remaining > 0 {
        let mut block = [0u8; 16];
        for (i, b) in block.iter_mut().enumerate() {
            *b = iv4[i % 4];
        }
        let n = remaining.min(blen);
        let mut ks = [0u8; 16];
        for i in 0..n {
            if i % 16 == 0 {
                let mut ga = GenericArray::clone_from_slice(&block);
                cipher.encrypt_block(&mut ga);
                block.copy_from_slice(ga.as_slice());
                ks = block;
            }
            data[start + i] ^= ks[i % 16];
        }
        start += n;
        remaining -= n;
        blen = 0x5B4;
    }
}

/// Canonical MapleStory "Shanda" custom encryption, ported from Cosmic's
/// `MapleCustomEncryption` (the OdinMS lineage every standard v83 server uses):
/// 6 rounds alternating a forward and a backward pass, each mixing in a per-byte
/// `data_len` counter that decrements as it walks.
///
/// NOTE: this is NOT the variant in Gal's Python sniffer. That one was reverse-engineered
/// against Exodus, which disables Shanda entirely (AES-OFB only), so it was never checked
/// against a standard server. Cosmic rejected packets built with it.
pub fn shanda_encrypt(data: &mut [u8]) {
    let n = data.len();
    for j in 0..6 {
        let mut remember = 0u8;
        let mut data_len = (n & 0xFF) as u8;
        if j % 2 == 0 {
            for i in 0..n {
                let mut cur = data[i].rotate_left(3);
                cur = cur.wrapping_add(data_len);
                cur ^= remember;
                remember = cur;
                cur = cur.rotate_right((data_len % 8) as u32);
                cur = !cur;
                cur = cur.wrapping_add(0x48);
                data[i] = cur;
                data_len = data_len.wrapping_sub(1);
            }
        } else {
            for i in (0..n).rev() {
                let mut cur = data[i].rotate_left(4);
                cur = cur.wrapping_add(data_len);
                cur ^= remember;
                remember = cur;
                cur ^= 0x13;
                cur = cur.rotate_right(3);
                data[i] = cur;
                data_len = data_len.wrapping_sub(1);
            }
        }
    }
}

/// Canonical Shanda decrypt - the exact inverse, also 6 rounds (Cosmic `decryptData`).
pub fn shanda_decrypt(data: &mut [u8]) {
    let n = data.len();
    for j in 1..=6 {
        let mut remember = 0u8;
        let mut data_len = (n & 0xFF) as u8;
        if j % 2 == 0 {
            for i in 0..n {
                let mut cur = data[i].wrapping_sub(0x48);
                cur = !cur;
                cur = cur.rotate_left((data_len % 8) as u32);
                let next_remember = cur;
                cur ^= remember;
                remember = next_remember;
                cur = cur.wrapping_sub(data_len);
                cur = cur.rotate_right(3);
                data[i] = cur;
                data_len = data_len.wrapping_sub(1);
            }
        } else {
            for i in (0..n).rev() {
                let mut cur = data[i].rotate_left(3);
                cur ^= 0x13;
                let next_remember = cur;
                cur ^= remember;
                remember = next_remember;
                cur = cur.wrapping_sub(data_len);
                cur = cur.rotate_right(4);
                data[i] = cur;
                data_len = data_len.wrapping_sub(1);
            }
        }
    }
}

/// Evolve the IV after a packet. Each direction keeps its own IV.
pub fn next_iv(iv4: [u8; 4]) -> [u8; 4] {
    let mut s = [0xF2u8, 0x53, 0x50, 0xC6];
    for &inp in iv4.iter() {
        let ti = SHUFFLE[inp as usize];
        s[0] = s[0].wrapping_add(SHUFFLE[s[1] as usize].wrapping_sub(inp));
        s[1] = s[1].wrapping_sub(s[2] ^ ti);
        s[2] ^= SHUFFLE[s[3] as usize].wrapping_add(inp);
        s[3] = s[3].wrapping_sub(s[0].wrapping_sub(ti));
        let val = (s[0] as u32) | ((s[1] as u32) << 8) | ((s[2] as u32) << 16) | ((s[3] as u32) << 24);
        let val = val.rotate_left(3);
        s[0] = val as u8;
        s[1] = (val >> 8) as u8;
        s[2] = (val >> 16) as u8;
        s[3] = (val >> 24) as u8;
    }
    s
}

/// Body length carried by a 4-byte packet header.
pub fn decode_len(h: &[u8]) -> usize {
    ((h[0] ^ h[2]) as usize) | (((h[1] ^ h[3]) as usize) << 8)
}

/// Build the 4-byte header for an outgoing packet. The header mixes the current IV with a version
/// mask so the peer can sanity-check the stream; `decode_len` recovers the length regardless.
///
/// The mask direction is NOT symmetric, and getting it backwards makes a real server drop you.
/// From Cosmic's `ClientCyphers`: the server's receive cipher (client -> server) is built with
/// `VERSION`, and its send cipher (server -> client) with `0xFFFF - VERSION`. Its `checkPacket`
/// then asserts `h[0]^iv[2] == mask>>8` and `h[1]^iv[3] == mask&0xFF`. So a packet WE send must
/// use `version`, not the complement.
pub fn encode_header(len: usize, iv: [u8; 4], version: u16, client_to_server: bool) -> [u8; 4] {
    let mut iiv = (iv[3] as u16) | ((iv[2] as u16) << 8);
    // MapleAESOFB's constructor BYTE-SWAPS the version before storing it:
    //   mapleVersion = ((v >> 8) & 0xFF) | ((v << 8) & 0xFF00)
    // so for v83 the mask is 0x5300, not 0x0053. Missing this is silent: the server's Netty
    // decoder rejects the header and never reaches a handler, with no log and no response.
    let mask = if client_to_server { version } else { 0xFFFFu16.wrapping_sub(version) };
    iiv ^= mask.swap_bytes();
    let l = len as u16;
    let swapped = (l << 8) | (l >> 8); // MapleStory stores the length byte-swapped here
    let xored = iiv ^ swapped;
    [(iiv >> 8) as u8, iiv as u8, (xored >> 8) as u8, xored as u8]
}

/// The plaintext block a v83 server sends before any encrypted traffic:
/// `[u16 len][u16 version][u16 strlen + patch][4 IV][4 IV][u8 locale]`.
///
/// IMPORTANT (verified against a real capture): the FIRST IV keys the **client -> server**
/// direction and the SECOND keys **server -> client**. Naming them "recv/send" from the sniffer's
/// point of view gets this backwards, so they are named by direction here instead.
#[derive(Debug, Clone)]
pub struct Handshake {
    pub version: u16,
    pub patch: String,
    /// First IV in the block: encrypts what WE send (client -> server).
    pub iv_c2s: [u8; 4],
    /// Second IV in the block: decrypts what the SERVER sends (server -> client).
    pub iv_s2c: [u8; 4],
    pub locale: u8,
    /// Bytes consumed; the encrypted stream starts here.
    pub consumed: usize,
}

/// Parse the handshake at the start of a freshly-opened connection.
/// Returns `None` if the buffer is short or does not look like a v83 handshake.
pub fn parse_handshake(buf: &[u8]) -> Option<Handshake> {
    if buf.len() < 16 {
        return None;
    }
    let hlen = u16::from_le_bytes([buf[0], buf[1]]) as usize;
    if !(0x0A..=0x20).contains(&hlen) || buf.len() < 2 + hlen {
        return None;
    }
    let version = u16::from_le_bytes([buf[2], buf[3]]);
    let mut p = 4usize;
    let slen = u16::from_le_bytes([buf[p], buf[p + 1]]) as usize;
    p += 2;
    if p + slen + 9 > buf.len() {
        return None;
    }
    let patch = String::from_utf8_lossy(&buf[p..p + slen]).to_string();
    p += slen;
    let iv_c2s = [buf[p], buf[p + 1], buf[p + 2], buf[p + 3]];
    p += 4;
    let iv_s2c = [buf[p], buf[p + 1], buf[p + 2], buf[p + 3]];
    p += 4;
    let locale = buf[p];
    Some(Handshake { version, patch, iv_c2s, iv_s2c, locale, consumed: 2 + hlen })
}

/// One direction of an encrypted stream: holds the evolving IV.
pub struct Cipher {
    pub iv: [u8; 4],
    /// Whether the Shanda layer is applied on top of AES-OFB. Standard v83 servers (Cosmic) use
    /// it; some private servers disable it - Exodus does, verified from a real capture, where
    /// AES-only yields valid opcodes and AES+Shanda yields garbage.
    pub shanda: bool,
}

impl Cipher {
    /// Standard v83 server (AES-OFB + Shanda).
    pub fn new(iv: [u8; 4]) -> Self {
        Cipher { iv, shanda: true }
    }
    /// Server with the Shanda layer disabled (AES-OFB only), e.g. Exodus.
    pub fn new_aes_only(iv: [u8; 4]) -> Self {
        Cipher { iv, shanda: false }
    }
    /// Decrypt one packet body in place and advance the IV.
    pub fn decrypt(&mut self, body: &mut [u8]) {
        maple_aes(body, self.iv);
        if self.shanda {
            shanda_decrypt(body);
        }
        self.iv = next_iv(self.iv);
    }
    /// Encrypt one packet body in place and advance the IV.
    pub fn encrypt(&mut self, body: &mut [u8]) {
        if self.shanda {
            shanda_encrypt(body);
        }
        maple_aes(body, self.iv);
        self.iv = next_iv(self.iv);
    }
}

/// Native TCP transport. The browser cannot open raw TCP, so the wasm build will drive the same
/// `Cipher`/`Handshake` types over a WebSocket->TCP proxy instead; the protocol code above is
/// deliberately I/O-free so both shells share it.
#[cfg(not(target_arch = "wasm32"))]
pub mod tcp {
    use super::*;
    use std::io::{Read, Result, Write};
    use std::net::TcpStream;

    pub struct Conn {
        stream: TcpStream,
        pub handshake: Handshake,
        /// Decrypts server -> client (seeded from the handshake's SECOND IV).
        pub recv: Cipher,
        /// Encrypts client -> server (seeded from the handshake's FIRST IV).
        pub send: Cipher,
    }

    impl Conn {
        /// Bound how long a read blocks. Without this a quiet map blocks forever, which is no
        /// use to a client that has to keep rendering.
        pub fn set_read_timeout(&self, t: Option<std::time::Duration>) -> Result<()> {
            self.stream.set_read_timeout(t)
        }

        /// Connect and consume the plaintext handshake. `shanda` = true for a standard v83
        /// server (Cosmic); false for servers that run AES-OFB only (Exodus).
        pub fn connect(addr: &str, shanda: bool) -> Result<Conn> {
            let mut stream = TcpStream::connect(addr)?;
            stream.set_nodelay(true).ok();
            // The handshake is short; read until it parses.
            let mut buf = Vec::new();
            let mut tmp = [0u8; 64];
            let hs = loop {
                let n = stream.read(&mut tmp)?;
                if n == 0 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::UnexpectedEof,
                        "closed before handshake",
                    ));
                }
                buf.extend_from_slice(&tmp[..n]);
                if let Some(h) = parse_handshake(&buf) {
                    break h;
                }
                if buf.len() > 256 {
                    return Err(std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "no v83 handshake",
                    ));
                }
            };
            let mut recv = Cipher::new(hs.iv_s2c);
            let mut send = Cipher::new(hs.iv_c2s);
            recv.shanda = shanda;
            send.shanda = shanda;
            Ok(Conn { stream, handshake: hs, recv, send })
        }

        fn read_exact_n(&mut self, n: usize) -> Result<Vec<u8>> {
            let mut v = vec![0u8; n];
            self.stream.read_exact(&mut v)?;
            Ok(v)
        }

        /// Read one packet: 4-byte header, then the encrypted body.
        pub fn read_packet(&mut self) -> Result<(u16, Vec<u8>)> {
            let h = self.read_exact_n(4)?;
            let len = decode_len(&h);
            if len == 0 || len > 0x10000 {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "bad packet length"));
            }
            let mut body = self.read_exact_n(len)?;
            self.recv.decrypt(&mut body);
            if body.len() < 2 {
                return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "short packet"));
            }
            let op = u16::from_le_bytes([body[0], body[1]]);
            Ok((op, body[2..].to_vec()))
        }

        /// Send one packet (opcode + payload), encrypting with the current IV.
        pub fn send_packet(&mut self, opcode: u16, payload: &[u8]) -> Result<()> {
            let mut body = Vec::with_capacity(2 + payload.len());
            body.extend_from_slice(&opcode.to_le_bytes());
            body.extend_from_slice(payload);
            // Header uses the IV *before* encrypting advances it.
            let hdr = encode_header(body.len(), self.send.iv, self.handshake.version, true);
            self.send.encrypt(&mut body);
            self.stream.write_all(&hdr)?;
            self.stream.write_all(&body)?;
            self.stream.flush()
        }
    }
}

/// Walk an encrypted stream, decrypting up to `max` packets into (opcode, payload) pairs.
/// Stops cleanly at a truncated or malformed frame. Advances `cipher`'s IV per packet.
pub fn read_packets(cipher: &mut Cipher, stream: &[u8], max: usize) -> Vec<(u16, Vec<u8>)> {
    let mut out = Vec::new();
    let mut p = 0usize;
    while p + 4 <= stream.len() && out.len() < max {
        let len = decode_len(&stream[p..p + 4]);
        p += 4;
        if len == 0 || p + len > stream.len() {
            break;
        }
        let mut body = stream[p..p + len].to_vec();
        p += len;
        cipher.decrypt(&mut body);
        if body.len() >= 2 {
            let op = u16::from_le_bytes([body[0], body[1]]);
            out.push((op, body[2..].to_vec()));
        }
    }
    out
}
