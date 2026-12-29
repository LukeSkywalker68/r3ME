//! Live TV as r3cui sees it: the channels beside the screen of the box that has a TV app in front, what that app plays, by
//! its place in the list and with what is on, and the way to another channel.

use crate::guide::{Guide, Programme, Time};
use crate::source::{Channels, Setup, Source};
use crate::{same_name, Channel};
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
/// Channels come and go: a list this old is read again once somebody looks.
const LIST_OLD: Duration = Duration::from_secs(6 * 3600);
/// A guide that knew nothing of a channel is not asked again before this.
const GUIDE_OLD: Duration = Duration::from_secs(15 * 60);
/// So many channels around the highlighted one have what is on ready, and so many are asked for at a time.
const NEAR: usize = 9;
const AT_ONCE: usize = 3;
/// How long a TV app may take to say that it is on another channel. iMPlayer on an Apple TV took up to ten seconds.
const ARRIVES_WITHIN: Duration = Duration::from_secs(20);
const NOTICE: Duration = Duration::from_secs(6);
/// An app that was led through its list leaves that open over the picture. One more OK puts it away, once the channel is there.
const SETTLES: Duration = Duration::from_millis(700);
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
            let brain = Brain { source: Source::new(setup), links: links.clone(), done, stage, status: status_tx, groups: groups_tx, list: None, list_id: 0, revision: 0, read_at: None, tries: 0, guide: Guide::default(), asked: HashMap::new(), asking: 0, guide_at: None, shown: false, browse: false, looks: false, look: None, on: None, used: None, focus: 0, moved: false, going: None, notice: None };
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
            if kind != TargetKind::Group {
                return Vec::new();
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
    Told(u64, Result<(), String>),
    /// The list in the app on this box is to go.
    PutAway(String),
}

/// What a TV app plays.
#[derive(Debug, Clone, PartialEq)]
struct On {
    spot: Spot,
    /// Its place in the list; `None` for a channel of another group.
    at: Option<usize>,
    paused: bool,
    /// The app's own picture of it.
    poster: String,
}

/// On the way to a channel.
struct Going {
    id: u64,
    to: usize,
    from: Option<usize>,
    until: Instant,
    /// It came out elsewhere once, and was led on from there.
    led_on: bool,
}

