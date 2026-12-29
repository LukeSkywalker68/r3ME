//! A TV box that hears infrared alone, such as one for the channels an aerial receives: its keys are learned like any other's,
//! the digits among them, and its channels are the ones the user wrote down. It never says what it shows, so the channel
//! shown is the one last sent from here.

use crate::driver::{field, key, Infrared, Press};
use lookup::channels::{countries, search, Logo, Search};
use r3cui_sdk::api::*;
use r3cui_sdk::DriverEntry;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

/// The channels, as the user writes them down: `TV5 5.01, RPTV 5.02`.
pub const CHANNELS: &str = "channels";
/// Where their logos are from.
pub const COUNTRY: &str = "country";

const KEYS: &[TaughtKey] = &[
    TaughtKey { id: key::POWER, label: "Power", section: "Power" },
    TaughtKey { id: key::POWER_ON, label: "On", section: "" },
    TaughtKey { id: key::POWER_OFF, label: "Off", section: "" },
    TaughtKey { id: "digit_1", label: "1", section: "Numbers" },
    TaughtKey { id: "digit_2", label: "2", section: "" },
    TaughtKey { id: "digit_3", label: "3", section: "" },
    TaughtKey { id: "digit_4", label: "4", section: "" },
    TaughtKey { id: "digit_5", label: "5", section: "" },
    TaughtKey { id: "digit_6", label: "6", section: "" },
    TaughtKey { id: "digit_7", label: "7", section: "" },
    TaughtKey { id: "digit_8", label: "8", section: "" },
    TaughtKey { id: "digit_9", label: "9", section: "" },
    TaughtKey { id: "digit_0", label: "0", section: "" },
    TaughtKey { id: key::CHANNEL_UP, label: "Channel up", section: "Channels" },
    TaughtKey { id: key::CHANNEL_DOWN, label: "Channel down", section: "" },
    TaughtKey { id: key::MENU, label: "Menu", section: "Navigation" },
    TaughtKey { id: key::UP, label: "Up", section: "" },
    TaughtKey { id: key::DOWN, label: "Down", section: "" },
    TaughtKey { id: key::LEFT, label: "Left", section: "" },
    TaughtKey { id: key::RIGHT, label: "Right", section: "" },
    TaughtKey { id: key::SELECT, label: "OK", section: "" },
    TaughtKey { id: key::BACK, label: "Back", section: "" },
    TaughtKey { id: key::VOLUME_UP, label: "Volume up", section: "Volume" },
    TaughtKey { id: key::VOLUME_DOWN, label: "Volume down", section: "" },
    TaughtKey { id: key::MUTE, label: "Mute", section: "" },
];

pub static SPEC: Spec = Spec {
    id: "localtv",
    name: "Local TV",
    trademark: Trademark::None,
    // An aerial with its waves, drawn for r3ME.
    icon: "M11 11.700a2.200 2.200 0 1 1 2 0V20h2.500a.9.9 0 0 1 0 1.800h-7a.9.9 0 0 1 0-1.800H11zM8.100 5.400l1.200 1.200a4.400 4.400 0 0 0 0 6.100l-1.200 1.200a6.100 6.100 0 0 1 0-8.500zM15.900 5.400a6.100 6.100 0 0 1 0 8.500l-1.200-1.200a4.400 4.400 0 0 0 0-6.100zM5.300 2.600l1.200 1.200a8.300 8.300 0 0 0 0 11.700l-1.200 1.200a10 10 0 0 1 0-14.100zM18.700 2.600a10 10 0 0 1 0 14.100l-1.200-1.200a8.300 8.300 0 0 0 0-11.700z",
    fields: &[
        Field { key: NAME, label: "Name", kind: FieldKind::Text, required: true, default: Some("Local TV") },
        Field { key: CHANNELS, label: "Channels", kind: FieldKind::Text, required: false, default: None },
        Field { key: COUNTRY, label: "Logos from", kind: FieldKind::Target(TargetKind::Country), required: false, default: None },
        Field { key: field::EMITTER, label: "Send from", kind: FieldKind::Target(TargetKind::Emitter), required: false, default: None },
        Field { key: field::BLASTER, label: "Global Caché address", kind: FieldKind::Text, required: false, default: None },
    ],
    address: None,
    provides: Provides { remote: true, ui: true, volume: true, power: true, channels: true, actions: &[TargetKind::Command], ..Provides::NOTHING },
    pairing: None,
    many: true,
    taught: Some(Taught { keys: KEYS }),
    apps: &[],
};

