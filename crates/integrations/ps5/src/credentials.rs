use crate::crypt::Block;
use std::fmt;
use std::str::FromStr;

/// What pairing gives this remote: a key to say who it is, and one to speak with.
#[derive(Clone, PartialEq, Eq)]
pub struct Credentials {
    /// As the console gave it: digits that stand for the letters of a number in hexadecimal digits.
    pub(crate) registered: String,
    pub(crate) key: Block,
}

impl fmt::Debug for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Credentials")
    }
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub(crate) fn from_hex(text: &str) -> Option<Vec<u8>> {
    let whole = text.len().is_multiple_of(2) && text.bytes().all(|b| b.is_ascii_hexdigit());
    whole.then(|| text.as_bytes().chunks(2).filter_map(|two| u8::from_str_radix(std::str::from_utf8(two).ok()?, 16).ok()).collect())
}

impl Credentials {
    pub(crate) fn registration(&self) -> Vec<u8> {
        from_hex(&self.registered).unwrap_or_default()
    }

    /// The same as a number, with which it is woken.
    pub(crate) fn to_wake(&self) -> Option<u64> {
        let digits = String::from_utf8(self.registration()).ok()?;
        u64::from_str_radix(digits.trim_end_matches('\0'), 16).ok()
    }
}

/// How they are kept.
impl fmt::Display for Credentials {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.registered, hex(&self.key))
    }
}

impl FromStr for Credentials {
    type Err = &'static str;

    fn from_str(kept: &str) -> Result<Self, Self::Err> {
        let (registered, key) = kept.split_once(':').ok_or("one of the two keys is missing")?;
        let key = from_hex(key).and_then(|key| key.try_into().ok()).ok_or("the key is not one")?;
        let it = Self { registered: registered.into(), key };
        it.to_wake().map(|_| it).ok_or("the registration is none")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn they_are_kept_as_text_and_never_shown() {
        let kept = "3132616263643334:000102030405060708090a0b0c0d0e0f";
        let credentials: Credentials = kept.parse().unwrap();
        assert_eq!((credentials.to_string().as_str(), credentials.to_wake()), (kept, Some(0x12abcd34)));
        assert_eq!(format!("{credentials:?}"), "Credentials");
        for bad in ["", "3132", "3132:00", "zz:000102030405060708090a0b0c0d0e0f", "3132616263643334:00010203040506070809é0b0c0d0e"] {
            assert!(bad.parse::<Credentials>().is_err(), "{bad}");
        }
    }
}