struct Brain {
    source: Source,
    links: Arc<Mutex<Option<Arc<dyn Links>>>>,
    done: mpsc::UnboundedSender<Done>,
    stage: watch::Sender<Stage>,
    status: watch::Sender<Status>,
    groups: watch::Sender<Vec<String>>,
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
    going: Option<Going>,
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
        Error::Unreachable(_) => Status::new(Health::Down),
        Error::SignedOut => Status::with(Health::NotSetUp, "Wrong name or password"),
        Error::Missing(why) => Status::with(Health::NotSetUp, why),
        e => Status::with(Health::Down, e.to_string()),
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
                    self.status.send_replace(status_of(&e));
                }
                self.after((RETRY * 2u32.pow(self.tries.min(6))).min(RETRY_AT_MOST), Done::Again);
                self.tries += 1;
                return;
            }
        };
        self.tries = 0;
        self.status.send_replace(if list.channels.is_empty() { Status::with(Health::Up, "No channels in this group") } else { Status::new(Health::Up) });
        self.groups.send_replace(list.groups.clone());
        if self.list.as_deref() == Some(&list) {
            return;
        }
        tracing::info!("livetv: {} channels in {:?}, {} groups", list.channels.len(), list.group, list.groups.len());
        self.list = Some(Arc::new(list));
        (self.list_id, self.guide, self.guide_at) = (ticket(), Guide::default(), None);
        self.asked.clear();
        self.hear();
        self.focus = self.on.as_ref().and_then(|on| on.at).unwrap_or(self.focus).min(self.channels().len().saturating_sub(1));
    }

    /// Finds out what is on, while somebody looks: all at once from a file, or else for the channels near the highlight.
    fn ask(&mut self) {
        let Some(list) = self.list.clone().filter(|_| self.shown) else { return };
        let is_old = |at: Option<&Instant>| at.is_none_or(|at| at.elapsed() > GUIDE_OLD);
        let now = now();
        if !self.source.tells_each() {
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
        let wanted = (self.shown || self.looks || self.going.is_some()).then(|| self.watched()).flatten();
        let holds = self.look.as_ref().is_some_and(|(id, l)| wanted.as_ref().is_some_and(|w| w.id == *id) && l.stage.has_changed().is_ok());
        if !holds {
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
        let spot = self.boxes().and_then(|b| b.boxes().into_iter().find(|b| b.id == id)).map(|b| b.spot());
        let on = stage.media.as_ref().zip(spot).and_then(|(media, spot)| {
            let at = place(self.channels(), media);
            (ours.unwrap_or(at.is_some())).then(|| On { spot, at, paused: media.paused, poster: media.poster.clone() })
        });
        let was = self.on.as_ref().and_then(|on| on.at);
        self.on = on;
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

    /// The TV is on another channel than before.
    fn arrived(&mut self, at: usize) {
        // The highlight goes along, unless the user is on their way through the list.
        if !self.moved {
            self.focus = at;
        }
        let Some(going) = self.going.as_mut() else { return };
        if going.to == at || going.from == Some(at) {
            if self.going.take_if(|g| g.to == at).is_some() {
                if let Some(on) = self.watched().filter(|b| !b.digits) {
                    self.after(SETTLES, Done::PutAway(on.id));
                }
            }
            return;
        }
        let (to, led_on) = (going.to, going.led_on);
        self.going = None;
        if led_on {
            self.say("The TV went to another channel");
        } else {
            // An app that opens its list with the first press comes out one off. From here the way is known.
            self.go(to, true);
        }
    }

    fn go(&mut self, to: usize, led_on: bool) {
        let from = self.on.as_ref().and_then(|on| on.at);
        if to >= self.channels().len() || from == Some(to) {
            return;
        }
        let steps = from.map(|from| to as i32 - from as i32);
        let Some(answer) = self.watched().and_then(|b| self.boxes()?.tune(&b.id, Tune { number: to as u32 + 1, steps })) else {
            self.say("Open the TV app first");
            return;
        };
        let (id, done) = (ticket(), self.done.clone());
        self.moved = false;
        self.going = Some(Going { id, to, from, until: Instant::now() + ARRIVES_WITHIN, led_on });
        tokio::spawn(async move { drop(done.send(Done::Told(id, answer.await))) });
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
            RemoteKey::Select => self.go(self.focus, false),
            RemoteKey::ChannelUp | RemoteKey::ChannelDown => {
                // From where it is on the way to, so that several presses add up.
                let from = self.going.as_ref().map(|g| g.to).or_else(|| self.on.as_ref()?.at);
                let next = from.and_then(|at| if key == RemoteKey::ChannelUp { Some(at + 1).filter(|n| *n <= last) } else { at.checked_sub(1) });
                match next {
                    Some(next) => {
                        self.focus = next;
                        self.go(next, false);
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
                    if self.read_at.is_some_and(|at| at.elapsed() > LIST_OLD) {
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
            UiIntent::Select => self.go(self.focus, false),
            UiIntent::PlayPause => self.pass_on(RemoteKey::PlayPause),
            UiIntent::Seek(_) | UiIntent::Audio(_) | UiIntent::Subtitle(_) | UiIntent::Back | UiIntent::NowPlaying | UiIntent::Picked => {}
        }
    }

    fn done(&mut self, done: Done) {
        match done {
            Done::List(list) => self.listed(list),
            Done::Again => self.read(),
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
            Done::Told(id, Err(why)) if self.going.as_ref().is_some_and(|g| g.id == id) => {
                self.going = None;
                self.say(why);
            }
            Done::Told(..) => {}
            // Not when it is already on the way to another: that OK would choose one in between.
            Done::PutAway(on) => {
                if let Some(boxes) = self.boxes().filter(|_| self.going.is_none()) {
                    boxes.press(&on, RemoteKey::Select);
                }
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
        let others = [guide, bars, self.notice.as_ref().map(|n| n.1), self.going.as_ref().map(|g| g.until)];
        others.into_iter().flatten().min().unwrap_or(at + Duration::from_secs(3600))
    }

    fn time_passes(&mut self) {
        let at = Instant::now();
        self.notice.take_if(|n| n.1 <= at);
        if self.going.take_if(|g| g.until <= at).is_some() {
            self.say("The TV stayed where it was");
        }
    }

    // What there is to see.

    fn item(&self, i: usize, c: &Channel, now: Time) -> LibraryItem {
        let (on, next) = self.guide.at(&c.guide, now);
        LibraryItem {
            title: c.name.clone(),
            rating: (i + 1).to_string(),
            meta: on.map(|p| p.title.clone()).unwrap_or_default(),
            detail: next.map(|p| p.title.clone()).unwrap_or_default(),
            progress: on.map_or(0.0, |p| share(p, now)),
            poster: c.logo.clone(),
            on: self.going.as_ref().map(|g| g.to).or_else(|| self.on.as_ref()?.at) == Some(i),
            ..Default::default()
        }
    }

    fn media(&self, now: Time) -> Option<Media> {
        let on = self.on.as_ref()?;
        let at = on.at?;
        let c = self.channels().get(at)?;
        let (programme, _) = self.guide.at(&c.guide, now);
        let number = format!("{} · {}", at + 1, c.name);
        let poster = Some(c.logo.clone()).filter(|l| !l.is_empty()).unwrap_or_else(|| on.poster.clone());
        let media = match programme {
            Some(p) => Media { subtitle: number, position: Duration::from_secs((now - p.from).max(0) as u64), total: Duration::from_secs((p.to - p.from).max(0) as u64), ..Media::titled(&p.title) },
            None => Media { subtitle: format!("Channel {}", at + 1), ..Media::titled(&c.name) },
        };
        Some(Media { paused: on.paused, poster, on: Some(on.spot.clone()), ..media })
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
    async fn the_channel_keys_go_on_from_where_the_tv_is_led_to() {
        let mut set = set().await;
        set.tell(UiIntent::Shown(true));
        set.the_box.plays(IMPLAYER, "US: Two", "");
        until(&mut set.stage, |s| s.media.is_some()).await;
        set.key(RemoteKey::ChannelUp);
        assert_eq!(set.tuned().await, [(3, Some(1))]);
        set.key(RemoteKey::ChannelUp);
        assert_eq!(set.tuned().await[0].0, 4, "two presses, two channels");
        set.the_box.plays(IMPLAYER, "US: Four", "");
        until(&mut set.stage, |s| s.media.as_ref().is_some_and(|m| m.title == "US: Four")).await;
        set.key(RemoteKey::ChannelDown);
        assert_eq!(set.tuned().await, [(3, Some(-1))]);
    }

    #[tokio::test]
    async fn an_app_that_comes_out_one_off_is_led_on_once() {
        let mut set = set().await;
        set.tell(UiIntent::Browse(true));
        set.tell(UiIntent::Shown(true));
        set.the_box.plays(IMPLAYER, "US: Two", "");
        set.library(|l| on(l) == Some("2")).await;
        set.tell(UiIntent::Focus(4));
        set.tell(UiIntent::Select);
        assert_eq!(set.tuned().await, [(5, Some(3))]);
        set.the_box.plays(IMPLAYER, "US: Four", "");
        assert_eq!(set.tuned().await, [(5, Some(1))], "the rest of the way");
        set.the_box.plays(IMPLAYER, "US: One", "");
        assert_eq!(set.library(|l| !l.notice.is_empty()).await.notice, "The TV went to another channel");
        assert!(set.the_box.tuned().is_empty());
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

    #[tokio::test]
    async fn the_groups_can_be_picked_from_and_a_wrong_address_is_said() {
        let set = set().await;
        assert_eq!(set.tv.targets(TargetKind::Group).await, [Target { id: "Films".into(), name: "Films".into() }]);
        let none = LiveTv::start(&DriverEntry::new(SPEC.id));
        assert_eq!(none.status().borrow().health, Health::NotSetUp);
        let (address, _) = server(vec![("/list", b"no".to_vec())]).await;
        let wrong = LiveTv::start(&entry(&SPEC, &[(field::ADDRESS, &format!("{address}/list"))]));
        assert_eq!(until(&mut wrong.status(), |s| s.health != Health::Connecting).await.detail, "There are no channels at this address");
    }
}
