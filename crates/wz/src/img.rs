//! WZ image (`.img`) property-tree parsing.
//!
//! An image is a serialized tree of typed properties. Extended properties
//! (type 9) carry their own byte length, so we always reseek to the block end
//! afterward - the same trick MapleLib uses to stay aligned even past nodes we
//! don't fully decode yet (Sound, and canvas pixel data).

use crate::crypto::WzKey;
use crate::Reader;
use flate2::read::ZlibDecoder;
use std::io::Read;

/// A bitmap node. Pixel data is left on disk (`data_off`/`data_len`); decoding
/// happens in a later step.
#[derive(Debug, Clone)]
pub struct Canvas {
    pub width: i32,
    pub height: i32,
    pub format: i32, // format + format2
    pub data_off: usize,
    pub data_len: usize,
    pub subs: Vec<(String, WzValue)>,
}

#[derive(Debug, Clone)]
pub enum WzValue {
    Null,
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    Str(String),
    Vector(i32, i32),
    Uol(String),
    Sub(Vec<(String, WzValue)>),
    Convex(Vec<WzValue>),
    Canvas(Canvas),
    Sound,
    UnknownExt(String),
    Unknown(u8),
}

/// Parse the image whose data starts at `base` into its root property list.
pub fn parse_image(r: &mut Reader, base: usize, key: &WzKey) -> WzValue {
    r.seek(base);
    let root_type = r.read_string_block(base, key);
    if root_type != "Property" {
        return WzValue::UnknownExt(format!("root type = {root_type:?}"));
    }
    r.read_u16(); // reserved
    WzValue::Sub(parse_prop_list(r, base, key))
}

fn parse_prop_list(r: &mut Reader, base: usize, key: &WzKey) -> Vec<(String, WzValue)> {
    let count = r.read_wz_int().max(0);
    let mut out = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let name = r.read_string_block(base, key);
        let val = parse_value(r, base, key);
        out.push((name, val));
    }
    out
}

fn parse_value(r: &mut Reader, base: usize, key: &WzKey) -> WzValue {
    let t = r.read_u8();
    match t {
        0 => WzValue::Null,
        2 | 11 => WzValue::Short(r.read_u16() as i16),
        3 | 19 => WzValue::Int(r.read_wz_int()),
        20 => WzValue::Long(r.read_wz_long()),
        4 => {
            let b = r.read_i8();
            if b == -128 {
                WzValue::Float(f32::from_bits(r.read_u32()))
            } else {
                WzValue::Float(b as f32)
            }
        }
        5 => WzValue::Double(f64::from_bits(r.read_u64())),
        8 => WzValue::Str(r.read_string_block(base, key)),
        9 => {
            let rlen = r.read_i32().max(0) as usize;
            let end = r.pos() + rlen;
            let v = parse_extended(r, base, key);
            r.seek(end); // stay aligned regardless of how much we decoded
            v
        }
        other => WzValue::Unknown(other),
    }
}

fn parse_extended(r: &mut Reader, base: usize, key: &WzKey) -> WzValue {
    let etype = r.read_string_block(base, key);
    match etype.as_str() {
        "Property" => {
            r.read_u16();
            WzValue::Sub(parse_prop_list(r, base, key))
        }
        "Canvas" => {
            r.read_u8(); // unknown
            let has_sub = r.read_u8();
            let subs = if has_sub == 1 {
                r.read_u16();
                parse_prop_list(r, base, key)
            } else {
                Vec::new()
            };
            let width = r.read_wz_int();
            let height = r.read_wz_int();
            let format = r.read_wz_int();
            let format2 = r.read_u8();
            r.read_i32(); // unknown
            let len = (r.read_i32() - 1).max(0) as usize;
            r.read_u8(); // unknown
            let data_off = r.pos();
            WzValue::Canvas(Canvas {
                width,
                height,
                format: format + format2 as i32,
                data_off,
                data_len: len,
                subs,
            })
        }
        "Shape2D#Vector2D" => WzValue::Vector(r.read_wz_int(), r.read_wz_int()),
        "Shape2D#Convex2D" => {
            let count = r.read_wz_int().max(0);
            let mut v = Vec::new();
            for _ in 0..count {
                v.push(parse_extended(r, base, key));
            }
            WzValue::Convex(v)
        }
        "Sound_DX8" => WzValue::Sound, // skipped via the type-9 block-end reseek
        "UOL" => {
            r.read_u8();
            WzValue::Uol(r.read_string_block(base, key))
        }
        other => WzValue::UnknownExt(other.to_string()),
    }
}

/// Collect every canvas in a value tree (depth-first), including canvas sub-nodes.
pub fn collect_canvases<'a>(v: &'a WzValue, out: &mut Vec<&'a Canvas>) {
    match v {
        WzValue::Canvas(c) => {
            out.push(c);
            for (_, s) in &c.subs {
                collect_canvases(s, out);
            }
        }
        WzValue::Sub(list) => {
            for (_, cv) in list {
                collect_canvases(cv, out);
            }
        }
        WzValue::Convex(items) => {
            for it in items {
                collect_canvases(it, out);
            }
        }
        _ => {}
    }
}

