//! The library beside an input's own screen: that of the app in front on the TV box whose screen it is, as the app's own
//! integration has it. It comes and goes with the app, and has the keys while the user is on its page.

use r3cui_sdk::api::{Progress, Stage};
use r3cui_sdk::infrared::Answer;
use std::time::{Duration, Instant};
use tokio::sync::watch;
use tokio::task::JoinHandle;

/// As long as an app may take to be in front once it was opened from here.
const OPENS_WITHIN: Duration = Duration::from_secs(15);

/// An app may have a last word with its server as it is left. So long after another one came, or the home screen, it is not
/// back for that.
const FAREWELL: Duration = Duration::from_secs(20);

/// Where the user is, or is led to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    /// The input's own screen, with what plays.
    Screen,
    /// The library beside it.
    Library,
    /// The channels kept of that.
    Favourites,
    /// The apps pinned for its box.
    Apps,
}

/// An app that was opened from here and has a library: it is taken to be in front before its box says so.
pub(crate) struct Opening {
    /// The box it opens on.
    pub(crate) on: String,
    /// The driver with its library.
    pub(crate) driver: String,
    until: Instant,
}

impl Opening {
    pub(crate) fn new(on: &str, driver: &str) -> Self {
        Self { on: on.into(), driver: driver.into(), until: Instant::now() + OPENS_WITHIN }
    }

    /// Whether it is still on its way on the box `on`: `there` is whose app that says is in front, once the box has
    /// answered to what it was told.
    pub(crate) fn goes_on(&self, on: Option<&str>, there: Option<&str>, now: Instant) -> bool {
        on == Some(&self.on) && there != Some(&self.driver) && now < self.until
    }
}

/// Whose library it is.
pub(crate) struct Beside {
    pub(crate) driver: String,
    /// Which start of that driver.
    pub(crate) start: u64,
    /// The input it is beside.
    pub(crate) input: String,
    /// Whether the user is inside one of its lists, so that Back leads out of that first. `None` until it has come. In the
    /// dark its driver shows none, and this stays as it was.
    pub(crate) inside: Option<bool>,
    /// How many titles had been started from it (`Stage::left`).
    left: u32,
}

impl Beside {
    pub(crate) fn new(driver: &str, start: u64, input: &str, left: u32) -> Self {
        Self { driver: driver.into(), start, input: input.into(), inside: None, left }
    }

    /// Takes in what its driver shows now. Whether a title was started from it since, also in the dark.
    pub(crate) fn sees(&mut self, stage: &Stage) -> bool {
        self.inside = stage.library.as_ref().map(|l| l.back).or(self.inside);
        std::mem::replace(&mut self.left, stage.left) != stage.left
    }
}

/// An app that is opened from here, until another one is: then it is given up if it is still on its way, as a box that has
/// to wake up first would open both, and maybe the older one last.
pub(crate) struct Launch {
    /// The box it opens on, and the driver whose library was to come with it.
    pub(crate) on: String,
    pub(crate) library: Option<String>,
    target: String,
    /// What it is called, and which launch this is.
    name: String,
    run: u32,
    /// How it went, once the box has answered.
    went: watch::Receiver<Option<Result<(), String>>>,
    /// That it did not open is known here.
    is_over: bool,
    task: JoinHandle<()>,
}

impl Drop for Launch {
    fn drop(&mut self) {
        self.give_up();
    }
}

impl Launch {
    /// `target` is the app as its box lists it. `changed` is told once the box has answered.
    pub(crate) fn new((on, target): (&str, &str), library: Option<String>, name: &str, run: u32, opening: Answer<()>, changed: watch::Sender<u64>) -> Self {
        let (tell, went) = watch::channel(None);
        let task = tokio::spawn(async move {
            tell.send_replace(Some(opening.await));
            changed.send_modify(|n| *n += 1);
        });
        Self { on: on.into(), library, target: target.into(), name: name.into(), run, went, is_over: false, task }
    }

    pub(crate) fn give_up(&self) {
        self.task.abort();
    }

    /// Whether it is this app, and still on its way.
    pub(crate) fn is_opening(&self, on: &str, target: &str) -> bool {
        self.on == on && self.target == target && !self.has_answered() && !self.task.is_finished()
    }

    pub(crate) fn has_answered(&self) -> bool {
        self.went.borrow().is_some()
    }

    /// Told once, when it is known that it did not open.
    pub(crate) fn just_failed(&mut self) -> bool {
        let is_news = !self.is_over && matches!(*self.went.borrow(), Some(Err(_)));
        self.is_over |= is_news;
        is_news
    }

    /// What there is to show of it: only that it did not open.
    pub(crate) fn failure(&self) -> Option<Progress> {
        let why = self.went.borrow().clone()?.err()?;
        Some(Progress { run: self.run, name: self.name.clone(), failed: Some(why), ..Default::default() })
    }
}

/// The library of the app in front on a box that does not always say which one that is: by its own word, or by that of the
/// apps' servers, whichever came last.
#[derive(Default)]
pub(crate) struct Fronts {
    /// The box it is about.
    on: String,
    /// The app that box last said is in front, and when it came or the box went home.
    word: Option<String>,
    since: Option<Instant>,
    /// The drivers whose app was open there then, by their servers, and when each was last used.
    open: Vec<(String, Instant)>,
    /// The driver whose app is in front, and whether that is by the box's word.
    now: Option<String>,
    by_word: bool,
    /// Those two before the box was told from here what to have in front, in case that comes to nothing.
    before: Option<(Option<String>, bool)>,
    /// The driver that was sure of a live channel there last, and the one that was as the box was sent elsewhere from here.
    sure: Option<String>,
    over: Option<String>,
}

/// What a box says of the app in front.
#[derive(Default)]
pub(crate) struct Word {
    /// That app, and the driver with its library.
    pub(crate) app: Option<String>,
    pub(crate) its: Option<String>,
    /// It is playing a title there, so it is not a guess.
    pub(crate) plays: bool,
}