/// What the app lists to carry this integration.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| Arc::new(LocalTv::start(e)) };

/// Between two digits: such a box is slow to hear, and takes a number that stops for longer than a second or two as whole.
const BETWEEN_DIGITS: Duration = Duration::from_millis(350);
/// So long after the last digit it has surely taken them as one number, and the next one can begin.
const NUMBER_ENDS: Duration = Duration::from_secs(3);
/// Presses of the channel keys that follow each other are one way to go: so long another one is waited for.
const GATHER: Duration = Duration::from_millis(450);
/// While the box has its own menu up, the arrows are for that. One that nobody goes on with is taken to be gone.
const MENU_LASTS: Duration = Duration::from_secs(20);
const LEAP: usize = 6;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Channel {
    name: String,
    number: String,
}

/// Reads the channels: a name and its number each, by commas, semicolons or lines.
fn channels(text: &str) -> Vec<Channel> {
    let one = |part: &str| {
        let (name, number) = part.trim().rsplit_once(char::is_whitespace)?;
        let is_number = number.starts_with(|c: char| c.is_ascii_digit()) && number.chars().all(|c| c.is_ascii_digit() || matches!(c, '.' | '-'));
        (is_number && !name.trim().is_empty()).then(|| Channel { name: name.trim().into(), number: number.into() })
    };
    text.split([',', ';', '\n']).filter_map(one).collect()
}

pub struct LocalTv {
    infrared: Infrared,
    remote: mpsc::UnboundedSender<RemoteKey>,
    ui: UiPort,
}

impl LocalTv {
    pub fn start(entry: &DriverEntry) -> Self {
        static LISTS: AtomicU64 = AtomicU64::new(1);
        let infrared = Infrared::start(entry);
        let (stage, intents, ui) = port(Stage::default());
        let (remote, keys) = mpsc::unbounded_channel();
        let channels = channels(&entry.text(CHANNELS).unwrap_or_default());
        let (found, logos) = watch::channel(Vec::new());
        let names = channels.iter().map(|c| c.name.clone()).collect::<Vec<_>>();
        let country = entry.text(COUNTRY).filter(|c| !c.is_empty());
        let search = (!names.is_empty()).then(|| search(names, country, move |logos| drop(found.send_replace(logos))));
        let brain = Brain { name: entry.text(NAME).unwrap_or_else(|| SPEC.name.into()), channels, logos, _search: search, out: in_order(infrared.presses.clone()), stage, list: LISTS.fetch_add(1, Ordering::Relaxed) << 32, revision: 0, focus: 0, on: None, typed: None, before: None, wanted: None, free_at: tokio::time::Instant::now(), listed: true, menu: None };
        tokio::spawn(brain.run(keys, intents));
        Self { infrared, remote, ui }
    }
}

struct Brain {
    name: String,
    channels: Vec<Channel>,
    /// For each channel, the one found for it; none until they are looked up.
    logos: watch::Receiver<Vec<Option<Logo>>>,
    /// Looks as long as this is here.
    _search: Option<Search>,
    out: mpsc::UnboundedSender<Out>,
    stage: watch::Sender<Stage>,
    list: u64,
    revision: u64,
    focus: usize,
    /// The channel that is on, or about to be.
    on: Option<usize>,
    /// The one last sent, and the one before that.
    typed: Option<usize>,
    before: Option<usize>,
    /// A channel still to be sent, and from when on.
    wanted: Option<(usize, tokio::time::Instant)>,
    /// Until then the box takes digits for the number before.
    free_at: tokio::time::Instant,
    /// The list is up, rather than what is on.
    listed: bool,
    menu: Option<Instant>,
}

/// A key for the box.
enum Out {
    Key(String),
    /// One of a number: nothing comes sooner after it than the next digit.
    Digit(char),
}

