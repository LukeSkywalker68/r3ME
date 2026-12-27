//! The Silo driver: the server's library on the remote's own wall, with Silo's posters, and what the TV's Silo app
//! plays as Now Playing. OK or a touch on a title plays it on the TV.
//!
//! One task (`Brain`) owns what is on the screen. Requests run beside it and come back as `Done`.

use crate::api::{base_url, Api, Error};
use crate::browser::{Browser, Card, Contents, Open, Place, Want};
use crate::follow::{Follower, Link};
use crate::lan::link::{Command, Who as Me};
use crate::lan::{self, Find, Lan, Linked, Wanted};
use crate::player::{Player, Start, Started, Tracks};
use crate::roster::{Choice, Roster};
use crate::signin::SignIn;
use crate::wire::{Device, Identity, Item, Page, PinCheck, Profile, Version};
use crate::{catalog, entry, labels};
use r3cui_sdk::api::*;
use r3cui_sdk::DriverEntry;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

pub mod field {
    pub const SERVER: &str = "server";
    pub const PROFILE: &str = "profile";
    pub const PIN: &str = "pin";
    pub const TV: &str = "tv";
    /// The login session's refresh token.
    pub const SESSION: &str = "session";
    /// This remote's id on the server.
    pub const DEVICE: &str = "device";
}

pub static SPEC: Spec = Spec {
    id: "silo",
    name: "Silo",
    trademark: Trademark::None,
    // Silo's own artwork, which the app shows as supplied: https://siloserver.org/brand#usage.
    icon: "art:silo",
    fields: &[
        Field { key: field::SERVER, label: "Address", kind: FieldKind::Url, required: true, default: None },
        Field { key: field::PROFILE, label: "Profile", kind: FieldKind::Target(TargetKind::Profile), required: false, default: None },
        Field { key: field::PIN, label: "Profile PIN", kind: FieldKind::Secret, required: false, default: None },
        Field { key: field::TV, label: "Play on", kind: FieldKind::Target(TargetKind::MediaPlayer), required: false, default: None },
        Field { key: field::SESSION, label: "Session", kind: FieldKind::Credential, required: false, default: None },
        Field { key: field::DEVICE, label: "Device", kind: FieldKind::Credential, required: false, default: None },
    ],
    provides: Provides { remote: true, ui: true, ..Provides::NOTHING },
    address: Some(field::SERVER),
    pairing: Some(Pairing::Shown),
    many: false,
    taught: None,
};

/// What the app lists to carry this integration.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| Arc::new(Silo::start(e)) };

/// How long a notice stays up.
const NOTICE: Duration = Duration::from_secs(7);
/// Seek presses closer together than this go out as one.
const SEEK_GATHER: Duration = Duration::from_millis(350);
/// How long a seek's target stands while the device gets there.
const SEEK_HOLD: Duration = Duration::from_secs(3);
const STEP: i32 = 10;
const LEAP: i32 = 300;
/// The first list is read again when it is this old and comes back on screen.
const HOME_OLD: Duration = Duration::from_secs(300);
/// What the server offers is asked again when the screen comes back after this long.
const OFFER_OLD: Duration = Duration::from_secs(300);
/// The server's picture links run out after some hours: the titles on show are read again well before.
const LINKS_OLD: Duration = Duration::from_secs(3600);
/// How long after a part of a list failed to load it is asked for again.
const PART_AGAIN: Duration = Duration::from_secs(3);
const RETRY: [u64; 5] = [2, 5, 10, 30, 60];
/// What a TV offers when it asks whether anybody is still there: nothing to skip.
const KEEP_WATCHING: &str = "keep_watching";
/// How long keys keep the devices followed when the screen is another driver's.
const KEYS_FOLLOW: Duration = Duration::from_secs(60);

pub struct Silo {
    status: watch::Receiver<Status>,
    remote: mpsc::UnboundedSender<RemoteKey>,
    ui: UiPort,
    base: Option<String>,
    running: Option<(Api, Follower)>,
    links: Arc<Mutex<Option<Arc<dyn Links>>>>,
}

impl Silo {
    pub fn start(setup: &DriverEntry) -> Self {
        Self::with_tvs(setup, lan::at_home(&setup.text(field::SERVER).unwrap_or_default()))
    }

