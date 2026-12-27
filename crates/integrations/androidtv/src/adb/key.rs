//! The key a box knows this client by over ADB: the pairing's own, so there is nothing more to keep. ADB takes the
//! public half in a form of its own (`libcrypto_utils/android_pubkey.cpp`), and signs its tokens as if they were SHA-1
//! hashes.

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use rsa::pkcs8::DecodePrivateKey;
use rsa::traits::PublicKeyParts;
use rsa::{BigUint, Pkcs1v15Sign, RsaPrivateKey, RsaPublicKey};

/// A 2048-bit modulus, the only size ADB takes.
const MODULUS: usize = 256;
pub(crate) const TOKEN: usize = 20;
/// What the box lists the key under.
const OWNER: &str = "r3cui";
/// PKCS #1's name for SHA-1, which goes before the hash in a signature.
const SHA1: [u8; 15] = [0x30, 0x21, 0x30, 0x09, 0x06, 0x05, 0x2b, 0x0e, 0x03, 0x02, 0x1a, 0x05, 0x00, 0x04, 0x14];

fn scheme() -> Pkcs1v15Sign {
    Pkcs1v15Sign { hash_len: Some(TOKEN), prefix: SHA1.into() }
}

#[derive(Clone)]
pub(crate) struct Key(RsaPrivateKey);

impl Key {
    /// `None` for a key ADB has no use for.
    pub(crate) fn from_pem(pem: &str) -> Option<Self> {
        RsaPrivateKey::from_pkcs8_pem(pem).ok().filter(|key| key.size() == MODULUS).map(Self)
    }

    /// Answers a box's token; `None` for one of another length.
    pub(crate) fn sign(&self, token: &[u8]) -> Option<Vec<u8>> {
        self.0.sign(scheme(), token).ok()
    }

    /// The public half as a box takes it, with whose it is.
    pub(crate) fn public(&self) -> String {
        format!("{} {OWNER}", STANDARD.encode(encode(&self.0.to_public_key())))
    }
}

/// `x` in `size` bytes, the lowest first.
fn little(x: &BigUint, size: usize) -> Vec<u8> {
    let mut bytes = x.to_bytes_le();
    bytes.resize(size, 0);
    bytes
}

/// The modulus in words, −1/n mod 2³², n, 2⁴⁰⁹⁶ mod n and the exponent, all lowest byte first.
fn encode(key: &RsaPublicKey) -> Vec<u8> {
    let n = little(key.n(), MODULUS);
    let lowest = u32::from_le_bytes([n[0], n[1], n[2], n[3]]);
    // Newton's way: each round doubles how many bits of the inverse are right.
    let inverse = (0..5).fold(lowest, |x, _| x.wrapping_mul(2u32.wrapping_sub(lowest.wrapping_mul(x))));
    let rr = (BigUint::from(1u8) << (MODULUS * 16)) % key.n();
    let words = (MODULUS / 4) as u32;
    [&words.to_le_bytes()[..], &inverse.wrapping_neg().to_le_bytes(), &n, &little(&rr, MODULUS), &little(key.e(), 4)].concat()
}

