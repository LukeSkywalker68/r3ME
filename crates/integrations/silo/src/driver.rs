//! The Silo driver: the server's library on the remote's own wall, with Silo's posters, and what the TV's Silo app
//! plays as Now Playing. OK or a touch on a title plays it on the TV.
//!
//! One task (`Brain`) owns what is on the screen. Requests run beside it and come back as `Done`.

use crate::api::{base_url, Acting, Api, Error};
use crate::browser::{Browser, Card, Contents, Open, Place, Want};
use crate::follow::{Follower, Link};
use crate::lan::link::{Command, State, Tv, TvTrack, Who as Me};
use crate::lan::{self, Find, Lan};
use crate::player::{Player, Start, Started, Tracks};
use crate::roster::{spot_of, Choice, Known, Listed, Roster};
use crate::signin::SignIn;
use crate::wire::{Account, Device, Identity, Item, Page, PinCheck, Profile, Version, Whose};
use crate::{catalog, entry, labels};
use r3cui_sdk::api::*;
use r3cui_sdk::run::is_over;
use r3cui_sdk::spot::Spot;
use r3cui_sdk::DriverEntry;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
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
    /// Where Silo was last open at home, so that of several boxes the right one is told to open it.
    pub const SEEN: &str = "seen";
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
        VIEWER_FIELD,
        Field { key: field::SESSION, label: "Session", kind: FieldKind::Credential, required: false, default: None },
        Field { key: field::DEVICE, label: "Device", kind: FieldKind::Credential, required: false, default: None },
        Field { key: field::SEEN, label: "Last open on", kind: FieldKind::Credential, required: false, default: None },
    ],
    provides: Provides { remote: true, ui: true, library: true, ..Provides::NOTHING },
    address: Some(field::SERVER),
    pairing: Some(Pairing::Shown),
    many: false,
    taught: None,
    apps: &["org.siloserver.silo"],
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
/// How often a TV on which Silo is open is told of once more: somebody may have gone home there, and back to it.
const THERE_STILL: Duration = Duration::from_secs(30);
/// How long keys keep the devices followed when the screen is another driver's.
const KEYS_FOLLOW: Duration = Duration::from_secs(60);
/// The TVs at home are let go as the remote falls asleep. For so long after it has woken, what played then is taken to
/// play still, until they are found again.
const WAKING: Duration = Duration::from_secs(4);
/// The user who went to Silo has to do with something else by now, if the server took longer than this to answer.
const STILL_THERE: Duration = Duration::from_secs(60);
/// How long the TVs at home get to be found for a list to pick one from.
const TVS_WITHIN: Duration = Duration::from_millis(1500);
/// Two lengths of one file that differ by less than this are the same.
const SAME_LENGTH: f64 = 3.0;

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
        let follower = Follower::start(api.clone(), find);
        let (status_tx, status) = watch::channel(Status::new(Health::Connecting));
        let who = Arc::new(Who { profile: setup.text(field::PROFILE), pin: setup.text(field::PIN) });
        let (done, results) = mpsc::unbounded_channel();
        let brain = Brain {
            player: Player { api: api.clone(), follower: follower.clone(), links: Arc::clone(&links) },
            choice: Choice { set: setup.text(field::TV), seen: setup.text(field::SEEN).and_then(|t| Spot::read(&t)), viewer: setup.text(VIEWER), ..Choice::default() },
            who,
            signing_on: false,
            offer_at: SystemTime::now(),
            done,
            stage,
            status: status_tx,
            browser: Browser::default(),
            shown: false,
            connected: false,
            opening: None,
            browsing: false,
            visited: false,
            left: 0,
            looks: false,
            session: String::new(),
            details: None,
            seek: None,
            notice: None,
            starting: None,
            asked: None,
            home_at: None,
            links_at: SystemTime::now(),
            keys_until: None,
            last: None,
            waking_until: None,
            finding_until: None,
            picked_early: None,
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

    fn links(&self, boxes: Arc<dyn Links>) {
        *self.links.lock().unwrap() = Some(boxes);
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
                TargetKind::Profile | TargetKind::Viewer => match api.get::<Page<Profile>>("/profiles", &[]).await {
                    Ok(profiles) => named(profiles.items.into_iter().map(|p| p.name).collect()),
                    Err(e) => {
                        tracing::warn!("silo profiles: {e}");
                        Vec::new()
                    }
                },
                TargetKind::MediaPlayer => {
                    let _looking = follower.busy();
                    follower.lan.look();
                    let tvs = async {
                        // The first to be found may not be the only one.
                        tokio::time::sleep(TVS_WITHIN).await;
                        follower.lan.tvs().borrow().clone()
                    };
                    let (listed, home) = tokio::join!(follower.sync(0, Duration::ZERO), tvs);
                    let listed = listed.map_err(|e| tracing::warn!("silo devices: {e}")).ok().map(|snapshot| Listed { snapshot, at: Instant::now() });
                    let Some(roster) = Roster::of(listed, home, Whose::Unknown, &Known::new()) else { return Vec::new() };
                    let mut devices: Vec<&Device> = roster.others().collect();
                    devices.sort_by_key(|d| (!d.is_tv(), d.name.to_lowercase()));
                    named(devices.into_iter().map(|d| d.name.clone()).collect())
                }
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
    /// Silo was to be opened on the TV.
    AppOpened(u64, Result<(), String>),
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

/// Something being started on the TV, by a number like `opening`. Another in its place ends the work on it.
struct Starting {
    id: u64,
    /// The title; `None` for Silo alone.
    content: Option<String>,
    work: tokio::task::AbortHandle,
}

impl Drop for Starting {
    fn drop(&mut self) {
        self.work.abort();
    }
}

struct Brain {
    player: Player,
    choice: Choice,
    who: Arc<Who>,
    /// Under way: picking the profile and reading the first list.
    signing_on: bool,
    offer_at: SystemTime,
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
    /// It is looked at over the screen of a box, and is up there whatever plays.
    visited: bool,
    /// How many titles were started from there.
    left: u32,
    /// Whether Silo is open on the box the user watches is to be found out.
    looks: bool,
    /// The playback session last on Now Playing.
    session: String,
    /// The title on Now Playing; `None` in it while it could not be read.
    details: Option<(String, Option<Arc<Item>>)>,
    seek: Option<Seek>,
    notice: Option<Notice>,
    starting: Option<Starting>,
    /// The title that a touch would put in the place of what plays, and until when a second one does.
    asked: Option<(String, Instant)>,
    home_at: Option<SystemTime>,
    links_at: SystemTime,
    keys_until: Option<(Instant, shelf::need::Busy)>,
    /// What played when that was last known, and until when it stands for what plays now.
    last: Option<Now>,
    waking_until: Option<Instant>,
    /// Whether Silo is open on the box the user watches has just begun to be found out: until then it is as it was.
    finding_until: Option<Instant>,
    /// When the user went to Silo before the server had answered.
    picked_early: Option<Instant>,
}

type Say = Box<dyn Fn(String) + Send + Sync>;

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

/// Who this remote is to a TV at home: one signed in to the same server, and what it starts titles as. A TV may have the
/// server by another address, so without the server's identity it is taken for a stranger: that is asked for until there
/// is an answer.
async fn introduce(api: &Api, lan: &Lan, profile: Profile) {
    let mut tries = 0;
    let identity = loop {
        match api.ask::<Identity>("/system/identity").await {
            Ok(server) => break server.server_id,
            // A server too old to have one.
            Err(e @ (Error::Refused { .. } | Error::NotSilo(_))) if e.status() != Some(429) => {
                tracing::info!("silo: no identity, so only a TV with the same address for the server is found at home: {e}");
                break String::new();
            }
            Err(e) => {
                tracing::info!("silo: the server's identity: {e}");
                tokio::time::sleep(Duration::from_secs(RETRY[tries.min(RETRY.len() - 1)])).await;
                tries += 1;
            }
        }
    };
    let account = api.get::<Account>("/account/me", &[]).await.map_err(|e| tracing::info!("silo: whose account this is: {e}")).unwrap_or_default();
    lan.introduce(Me {
        device_id: api.device().to_string(),
        device_name: crate::api::DEVICE_NAME.into(),
        server: api.server_id(),
        identity,
        address: api.address().to_string(),
        user: account.id,
        profile: profile.id,
        profile_name: profile.name,
    });
}

/// Picks the profile, proves its PIN, and reads what the server offers and the first list. The `bool`: trying again may
/// help.
async fn connect(api: &Api, who: &Who) -> Result<(Contents, Profile), (Status, bool)> {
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
    // The first profile is told what all of them play. With a PIN of its own the remote is it only when set up so.
    let manager = profiles.items.iter().find(|p| p.is_primary).filter(|p| !p.has_pin || p.id == profile.id);
    let manager = manager.map(|p| (p.id.clone(), if p.id == profile.id { proof.clone() } else { String::new() }));
    let names = profiles.items.iter().map(|p| p.name.clone()).collect();
    api.act_as(Acting { profile: Some((profile.id.clone(), proof)), name: profile.name.clone(), manager, names });
    api.look().await.map_err(failed)?;
    Ok((catalog::home(api).await.map_err(failed)?, profile.clone()))
}

impl Brain {
    /// Picks the profile and reads the first list, again and again until it works or cannot.
    fn sign_on(&mut self) {
        if std::mem::replace(&mut self.signing_on, true) {
            return;
        }
        let (api, done, who, lan) = (self.player.api.clone(), self.done.clone(), self.who.clone(), self.player.follower.lan.clone());
        tokio::spawn(async move {
            let mut tries = 0;
            loop {
                let (answer, again, profile) = match connect(&api, &who).await {
                    Ok((home, profile)) => (Ok(home), false, Some(profile)),
                    Err((status, again)) => (Err(status), again, None),
                };
                if done.send(Done::Connected(answer, again)).is_err() || !again {
                    // Until the driver is gone, for a server that does not answer this.
                    if let Some(profile) = profile {
                        tokio::select! {
                            () = introduce(&api, &lan, profile) => {}
                            () = done.closed() => {}
                        }
                    }
                    return;
                }
                tokio::time::sleep(Duration::from_secs(RETRY[tries.min(RETRY.len() - 1)])).await;
                tries += 1;
            }
        });
    }

    async fn run(mut self, mut keys: mpsc::UnboundedReceiver<RemoteKey>, mut intents: mpsc::UnboundedReceiver<UiIntent>, mut results: mpsc::UnboundedReceiver<Done>) {
        let (mut roster, mut link) = (self.player.follower.roster(), self.player.follower.link());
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
        let there = self.stage.borrow().open.filter(|_| self.looks).map(|at| at + THERE_STILL).filter(|at| *at > Instant::now());
        [seek, notice, keys, there, self.waking_until, self.finding_until].into_iter().flatten().min().unwrap_or(far)
    }

    fn roster(&self) -> Option<Roster> {
        self.player.follower.roster().borrow().clone()
    }

    /// Which device the remote is for, with the input on now, and whom.
    fn choice(&self) -> Choice {
        let Some((on, in_front)) = self.player.watched() else { return self.choice.clone() };
        // Whoever is named for this one box, if it is a profile here, goes before whom Silo's own setup names.
        let is_known = |name: &String| self.player.api.acting().names.iter().any(|n| n.trim().eq_ignore_ascii_case(name.trim()));
        let viewer = on.viewer.clone().filter(is_known).or_else(|| self.choice.viewer.clone());
        // A library looked at over a box's own screen is for that box, whichever Silo's setup names.
        let set = self.choice.set.clone().filter(|_| !on.here);
        Choice { set, watched: Some(on.spot()), in_front, viewer, ..self.choice.clone() }
    }

    /// Whether Silo is open on the box the user watches. The server may list a TV for a while after it was closed there; one
    /// at home that is there is open.
    fn is_open_there(&self, roster: &Roster) -> bool {
        let Some((on, _)) = self.player.watched() else { return false };
        roster.others().any(|d| d.is_tv() && (d.home.is_some() || d.plays()) && (on.spot().is(&d.spot()) || d.live.is_some() && on.spot().is(&self.player.spot_of(d))))
    }

    /// What plays.
    fn playing(&self) -> Option<Now> {
        self.playing_in(self.roster().as_ref())
    }

    fn playing_in(&self, roster: Option<&Roster>) -> Option<Now> {
        let now = roster.and_then(|r| Now::of(r, &self.choice()));
        // Nobody looks, or has only just begun to: that the TV is not there says nothing. One that is has the last word.
        let unsure = self.waking_until.is_some() || !self.is_looked_at();
        let is_there = |last: &Now| roster.is_some_and(|r| r.at_home(&last.device).is_some());
        let found = now.or_else(|| self.last.clone().filter(|last| unsure && !is_there(last)));
        // A library beside a box's own screen is about what plays on that box, and on no other device of the same profile.
        let here = self.player.watched().map(|(on, _)| on).filter(|on| on.here);
        found.filter(|now| here.as_ref().is_none_or(|on| on.spot().is(&self.player.spot_of(&now.device))))
    }

    fn is_looked_at(&self) -> bool {
        self.shown || self.keys_until.is_some()
    }

    fn wakes(&mut self) {
        if !self.is_looked_at() {
            self.last.take_if(|last| last.is_over());
            self.waking_until = Some(Instant::now() + WAKING);
        }
    }

    /// Remembers the TV at home that Silo is open on, for when it is closed. Of several it is the one used last.
    fn remember(&mut self, roster: &Roster) {
        let used = || roster.others().find(|d| d.home.is_some() && self.choice.last.as_deref() == Some(&d.name)).and_then(|d| roster.at_home(d));
        let Some(spot) = roster.only_home().or_else(used).map(spot_of) else { return };
        if self.choice.seen.as_ref() != Some(&spot) {
            self.player.api.keep(field::SEEN, spot.write());
            self.choice.seen = Some(spot);
        }
    }

    fn say(&mut self, text: impl Into<String>, lasting: bool) {
        self.notice = Some(Notice { text: text.into(), until: (!lasting).then(|| Instant::now() + NOTICE) });
    }

    fn beside(&self, work: impl std::future::Future<Output = Done> + Send + 'static) -> tokio::task::AbortHandle {
        let done = self.done.clone();
        tokio::spawn(async move { drop(done.send(work.await)) }).abort_handle()
    }

    // What came in.

    fn intent(&mut self, intent: UiIntent) {
        match intent {
            UiIntent::Shown(yes) => {
                if yes {
                    self.wakes();
                }
                self.shown = yes;
                self.follow();
                if yes && self.connected {
                    self.refresh();
                }
            }
            UiIntent::Picked => self.picked(),
            UiIntent::PlayPause => self.play_pause(),
            UiIntent::Seek(by) => self.seek_by(by),
            UiIntent::Audio(i) => self.pick_audio(i),
            UiIntent::Subtitle(i) => self.pick_subtitle(i),
            UiIntent::Focus(at) => self.browser.focus(at),
            UiIntent::Select => self.touched(),
            UiIntent::NowPlaying => self.leave(),
            UiIntent::Back if self.playing().is_some() && !self.in_library() => self.browsing = true,
            UiIntent::Back => self.back(),
            UiIntent::Browse(yes) => (self.browsing, self.visited) = (false, yes),
            UiIntent::Look(yes) => {
                self.looks = yes;
                self.finding_until = yes.then(|| Instant::now() + WAKING);
                self.follow();
            }
        }
    }

    /// The library is up whether or not something plays.
    fn in_library(&self) -> bool {
        self.browsing || self.visited
    }

    /// Out of the library, to what plays. One beside the screen of a box stays there, and the host leads from it.
    fn leave(&mut self) {
        if self.visited {
            self.left += 1;
        } else {
            self.browsing = false;
        }
    }

    fn key(&mut self, key: RemoteKey) {
        if !self.shown {
            self.wakes();
            // The keys are Silo's and the screen is not: they act on what plays, so that has to be known.
            self.keys_until = Some((Instant::now() + KEYS_FOLLOW, self.player.follower.busy()));
        }
        if let Some(now) = self.playing().filter(|_| !self.in_library()) {
            return match key {
                // A live channel is gone about on the TV itself. Without a box for that, there is the library.
                key if now.device.live.is_some() && !matches!(key, RemoteKey::Back | RemoteKey::Menu | RemoteKey::Home) => {
                    self.browsing |= !self.player.press(&now.device, key);
                }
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
            RemoteKey::Menu => self.leave(),
            RemoteKey::PlayPause if self.in_library() && self.playing().is_some() => self.play_pause(),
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
                (self.connected, self.home_at, self.links_at) = (true, Some(SystemTime::now()), SystemTime::now());
                self.status.send_replace(Status::new(Health::Up));
                self.browser.enter(Place::Home, home);
                self.follow();
                if self.picked_early.take().is_some_and(|t| self.shown && t.elapsed() < STILL_THERE) {
                    self.picked();
                }
            }
            Done::Connected(Err(status), again) => {
                self.signing_on = again;
                if self.opening.take().is_some() {
                    self.notice = None;
                }
                tracing::info!("silo: {}{}", status.word(), if again { "; trying again" } else { "" });
                self.status.send_replace(status);
            }
            Done::Home(Ok(home)) => {
                self.linked(Link::Up);
                self.browser.renew_home(home);
            }
            Done::Home(Err(e)) => self.failed(&e),
            Done::Opened(ticket, _) if self.opening.as_ref().is_none_or(|(id, _)| *id != ticket) => {}
            // It is opened once the PIN has been proved again.
            Done::Opened(_, Err(e)) if e.wants_pin() => self.failed(&e),
            Done::Opened(_, answer) => {
                (self.opening, self.notice) = (None, None);
                match answer {
                    Ok((place, contents)) => {
                        self.linked(Link::Up);
                        self.browser.enter(place, contents);
                    }
                    Err(e) => {
                        self.failed(&e);
                        self.say(e.to_string(), false);
                    }
                }
            }
            Done::Part(want, answer) => {
                match &answer {
                    Ok(_) => self.linked(Link::Up),
                    Err(e) => self.failed(e),
                }
                self.browser.arrived(want.list, want.offset, answer.ok());
            }
            Done::Details(id, answer) => {
                if self.details.as_ref().is_some_and(|(shown, _)| *shown == id) {
                    let item = answer.map_err(|e| tracing::warn!("silo title {id}: {e}")).ok();
                    // Unreadable, it is still shown to be playing.
                    self.details = Some((id.clone(), Some(Arc::new(item.map_or_else(|| Item { content_id: id, title: "Playing".into(), ..Default::default() }, |i| *i)))));
                }
            }
            Done::Starting(ticket, _) | Done::Started(ticket, _) | Done::AppOpened(ticket, _) if self.starting.as_ref().is_none_or(|s| s.id != ticket) => {}
            Done::Starting(_, what) => self.say(what, true),
            Done::Started(_, Ok(Started::On(device))) => {
                self.choice.started = self.starting.take().and_then(|s| Some((device.clone(), s.content.clone()?)));
                self.notice = None;
                self.leave();
                self.choice.last = Some(device);
            }
            Done::Started(_, Ok(Started::Told(tv))) => {
                self.starting = None;
                self.say(format!("{tv} was told to play it"), false);
            }
            Done::AppOpened(_, Ok(())) => {
                (self.starting, self.notice) = (None, None);
                if let Some(on) = self.player.elsewhere(&self.choice()) {
                    self.say(format!("Titles play on {on}, as set under Play on"), false);
                }
            }
            Done::Started(_, Err(why)) | Done::AppOpened(_, Err(why)) => {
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
            // Without the server's part in it, the TVs at home are still there to play on.
            Link::Up | Link::Unable => {}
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
        self.player.follower.shown((self.shown || self.looks) && self.connected);
    }

    fn refresh(&mut self) {
        if is_over(self.offer_at, OFFER_OLD) {
            self.offer_at = SystemTime::now();
            let api = self.player.api.clone();
            self.beside(async move { Done::Looked(api.look().await) });
        }
        if is_over(self.links_at, LINKS_OLD) {
            self.links_at = SystemTime::now();
            self.browser.stale();
        }
        if self.home_at.is_some_and(|t| is_over(t, HOME_OLD)) {
            self.reload_home();
        }
    }

    fn reload_home(&mut self) {
        self.home_at = Some(SystemTime::now());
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
        let replaces = || self.roster().is_some_and(|r| r.target(&self.choice()).is_some_and(Device::plays));
        match self.browser.focused() {
            Open::Play(content) if !self.plays(&content) && replaces() && !self.asked.as_ref().is_some_and(|(asked, until)| *asked == content && *until > Instant::now()) => {
                self.say("Tap again to play this instead", false);
                self.asked = Some((content, Instant::now() + NOTICE));
            }
            _ => self.open_focused(),
        }
    }

    fn plays(&self, content: &str) -> bool {
        self.playing().is_some_and(|now| now.device.content_id == content)
    }

    fn open_focused(&mut self) {
        self.asked = None;
        match self.browser.focused() {
            Open::Nothing => {}
            Open::Place(place) => self.open(place),
            // On to it, rather than from the start.
            Open::Play(content) if self.plays(&content) => self.leave(),
            Open::Play(content) => {
                let title = self.browser.focused_title();
                self.start(Start { content, title, position: None, tracks: None });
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

    fn start(&mut self, start: Start) {
        // One more touch on a title that is on its way is only impatience.
        if start.tracks.is_none() && self.starting.as_ref().is_some_and(|s| s.content.as_ref() == Some(&start.content)) {
            return;
        }
        self.say(if start.title.is_empty() { "Starting…".into() } else { format!("Starting {}…", start.title) }, true);
        self.begin(Some(start.content.clone()), |id, player, choice, say| async move { Done::Started(id, player.start(&start, &choice, say).await) });
    }

    /// Starts something on the TV, in the place of what was being started.
    fn begin<F>(&mut self, content: Option<String>, work: impl FnOnce(u64, Player, Choice, Say) -> F)
    where
        F: std::future::Future<Output = Done> + Send + 'static,
    {
        let id = ticket();
        let done = self.done.clone();
        // Shows what starting it has got to.
        let say: Say = Box::new(move |what| drop(done.send(Done::Starting(id, what))));
        let work = self.beside(work(id, self.player.clone(), self.choice(), say));
        self.starting = Some(Starting { id, content, work });
    }

    /// The user has just gone to Silo: it is to be open on the TV too. A title they picked by now opens it as well.
    fn picked(&mut self) {
        if !self.connected {
            self.picked_early = Some(Instant::now());
        } else if self.starting.is_none() {
            self.begin(None, |id, player, choice, say| async move { Done::AppOpened(id, player.open_app(&choice, say).await) });
        }
    }

    /// Tells the TV at home, or else through the server. Each of these says where to end up, so one that got through
    /// without its receipt does no harm the second time.
    fn control(&self, now: Now, action: &'static str, position: Option<f64>) {
        let player = self.player.clone();
        let Now { device, tv: mut at_home, .. } = now;
        let command = match (action, position) {
            ("play", _) => Some(Command::Play),
            ("pause", _) => Some(Command::Pause),
            ("stop_all", _) => Some(Command::Stop),
            ("seek", Some(to)) => Some(Command::Seek(to)),
            _ => None,
        };
        self.beside(async move {
            if at_home.is_none() && !device.is_listed() {
                at_home = player.found_again(&device).await;
                if at_home.is_none() {
                    return Done::Told(Err(format!("{} did not answer", device.name)));
                }
            }
            if let (Some(tv), Some(command)) = (at_home, command) {
                match tv.tell(command).await {
                    Ok(()) => return Done::Told(Ok(())),
                    Err(e) if !device.is_listed() => return Done::Told(Err(e)),
                    Err(e) => tracing::info!("silo: {action} at home: {e}; through the server instead"),
                }
            }
            let told = player.control(&device, action, position).await;
            Done::Told(told.map(drop).map_err(|e| if e.is_conflict() { "Playback changed: try again".into() } else { e.to_string() }))
        });
    }

    /// Tells the TV at home something the server has no word for. `false` when it is not to be reached there.
    fn tell(&self, command: impl FnOnce(&State) -> Option<Command>) -> bool {
        let Some(Now { tv: Some(tv), state: Some(state), .. }) = self.playing() else { return false };
        let Some(command) = command(&state) else { return false };
        self.beside(async move { Done::Told(tv.tell(command).await) });
        true
    }

    /// For a live channel, which Silo takes no command for.
    fn tell_the_box(&mut self, device: &Device, key: RemoteKey) {
        if !self.player.press(device, key) {
            self.say(format!("There is no input for {}", device.name), false);
        }
    }

    fn play_pause(&mut self) {
        if let Some(now) = self.playing() {
            if now.device.live.is_some() {
                return self.tell_the_box(&now.device, RemoteKey::PlayPause);
            }
            let action = if now.device.paused { "play" } else { "pause" };
            self.control(now, action, None);
        }
    }

    fn stop(&mut self) {
        if let Some(now) = self.playing() {
            if now.device.live.is_some() {
                return self.tell_the_box(&now.device, RemoteKey::Stop);
            }
            self.control(now, "stop_all", None);
        }
    }

    /// Where the title is now, a seek under way included.
    fn position(&self, now: &Now) -> f64 {
        match &self.seek {
            Some(s) => s.to,
            None if now.device.paused => now.device.position,
            None => now.device.position + now.at.elapsed().as_secs_f64(),
        }
    }

    fn seek_by(&mut self, by: i32) {
        if let Some(now) = self.playing() {
            self.seek_to(self.position(&now) + f64::from(by));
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
        let skips = |state: &State| {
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
        self.begin(None, |id, player, choice, say| async move {
            let next = catalog::next_episode(&player.api, &item).await.map_err(|e| e.to_string());
            Done::Started(id, match next {
                Ok(Some(content)) => player.start(&Start { content, title: item.series_title.clone(), position: None, tracks: None }, &choice, say).await,
                Ok(None) => Err("No next episode".into()),
                Err(why) => Err(why),
            })
        });
    }

    fn pick_audio(&mut self, at: usize) {
        if !self.tell(|state| state.audio_tracks.get(at).map(|t| Command::Audio(t.track_id))) {
            self.start_with(|t| t.audio = Some(at));
        }
    }

    fn pick_subtitle(&mut self, at: Option<usize>) {
        let track = |state: &State| match at {
            Some(at) => state.subtitle_tracks.get(at).map(|t| Command::Subtitle(Some(t.track_id))),
            None => Some(Command::Subtitle(None)),
        };
        if !self.tell(track) {
            self.start_with(|t| t.subtitle = Some(at));
        }
    }

    /// Another audio or subtitle track on a device that is not reached at home. The server cannot switch one, but a
    /// title can be started with one: so it is stopped and started again where it was.
    fn start_with(&mut self, change: impl FnOnce(&mut Tracks)) {
        // The server is the one to do it.
        let Some(now) = self.playing().filter(|now| now.device.is_listed()) else { return };
        let (position, device) = (self.position(&now), now.device);
        let file = device.file_id.clone();
        let mut tracks = Tracks {
            audio: labels::track_index(&device.audio_track_id, &file, "audio"),
            subtitle: if device.subtitles_off { Some(None) } else { labels::track_index(&device.subtitle_track_id, &file, "subtitle").map(Some) },
            file,
        };
        let before = tracks.clone();
        change(&mut tracks);
        if tracks != before {
            self.start(Start { content: device.content_id.clone(), title: String::new(), position: Some(position), tracks: Some(tracks) });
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
        self.waking_until.take_if(|t| *t <= now);
        if let Some(roster) = roster {
            self.remember(roster);
        }
        let playing = self.playing_in(roster);
        self.last = playing.clone().map(Now::without_the_tv);
        self.follow_session(playing.as_ref().map(|p| &p.device));
        if let Some(playing) = &playing {
            if let Some(s) = self.seek.as_mut().filter(|s| s.due.is_some_and(|t| t <= now)) {
                s.due = None;
                let to = s.to;
                self.control(playing.clone(), "seek", Some(to));
            }
        }
        // Reached, or given up on: the device's own position counts again.
        let reached = |s: &Seek| s.due.is_none() && playing.as_ref().is_some_and(|p| (p.device.position - s.to).abs() < 1.5);
        if self.seek.as_ref().is_some_and(|s| s.until <= now || reached(s)) {
            self.seek = None;
        }
        let media = playing.as_ref().and_then(|p| self.media(p));
        // Playing, but the title's page is still on its way: the wall stays until then.
        let library = ((media.is_none() || self.in_library()) && self.shown).then(|| self.browser.library(self.notice.as_ref().map_or("", |n| n.text.as_str()), self.browsing)).flatten();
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
        let is_there = roster.is_some_and(|r| self.is_open_there(r));
        self.finding_until.take_if(|t| is_there || *t <= now);
        let before = self.stage.borrow().open;
        let open = if !self.looks {
            before
        } else if is_there {
            // It is there right now, which is said again from time to time.
            Some(before.filter(|at| now.saturating_duration_since(*at) < THERE_STILL).unwrap_or(now))
        } else {
            before.filter(|_| self.finding_until.is_some())
        };
        let next = Stage { media, library, open, left: self.left, ..Stage::default() };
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
                self.home_at = self.home_at.map(|_| SystemTime::now());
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
            if device.is_some_and(|d| d.live.is_some()) {
                return;
            }
            let (api, id) = (self.player.api.clone(), content.to_string());
            self.beside(async move {
                let item = catalog::details(&api, &id).await;
                Done::Details(id, item.map(Box::new))
            });
        }
    }

    fn total(&self) -> f64 {
        let (Some(now), Some((_, Some(item)))) = (self.playing(), &self.details) else { return 0.0 };
        now.length(item)
    }

    fn media(&self, now: &Now) -> Option<Media> {
        if let Some(live) = &now.device.live {
            let viewer = if let (Whose::Of(_, name), false) = (&now.device.whose, now.is_ours) { name.clone() } else { String::new() };
            return Some(Media { on: Some(self.player.spot_of(&now.device)), viewer, ..entry::live(live) });
        }
        let (_, Some(item)) = self.details.as_ref()? else { return None };
        let position = self.seek.as_ref().map_or((now.device.position, now.at), |s| (s.to, Instant::now()));
        let mut media = media_of(item, &now.device, now.file(item), position);
        media.total = Duration::from_secs_f64(now.length(item));
        media.on = Some(self.player.spot_of(&now.device));
        if let (Whose::Of(_, name), false) = (&now.device.whose, now.is_ours) {
            media.viewer.clone_from(name);
        }
        if let Some(state) = &now.state {
            // Not a title of the library, or none that this profile may see.
            if let Some(title) = state.title.as_ref().filter(|t| item.kind.is_empty() && !t.is_empty()) {
                (media.title, media.subtitle) = (title.clone(), state.subtitle.clone().unwrap_or_default());
                media.poster = state.poster_url.clone().unwrap_or_default();
            }
            // The tracks as the TV has them: those are what it switches between.
            let named = |tracks: &[TvTrack]| tracks.iter().map(|t| Track { label: t.title.clone(), detail: t.detail.clone().unwrap_or_default() }).collect();
            let at = |tracks: &[TvTrack], id: Option<i64>| tracks.iter().position(|t| Some(t.track_id) == id);
            if !state.audio_tracks.is_empty() {
                (media.audio, media.audio_current) = (named(&state.audio_tracks), at(&state.audio_tracks, state.selected_audio_track_id));
            }
            (media.subtitles, media.subtitle_current) = (named(&state.subtitle_tracks), at(&state.subtitle_tracks, state.selected_subtitle_track_id));
        }
        Some(media)
    }
}

/// What plays, on which device.
#[derive(Clone)]
struct Now {
    device: Device,
    /// It is the playback of whom the remote is for.
    is_ours: bool,
    /// When its position was so.
    at: Instant,
    /// The TV itself, when it can be reached at home, and what it says of what it does.
    tv: Option<Tv>,
    state: Option<State>,
}

impl Now {
    fn of(roster: &Roster, choice: &Choice) -> Option<Self> {
        let device = roster.playing(choice)?.clone();
        let home = roster.at_home(&device);
        let playing = home.and_then(|h| h.playing.clone());
        let at = playing.as_ref().map_or(roster.at, |p| p.at.into_std());
        let is_ours = roster.is_ours(&device, choice);
        Some(Self { device, is_ours, at, tv: home.map(|h| h.tv.clone()), state: playing.map(|p| p.state) })
    }

    /// It would have come to its end by now.
    fn is_over(&self) -> bool {
        let length = self.state.as_ref().map_or(0.0, |s| s.duration);
        length > 0.0 && !self.device.paused && self.device.position + self.at.elapsed().as_secs_f64() > length
    }

    /// To be kept: whoever holds on to a TV keeps the conversation with it going.
    fn without_the_tv(self) -> Self {
        Self { tv: None, ..self }
    }

    /// The file it plays. A TV at home does not say, so then it is the one that is as long and has as many tracks.
    fn file<'a>(&self, item: &'a Item) -> Option<&'a Version> {
        version(item, &self.device.file_id).or_else(|| {
            let state = self.state.as_ref()?;
            let fits = |v: &&Version| v.audio_tracks.len() == state.audio_tracks.len() && (v.duration as f64 - state.duration).abs() < SAME_LENGTH;
            item.versions.iter().find(fits)
        })
    }

    fn length(&self, item: &Item) -> f64 {
        let own = self.state.as_ref().map_or(0.0, |s| s.duration);
        if own > 0.0 { own } else { length_of(item, &self.device.file_id) }
    }
}

fn version<'a>(item: &'a Item, file: &str) -> Option<&'a Version> {
    item.versions.iter().find(|v| v.file_id == file)
}

fn length_of(item: &Item, file: &str) -> f64 {
    let own = version(item, file).map_or(0, |v| v.duration) as f64;
    [own, item.duration_seconds, item.runtime as f64 * 60.0].into_iter().find(|l| *l > 0.0).unwrap_or_default()
}

fn media_of(item: &Item, device: &Device, file: Option<&Version>, (position, measured_at): (f64, Instant)) -> Media {
    let (audio, subtitles) = (file.map(labels::audio).unwrap_or_default(), file.map(labels::subtitles).unwrap_or_default());
    // A device that never changed its track names none: it plays the one Silo picked.
    let picked = || file.and_then(|f| f.effective_audio_track_index.or_else(|| f.audio_tracks.iter().position(|a| a.is_default)).or((!f.audio_tracks.is_empty()).then_some(0)));
    let audio_current = labels::track_index(&device.audio_track_id, &device.file_id, "audio").or_else(picked).filter(|i| *i < audio.len());
    let subtitle_current = labels::track_index(&device.subtitle_track_id, &device.file_id, "subtitle").filter(|i| !device.subtitles_off && *i < subtitles.len());
    let backdrop = if item.series_backdrop_url.is_empty() { &item.backdrop_url } else { &item.series_backdrop_url };
    Media {
        seekable: true,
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
        ..Media::titled(&item.title)
    }
}