    /// Finds the TVs to follow at home its own way.
    pub fn with_tvs(setup: &DriverEntry, find: Find) -> Self {
        let (remote, keys) = mpsc::unbounded_channel();
        let (stage, intents, ui) = port(Stage::default());
        let base = setup.text(field::SERVER).map(|s| base_url(&s));
        let links = Arc::default();
        let idle = |status, base| Self { status: watch::channel(status).1, remote: remote.clone(), ui: ui.clone(), base, running: None, links: Arc::default() };
        let Some(server) = base.clone() else { return idle(Status::with(Health::NotSetUp, "Address missing"), None) };
        let Some(session) = setup.text(field::SESSION) else { return idle(Status::new(Health::NotPaired), base) };
        let api = Api::new(server, setup.text(field::DEVICE).unwrap_or_else(crate::api::uuid), session);
        let follower = Follower::start(api.clone());
        let (status_tx, status) = watch::channel(Status::new(Health::Connecting));
        let who = Arc::new(Who { profile: setup.text(field::PROFILE), pin: setup.text(field::PIN) });
        let (done, results) = mpsc::unbounded_channel();
        let brain = Brain {
            player: Player { api: api.clone(), follower: follower.clone(), links: Arc::clone(&links) },
            choice: Choice { set: setup.text(field::TV), last: None },
            who,
            signing_on: false,
            lan: Lan::start(find),
            linked: None,
            offer_at: Instant::now(),
            done,
            stage,
            status: status_tx,
            browser: Browser::default(),
            shown: false,
            connected: false,
            opening: None,
            browsing: false,
            session: String::new(),
            details: None,
            seek: None,
            notice: None,
            starting: None,
            asked: None,
            home_at: None,
            links_at: Instant::now(),
            keys_until: None,
        };
        tokio::spawn(brain.run(keys, intents, results));
        Self { status, remote, ui, base, running: Some((api, follower)), links }
    }
}

impl Driver for Silo {
    fn spec(&self) -> &'static Spec {
        &SPEC
    }

    fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    fn remote(&self) -> Option<mpsc::UnboundedSender<RemoteKey>> {
        Some(self.remote.clone())
    }

    fn ui(&self) -> Option<UiPort> {
        Some(self.ui.clone())
    }

    fn pair(&self) -> Option<PairStart> {
        let base = self.base.clone()?;
        Some(Box::pin(async move { Ok(Box::new(SignIn::start(base).await?) as Box<dyn Pairer>) }))
    }

    fn links(&self, tv: Arc<dyn Links>) {
        *self.links.lock().unwrap() = Some(tv);
    }

    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        self.running.as_ref().map(|(api, _)| api.renewed())
    }

    /// Profiles and devices go by name: a device's id lasts only as long as its app is open.
    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        let named = |names: Vec<String>| names.into_iter().map(|n| Target { id: n.clone(), name: n }).collect::<Vec<_>>();
        Box::pin(async move {
            let Some((api, follower)) = &self.running else { return Vec::new() };
            match kind {
                TargetKind::Profile => match api.get::<Page<Profile>>("/profiles", &[]).await {
                    Ok(profiles) => named(profiles.items.into_iter().map(|p| p.name).collect()),
                    Err(e) => {
                        tracing::warn!("silo profiles: {e}");
                        Vec::new()
                    }
                },
                TargetKind::MediaPlayer => match follower.sync(0, Duration::ZERO).await {
                    Ok(snapshot) => {
                        let roster = Roster { snapshot, at: Instant::now() };
                        let mut devices: Vec<&Device> = roster.others().collect();
                        devices.sort_by_key(|d| (!d.is_tv(), d.name.to_lowercase()));
                        named(devices.into_iter().map(|d| d.name.clone()).collect())
                    }
                    Err(e) => {
                        tracing::warn!("silo devices: {e}");
                        Vec::new()
                    }
                },
                _ => Vec::new(),
            }
        })
    }
}

/// Whose library it is, as set up.
struct Who {
    profile: Option<String>,
    pin: Option<String>,
}

/// What a request beside the brain came back with.
enum Done {
    Connected(Result<Contents, Status>, bool),
    Home(crate::Result<Contents>),
    Opened(u64, crate::Result<(Place, Contents)>),
    Part(Want, crate::Result<Vec<Card>>),
    Details(String, crate::Result<Box<Item>>),
    /// What starting a title has got to.
    Starting(u64, String),
    Started(u64, Result<Started, String>),
    Told(Result<(), String>),
    /// What the server offers was asked again.
    Looked(crate::Result<()>),
}

struct Seek {
    to: f64,
    /// When it goes out; `None` once it has.
    due: Option<Instant>,
    until: Instant,
}

struct Notice {
    text: String,
    until: Option<Instant>,
}