/// A box's side: whether `signature` is `token` signed by the key a client gave as `public`.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn signed_by(public: &str, token: &[u8], signature: &[u8]) -> bool {
    let bytes = public.split(' ').next().and_then(|key| STANDARD.decode(key).ok()).filter(|b| b.len() == 12 + 2 * MODULUS);
    let key = bytes.and_then(|b| RsaPublicKey::new(BigUint::from_bytes_le(&b[8..8 + MODULUS]), BigUint::from_bytes_le(&b[8 + 2 * MODULUS..])).ok());
    key.is_some_and(|key| key.verify(scheme(), token, signature).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    // A key made for this test with openssl, by its two primes. Its public form was worked out from the definition by a
    // program of its own, and the signature of `TOKEN_OF` is openssl's (`dgst -sha1 -sign`).
    const P: &str = "e598a065b74e36718345b97765f96ab8b569ce2e96d8ef20ac217d4b708221b1ba0506c6556f2ab51f8a553c12b679a3c90c6ace2ced66485eaa28aac6f9f1b7e53036f0b9b4e481093193b532816256e08be2c21751ea6340c1fc8dbb5bdd78b1d08a080451edfc2858527e698f9e5fd4e2eaa9c2121b6cc6d768aab0745b3b";
    const Q: &str = "e1550e7ed0c5aa29b915f75386c5dea4cb81f0068dceb75a5cedf621d4d95b1f6b085eb54113c7f9a703942025656ae3850b16289ba5ce1e40ad53a4db4c2d6e84833a8e93b54f180f84ff8445045f5a1818b05283ed86b989a1e8cc0c98e62eec3e79917468a48db083df5d0e47b291ce4016b809c44b819de9063fe57b5797";
    const PUBLIC: &str = "QAAAAPuPmP7N3Ps7rnH01ZVYs/VlgiCy345/iMQRTBTXNVv16oRq1K0UqFYPWwBy2gVogUKeL/rrK0lGUAbpUBD8g9ix5UNkefJfTTpbUfU4+uqM1KgTGn2mxIev3pN01oF95agXwQ2MsFu8zban9NpXiKrfpI00C30jjatqq1iPNAFNkqOOhwLr1X9OOgY9CEb9COecGskojym1keug7vqdOwI4NI3No1K/vax2+EWX2vjwnRhPfpzR9Wu0D1RLxy9TCOhqKkQw8Zva6ulq0nmpn8u6BvNQdPMOC5GMC0IHwz7PeCJJ8FT9pHdA/r8WxdXq/QvTG+JXtVgz5bWzMEtmA72mbRfKsPxItrjK6D+yqoj+e+B1g8uaEeXsyxi9fVpXogqEhC16+o6yz/+i0IhpWlIwweYLUQAKZ6JZE5x9LhHoEc/hQ6uGfRTRUi0e9wHOjW9a+zcpOevt2VmpNQ0bXQ2agAb0xrFp0XemY3mL3ON74OfAX3TCDhYiu4UVvZIsBEO+8NMt8U/bF462Vup5edz++joV4YjHDdmdY+3l+DH+DpX3H3u2XtVsvLJvBSCBDCyluBO6aK046hH4SZdZxEbnfvIGXHpFou0eGXEqWDYuGwVOwNgMW/CbDKvxVyvUIfDfg85BdgBY16Troe4i3u6Qv6cEiizJzM4U5Ispz7WVkPRTVAEAAQA=";
    const TOKEN_OF: &str = "693dd16836d1a7269d6d666145bd978dc7d7619d";
    const SIGNATURE: &str = "5ee70d7b167cbfd9b17f7e9b541d85707ece3134c76d4ecf56c953a7404698f875477093773bffac54986cd832d3ce44cb2e7eab622105f7b28947a104698896b0e23ed1a3aeeeb8729398f3dfef1c04c7a4ec4ad81afd0a1790d22a84532baa707efde5710f4c8d1e9affe5c8c8ce94787bce191d8ff605f079d1a40b4843399a4f5b3a194bd721d440c8aa7bd304bc256596e84fe08226fd24e8ab6fdbb4b8d5f2b210872c2acfe5f9bdd8e90e3e94763b881e906eb67ba5589d1736c2d97df53dcfcefe8bd142067045ce036acadbb308bea9858bc65f95d28c91748653e763bd624b5d659e2de741bfeb6a4c62ec2a67c37a6ae31e50da28c8e3a92f1018";

    fn hex(text: &str) -> Vec<u8> {
        (0..text.len()).step_by(2).map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap()).collect()
    }

    fn key() -> Key {
        let number = |text: &str| BigUint::from_bytes_be(&hex(text));
        Key(RsaPrivateKey::from_p_q(number(P), number(Q), BigUint::from(65537u32)).unwrap())
    }

    #[test]
    fn the_public_half_is_as_android_lays_it_out() {
        assert_eq!(key().public(), format!("{PUBLIC} r3cui"));
    }

    #[test]
    fn a_token_is_signed_as_openssl_signs_a_hash() {
        let (token, signature) = (hex(TOKEN_OF), hex(SIGNATURE));
        assert_eq!(key().sign(&token).as_deref(), Some(&signature[..]));
        assert_eq!(key().sign(b"short"), None);
        assert!(signed_by(PUBLIC, &token, &signature));
        assert!(!signed_by(PUBLIC, &[0; TOKEN], &signature), "another token");
        assert!(!signed_by("not a key", &token, &signature));
    }

    #[test]
    fn the_pairings_own_key_serves() {
        let credentials = crate::Credentials::generate().unwrap();
        let key = Key::from_pem(&credentials.key_pem).unwrap();
        assert!(signed_by(&key.public(), &[7; TOKEN], &key.sign(&[7; TOKEN]).unwrap()));
        assert!(Key::from_pem("no key").is_none());
    }
}