/// Sends what it is given one after the other, so that no key ends up among the digits of a number.
fn in_order(presses: mpsc::UnboundedSender<Press>) -> mpsc::UnboundedSender<Out> {
    let (out, mut all) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Some(next) = all.recv().await {
            let (key, wait) = match next {
                Out::Key(key) => (key, Duration::ZERO),
                Out::Digit(d) => (format!("digit_{d}"), BETWEEN_DIGITS),
            };
            if presses.send(Press { key, at: Instant::now() }).is_err() {
                return;
            }
            if !wait.is_zero() {
                tokio::time::sleep(wait).await;
            }
        }
    });
    out
}

impl Brain {
    async fn run(mut self, mut keys: mpsc::UnboundedReceiver<RemoteKey>, mut intents: mpsc::UnboundedReceiver<UiIntent>) {
        loop {
            self.show();
            let due = self.wanted.map(|(_, after)| after.max(self.free_at));
            let due = async {
                match due {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending().await,
                }
            };
            let logos = async {
                if self.logos.changed().await.is_err() {
                    std::future::pending::<()>().await;
                }
            };
            tokio::select! {
                key = keys.recv() => match key { Some(key) => self.key(key), None => return },
                intent = intents.recv() => match intent { Some(intent) => self.intent(intent), None => return },
                () = logos => {}
                () = due => self.type_number(),
            }
        }
    }

    fn send(&self, id: &str) {
        let _ = self.out.send(Out::Key(id.into()));
    }

    /// It is shown at once, and sent when nobody presses on, and the box is through with the number before.
    fn go(&mut self, to: usize, wait: Duration) {
        if to < self.channels.len() {
            (self.on, self.focus, self.menu) = (Some(to), to, None);
            self.wanted = Some((to, tokio::time::Instant::now() + wait));
        }
    }

    fn type_number(&mut self) {
        let Some((to, channel)) = self.wanted.take().and_then(|(to, _)| Some((to, self.channels.get(to)?))) else { return };
        let digits: Vec<char> = channel.number.chars().filter(char::is_ascii_digit).collect();
        self.free_at = tokio::time::Instant::now() + BETWEEN_DIGITS * digits.len().saturating_sub(1) as u32 + NUMBER_ENDS;
        if self.typed != Some(to) {
            (self.before, self.typed) = (self.typed, Some(to));
        }
        digits.into_iter().for_each(|d| drop(self.out.send(Out::Digit(d))));
    }

    fn key(&mut self, key: RemoteKey) {
        self.menu.take_if(|until| *until <= Instant::now());
        let last = self.channels.len().saturating_sub(1);
        let is_for_the_box = self.menu.is_some() || self.channels.is_empty() || !self.listed && !matches!(key, RemoteKey::ChannelUp | RemoteKey::ChannelDown);
        // What the box is told now would come before the digits that still wait, which would end up in its menu.
        if (is_for_the_box || key == RemoteKey::Menu) && self.wanted.take().is_some() {
            self.on = self.typed;
            self.listed |= self.on.is_none();
        }
        if is_for_the_box {
            let ends = matches!(key, RemoteKey::Back | RemoteKey::Home);
            self.menu = if ends { None } else { self.menu.map(|_| Instant::now() + MENU_LASTS) };
            return self.send(crate::driver::id_of(key));
        }
        match key {
            RemoteKey::Up => self.focus = self.focus.saturating_sub(1),
            RemoteKey::Down => self.focus = (self.focus + 1).min(last),
            RemoteKey::Left => self.focus = self.focus.saturating_sub(LEAP),
            RemoteKey::Right => self.focus = (self.focus + LEAP).min(last),
            RemoteKey::Select => self.go(self.focus, Duration::ZERO),
            // In the user's own order, which the box does not know.
            RemoteKey::ChannelUp => self.go(self.on.map_or(self.focus, |on| if on == last { 0 } else { on + 1 }), GATHER),
            RemoteKey::ChannelDown => self.go(self.on.map_or(self.focus, |on| on.checked_sub(1).unwrap_or(last)), GATHER),
            RemoteKey::Previous => match self.typed.filter(|_| self.wanted.is_some() && self.on != self.typed) {
                // The box is still there.
                Some(there) => (self.wanted, self.on, self.focus) = (None, Some(there), there),
                None => {
                    if let Some(before) = self.before {
                        self.go(before, GATHER);
                    }
                }
            },
            RemoteKey::Menu => {
                self.menu = Some(Instant::now() + MENU_LASTS);
                self.send(key::MENU);
            }
            key => self.send(crate::driver::id_of(key)),
        }
    }