struct Brain {
    player: Player,
    choice: Choice,
    who: Arc<Who>,
    /// Under way: picking the profile and reading the first list.
    signing_on: bool,
    lan: Lan,
    /// The TV that plays, while it can be reached at home.
    linked: Option<Linked>,
    offer_at: Instant,
    done: mpsc::UnboundedSender<Done>,
    stage: watch::Sender<Stage>,
    status: watch::Sender<Status>,
    browser: Browser,
    shown: bool,
    connected: bool,
    /// The list being opened, by a number, so that an answer nobody waits for any more is dropped.
    opening: Option<(u64, Place)>,
    /// The library is up although something plays.
    browsing: bool,
    /// The playback session last on Now Playing.
    session: String,
    /// The title on Now Playing; `None` in it while it could not be read.
    details: Option<(String, Option<Arc<Item>>)>,
    seek: Option<Seek>,
    notice: Option<Notice>,
    /// The title being started, by a number like `opening`.
    starting: Option<u64>,
    /// The title that a touch would put in the place of what plays, and until when a second one does.
    asked: Option<(String, Instant)>,
    home_at: Option<Instant>,
    links_at: Instant,
    keys_until: Option<(Instant, crate::follow::Busy)>,
}

fn ticket() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn status_of(e: &Error) -> Status {
    match e {
        Error::SignedOut => Status::with(Health::NotPaired, "Signed out"),
        Error::Unreachable(_) => Status::new(Health::Down),
        e => Status::with(Health::Down, e.to_string()),
    }
}

/// Who this remote is to a TV at home: one signed in to the same server.
async fn introduce(api: &Api, lan: &Lan) {
    match api.ask::<Identity>("/system/identity").await {
        Ok(server) => lan.introduce(Me { device_id: api.device().to_string(), device_name: crate::api::DEVICE_NAME.into(), server: api.server_id(), identity: server.server_id }),
        Err(e) => tracing::info!("silo: no identity, so no TV is followed at home: {e}"),
    }
}

/// Picks the profile, proves its PIN, and reads what the server offers and the first list. The `bool`: trying again may
/// help.
async fn connect(api: &Api, who: &Who) -> Result<Contents, (Status, bool)> {
    let failed = |e: Error| (status_of(&e), !matches!(e, Error::SignedOut));
    let profiles: Page<Profile> = api.get("/profiles", &[]).await.map_err(failed)?;
    let found = match &who.profile {
        Some(name) => profiles.items.iter().find(|p| p.name.trim().eq_ignore_ascii_case(name.trim())),
        None => profiles.items.iter().find(|p| p.is_primary).or(profiles.items.first()),
    };
    let missing = || (Status::with(Health::NotSetUp, "Pick a profile"), false);
    let profile = found.ok_or_else(missing)?;
    let mut proof = String::new();
    if profile.has_pin {
        let pin = who.pin.as_ref().ok_or((Status::with(Health::NotSetUp, "Profile PIN missing"), false))?;
        // Asked once: every wrong PIN counts towards locking the profile.
        let check: PinCheck = api.post(&format!("/profiles/{}/verify-pin", crate::api::escape(&profile.id)), &serde_json::json!({ "pin": pin }), crate::api::TIMEOUT).await.map_err(|e| match e.status() {
            Some(_) => (Status::with(Health::NotSetUp, e.to_string()), false),
            None => (status_of(&e), true),
        })?;
        match check.profile_token.filter(|_| check.valid) {
            Some(token) => proof = token,
            None => return Err((Status::with(Health::NotSetUp, "Wrong profile PIN"), false)),
        }
    }
    api.act_as(profile.id.clone(), proof);
    api.look().await.map_err(failed)?;
    catalog::home(api).await.map_err(failed)
}

impl Brain {
    /// Picks the profile and reads the first list, again and again until it works or cannot.
    fn sign_on(&mut self) {
        if std::mem::replace(&mut self.signing_on, true) {
            return;
        }
        let (api, done, who, lan) = (self.player.api.clone(), self.done.clone(), self.who.clone(), self.lan.clone());
        tokio::spawn(async move {
            let mut tries = 0;
            loop {
                let (answer, again) = match connect(&api, &who).await {
                    Ok(home) => (Ok(home), false),
                    Err((status, again)) => (Err(status), again),
                };
                let up = answer.is_ok();
                if done.send(Done::Connected(answer, again)).is_err() || !again {
                    if up {
                        introduce(&api, &lan).await;
                    }
                    return;
                }
                tokio::time::sleep(Duration::from_secs(RETRY[tries.min(RETRY.len() - 1)])).await;
                tries += 1;
            }
        });
    }

    async fn run(mut self, mut keys: mpsc::UnboundedReceiver<RemoteKey>, mut intents: mpsc::UnboundedReceiver<UiIntent>, mut results: mpsc::UnboundedReceiver<Done>) {
        let (mut roster, mut link, mut linked) = (self.player.follower.roster(), self.player.follower.link(), self.lan.linked());
        self.sign_on();
        loop {
            let wake = self.next_due();
            let closed = self.stage.clone();
            tokio::select! {
                key = keys.recv() => match key {
                    Some(key) => self.key(key),
                    None => return,
                },
                intent = intents.recv() => match intent {
                    Some(intent) => self.intent(intent),
                    None => return,
                },
                Some(done) = results.recv() => self.done(done),
                Ok(()) = roster.changed() => {}
                Ok(()) = link.changed() => {
                    let link = link.borrow_and_update().clone();
                    self.linked(link);
                }
                Ok(()) = linked.changed() => self.linked = linked.borrow_and_update().clone(),
                _ = tokio::time::sleep_until(wake.into()) => {}
                _ = closed.closed() => return,
            }
            let now = roster.borrow_and_update().clone();
            self.show(now.as_ref());
        }
    }

