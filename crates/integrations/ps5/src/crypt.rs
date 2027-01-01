//! The two kinds of encryption of Remote Play: that of its messages over TCP, and that of its packets over UDP.

use crate::keys;
use aes::cipher::{generic_array::GenericArray, BlockEncrypt, KeyInit};
use aes::Aes128;
use aes_gcm::aead::consts::U16;
use aes_gcm::aead::Aead as _;
use aes_gcm::AesGcm;
use ring::{digest, hmac};

pub(crate) type Block = [u8; 16];

pub(crate) fn random<const N: usize>() -> [u8; N] {
    use ring::rand::{SecureRandom, SystemRandom};
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).expect("the system has randomness");
    bytes
}

pub(crate) fn hmac(key: &[u8], parts: &[&[u8]]) -> [u8; 32] {
    let mut all = hmac::Context::with_key(&hmac::Key::new(hmac::HMAC_SHA256, key));
    parts.iter().for_each(|part| all.update(part));
    all.sign().as_ref().try_into().expect("as long as it is to be")
}

fn first(hash: [u8; 32]) -> Block {
    hash[..16].try_into().expect("half of it")
}

fn enciphered(key: &Aes128, block: Block) -> Block {
    let mut block = GenericArray::from(block);
    key.encrypt_block(&mut block);
    block.into()
}

/// AES-128 in CFB mode, a whole block fed back.
fn cfb(key: &Block, start: Block, data: &[u8], encrypts: bool) -> Vec<u8> {
    let (key, mut last) = (Aes128::new(key.into()), start);
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.chunks(16) {
        let done: Vec<u8> = chunk.iter().zip(enciphered(&key, last)).map(|(d, k)| d ^ k).collect();
        if let Ok(whole) = <Block>::try_from(if encrypts { &done } else { chunk }) {
            last = whole;
        }
        out.extend(done);
    }
    out
}

/// What is said over TCP. Each message has a number, for either way.
#[derive(Clone)]
pub(crate) struct Messages {
    key: Block,
    nonce: Block,
    sent: u64,
    heard: u64,
}

impl Messages {
    pub(crate) fn new(key: Block, nonce: Block) -> Self {
        Self { key, nonce, sent: 0, heard: 0 }
    }

    fn start(&self, number: u64) -> Block {
        first(hmac(&keys::IV, &[&self.nonce, &number.to_be_bytes()]))
    }

    pub(crate) fn encrypt(&mut self, message: &[u8]) -> Vec<u8> {
        self.sent += 1;
        self.encrypt_as(self.sent - 1, message)
    }

    pub(crate) fn encrypt_as(&self, number: u64, message: &[u8]) -> Vec<u8> {
        cfb(&self.key, self.start(number), message, true)
    }

    pub(crate) fn decrypt(&mut self, message: &[u8]) -> Vec<u8> {
        self.heard += 1;
        cfb(&self.key, self.start(self.heard - 1), message, false)
    }
}

/// Counts on from `iv`, whose lowest byte is the first.
fn counted(iv: &Block, by: u64) -> Block {
    u128::from_le_bytes(*iv).wrapping_add(u128::from(by)).to_le_bytes()
}

/// So many bytes are signed with the same key.
const SIGNED_WITH_ONE: u64 = 45_000;
const BETWEEN_KEYS: u64 = 44_910;

fn signing_key(number: u64, key: &Block, iv: &Block) -> Block {
    let hash = digest::digest(&digest::SHA256, &[*key, counted(iv, number * BETWEEN_KEYS)].concat());
    let (a, b) = hash.as_ref().split_at(16);
    std::array::from_fn(|i| a[i] ^ b[i])
}

/// What one end sends over UDP: signed, and the buttons encrypted too. `at` counts the bytes, as both ends do.
pub(crate) struct Packets {
    key: Block,
    iv: Block,
    signs: Block,
    pub(crate) at: u64,
}

/// Which end a key is of.
pub(crate) const REMOTE: u8 = 2;
#[cfg(test)]
pub(crate) const CONSOLE: u8 = 3;

impl Packets {
    pub(crate) fn new(handshake: &Block, secret: &[u8], of: u8) -> Self {
        let both = hmac(secret, &[&[1, of, 0], handshake, &[1, 0]]);
        let (key, iv) = (first(both), both[16..].try_into().expect("the other half"));
        Self { key, iv, signs: signing_key(0, &key, &iv), at: 0 }
    }

