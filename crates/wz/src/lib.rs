//! Minimal WZ reader.
//!
//! Increment 1: file header + version detection.
//! Increment 2: string/name decryption (AES keystream + rolling mask) and the
//!              directory tree, with automatic region-key detection.
//!
//! Developed against real v83 GMS `.wz` files as test fixtures.
//! Next: WZ image (`.img`) property parsing and canvas (bitmap) decoding.

#![allow(dead_code)]

pub mod crypto;
pub mod img;
pub mod mob;
pub mod paperdoll;

use std::fs;
use std::path::Path;

/// A cursor over an in-memory byte buffer with WZ-specific read helpers.
pub struct Reader {
    data: Vec<u8>,
    pos: usize,
}

impl Reader {
    pub fn new(data: Vec<u8>) -> Self {
        Reader { data, pos: 0 }
    }
    pub fn pos(&self) -> usize {
        self.pos
    }
    pub fn seek(&mut self, p: usize) {
        self.pos = p;
    }
    pub fn len(&self) -> usize {
        self.data.len()
    }
    /// The whole underlying buffer (canvas data offsets are absolute into this).
    pub fn all(&self) -> &[u8] {
        &self.data
    }

    pub fn read_u8(&mut self) -> u8 {
        let b = self.data[self.pos];
        self.pos += 1;
        b
    }
    pub fn read_i8(&mut self) -> i8 {
        self.read_u8() as i8
    }
    pub fn read_u16(&mut self) -> u16 {
        let v = u16::from_le_bytes([self.data[self.pos], self.data[self.pos + 1]]);
        self.pos += 2;
        v
    }
    pub fn read_u32(&mut self) -> u32 {
        let v = u32::from_le_bytes(self.data[self.pos..self.pos + 4].try_into().unwrap());
        self.pos += 4;
        v
    }
    pub fn read_i32(&mut self) -> i32 {
        self.read_u32() as i32
    }
    pub fn read_u64(&mut self) -> u64 {
        let v = u64::from_le_bytes(self.data[self.pos..self.pos + 8].try_into().unwrap());
        self.pos += 8;
        v
    }
    pub fn read_i64(&mut self) -> i64 {
        self.read_u64() as i64
    }

    /// WZ "compressed" 32-bit int: one signed byte, or a marker (-128) then a full i32.
    pub fn read_wz_int(&mut self) -> i32 {
        let b = self.read_i8();
        if b == -128 {
            self.read_i32()
        } else {
            b as i32
        }
    }
    /// WZ "compressed" 64-bit long.
    pub fn read_wz_long(&mut self) -> i64 {
        let b = self.read_i8();
        if b == -128 {
            self.read_i64()
        } else {
            b as i64
        }
    }

    /// Null-terminated ASCII string (used by the header copyright field).
    pub fn read_cstr(&mut self) -> String {
        let start = self.pos;
        while self.pos < self.data.len() && self.data[self.pos] != 0 {
            self.pos += 1;
        }
        let s = String::from_utf8_lossy(&self.data[start..self.pos]).into_owned();
        if self.pos < self.data.len() {
            self.pos += 1; // skip the NUL
        }
        s
    }

    /// Decode a WZ-obfuscated absolute offset at the current position (consumes 4 bytes).
    pub fn read_offset(&mut self, fstart: u32, version_hash: u32) -> u32 {
        let p = self.pos as u32;
        let mut offset = p.wrapping_sub(fstart) ^ 0xFFFF_FFFF;
        offset = offset.wrapping_mul(version_hash);
        offset = offset.wrapping_sub(0x581C_3F6D); // WZ offset constant
        offset = offset.rotate_left(offset & 0x1F);
        let enc = self.read_u32();
        offset ^= enc;
        offset = offset.wrapping_add(fstart.wrapping_mul(2));
        offset
    }

    /// A WZ-encoded string: signed-byte length header, ASCII or UTF-16, decrypted
    /// with the rolling 0xAA/0xAAAA mask XORed with the region keystream.
    pub fn read_wz_string(&mut self, key: &crypto::WzKey) -> String {
        let marker = self.read_i8();
        if marker == 0 {
            return String::new();
        }
        if marker > 0 {
            // unicode (UTF-16LE)
            let len = if marker == 127 {
                self.read_i32() as usize
            } else {
                marker as usize
            };
            let mut mask: u16 = 0xAAAA;
            let mut out = String::with_capacity(len);
            for i in 0..len {
                let mut c = self.read_u16();
                c ^= mask;
                c ^= ((key.at(i * 2 + 1) as u16) << 8) | key.at(i * 2) as u16;
                mask = mask.wrapping_add(1);
                out.push(char::from_u32(c as u32).unwrap_or('\u{FFFD}'));
            }
            out
        } else {
            // ascii
            let len = if marker == -128 {
                self.read_i32() as usize
            } else {
                (-(marker as i32)) as usize
            };
            let mut mask: u8 = 0xAA;
            let mut bytes = Vec::with_capacity(len);
            for i in 0..len {
                let mut b = self.read_u8();
                b ^= mask;
                b ^= key.at(i);
                mask = mask.wrapping_add(1);
                bytes.push(b);
            }
            String::from_utf8_lossy(&bytes).into_owned()
        }
    }

    /// A WZ "string block" used inside images: a tag byte selecting an inline
    /// string (0x00/0x73) or a reference to one stored at image_base + i32 (0x01/0x1B).
    pub fn read_string_block(&mut self, image_base: usize, key: &crypto::WzKey) -> String {
        let tag = self.read_u8();
        match tag {
            0x00 | 0x73 => self.read_wz_string(key),
            0x01 | 0x1B => {
                let off = self.read_i32();
                let saved = self.pos;
                self.seek(image_base + off as usize);
                let s = self.read_wz_string(key);
                self.seek(saved);
                s
            }
            _ => String::new(),
        }
    }
}