    /// When something on screen changes by itself.
    fn next_due(&self) -> Instant {
        let far = Instant::now() + Duration::from_secs(3600);
        let seek = self.seek.as_ref().map(|s| s.due.unwrap_or(s.until));
        let notice = self.notice.as_ref().and_then(|n| n.until);
        let keys = self.keys_until.as_ref().map(|(t, _)| *t);
        [seek, notice, keys].into_iter().flatten().min().unwrap_or(far)
    }

    fn roster(&self) -> Option<Roster> {
        self.player.follower.roster().borrow().clone()
    }

    /// What plays, and when its position was so.
    fn playing(&self) -> Option<(Device, Instant)> {
        let roster = self.roster()?;
        roster.playing(&self.choice).map(|d| self.up_to_date(d.clone(), roster.at))
    }

    /// The TV that plays this, when it can be reached at home.
    fn linked_to(&self, device: &Device) -> Option<&Linked> {
        self.linked.as_ref().filter(|l| l.playing.state.session_id.as_deref() == Some(&device.session_id))
    }

    /// What the server says of a device, with what the TV itself says over it: the TV says it as it happens.
    fn up_to_date(&self, mut device: Device, at: Instant) -> (Device, Instant) {
        let Some(playing) = self.linked_to(&device).map(|l| &l.playing) else { return (device, at) };
        (device.position, device.paused) = (playing.state.current_time, !playing.state.is_playing);
        (device, playing.at.into_std())
    }

    fn say(&mut self, text: impl Into<String>, lasting: bool) {
        self.notice = Some(Notice { text: text.into(), until: (!lasting).then(|| Instant::now() + NOTICE) });
    }

    fn beside(&self, work: impl std::future::Future<Output = Done> + Send + 'static) {
        let done = self.done.clone();
        tokio::spawn(async move { drop(done.send(work.await)) });
    }

    // What came in.

    fn intent(&mut self, intent: UiIntent) {
        match intent {
            UiIntent::Shown(yes) => {
                self.shown = yes;
                self.follow();
                if yes && self.connected {
                    self.refresh();
                }
            }
            UiIntent::PlayPause => self.play_pause(),
            UiIntent::Seek(by) => self.seek_by(by),
            UiIntent::Audio(i) => self.pick_audio(i),
            UiIntent::Subtitle(i) => self.pick_subtitle(i),
            UiIntent::Focus(at) => self.browser.focus(at),
            UiIntent::Select => self.touched(),
            UiIntent::NowPlaying => self.browsing = false,
            UiIntent::Back if self.playing().is_some() && !self.browsing => self.browsing = true,
            UiIntent::Back => self.back(),
        }
    }

    fn key(&mut self, key: RemoteKey) {
        if !self.shown {
            // The keys are Silo's and the screen is not: they act on what plays, so that has to be known.
            self.keys_until = Some((Instant::now() + KEYS_FOLLOW, self.player.follower.busy()));
        }
        if self.playing().is_some() && !self.browsing {
            return match key {
                RemoteKey::Select | RemoteKey::PlayPause => self.play_pause(),
                RemoteKey::Left => self.seek_by(-STEP),
                RemoteKey::Right => self.seek_by(STEP),
                RemoteKey::ChannelDown => self.seek_by(-LEAP),
                RemoteKey::ChannelUp => self.seek_by(LEAP),
                RemoteKey::Previous => self.seek_to(0.0),
                RemoteKey::Next => self.next_episode(),
                RemoteKey::Stop => self.stop(),
                RemoteKey::Back | RemoteKey::Menu => self.browsing = true,
                RemoteKey::Home => {
                    self.browser.home();
                    self.browsing = true;
                }
                RemoteKey::Up | RemoteKey::Down | RemoteKey::Record => {}
            };
        }
        match key {
            RemoteKey::Select => self.open_focused(),
            RemoteKey::Back => self.back(),
            RemoteKey::Home => {
                self.opening = None;
                self.browser.home();
            }
            // Out of the library, to what plays meanwhile.
            RemoteKey::Menu => self.browsing = false,
            RemoteKey::PlayPause if self.browsing => self.play_pause(),
            RemoteKey::PlayPause => self.open_focused(),
            RemoteKey::Stop => self.stop(),
            RemoteKey::Previous | RemoteKey::Next | RemoteKey::Record => {}
            step => self.browser.step(step),
        }
    }

