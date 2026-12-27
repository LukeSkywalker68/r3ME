//! Settings → Integrations → a device's keys: for a device whose keys are learned from another remote, which it has,
//! and learning one, for the first time or again. The rows and the state; `integrations` does the moving about.

use crate::app::integrations::{Row, Waiting};
use crate::RowGlyph;
use r3cui_sdk::api::{Taught, TAUGHT_INPUT, TAUGHT_KEY};
use r3cui_sdk::DriverEntry;

/// Where learning a key has got to.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) enum Lesson {
    /// Nothing under way: the key is as it was.
    #[default]
    Idle,
    /// Waiting for a press on the other remote.
    Listening,
    /// Just learned.
    Heard,
    Failed(String),
    /// Sending it to try it did not work.
    NotSent(String),
}

/// One key of a device, as its list shows it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Key {
    pub id: String,
    pub label: String,
    pub learned: bool,
    section: &'static str,
}

/// What a row of the list is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Entry {
    Key(Key),
    AddInput,
    AddKey,
}

fn inputs_section() -> &'static str {
    i18n::tr("Inputs")
}
fn own_section() -> &'static str {
    i18n::tr("More keys")
}
pub(crate) fn add_key() -> &'static str {
    i18n::tr("Add a key")
}
fn learned() -> &'static str {
    i18n::tr("Learned")
}

/// A standard key's name, or a section's, in the current language: the drivers keep theirs as constants in English.
fn label(english: &'static str) -> &'static str {
    match english {
        "" => "",
        "Power" => i18n::tr("Power"),
        "On" => i18n::tr("On"),
        "Off" => i18n::tr("Off"),
        "Volume" => i18n::tr("Volume"),
        "Volume up" => i18n::tr("Volume up"),
        "Volume down" => i18n::tr("Volume down"),
        "Mute" => i18n::tr("Mute"),
        "Navigation" => i18n::tr("Navigation"),
        "Up" => i18n::tr("Up"),
        "Down" => i18n::tr("Down"),
        "Left" => i18n::tr("Left"),
        "Right" => i18n::tr("Right"),
        "OK" => i18n::tr("OK"),
        "Back" => i18n::tr("Back"),
        "Home" => i18n::tr("Home"),
        "Menu" => i18n::tr("Menu"),
        "Channels" => i18n::tr("Channels"),
        "Channel up" => i18n::tr("Channel up"),
        "Channel down" => i18n::tr("Channel down"),
        "Playback" => i18n::tr("Playback"),
        "Previous" => i18n::tr("Previous"),
        "Play" => i18n::tr("Play"),
        "Next" => i18n::tr("Next"),
        "Stop" => i18n::tr("Stop"),
        "Record" => i18n::tr("Record"),
        other => other,
    }
}

/// Every key the list shows: the standard ones, learned or not, then the user's own inputs and keys.
fn keys(taught: &Taught, entry: &DriverEntry) -> Vec<Key> {
    let standard = taught.keys.iter().map(|k| Key { id: k.id.into(), label: label(k.label).into(), learned: entry.code(k.id).is_some(), section: label(k.section) });
    let own = |prefix: &'static str, section: &'static str| {
        let mine = entry.taught().filter_map(move |id| Some((id, id.strip_prefix(prefix)?)));
        mine.enumerate().map(move |(i, (id, name))| Key { id: id.into(), label: name.into(), learned: true, section: if i == 0 { section } else { "" } }).collect::<Vec<_>>()
    };
    standard.chain(own(TAUGHT_INPUT, inputs_section())).chain(own(TAUGHT_KEY, own_section())).collect()
}

/// The list's rows, in order.
pub(crate) fn entries(taught: &Taught, entry: &DriverEntry) -> Vec<Entry> {
    let (own, mut all): (Vec<Key>, Vec<Key>) = keys(taught, entry).into_iter().partition(|k| k.id.starts_with(TAUGHT_KEY));
    let inputs = all.iter().position(|k| k.id.starts_with(TAUGHT_INPUT)).map_or(Vec::new(), |at| all.split_off(at));
    let keys = |list: Vec<Key>| list.into_iter().map(Entry::Key);
    keys(all).chain(keys(inputs)).chain([Entry::AddInput]).chain(keys(own)).chain([Entry::AddKey]).collect()
}

/// How many keys were learned, as the device's own page says it.
pub(crate) fn count(entry: &DriverEntry) -> String {
    match entry.taught().count() {
        0 => i18n::tr("None").to_string(),
        n => i18n::trf("{} learned", &[&n]),
    }
}

pub(crate) fn list_rows(taught: &Taught, entry: &DriverEntry) -> Vec<Row> {
    let all = entries(taught, entry);
    let has = |prefix: &str| all.iter().any(|e| matches!(e, Entry::Key(k) if k.id.starts_with(prefix)));
    let (inputs, own) = (has(TAUGHT_INPUT), has(TAUGHT_KEY));
    let row = |e: Entry| match e {
        Entry::Key(k) => Row { label: k.label, head: k.section, value: if k.learned { learned() } else { "" }.into(), chevron: true, ..Row::default() },
        Entry::AddInput => Row { label: crate::view::add_input().into(), glyph: RowGlyph::Add, head: if inputs { "" } else { inputs_section() }, chevron: true, ..Row::default() },
        Entry::AddKey => Row { label: add_key().into(), glyph: RowGlyph::Add, head: if own { "" } else { own_section() }, chevron: true, ..Row::default() },
    };
    all.into_iter().map(row).collect()
}

/// What a key goes by: its label, or the name the user gave it.
pub(crate) fn name(taught: &Taught, id: &str) -> String {
    let own = || id.strip_prefix(TAUGHT_INPUT).or_else(|| id.strip_prefix(TAUGHT_KEY)).unwrap_or(id).to_string();
    taught.keys.iter().find(|k| k.id == id).map_or_else(own, |k| label(k.label).to_string())
}

/// The next standard key after `id` that was not learned, to go on with.
pub(crate) fn next(taught: &Taught, entry: &DriverEntry, id: &str) -> Option<&'static str> {
    let at = taught.keys.iter().position(|k| k.id == id)?;
    let after = taught.keys[at + 1..].iter().chain(&taught.keys[..at]);
    after.map(|k| k.id).find(|id| entry.code(id).is_none())
}

