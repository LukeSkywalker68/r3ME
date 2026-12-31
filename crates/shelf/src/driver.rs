//! The driver of any media server: its library on the remote's own wall, and what the TV plays from it as Now Playing. OK
//! or a touch on a title plays it on the TV.
//!
//! One task (`Brain`) owns what is on the screen. Requests run beside it and come back as `Done`.

use crate::browser::{Browser, Run, Want};
use crate::choice::Choice;
use crate::follow::{Follower, Heard, Players};
use crate::http::{Error, Result as Told};
use crate::need::Busy;
use crate::play::{News, Play, Started};
use crate::server::{alike, Command, Player, Playing, Server, Stream};
use crate::title::{Card, Contents, Open, Place, What};
use r3cui_sdk::api::*;
use r3cui_sdk::run::is_over;
use r3cui_sdk::spot::Spot;
use r3cui_sdk::DriverEntry;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{mpsc, watch};

/// How long a notice stays up.
const NOTICE: Duration = Duration::from_secs(7);
/// Seek presses closer together than this go out as one.
const SEEK_GATHER: Duration = Duration::from_millis(350);
/// How long what was asked for here is shown while the player gets there.
const HOLD: Duration = Duration::from_secs(5);
const STEP: i32 = 10;
const LEAP: i32 = 300;
/// The first list is read again when it is this old and comes back on screen.
const HOME_OLD: Duration = Duration::from_secs(300);
/// How long after a part of a list failed to load it is asked for again.
const PART_AGAIN: Duration = Duration::from_secs(3);
const RETRY: [u64; 5] = [2, 5, 10, 30, 60];
/// A login that ends while it is used is made anew, but not more often than this.
const SIGN_AGAIN: Duration = Duration::from_secs(60);
/// An app that nobody has used for so long is taken to be left, though its server lists it: a TV has its screensaver on by
/// then. And so much later it is used once more, rather than still.
const LEFT_AFTER: Duration = Duration::from_secs(300);
const USED_AGAIN: Duration = Duration::from_secs(10);
/// How long keys keep the players followed when the screen is another driver's.
const KEYS_FOLLOW: Duration = Duration::from_secs(60);
/// The user who went to this input has to do with something else by now, if the server took longer than this to answer.
const STILL_THERE: Duration = Duration::from_secs(60);
/// How long after the last one keys still go to the TV, where the app wants something of the user.
const PASSING: Duration = Duration::from_secs(90);
/// How long the players get to be known for a list to pick one from.
const PLAYERS_WITHIN: Duration = Duration::from_secs(4);

/// The fields every driver here has in its setup: the device to play on, and where the app was last used.
pub const PLAY_ON: &str = "tv";
pub const SEEN: &str = "seen";
pub const PLAY_ON_FIELD: Field = Field { key: PLAY_ON, label: "Play on", kind: FieldKind::Target(TargetKind::MediaPlayer), required: false, default: None };
pub const SEEN_FIELD: Field = Field { key: SEEN, label: "Last open on", kind: FieldKind::Credential, required: false, default: None };

type Handed = Arc<Mutex<Option<Arc<dyn Links>>>>;
type StartPairing = Box<dyn Fn() -> PairStart + Send + Sync>;
type TellBoxes = Box<dyn Fn(Arc<dyn Links>) + Send + Sync>;
type FindTargets = Box<dyn Fn(TargetKind) -> Targets<'static> + Send + Sync>;

pub struct Shelf {
    spec: &'static Spec,
    status: watch::Receiver<Status>,
    remote: mpsc::UnboundedSender<RemoteKey>,
    ui: UiPort,
    links: Handed,
    /// Tells the server of the boxes, once they are handed over.
    boxes: Option<TellBoxes>,
    renewed: Option<watch::Receiver<Paired>>,
    pairing: Option<StartPairing>,
    targets: Option<FindTargets>,
}

impl Shelf {
    /// One that cannot run yet, and why.
    pub fn idle(spec: &'static Spec, status: Status) -> Self {
        Self { spec, status: watch::channel(status).1, remote: mpsc::unbounded_channel().0, ui: port(Stage::default()).2, links: Arc::default(), boxes: None, renewed: None, pairing: None, targets: None }
    }