    fn done(&mut self, done: Done) {
        match done {
            // Only the PIN had to be proved again: the list the user is in stays, and what they picked opens now.
            Done::Connected(Ok(home), _) if self.connected => {
                self.signing_on = false;
                self.status.send_replace(Status::new(Health::Up));
                self.browser.renew_home(home);
                if let Some((_, place)) = self.opening.take() {
                    self.open(place);
                }
            }
            Done::Connected(Ok(home), _) => {
                self.signing_on = false;
                (self.connected, self.home_at, self.links_at) = (true, Some(Instant::now()), Instant::now());
                self.status.send_replace(Status::new(Health::Up));
                self.browser.enter(Place::Home, home);
                self.follow();
            }
            Done::Connected(Err(status), again) => {
                self.signing_on = again;
                if self.opening.take().is_some() {
                    self.notice = None;
                }
                tracing::info!("silo: {}{}", status.word(), if again { "; trying again" } else { "" });
                self.status.send_replace(status);
            }
            Done::Home(Ok(home)) => self.browser.renew_home(home),
            Done::Home(Err(e)) => self.failed(&e),
            Done::Opened(ticket, _) if self.opening.as_ref().is_none_or(|(id, _)| *id != ticket) => {}
            // It is opened once the PIN has been proved again.
            Done::Opened(_, Err(e)) if e.wants_pin() => self.failed(&e),
            Done::Opened(_, answer) => {
                (self.opening, self.notice) = (None, None);
                match answer {
                    Ok((place, contents)) => self.browser.enter(place, contents),
                    Err(e) => {
                        self.failed(&e);
                        self.say(e.to_string(), false);
                    }
                }
            }
            Done::Part(want, answer) => {
                let cards = answer.map_err(|e| self.failed(&e)).ok();
                self.browser.arrived(want.list, want.offset, cards);
            }
            Done::Details(id, answer) => {
                if self.details.as_ref().is_some_and(|(shown, _)| *shown == id) {
                    let item = answer.map_err(|e| tracing::warn!("silo title {id}: {e}")).ok();
                    // Unreadable, it is still shown to be playing.
                    self.details = Some((id.clone(), Some(Arc::new(item.map_or_else(|| Item { content_id: id, title: "Playing".into(), ..Default::default() }, |i| *i)))));
                }
            }
            Done::Starting(ticket, _) | Done::Started(ticket, _) if self.starting != Some(ticket) => {}
            Done::Starting(_, what) => self.say(what, true),
            Done::Started(_, Ok(Started::On(device))) => {
                (self.starting, self.notice, self.browsing) = (None, None, false);
                self.choice.last = Some(device);
            }
            Done::Started(_, Ok(Started::Told(tv))) => {
                self.starting = None;
                self.say(format!("{tv} was told to play it"), false);
            }
            Done::Started(_, Err(why)) => {
                (self.starting, self.notice) = (None, None);
                if !why.is_empty() {
                    self.say(why, false);
                }
            }
            Done::Told(Ok(())) | Done::Looked(Ok(())) => {}
            Done::Looked(Err(e)) => self.failed(&e),
            Done::Told(Err(why)) => {
                self.seek = None;
                self.say(why, false);
            }
        }
    }

    fn linked(&mut self, link: Link) {
        match link {
            Link::Unknown => {}
            Link::Up if self.connected => drop(self.status.send_replace(Status::new(Health::Up))),
            Link::Up => {}
            Link::Unable(why) => self.say(why, false),
            Link::Failed(e) => self.failed(&e),
        }
    }

    fn failed(&mut self, e: &Error) {
        tracing::warn!("silo: {e}");
        if e.wants_pin() {
            return self.sign_on();
        }
        // A refusal is about one request; the server is there.
        if !matches!(e, Error::Refused { .. }) {
            self.status.send_replace(status_of(e));
        }
    }

    // The library.

    fn follow(&self) {
        self.player.follower.shown(self.shown && self.connected);
    }

    fn refresh(&mut self) {
        if self.offer_at.elapsed() > OFFER_OLD {
            self.offer_at = Instant::now();
            let api = self.player.api.clone();
            self.beside(async move { Done::Looked(api.look().await) });
        }
        if self.links_at.elapsed() > LINKS_OLD {
            self.links_at = Instant::now();
            self.browser.stale();
        }
        if self.home_at.is_some_and(|t| t.elapsed() > HOME_OLD) {
            self.reload_home();
        }
    }

    fn reload_home(&mut self) {
        self.home_at = Some(Instant::now());
        let api = self.player.api.clone();
        self.beside(async move { Done::Home(catalog::home(&api).await) });
    }

