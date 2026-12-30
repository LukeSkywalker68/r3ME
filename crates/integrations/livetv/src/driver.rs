//! Live TV as r3cui sees it: the channels beside the screen of the box that has a TV app in front, what that app plays, by
//! its place in the list and with what is on, and the way to another channel.

use crate::guide::{Guide, Programme, Time};
use crate::source::{Channels, Setup, Source};
use crate::way::{Order, Tv, Way};
use crate::xtream::WRONG;
use crate::{same_name, Channel};
use lookup::channels::{countries, search, Logo, Search};
use r3cui_sdk::api::*;
use r3cui_sdk::spot::Spot;
use r3cui_sdk::DriverEntry;
use shelf::http::Error;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, watch};

pub mod field {
    pub const ADDRESS: &str = "address";
    pub const USER: &str = "user";
    pub const PASSWORD: &str = "password";
    pub const GUIDE: &str = "guide";
    pub const GROUP: &str = "group";
    pub const COUNTRY: &str = "country";
    pub const OWN_LOGOS: &str = "own_logos";
}

/// The TV apps, as the boxes call them: iMPlayer on Android TV and on the Apple TV, TiviMate, IPTVX.
const APPS: &[&str] = &["com.myiptvonline.implayer", "com.hzapps.implayer-apple", "ar.tvplayer.tv", "com.mgapps.iptvx"];

pub static SPEC: Spec = Spec {
    id: "livetv",
    name: "Live TV",
    trademark: Trademark::None,
    // A TV set with its aerial, drawn for r3ME.
    icon: "M8.3 2.6 12 6.3l3.7-3.7 1.1 1.1L13.7 7H20a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H4a2 2 0 0 1-2-2V9a2 2 0 0 1 2-2h6.3L7.2 3.700zM4 9v10h16V9z",
    fields: &[
        Field { key: field::ADDRESS, label: "Address", kind: FieldKind::Url, required: true, default: None },
        Field { key: field::USER, label: "Username", kind: FieldKind::Text, required: false, default: None },
        Field { key: field::PASSWORD, label: "Password", kind: FieldKind::Secret, required: false, default: None },
        Field { key: field::GROUP, label: "Group", kind: FieldKind::Target(TargetKind::Group), required: false, default: None },
        Field { key: field::GUIDE, label: "Guide address", kind: FieldKind::Url, required: false, default: None },
        Field { key: field::COUNTRY, label: "Logos from", kind: FieldKind::Target(TargetKind::Country), required: false, default: None },
        Field { key: field::OWN_LOGOS, label: "The list's own logos first", kind: FieldKind::Toggle, required: false, default: None },
    ],
    address: Some(field::ADDRESS),
    provides: Provides { ui: true, library: true, channels: true, ..Provides::NOTHING },
    pairing: None,
    many: false,
    taught: None,
    apps: APPS,
};

/// What the app lists to carry this integration.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| Arc::new(LiveTv::start(e)) };

/// A list that did not come is asked for again, first after this long and then ever less often.
const RETRY: Duration = Duration::from_secs(5);
const RETRY_AT_MOST: Duration = Duration::from_secs(300);
/// A login that is not taken now will not be in a moment either, and a server may count the attempts.
const RETRY_LOGIN: Duration = Duration::from_secs(1800);
const LOOKED_FOR: Duration = Duration::from_secs(60);
/// Channels come and go: a list this old is read again once somebody looks.
const LIST_OLD: Duration = Duration::from_secs(6 * 3600);
/// A guide that knew nothing of a channel is not asked again before this.
const GUIDE_OLD: Duration = Duration::from_secs(15 * 60);
/// So many channels around the highlighted one have what is on ready, and so many are asked for at a time.
const NEAR: usize = 9;
const AT_ONCE: usize = 3;
const NOTICE: Duration = Duration::from_secs(6);
/// The apps that go up and down a channel at once by the keys for that. Others want an OK after them, or do not know them.
const BY_KEYS: &[&str] = &["com.myiptvonline.implayer"];
/// Where Left and Right go in the list.
const LEAP: usize = 6;

pub struct LiveTv {
    status: watch::Receiver<Status>,
    remote: mpsc::UnboundedSender<RemoteKey>,
    ui: UiPort,
    groups: watch::Receiver<Vec<String>>,
    links: Arc<Mutex<Option<Arc<dyn Links>>>>,
    /// Told when the boxes are handed over.
    linked: watch::Sender<u64>,
}

fn setup_of(entry: &DriverEntry) -> Option<Setup> {
    let text = |key| entry.text(key).filter(|t| !t.trim().is_empty());
    let login = text(field::USER).zip(text(field::PASSWORD));
    Some(Setup { address: text(field::ADDRESS)?, login, guide: text(field::GUIDE), group: text(field::GROUP) })
}

impl LiveTv {
    pub fn start(entry: &DriverEntry) -> Self {
        let setup = setup_of(entry);
        let first = if setup.is_some() { Status::new(Health::Connecting) } else { Status::with(Health::NotSetUp, "Address missing") };
        let (status_tx, status) = watch::channel(first);
        let (stage, intents, ui) = port(Stage::default());
        let (remote, keys) = mpsc::unbounded_channel();
        let (groups_tx, groups) = watch::channel(Vec::new());
        let links = Arc::<Mutex<Option<Arc<dyn Links>>>>::default();
        let (linked, news) = watch::channel(0);
        if let Some(setup) = setup {
            let (done, answers) = mpsc::unbounded_channel();
            let brain = Brain { source: Source::new(setup), links: links.clone(), done, stage, status: status_tx, groups: groups_tx, country: entry.text(field::COUNTRY).filter(|c| !c.is_empty()), own_logos: entry.flag(field::OWN_LOGOS), logos: Vec::new(), search: None, list: None, list_id: 0, revision: 0, read_at: None, tries: 0, guide: Guide::default(), asked: HashMap::new(), asking: 0, guide_at: None, shown: false, browse: false, looks: false, look: None, on: None, used: None, focus: 0, moved: false, way: Way::default(), notice: None };
            tokio::spawn(brain.run(keys, intents, answers, news));
        }
        Self { status, remote, ui, groups, links, linked }
    }
}

impl Driver for LiveTv {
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