    /// `setup` has the fields `PLAY_ON`, `VIEWER` and `SEEN`, if the spec has them.
    pub fn start<S: Server>(server: S, setup: &DriverEntry) -> Self {
        let server = Arc::new(server);
        let last = Arc::new(watch::channel(setup.text(SEEN).and_then(|t| Spot::read(&t))).0);
        let (remote, keys) = mpsc::unbounded_channel();
        let (stage, intents, ui) = port(Stage::default());
        let (status_tx, status) = watch::channel(Status::new(Health::Connecting));
        let (done, results) = mpsc::unbounded_channel();
        let follower = Follower::start(server.clone());
        let links = Handed::default();
        let brain = Brain {
            play: Play { server: server.clone(), follower: follower.clone(), links: links.clone(), seen: Arc::default(), last: last.clone(), found: Arc::default() },
            play_on: setup.text(PLAY_ON),
            viewer: setup.text(VIEWER),
            known: Vec::new(),
            look: None,
            last: None,
            started: None,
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
            looks: None,
            session: String::new(),
            seek: None,
            pausing: None,
            notice: None,
            starting: None,
            asked: None,
            home_at: None,
            signed_at: Instant::now(),
            keys_until: None,
            picked_early: None,
            passing: None,
        };
        let play = brain.play.clone();
        tokio::spawn(brain.run(keys, intents, results));
        let (boxes, renewed) = (server.clone(), renewed(server.renewed(), last.subscribe()));
        let viewer = setup.text(VIEWER);
        let targets: FindTargets = Box::new(move |kind| {
            let (play, server, follower, viewer) = (play.clone(), play.server.clone(), follower.clone(), viewer.clone());
            Box::pin(async move {
                match kind {
                    TargetKind::MediaPlayer => {}
                    TargetKind::Viewer => return server.viewers().await.into_iter().map(|n| Target { id: n.clone(), name: n }).collect(),
                    _ => return server.targets(kind).await,
                }
                let _looking = follower.busy();
                let players = follower.until(PLAYERS_WITHIN, |_| true).await;
                // By name: a device's id lasts only as long as its app is open.
                let boxes = play.boxes();
                // Not those of everybody who uses the server.
                let ours = Choice { boxes: boxes.iter().map(LinkBox::spot).collect(), viewer, ..Default::default() };
                let mut players: Vec<&Player> = players.iter().flat_map(|p| p.iter()).filter(|p| ours.is_known(p)).collect();
                players.sort_by_key(|p| (!p.is_tv, p.name.to_lowercase()));
                let mut names: Vec<String> = boxes.iter().map(|b| b.name.clone()).collect();
                // One that is on a box goes by that, which is there also while the app is closed.
                names.extend(players.into_iter().filter(|p| p.place(&boxes, LinkBox::spot).is_none()).map(|p| p.name.clone()));
                let mut seen = std::collections::BTreeSet::new();
                names.into_iter().filter(|n| seen.insert(n.clone())).map(|n| Target { id: n.clone(), name: n }).collect()
            })
        });
        Self { spec: server.spec(), status, remote, ui, links, boxes: Some(Box::new(move |links| boxes.boxes(links))), renewed: Some(renewed), pairing: None, targets: Some(targets) }
    }

    /// It signs in with a code that is approved elsewhere.
    pub fn with_pairing(mut self, start: impl Fn() -> PairStart + Send + Sync + 'static) -> Self {
        self.pairing = Some(Box::new(start));
        self
    }
}

impl Driver for Shelf {
    fn spec(&self) -> &'static Spec {
        self.spec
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
        self.pairing.as_ref().map(|start| start())
    }

    fn links(&self, boxes: Arc<dyn Links>) {
        if let Some(tell) = &self.boxes {
            tell(boxes.clone());
        }
        *self.links.lock().unwrap() = Some(boxes);
    }

    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        self.renewed.clone()
    }

    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        match &self.targets {
            Some(find) => find(kind),
            None => Box::pin(async { Vec::new() }),
        }
    }
}

/// A length or a place in a title, whatever a server says it is.
fn seconds(of: f64) -> Duration {
    Duration::try_from_secs_f64(of).unwrap_or_default()
}

/// What a request beside the brain came back with.
enum Done {
    /// The `bool`: it is tried again.
    Connected(Told<Contents>, bool),
    Home(Told<Contents>),
    Opened(u64, Told<(Place, Contents)>),
    Part(Want<Place>, Told<Vec<Card>>),
    Letters(u64, Vec<Run>),
    /// Who uses the server.
    Viewers(Vec<String>),
    /// What starting a title has got to.
    Starting(u64, News),
    Started(u64, Result<Started, String>),
    /// The app was to be opened on the TV.
    AppOpened(u64, Result<(), String>),
    Told(Result<(), String>),
}

struct Seek {
    to: f64,
    /// When it goes out; `None` once it has.
    due: Option<Instant>,
    until: Instant,
}

/// Paused or going on, as asked for here.
struct Pausing {
    paused: bool,
    /// Where the title was then.
    position: f64,
    since: Instant,
}

struct Notice {
    text: String,
    until: Option<Instant>,
}

/// Something being started on the TV, by a number like `opening`. Another in its place ends the work on it.
struct Starting {
    id: u64,
    /// The title; `None` for the app alone.
    title: Option<String>,
    /// The user was asked to do something on the TV for it.
    asks: bool,
    work: tokio::task::AbortHandle,
}