    fn back(&mut self) {
        if self.opening.take().is_some() {
            self.notice = None;
        } else if !self.browser.back() {
            self.browsing = false;
        }
    }

    /// A touch opens a list and plays a title at once. While the TV plays another, the first one only asks: a finger on
    /// the wall is not to end a film.
    fn touched(&mut self) {
        let replaces = || self.roster().is_some_and(|r| r.target(&self.choice).is_some_and(Device::plays));
        match self.browser.focused() {
            Open::Play(content) if !self.plays(&content) && replaces() && !self.asked.as_ref().is_some_and(|(asked, until)| *asked == content && *until > Instant::now()) => {
                self.say("Tap again to play this instead", false);
                self.asked = Some((content, Instant::now() + NOTICE));
            }
            _ => self.open_focused(),
        }
    }

    fn plays(&self, content: &str) -> bool {
        self.playing().is_some_and(|(d, _)| d.content_id == content)
    }

    fn open_focused(&mut self) {
        self.asked = None;
        match self.browser.focused() {
            Open::Nothing => {}
            Open::Place(place) => self.open(place),
            // On to it, rather than from the start.
            Open::Play(content) if self.plays(&content) => self.browsing = false,
            Open::Play(content) => {
                let title = self.browser.focused_title();
                self.start(Start { content, position: None, tracks: None }, &title);
            }
        }
    }

    fn open(&mut self, place: Place) {
        let id = ticket();
        self.opening = Some((id, place.clone()));
        self.say("Opening…", true);
        let api = self.player.api.clone();
        self.beside(async move { Done::Opened(id, catalog::open(&api, place).await) });
    }

    // Playing.

    fn start(&mut self, start: Start, title: &str) {
        let id = ticket();
        self.starting = Some(id);
        self.say(if title.is_empty() { "Starting…".into() } else { format!("Starting {title}…") }, true);
        let (player, choice, say) = (self.player.clone(), self.choice.clone(), self.saying(id));
        self.beside(async move { Done::Started(id, player.start(&start, &choice, say).await) });
    }