/// A parsed WZ file header plus its resolved version.
pub struct WzFile {
    pub reader: Reader,
    pub file_size: u64,
    pub fstart: u32,
    pub copyright: String,
    pub enc_version: u16,
    pub version: u16,
    pub version_hash: u32,
}

/// The MapleStory version hash: fold the decimal digits of the version.
fn version_hash(v: u16) -> u32 {
    let mut hash: u32 = 0;
    for b in v.to_string().bytes() {
        hash = hash.wrapping_mul(32).wrapping_add(b as u32).wrapping_add(1);
    }
    hash
}

/// The single-byte "encrypted version" derived from a version hash.
fn enc_version_of(hash: u32) -> u16 {
    let a = (hash >> 24) & 0xFF;
    let b = (hash >> 16) & 0xFF;
    let c = (hash >> 8) & 0xFF;
    let d = hash & 0xFF;
    (0xFF ^ a ^ b ^ c ^ d) as u16
}

/// What a directory entry points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Dir,
    Image,
}

/// One entry in a WZ directory.
#[derive(Debug)]
pub struct Entry {
    pub name: String,
    pub kind: Kind,
    pub size: i32,
    pub checksum: i32,
    pub offset: u32,
}

impl WzFile {
    pub fn open<P: AsRef<Path>>(path: P) -> std::io::Result<WzFile> {
        let data = fs::read(path)?;
        let mut r = Reader::new(data);

        let sig = [r.read_u8(), r.read_u8(), r.read_u8(), r.read_u8()];
        assert_eq!(&sig, b"PKG1", "not a WZ file (bad signature)");

        let file_size = r.read_u64();
        let fstart = r.read_u32();
        let copyright = r.read_cstr();

        r.seek(fstart as usize);
        let enc_version = r.read_u16();

        let mut version = 0u16;
        let mut vhash = 0u32;
        for v in 1..=1000u16 {
            let h = version_hash(v);
            if enc_version_of(h) == enc_version {
                version = v;
                vhash = h;
                if v == 83 {
                    break;
                }
            }
        }

        Ok(WzFile {
            reader: r,
            file_size,
            fstart,
            copyright,
            enc_version,
            version,
            version_hash: vhash,
        })
    }

    /// Every version whose hash matches this file's encoded version byte.
    pub fn version_candidates(&self) -> Vec<u16> {
        (1..=1000u16)
            .filter(|&v| enc_version_of(version_hash(v)) == self.enc_version)
            .collect()
    }

    /// Parse the entries of the directory at the current reader position.
    pub fn parse_directory(&mut self, key: &crypto::WzKey) -> Vec<Entry> {
        let fstart = self.fstart;
        let vhash = self.version_hash;
        let count = self.reader.read_wz_int();
        let mut entries = Vec::new();
        for _ in 0..count {
            let mut ty = self.reader.read_u8();
            let name;
            match ty {
                1 => {
                    // unknown: skip its fixed payload and move on
                    self.reader.read_i32();
                    self.reader.read_u16();
                    self.reader.read_offset(fstart, vhash);
                    continue;
                }
                2 => {
                    // deduplicated name: type+name live elsewhere, offset from fstart
                    let str_off = self.reader.read_i32();
                    let saved = self.reader.pos();
                    self.reader.seek((fstart as i64 + str_off as i64) as usize);
                    ty = self.reader.read_u8();
                    name = self.reader.read_wz_string(key);
                    self.reader.seek(saved);
                }
                3 | 4 => {
                    name = self.reader.read_wz_string(key);
                }
                _ => break, // unexpected: stop rather than run off the rails
            }
            let size = self.reader.read_wz_int();
            let checksum = self.reader.read_wz_int();
            let offset = self.reader.read_offset(fstart, vhash);
            let kind = if ty == 3 { Kind::Dir } else { Kind::Image };
            entries.push(Entry {
                name,
                kind,
                size,
                checksum,
                offset,
            });
        }
        entries
    }

    /// Parse the root directory (which begins right after the 2-byte version header).
    pub fn read_root(&mut self, key: &crypto::WzKey) -> Vec<Entry> {
        self.reader.seek(self.fstart as usize + 2);
        self.parse_directory(key)
    }

    /// Walk a slash-path of directory names to an image, returning (name, offset).
    /// e.g. ["Consume", "0200.img"]. Intermediate segments must be directories.
    pub fn find_image_path(&mut self, path: &[&str], key: &crypto::WzKey) -> Option<(String, usize)> {
        self.reader.seek(self.fstart as usize + 2);
        let mut entries = self.parse_directory(key);
        for (i, seg) in path.iter().enumerate() {
            let e = entries.into_iter().find(|e| e.name == *seg)?;
            if i == path.len() - 1 {
                return Some((e.name, e.offset as usize));
            }
            if e.kind != Kind::Dir {
                return None;
            }
            self.reader.seek(e.offset as usize);
            entries = self.parse_directory(key);
        }
        None
    }

    /// Try each region IV and pick the one whose root-directory names look sane.
    pub fn detect_iv(&mut self) -> [u8; 4] {
        for iv in [crypto::IV_GMS, crypto::IV_NONE, crypto::IV_MSEA] {
            let key = crypto::WzKey::new(iv, 0x10000);
            let entries = self.read_root(&key);
            if !entries.is_empty() && entries.iter().all(|e| is_printable_name(&e.name)) {
                return iv;
            }
        }
        crypto::IV_GMS
    }
}

fn is_printable_name(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_graphic() || c == ' ')
}