/// What a row of a key's page does.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Act {
    Next(&'static str),
    Try,
    Learn,
    Forget,
}

/// What a key's page offers, in order.
pub(crate) fn acts(taught: &Taught, entry: &DriverEntry, id: &str, lesson: &Lesson) -> Vec<Act> {
    let learned = entry.code(id).is_some();
    match lesson {
        Lesson::Listening => vec![],
        Lesson::Failed(_) => [vec![Act::Learn], if learned { vec![Act::Try, Act::Forget] } else { vec![] }].concat(),
        _ if !learned => vec![Act::Learn],
        Lesson::Heard => next(taught, entry, id).map(Act::Next).into_iter().chain([Act::Try, Act::Learn, Act::Forget]).collect(),
        Lesson::Idle | Lesson::NotSent(_) => vec![Act::Try, Act::Learn, Act::Forget],
    }
}

/// What to do while a key is being learned.
pub(crate) fn waiting(icon: &'static str) -> Waiting {
    Waiting {
        icon,
        headline: i18n::tr("Press the key on the other remote").into(),
        message: i18n::tr("Point it at your dock or blaster from a few centimetres away, and press the key briefly.").into(),
    }
}

pub(crate) fn key_rows(taught: &Taught, entry: &DriverEntry, id: &str, lesson: &Lesson) -> Vec<Row> {
    let row = |act: &Act| match act {
        Act::Next(id) => Row { label: i18n::tr("Next key").into(), value: name(taught, id), detail: i18n::tr("Learned. Go on with the next one").into(), chevron: true, ..Row::default() },
        Act::Try => match lesson {
            Lesson::NotSent(why) => Row { label: i18n::tr("Try it").into(), detail: why.clone(), warn: true, ..Row::default() },
            _ => Row { label: i18n::tr("Try it").into(), detail: i18n::tr("Sends it now").into(), ..Row::default() },
        },
        Act::Learn => match lesson {
            Lesson::Failed(why) => Row { label: i18n::tr("Try again").into(), detail: why.clone(), ..Row::default() },
            _ if entry.code(id).is_some() => Row { label: i18n::tr("Learn again").into(), detail: i18n::tr("From the other remote").into(), ..Row::default() },
            _ => Row { label: i18n::tr("Learn").into(), detail: i18n::tr("From the other remote").into(), ..Row::default() },
        },
        Act::Forget => Row { label: i18n::tr("Forget").into(), danger: true, ..Row::default() },
    };
    acts(taught, entry, id, lesson).iter().map(row).collect()
}