impl Fronts {
    /// Takes in what is known `now`: the word of the box `on`, and the drivers whose app is `open` there, with when it was
    /// last used. Tells the one whose app is in front.
    pub(crate) fn hear(&mut self, on: &str, word: Word, open: Vec<(String, Instant)>, now: Instant) -> Option<&str> {
        if self.on != on {
            *self = Self { on: on.into(), ..Self::default() };
        }
        // Music may play on behind another app, which has no library then.
        let is_there = word.plays && word.its.is_some();
        if word.app.is_none() && self.word.is_some() {
            (self.word, self.before) = (None, None);
            self.is_home(now);
        } else if self.word != word.app || is_there {
            // One without a library is in front of whatever else is open.
            if self.word != word.app {
                self.since = Some(now);
            }
            (self.word, self.now, self.by_word, self.before) = (word.app, word.its, true, None);
        }
        // A server may list an app for a while after it was left. So one is only news that was used since the box said what it
        // does now, and never over one that plays there.
        let is_news = |(id, used): &&(String, Instant)| match self.open.iter().find(|(known, _)| known == id) {
            Some((_, before)) => used > before && self.since.is_none_or(|since| *used > since + FAREWELL),
            None => self.since.is_none_or(|since| *used > since),
        };
        if let Some((new, _)) = open.iter().filter(|_| !is_there).filter(is_news).max_by_key(|(_, used)| *used) {
            (self.now, self.by_word, self.before) = (Some(new.clone()), false, None);
        } else if !self.by_word {
            self.now.take_if(|now| !open.iter().any(|(id, _)| id == now));
        }
        self.open = open;
        self.now.as_deref()
    }

    /// The box `on` shows its home screen, or was sent there from here. No library is there until an app is used again.
    pub(crate) fn goes_home(&mut self, on: &str, now: Instant) {
        if self.on == on {
            self.is_home(now);
            self.over = self.sure.clone();
        }
    }

    fn is_home(&mut self, now: Instant) {
        (self.now, self.by_word, self.since) = (None, true, Some(now));
    }

    /// Not one that is over: paused, it has stopped, and is news as it goes on.
    pub(crate) fn was_sure(&self) -> Option<&str> {
        self.sure.as_deref().filter(|_| self.over.is_none())
    }

    /// The driver that is `sure` of a live channel there now, which goes before all else that is known; but not one that already
    /// was as the box was sent elsewhere from here: that is only yet to end.
    pub(crate) fn sure(&mut self, sure: Option<String>) -> Option<String> {
        self.over.take_if(|over| sure.as_ref() != Some(over));
        self.sure = sure;
        self.sure.clone().filter(|_| self.over.is_none())
    }

    /// The box `on` was told from here to have an app in front, with `its` library. It may have said the same before, and
    /// so say nothing new.
    pub(crate) fn told(&mut self, on: &str, its: Option<String>, now: Instant) {
        if self.on == on {
            self.since = Some(now);
            self.over = self.sure.clone();
            self.before = Some((std::mem::replace(&mut self.now, its), std::mem::replace(&mut self.by_word, true)));
        }
    }