    fn links(&self, boxes: Arc<dyn Links>) {
        *self.links.lock().unwrap() = Some(boxes);
        self.linked.send_modify(|n| *n += 1);
    }

    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        let mut groups = self.groups.clone();
        Box::pin(async move {
            match kind {
                TargetKind::Group => {}
                TargetKind::Country => return countries().map(|name| Target { id: name.into(), name: name.into() }).collect(),
                _ => return Vec::new(),
            }
            // The list may just be on its way.
            let _ = tokio::time::timeout(Duration::from_secs(20), groups.wait_for(|g| !g.is_empty())).await;
            let all = groups.borrow().clone();
            all.into_iter().filter(|g| !g.is_empty()).map(|g| Target { id: g.clone(), name: g }).collect()
        })
    }
}

enum Done {
    List(Result<Channels, Error>),
    Again,
    Guide(Result<Guide, Error>),
    Programmes(String, Result<Vec<Programme>, Error>),
    /// The logos found for the channels of the list with this id.
    Logos(u64, Vec<Option<Logo>>),
    /// How the order with this number went.
    Told(u64, Result<(), String>),
}

/// What a TV app plays.
#[derive(Debug, Clone, PartialEq)]
struct On {
    spot: Spot,
    /// Its place in the list; `None` for a channel of another group.
    at: Option<usize>,
    /// The app goes up and down a channel by the keys for that.
    by_keys: bool,
    paused: bool,
    /// The app's own picture of it.
    poster: String,
}

struct Brain {
    source: Source,
    links: Arc<Mutex<Option<Arc<dyn Links>>>>,
    done: mpsc::UnboundedSender<Done>,
    stage: watch::Sender<Stage>,
    status: watch::Sender<Status>,
    groups: watch::Sender<Vec<String>>,
    /// Where the logos are from, for channels that do not say so.
    country: Option<String>,
    own_logos: bool,
    /// For each channel, the one found for it; none until they are looked up.
    logos: Vec<Option<Logo>>,
    search: Option<Search>,
    list: Option<Arc<Channels>>,
    list_id: u64,
    revision: u64,
    read_at: Option<Instant>,
    tries: u32,
    guide: Guide,
    /// The channels asked about one by one, and when.
    asked: HashMap<String, Instant>,
    asking: usize,
    guide_at: Option<Instant>,
    shown: bool,
    browse: bool,
    looks: bool,
    look: Option<(String, Showing)>,
    on: Option<On>,
    /// When one of these channels was last seen to come on: an app that is not named is known by that.
    used: Option<Instant>,
    focus: usize,
    /// The user has moved it since they came: it stays there, whatever the TV does.
    moved: bool,
    way: Way,
    notice: Option<(String, Instant)>,
}

fn now() -> Time {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as Time)
}

fn ticket() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

fn status_of(e: &Error) -> Status {
    match e {
        Error::Unreachable(_) => e.why_unreachable().map_or_else(|| Status::new(Health::Down), |why| Status::with(Health::Down, why)),
        Error::SignedOut => Status::with(Health::NotSetUp, WRONG),
        Error::Missing(why) => Status::with(Health::NotSetUp, why),
        Error::Strange(_) => Status::with(Health::Down, "There are no channels at this address"),
        Error::Refused { status: 403, .. } => Status::with(Health::Down, "The server does not let the remote in (403)"),
        Error::Refused { status: 429, .. } => Status::with(Health::Down, "Too many attempts. It is tried again in a while"),
        e => Status::with(Health::Down, e.to_string()),
    }
}

/// When to ask again after this, the `tries`th time in a row.
fn again_in(e: &Error, tries: u32) -> Duration {
    match e {
        Error::SignedOut | Error::Missing(_) => RETRY_LOGIN,
        _ => (RETRY * 2u32.pow(tries.min(6))).min(RETRY_AT_MOST),
    }
}

/// The channel a TV app names: by itself, or beside what is on, as each does it.
fn place(channels: &[Channel], media: &Media) -> Option<usize> {
    let called = |name: &str| channels.iter().position(|c| same_name(&c.name, name));
    called(&media.title).or_else(|| called(&media.subtitle))
}

fn share(p: &Programme, now: Time) -> f32 {
    ((now - p.from) as f32 / (p.to - p.from) as f32).clamp(0.0, 1.0)
}

impl Brain {
    async fn run(mut self, mut keys: mpsc::UnboundedReceiver<RemoteKey>, mut intents: mpsc::UnboundedReceiver<UiIntent>, mut answers: mpsc::UnboundedReceiver<Done>, mut linked: watch::Receiver<u64>) {
        self.read();
        loop {
            self.look_at_box();
            self.go_on();
            // That may have been the last there was to do.
            self.look_at_box();
            self.ask();
            self.show();
            let due = self.due();
            let news = async {
                match self.look.as_mut() {
                    // One whose driver has ended is looked at anew.
                    Some((_, showing)) => drop(showing.stage.changed().await),
                    None => std::future::pending().await,
                }
            };
            tokio::select! {
                key = keys.recv() => match key { Some(key) => self.key(key), None => return },
                intent = intents.recv() => match intent { Some(intent) => self.intent(intent), None => return },
                Some(done) = answers.recv() => self.done(done),
                _ = linked.changed() => {}
                () = news => self.hear(),
                () = tokio::time::sleep_until(due.into()) => self.time_passes(),
            }
        }
    }

    fn boxes(&self) -> Option<Arc<dyn Links>> {
        self.links.lock().unwrap().clone()
    }

    fn watched(&self) -> Option<LinkBox> {
        self.boxes()?.boxes().into_iter().find(|b| b.watched)
    }

    fn channels(&self) -> &[Channel] {
        self.list.as_ref().map(|l| l.channels.as_slice()).unwrap_or_default()
    }