/// Decode a canvas node into RGBA8888. `data` is the whole WZ file buffer.
/// Returns (width, height, rgba). None if the format is unsupported or data is bad.
pub fn decode_canvas(data: &[u8], c: &Canvas, key: &WzKey) -> Option<(u32, u32, Vec<u8>)> {
    if c.data_off + c.data_len > data.len() || c.data_len < 2 {
        return None;
    }
    let raw = &data[c.data_off..c.data_off + c.data_len];

    // Either a plain zlib stream (header 0x78 xx) or chunk-encrypted blocks that,
    // once XOR-decrypted with the keystream, concatenate into the zlib stream.
    let zlib: std::borrow::Cow<[u8]> = if raw[0] == 0x78 && matches!(raw[1], 0x01 | 0x5E | 0x9C | 0xDA)
    {
        std::borrow::Cow::Borrowed(raw)
    } else {
        let mut out = Vec::with_capacity(raw.len());
        let mut p = 0usize;
        while p + 4 <= raw.len() {
            let blen = i32::from_le_bytes(raw[p..p + 4].try_into().unwrap()) as usize;
            p += 4;
            if blen == 0 || p + blen > raw.len() {
                break;
            }
            for j in 0..blen {
                out.push(raw[p + j] ^ key.at(j));
            }
            p += blen;
        }
        std::borrow::Cow::Owned(out)
    };

    let mut dec = ZlibDecoder::new(&zlib[..]);
    let mut pixels = Vec::new();
    dec.read_to_end(&mut pixels).ok()?;

    let w = c.width.max(0) as u32;
    let h = c.height.max(0) as u32;
    let rgba = convert_format(&pixels, w, h, c.format)?;
    Some((w, h, rgba))
}

/// Convert raw WZ pixels of a given format into RGBA8888.
fn convert_format(px: &[u8], w: u32, h: u32, fmt: i32) -> Option<Vec<u8>> {
    let n = (w as usize) * (h as usize);
    if n == 0 {
        return None;
    }
    let mut out = vec![0u8; n * 4];
    match fmt {
        1 => {
            // BGRA4444, 2 bytes/pixel
            if px.len() < n * 2 {
                return None;
            }
            for i in 0..n {
                let lo = px[2 * i];
                let hi = px[2 * i + 1];
                out[4 * i] = (hi & 0x0F) * 17; // R
                out[4 * i + 1] = ((lo >> 4) & 0x0F) * 17; // G
                out[4 * i + 2] = (lo & 0x0F) * 17; // B
                out[4 * i + 3] = ((hi >> 4) & 0x0F) * 17; // A
            }
        }
        2 => {
            // BGRA8888
            if px.len() < n * 4 {
                return None;
            }
            for i in 0..n {
                out[4 * i] = px[4 * i + 2]; // R
                out[4 * i + 1] = px[4 * i + 1]; // G
                out[4 * i + 2] = px[4 * i]; // B
                out[4 * i + 3] = px[4 * i + 3]; // A
            }
        }
        513 => {
            // RGB565
            if px.len() < n * 2 {
                return None;
            }
            for i in 0..n {
                let v = (px[2 * i] as u16) | ((px[2 * i + 1] as u16) << 8);
                let r = ((v >> 11) & 0x1F) as u32;
                let g = ((v >> 5) & 0x3F) as u32;
                let b = (v & 0x1F) as u32;
                out[4 * i] = ((r * 255) / 31) as u8;
                out[4 * i + 1] = ((g * 255) / 63) as u8;
                out[4 * i + 2] = ((b * 255) / 31) as u8;
                out[4 * i + 3] = 255;
            }
        }
        517 => {
            // one RGB565 value per 16x16 block, blocks row-major
            let bw = w as usize;
            let bh = h as usize;
            let mut idx = 0usize;
            let mut by = 0usize;
            while by < bh {
                let mut bx = 0usize;
                while bx < bw {
                    if idx * 2 + 1 >= px.len() {
                        break;
                    }
                    let v = (px[idx * 2] as u16) | ((px[idx * 2 + 1] as u16) << 8);
                    idx += 1;
                    let r = (((v >> 11) & 0x1F) * 255 / 31) as u8;
                    let g = (((v >> 5) & 0x3F) * 255 / 63) as u8;
                    let b = ((v & 0x1F) * 255 / 31) as u8;
                    for dy in 0..16 {
                        for dx in 0..16 {
                            let (x, y2) = (bx + dx, by + dy);
                            if x < bw && y2 < bh {
                                let o = (y2 * bw + x) * 4;
                                out[o] = r;
                                out[o + 1] = g;
                                out[o + 2] = b;
                                out[o + 3] = 255;
                            }
                        }
                    }
                    bx += 16;
                }
                by += 16;
            }
        }
        _ => return None, // DXT handled later
    }
    Some(out)
}