    /// Shows what starting the title `id` has got to.
    fn saying(&self, id: u64) -> impl Fn(String) + Send + 'static {
        let done = self.done.clone();
        move |what| drop(done.send(Done::Starting(id, what)))
    }

    /// Tells the TV at home, or else through the server. Each of these says where to end up, so one that got through
    /// without its receipt does no harm the second time.
    fn control(&self, device: Device, action: &'static str, position: Option<f64>) {
        let player = self.player.clone();
        let at_home = self.linked_to(&device).map(|l| l.tv.clone());
        let command = match (action, position) {
            ("play", _) => Some(Command::Play),
            ("pause", _) => Some(Command::Pause),
            ("stop_all", _) => Some(Command::Stop),
            ("seek", Some(to)) => Some(Command::Seek(to)),
            _ => None,
        };
        self.beside(async move {
            if let (Some(tv), Some(command)) = (at_home, command) {
                match tv.tell(command).await {
                    Ok(()) => return Done::Told(Ok(())),
                    Err(e) => tracing::info!("silo: {action} at home: {e}; through the server instead"),
                }
            }
            let told = player.control(&device, action, position).await;
            Done::Told(told.map(drop).map_err(|e| if e.is_conflict() { "Playback changed: try again".into() } else { e.to_string() }))
        });
    }

    /// Tells the TV at home something the server has no word for. `false` when it is not to be reached there.
    fn tell(&self, command: impl FnOnce(&Linked) -> Option<Command>) -> bool {
        let Some((device, _)) = self.playing() else { return false };
        let Some((tv, command)) = self.linked_to(&device).and_then(|l| Some((l.tv.clone(), command(l)?))) else { return false };
        self.beside(async move { Done::Told(tv.tell(command).await) });
        true
    }

    fn play_pause(&mut self) {
        if let Some((device, _)) = self.playing() {
            let action = if device.paused { "play" } else { "pause" };
            self.control(device, action, None);
        }
    }

    fn stop(&mut self) {
        if let Some((device, _)) = self.playing() {
            self.control(device, "stop_all", None);
        }
    }

    /// Where the title is now, a seek under way included.
    fn position(&self, device: &Device, at: Instant) -> f64 {
        match &self.seek {
            Some(s) => s.to,
            None if device.paused => device.position,
            None => device.position + at.elapsed().as_secs_f64(),
        }
    }

    fn seek_by(&mut self, by: i32) {
        if let Some((device, at)) = self.playing() {
            self.seek_to(self.position(&device, at) + f64::from(by));
        }
    }

    fn seek_to(&mut self, to: f64) {
        let total = self.total();
        let most = if total > 0.0 { (total - 1.0).max(0.0) } else { f64::MAX };
        let now = Instant::now();
        self.seek = Some(Seek { to: to.clamp(0.0, most), due: Some(now + SEEK_GATHER), until: now + SEEK_GATHER + SEEK_HOLD });
    }

    /// Skips what the TV offers to skip, such as an intro, or goes on to the next episode.
    fn next_episode(&mut self) {
        let skips = |l: &Linked| {
            let state = &l.playing.state;
            let moment = state.context_actions.iter().flatten().find(|m| m.name != KEEP_WATCHING).map(|m| Command::Moment(m.id.clone()));
            moment.or_else(|| state.has_next_episode.then_some(Command::NextEpisode))
        };
        if self.tell(skips) {
            return;
        }
        let Some((_, Some(item))) = self.details.clone() else { return };
        if item.kind != "episode" {
            return;
        }
        let id = ticket();
        self.starting = Some(id);
        let (player, choice, say) = (self.player.clone(), self.choice.clone(), self.saying(id));
        self.beside(async move {
            let next = catalog::next_episode(&player.api, &item).await.map_err(|e| e.to_string());
            Done::Started(id, match next {
                Ok(Some(content)) => player.start(&Start { content, position: None, tracks: None }, &choice, say).await,
                Ok(None) => Err("No next episode".into()),
                Err(why) => Err(why),
            })
        });
    }

    fn pick_audio(&mut self, at: usize) {
        if !self.tell(|l| l.playing.state.audio_tracks.get(at).map(|t| Command::Audio(t.track_id))) {
            self.start_with(|t| t.audio = Some(at));
        }
    }

    fn pick_subtitle(&mut self, at: Option<usize>) {
        let track = |l: &Linked| match at {
            Some(at) => l.playing.state.subtitle_tracks.get(at).map(|t| Command::Subtitle(Some(t.track_id))),
            None => Some(Command::Subtitle(None)),
        };
        if !self.tell(track) {
            self.start_with(|t| t.subtitle = Some(at));
        }
    }

    /// Another audio or subtitle track on a device that is not reached at home. The server cannot switch one, but a
    /// title can be started with one: so it is stopped and started again where it was.
    fn start_with(&mut self, change: impl FnOnce(&mut Tracks)) {
        let Some((device, at)) = self.playing() else { return };
        let file = device.file_id.clone();
        let mut tracks = Tracks {
            audio: labels::track_index(&device.audio_track_id, &file, "audio"),
            subtitle: if device.subtitles_off { Some(None) } else { labels::track_index(&device.subtitle_track_id, &file, "subtitle").map(Some) },
            file,
        };
        let before = tracks.clone();
        change(&mut tracks);
        if tracks != before {
            let position = self.position(&device, at);
            self.start(Start { content: device.content_id.clone(), position: Some(position), tracks: Some(tracks) }, "");
        }
    }

    // The screen.

    fn show(&mut self, roster: Option<&Roster>) {
        let now = Instant::now();
        if self.notice.as_ref().is_some_and(|n| n.until.is_some_and(|t| t <= now)) {
            self.notice = None;
        }
        if self.keys_until.as_ref().is_some_and(|(t, _)| *t <= now) {
            self.keys_until = None;
        }
        let device = roster.and_then(|r| r.playing(&self.choice).map(|d| self.up_to_date(d.clone(), r.at)));
        self.follow_session(device.as_ref().map(|(d, _)| d));
        // Followed at home for as long as somebody looks, or uses the keys.
        let looked_at = self.shown || self.keys_until.is_some();
        self.lan.want(device.as_ref().filter(|(d, _)| looked_at && d.is_tv()).map(|(d, _)| Wanted { name: d.name.clone(), session: d.session_id.clone() }));
        if let Some((device, _)) = &device {
            if let Some(s) = self.seek.as_mut().filter(|s| s.due.is_some_and(|t| t <= now)) {
                s.due = None;
                let to = s.to;
                self.control(device.clone(), "seek", Some(to));
            }
        }
        // Reached, or given up on: the device's own position counts again.
        let reached = |s: &Seek| s.due.is_none() && device.as_ref().is_some_and(|(d, _)| (d.position - s.to).abs() < 1.5);
        if self.seek.as_ref().is_some_and(|s| s.until <= now || reached(s)) {
            self.seek = None;
        }
        let media = device.as_ref().and_then(|(d, at)| self.media(d, *at));
        // Playing, but the title's page is still on its way: the wall stays until then.
        let library = ((media.is_none() || self.browsing) && self.shown).then(|| self.browser.library(self.notice.as_ref().map_or("", |n| n.text.as_str()), self.browsing)).flatten();
        if library.is_some() {
            for want in self.browser.wants() {
                let api = self.player.api.clone();
                self.beside(async move {
                    let part = catalog::part(&api, &want).await;
                    if part.is_err() {
                        // It is asked for again as soon as this is known, so the server gets a pause first.
                        tokio::time::sleep(PART_AGAIN).await;
                    }
                    Done::Part(want, part)
                });
            }
        }
        let next = Stage { media, library, app: None };
        self.stage.send_if_modified(|s| {
            let changed = *s != next;
            *s = next;
            changed
        });
    }

    /// Playback began, ended or went on to another title.
    fn follow_session(&mut self, device: Option<&Device>) {
        let (session, content) = device.map_or(("", ""), |d| (d.session_id.as_str(), d.content_id.as_str()));
        if session != self.session {
            if session.is_empty() {
                // What was just watched shows as such where it is on the wall.
                self.browser.stale();
                self.home_at = self.home_at.map(|_| Instant::now());
                if self.shown {
                    self.reload_home();
                }
            } else if self.session.is_empty() {
                self.browsing = false;
            }
            (self.session, self.seek) = (session.to_string(), None);
        }
        if content.is_empty() {
            self.browsing = false;
            self.details = None;
        } else if self.details.as_ref().is_none_or(|(id, _)| id != content) {
            self.details = Some((content.to_string(), None));
            let (api, id) = (self.player.api.clone(), content.to_string());
            self.beside(async move {
                let item = catalog::details(&api, &id).await;
                Done::Details(id, item.map(Box::new))
            });
        }
    }

    fn total(&self) -> f64 {
        let file = self.playing().map(|(d, _)| d.file_id).unwrap_or_default();
        self.details.as_ref().and_then(|(_, i)| i.as_ref()).map_or(0.0, |i| length_of(i, &file))
    }

    fn media(&self, device: &Device, at: Instant) -> Option<Media> {
        let (_, Some(item)) = self.details.as_ref()? else { return None };
        let mut media = media_of(item, device, self.seek.as_ref().map_or((device.position, at), |s| (s.to, Instant::now())));
        if let Some(linked) = self.linked_to(device) {
            // The tracks as the TV has them: those are what it switches between.
            let state = &linked.playing.state;
            let named = |tracks: &[lan::link::TvTrack]| tracks.iter().map(|t| Track { label: t.title.clone(), detail: t.detail.clone().unwrap_or_default() }).collect();
            let at = |tracks: &[lan::link::TvTrack], id: Option<i64>| tracks.iter().position(|t| Some(t.track_id) == id);
            if !state.audio_tracks.is_empty() {
                (media.audio, media.audio_current) = (named(&state.audio_tracks), at(&state.audio_tracks, state.selected_audio_track_id));
            }
            (media.subtitles, media.subtitle_current) = (named(&state.subtitle_tracks), at(&state.subtitle_tracks, state.selected_subtitle_track_id));
        }
        Some(media)
    }
}

