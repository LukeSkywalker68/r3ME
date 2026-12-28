//! Where something is, to tell whether two integrations speak of one device.

use std::net::IpAddr;

/// A TV, or the box at it, by where it is and by its name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Spot {
    pub address: String,
    pub name: String,
}

impl Spot {
    pub fn new(address: impl Into<String>, name: impl Into<String>) -> Self {
        Self { address: address.into(), name: name.into() }
    }

    /// Whether both are one device. Where each is known by number, that decides; else the names do, which hardly are the
    /// same: "SHIELD" and "Nvidia Shield".
    pub fn is(&self, other: &Self) -> bool {
        match (self.address.parse::<IpAddr>(), other.address.parse::<IpAddr>()) {
            (Ok(own), Ok(its)) => own == its,
            _ => share_a_word(&self.name, &other.name),
        }
    }

    /// As it is kept: the address first, which has no space in it.
    pub fn read(text: &str) -> Option<Self> {
        text.split_once(' ').map(|(address, name)| Self::new(address, name))
    }

    pub fn write(&self) -> String {
        format!("{} {}", self.address, self.name)
    }
}

/// The words of a name that tell something. That it is a TV tells nothing, so words of one or two letters do not count.
fn telling(name: &str) -> impl Iterator<Item = String> + '_ {
    name.split(|c: char| !c.is_alphanumeric()).filter(|w| w.chars().count() > 2).map(str::to_lowercase)
}

pub fn share_a_word(a: &str, b: &str) -> bool {
    let b: Vec<String> = telling(b).collect();
    telling(a).any(|w| b.contains(&w))
}

/// What several makes of boxes are called: a Shield is an Android TV too.
const KINDS: &[&str] = &["android", "google"];

/// Whether they share a word that is more than the kind of box they are.
pub fn share_an_own_word(a: &str, b: &str) -> bool {
    let b: Vec<String> = telling(b).filter(|w| !KINDS.contains(&w.as_str())).collect();
    telling(a).any(|w| b.contains(&w))
}

/// Whether something the user named is called after `name`: "Watch SHIELD TV" after the "Nvidia Shield".
pub fn is_called_after(called: &str, name: &str) -> bool {
    let called = called.to_lowercase();
    telling(name).any(|w| called.contains(&w))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_device_is_told_by_its_address_or_else_by_a_word() {
        for (a, b, same) in [("Nvidia Shield", "SHIELD", true), ("Apple TV", "Living room Apple TV", true), ("Android TV", "BRAVIA 4K VH22", false), ("Apple TV", "Android TV", false), ("", "", false)] {
            assert_eq!(share_a_word(a, b), same, "{a} and {b}");
        }
        assert!(share_a_word("Android TV", "SHIELD Android TV") && !share_an_own_word("Android TV", "SHIELD Android TV") && share_an_own_word("Nvidia Shield", "SHIELD Android TV"));
        let shield = Spot::new("192.168.1.28", "Nvidia Shield");
        assert!(shield.is(&Spot::new("192.168.1.28", "Living room")) && !shield.is(&Spot::new("192.168.1.29", "SHIELD")));
        assert!(shield.is(&Spot::new("shield.local", "SHIELD")) && shield.is(&Spot::new("", "SHIELD")), "with a name for the address, or none");
        assert_eq!(Spot::read(&Spot::new("192.168.1.28", "Living room TV").write()).unwrap().name, "Living room TV");
    }

    #[test]
    fn an_input_is_called_after_a_device_whatever_else_it_says() {
        for (input, device, after) in [("Watch Shield", "Nvidia Shield", true), ("Music on Eversolo", "Eversolo", true), ("Watch Apple TV", "Apple TV", true), ("Watch Apple TV", "Android TV", false), ("TV", "Apple TV", false), ("PlayStation", "Nvidia Shield", false)] {
            assert_eq!(is_called_after(input, device), after, "{input} after {device}");
        }
    }
}
