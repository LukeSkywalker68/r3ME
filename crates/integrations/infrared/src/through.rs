//! The codes of a device that an activity of the remote's original screen has: whoever set one up there has given the device its
//! codes already, and need not have it learn them again here. What is not on the activity's buttons, the digits above all, is
//! found among the device's codes by its name.

use crate::driver::key;
use r3cui_sdk::activities::{names, Activities, Device, List};
use r3cui_sdk::api::*;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::watch;

const AWAY: &str = "The remote is not ready yet";
const GONE: &str = "The activity is no longer there";
const NO_SUCH_KEY: &str = "The activity has no such key";
const NO_DIGITS: &str = "The activity has no digits. Learn them";
/// A key that is not there is looked for again, but not more often than this.
const LOOK_BEFORE: Duration = Duration::from_secs(5);
/// How long the core has to list its activities.
const LISTED_WITHIN: Duration = Duration::from_secs(5);

/// What each key is called: on the activity's buttons, and among a device's codes, in capitals with nothing between the words.
const NAMES: &[(&str, &str, &[&str])] = &[
    (key::UP, "DPAD_UP", &["CURSORUP", "UP", "DPADUP", "ARROWUP"]),
    (key::DOWN, "DPAD_DOWN", &["CURSORDOWN", "DOWN", "DPADDOWN", "ARROWDOWN"]),
    (key::LEFT, "DPAD_LEFT", &["CURSORLEFT", "LEFT", "DPADLEFT", "ARROWLEFT"]),
    (key::RIGHT, "DPAD_RIGHT", &["CURSORRIGHT", "RIGHT", "DPADRIGHT", "ARROWRIGHT"]),
    (key::SELECT, "DPAD_MIDDLE", &["CURSORENTER", "OK", "ENTER", "SELECT", "DPADMIDDLE"]),
    (key::BACK, "BACK", &["BACK", "RETURN", "EXIT"]),
    (key::HOME, "HOME", &["HOME"]),
    (key::MENU, "MENU", &["MENU", "SETTINGS"]),
    (key::CHANNEL_UP, "CHANNEL_UP", &["CHANNELUP", "CHUP"]),
    (key::CHANNEL_DOWN, "CHANNEL_DOWN", &["CHANNELDOWN", "CHDOWN"]),
    (key::VOLUME_UP, "VOLUME_UP", &["VOLUMEUP", "VOLUP"]),
    (key::VOLUME_DOWN, "VOLUME_DOWN", &["VOLUMEDOWN", "VOLDOWN"]),
    (key::MUTE, "MUTE", &["MUTETOGGLE", "MUTE"]),
    (key::PREVIOUS, "PREV", &["PREVIOUS", "PREV"]),
    (key::PLAY_PAUSE, "PLAY", &["PLAYPAUSE", "PLAY"]),
    (key::NEXT, "NEXT", &["NEXT"]),
    (key::STOP, "STOP", &["STOP"]),
    (key::RECORD, "RECORD", &["RECORD"]),
    // The button of an activity turns off all that is in it.
    (key::POWER, "", &["POWERTOGGLE", "POWER"]),
    (key::POWER_ON, "", &["POWERON"]),
    (key::POWER_OFF, "", &["POWEROFF"]),
];

/// What stands before a digit in its name; the longer of two that begin alike comes first.
const BEFORE_A_DIGIT: &[&str] = &["NUMPAD", "NUMBER", "NUMERIC", "NUM", "DIGIT", "KEYPAD", "KEY", "BUTTON"];
const WORDS: [&str; 10] = ["ZERO", "ONE", "TWO", "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE"];

fn tidy(code: &str) -> String {
    code.chars().filter(char::is_ascii_alphanumeric).map(|c| c.to_ascii_uppercase()).collect()
}