    pub(crate) fn sign(&self, packet: &[u8]) -> [u8; 4] {
        let key = match self.at.saturating_sub(1) / SIGNED_WITH_ONE {
            0 => self.signs,
            number => signing_key(number, &self.signs, &self.iv),
        };
        let nonce = counted(&self.iv, self.at / 16);
        let signed = AesGcm::<Aes128, U16>::new(&key.into()).encrypt(&nonce.into(), aes_gcm::aead::Payload { msg: &[], aad: packet }).expect("there is nothing to encrypt");
        signed[..4].try_into().expect("it is of sixteen")
    }

    /// Either way, as it only covers them.
    pub(crate) fn cover(&self, data: &[u8]) -> Vec<u8> {
        let key = Aes128::new(&self.key.into());
        let (from, skipped) = (self.at / 16 + 1, (self.at % 16) as usize);
        let cover = (from..).flat_map(|n| enciphered(&key, counted(&self.iv, n))).skip(skipped);
        data.iter().zip(cover).map(|(d, c)| d ^ c).collect()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn hex<T: FromIterator<u8>>(text: &str) -> T {
        let digits: Vec<u8> = text.bytes().filter(u8::is_ascii_hexdigit).collect();
        digits.chunks(2).map(|two| u8::from_str_radix(std::str::from_utf8(two).unwrap(), 16).unwrap()).collect()
    }

    fn block(text: &str) -> Block {
        hex::<Vec<u8>>(text).try_into().unwrap()
    }

    /// The values are those of pyremoteplay's own tests (tests/test_crypt.py).
    #[test]
    fn packets_are_signed_and_covered_as_the_reference_does() {
        let handshake = block("fc5d4ba03a353abb6a7fac791b17bb34");
        let secret: Vec<u8> = hex("b81c6146e749738c9630ca13ff71e59b3bf94198d467a5a2bc7804928143ec1d");
        let mut local = Packets::new(&handshake, &secret, REMOTE);
        let first: Vec<u8> = hex("0010b4b3080000000000000000030000 1010b4b308000190 0000000000");
        assert_eq!(local.sign(&first), [0x7b, 0x06, 0xb2, 0x0a]);
        local.at = 29;
        assert_eq!(local.sign(&hex::<Vec<u8>>("0010b4b3080000000000000000000100 0f1172f4b3000900 0000080e")), [0x05, 0xb7, 0xaf, 0x62]);
        local.at = 31;
        assert_eq!(local.sign(&hex::<Vec<u8>>("0010b4b3080000000000000000030000 1010b4b309000190 0000000000")), [0x8d, 0x79, 0xa4, 0xee]);
        local.at = 0xa3;
        let state: Vec<u8> = hex("a0ff7fff7fff7fff7f9999ff7ffef7ef1f 0000000000000000");
        assert_eq!(local.cover(&state), hex::<Vec<u8>>("852060f226be5a09 799366b54b47c1a4 44d00769f0164ff8 29"));
        let mut console = Packets::new(&handshake, &secret, CONSOLE);
        console.at = 16;
        assert_eq!(console.sign(&hex::<Vec<u8>>("001172f4b20000000000000000030000 101172f4b3000190 0000000000")), [0xb9, 0x5f, 0x9f, 0x2c]);
        let (key, iv) = (block("beeba0f03d05707d3ac73cd732b94801"), block("e87187e763e0df463dc2024a2cd29c45"));
        assert_eq!(signing_key(1, &key, &iv), block("e3db92d9ddd36899aefd9b15e1a6878b"));
    }

    #[test]
    fn messages_go_both_ways_each_by_its_number() {
        let (mut one, mut other) = (Messages::new([7; 16], [9; 16]), Messages::new([7; 16], [9; 16]));
        for message in [&b"short"[..], &[0xAB; 16], &[1; 99]] {
            let sent = one.encrypt(message);
            assert_ne!(sent, message);
            assert_eq!(other.decrypt(&sent), message);
        }
        assert_ne!(one.encrypt(b"short"), one.encrypt(b"short"));
        // NIST SP 800-38A, F.3.13: CFB128-AES128.
        let (key, iv) = (block("2b7e151628aed2a6abf7158809cf4f3c"), block("000102030405060708090a0b0c0d0e0f"));
        let plain: Vec<u8> = hex("6bc1bee22e409f96e93d7e117393172a ae2d8a571e03ac9c9eb76fac45af8e51");
        let secret: Vec<u8> = hex("3b3fd92eb72dad20333449f8e83cfb4a c8a64537a0b3a93fcde3cdad9f1ce58b");
        assert_eq!((cfb(&key, iv, &plain, true), cfb(&key, iv, &secret, false)), (secret, plain));
    }
}