impl Drop for Starting {
    fn drop(&mut self) {
        self.work.abort();
    }
}

struct Brain<S> {
    play: Play<S>,
    /// The device the setup names: a box, or a player of the server's.
    play_on: Option<String>,
    /// Whose playback the setup wants shown.
    viewer: Option<String>,
    /// The names of those who use the server.
    known: Vec<String>,
    /// The box looked at, by its id, and what it shows.
    look: Option<(String, Showing)>,
    /// The device last used from here.
    last: Option<String>,
    /// What was last started from here: the player and the title.
    started: Option<(String, String)>,
    done: mpsc::UnboundedSender<Done>,
    stage: watch::Sender<Stage>,
    status: watch::Sender<Status>,
    browser: Browser<Place>,
    shown: bool,
    connected: bool,
    /// The list being opened, by a number, so that an answer nobody waits for any more is dropped.
    opening: Option<u64>,
    /// The library is up although something plays.
    browsing: bool,
    /// It is looked at over the screen of a box, and is up there whatever plays.
    visited: bool,
    /// How many titles were started from there.
    left: u32,
    /// Whether the app is open on the box the user watches is to be found out.
    looks: Option<Instant>,
    /// The player and the title last on Now Playing.
    session: String,
    seek: Option<Seek>,
    pausing: Option<Pausing>,
    notice: Option<Notice>,
    starting: Option<Starting>,
    /// The title that a touch would put in the place of what plays, and until when a second one does.
    asked: Option<(String, Instant)>,
    home_at: Option<SystemTime>,
    signed_at: Instant,
    keys_until: Option<(Instant, Busy)>,
    /// When the user went to this input before the server had answered.
    picked_early: Option<Instant>,
    /// The box that keys go to, as its app wants something of the user, and until when.
    passing: Option<(String, Instant)>,
}

type Tell = Box<dyn Fn(News) + Send + Sync>;

fn ticket() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn status_of(e: &Error) -> Status {
    match e {
        Error::SignedOut => Status::with(Health::NotPaired, "Signed out"),
        Error::Missing(what) => Status::with(Health::NotSetUp, what),
        Error::Unreachable(_) => Status::new(Health::Down),
        e => Status::with(Health::Down, e.to_string()),
    }
}