    /// It did not do that.
    pub(crate) fn told_in_vain(&mut self, on: &str) {
        if let Some(before) = self.before.take().filter(|_| self.on == on) {
            (self.now, self.by_word) = before;
            self.over = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Modules;
    use crate::testing::{FakeDriver, Fakes, FAKE_APP, FAKE_APP_TOO, FAKE_BOX, FAKE_HOST, FAKE_PAIRABLE, FAKE_PLACED, FAKE_TV, FAKE_WAKER};
    use crate::{Host, Input};
    use r3cui_sdk::api::{App, Library, LibraryList, Look, Media, PowerIntent, RemoteKey, SourceIntent, Stage, UiIntent};
    use std::sync::Arc;

    const FILMS: &str = "org.example.films";
    const OUT: Option<Page> = Some(Page::Screen);
    const PLACE: &str = "192.0.2.30";

    /// A box called "Pairable" and a server called "Films", whose app runs there, on an input that is called after the box.
    struct Set {
        host: Host,
        films: FakeDriver,
        pairable: FakeDriver,
        watch: Option<Input>,
        den: Option<Input>,
    }

    fn set() -> Set {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        for spec in [&FAKE_APP, &FAKE_PAIRABLE] {
            m.add_driver(spec.id, Default::default());
        }
        let (watch, den) = (m.add_input("Watch Pairable", None, None).unwrap(), m.add_input("Den", None, None).unwrap());
        let host = Host::new(fakes.registry(), m);
        let (watch, den) = (host.current(&watch), host.current(&den));
        Set { host, films: fakes.get(FAKE_APP.id), pairable: fakes.get(FAKE_PAIRABLE.id), watch, den }
    }

    fn app(id: &str) -> Option<App> {
        Some(App { id: id.into(), name: "An app".into() })
    }

    /// What the server shows while its library is wanted: `inside` a list of it, or its first one.
    fn library(inside: bool) -> Stage {
        let list = LibraryList { id: 1, revision: 0, heading: "FILMS".into(), count: String::new(), look: Look::Posters, items: Vec::new() };
        Stage { library: Some(Library { list: Arc::new(list), focus: 0, notice: String::new(), back: inside }), ..Stage::default() }
    }

    impl Set {
        fn front(&self, id: &str) {
            self.pairable.set_stage(Stage { app: app(id), ..Stage::default() });
        }

        /// As the frontend does with every change: whose library there is, and whether it has come.
        fn show(&mut self) -> Option<(String, bool)> {
            self.show_when(true)
        }

        fn show_when(&mut self, awake: bool) -> Option<(String, bool)> {
            self.host.follow_library(self.watch.as_ref(), awake);
            self.host.show(self.watch.as_ref(), awake, false);
            self.host.library(self.watch.as_ref()).map(|(id, library)| (id.to_string(), library.is_some()))
        }

        fn key(&mut self, key: RemoteKey) -> (Vec<RemoteKey>, Vec<RemoteKey>) {
            self.host.key(self.watch.as_ref(), key);
            (self.films.keys(), self.pairable.keys())
        }

        fn is_here(&self) -> bool {
            self.films.handed_links().unwrap().boxes()[0].here
        }
    }

    fn films(there: bool) -> Option<(String, bool)> {
        Some((FAKE_APP.id.to_string(), there))
    }

    #[tokio::test]
    async fn the_library_is_that_of_the_app_in_front() {
        let mut on = set();
        on.front("com.example.launcher");
        assert_eq!((on.show(), on.is_here()), (None, false), "that one has none");
        on.front(FILMS);
        assert_eq!((on.show(), on.is_here()), (films(false), true));
        assert_eq!(on.films.ui_intents(), [UiIntent::Browse(true), UiIntent::Shown(true)]);
        on.films.set_stage(library(false));
        assert_eq!(on.show(), films(true));
        assert!(on.host.stage(on.watch.as_ref()).library.is_none(), "the input keeps its own screen");
        on.front("com.example.launcher");
        assert_eq!((on.show(), on.is_here()), (None, false));
        assert_eq!(on.films.ui_intents(), [UiIntent::Browse(false), UiIntent::Shown(false)]);
        // Music may play on behind the app.
        on.pairable.set_stage(Stage { media: Some(Media::titled("A song")), app: app("com.example.music"), front: Some(FILMS.into()), ..Stage::default() });
        assert_eq!(on.show(), films(true));
        assert_eq!(on.host.stage(on.watch.as_ref()).media.unwrap().title, "A song");
        on.host.follow_library(on.den.as_ref(), true);
        assert!(on.host.library(on.den.as_ref()).is_none() && !on.is_here(), "there is no box");
    }

    #[tokio::test]
    async fn the_channels_have_the_channel_keys_on_every_page_and_speak_for_an_app_nobody_names() {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        [&FAKE_TV, &FAKE_PLACED].iter().for_each(|spec| drop(m.add_driver(spec.id, Default::default())));
        let watch = m.add_input("Watch Placed", None, None).unwrap();
        m.set_field(FAKE_PLACED.id, FAKE_PLACED.field(FAKE_HOST).unwrap(), PLACE);
        let mut host = Host::new(fakes.registry_of(&[&FAKE_TV, &FAKE_PLACED]), m);
        let input = host.current(&watch);
        let (tv, telly) = (fakes.get(FAKE_TV.id), fakes.get(FAKE_PLACED.id));
        let key = |host: &mut Host, key: RemoteKey| {
            host.follow_library(input.as_ref(), true);
            host.show(input.as_ref(), true, false);
            host.key(input.as_ref(), key);
            (tv.keys(), telly.keys())
        };
        assert_eq!(key(&mut host, RemoteKey::ChannelUp), (vec![], vec![RemoteKey::ChannelUp]), "no TV app is open");
        telly.set_stage(Stage { media: Some(Media::titled("A film")), ..Stage::default() });
        assert!(host.arrows_skip(input.as_ref()));
        telly.set_stage(Stage { media: Some(Media::titled("US: One")), app: app("org.example.tv"), ..Stage::default() });
        assert!(!host.arrows_skip(input.as_ref()), "its app has them for its list");
        assert_eq!(key(&mut host, RemoteKey::ChannelUp), (vec![RemoteKey::ChannelUp], vec![]));
        assert_eq!(key(&mut host, RemoteKey::Up), (vec![], vec![RemoteKey::Up]), "the rest is the box's");

        // The box says what plays and not in which app, as an Apple TV does of iMPlayer. That it is one of the channels is known.
        telly.set_stage(Stage { media: Some(Media::titled("US: Two")), ..Stage::default() });
        let on = Some(r3cui_sdk::spot::Spot::new(PLACE, "Placed"));
        tv.set_stage(Stage { media: Some(Media { subtitle: "2 · US: Two".into(), on, ..Media::titled("Rain Man") }), open: Some(Instant::now() + Duration::from_secs(60)), ..library(false) });
        assert_eq!(key(&mut host, RemoteKey::ChannelDown), (vec![RemoteKey::ChannelDown], vec![]));
        assert_eq!(host.stage(input.as_ref()).media.unwrap().subtitle, "2 · US: Two", "with its number on Now Playing");
        // Nor is it less so where the app before it is still taken to be in front.
        telly.set_stage(Stage { media: Some(Media::titled("US: Two")), front: Some("org.example.before".into()), ..Stage::default() });
        assert_eq!(key(&mut host, RemoteKey::ChannelDown), (vec![RemoteKey::ChannelDown], vec![]));
        assert_eq!(host.stage(input.as_ref()).media.unwrap().subtitle, "2 · US: Two");
    }

    /// An Apple TV says nothing at all of a live channel in Silo, and names no app then. The app's own driver knows.
    #[tokio::test]
    async fn a_live_channel_is_shown_though_the_box_says_nothing_of_it() {
        let (fakes, mut m) = (Fakes::default(), Modules::default());
        [&FAKE_APP, &FAKE_PLACED].iter().for_each(|spec| drop(m.add_driver(spec.id, Default::default())));
        m.set_field(FAKE_PLACED.id, FAKE_PLACED.field(FAKE_HOST).unwrap(), PLACE);
        let watch = m.add_input("Watch Placed", None, None).unwrap();
        let mut host = Host::new(fakes.registry_of(&[&FAKE_APP, &FAKE_PLACED]), m);
        let input = host.current(&watch);
        let (films, telly) = (fakes.get(FAKE_APP.id), fakes.get(FAKE_PLACED.id));
        let mut shows = |of_films: Stage, of_telly: Stage| {
            films.set_stage(of_films);
            telly.set_stage(of_telly);
            host.follow_library(input.as_ref(), true);
            host.show(input.as_ref(), true, false);
            (host.stage(input.as_ref()).media.map(|m| m.title), host.library(input.as_ref()).is_some())
        };
        let open = |media: Option<Media>| Stage { media, open: Some(Instant::now()), ..library(false) };
        let news = |place: &str, name: &str| Media { on: Some(r3cui_sdk::spot::Spot::new(place, name)), ..Media::titled("The news at eight") };
        let is_on = || (Some("The news at eight".to_string()), true);
        for front in [None, Some("org.example.before".to_string())] {
            let silent = || Stage { front: front.clone(), ..Stage::default() };
            assert_eq!(shows(open(Some(news(PLACE, "Placed"))), silent()), is_on(), "{front:?}");
            assert_eq!(shows(open(Some(Media { paused: true, ..news(PLACE, "Placed") })), silent()), is_on(), "paused");
            assert_eq!(shows(open(None), silent()), (None, front.is_none()), "it has ended, and the app is still open");
            assert_eq!(shows(open(Some(news("192.0.2.99", "Placed too"))), silent()).0, None, "it is on another TV");
            // A film may be listed for a while after it was left: that is the box's to say.
            assert_eq!(shows(open(Some(Media { total: Duration::from_secs(6000), ..news(PLACE, "Placed") })), silent()).0, None);
        }
        // What the box says itself is what plays, though it may not name the app.
        for app in [app("org.example.music"), None] {
            let song = Stage { media: Some(Media { total: Duration::from_secs(200), ..Media::titled("A song") }), app, ..Stage::default() };
            assert_eq!(shows(open(Some(news(PLACE, "Placed"))), song).0, Some("A song".to_string()));
        }
    }

    /// The home screen and other apps are not taken away again by a channel that a server has yet to let go of.
    #[tokio::test]
    async fn a_live_channel_does_not_come_back_as_the_box_is_sent_elsewhere() {
        let (fakes, mut m) = (Fakes::default(), Modules::default());
        [&FAKE_APP, &FAKE_PLACED].iter().for_each(|spec| drop(m.add_driver(spec.id, Default::default())));
        m.set_field(FAKE_PLACED.id, FAKE_PLACED.field(FAKE_HOST).unwrap(), PLACE);
        let watch = m.add_input("Watch Placed", None, None).unwrap();
        let mut host = Host::new(fakes.registry_of(&[&FAKE_APP, &FAKE_PLACED]), m);
        let input = host.current(&watch);
        let films = fakes.get(FAKE_APP.id);
        let news = Media { on: Some(r3cui_sdk::spot::Spot::new(PLACE, "Placed")), ..Media::titled("The news at eight") };
        films.set_stage(Stage { media: Some(news), open: Some(Instant::now()), ..library(false) });
        let mut there = |home: bool| {
            if home {
                host.key(input.as_ref(), RemoteKey::Home);
            }
            host.follow_library(input.as_ref(), true);
            host.show(input.as_ref(), true, false);
            (host.stage(input.as_ref()).media.is_some(), host.library(input.as_ref()).is_some())
        };
        assert_eq!([there(false), there(true), there(false)], [(true, true), (false, false), (false, false)]);
        // It pauses as it is left, and somebody goes back to it.
        let paused = |paused: bool| Stage { media: Some(Media { paused, on: Some(r3cui_sdk::spot::Spot::new(PLACE, "Placed")), ..Media::titled("The news at eight") }), open: Some(Instant::now()), ..library(false) };
        films.set_stage(paused(true));
        assert_eq!(there(false), (false, false));
        films.set_stage(paused(false));
        assert_eq!(there(false), (true, true));
    }

    #[tokio::test]
    async fn it_has_the_keys_while_its_page_is_looked_at_and_its_first_list_leads_out() {
        let mut on = set();
        on.front(FILMS);
        on.films.set_stage(library(true));
        on.show();
        assert_eq!(on.key(RemoteKey::Down), (vec![], vec![RemoteKey::Down]), "from another page they go to the TV");
        on.host.at(Page::Library);
        assert_eq!(on.key(RemoteKey::Down), (vec![RemoteKey::Down], vec![]));
        assert_eq!((on.key(RemoteKey::Back), on.host.leads_to()), ((vec![RemoteKey::Back], vec![]), None), "out of a list");
        on.films.set_stage(library(false));
        for key in [RemoteKey::Back, RemoteKey::Home, RemoteKey::Menu] {
            assert_eq!((on.key(key), on.host.leads_to(), on.host.leads_to()), ((vec![], vec![]), OUT, None), "{key:?}");
        }
        on.films.ui_intents();
        for intent in [UiIntent::Focus(3), UiIntent::Select, UiIntent::Back] {
            on.host.send_ui(on.watch.as_ref(), intent);
        }
        assert_eq!((on.films.ui_intents(), on.host.leads_to()), (vec![UiIntent::Focus(3), UiIntent::Select], OUT));
        on.host.send_ui(on.watch.as_ref(), UiIntent::NowPlaying);
        assert_eq!(on.host.leads_to(), OUT, "a touch on what plays");
    }

    #[tokio::test]
    async fn until_it_has_come_back_leads_out_and_nothing_goes_to_the_tv() {
        let mut on = set();
        on.front(FILMS);
        on.host.at(Page::Library);
        assert_eq!(on.show(), films(false));
        assert_eq!((on.key(RemoteKey::Down), on.host.leads_to()), ((vec![], vec![]), None));
        assert_eq!((on.key(RemoteKey::Back), on.host.leads_to()), ((vec![], vec![]), OUT));
    }

    #[tokio::test]
    async fn the_key_that_wakes_the_remote_does_nothing_on_the_tv() {
        let mut on = set();
        on.front(FILMS);
        on.films.set_stage(library(true));
        on.show();
        on.host.at(Page::Library);
        // In the dark its driver shows none.
        on.films.set_stage(Stage::default());
        assert_eq!(on.show_when(false), films(false));
        assert_eq!(on.key(RemoteKey::Down), (vec![RemoteKey::Down], vec![]));
        for key in [RemoteKey::Select, RemoteKey::Back, RemoteKey::Home, RemoteKey::Menu] {
            assert_eq!((on.key(key), on.host.leads_to()), ((vec![], vec![]), None), "{key:?}: nobody sees what that would do");
        }
        assert_eq!(on.key(RemoteKey::Stop), (vec![], vec![RemoteKey::Stop]));
        assert_eq!(on.show(), films(false));
        assert_eq!(on.key(RemoteKey::Back), (vec![RemoteKey::Back], vec![]), "the user is still inside the list");
    }

    #[tokio::test]
    async fn what_the_tv_plays_is_paused_whoever_plays_it() {
        let mut on = set();
        on.films.set_stage(library(false));
        // A song that goes on behind the app whose library this is.
        let song = Stage { media: Some(Media::titled("A song")), app: app("com.example.music"), front: Some(FILMS.into()), ..Stage::default() };
        on.pairable.set_stage(song);
        on.show();
        on.host.at(Page::Library);
        on.pairable.ui_intents();
        assert_eq!(on.key(RemoteKey::PlayPause), (vec![], vec![]), "it does not start the title that is highlighted");
        assert_eq!(on.pairable.ui_intents(), [UiIntent::PlayPause]);
        assert_eq!(on.key(RemoteKey::Next), (vec![], vec![RemoteKey::Next]));
        on.front(FILMS);
        on.show();
        assert_eq!(on.key(RemoteKey::PlayPause), (vec![RemoteKey::PlayPause], vec![]), "nothing plays");
    }

    #[tokio::test]
    async fn a_title_started_from_it_leads_to_what_plays_and_it_stays() {
        let mut on = set();
        on.front(FILMS);
        on.films.set_stage(Stage { left: 3, ..library(false) });
        on.host.at(Page::Library);
        assert_eq!((on.show(), on.host.leads_to()), (films(true), None), "those were started before");
        on.films.ui_intents();
        let playing = |left: u32| Stage { media: Some(Media::titled("Up")), left, ..library(false) };
        on.films.set_stage(playing(4));
        assert_eq!((on.show(), on.host.leads_to(), on.host.leads_to()), (films(true), OUT, None));
        on.host.at(Page::Screen);
        on.films.set_stage(playing(5));
        on.show();
        assert_eq!(on.host.leads_to(), None, "the user is on another page");

        // The TV may take so long over it that the remote is dark by then, when its driver shows no library.
        on.host.at(Page::Library);
        on.films.set_stage(Stage { library: None, ..playing(5) });
        on.show_when(false);
        assert_eq!(on.host.leads_to(), None, "that alone says nothing");
        on.films.set_stage(Stage { library: None, ..playing(6) });
        on.show_when(false);
        assert_eq!(on.host.leads_to(), OUT);
        on.films.set_stage(playing(6));
        assert_eq!((on.show(), on.host.leads_to()), (films(true), None));
        assert!(!on.films.ui_intents().contains(&UiIntent::Browse(false)));
    }

    #[tokio::test]
    async fn the_library_of_the_same_app_on_another_tv_is_asked_for_and_not_taken_back() {
        let all = [&FAKE_APP, &FAKE_BOX, &FAKE_PAIRABLE];
        let (fakes, mut m) = (Fakes::default(), Modules::default());
        for spec in all {
            m.add_driver(spec.id, Default::default());
        }
        let (telly, watch) = (m.add_input("Telly", None, None).unwrap(), m.add_input("Watch Pairable", None, None).unwrap());
        let mut host = Host::new(fakes.registry_of(&all), m);
        let films = fakes.get(FAKE_APP.id);
        for id in [FAKE_BOX.id, FAKE_PAIRABLE.id] {
            fakes.get(id).set_stage(Stage { app: app(FILMS), ..Stage::default() });
        }
        let browse = |films: &FakeDriver| films.ui_intents().into_iter().filter(|i| matches!(i, UiIntent::Browse(_))).collect::<Vec<_>>();
        for input in [&telly, &watch, &telly] {
            let input = host.current(input);
            host.follow_library(input.as_ref(), false);
            assert_eq!(browse(&films), [UiIntent::Browse(true)]);
        }
        host.follow_library(None, false);
        assert_eq!(browse(&films), [UiIntent::Browse(false)]);
    }

    #[tokio::test]
    async fn what_is_looked_at_stays_when_the_tv_goes_to_something_without_a_library() {
        let mut on = set();
        on.front(FILMS);
        on.films.set_stage(library(true));
        on.show();
        on.host.at(Page::Library);
        on.front("com.example.screensaver");
        assert_eq!(on.show(), films(true));
        on.host.at(Page::Favourites);
        assert_eq!(on.show(), films(true));
        assert_eq!((on.key(RemoteKey::Back), on.host.leads_to()), ((vec![], vec![]), OUT));
        assert_eq!(on.key(RemoteKey::Down), (vec![], vec![RemoteKey::Down]), "all but that is the TV's there");
        on.host.at(Page::Screen);
        assert_eq!(on.show(), None);
        on.front(FILMS);
        on.show();
        on.host.at(Page::Library);
        let mut m = on.host.modules().clone();
        m.remove_driver(FAKE_APP.id);
        on.host.apply(m);
        assert_eq!(on.show(), None, "its server is gone");
    }

    #[tokio::test]
    async fn an_app_is_opened_on_its_box() {
        let mut on = set();
        assert_eq!((on.host.box_of(on.watch.as_ref()).as_deref(), on.host.box_of(on.den.as_ref())), (Some(FAKE_PAIRABLE.id), None));
        assert!(on.host.open_app(FAKE_PAIRABLE.id, "app.com.example", "Example"));
        assert_eq!((on.show(), on.host.leads_to(), on.host.leads_to()), (None, OUT, None), "to where it is seen to open");
        assert!(!on.host.open_app("gone", "app.org.example.films", "Films"));
        assert_eq!((on.show(), on.host.leads_to()), (None, OUT));
        assert_eq!((on.pairable.apps_opened(), on.host.not_opened()), (vec!["app.com.example".to_string()], None), "that it opened is seen on the TV");
    }

    #[tokio::test]
    async fn an_app_on_its_way_is_given_up_for_another_or_as_the_tv_is_switched_off() {
        let mut on = set();
        let soon = || tokio::time::sleep(Duration::from_millis(50));
        on.pairable.hold_answers();
        assert!(on.host.open_app(FAKE_PAIRABLE.id, "app.org.example.films", "Films") && on.host.leads_to() == Some(Page::Library));
        soon().await;
        assert!(on.host.open_app(FAKE_PAIRABLE.id, "app.org.example.films", "Films") && on.host.leads_to() == Some(Page::Library));
        assert_eq!(on.pairable.apps_opened(), ["app.org.example.films"], "one more tap is only impatience");
        assert!(on.host.open_app(FAKE_PAIRABLE.id, "app.com.example", "Example"));
        soon().await;
        on.pairable.answer();
        soon().await;
        assert_eq!(on.pairable.apps_there(), ["app.com.example"]);
        for (n, switch) in [(2, true), (3, false)] {
            on.pairable.hold_answers();
            assert!(on.host.open_app(FAKE_PAIRABLE.id, "app.com.example", "Example"));
            soon().await;
            if switch { on.host.send_power(PowerIntent::Set(false)) } else { on.host.send_source(SourceIntent::Select("another".into())) };
            soon().await;
            on.pairable.answer();
            soon().await;
            assert_eq!((on.pairable.apps_opened().len(), on.pairable.apps_there().len(), on.host.not_opened()), (n + 1, 1, None));
        }
    }

    #[tokio::test]
    async fn an_app_that_does_not_open_is_told_of_and_its_library_goes() {
        let mut on = set();
        on.front("com.example.launcher");
        on.pairable.refuse("It is not installed there");
        let mut changes = on.host.changes();
        let failed = |on: &mut Set, name: &str| {
            assert!(on.host.open_app(FAKE_PAIRABLE.id, "app.org.example.films", name));
            assert_eq!((on.show(), on.host.leads_to(), on.host.not_opened()), (films(false), Some(Page::Library), None));
            on.host.at(Page::Library);
        };
        failed(&mut on, "Films");
        changes.changed().await.unwrap();
        assert_eq!((on.show(), on.host.leads_to()), (films(false), OUT));
        on.host.at(Page::Screen);
        assert_eq!((on.show(), on.host.leads_to()), (None, None));
        let first = on.host.not_opened().unwrap();
        assert_eq!((first.name.as_str(), first.failed.as_deref(), first.off), ("Films", Some("It is not installed there"), false));
        failed(&mut on, "Films again");
        changes.changed().await.unwrap();
        let second = on.host.not_opened().unwrap();
        assert!(second.run != first.run && second.name == "Films again", "one that was put away stays away, and the next is shown");
        // While an activity stands with a step that failed, or is on its way.
        on.films.set_progress(Some(Progress { run: 1, failed: Some("why".into()), ..Default::default() }));
        assert_eq!((on.host.not_opened(), on.host.progress().unwrap().run), (Some(second), 1), "each is told of");
    }

    #[tokio::test]
    async fn an_app_that_does_not_open_leaves_the_library_of_another_alone() {
        let mut on = set();
        on.front(FILMS);
        on.films.set_stage(library(true));
        on.show();
        on.pairable.refuse("It is not installed there");
        let mut changes = on.host.changes();
        for target in ["app.com.example.none", "app.org.example.films"] {
            assert!(on.host.open_app(FAKE_PAIRABLE.id, target, "An app"));
            on.host.leads_to();
            on.host.at(Page::Library);
            changes.changed().await.unwrap();
            assert_eq!((on.show(), on.host.leads_to()), (films(true), None), "{target}: the user is in that of the app in front");
        }
    }

    #[tokio::test]
    async fn back_leads_from_the_apps_and_the_other_keys_are_the_tvs() {
        let mut on = set();
        on.host.at(Page::Apps);
        assert_eq!((on.key(RemoteKey::Back), on.host.leads_to()), ((vec![], vec![]), OUT));
        assert_eq!((on.key(RemoteKey::Home), on.host.leads_to()), ((vec![], vec![RemoteKey::Home]), None));
        on.host.at(Page::Screen);
        assert_eq!((on.key(RemoteKey::Back), on.host.leads_to()), ((vec![], vec![RemoteKey::Back]), None));
    }

    #[tokio::test]
    async fn an_app_with_a_library_leads_there_at_once() {
        let mut on = set();
        on.front("com.example.launcher");
        let mut changes = on.host.changes();
        assert!(on.host.open_app(FAKE_PAIRABLE.id, "app.org.example.films", "Films"));
        assert_eq!((on.show(), on.host.leads_to()), (films(false), Some(Page::Library)));
        changes.changed().await.unwrap();
        assert_eq!((on.show(), on.host.leads_to()), (films(false), None), "its box has yet to say that it is there");
        on.front(FILMS);
        assert_eq!(on.show(), films(false));
        on.front("com.example.launcher");
        assert_eq!((on.show(), on.host.leads_to()), (None, None), "it was there, and was left on the TV");
    }

    #[test]
    fn an_app_that_never_comes_is_waited_for_no_longer() {
        let (opening, now) = (Opening::new("shield", "plex"), Instant::now());
        assert!(opening.goes_on(Some("shield"), None, now) && opening.goes_on(Some("shield"), Some("silo"), now));
        assert!(!opening.goes_on(Some("shield"), Some("plex"), now), "it is there");
        assert!(!opening.goes_on(Some("appletv"), None, now) && !opening.goes_on(None, None, now), "the user is elsewhere");
        assert!(!opening.goes_on(Some("shield"), None, now + OPENS_WITHIN));
    }

    /// What is told of the app in front, second by second.
    struct Told {
        f: Fronts,
        start: Instant,
    }

    impl Told {
        fn new() -> Self {
            Self { f: Fronts::default(), start: Instant::now() }
        }

        fn at(&self, second: u64) -> Instant {
            self.start + Duration::from_secs(second)
        }

        /// What the box "tv" says at this `second`, and the servers: `app` with `its` library, which plays or not, and the
        /// ones `open` there, with the second each was last used in.
        fn hear(&mut self, second: u64, word: (&str, &str, bool), open: &[(&str, u64)]) -> String {
            self.hear_on("tv", second, word, open)
        }

        fn hear_on(&mut self, on: &str, second: u64, (app, its, plays): (&str, &str, bool), open: &[(&str, u64)]) -> String {
            let some = |s: &str| Some(s.to_string()).filter(|s| !s.is_empty());
            let (open, now) = (open.iter().map(|(id, used)| (id.to_string(), self.at(*used))).collect(), self.at(second));
            self.f.hear(on, Word { app: some(app), its: some(its), plays }, open, now).unwrap_or_default().to_string()
        }
    }

    const PLEX: (&str, &str, bool) = ("com.plexapp.plex", "plex", false);
    const NETFLIX: (&str, &str, bool) = ("com.netflix.Netflix", "", false);
    const MUSIC: (&str, &str, bool) = ("com.spotify.client", "", true);
    const NOTHING: (&str, &str, bool) = ("", "", false);

    #[test]
    fn whichever_word_came_last_tells_the_app_in_front() {
        let mut t = Told::new();
        assert_eq!(t.hear(0, NOTHING, &[]), "", "nothing is known");
        assert_eq!(t.hear(1, NOTHING, &[("silo", 1)]), "silo", "its server says so");
        assert_eq!(t.hear(2, NOTHING, &[("emby", 2), ("silo", 1)]), "emby", "opened after it");
        assert_eq!(t.hear(3, NOTHING, &[("silo", 1)]), "", "closed again: what is there now is not known");
        assert_eq!(t.hear(4, PLEX, &[("silo", 1)]), "plex", "opened from here, or it plays");
        assert_eq!(t.hear(5, PLEX, &[]), "plex", "a server need not list it");
        assert_eq!(t.hear(6, PLEX, &[("silo", 6)]), "silo", "opened on the TV since");
        assert_eq!(t.hear(7, NETFLIX, &[("silo", 6)]), "", "a server may be late to see it go");
        assert_eq!(t.hear(8, NOTHING, &[("silo", 6)]), "", "the home screen");
        assert_eq!(t.hear_on("other", 9, NOTHING, &[("silo", 6)]), "silo", "another box");
    }

    #[test]
    fn a_live_channel_there_goes_before_all_else_until_the_box_is_sent_elsewhere() {
        let mut t = Told::new();
        let silo = || Some("silo".to_string());
        // It was used moments after another one, which the box still takes to be in front.
        assert_eq!(t.hear(290, NOTHING, &[("silo", 290)]), "silo");
        assert_eq!(t.hear(300, PLEX, &[("silo", 290)]), "plex");
        assert_eq!(t.hear(305, PLEX, &[("silo", 304)]), "plex", "that alone may be a last word");
        assert_eq!((t.f.sure(silo()), t.f.sure(None)), (silo(), None));
        assert_eq!(t.hear(306, PLEX, &[("silo", 304)]), "plex", "and it leaves nothing behind");
        // An app is opened from here, or its home screen, while the channel is still said to be on.
        for home in [false, true] {
            assert_eq!(t.f.sure(silo()), silo());
            if home { t.f.goes_home("tv", t.at(310)) } else { t.f.told("tv", Some("plex".into()), t.at(310)) }
            assert_eq!((t.f.sure(silo()), t.f.sure(silo())), (None, None), "that is yet to end");
            assert_eq!((t.f.sure(None), t.f.sure(silo())), (None, silo()), "and is news when it comes again");
        }
        // What did not come to pass leaves it as it was.
        t.f.told("tv", Some("emby".into()), t.at(320));
        t.f.told_in_vain("tv");
        assert_eq!(t.f.sure(silo()), silo());
    }

    #[test]
    fn of_several_that_are_listed_it_is_the_one_used_last() {
        let mut t = Told::new();
        assert_eq!(t.hear(300, NOTHING, &[("emby", 10), ("jellyfin", 290), ("plex", 200)]), "jellyfin");
        assert_eq!(t.hear(310, NOTHING, &[("emby", 309), ("jellyfin", 290), ("plex", 200)]), "emby", "somebody has gone back to it");
    }

    #[test]
    fn an_app_that_is_only_still_listed_is_not_in_front() {
        // Music plays, and Emby was used some minutes before it: nobody has it open.
        let mut t = Told::new();
        assert_eq!(t.hear(300, MUSIC, &[("emby", 100)]), "");
        assert_eq!(t.hear(310, MUSIC, &[("emby", 100)]), "");
        assert_eq!(t.hear(400, MUSIC, &[("emby", 399)]), "emby", "now somebody does, and the music goes on");
        assert_eq!(t.hear(500, NETFLIX, &[("emby", 399)]), "");
        assert_eq!(t.hear(505, NETFLIX, &[("emby", 502)]), "", "its last word as it was left");
        assert_eq!(t.hear(540, NETFLIX, &[("emby", 539)]), "emby");
    }

    #[test]
    fn an_app_that_plays_is_in_front_whatever_a_server_still_lists() {
        let mut t = Told::new();
        let plays = ("com.plexapp.plex", "plex", true);
        assert_eq!(t.hear(300, plays, &[]), "plex");
        assert_eq!(t.hear(301, plays, &[("jellyfin", 100)]), "plex", "it was left some minutes ago");
        assert_eq!(t.hear(302, PLEX, &[("jellyfin", 100)]), "plex", "paused");
        assert_eq!(t.hear(303, PLEX, &[("jellyfin", 100), ("silo", 303)]), "silo", "opened meanwhile");
        assert_eq!(t.hear(304, plays, &[("jellyfin", 100), ("silo", 303)]), "plex", "it plays again");
        assert_eq!(t.hear(305, PLEX, &[]), "plex");
        assert_eq!((t.hear(306, MUSIC, &[]), t.hear(307, MUSIC, &[("silo", 307)])), (String::new(), "silo".into()), "music plays on behind it");
    }

    #[test]
    fn what_the_box_was_told_from_here_counts_though_it_says_the_same_as_before() {
        let mut t = Told::new();
        assert_eq!(t.hear(0, PLEX, &[]), "plex");
        assert_eq!(t.hear(10, PLEX, &[("jellyfin", 9)]), "jellyfin", "opened on the TV since");
        t.f.told("tv", Some("plex".into()), t.at(11));
        assert_eq!(t.hear(12, PLEX, &[("jellyfin", 9)]), "plex", "opened from here again");
        t.f.goes_home("tv", t.at(13));
        assert_eq!(t.hear(14, PLEX, &[("jellyfin", 9)]), "");
        t.f.told("elsewhere", Some("silo".into()), t.at(15));
        assert_eq!(t.hear(16, PLEX, &[("jellyfin", 9), ("emby", 16)]), "emby");
        t.f.told("tv", Some("silo".into()), t.at(17));
        t.f.told_in_vain("tv");
        assert_eq!(t.hear(18, PLEX, &[("jellyfin", 9), ("emby", 16)]), "emby", "Silo is not installed there");
    }

    #[test]
    fn no_library_is_there_on_the_home_screen_though_a_server_still_lists_its_app() {
        for by_the_box in [false, true] {
            let mut t = Told::new();
            assert_eq!(t.hear(0, NOTHING, &[("emby", 0)]), "emby");
            if by_the_box {
                assert_eq!(t.hear(1, ("emby.media.emby-tvos", "emby", false), &[("emby", 0)]), "emby");
                assert_eq!(t.hear(2, NOTHING, &[("emby", 0)]), "", "the box knows that it went home");
            } else {
                t.f.goes_home("tv", t.at(2));
            }
            assert_eq!(t.hear(5, NOTHING, &[("emby", 4)]), "", "that was as it was left");
            assert_eq!(t.hear(200, NOTHING, &[("emby", 4)]), "");
            assert_eq!(t.hear(210, NOTHING, &[("emby", 208)]), "emby", "somebody has gone back to it");
            assert_eq!(t.hear(600, NOTHING, &[]), "", "nobody has used it for long");
        }
    }

    #[tokio::test]
    async fn an_app_on_its_way_stays_the_one_whatever_the_box_wakes_with() {
        let (fakes, all) = (Fakes::default(), [&FAKE_APP, &FAKE_APP_TOO, &FAKE_WAKER]);
        let mut m = Modules::default();
        for spec in all {
            m.add_driver(spec.id, Default::default());
        }
        let telly = m.add_input("Waker", None, None).unwrap();
        let mut host = Host::new(fakes.registry_of(&all), m);
        let (telly, tv) = (host.current(&telly), fakes.get(FAKE_WAKER.id));
        let library = |host: &mut Host| {
            host.follow_library(telly.as_ref(), true);
            host.library(telly.as_ref()).map(|(id, _)| id.to_string())
        };
        tv.hold_answers();
        assert!(host.open_app(FAKE_WAKER.id, "app.org.example.films", "Films"));
        assert_eq!(library(&mut host).as_deref(), Some(FAKE_APP.id));
        // It wakes with a title paused in the other one.
        tv.set_stage(Stage { media: Some(Media { paused: true, ..Media::titled("Up") }), app: app("org.example.series"), ..Stage::default() });
        assert_eq!(library(&mut host).as_deref(), Some(FAKE_APP.id));
        let mut changes = host.changes();
        tv.answer();
        changes.changed().await.unwrap();
        tv.set_stage(Stage { front: Some(FILMS.into()), ..Stage::default() });
        assert_eq!(library(&mut host).as_deref(), Some(FAKE_APP.id));
        tv.set_stage(Stage { front: Some("org.example.series".into()), ..Stage::default() });
        assert_eq!(library(&mut host).as_deref(), Some(FAKE_APP_TOO.id), "it was there, and another one is now");
    }

    #[tokio::test]
    async fn the_servers_are_asked_for_a_box_that_does_not_say_what_is_open() {
        let (fakes, all) = (Fakes::default(), [&FAKE_APP, &FAKE_APP_TOO, &FAKE_BOX, &FAKE_PAIRABLE]);
        let mut m = Modules::default();
        for spec in all {
            m.add_driver(spec.id, Default::default());
        }
        let (telly, watch) = (m.add_input("Telly", None, None).unwrap(), m.add_input("Watch Pairable", None, None).unwrap());
        let mut host = Host::new(fakes.registry_of(&all), m);
        let (telly, watch) = (host.current(&telly), host.current(&watch));
        let (films, series, tv) = (fakes.get(FAKE_APP.id), fakes.get(FAKE_APP_TOO.id), fakes.get(FAKE_BOX.id));
        let mut show = |input: &Option<Input>, awake: bool| {
            host.follow_library(input.as_ref(), awake);
            host.show(input.as_ref(), awake, false);
            host.library(input.as_ref()).map(|(id, _)| id.to_string())
        };
        assert_eq!(show(&watch, true), None);
        assert!(films.ui_intents().is_empty(), "that box says it by itself");
        assert_eq!(show(&telly, true), None);
        assert_eq!((films.ui_intents(), series.ui_intents()), (vec![UiIntent::Look(true)], vec![UiIntent::Look(true)]));
        series.set_stage(Stage { open: Some(Instant::now()), ..Stage::default() });
        assert_eq!(show(&telly, true).as_deref(), Some(FAKE_APP_TOO.id));
        assert_eq!(series.ui_intents(), [UiIntent::Browse(true), UiIntent::Shown(true)]);
        assert_eq!(show(&telly, false).as_deref(), Some(FAKE_APP_TOO.id), "it is still there when the remote wakes");
        assert_eq!((films.ui_intents(), series.ui_intents()), (vec![UiIntent::Look(false)], vec![UiIntent::Look(false), UiIntent::Shown(false)]));
        show(&telly, true);
        tv.set_stage(Stage { app: app(FILMS), ..Stage::default() });
        assert_eq!(show(&telly, true).as_deref(), Some(FAKE_APP.id), "the box has just said it itself");
        films.ui_intents();
        assert_eq!(show(&watch, true), None);
        assert!(films.ui_intents().contains(&UiIntent::Look(false)));
    }
}
