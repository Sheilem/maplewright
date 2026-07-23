//! WZ string/canvas keystream: AES-256 in chained-ECB, seeded by a region IV.
//! A zero IV means the file is unencrypted, so the keystream is all zeros and only
//! the rolling 0xAA/0xAAAA mask applies.

use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockEncrypt, KeyInit};
use aes::Aes256;

/// The 32-byte AES-256 key MapleStory uses. It is the "trimmed" UserKey: only
/// UserKey[0,16,32,48,64,80,96,112] survive, landing at key indices 0,4,8,...,28,
/// with every other byte zero (see MapleLib getTrimmedUserKey).
pub const AES_KEY: [u8; 32] = [
    0x13, 0x00, 0x00, 0x00, 0x08, 0x00, 0x00, 0x00, 0x06, 0x00, 0x00, 0x00, 0xB4, 0x00, 0x00, 0x00,
    0x1B, 0x00, 0x00, 0x00, 0x0F, 0x00, 0x00, 0x00, 0x33, 0x00, 0x00, 0x00, 0x52, 0x00, 0x00, 0x00,
];

pub const IV_GMS: [u8; 4] = [0x4D, 0x23, 0xC7, 0x2B];
pub const IV_MSEA: [u8; 4] = [0xB9, 0x7D, 0x63, 0xE9];
pub const IV_NONE: [u8; 4] = [0x00, 0x00, 0x00, 0x00];

/// A generated keystream that decrypted strings and canvases are XORed against.
pub struct WzKey {
    stream: Vec<u8>,
}

impl WzKey {
    /// Generate at least `len` bytes of keystream for the given 4-byte IV.
    pub fn new(iv4: [u8; 4], len: usize) -> WzKey {
        let mut stream = vec![0u8; (len + 15) & !15];
        if iv4 != IV_NONE {
            let cipher = Aes256::new(GenericArray::from_slice(&AES_KEY));
            // IV expanded to a 16-byte block by repeating the 4 bytes.
            let mut block = [0u8; 16];
            for i in 0..16 {
                block[i] = iv4[i % 4];
            }
            let mut off = 0;
            while off < stream.len() {
                let mut ga = GenericArray::clone_from_slice(&block);
                cipher.encrypt_block(&mut ga);
                stream[off..off + 16].copy_from_slice(&ga);
                block.copy_from_slice(&ga); // chain: next input is this output
                off += 16;
            }
        }
        WzKey { stream }
    }

    #[inline]
    pub fn at(&self, i: usize) -> u8 {
        self.stream.get(i).copied().unwrap_or(0)
    }
}
