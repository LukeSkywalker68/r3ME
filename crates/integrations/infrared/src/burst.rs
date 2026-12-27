//! One infrared code as what the lamp does: on and off, counted in waves of its carrier. Pronto hex and Global Caché's
//! `sendir` both write that down, so a code learned by a blaster is kept as Pronto, which the remote and its docks send
//! too.

/// A Pronto clock tick, in microseconds.
const TICK: f64 = 0.241_246;
/// Raw Pronto, the one kind that spells its waves out.
const RAW: u32 = 0;
/// `sendir` letters stand for the first fifteen different pairs.
const LETTERS: usize = 15;
/// What carriers there are; anything else is no code.
const CARRIERS: std::ops::RangeInclusive<u32> = 15_000..=500_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Burst {
    /// In hertz.
    pub carrier: u32,
    /// Sent once, as on, off, on, off.
    pub once: Vec<u32>,
    /// Sent over and over while the key is down.
    pub repeat: Vec<u32>,
}

impl Burst {
    /// `None` for text that is no raw Pronto code.
    pub fn from_pronto(text: &str) -> Option<Self> {
        let words: Vec<u32> = text.split([' ', ',']).filter(|w| !w.is_empty()).map(|w| u32::from_str_radix(w, 16).ok()).collect::<Option<_>>()?;
        let [RAW, clock, once, repeat, times @ ..] = words.as_slice() else { return None };
        let (once, repeat) = (*once as usize * 2, *repeat as usize * 2);
        if *clock == 0 || times.is_empty() || times.len() != once + repeat {
            return None;
        }
        let carrier = (1_000_000.0 / (f64::from(*clock) * TICK)).round() as u32;
        CARRIERS.contains(&carrier).then(|| Self { carrier, once: times[..once].to_vec(), repeat: times[once..].to_vec() })
    }

    pub fn to_pronto(&self) -> String {
        let clock = (1_000_000.0 / (f64::from(self.carrier) * TICK)).round() as u32;
        let head = [RAW, clock, self.once.len() as u32 / 2, self.repeat.len() as u32 / 2];
        let words = head.into_iter().chain(self.once.iter().chain(&self.repeat).copied());
        words.map(|w| format!("{:04X}", w.min(0xFFFF))).collect::<Vec<_>>().join(" ")
    }

    /// Reads a `sendir` line, as a blaster's learner writes it, its shortened form included.
    pub fn from_sendir(line: &str) -> Option<Self> {
        // sendir,<port>,<id>,<carrier>,<count>,<offset>,<on>,<off>,...
        let mut parts = line.trim().strip_prefix("sendir,")?.splitn(6, ',');
        let (_port, _id) = (parts.next()?, parts.next()?);
        let carrier: u32 = parts.next()?.parse().ok()?;
        let (_count, offset): (u32, usize) = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
        let times = spelled_out(parts.next()?)?;
        if !CARRIERS.contains(&carrier) || times.is_empty() || times.len() % 2 != 0 || offset % 2 != 1 || offset > times.len() {
            return None;
        }
        // From the offset on is what repeats; a code that repeats from its start is one that is sent whole.
        let split = if offset == 1 { times.len() } else { offset - 1 };
        Some(Self { carrier, once: times[..split].to_vec(), repeat: times[split..].to_vec() })
    }

    /// The `sendir` line for a port, without its end.
    pub fn to_sendir(&self, port: &str, id: u16) -> String {
        let offset = if self.once.is_empty() || self.repeat.is_empty() { 1 } else { self.once.len() + 1 };
        let times: Vec<String> = self.once.iter().chain(&self.repeat).map(u32::to_string).collect();
        format!("sendir,{port},{id},{},1,{offset},{}", self.carrier, times.join(","))
    }
}