fn version<'a>(item: &'a Item, file: &str) -> Option<&'a Version> {
    item.versions.iter().find(|v| v.file_id == file)
}

fn length_of(item: &Item, file: &str) -> f64 {
    let own = version(item, file).map_or(0, |v| v.duration) as f64;
    [own, item.duration_seconds, item.runtime as f64 * 60.0].into_iter().find(|l| *l > 0.0).unwrap_or_default()
}

fn media_of(item: &Item, device: &Device, (position, measured_at): (f64, Instant)) -> Media {
    let file = version(item, &device.file_id);
    let (audio, subtitles) = (file.map(labels::audio).unwrap_or_default(), file.map(labels::subtitles).unwrap_or_default());
    // A device that never changed its track names none: it plays the one Silo picked.
    let picked = || file.and_then(|f| f.effective_audio_track_index.or_else(|| f.audio_tracks.iter().position(|a| a.is_default)).or((!f.audio_tracks.is_empty()).then_some(0)));
    let audio_current = labels::track_index(&device.audio_track_id, &device.file_id, "audio").or_else(picked).filter(|i| *i < audio.len());
    let subtitle_current = labels::track_index(&device.subtitle_track_id, &device.file_id, "subtitle").filter(|i| !device.subtitles_off && *i < subtitles.len());
    let backdrop = if item.series_backdrop_url.is_empty() { &item.backdrop_url } else { &item.series_backdrop_url };
    Media {
        title: item.title.clone(),
        subtitle: if item.kind == "episode" { entry::numbers(item.season_number, item.episode_number) } else if item.year > 0 { item.year.to_string() } else { String::new() },
        paused: device.paused,
        position: Duration::from_secs_f64(position.max(0.0)),
        measured_at,
        total: Duration::from_secs_f64(length_of(item, &device.file_id)),
        format: audio_current.map(|i| audio[i].detail.clone()).unwrap_or_default(),
        poster: entry::poster(item).to_string(),
        backdrop: backdrop.clone(),
        audio,
        audio_current,
        subtitles,
        subtitle_current,
    }
}