/// The digit a code is for, however it is called.
fn digit(code: &str) -> Option<usize> {
    let name = tidy(code);
    let own = BEFORE_A_DIGIT.iter().find_map(|b| name.strip_prefix(b)).unwrap_or(&name);
    match own.as_bytes() {
        [d] if d.is_ascii_digit() => Some(usize::from(d - b'0')),
        _ => WORDS.iter().position(|w| *w == own),
    }
}

/// The codes of a device, by the ids of the keys here.
fn codes(device: &Device) -> BTreeMap<String, String> {
    let digits = device.codes.iter().filter_map(|code| Some((format!("digit_{}", digit(code)?), code.clone())));
    // Of two for one digit the first stands.
    let mut all: BTreeMap<String, String> = digits.rev().collect();
    for (id, _, names) in NAMES {
        if let Some(code) = names.iter().find_map(|name| device.codes.iter().find(|c| tidy(c) == *name)) {
            all.insert(id.to_string(), code.clone());
        }
    }
    all
}

fn digits_in(codes: &BTreeMap<String, String>) -> usize {
    codes.keys().filter(|id| id.starts_with("digit_")).count()
}

/// Which of an activity's devices the channels are on: the one its channel buttons are for, or else its arrows, as the TV set
/// beside it may have digits too, which would go to the wrong place. Without such buttons, any.
fn found_in(devices: &[Device]) -> Option<Found> {
    let has = |d: &Device, start: &str| d.buttons.iter().any(|b| b.starts_with(start));
    let all = devices.iter().map(|d| (has(d, "CHANNEL_"), has(d, "DPAD_"), Found { device: d.id.clone(), codes: codes(d) }));
    // The first of those that are alike.
    all.rev().max_by_key(|(channels, arrows, f)| (*channels, *arrows, digits_in(&f.codes))).map(|(.., found)| found)
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Found {
    device: String,
    codes: BTreeMap<String, String>,
}

impl Found {
    /// Its code for a key. One that has no key to turn it on, or off, has one that does both.
    fn code(&self, id: &str) -> Option<&String> {
        let both = || self.codes.get(key::POWER).filter(|_| matches!(id, key::POWER_ON | key::POWER_OFF));
        self.codes.get(id).or_else(both)
    }
}

#[derive(Default)]
pub(crate) struct Through {
    /// The activity picked, by the core's id.
    activity: Option<String>,
    remote: watch::Sender<Option<Arc<dyn Activities>>>,
    /// The device, once it was looked for, and when that was.
    found: Mutex<Option<(Arc<Found>, Instant)>>,
    /// What the activity was called when the core last listed any.
    called: Mutex<Option<String>>,
}

/// The next change that makes a difference.
pub(crate) struct News {
    handed: watch::Receiver<Option<Arc<dyn Activities>>>,
    list: Option<watch::Receiver<List>>,
    edits: Option<watch::Receiver<u64>>,
    was: (bool, Option<String>),
}

async fn changed<T>(of: &mut Option<watch::Receiver<T>>) {
    let over = match of {
        Some(of) => of.changed().await.is_err(),
        None => true,
    };
    if over {
        std::future::pending::<()>().await;
    }
}

impl News {
    pub(crate) async fn wait(&mut self, of: &Through) {
        loop {
            tokio::select! {
                _ = self.handed.changed() => return,
                () = changed(&mut self.edits) => return,
                // Most of what changes is whether it is on, which makes no difference here.
                () = changed(&mut self.list) => if of.listed() != self.was { return },
            }
        }
    }
}

impl Through {
    pub(crate) fn new(activity: Option<String>) -> Self {
        Self { activity, ..Self::default() }
    }

    pub(crate) fn is_set(&self) -> bool {
        self.activity.is_some()
    }

    pub(crate) fn remote(&self, remote: Option<Arc<dyn Activities>>) {
        *self.found.lock().unwrap() = None;
        self.remote.send_replace(remote);
    }

    pub(crate) fn news(&self) -> News {
        let mut handed = self.remote.subscribe();
        let remote = handed.borrow_and_update().clone();
        let mut list = remote.as_ref().map(|r| r.list());
        let mut edits = remote.as_ref().map(|r| r.edits());
        list.iter_mut().for_each(|l| drop(l.borrow_and_update()));
        edits.iter_mut().for_each(|e| drop(e.borrow_and_update()));
        News { handed, list, edits, was: self.listed() }
    }

    /// Whether the core lists its activities, and what this one is called there. While it does not, that is as it was.
    fn listed(&self) -> (bool, Option<String>) {
        let mut called = self.called.lock().unwrap();
        let list = self.remote.borrow().as_ref().map(|r| r.list());
        let listed = list.as_ref().is_some_and(|list| match &*list.borrow() {
            Some(Ok(all)) => {
                *called = all.iter().zip(names(all)).find(|(a, _)| Some(&a.id) == self.activity.as_ref()).map(|(_, name)| name);
                true
            }
            _ => false,
        });
        (listed, called.clone())
    }

    /// What the activity is called, as the inputs have it.
    pub(crate) fn name(&self) -> Option<String> {
        self.is_set().then(|| self.listed().1)?
    }

    pub(crate) async fn targets(&self) -> Vec<Target> {
        let Some(remote) = self.remote.borrow().clone() else { return Vec::new() };
        let mut list = remote.list();
        let listed = tokio::time::timeout(LISTED_WITHIN, list.wait_for(|l| matches!(l, Some(Ok(_))))).await;
        let all = listed.ok().and_then(Result::ok).and_then(|l| l.clone()?.ok()).unwrap_or_default();
        all.iter().zip(names(&all)).map(|(a, name)| Target { id: a.id.clone(), name }).collect()
    }

    fn picked(&self) -> Result<(Arc<dyn Activities>, &str), String> {
        let activity = self.activity.as_deref().ok_or(NO_SUCH_KEY)?;
        Ok((self.remote.borrow().clone().ok_or(AWAY)?, activity))
    }

    /// Looks for the device, unless that was done less than `old` ago.
    async fn find(&self, old: Duration) -> Result<Arc<Found>, String> {
        if let Some((found, at)) = self.found.lock().unwrap().as_ref() {
            if at.elapsed() < old {
                return Ok(found.clone());
            }
        }
        let (remote, activity) = self.picked()?;
        let found = Arc::new(found_in(&remote.devices(activity).await?).ok_or(NO_DIGITS)?);
        *self.found.lock().unwrap() = Some((found.clone(), Instant::now()));
        Ok(found)
    }

    /// Sends the key `id`: what the activity has on its button, or else the device's own code.
    pub(crate) async fn send(&self, id: &str) -> Result<(), String> {
        let (remote, activity) = self.picked()?;
        let button = NAMES.iter().find(|(key, ..)| *key == id).map(|(_, button, _)| *button).filter(|b| !b.is_empty());
        if let Some(button) = button {
            if remote.press(activity, button).await? {
                return Ok(());
            }
        }
        let mut found = self.find(Duration::MAX).await?;
        if found.code(id).is_none() {
            // It may have come since.
            found = self.find(LOOK_BEFORE).await?;
        }
        let code = found.code(id).ok_or(NO_SUCH_KEY)?;
        let Err(why) = remote.send(&found.device, code).await else { return Ok(()) };
        // The box may be another one now. The same one is not sent it twice: it may have it, only the answer was lost.
        let now = self.find(Duration::ZERO).await?;
        match now.code(id) {
            Some(new) if (&now.device, new) != (&found.device, code) => remote.send(&now.device, new).await,
            _ => Err(why),
        }
    }

    /// How it stands, besides the digits `learned` here, and whether that is all there is to wish for.
    pub(crate) async fn look(&self, learned: &[usize]) -> (Status, bool) {
        let Some(remote) = self.remote.borrow().clone() else { return (Status::new(Health::Connecting), true) };
        match remote.list().borrow().as_ref() {
            None => return (Status::new(Health::Connecting), true),
            Some(Err(why)) => return (Status::with(Health::Down, why), true),
            Some(Ok(_)) => {}
        }
        if self.name().is_none() {
            return (Status::with(Health::Down, GONE), true);
        }
        let found = match self.find(Duration::ZERO).await {
            Ok(found) => found.codes.clone(),
            Err(why) if why == NO_DIGITS => BTreeMap::new(),
            Err(why) => return (Status::with(Health::Down, why), false),
        };
        let missing: Vec<String> = (0..10).filter(|d| !learned.contains(d) && !found.contains_key(&format!("digit_{d}"))).map(|d| d.to_string()).collect();
        match missing.len() {
            0 => (Status::new(Health::Up), true),
            10 => (Status::with(Health::NotSetUp, NO_DIGITS), false),
            _ => (Status::with(Health::Up, format!("Connected, still without {}", missing.join(", "))), false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(id: &str, codes: &[&str], buttons: &[&str]) -> Device {
        Device { id: id.into(), codes: codes.iter().map(|c| c.to_string()).collect(), buttons: buttons.iter().map(|b| b.to_string()).collect() }
    }

    #[test]
    fn a_digit_is_known_however_it_is_called() {
        for (code, is) in [("NUMPAD_7", 7), ("DIGIT_0", 0), ("3", 3), ("Num 4", 4), ("number-5", 5), ("KEY_6", 6), ("Button 8", 8), ("nine", 9), ("DIGIT_ONE", 1)] {
            assert_eq!(digit(code), Some(is), "{code}");
        }
        for code in ["DIGIT_10", "DIGIT_10+", "INPUT_HDMI_1", "F1", "NUMPAD", "", "RED", "NUMPAD_ENTER"] {
            assert_eq!(digit(code), None, "{code}");
        }
    }

    #[test]
    fn the_box_is_the_one_the_activity_goes_through_channels_on() {
        let ten: Vec<String> = (0..10).map(|n| format!("NUMPAD_{n}")).collect();
        let ten: Vec<&str> = ten.iter().map(String::as_str).collect();
        let tv = |buttons: &[&str]| device("tv", &ten, buttons);
        let is = |all: &[Device]| found_in(all).map(|f| (f.device.clone(), digits_in(&f.codes)));
        assert_eq!(is(&[tv(&["VOLUME_UP"]), device("box", &ten, &["DPAD_UP"])]), Some(("box".into(), 10)));
        assert_eq!(is(&[tv(&["VOLUME_UP"]), device("box", &["MENU"], &["CHANNEL_UP"])]), Some(("box".into(), 0)), "the set's digits are not for the box");
        assert_eq!(is(&[tv(&["DPAD_UP"]), device("box", &ten, &["CHANNEL_UP"])]), Some(("box".into(), 10)), "channels say more than arrows");
        assert_eq!(is(&[tv(&["DPAD_UP"]), device("box", &["1", "2"], &["CHANNEL_UP"])]), Some(("box".into(), 2)), "even with fewer digits");
        assert_eq!(is(&[device("avr", &[], &["VOLUME_UP"]), device("box", &["1", "2"], &[])]), Some(("box".into(), 2)), "with neither, what has digits");
        assert_eq!(is(&[]), None);
    }

    #[test]
    fn a_devices_codes_are_found_by_their_names() {
        let all = codes(&device("box", &["CURSOR_ENTER", "ok", "MENU", "POWER_TOGGLE", "1", "NUMPAD_1", "Ch Up"], &[]));
        let of = |id: &str| all.get(id).map(String::as_str);
        assert_eq!((of(key::SELECT), of(key::MENU), of(key::POWER), of("digit_1"), of(key::CHANNEL_UP), of(key::BACK)), (Some("CURSOR_ENTER"), Some("MENU"), Some("POWER_TOGGLE"), Some("1"), Some("Ch Up"), None));
    }
}