    fn after(&self, wait: Duration, then: Done) {
        let done = self.done.clone();
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            let _ = done.send(then);
        });
    }

    // The list and the guide.

    fn read(&mut self) {
        self.read_at = Some(Instant::now());
        let (source, done) = (self.source.clone(), self.done.clone());
        tokio::spawn(async move { drop(done.send(Done::List(source.channels().await))) });
    }

    fn listed(&mut self, list: Result<Channels, Error>) {
        let list = match list {
            Ok(list) => list,
            Err(e) => {
                tracing::warn!("livetv: {e}");
                // The one from before still does.
                if self.list.is_none() {
                    let status = if e.is_nobody() { Status::with(Health::Down, self.source.nobody()) } else { status_of(&e) };
                    self.status.send_replace(status);
                }
                self.after(again_in(&e, self.tries), Done::Again);
                self.tries += 1;
                return;
            }
        };
        self.tries = 0;
        self.status.send_replace(match (list.channels.is_empty(), list.without_login) {
            (true, _) => Status::with(Health::Up, "No channels in this group"),
            (_, true) => Status::with(Health::Up, "Connected, though not with this login"),
            _ => Status::new(Health::Up),
        });
        self.groups.send_replace(list.groups.clone());
        if self.list.as_deref() == Some(&list) {
            return;
        }
        tracing::info!("livetv: {} channels in {:?}, {} groups", list.channels.len(), list.group, list.groups.len());
        let before = self.list.replace(Arc::new(list));
        let name_before = |i: usize| before.as_ref()?.channels.get(i).map(|c| c.name.as_str());
        let now = self.list.clone().unwrap_or_default();
        self.way.listed(|i| now.channels.iter().position(|c| Some(c.name.as_str()) == name_before(i)));
        (self.list_id, self.guide, self.guide_at) = (ticket(), Guide::default(), None);
        self.asked.clear();
        self.find_logos();
        self.hear();
        self.focus = self.on.as_ref().and_then(|on| on.at).unwrap_or(self.focus).min(self.channels().len().saturating_sub(1));
    }

    fn find_logos(&mut self) {
        let (id, done) = (self.list_id, self.done.clone());
        let names = self.channels().iter().map(|c| c.name.clone()).collect();
        self.logos.clear();
        self.search = Some(search(names, self.country.clone(), move |logos| drop(done.send(Done::Logos(id, logos)))));
    }

    /// Finds out what is on, while somebody looks: all at once from a file, or else for the channels near the highlight.
    fn ask(&mut self) {
        let Some(list) = self.list.clone().filter(|_| self.shown) else { return };
        let is_old = |at: Option<&Instant>| at.is_none_or(|at| at.elapsed() > GUIDE_OLD);
        let now = now();
        if !list.one_by_one {
            if self.asking == 0 && !self.guide.knows(now) && is_old(self.guide_at.as_ref()) {
                (self.guide_at, self.asking) = (Some(Instant::now()), 1);
                let (source, done) = (self.source.clone(), self.done.clone());
                tokio::spawn(async move { drop(done.send(Done::Guide(source.guide(&list, now).await.unwrap_or_else(|| Ok(Guide::default()))))) });
            }
            return;
        }
        let mut near: Vec<usize> = (self.focus.saturating_sub(NEAR)..(self.focus + NEAR).min(list.channels.len())).filter(|_| self.browse).collect();
        near.sort_by_key(|i| i.abs_diff(self.focus));
        let playing = self.on.as_ref().and_then(|on| on.at).filter(|at| *at < list.channels.len());
        for i in playing.into_iter().chain(near) {
            let id = &list.channels[i].guide;
            if self.asking >= AT_ONCE {
                return;
            }
            if id.is_empty() || self.guide.at(id, now).0.is_some() || !is_old(self.asked.get(id)) {
                continue;
            }
            self.asked.insert(id.clone(), Instant::now());
            self.asking += 1;
            let (source, done, id) = (self.source.clone(), self.done.clone(), id.clone());
            tokio::spawn(async move {
                let programmes = source.programmes(&id).await;
                let _ = done.send(Done::Programmes(id, programmes));
            });
        }
    }

    // The TV.

    /// Looks at the box while somebody looks here, or wants to know what is open there.
    fn look_at_box(&mut self) {
        let wanted = (self.shown || self.looks || self.way.is_busy()).then(|| self.watched()).flatten();
        let holds = self.look.as_ref().is_some_and(|(id, l)| wanted.as_ref().is_some_and(|w| w.id == *id) && l.stage.has_changed().is_ok());
        if !holds {
            if self.look.as_ref().is_some_and(|(id, _)| wanted.as_ref().is_none_or(|w| w.id != *id)) {
                self.way.leave();
            }
            self.look = wanted.and_then(|w| Some((w.id.clone(), self.boxes()?.look(&w.id)?)));
            self.hear();
        }
    }

    /// Takes in what the box says it plays.
    fn hear(&mut self) {
        let Some((id, showing)) = self.look.as_mut() else {
            self.on = None;
            return;
        };
        let (id, stage) = (id.clone(), showing.stage.borrow_and_update().clone());
        let named = stage.app.as_ref().map(|a| a.id.as_str()).filter(|id| !id.is_empty()).or(stage.front.as_deref());
        // A box that does not name the app is believed when what it plays is called as one of these is.
        let ours = named.map(|app| SPEC.speaks_for(app));
        let by_keys = named.is_some_and(|app| BY_KEYS.contains(&app));
        let spot = self.boxes().and_then(|b| b.boxes().into_iter().find(|b| b.id == id)).map(|b| b.spot());
        let was = self.on.as_ref().and_then(|on| on.at);
        let meant = self.way.target(self.tv());
        let on = stage.media.as_ref().zip(spot).and_then(|(media, spot)| {
            // Of several with the same name it is the one it was to go to, or was on.
            let channels = self.channels();
            let is_called_so = |at: usize, i: &usize| channels.get(*i).is_some_and(|c| same_name(&c.name, &channels[at].name));
            let at = place(channels, media).map(|at| [meant, was].into_iter().flatten().find(|i| is_called_so(at, i)).unwrap_or(at));
            (ours.unwrap_or(at.is_some())).then(|| On { spot, at, by_keys, paused: media.paused, poster: media.poster.clone() })
        });
        self.on = on;
        if ours == Some(false) {
            self.way.leave();
        }
        let at = self.on.as_ref().and_then(|on| on.at);
        match at.filter(|_| at != was) {
            Some(at) => {
                self.used = Some(Instant::now());
                self.arrived(at);
            }
            None if self.on.is_none() && ours == Some(false) => self.used = None,
            None => {}
        }
    }

    fn tv(&self) -> Tv {
        let on = self.on.as_ref();
        Tv { digits: self.watched().is_some_and(|b| b.digits), by_keys: on.is_some_and(|on| on.by_keys), at: on.and_then(|on| on.at) }
    }

    /// The TV is on another channel than before.
    fn arrived(&mut self, at: usize) {
        let order = self.way.heard(self.tv(), Instant::now());
        order.into_iter().for_each(|order| self.order(order));
        // The highlight goes along, unless the user is on their way through the list.
        if !self.moved {
            self.focus = self.way.target(self.tv()).unwrap_or(at);
        }
    }

    /// Does what there is to do on the way to a channel.
    fn go_on(&mut self) {
        while let Some(order) = self.way.next(self.tv(), Instant::now()) {
            self.order(order);
        }
    }

    fn order(&mut self, order: Order) {
        match order {
            Order::Say(what) => self.say(what),
            Order::PutAway => self.pass_on(RemoteKey::Select),
            Order::Tune { id, to, steps } => {
                let answer = self.watched().and_then(|b| self.boxes()?.tune(&b.id, Tune { number: to as u32 + 1, steps }));
                let done = self.done.clone();
                tokio::spawn(async move {
                    let went = match answer {
                        Some(answer) => answer.await,
                        None => Err("Open the TV app first".into()),
                    };
                    let _ = done.send(Done::Told(id, went));
                });
            }
        }
    }

    fn pick(&mut self, to: usize) {
        if to < self.channels().len() {
            self.moved = false;
            self.way.pick(to, Instant::now());
        }
    }

    fn say(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now() + NOTICE));
    }

    // What came in.

    fn key(&mut self, key: RemoteKey) {
        let last = self.channels().len().saturating_sub(1);
        self.moved |= matches!(key, RemoteKey::Up | RemoteKey::Down | RemoteKey::Left | RemoteKey::Right);
        match key {
            RemoteKey::Up => self.focus = self.focus.saturating_sub(1),
            RemoteKey::Down => self.focus = (self.focus + 1).min(last),
            RemoteKey::Left => self.focus = self.focus.saturating_sub(LEAP),
            RemoteKey::Right => self.focus = (self.focus + LEAP).min(last),
            RemoteKey::Select => self.pick(self.focus),
            RemoteKey::ChannelUp | RemoteKey::ChannelDown => {
                // From where it is on the way to, so that several presses add up.
                let from = self.way.target(self.tv());
                let next = from.and_then(|at| if key == RemoteKey::ChannelUp { Some(at + 1).filter(|n| *n <= last) } else { at.checked_sub(1) });
                match next {
                    Some(next) => {
                        (self.focus, self.moved) = (next, false);
                        if self.way.zap(next, self.tv(), Instant::now()) {
                            self.pass_on(key);
                        }
                    }
                    // A channel of another group: the app knows its way there.
                    None if from.is_none() => self.pass_on(key),
                    None => {}
                }
            }
            key => self.pass_on(key),
        }
    }

    fn pass_on(&self, key: RemoteKey) {
        if let Some((boxes, on)) = self.boxes().zip(self.watched()) {
            boxes.press(&on.id, key);
        }
    }

    fn intent(&mut self, intent: UiIntent) {
        match intent {
            UiIntent::Shown(yes) => {
                if yes && !self.shown {
                    self.source.reconnect();
                    // Somebody looks for the channels that did not come: what was wrong may be put right by now.
                    let old = if self.list.is_some() { LIST_OLD } else { LOOKED_FOR };
                    if self.read_at.is_some_and(|at| at.elapsed() > old) {
                        self.read();
                    }
                }
                self.shown = yes;
            }
            UiIntent::Browse(yes) => {
                if yes && !self.browse {
                    (self.focus, self.moved) = (self.on.as_ref().and_then(|on| on.at).unwrap_or(self.focus), false);
                }
                self.browse = yes;
            }
            UiIntent::Look(yes) => self.looks = yes,
            UiIntent::Focus(at) => (self.focus, self.moved) = (at.min(self.channels().len().saturating_sub(1)), true),
            UiIntent::Select => self.pick(self.focus),
            UiIntent::PlayPause => self.pass_on(RemoteKey::PlayPause),
            UiIntent::Seek(_) | UiIntent::Audio(_) | UiIntent::Subtitle(_) | UiIntent::Back | UiIntent::NowPlaying | UiIntent::Picked => {}
        }
    }

    fn done(&mut self, done: Done) {
        match done {
            Done::List(list) => self.listed(list),
            Done::Again => self.read(),
            Done::Logos(id, logos) if id == self.list_id => self.logos = logos,
            Done::Logos(..) => {}
            Done::Guide(guide) => {
                self.asking = 0;
                match guide {
                    Ok(guide) => self.guide = guide,
                    Err(e) => tracing::warn!("livetv guide: {e}"),
                }
            }
            Done::Programmes(id, programmes) => {
                self.asking = self.asking.saturating_sub(1);
                match programmes {
                    Ok(programmes) => self.guide.put(&id, programmes),
                    Err(e) => tracing::debug!("livetv guide of {id}: {e}"),
                }
            }
            Done::Told(id, went) => {
                let matters = self.way.told(id, went.is_ok(), Instant::now());
                went.err().filter(|_| matters).into_iter().for_each(|why| self.say(why));
            }
        }
    }

    /// When there is something to do by itself: a programme ends, a notice goes, the TV did not get there.
    fn due(&self) -> Instant {
        let at = Instant::now();
        let guide = self.shown.then(|| self.guide.next_change(self.channels().iter().map(|c| c.guide.as_str()), now())).flatten();
        let guide = guide.map(|t| at + Duration::from_secs((t - now()).clamp(1, 60) as u64));
        // The bars go on.
        let bars = self.shown.then(|| at + Duration::from_secs(60));
        let others = [guide, bars, self.notice.as_ref().map(|n| n.1), self.way.due(self.tv())];
        others.into_iter().flatten().min().unwrap_or(at + Duration::from_secs(3600))
    }

    fn time_passes(&mut self) {
        self.notice.take_if(|n| n.1 <= Instant::now());
    }

    // What there is to see.

    /// The logo of a channel, and another for when that is not to be had. What is only called after the channel comes after the
    /// list's own, as does everything where the user wants that.
    fn logo(&self, i: usize, c: &Channel) -> (String, String) {
        let found = self.logos.get(i).and_then(Option::as_ref);
        let address = found.map(|l| l.address.clone()).unwrap_or_default();
        let is_first = c.logo.is_empty() || found.is_some_and(|l| l.is_own) && !self.own_logos;
        if is_first { (address, c.logo.clone()) } else { (c.logo.clone(), address) }
    }

    fn item(&self, i: usize, c: &Channel, now: Time) -> LibraryItem {
        let (on, next) = self.guide.at(&c.guide, now);
        let (poster, poster_else) = self.logo(i, c);
        LibraryItem {
            title: c.name.clone(),
            rating: (i + 1).to_string(),
            meta: on.map(|p| p.title.clone()).unwrap_or_default(),
            detail: next.map(|p| p.title.clone()).unwrap_or_default(),
            progress: on.map_or(0.0, |p| share(p, now)),
            poster,
            poster_else,
            on: self.way.target(self.tv()) == Some(i),
            ..Default::default()
        }
    }

    fn media(&self, now: Time) -> Option<Media> {
        let on = self.on.as_ref()?;
        let at = on.at?;
        let c = self.channels().get(at)?;
        let (programme, _) = self.guide.at(&c.guide, now);
        let number = format!("{} · {}", at + 1, c.name);
        let (logo, poster_else) = self.logo(at, c);
        let poster_is_logo = !logo.is_empty();
        let poster = if poster_is_logo { logo } else { on.poster.clone() };
        let media = match programme {
            Some(p) => Media { subtitle: number, position: Duration::from_secs((now - p.from).max(0) as u64), total: Duration::from_secs((p.to - p.from).max(0) as u64), ..Media::titled(&p.title) },
            None => Media { subtitle: format!("Channel {}", at + 1), ..Media::titled(&c.name) },
        };
        Some(Media { paused: on.paused, poster, poster_else, poster_is_logo, on: Some(on.spot.clone()), ..media })
    }

    fn show(&mut self) {
        let now = now();
        let was = self.stage.borrow().clone();
        let library = self.list.clone().filter(|_| self.browse && self.shown).map(|list| {
            let items: Vec<LibraryItem> = list.channels.iter().enumerate().map(|(i, c)| self.item(i, c, now)).collect();
            let known = was.library.as_ref().map(|l| l.list.clone()).filter(|l| l.id == self.list_id && l.items == items);
            let shown = known.unwrap_or_else(|| {
                self.revision += 1;
                Arc::new(LibraryList { id: self.list_id, revision: self.revision, heading: list.group.to_uppercase(), count: list.channels.len().to_string(), look: Look::Channels, items })
            });
            Library { list: shown, focus: self.focus, notice: self.notice.as_ref().map(|n| n.0.clone()).unwrap_or_default(), back: false }
        });
        let mut media = self.media(now);
        // The same programme runs on: its clock is not set anew with every look.
        if let Some((media, before)) = media.as_mut().zip(was.media.as_ref()) {
            let same = (&media.title, &media.subtitle, media.total, media.paused) == (&before.title, &before.subtitle, before.total, before.paused);
            if same && media.position.abs_diff(before.position_at(Instant::now())) < Duration::from_secs(3) {
                (media.position, media.measured_at) = (before.position, before.measured_at);
            }
        }
        let open = self.used.filter(|_| self.looks);
        let next = Stage { media, library, open, ..Stage::default() };
        if next != was {
            self.stage.send_replace(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{server, FakeBox};
    use crate::way::{ELSEWHERE, GATHER, NUMBER_ENDS, NUMBER_TAKES, SETTLES};
    use r3cui_sdk::testing::{entry, until};

    const IMPLAYER: &str = "com.myiptvonline.implayer";

    /// XMLTV's way to write a time.
    fn stamp(at: Time) -> String {
        let (days, second) = (at.div_euclid(86_400), at.rem_euclid(86_400));
        // Searched for rather than reckoned: the reading of it is what is tested elsewhere.
        let day = (2020..2100).flat_map(|y| (1..=12).flat_map(move |m| (1..=31).map(move |d| format!("{y}{m:02}{d:02}")))).find(|d| crate::guide::time(d) == Some(days * 86_400)).unwrap();
        format!("{day}{:02}{:02}{:02} +0000", second / 3600, second / 60 % 60, second % 60)
    }

    struct Set {
        tv: LiveTv,
        the_box: Arc<FakeBox>,
        stage: watch::Receiver<Stage>,
    }

    async fn set() -> Set {
        let list: String = ["One", "Two", "Three", "Four", "Five"].iter().map(|n| format!("#EXTINF:-1 tvg-id=\"{n}\" tvg-logo=\"http://x/{n}.png\" group-title=\"Films\",US: {n}\nhttp://x/{n}\n")).collect();
        let at = now();
        let show = |channel: &str, from: Time, to: Time, title: &str| format!("<programme start=\"{}\" stop=\"{}\" channel=\"{channel}\"><title>{title}</title></programme>", stamp(from), stamp(to));
        let guide = format!("<tv>{}{}</tv>", show("Two", at - 600, at + 1200, "Rain Man"), show("Two", at + 1200, at + 4000, "Hitchcock"));
        let (address, _) = server(vec![("/output/m3u", format!("#EXTM3U\n{list}").into_bytes()), ("/output/epg", guide.into_bytes())]).await;
        let entry = entry(&SPEC, &[(field::ADDRESS, &address)]);
        let (tv, the_box) = (LiveTv::start(&entry), FakeBox::new());
        tv.links(the_box.clone());
        until(&mut tv.status(), |s| s.health == Health::Up).await;
        let stage = tv.ui().unwrap().view;
        Set { tv, the_box, stage }
    }

    impl Set {
        fn tell(&self, intent: UiIntent) {
            self.tv.ui().unwrap().send(intent);
        }

        fn key(&self, key: RemoteKey) {
            self.tv.remote().unwrap().send(key).unwrap();
        }

        async fn library(&mut self, ok: impl Fn(&Library) -> bool) -> Library {
            until(&mut self.stage, |s| s.library.as_ref().is_some_and(&ok)).await.library.unwrap()
        }

        async fn tuned(&self) -> Vec<(u32, Option<i32>)> {
            for _ in 0..200 {
                let tuned = self.the_box.tuned();
                if !tuned.is_empty() {
                    return tuned;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            Vec::new()
        }
    }

    fn on(library: &Library) -> Option<&str> {
        library.list.items.iter().find(|i| i.on).map(|i| i.rating.as_str())
    }

    #[tokio::test]
    async fn what_the_app_plays_is_shown_with_its_number_and_what_is_on() {
        let mut set = set().await;
        assert_eq!(*set.stage.borrow(), Stage::default(), "nobody looks");
        set.tell(UiIntent::Shown(true));
        set.the_box.plays(IMPLAYER, "US: Two", "");
        let media = until(&mut set.stage, |s| s.media.as_ref().is_some_and(|m| m.title == "Rain Man")).await.media.unwrap();
        assert_eq!((media.subtitle.as_str(), media.poster.as_str(), media.total), ("2 · US: Two", "http://x/Two.png", Duration::from_secs(1800)));
        assert!(media.position >= Duration::from_secs(600) && media.position < Duration::from_secs(620));
        assert_eq!(media.on, Some(Spot::new("192.0.2.7", "Shield")));
        // TiviMate names what is on first, and the channel after it.
        set.the_box.plays("ar.tvplayer.tv", "Some film", "US:  four");
        let media = until(&mut set.stage, |s| s.media.as_ref().is_some_and(|m| m.title == "US: Four")).await.media.unwrap();
        assert_eq!((media.subtitle.as_str(), media.total), ("Channel 4", Duration::ZERO), "there is no guide for it");
        set.the_box.plays("com.netflix.ninja", "US: Two", "");
        until(&mut set.stage, |s| s.media.is_none()).await;
        set.the_box.plays(IMPLAYER, "A channel of another group", "");
        set.the_box.plays("", "US: One", "");
        until(&mut set.stage, |s| s.media.as_ref().is_some_and(|m| m.title == "US: One")).await;
    }

    #[tokio::test]
    async fn the_list_has_what_is_on_and_leads_to_a_channel() {
        let mut set = set().await;
        set.the_box.plays(IMPLAYER, "US: Two", "");
        set.tell(UiIntent::Browse(true));
        set.tell(UiIntent::Shown(true));
        let library = set.library(|l| on(l) == Some("2") && !l.list.items[1].meta.is_empty()).await;
        assert_eq!(library.focus, 1, "on the one that plays");
        assert_eq!((library.list.heading.as_str(), library.list.look, library.list.items.len(), library.back), ("FILMS", Look::Channels, 5, false));
        let two = &library.list.items[1];
        assert_eq!((two.title.as_str(), two.meta.as_str(), two.detail.as_str()), ("US: Two", "Rain Man", "Hitchcock"));
        assert!((0.32..0.36).contains(&two.progress), "{}", two.progress);
        set.tell(UiIntent::Focus(3));
        set.tell(UiIntent::Select);
        assert_eq!(set.tuned().await, [(4, Some(2))]);
        assert_eq!(on(&set.library(|l| l.focus == 3).await), Some("4"), "it is shown at once");
        set.the_box.plays(IMPLAYER, "US: Four", "");
        set.key(RemoteKey::Up);
        set.library(|l| l.focus == 2).await;
        set.key(RemoteKey::Select);
        assert_eq!(set.tuned().await, [(3, Some(-1))]);
    }

    #[tokio::test]
    async fn an_app_that_knows_the_channel_keys_gets_them_as_they_are() {
        let mut set = set().await;
        set.tell(UiIntent::Browse(true));
        set.tell(UiIntent::Shown(true));
        set.the_box.plays(IMPLAYER, "US: Two", "");
        set.library(|l| on(l) == Some("2")).await;
        set.key(RemoteKey::ChannelUp);
        set.key(RemoteKey::ChannelUp);
        assert_eq!(set.library(|l| on(l) == Some("4")).await.focus, 3, "two presses, two channels, shown at once");
        assert_eq!(*set.the_box.pressed.lock().unwrap(), [RemoteKey::ChannelUp; 2]);
        set.the_box.plays(IMPLAYER, "US: Three", "");
        until(&mut set.stage, |s| s.media.as_ref().is_some_and(|m| m.title == "US: Three")).await;
        assert_eq!(on(&set.library(|_| true).await), Some("4"), "it passes that one");
        // Its own order may be another than that of the list.
        set.the_box.plays(IMPLAYER, "US: One", "");
        let there = set.library(|l| on(l) == Some("1")).await;
        assert_eq!((there.focus, there.notice.as_str()), (0, ""));
        assert!(set.the_box.tuned().is_empty(), "no number is typed");
    }

    #[tokio::test]
    async fn quick_presses_are_one_number_and_the_next_one_waits_for_its_end() {
        const TIVIMATE: &str = "ar.tvplayer.tv";
        let mut set = set().await;
        set.tell(UiIntent::Browse(true));
        set.tell(UiIntent::Shown(true));
        set.the_box.plays(TIVIMATE, "Rain Man", "US: Two");
        set.library(|l| on(l) == Some("2")).await;
        set.key(RemoteKey::ChannelUp);
        set.key(RemoteKey::ChannelUp);
        assert_eq!(set.tuned().await, [(4, Some(2))]);
        // The app still takes digits for that one.
        let typed = Instant::now();
        set.tell(UiIntent::Focus(4));
        set.tell(UiIntent::Select);
        assert_eq!(on(&set.library(|l| on(l) == Some("5")).await), Some("5"), "it is shown at once");
        assert_eq!(set.tuned().await, [(5, Some(3))]);
        assert!(typed.elapsed() >= NUMBER_ENDS - Duration::from_millis(50), "after {:?}", typed.elapsed());
        // Once the TV is there, it takes the next one.
        tokio::time::sleep(NUMBER_TAKES).await;
        set.the_box.plays(TIVIMATE, "Some film", "US: Five");
        until(&mut set.stage, |s| s.media.as_ref().is_some_and(|m| m.title == "US: Five")).await;
        let there = Instant::now();
        set.tell(UiIntent::Focus(0));
        set.tell(UiIntent::Select);
        assert_eq!(set.tuned().await, [(1, Some(-4))]);
        assert!(there.elapsed() < NUMBER_ENDS / 2);
        tokio::time::sleep(NUMBER_TAKES + Duration::from_millis(50)).await;
        set.the_box.plays(TIVIMATE, "Another", "US: Three");
        assert_eq!(set.library(|l| !l.notice.is_empty()).await.notice, ELSEWHERE);
        assert!(set.the_box.tuned().is_empty() && set.the_box.pressed.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_box_without_digits_is_led_on_from_where_it_was_led_to() {
        let mut set = set().await;
        set.the_box.digits.store(false, std::sync::atomic::Ordering::Relaxed);
        set.tell(UiIntent::Shown(true));
        set.the_box.plays("", "US: One", "");
        until(&mut set.stage, |s| s.media.is_some()).await;
        set.key(RemoteKey::ChannelUp);
        assert_eq!(set.tuned().await, [(2, Some(1))]);
        set.key(RemoteKey::ChannelUp);
        set.key(RemoteKey::ChannelUp);
        tokio::time::sleep(GATHER + NUMBER_ENDS).await;
        assert!(set.the_box.tuned().is_empty(), "it is not there yet: nobody knows from where to count");
        set.the_box.plays("", "US: Two", "");
        assert_eq!(set.tuned().await, [(4, Some(2))]);
        assert!(set.the_box.pressed.lock().unwrap().is_empty(), "its list stays open for that");
    }

    #[tokio::test]
    async fn an_app_that_comes_out_one_off_is_led_on_once() {
        let mut set = set().await;
        set.the_box.digits.store(false, std::sync::atomic::Ordering::Relaxed);
        set.tell(UiIntent::Browse(true));
        set.tell(UiIntent::Shown(true));
        set.the_box.plays("", "US: Two", "");
        set.library(|l| on(l) == Some("2")).await;
        set.tell(UiIntent::Focus(4));
        set.tell(UiIntent::Select);
        assert_eq!(set.tuned().await, [(5, Some(3))]);
        set.the_box.plays("", "US: Four", "");
        assert_eq!(set.tuned().await, [(5, Some(1))], "the rest of the way");
        set.the_box.plays("", "US: One", "");
        assert_eq!(set.library(|l| !l.notice.is_empty()).await.notice, ELSEWHERE);
        assert!(set.the_box.tuned().is_empty());
    }

    #[tokio::test]
    async fn a_change_stays_with_the_tv_and_the_app_it_was_for() {
        for leaves in ["another TV", "another app"] {
            let mut set = set().await;
            set.tell(UiIntent::Browse(true));
            set.tell(UiIntent::Shown(true));
            set.the_box.plays("ar.tvplayer.tv", "Rain Man", "US: Two");
            set.library(|l| on(l) == Some("2")).await;
            set.tell(UiIntent::Focus(3));
            set.tell(UiIntent::Select);
            assert_eq!(set.tuned().await, [(4, Some(2))]);
            set.tell(UiIntent::Focus(4));
            set.tell(UiIntent::Select);
            set.library(|l| on(l) == Some("5")).await;
            if leaves == "another TV" {
                *set.the_box.id.lock().unwrap() = "other".into();
                set.tv.links(set.the_box.clone());
                assert_eq!(on(&set.library(|l| on(l) != Some("5")).await), Some("2"), "what is on there");
            } else {
                set.the_box.plays("com.netflix.ninja", "A film", "");
                assert_eq!(on(&set.library(|l| on(l) != Some("5")).await), None);
            }
            tokio::time::sleep(NUMBER_ENDS + GATHER).await;
            assert!(set.the_box.tuned().is_empty(), "nothing is typed into {leaves}");
        }
    }

    #[tokio::test]
    async fn a_change_comes_to_its_end_in_the_dark_too() {
        let mut set = set().await;
        set.the_box.digits.store(false, std::sync::atomic::Ordering::Relaxed);
        set.tell(UiIntent::Browse(true));
        set.tell(UiIntent::Shown(true));
        set.the_box.plays("", "US: Two", "");
        set.library(|l| on(l) == Some("2")).await;
        set.tell(UiIntent::Focus(3));
        set.tell(UiIntent::Select);
        assert_eq!(set.tuned().await, [(4, Some(2))]);
        set.tell(UiIntent::Shown(false));
        tokio::time::sleep(GATHER).await;
        set.the_box.plays("", "US: Four", "");
        tokio::time::sleep(SETTLES * 4).await;
        assert_eq!(*set.the_box.pressed.lock().unwrap(), [RemoteKey::Select], "the app's list goes, though nobody looks at the remote");
        assert_eq!(set.the_box.stage.receiver_count(), 0, "and then nobody looks at the TV any more");
    }

    #[tokio::test]
    async fn of_two_channels_with_one_name_it_is_the_one_that_was_picked() {
        let list: String = ["One", "Two", "One", "Three"].iter().map(|n| format!("#EXTINF:-1,US: {n}\nhttp://x/{n}\n")).collect();
        let (address, _) = server(vec![("/list", format!("#EXTM3U\n{list}").into_bytes())]).await;
        let (tv, the_box) = (LiveTv::start(&entry(&SPEC, &[(field::ADDRESS, &format!("{address}/list"))])), FakeBox::new());
        tv.links(the_box.clone());
        let stage = tv.ui().unwrap().view;
        let mut set = Set { tv, the_box, stage };
        set.tell(UiIntent::Browse(true));
        set.tell(UiIntent::Shown(true));
        set.the_box.plays(IMPLAYER, "US: Two", "");
        set.library(|l| on(l) == Some("2")).await;
        set.tell(UiIntent::Focus(2));
        set.tell(UiIntent::Select);
        assert_eq!(set.tuned().await, [(3, Some(1))]);
        tokio::time::sleep(NUMBER_TAKES).await;
        set.the_box.plays(IMPLAYER, "US: One", "");
        until(&mut set.stage, |s| s.media.as_ref().is_some_and(|m| m.subtitle == "Channel 3")).await;
        set.key(RemoteKey::ChannelUp);
        assert_eq!(on(&set.library(|l| on(l) != Some("3")).await), Some("4"), "and it goes on from there");
    }

    #[tokio::test]
    async fn the_highlight_stays_where_the_user_goes_on_to() {
        let mut set = set().await;
        set.the_box.digits.store(false, std::sync::atomic::Ordering::Relaxed);
        set.tell(UiIntent::Browse(true));
        set.tell(UiIntent::Shown(true));
        set.the_box.plays("", "US: One", "");
        set.library(|l| on(l) == Some("1")).await;
        set.key(RemoteKey::Down);
        set.key(RemoteKey::Select);
        assert_eq!(set.tuned().await, [(2, Some(1))]);
        set.key(RemoteKey::Down);
        set.key(RemoteKey::Select);
        // The next one waits for the TV, and the user reads on.
        set.key(RemoteKey::Down);
        set.key(RemoteKey::Down);
        set.library(|l| l.focus == 4).await;
        set.the_box.plays("", "US: Two", "");
        assert_eq!(set.tuned().await, [(3, Some(1))]);
        assert_eq!(set.library(|l| on(l) == Some("3")).await.focus, 4);
    }

    #[tokio::test]
    async fn an_app_led_through_its_list_has_that_put_away() {
        for (digits, pressed) in [(false, vec![RemoteKey::Select]), (true, vec![])] {
            let mut set = set().await;
            set.the_box.digits.store(digits, std::sync::atomic::Ordering::Relaxed);
            set.tell(UiIntent::Shown(true));
            set.the_box.plays("", "US: Two", "");
            until(&mut set.stage, |s| s.media.is_some()).await;
            set.key(RemoteKey::ChannelUp);
            assert_eq!(set.tuned().await, [(3, Some(1))]);
            assert!(set.the_box.pressed.lock().unwrap().is_empty(), "not before the channel is there");
            set.the_box.plays("", "US: Three", "");
            tokio::time::sleep(SETTLES + Duration::from_millis(250)).await;
            assert_eq!(*set.the_box.pressed.lock().unwrap(), pressed);
        }
    }

    /// The collection of logos, for every test here. It has none that the others would find.
    async fn logos() -> String {
        let (at, _) = server(vec![
            ("/united-states/", b"[harbour]:harbour-us.png\n[quartz]:quartz-us.png\n[local]:local-us.png\n".to_vec()),
            ("/international/", Vec::new()),
        ])
        .await;
        lookup::channels::testing::COLLECTION.set(at.clone()).unwrap();
        at
    }

    #[tokio::test]
    async fn channels_have_the_logos_of_the_collection() {
        let at = logos().await;
        let list = "#EXTM3U\n#EXTINF:-1,US: HARBOUR (EAST)\nhttp://x/1\n#EXTINF:-1 tvg-logo=\"http://x/quartz.png\",US: QUARTZ\nhttp://x/2\n#EXTINF:-1 tvg-logo=\"http://x/5.png\",US: LOCAL 5\nhttp://x/3\n#EXTINF:-1,US: Nobody knows\nhttp://x/4\n";
        let (address, _) = server(vec![("/list", list.into())]).await;
        for own_first in ["false", "true"] {
            let tv = LiveTv::start(&entry(&SPEC, &[(field::ADDRESS, &format!("{address}/list")), (field::OWN_LOGOS, own_first)]));
            let the_box = FakeBox::new();
            tv.links(the_box.clone());
            the_box.plays(IMPLAYER, "US: QUARTZ", "");
            let ui = tv.ui().unwrap();
            ui.send(UiIntent::Browse(true));
            ui.send(UiIntent::Shown(true));
            let there = |s: &Stage| s.library.as_ref().is_some_and(|l| !l.list.items[0].poster.is_empty()) && s.media.is_some();
            let stage = until(&mut ui.view.clone(), there).await;
            let logos: Vec<_> = stage.library.unwrap().list.items.iter().map(|i| (i.poster.clone(), i.poster_else.clone())).collect();
            let (found, own) = (format!("{at}/united-states/quartz-us.png"), "http://x/quartz.png".to_string());
            let quartz = if own_first == "true" { (own, found) } else { (found, own) };
            assert_eq!(logos[1], quartz);
            assert_eq!(logos[0], (format!("{at}/united-states/harbour-us.png"), String::new()));
            assert_eq!(logos[2], ("http://x/5.png".into(), format!("{at}/united-states/local-us.png")), "it is only called after that one");
            assert_eq!(logos[3], (String::new(), String::new()));
            let media = stage.media.unwrap();
            assert_eq!((media.poster, media.poster_else, media.poster_is_logo), (quartz.0, quartz.1, true));
        }
        // One that does not say its country is taken to be of the one the remote is in, once that is known.
        let (address, _) = server(vec![("/list", b"#EXTM3U\n#EXTINF:-1,QUARTZ\nhttp://x/1\n".to_vec())]).await;
        let tv = LiveTv::start(&entry(&SPEC, &[(field::ADDRESS, &format!("{address}/list"))]));
        let ui = tv.ui().unwrap();
        ui.send(UiIntent::Browse(true));
        ui.send(UiIntent::Shown(true));
        let poster = |s: &Stage| s.library.as_ref().map(|l| l.list.items[0].poster.clone());
        assert_eq!(poster(&until(&mut ui.view.clone(), |s| poster(s).is_some()).await).unwrap(), "");
        lookup::channels::at_home_in("America/New_York");
        until(&mut ui.view.clone(), |s| poster(s) == Some(format!("{at}/united-states/quartz-us.png"))).await;
        let tv = LiveTv::start(&DriverEntry::new(SPEC.id));
        assert!(tv.targets(TargetKind::Country).await.contains(&Target { id: "Philippines".into(), name: "Philippines".into() }));
    }

    #[test]
    fn what_is_wrong_is_said_and_a_refused_login_is_not_tried_again_soon() {
        let said = |e: &Error| (status_of(e).health, status_of(e).detail);
        assert_eq!(said(&Error::SignedOut), (Health::NotSetUp, "Wrong name or password".into()));
        assert_eq!(said(&Error::Refused { status: 403, said: "x".into() }), (Health::Down, "The server does not let the remote in (403)".into()));
        assert_eq!(said(&Error::Refused { status: 502, said: "The server answered 502".into() }).1, "The server answered 502");
        assert_eq!((again_in(&Error::SignedOut, 0), again_in(&Error::Unreachable(String::new()), 0), again_in(&Error::Unreachable(String::new()), 9)), (RETRY_LOGIN, RETRY, RETRY_AT_MOST));
    }

    #[tokio::test]
    async fn the_groups_can_be_picked_from_and_a_wrong_address_is_said() {
        let set = set().await;
        assert_eq!(set.tv.targets(TargetKind::Group).await, [Target { id: "Films".into(), name: "Films".into() }]);
        let none = LiveTv::start(&DriverEntry::new(SPEC.id));
        assert_eq!(none.status().borrow().health, Health::NotSetUp);
        let (address, _) = server(vec![("/list", b"no".to_vec())]).await;
        let wrong = LiveTv::start(&entry(&SPEC, &[(field::ADDRESS, &format!("{address}/list"))]));
        assert_eq!(until(&mut wrong.status(), |s| s.health != Health::Connecting).await.detail, "There are no channels at this address");
        let nobody = LiveTv::start(&entry(&SPEC, &[(field::ADDRESS, "http://127.0.0.1:1")]));
        assert_eq!(until(&mut nobody.status(), |s| s.health != Health::Connecting).await.detail, "Nothing answers at port 1");
    }
}