    fn intent(&mut self, intent: UiIntent) {
        match intent {
            UiIntent::Focus(at) => self.focus = at.min(self.channels.len().saturating_sub(1)),
            UiIntent::Select => self.go(self.focus, Duration::ZERO),
            UiIntent::NowPlaying => self.listed = self.on.is_none(),
            UiIntent::Back => self.listed = true,
            _ => {}
        }
    }

    fn logo(&self, i: usize) -> String {
        self.logos.borrow().get(i).cloned().flatten().map(|l| l.address).unwrap_or_default()
    }

    fn show(&mut self) {
        let was = self.stage.borrow().clone();
        let library = (self.listed && !self.channels.is_empty()).then(|| {
            let items: Vec<LibraryItem> = self.channels.iter().enumerate().map(|(i, c)| LibraryItem { title: c.name.clone(), rating: c.number.clone(), poster: self.logo(i), on: self.on == Some(i), ..Default::default() }).collect();
            let known = was.library.as_ref().map(|l| l.list.clone()).filter(|l| l.items == items);
            let list = known.unwrap_or_else(|| {
                self.revision += 1;
                Arc::new(LibraryList { id: self.list, revision: self.revision, heading: self.name.to_uppercase(), count: self.channels.len().to_string(), look: Look::Channels, items })
            });
            Library { list, focus: self.focus, notice: String::new(), back: false }
        });
        let media = self.on.and_then(|on| Some((self.logo(on), self.channels.get(on)?))).map(|(poster, c)| Media { subtitle: format!("{} · {}", c.number, self.name), poster_is_logo: !poster.is_empty(), poster, measured_at: was.media.as_ref().map_or_else(Instant::now, |m| m.measured_at), ..Media::titled(&c.name) });
        let next = Stage { media, library, ..Stage::default() };
        if next != was {
            self.stage.send_replace(next);
        }
    }
}

impl Driver for LocalTv {
    fn spec(&self) -> &'static Spec {
        &SPEC
    }

    fn status(&self) -> watch::Receiver<Status> {
        self.infrared.status()
    }

    fn remote(&self) -> Option<mpsc::UnboundedSender<RemoteKey>> {
        Some(self.remote.clone())
    }

    fn ui(&self) -> Option<UiPort> {
        Some(self.ui.clone())
    }

    fn volume(&self, target: &str) -> Option<VolumePort> {
        self.infrared.volume(target)
    }

    fn power(&self, target: &str) -> Option<PowerPort> {
        self.infrared.power(target)
    }

    fn activate(&self, target: &str) -> Option<ActivatePort> {
        self.infrared.activate(target)
    }

    fn infrared(&self, remote: Option<Arc<dyn r3cui_sdk::infrared::Infrared>>) {
        self.infrared.infrared(remote);
    }

    fn learn(&self) -> Option<Lesson> {
        self.infrared.learn()
    }

    fn try_key(&self, id: &str) -> Option<Trial> {
        self.infrared.try_key(id)
    }

    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        if kind == TargetKind::Country {
            return Box::pin(async { countries().map(|name| Target { id: name.into(), name: name.into() }).collect() });
        }
        self.infrared.targets(kind)
    }
}

