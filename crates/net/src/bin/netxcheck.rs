//! Cross-check: encrypt a login packet with a FIXED IV so Cosmic's Java can decrypt it.
use net::*;
fn hx(b: &[u8]) -> String { b.iter().map(|x| format!("{x:02x}")).collect() }
fn main() {
    let iv = [0x46u8, 0x72, 0x7a, 0x33];
    let mut body: Vec<u8> = vec![0x01, 0x00];
    for s in ["admin", "admin"] {
        body.extend_from_slice(&(s.len() as u16).to_le_bytes());
        body.extend_from_slice(s.as_bytes());
    }
    body.extend_from_slice(&[0u8; 6]);
    body.extend_from_slice(&[0u8; 4]);
    println!("plain = {}", hx(&body));
    let hdr = encode_header(body.len(), iv, 83, true);
    let mut enc = body.clone();
    let mut c = Cipher::new(iv);
    c.encrypt(&mut enc);
    println!("hdr   = {}", hx(&hdr));
    println!("enc   = {}", hx(&enc));
}