impl<S: Server> Brain<S> {
    fn id(&self) -> &'static str {
        self.play.server.spec().id
    }

    /// Signs on and reads the first list, again and again until it works or cannot.
    fn sign_on(&mut self) {
        self.signed_at = Instant::now();
        let (server, done) = (self.play.server.clone(), self.done.clone());
        tokio::spawn(async move {
            let mut tries = 0;
            loop {
                let answer = match server.connect().await {
                    Ok(()) => server.home().await,
                    Err(e) => Err(e),
                };
                let again = answer.as_ref().is_err_and(|e| !matches!(e, Error::SignedOut | Error::Missing(_)));
                if done.send(Done::Connected(answer, again)).is_err() || !again {
                    return;
                }
                tokio::time::sleep(Duration::from_secs(RETRY[tries.min(RETRY.len() - 1)])).await;
                tries += 1;
            }
        });
    }

    async fn run(mut self, mut keys: mpsc::UnboundedReceiver<RemoteKey>, mut intents: mpsc::UnboundedReceiver<UiIntent>, mut results: mpsc::UnboundedReceiver<Done>) {
        let (mut players, mut heard) = (self.play.follower.players(), self.play.follower.heard());
        self.sign_on();
        loop {
            let wake = self.next_due();
            let closed = self.stage.clone();
            let mut look = self.look.as_mut().map(|(_, l)| {
                l.stage.borrow_and_update();
                l.stage.clone()
            });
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
                Ok(()) = players.changed() => {}
                Ok(()) = async { match &mut look { Some(l) => l.changed().await, None => std::future::pending().await } } => {}
                Ok(()) = heard.changed() => {
                    let heard = heard.borrow_and_update().clone();
                    self.heard(heard);
                }
                _ = tokio::time::sleep_until(wake.into()) => {}
                _ = closed.closed() => return,
            }
            let now = players.borrow_and_update().clone();
            self.show(&now);
        }
    }

    /// When something on screen changes by itself.
    fn next_due(&self) -> Instant {
        let far = Instant::now() + Duration::from_secs(3600);
        let seek = self.seek.as_ref().map(|s| s.due.unwrap_or(s.until));
        let pausing = self.pausing.as_ref().map(|p| p.since + HOLD);
        let notice = self.notice.as_ref().and_then(|n| n.until);
        let keys = self.keys_until.as_ref().map(|(t, _)| *t);
        let passing = self.passing.as_ref().map(|(_, t)| *t);
        [seek, pausing, notice, keys, passing].into_iter().flatten().min().unwrap_or(far)
    }

    /// The box the setup names, and the one looked at: that of the input on now while the app is in front there, or else
    /// the setup's own.
    fn boxes(&self, all: &[LinkBox]) -> (Option<LinkBox>, Option<LinkBox>) {
        let named = || self.play_on.as_ref().and_then(|name| all.iter().find(|b| b.name == *name));
        // A library looked at over a box's own screen is for that box.
        let set = all.iter().find(|b| b.here).or_else(named);
        let watched = all.iter().find(|b| b.watched);
        let in_front = watched.filter(|b| self.play.is_on(&b.id));
        let place = in_front.or(set).or(watched.filter(|_| self.play_on.is_none()));
        (set.cloned(), place.cloned())
    }

    /// The box the setup names, when the user sits in front of another one.
    fn elsewhere(&self) -> Option<String> {
        let all = self.play.boxes();
        let set = self.boxes(&all).0?;
        all.iter().any(|b| b.watched && b.id != set.id).then_some(set.name)
    }

    /// When the app was last used on the box the user watches, if it is open there so far as the server knows.
    fn used_there(&self, players: &[Player]) -> Option<Instant> {
        let (now, before) = (Instant::now(), self.stage.borrow().open);
        let on = self.play.boxes().into_iter().find(|b| b.watched)?;
        let there = Choice { place: Some(on.spot()), viewer: self.viewer_at(Some(&on)), said: None, open: false, ..self.choice() };
        let is_left = |p: &Player| p.playing.is_none() && p.used.is_some_and(|at| now.saturating_duration_since(at) >= LEFT_AFTER);
        let its_own = players.iter().filter(|p| p.is_tv && !p.by_another && !is_left(p) && there.is_there(p, players));
        // Where its server only says that it is there: since when, as far as was looked.
        let since = before.filter(|before| self.looks.is_some_and(|since| *before >= since)).unwrap_or(now);
        let used = its_own.map(|p| p.used.unwrap_or(since)).max()?;
        // What is a moment later is no news, but another way of counting.
        Some(before.filter(|before| used.saturating_duration_since(*before) < USED_AGAIN).unwrap_or(used))
    }

    /// Whose playback is wanted on this box: whoever is named for it, if the server knows them, goes before whom the
    /// server's own setup names.
    fn viewer_at(&self, on: Option<&LinkBox>) -> Option<String> {
        let named = on.and_then(|b| b.viewer.clone()).filter(|name| self.known.iter().any(|k| alike(k, name)));
        named.or_else(|| self.viewer.clone())
    }

    /// Which device the remote is for, with the input on now, and whose.
    fn choice(&self) -> Choice {
        let all = self.play.boxes();
        let (set, place) = self.boxes(&all);
        let in_front = place.as_ref().is_some_and(|b| self.play.is_on(&b.id));
        let viewer = self.viewer_at(place.as_ref());
        let shows = |b: &LinkBox| self.look.as_ref().filter(|(id, _)| *id == b.id).and_then(|(id, l)| self.play.said(id, l));
        Choice {
            named: self.play_on.clone().filter(|_| set.is_none()),
            only: place.as_ref().is_some_and(|b| self.play_on.as_ref() == Some(&b.name)),
            beside: place.as_ref().is_some_and(|b| b.here),
            to: set.or_else(|| all.iter().find(|b| b.watched).cloned().filter(|_| self.play_on.is_none())).map(|b| b.spot()),
            said: place.as_ref().filter(|_| in_front).and_then(shows),
            open: in_front && S::LISTS_IDLE,
            before: None,
            found: self.play.found.lock().unwrap().clone(),
            place: place.map(|b| b.spot()),
            boxes: all.iter().map(LinkBox::spot).collect(),
            last: self.last.clone(),
            viewer,
            started: self.started.clone(),
        }
    }

    /// Looks at the box while somebody looks here: what it says it plays tells whose playback that is.
    fn look_at_box(&mut self) {
        let wanted = (self.shown || self.keys_until.is_some()).then(|| self.boxes(&self.play.boxes()).1).flatten().map(|b| b.id);
        // One whose driver has ended is looked at anew.
        let holds = self.look.as_ref().is_some_and(|(id, l)| Some(id) == wanted.as_ref() && l.stage.has_changed().is_ok());
        if !holds {
            self.look = wanted.and_then(|id| self.play.look(&id).map(|l| (id, l)));
        }
    }

    /// What plays, and on what.
    fn playing(&self) -> Option<(Player, Playing)> {
        self.playing_among(&self.play.follower.now())
    }

    fn playing_among(&self, players: &Players) -> Option<(Player, Playing)> {
        let player = self.choice().playing(players.as_ref()?)?.clone();
        let playing = player.playing.clone()?;
        Some((player, playing))
    }

    /// The box a player is on.
    fn box_of(&self, player: &Player) -> Option<LinkBox> {
        self.play.box_of(player, &self.choice(), self.play.follower.now().as_deref().map_or(&[], Vec::as_slice))
    }

    /// The box whose keys move it.
    fn keys_of(&self, player: &Player) -> Option<LinkBox> {
        self.play.keys_of(player, &self.choice(), self.play.follower.now().as_deref().map_or(&[], Vec::as_slice))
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
                self.shown = yes;
                self.play.follower.shown(yes && self.connected);
                if yes && self.home_at.is_some_and(|t| is_over(t, HOME_OLD)) {
                    self.reload_home();
                }
            }
            UiIntent::Picked => self.picked(),
            UiIntent::PlayPause => self.play_pause(),
            UiIntent::Seek(by) => self.seek_by(by),
            UiIntent::Audio(i) => self.tell(Command::Audio(i)),
            UiIntent::Subtitle(i) => self.tell(Command::Subtitle(i)),
            UiIntent::Focus(at) => self.browser.focus(at),
            UiIntent::Select => self.touched(),
            UiIntent::NowPlaying => self.leave(),
            UiIntent::Back if self.playing().is_some() && !self.in_library() => self.browsing = true,
            UiIntent::Back => self.back(),
            UiIntent::Browse(yes) => (self.browsing, self.visited) = (false, yes),
            UiIntent::Look(yes) => {
                self.looks = yes.then(Instant::now);
                self.play.follower.looks(yes && self.connected);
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
            // The keys are this driver's and the screen is not: they act on what plays, so that has to be known.
            self.keys_until = Some((Instant::now() + KEYS_FOLLOW, self.play.follower.busy()));
        }
        if let Some((on, until)) = &mut self.passing {
            if !matches!(key, RemoteKey::Home | RemoteKey::Menu) && self.play.press(on, key) {
                *until = Instant::now() + PASSING;
                return;
            }
            return self.pass_no_more();
        }
        if let Some((player, _)) = self.playing().filter(|_| !self.in_library()) {
            // What cannot be told over the network is moved as with the TV's own remote.
            let arrows = matches!(key, RemoteKey::Left | RemoteKey::Right | RemoteKey::Up | RemoteKey::Down);
            if arrows && !player.obeys && self.keys_of(&player).is_some_and(|b| self.play.press(&b.id, key)) {
                return;
            }
            return match key {
                RemoteKey::Select | RemoteKey::PlayPause => self.play_pause(),
                RemoteKey::Left => self.seek_by(-STEP),
                RemoteKey::Right => self.seek_by(STEP),
                RemoteKey::ChannelDown => self.seek_by(-LEAP),
                RemoteKey::ChannelUp => self.seek_by(LEAP),
                RemoteKey::Previous => self.seek_to(0.0),
                RemoteKey::Next => self.next_episode(),
                RemoteKey::Stop => self.tell(Command::Stop),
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
            RemoteKey::Stop => self.tell(Command::Stop),
            RemoteKey::Previous | RemoteKey::Next | RemoteKey::Record => {}
            step => self.browser.step(step),
        }
    }

    fn done(&mut self, done: Done) {
        match done {
            Done::Connected(Ok(home), _) => {
                (self.connected, self.home_at) = (true, Some(SystemTime::now()));
                self.status.send_replace(Status::new(Health::Up));
                self.browser.enter(Place::Home, home);
                self.play.follower.shown(self.shown);
                self.play.follower.looks(self.looks.is_some());
                self.ask_who();
                if self.picked_early.take().is_some_and(|t| self.shown && t.elapsed() < STILL_THERE) {
                    self.picked();
                }
            }
            Done::Connected(Err(e), again) => {
                tracing::info!("{}: {e}{}", self.id(), if again { "; trying again" } else { "" });
                self.status.send_replace(status_of(&e));
            }
            Done::Home(Ok(home)) => {
                self.heard(Heard::Well);
                self.browser.renew_home(home);
            }
            Done::Home(Err(e)) => self.failed(&e),
            Done::Opened(ticket, _) if self.opening != Some(ticket) => {}
            Done::Opened(_, answer) => {
                (self.opening, self.notice) = (None, None);
                match answer {
                    Ok((place, contents)) => {
                        self.heard(Heard::Well);
                        self.enter(place, contents);
                    }
                    Err(e) => {
                        self.failed(&e);
                        self.say(e.to_string(), false);
                    }
                }
            }
            Done::Part(want, answer) => {
                match &answer {
                    Ok(_) => self.heard(Heard::Well),
                    Err(e) => self.failed(e),
                }
                self.browser.arrived(want.list, want.offset, answer.ok());
            }
            Done::Letters(list, runs) => self.browser.lettered(list, runs),
            Done::Viewers(all) => self.known = all,
            Done::Starting(ticket, _) | Done::Started(ticket, _) | Done::AppOpened(ticket, _) if self.starting.as_ref().is_none_or(|s| s.id != ticket) => {}
            Done::Starting(_, News::Say(what)) => self.say(what, true),
            Done::Starting(_, News::Asks { on, what }) => {
                self.starting.iter_mut().for_each(|s| s.asks = true);
                self.passing = Some((on, Instant::now() + PASSING));
                self.say(format!("{what}: the arrows and OK go there now. Home brings them back."), true);
            }
            Done::Started(_, Ok(Started::On(player))) => {
                (self.starting, self.notice) = (None, None);
                self.leave();
                let Player { id, name, playing, .. } = *player;
                self.started = playing.map(|now| (id, now.title.id));
                self.last = Some(name);
            }
            Done::Started(_, Ok(Started::Told(what))) => {
                self.starting = None;
                self.say(what, false);
            }
            Done::Started(_, Ok(Started::Left)) => {
                self.starting = None;
                self.pass_no_more();
            }
            Done::AppOpened(_, Ok(())) => {
                (self.starting, self.notice) = (None, None);
                if let Some(on) = self.elsewhere() {
                    self.say(format!("Titles play on {on}, as set under Play on"), false);
                }
            }
            Done::Started(_, Err(why)) | Done::AppOpened(_, Err(why)) => {
                (self.starting, self.notice) = (None, None);
                self.say(why, false);
            }
            Done::Told(Ok(())) => {}
            Done::Told(Err(why)) => {
                (self.seek, self.pausing) = (None, None);
                self.say(why, false);
            }
        }
    }

    /// Keys are the library's again.
    fn pass_no_more(&mut self) {
        if self.passing.take().is_some() {
            self.notice = None;
        }
    }

    fn heard(&mut self, heard: Heard) {
        match heard {
            Heard::Well if self.connected => drop(self.status.send_replace(Status::new(Health::Up))),
            Heard::Failed(e) => self.failed(&e),
            Heard::Nothing | Heard::Well | Heard::Unable => {}
        }
    }

    fn failed(&mut self, e: &Error) {
        tracing::warn!("{}: {e}", self.id());
        // A refusal is about one request; the server is there.
        if !matches!(e, Error::Refused { .. }) {
            self.status.send_replace(status_of(e));
        }
        if *e == Error::SignedOut && self.connected && self.signed_at.elapsed() > SIGN_AGAIN {
            self.connected = false;
            self.sign_on();
        }
    }

    // The library.

    fn enter(&mut self, place: Place, contents: Contents) {
        let long = contents.total > contents.cards.len() && contents.runs.is_empty();
        self.browser.enter(place.clone(), contents);
        let Some(list) = self.browser.library("", false).map(|l| l.list.id).filter(|_| long) else { return };
        let server = self.play.server.clone();
        self.beside(async move {
            let runs = server.letters(&place).await;
            Done::Letters(list, runs.map_err(|e| tracing::debug!("letters: {e}")).unwrap_or_default())
        });
    }

    fn ask_who(&self) {
        let server = self.play.server.clone();
        self.beside(async move { Done::Viewers(server.viewers().await) });
    }

    fn reload_home(&mut self) {
        // It may not have come through the first time.
        if self.known.is_empty() {
            self.ask_who();
        }
        self.home_at = Some(SystemTime::now());
        let server = self.play.server.clone();
        self.beside(async move { Done::Home(server.home().await) });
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
        self.pass_no_more();
        let ends = |p: &[Player]| {
            let choice = self.choice();
            choice.playing(p).is_some_and(|p| p.is_tv) || choice.target(p).is_some_and(|p| p.playing.is_some())
        };
        let replaces = || self.play.follower.now().is_some_and(|p| ends(&p));
        match self.browser.focused() {
            Open::Play(id) if !self.plays(&id) && replaces() && !self.asked.as_ref().is_some_and(|(asked, until)| *asked == id && *until > Instant::now()) => {
                self.say("Tap again to play this instead", false);
                self.asked = Some((id, Instant::now() + NOTICE));
            }
            _ => self.open_focused(),
        }
    }

    fn plays(&self, id: &str) -> bool {
        self.playing().is_some_and(|(_, playing)| playing.title.id == id)
    }

    fn open_focused(&mut self) {
        self.asked = None;
        match self.browser.focused() {
            Open::Nothing => {}
            Open::Place(place) => self.open(place),
            // On to it, rather than from the start.
            Open::Play(id) if self.plays(&id) => self.leave(),
            Open::Play(id) => {
                let name = self.browser.focused_title();
                self.start(id, name);
            }
        }
    }

    fn open(&mut self, place: Place) {
        let id = ticket();
        self.opening = Some(id);
        self.say("Opening…", true);
        let server = self.play.server.clone();
        self.beside(async move { Done::Opened(id, server.open(place).await) });
    }

    // Playing.

    fn start(&mut self, title: String, name: String) {
        // One more touch on a title that is on its way is only impatience, unless it waits for the user.
        if self.starting.as_ref().is_some_and(|s| !s.asks && s.title.as_ref() == Some(&title)) {
            return;
        }
        self.say(if name.is_empty() { "Starting…".into() } else { format!("Starting {name}…") }, true);
        self.begin(Some(title.clone()), |id, play, choice, tell| async move {
            let started = match play.server.title(&title).await {
                Ok(title) => play.start(&title, &choice, tell).await,
                Err(e) => Err(e.to_string()),
            };
            Done::Started(id, started)
        });
    }

    /// Starts something on the TV, in the place of what was being started.
    fn begin<F>(&mut self, title: Option<String>, work: impl FnOnce(u64, Play<S>, Choice, Tell) -> F)
    where
        F: std::future::Future<Output = Done> + Send + 'static,
    {
        let id = ticket();
        let done = self.done.clone();
        // Shows what starting it has got to.
        let tell: Tell = Box::new(move |news| drop(done.send(Done::Starting(id, news))));
        let work = self.beside(work(id, self.play.clone(), self.choice(), tell));
        self.starting = Some(Starting { id, title, asks: false, work });
    }

    /// The user has just gone to this input: the app is to be open on the TV too. A title they picked by now opens it as
    /// well.
    fn picked(&mut self) {
        if !self.connected {
            self.picked_early = Some(Instant::now());
        } else if self.starting.is_none() {
            self.begin(None, |id, play, choice, tell| async move { Done::AppOpened(id, play.open_app(&choice, |what| tell(News::Say(what))).await) });
        }
    }

    /// The episode after the one that plays.
    fn next_episode(&mut self) {
        let Some((_, Playing { title, .. })) = self.playing().filter(|(_, p)| p.title.what == What::Episode) else { return };
        self.begin(None, |id, play, choice, tell| async move {
            let started = match play.server.next(&title).await {
                Ok(Some(next)) => play.start(&next, &choice, tell).await,
                Ok(None) => Err("No next episode".into()),
                Err(e) => Err(e.to_string()),
            };
            Done::Started(id, started)
        });
    }

    /// Tells the player, by the server or, when that cannot, by the keys of the box it is on.
    fn tell(&mut self, command: Command) {
        let Some((player, _)) = self.playing() else { return };
        let (play, on) = (self.play.clone(), self.keys_of(&player));
        self.beside(async move {
            let told = play.tell(&player, on, command).await;
            play.follower.look();
            Done::Told(told)
        });
    }

    fn play_pause(&mut self) {
        let Some((_, playing)) = self.playing() else { return };
        let now = Instant::now();
        let (paused, position) = (self.is_paused(&playing), self.position(&playing, now));
        self.pausing = Some(Pausing { paused: !paused, position, since: now });
        self.tell(if paused { Command::Play } else { Command::Pause });
    }

    fn is_paused(&self, playing: &Playing) -> bool {
        self.pausing.as_ref().map_or(playing.paused, |p| p.paused)
    }

    /// Where the title is now, with what was asked for here included.
    fn position(&self, playing: &Playing, now: Instant) -> f64 {
        if let Some(seek) = &self.seek {
            return seek.to;
        }
        match &self.pausing {
            Some(p) if p.paused => p.position,
            Some(p) => p.position + now.saturating_duration_since(p.since).as_secs_f64(),
            None => playing.position_at(now),
        }
    }

    fn seek_by(&mut self, by: i32) {
        if let Some((_, playing)) = self.playing() {
            self.seek_to(self.position(&playing, Instant::now()) + f64::from(by));
        }
    }

    fn seek_to(&mut self, to: f64) {
        let Some((player, playing)) = self.playing() else { return };
        if !player.obeys {
            return;
        }
        let most = if playing.length > 0.0 { (playing.length - 1.0).max(0.0) } else { f64::MAX };
        let now = Instant::now();
        self.seek = Some(Seek { to: to.clamp(0.0, most), due: Some(now + SEEK_GATHER), until: now + SEEK_GATHER + HOLD });
    }

    // The screen.

    fn show(&mut self, players: &Players) {
        let now = Instant::now();
        self.notice.take_if(|n| n.until.is_some_and(|t| t <= now));
        if self.passing.as_ref().is_some_and(|(_, until)| *until <= now) {
            self.pass_no_more();
        }
        self.keys_until.take_if(|(t, _)| *t <= now);
        self.look_at_box();
        let playing = self.playing_among(players);
        self.follow_session(playing.as_ref());
        if let Some(s) = self.seek.as_mut().filter(|s| s.due.is_some_and(|t| t <= now)) {
            s.due = None;
            let to = s.to;
            self.tell(Command::Seek(to));
        }
        // Reached, or given up on: the player's own word counts again.
        let at = playing.as_ref().map(|(_, p)| p.position_at(now));
        self.seek.take_if(|s| s.until <= now || s.due.is_none() && at.is_some_and(|at| (at - s.to).abs() < 3.0));
        self.pausing.take_if(|p| p.since + HOLD <= now || playing.as_ref().is_none_or(|(_, playing)| playing.paused == p.paused));
        let media = playing.as_ref().map(|(player, playing)| self.media(player, playing, now));
        let library = ((media.is_none() || self.in_library()) && self.shown).then(|| self.browser.library(self.notice.as_ref().map_or("", |n| n.text.as_str()), self.browsing)).flatten();
        if library.is_some() {
            for want in self.browser.wants() {
                let server = self.play.server.clone();
                self.beside(async move {
                    let part = server.part(&want.place, want.offset).await;
                    if part.is_err() {
                        // It is asked for again as soon as this is known, so the server gets a pause first.
                        tokio::time::sleep(PART_AGAIN).await;
                    }
                    Done::Part(want, part)
                });
            }
        }
        let open = match players {
            Some(players) if self.looks.is_some() => self.used_there(players),
            _ => self.stage.borrow().open,
        };
        let next = Stage { media, library, open, left: self.left, ..Stage::default() };
        self.stage.send_if_modified(|s| {
            let changed = *s != next;
            *s = next;
            changed
        });
    }

    /// Playback began, ended or went on to another title.
    fn follow_session(&mut self, playing: Option<&(Player, Playing)>) {
        let session = playing.map_or(String::new(), |(player, playing)| format!("{} {}", player.id, playing.title.id));
        if session == self.session {
            return;
        }
        if session.is_empty() {
            // What was just watched shows as such where it is on the wall.
            self.browser.stale();
            self.browsing = false;
            if self.shown && self.connected {
                self.reload_home();
            }
        } else {
            self.pass_no_more();
            if self.session.is_empty() {
                self.browsing = false;
            }
        }
        (self.session, self.seek, self.pausing) = (session, None, None);
    }

    fn on(&self, player: &Player) -> Spot {
        let on = self.box_of(player).map_or_else(|| Spot::new("", &player.name), |b| b.spot());
        self.play.used_on(&on);
        on
    }

    fn media(&self, player: &Player, playing: &Playing, now: Instant) -> Media {
        let (name, under) = playing.title.playing();
        let running = self.seek.is_none() && self.pausing.is_none();
        // The clock itself while it runs on, so that the stage stays the same.
        let (position, measured_at) = if running { (playing.position, playing.at) } else { (self.position(playing, now), now) };
        let named = |streams: &[Stream]| if player.obeys { streams.iter().map(|s| s.track.clone()).collect() } else { Vec::new() };
        Media {
            subtitle: under,
            paused: self.is_paused(playing),
            position: seconds(position),
            measured_at,
            total: seconds(playing.length),
            seekable: player.obeys,
            format: playing.format.clone(),
            poster: playing.title.poster.clone(),
            backdrop: playing.title.backdrop.clone(),
            audio: named(&playing.audio),
            audio_current: playing.audio_current,
            subtitles: named(&playing.subtitles),
            subtitle_current: playing.subtitle_current,
            on: Some(self.on(player)),
            viewer: player.viewers.first().filter(|_| !self.choice().is_ours(player)).cloned().unwrap_or_default(),
            ..Media::titled(name)
        }
    }
}

/// What a driver has renewed by itself, for its setup to keep: the server's login data, and where its app was last used.
fn renewed(login: Option<watch::Receiver<Paired>>, mut last: watch::Receiver<Option<Spot>>) -> watch::Receiver<Paired> {
    let (all, kept) = watch::channel(login.as_ref().map(|l| l.borrow().clone()).unwrap_or_default());
    tokio::spawn(async move {
        let mut login = login;
        loop {
            tokio::select! {
                Ok(()) = async { match &mut login { Some(l) => l.changed().await, None => std::future::pending().await } } => {}
                Ok(()) = last.changed() => {}
                () = all.closed() => return,
                else => return,
            }
            let seen = last.borrow().as_ref().map(|s| (SEEN, s.write()));
            let data = login.as_ref().map(|l| l.borrow().clone()).unwrap_or_default();
            all.send_replace(data.into_iter().chain(seen).collect());
        }
    });
    kept
}