/// What the keys only such a box has are called.
pub(crate) fn label(id: &str) -> Option<&'static str> {
    KEYS.iter().find(|k| k.id == id).map(|k| k.label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3cui_sdk::testing::{entry, until};

    #[test]
    fn channels_are_read_as_they_are_written() {
        let read = |text| channels(text).into_iter().map(|c| (c.name, c.number)).collect::<Vec<_>>();
        assert_eq!(read("TV5 5.01, I Heart Movies  7.06;\n A2Z 20-21\nIBC 13 13.01"), [("TV5".to_string(), "5.01".to_string()), ("I Heart Movies".into(), "7.06".into()), ("A2Z".into(), "20-21".into()), ("IBC 13".into(), "13.01".into())]);
        assert!(read("GMA, 7.01, only words here, ").is_empty(), "each has both");
    }

    /// The brain alone, with what it presses.
    fn set(list: &str) -> (mpsc::UnboundedSender<RemoteKey>, UiPort, mpsc::UnboundedReceiver<Press>) {
        let (presses, pressed) = mpsc::unbounded_channel();
        let (stage, intents, ui) = port(Stage::default());
        let (remote, keys) = mpsc::unbounded_channel();
        let logos = watch::channel(vec![Some(Logo { address: "http://x/first.png".into(), is_own: true })]).1;
        let brain = Brain { name: "Aerial TV".into(), channels: channels(list), logos, _search: None, out: in_order(presses), stage, list: 0, revision: 0, focus: 0, on: None, typed: None, before: None, wanted: None, free_at: tokio::time::Instant::now(), listed: true, menu: None };
        tokio::spawn(brain.run(keys, intents));
        (remote, ui, pressed)
    }

    async fn next(pressed: &mut mpsc::UnboundedReceiver<Press>, n: usize) -> Vec<String> {
        let mut all = Vec::new();
        for _ in 0..n {
            all.push(pressed.recv().await.unwrap().key);
        }
        all
    }

    #[tokio::test(start_paused = true)]
    async fn a_channel_is_typed_and_shown_as_the_one_on() {
        let (remote, ui, mut pressed) = set("TV5 5.01, GMA 7.01, GTV 7.02");
        let mut stage = ui.view.clone();
        let library = until(&mut stage, |s| s.library.is_some()).await.library.unwrap();
        assert_eq!((library.list.heading.as_str(), library.list.look, library.list.items[1].rating.as_str()), ("AERIAL TV", Look::Channels, "7.01"));
        assert_eq!((library.list.items[0].poster.as_str(), library.list.items[1].poster.as_str()), ("http://x/first.png", ""));
        remote.send(RemoteKey::Down).unwrap();
        remote.send(RemoteKey::Select).unwrap();
        assert_eq!(next(&mut pressed, 3).await, ["digit_7", "digit_0", "digit_1"]);
        let on = until(&mut stage, |s| s.media.is_some()).await;
        assert_eq!((on.media.unwrap().title, on.library.unwrap().list.items[1].on), ("GMA".to_string(), true));
        remote.send(RemoteKey::ChannelUp).unwrap();
        assert_eq!(next(&mut pressed, 3).await, ["digit_7", "digit_0", "digit_2"]);
        remote.send(RemoteKey::ChannelUp).unwrap();
        assert_eq!(next(&mut pressed, 3).await[0], "digit_5", "round to the first");
        let first = until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "TV5")).await.media.unwrap();
        assert_eq!((first.poster.as_str(), first.poster_is_logo), ("http://x/first.png", true));
        remote.send(RemoteKey::Previous).unwrap();
        assert_eq!(next(&mut pressed, 3).await, ["digit_7", "digit_0", "digit_2"], "the one before");
        ui.send(UiIntent::NowPlaying);
        let on = until(&mut stage, |s| s.library.is_none()).await.media.unwrap();
        assert_eq!((on.title.as_str(), on.subtitle.as_str()), ("GTV", "7.02 · Aerial TV"));
        ui.send(UiIntent::Back);
        until(&mut stage, |s| s.library.is_some()).await;
    }

    #[tokio::test(start_paused = true)]
    async fn the_digits_of_two_numbers_do_not_run_together() {
        let (remote, ui, mut pressed) = set("TV5 5.01, GMA 7.01, GTV 7.02, A2Z 20.21");
        let mut stage = ui.view.clone();
        remote.send(RemoteKey::Select).unwrap();
        assert_eq!(next(&mut pressed, 3).await, ["digit_5", "digit_0", "digit_1"]);
        let sent = tokio::time::Instant::now();
        for _ in 0..2 {
            remote.send(RemoteKey::ChannelUp).unwrap();
        }
        until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "GTV")).await;
        assert!(sent.elapsed() < BETWEEN_DIGITS, "it is shown at once");
        assert_eq!(next(&mut pressed, 1).await, ["digit_7"]);
        assert!(sent.elapsed() >= NUMBER_ENDS, "the box is through with the one before: {:?}", sent.elapsed());
        assert_eq!(next(&mut pressed, 2).await, ["digit_0", "digit_2"], "two presses are one way to go");
        remote.send(RemoteKey::Previous).unwrap();
        assert_eq!(next(&mut pressed, 3).await, ["digit_5", "digit_0", "digit_1"], "the last one sent before, not the one passed");
    }

    #[tokio::test(start_paused = true)]
    async fn no_key_ends_up_among_the_digits_of_a_number() {
        let (remote, _ui, mut pressed) = set("A2Z 11.01");
        remote.send(RemoteKey::Select).unwrap();
        assert_eq!(next(&mut pressed, 1).await, ["digit_1"]);
        remote.send(RemoteKey::Menu).unwrap();
        remote.send(RemoteKey::Down).unwrap();
        assert_eq!(next(&mut pressed, 5).await, ["digit_1", "digit_0", "digit_1", "menu", "down"]);
    }

    #[tokio::test(start_paused = true)]
    async fn what_overtakes_a_waiting_channel_puts_it_off() {
        // To the channel before, to the box's menu from the list, and to the box from what plays.
        for (listed, key, sent) in [(true, RemoteKey::Previous, None), (true, RemoteKey::Menu, Some("menu")), (false, RemoteKey::Menu, Some("menu")), (false, RemoteKey::Select, Some("select"))] {
            let (remote, ui, mut pressed) = set("TV5 5.01, RPTV 5.02, GMA 7.01");
            let mut stage = ui.view.clone();
            remote.send(RemoteKey::Select).unwrap();
            next(&mut pressed, 3).await;
            tokio::time::sleep(NUMBER_ENDS).await;
            remote.send(RemoteKey::ChannelUp).unwrap();
            assert_eq!(next(&mut pressed, 3).await, ["digit_5", "digit_0", "digit_2"]);
            if !listed {
                ui.send(UiIntent::NowPlaying);
            }
            remote.send(RemoteKey::ChannelUp).unwrap();
            until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "GMA")).await;
            remote.send(key).unwrap();
            until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "RPTV")).await;
            tokio::time::sleep(NUMBER_ENDS * 3).await;
            let after: Vec<_> = std::iter::from_fn(|| pressed.try_recv().ok()).map(|p| p.key).collect();
            assert_eq!(after, sent.into_iter().collect::<Vec<_>>(), "{key:?}: no digit comes after it");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn the_boxs_own_menu_has_the_arrows_while_it_is_up() {
        let (remote, ui, mut pressed) = set("TV5 5.01, GMA 7.01");
        for key in [RemoteKey::Menu, RemoteKey::Down, RemoteKey::Select, RemoteKey::Back, RemoteKey::Down] {
            remote.send(key).unwrap();
        }
        assert_eq!(next(&mut pressed, 4).await, ["menu", "down", "select", "back"]);
        until(&mut ui.view.clone(), |s| s.library.as_ref().is_some_and(|l| l.focus == 1)).await;
        assert!(pressed.try_recv().is_err(), "that one was for the list");
        let (remote, _ui, mut pressed) = set("");
        remote.send(RemoteKey::Down).unwrap();
        assert_eq!(next(&mut pressed, 1).await, ["down"], "with no channels it is a remote like any other");
    }

    #[tokio::test]
    async fn it_is_set_up_once_a_key_is_learned() {
        let tv = LocalTv::start(&entry(&SPEC, &[(NAME, "Aerial TV")]));
        assert_eq!(until(&mut tv.status(), |s| s.health == Health::NotSetUp).await.detail, "No keys learned yet");
        assert!(SPEC.taught.unwrap().keys.iter().filter(|k| k.id.starts_with("digit_")).count() == 10);
    }
}