/// The times of a `sendir`, whose shortened form writes a pair that came before as a letter: `A` for the first pair,
/// `B` for the next different one, straight after the number before it.
fn spelled_out(text: &str) -> Option<Vec<u32>> {
    let (mut times, mut pairs): (Vec<u32>, Vec<[u32; 2]>) = (Vec::new(), Vec::new());
    let mut number: Option<u32> = None;
    for c in text.trim().chars().chain([',']) {
        if let Some(digit) = c.to_digit(10) {
            number = Some(number.unwrap_or(0).checked_mul(10)?.checked_add(digit)?);
            continue;
        }
        if let Some(n) = number.take() {
            times.push(n);
            if let ([.., on, off], 0) = (times.as_slice(), times.len() % 2) {
                let pair = [*on, *off];
                if pairs.len() < LETTERS && !pairs.contains(&pair) {
                    pairs.push(pair);
                }
            }
        }
        match c {
            ',' => {}
            'A'..='O' if times.len() % 2 == 0 => times.extend(pairs.get(usize::from(c as u8 - b'A'))?),
            _ => return None,
        }
    }
    Some(times)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Both pairs are the ones integration-globalcache tests its own conversion with.
    const NEC: &str = "0000 006D 0022 0002 0155 00AB 0015 0015 0015 0015 0015 0015 0015 0015 0015 0015 0015 0015 0015 0015 0015 003F 0015 0015 0015 003F 0015 003F 0015 003F 0015 003F 0015 003F 0015 003F 0015 0015 0015 0015 0015 003F 0015 003F 0015 0015 0015 0015 0015 003F 0015 0015 0015 0015 0015 003F 0015 0015 0015 0015 0015 003F 0015 003F 0015 0015 0015 003F 0015 003F 0015 0626 0155 0055 0015 0E4C";
    const NEC_SENDIR: &str = "38029,1,69,341,171,21,21,21,21,21,21,21,21,21,21,21,21,21,21,21,63,21,21,21,63,21,63,21,63,21,63,21,63,21,63,21,21,21,21,21,63,21,63,21,21,21,21,21,63,21,21,21,21,21,63,21,21,21,21,21,63,21,63,21,21,21,63,21,63,21,1574,341,85,21,3660";
    const REPEAT_ONLY: &str = "0000 006D 0000 0020 000A 001E 000A 0046 000A 001E 000A 001E 000A 001E 000A 001E 000A 001E 000A 001E 000A 001E 000A 0046 000A 0046 000A 0046 000A 0046 000A 001E 000A 001E 000A 0679 000A 001E 000A 0046 000A 001E 000A 001E 000A 001E 000A 0046 000A 0046 000A 0046 000A 0046 000A 001E 000A 001E 000A 001E 000A 001E 000A 0046 000A 0046 000A 0679";
    const REPEAT_ONLY_SENDIR: &str = "38029,1,1,10,30,10,70,10,30,10,30,10,30,10,30,10,30,10,30,10,30,10,70,10,70,10,70,10,70,10,30,10,30,10,1657,10,30,10,70,10,30,10,30,10,30,10,70,10,70,10,70,10,70,10,30,10,30,10,30,10,30,10,70,10,70,10,1657";

    #[test]
    fn pronto_becomes_what_a_blaster_sends() {
        for (pronto, sendir) in [(NEC, NEC_SENDIR), (REPEAT_ONLY, REPEAT_ONLY_SENDIR)] {
            let burst = Burst::from_pronto(pronto).unwrap();
            assert_eq!(burst.to_sendir("1:2", 7), format!("sendir,1:2,7,{sendir}"));
            assert_eq!(burst.to_pronto(), pronto);
            assert_eq!(Burst::from_pronto(&pronto.replace(' ', ",")).unwrap(), burst);
        }
    }

    #[test]
    fn a_learned_line_is_kept_as_pronto_and_sent_the_same() {
        let burst = Burst::from_sendir(&format!("sendir,1:1,1,{NEC_SENDIR}")).unwrap();
        assert_eq!((burst.once.len(), burst.repeat.len(), burst.to_pronto().as_str()), (68, 4, NEC));
        let whole = Burst::from_sendir("sendir,1:1,1,38343,1,1,347,173,22,22,22,65,22,3700").unwrap();
        assert_eq!((whole.once.as_slice(), whole.repeat.len()), (&[347, 173, 22, 22, 22, 65, 22, 3700][..], 0));
        let again = Burst::from_pronto(&whole.to_pronto()).unwrap();
        assert_eq!((again.once, again.carrier.abs_diff(38343) < 200), (whole.once, true), "the carrier only as near as a tick comes");
    }

    #[test]
    fn letters_stand_for_pairs_that_came_before() {
        let short = Burst::from_sendir("sendir,1:1,1,38000,1,1,343,171,21,64BB21,22CB,21,1520A").unwrap();
        assert_eq!(short.once, [343, 171, 21, 64, 21, 64, 21, 64, 21, 22, 21, 22, 21, 64, 21, 1520, 343, 171]);
        assert_eq!(Burst::from_sendir("sendir,1:1,1,38000,1,1,343,171D"), None, "a letter for no pair");
        assert_eq!(Burst::from_sendir("sendir,1:1,1,38000,1,1,343A"), None, "a letter within a pair");
    }

    #[test]
    fn what_is_no_code_is_refused() {
        for text in ["", "0000", "0000 006D 0001 0000 0155", "0100 006D 0001 0000 0155 00AB", "0000 0000 0001 0000 0155 00AB", "0000 006D 0000 0000", "3;0x20DF10EF;32;0", "0000 006D 0001 0000 0155 00AG"] {
            assert_eq!(Burst::from_pronto(text), None, "{text:?}");
        }
        for line in ["completeir,1:1,1", "sendir,1:1,1,38000,1,1", "sendir,1:1,1,38000,1,1,343", "sendir,1:1,1,38000,1,2,343,171,21,64", "sendir,1:1,1,38000,1,9,343,171", "sendir,1:1,1,1,1,1,343,171", "sendir,1:1,1,38000,1,1,99999999999,1"] {
            assert_eq!(Burst::from_sendir(line), None, "{line}");
        }
    }
}
