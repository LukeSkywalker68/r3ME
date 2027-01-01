//! Live TV as r3cui sees it: the channels beside the screen of the box that has a TV app in front, what that app plays, by
//! its place in the list and with what is on, and the way to another channel.

use crate::guide::{Guide, Programme, Time};
use crate::source::{Channels, Setup, Source};
use crate::way::{Order, Tv, Way, ELSEWHERE, NUMBER_TAKES};
use crate::xtream::WRONG;
use crate::{same_name, Channel};
use lookup::channels::{countries, search, Logo, Search};
use r3cui_sdk::api::*;
use r3cui_sdk::run::is_over;
use r3cui_sdk::spot::Spot;
use r3cui_sdk::DriverEntry;
use shelf::http::Error;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{mpsc, watch};

pub mod field {
    pub const ADDRESS: &str = "address";
    pub const USER: &str = "user";
    pub const PASSWORD: &str = "password";
    pub const GUIDE: &str = "guide";
    pub const GROUP: &str = "group";
    /// Kept for the next start, and not shown: the group that was open last.
    pub const LAST: &str = "last_group";
    pub const COUNTRY: &str = "country";
    pub const OWN_LOGOS: &str = "own_logos";
}

/// The TV apps, as the boxes call them: iMPlayer on Android TV and on the Apple TV, TiviMate, IPTVX.
const APPS: &[&str] = &["com.myiptvonline.implayer", "com.hzapps.implayer-apple", TIVIMATE, IPTVX];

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
        Field { key: field::LAST, label: "Last group", kind: FieldKind::Credential, required: false, default: None },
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
/// A file that still knows something is read again after this long: it is kept for the next twelve hours alone.
const GUIDE_AGAIN: Duration = Duration::from_secs(6 * 3600);
/// So many channels around the highlighted one have what is on ready, and so many are asked for at a time.
const NEAR: usize = 9;
const AT_ONCE: usize = 3;
const NOTICE: Duration = Duration::from_secs(6);
/// The apps that go up and down a channel at once by the keys for that. Others want an OK after them, or do not know them.
const BY_KEYS: &[&str] = &["com.myiptvonline.implayer"];
/// How long after it was sent to a number the TV may come out there.
const SENT: Duration = Duration::from_secs(60);
/// It gives what is on as the title, and the channel beside that.
const TIVIMATE: &str = "ar.tvplayer.tv";
const IPTVX: &str = "com.mgapps.iptvx";
/// A server that did not give the channels of all groups is asked again after this long.
const WHOLE_AGAIN: Duration = Duration::from_secs(1800);
/// Where Left and Right go in the list.
const LEAP: usize = 6;

/// What a channel is kept as: its group and its name, as its number may change with the list.
pub const CHANNEL: &str = "channel.";
const BETWEEN: char = '\u{1f}';

fn target_of(group: &str, name: &str) -> String {
    format!("{CHANNEL}{group}{BETWEEN}{name}")
}

/// A channel the user keeps.
#[derive(Debug, Clone, PartialEq)]
struct Favourite {
    target: String,
    group: String,
    name: String,
}

impl Favourite {
    fn read(target: &str) -> Option<Self> {
        let (group, name) = target.strip_prefix(CHANNEL)?.split_once(BETWEEN)?;
        Some(Self { target: target.into(), group: group.into(), name: name.into() })
    }
}

/// What is done with those.
enum Kept {
    These(Vec<Favourite>),
    /// The user wants to go to this one.
    Go(Favourite),
}

pub struct LiveTv {
    status: watch::Receiver<Status>,
    remote: mpsc::UnboundedSender<RemoteKey>,
    ui: UiPort,
    groups: watch::Receiver<Vec<String>>,
    last: watch::Receiver<Paired>,
    kept: mpsc::UnboundedSender<Kept>,
    links: Arc<Mutex<Option<Arc<dyn Links>>>>,
    /// Told when the boxes are handed over.
    linked: watch::Sender<u64>,
}

fn setup_of(entry: &DriverEntry) -> Option<Setup> {
    let text = |key| entry.text(key).filter(|t| !t.trim().is_empty());
    let login = text(field::USER).zip(text(field::PASSWORD));
    Some(Setup { address: text(field::ADDRESS)?, login, guide: text(field::GUIDE), group: text(field::GROUP), first: text(field::LAST) })
}

impl LiveTv {
    pub fn start(entry: &DriverEntry) -> Self {
        let setup = setup_of(entry);
        let first = if setup.is_some() { Status::new(Health::Connecting) } else { Status::with(Health::NotSetUp, "Address missing") };
        let (status_tx, status) = watch::channel(first);
        let (stage, intents, ui) = port(Stage::default());
        let (remote, keys) = mpsc::unbounded_channel();
        let (groups_tx, groups) = watch::channel(Vec::new());
        let (last_tx, last) = watch::channel(Vec::new());
        let links = Arc::<Mutex<Option<Arc<dyn Links>>>>::default();
        let (linked, news) = watch::channel(0);
        let (kept, favourites) = mpsc::unbounded_channel();
        if let Some(setup) = setup {
            let (done, answers) = mpsc::unbounded_channel();
            let follows = setup.group.is_none();
            let brain = Brain { kept: Vec::new(), kept_id: 0, kept_at: Default::default(), kept_logos: Vec::new(), kept_search: None, follows, last: last_tx, said: None, sought: None, sure: None, stranger: None, sent: None, reading_guide: false, guide_id: 0, source: Source::new(setup), links: links.clone(), done, stage, status: status_tx, groups: groups_tx, country: entry.text(field::COUNTRY).filter(|c| !c.is_empty()), own_logos: entry.flag(field::OWN_LOGOS), logos: Vec::new(), search: None, list: None, list_id: 0, revision: 0, read_at: None, again: None, tries: 0, guide: Guide::default(), asked: HashMap::new(), asking: 0, guide_at: None, shown: false, browse: false, looks: false, look: None, on: None, known: None, is_iptvx: false, used: None, focus: 0, moved: false, way: Way::default(), notice: None };
            tokio::spawn(brain.run(keys, intents, answers, favourites, news));
        }
        Self { status, remote, ui, groups, last, kept, links, linked }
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

    /// Not a credential, but kept the same way: the group to begin with.
    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        Some(self.last.clone())
    }

    fn keep(&self, favourites: Vec<Target>) {
        let _ = self.kept.send(Kept::These(favourites.iter().filter_map(|t| Favourite::read(&t.id)).collect()));
    }

    /// Goes to a channel the user keeps.
    fn activate(&self, target: &str) -> Option<ActivatePort> {
        let (to, kept) = (Favourite::read(target)?, self.kept.clone());
        let (port, mut pressed) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(Activate) = pressed.recv().await {
                let _ = kept.send(Kept::Go(to.clone()));
            }
        });
        Some(port)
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
    /// The same list, with the channels of all groups.
    Whole(Result<Channels, Error>),
    /// Each with the number of the guide it is for.
    Guide(u64, Result<Guide, Error>),
    Programmes(u64, String, Result<Vec<Programme>, Error>),
    /// The logos found for the channels of the list with this id.
    Logos(u64, Vec<Option<Logo>>),
    /// The same for those the user keeps, by the id they had then.
    KeptLogos(u64, Vec<Option<Logo>>),
    /// The logos found for what the app said it plays, by these two names.
    Stranger(Names, Vec<Option<Logo>>),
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

/// What a TV app says it plays: the name of the channel first, as far as is known which that is, or else what may be one.
type Names = [String; 2];

/// Where the TV was sent last, when that was, and what it said to play then.
struct Sent {
    /// The place, where it went by the number of that. One that is led through its list goes by steps: where it comes out says
    /// nothing of the place there.
    number: Option<usize>,
    when: Instant,
    from: Option<Names>,
}

/// A channel the app plays that is in no list here: only its logo is to be had, by its name.
struct Stranger {
    names: Names,
    said: Media,
    logo: Option<Logo>,
    _search: Search,
}

struct Brain {
    source: Source,
    /// The channels the user keeps, and the logos found for them.
    kept: Vec<Favourite>,
    kept_id: u64,
    /// Where they are in the list, and which list that was.
    kept_at: (Weak<Channels>, Vec<Option<(usize, usize)>>),
    kept_logos: Vec<Option<Logo>>,
    kept_search: Option<Search>,
    /// The user picked no group: the list goes to the one the TV app has open, as far as what that plays tells.
    follows: bool,
    /// The group that was open last, to be kept.
    last: watch::Sender<Paired>,
    /// What the TV says it plays, and what of that was looked for in all groups.
    said: Option<Names>,
    sought: Option<Names>,
    /// The place of what plays, where the number typed told it.
    sure: Option<usize>,
    stranger: Option<Stranger>,
    sent: Option<Sent>,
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
    read_at: Option<SystemTime>,
    /// When a list that did not come is asked for again.
    again: Option<Instant>,
    tries: u32,
    guide: Guide,
    /// Which guide is waited for: one that was asked for before the list was another is not.
    guide_id: u64,
    /// A file is being read, whichever list that is for. It may be long: one at a time.
    reading_guide: bool,
    /// The channels asked about one by one, and when.
    asked: HashMap<String, SystemTime>,
    asking: usize,
    guide_at: Option<SystemTime>,
    shown: bool,
    browse: bool,
    looks: bool,
    look: Option<(String, Showing)>,
    on: Option<On>,
    /// What a box played last without naming its app, in which list it was looked for, and whether it is a channel there.
    known: Option<((Names, u64), bool)>,
    /// The TV app is IPTVX, as it was named last.
    is_iptvx: bool,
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

/// Whether a guide file that was read `at` is to be read again. That it `knows` what is on may be by one channel alone.
fn is_to_be_read(at: Option<SystemTime>, knows: bool) -> bool {
    at.is_none_or(|at| is_over(at, if knows { GUIDE_AGAIN } else { GUIDE_OLD }))
}

/// When something would have been read that would be `old` in a minute: it did not come, as the net may not be there yet when the
/// remote wakes up.
fn old_soon(old: Duration) -> SystemTime {
    SystemTime::now() - (old - LOOKED_FOR)
}

/// When to ask again after this, the `tries`th time in a row.
fn again_in(e: &Error, tries: u32) -> Duration {
    match e {
        Error::SignedOut | Error::Missing(_) => RETRY_LOGIN,
        _ => (RETRY * 2u32.pow(tries.min(6))).min(RETRY_AT_MOST),
    }
}

fn names(app: Option<&str>, media: &Media) -> Names {
    let (title, subtitle) = (media.title.clone(), media.subtitle.clone());
    match app {
        // The title is what is on, unless that is not known.
        Some(TIVIMATE) if !subtitle.is_empty() => [subtitle, String::new()],
        Some(TIVIMATE) => [title, String::new()],
        _ => [title, subtitle],
    }
}

/// The channel a TV app names: by itself, or beside what is on, as each does it.
fn place(channels: &[Channel], said: &Names) -> Option<usize> {
    said.iter().find_map(|name| channels.iter().position(|c| same_name(&c.name, name)))
}

fn share(p: &Programme, now: Time) -> f32 {
    ((now - p.from) as f32 / (p.to - p.from) as f32).clamp(0.0, 1.0)
}

impl Brain {
    async fn run(mut self, mut keys: mpsc::UnboundedReceiver<RemoteKey>, mut intents: mpsc::UnboundedReceiver<UiIntent>, mut answers: mpsc::UnboundedReceiver<Done>, mut kept: mpsc::UnboundedReceiver<Kept>, mut linked: watch::Receiver<u64>) {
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
                Some(what) = kept.recv() => match what {
                    Kept::These(favourites) => self.keep(favourites),
                    Kept::Go(favourite) => self.go(&favourite),
                },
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

    // The list and the guide.

    fn read(&mut self) {
        (self.read_at, self.again) = (Some(SystemTime::now()), None);
        let (source, done) = (self.source.clone(), self.done.clone());
        tokio::spawn(async move {
            let list = source.channels().await;
            let part = list.as_ref().ok().filter(|list| list.has_more()).cloned();
            let _ = done.send(Done::List(list));
            if let Some(part) = part {
                let _ = done.send(Done::Whole(source.whole(&part).await));
            }
        });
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
                self.again = Some(Instant::now() + again_in(&e, self.tries));
                self.tries += 1;
                return;
            }
        };
        (self.tries, self.again) = (0, None);
        // The channels of the other groups are still on their way: until then those from before do.
        if list.has_more() && self.list.as_ref().is_some_and(|was| was.has_all()) {
            return;
        }
        self.status.send_replace(match (list.channels.is_empty(), list.without_login) {
            (true, _) => Status::with(Health::Up, "No channels in this group"),
            (_, true) => Status::with(Health::Up, "Connected, though not with this login"),
            _ => Status::new(Health::Up),
        });
        self.groups.send_replace(list.groups.clone());
        // It stays at the group it is at.
        let list = self.list.as_ref().and_then(|was| list.at_group(&was.group)).unwrap_or(list);
        if self.list.as_deref() == Some(&list) {
            return;
        }
        self.sought = None;
        if self.list.as_ref().is_some_and(|was| was.group == list.group && was.channels == list.channels) {
            // Only what is beside it is new, such as the other groups.
            (self.list, self.known) = (Some(Arc::new(list)), None);
            return self.hear();
        }
        self.put(list, false);
    }

    /// The list is this one now. The guide stays where it is that for all groups.
    fn put(&mut self, list: Channels, keeps_guide: bool) {
        tracing::info!("livetv: {} channels in {:?}, {} groups", list.channels.len(), list.group, list.groups.len());
        let before = self.list.replace(Arc::new(list));
        let name_before = |i: usize| before.as_ref()?.channels.get(i).map(|c| c.name.as_str());
        let now = self.list.clone().unwrap_or_default();
        self.way.listed(|i| now.channels.iter().position(|c| Some(c.name.as_str()) == name_before(i)));
        self.list_id = ticket();
        if !keeps_guide {
            (self.guide_id, self.guide, self.guide_at, self.asking) = (ticket(), Guide::default(), None, 0);
            self.asked.clear();
        }
        self.find_logos();
        self.hear();
        self.focus = self.on.as_ref().and_then(|on| on.at).unwrap_or(self.focus).min(self.channels().len().saturating_sub(1));
    }

    /// How the TV was sent somewhere, if it has come out since. It is told once.
    fn came_out(&mut self, said: &Names) -> Option<Sent> {
        let sent = self.sent.as_mut()?;
        if sent.when.elapsed() < NUMBER_TAKES {
            // That is from before, and may well be said again.
            sent.from = Some(said.clone());
        }
        if sent.from.as_ref() == Some(said) {
            return None;
        }
        self.sent.take().filter(|sent| sent.when.elapsed() < SENT)
    }

    /// Goes to the group that has what the TV app plays, where that is not in this one, or not in the place the number typed
    /// was for: the app counts in the group that is open there. Whether it did.
    fn follow(&mut self, said: &Names, at: Option<usize>) -> bool {
        let Some(list) = self.list.clone().filter(|list| self.follows && list.has_all()) else { return false };
        let sent = self.came_out(said);
        let typed = sent.as_ref().and_then(|sent| sent.number);
        if typed.is_none_or(|to| at == Some(to)) && (at.is_some() || self.sought.as_ref() == Some(said)) {
            return false;
        }
        self.sought = Some(said.clone());
        let all = said.iter().map(|name| list.groups_with(name)).find(|all| !all.is_empty()).unwrap_or_default();
        // Where several groups have a channel of that name, the number says which it is.
        let told = typed.and_then(|to| all.iter().find(|(_, places)| places.contains(&to)));
        let group = told.or(all.first().filter(|_| at.is_none())).map(|(group, _)| *group).filter(|group| *group != list.at);
        let Some(found) = group.and_then(|group| list.opened(group)) else { return false };
        if told.is_some() {
            self.say(format!("The TV app has {} open", found.group));
        } else if sent.is_some() {
            self.say(ELSEWHERE);
        }
        self.sure = typed.filter(|_| told.is_some());
        if !found.group.is_empty() {
            self.last.send_replace(vec![(field::LAST, found.group.clone())]);
        }
        // What was picked, and where the highlight was, is of the other one.
        self.way.regroup(self.tv(), Instant::now());
        self.moved = false;
        self.put(found, list.is_guided_whole());
        true
    }

    /// Looks for the logo of a channel that is in no list here, where the app brings no picture of it.
    fn meet(&mut self, media: Option<&Media>) {
        let named = media.filter(|m| m.poster.is_empty() && self.list.is_some()).zip(self.said.clone());
        let Some((media, names)) = named else {
            self.stranger = None;
            return;
        };
        if let Some(known) = self.stranger.as_mut().filter(|s| s.names == names) {
            known.said = media.clone();
            return;
        }
        let (called, done) = (names.clone(), self.done.clone());
        let search = search(called.to_vec(), self.country.clone(), move |logos| drop(done.send(Done::Stranger(called.clone(), logos))));
        self.stranger = Some(Stranger { names, said: media.clone(), logo: None, _search: search });
    }

    /// These are the ones the user keeps from here on.
    fn keep(&mut self, favourites: Vec<Favourite>) {
        if favourites == self.kept {
            return;
        }
        self.kept = favourites;
        (self.kept_id, self.kept_logos, self.kept_at) = (ticket(), Vec::new(), Default::default());
        let (id, done) = (self.kept_id, self.done.clone());
        let names = self.kept.iter().map(|f| f.name.clone()).collect();
        self.kept_search = Some(search(names, self.country.clone(), move |logos| drop(done.send(Done::KeptLogos(id, logos)))));
    }

    /// Where those are in this list. They are looked for once: it may be of many thousands.
    fn places(&mut self, list: &Arc<Channels>) -> Vec<Option<(usize, usize)>> {
        if self.kept_at.0.as_ptr() != Arc::as_ptr(list) {
            self.kept_at = (Arc::downgrade(list), self.kept.iter().map(|f| list.find(&f.group, &f.name)).collect());
        }
        self.kept_at.1.clone()
    }

    /// Goes to a channel the user keeps. The TV app counts in the group that is open there.
    fn go(&mut self, to: &Favourite) {
        let Some(list) = self.list.clone() else { return self.say("The channels are not here yet") };
        match list.find(&to.group, &to.name) {
            Some((group, place)) if group == list.at => {
                self.pick(place);
                self.focus = place;
            }
            // shortcut: the group is opened by the user, until it is known how each TV app is led to another one.
            Some(_) => self.say(format!("Open {} on the TV first", to.group)),
            None if list.has_more() => self.say("The channels are not here yet"),
            None => self.say("It is not in the list any more"),
        }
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
        let now = now();
        if !list.one_by_one {
            if !self.reading_guide && is_to_be_read(self.guide_at, self.guide.knows(now)) {
                (self.guide_at, self.reading_guide) = (Some(SystemTime::now()), true);
                let (source, done, id) = (self.source.clone(), self.done.clone(), self.guide_id);
                tokio::spawn(async move { drop(done.send(Done::Guide(id, source.guide(&list, now).await.unwrap_or_else(|| Ok(Guide::default()))))) });
            }
            return;
        }
        let mut near: Vec<usize> = (self.focus.saturating_sub(NEAR)..(self.focus + NEAR).min(list.channels.len())).filter(|_| self.browse).collect();
        near.sort_by_key(|i| i.abs_diff(self.focus));
        let playing = self.on.as_ref().and_then(|on| on.at).filter(|at| *at < list.channels.len());
        let places = if self.browse { self.places(&list) } else { Vec::new() };
        let kept = places.into_iter().flatten().filter_map(|at| list.channel_at(at)).map(|c| &c.guide);
        for id in playing.into_iter().chain(near).map(|i| &list.channels[i].guide).chain(kept) {
            if self.asking >= AT_ONCE {
                return;
            }
            if id.is_empty() || self.guide.at(id, now).0.is_some() || self.asked.get(id).is_some_and(|at| !is_over(*at, GUIDE_OLD)) {
                continue;
            }
            self.asked.insert(id.clone(), SystemTime::now());
            self.asking += 1;
            let (source, done, id, of) = (self.source.clone(), self.done.clone(), id.clone(), self.guide_id);
            tokio::spawn(async move {
                let programmes = source.programmes(&id).await;
                let _ = done.send(Done::Programmes(of, id, programmes));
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
                self.sent = None;
            }
            self.look = wanted.and_then(|w| Some((w.id.clone(), self.boxes()?.look(&w.id)?)));
            self.hear();
        }
    }

    /// Takes in what the box says it plays.
    fn hear(&mut self) {
        let Some((id, showing)) = self.look.as_mut() else {
            (self.on, self.said) = (None, None);
            return;
        };
        let (id, stage) = (id.clone(), showing.stage.borrow_and_update().clone());
        let plays_in = stage.app.as_ref().map(|a| a.id.as_str()).filter(|id| !id.is_empty());
        // An Apple TV does not name iMPlayer, and may still take the app before it to be in front. What plays without an end, and
        // is called as one of the channels is, is one all the same.
        let is_channel = plays_in.is_none() && stage.media.as_ref().is_some_and(|media| media.total.is_zero() && self.is_known(media));
        let named = plays_in.or(stage.front.as_deref()).filter(|app| !is_channel || SPEC.speaks_for(app));
        let ours = if is_channel { Some(true) } else { named.map(|app| SPEC.speaks_for(app)) };
        let by_keys = named.is_some_and(|app| BY_KEYS.contains(&app));
        let spot = self.boxes().and_then(|b| b.boxes().into_iter().find(|b| b.id == id)).map(|b| b.spot());
        let was = self.on.as_ref().and_then(|on| on.at);
        let meant = self.way.target(self.tv());
        // An app that plays nothing for a while need not be named meanwhile.
        if named.is_some() || stage.media.is_some() {
            self.is_iptvx = named == Some(IPTVX);
        }
        let sure = self.sure.take();
        self.said = stage.media.as_ref().map(|media| names(named, media));
        let on = stage.media.as_ref().zip(spot).and_then(|(media, spot)| {
            // Of several with the same name it is the one it was to go to, or was on.
            let channels = self.channels();
            let is_called_so = |at: usize, i: &usize| channels.get(*i).is_some_and(|c| same_name(&c.name, &channels[at].name));
            let at = place(channels, self.said.as_ref()?).map(|at| [sure, meant, was].into_iter().flatten().find(|i| is_called_so(at, i)).unwrap_or(at));
            (ours.unwrap_or(at.is_some())).then(|| On { spot, at, by_keys, paused: media.paused, poster: media.poster.clone() })
        });
        self.on = on;
        if ours == Some(false) {
            self.way.leave();
            self.sent = None;
        }
        if let Some((said, on_at)) = self.said.clone().zip(self.on.as_ref().map(|on| on.at)).filter(|_| ours == Some(true)) {
            // That has it hear all of this again, with the other list.
            if self.follow(&said, on_at) {
                return;
            }
        }
        self.meet(stage.media.as_ref().filter(|_| ours == Some(true) && self.on.as_ref().is_some_and(|on| on.at.is_none())));
        let at = self.on.as_ref().and_then(|on| on.at);
        if at.is_none() && self.said.iter().flatten().any(|name| !name.is_empty()) {
            self.way.strays();
        }
        match at.filter(|_| at != was) {
            Some(at) => {
                self.used = Some(Instant::now());
                self.arrived(at);
            }
            None if self.on.is_none() && ours == Some(false) => self.used = None,
            None => {}
        }
    }

    /// Whether what plays is called as a channel of any group is. It is looked up once for each.
    fn is_known(&mut self, media: &Media) -> bool {
        let said = (names(None, media), self.list_id);
        if self.known.as_ref().is_none_or(|(of, _)| *of != said) {
            let is_known = self.list.as_ref().is_some_and(|list| said.0.iter().any(|name| list.knows(name)));
            self.known = Some((said, is_known));
        }
        self.known.as_ref().is_some_and(|(_, is_known)| *is_known)
    }

    fn tv(&self) -> Tv {
        let on = self.on.as_ref();
        Tv { digits: self.watched().is_some_and(|b| b.digits), by_keys: on.is_some_and(|on| on.by_keys), by_back: self.goes_by_back(), at: on.and_then(|on| on.at) }
    }

    /// The TV is on another channel than before.
    fn arrived(&mut self, at: usize) {
        tracing::info!("livetv: the TV is on {at} in {:?}", self.list.as_ref().map(|l| l.at));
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
            Order::Say(what) => {
                // That is over: what comes now is somebody else's doing.
                self.sent = None;
                self.say(what);
            }
            Order::PutAway => self.pass_on(if self.goes_by_back() { RemoteKey::Back } else { RemoteKey::Select }),
            Order::Tune { id, to, steps, list_up } => {
                tracing::info!("livetv: from {:?} to {to} in {:?}, {steps:?} steps, list up: {list_up}", self.tv().at, self.list.as_ref().map(|l| l.at));
                self.sent = Some(Sent { number: self.tv().digits.then_some(to), when: Instant::now(), from: self.said.clone() });
                let list = match (self.goes_by_back(), list_up) {
                    (false, _) => AppList::Unknown,
                    (true, false) => AppList::OpensByBack,
                    (true, true) => AppList::Up,
                };
                let answer = self.watched().and_then(|b| self.boxes()?.tune(&b.id, Tune { number: to as u32 + 1, steps, list }));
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

    /// Back opens the list of the TV app over what plays, and closes it again. So it is in iMPlayer, which an Apple TV does not
    /// name; of IPTVX it is not known.
    fn goes_by_back(&self) -> bool {
        !self.is_iptvx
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
                let from = self.way.stands(self.tv());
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
                    let old = match &self.list {
                        Some(list) if list.has_more() => WHOLE_AGAIN,
                        Some(_) => LIST_OLD,
                        None => LOOKED_FOR,
                    };
                    if self.read_at.is_some_and(|at| is_over(at, old)) {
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
            Done::Whole(Ok(list)) => self.listed(Ok(list)),
            // It is asked again when somebody looks here later.
            Done::Whole(Err(e)) => {
                tracing::info!("livetv: the channels of all groups did not come: {e}");
            }
            Done::Logos(id, logos) if id == self.list_id => self.logos = logos,
            Done::KeptLogos(id, logos) if id == self.kept_id => self.kept_logos = logos,
            Done::Logos(..) | Done::KeptLogos(..) => {}
            Done::Stranger(names, logos) => {
                if let Some(s) = self.stranger.as_mut().filter(|s| s.names == names) {
                    s.logo = logos.into_iter().flatten().next();
                }
            }
            Done::Programmes(id, ..) if id != self.guide_id => {}
            Done::Guide(id, guide) => {
                self.reading_guide = false;
                match guide {
                    // The list is another one since, and is asked for its own next.
                    _ if id != self.guide_id => {}
                    Ok(guide) if guide.knows(now()) || !self.guide.knows(now()) => self.guide = guide,
                    // The one from before still knows more.
                    Ok(_) => {}
                    Err(e) => {
                        tracing::warn!("livetv guide: {e}");
                        if matches!(e, Error::Unreachable(_)) {
                            self.guide_at = Some(old_soon(if self.guide.knows(now()) { GUIDE_AGAIN } else { GUIDE_OLD }));
                        }
                    }
                }
            }
            Done::Programmes(_, id, programmes) => {
                self.asking = self.asking.saturating_sub(1);
                match programmes {
                    Ok(programmes) => self.guide.put(&id, programmes),
                    Err(e) => {
                        tracing::debug!("livetv guide of {id}: {e}");
                        if matches!(e, Error::Unreachable(_)) {
                            self.asked.insert(id, old_soon(GUIDE_OLD));
                        }
                    }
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
        let others = [guide, bars, self.notice.as_ref().map(|n| n.1), self.way.due(self.tv()), self.again];
        others.into_iter().flatten().min().unwrap_or(at + Duration::from_secs(3600))
    }

    fn time_passes(&mut self) {
        self.notice.take_if(|n| n.1 <= Instant::now());
        if self.again.is_some_and(|at| at <= Instant::now()) {
            self.read();
        }
    }

    // What there is to see.

    /// The logo of a channel, and another for when that is not to be had. What is only called after the channel comes after the
    /// list's own, as does everything where the user wants that.
    fn logo(&self, c: &Channel, found: Option<&Logo>) -> (String, String) {
        let (address, copy) = found.map(|l| (l.address.clone(), l.or.clone())).unwrap_or_default();
        let is_first = c.logo.is_empty() || found.is_some_and(|l| l.is_own) && !self.own_logos;
        if is_first { (address, if c.logo.is_empty() { copy } else { c.logo.clone() }) } else { (c.logo.clone(), address) }
    }

    fn found(&self, i: usize) -> Option<&Logo> {
        self.logos.get(i).and_then(Option::as_ref)
    }

    fn item(&self, i: usize, c: &Channel, group: &str, found: Option<&Logo>, now: Time) -> LibraryItem {
        let (on, next) = self.guide.at(&c.guide, now);
        let (poster, poster_else) = self.logo(c, found);
        LibraryItem {
            title: c.name.clone(),
            target: target_of(group, &c.name),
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

    /// The channels the user keeps, each with what is on. One that is not in the list now has its name and its logo.
    fn favourites(&mut self, list: &Arc<Channels>, now: Time) -> Vec<LibraryItem> {
        let places = self.places(list);
        let item = |(n, f): (usize, &Favourite)| {
            let logo = self.kept_logos.get(n).and_then(Option::as_ref);
            match places.get(n).copied().flatten().and_then(|at| Some((at, list.channel_at(at)?))) {
                Some(((group, place), c)) => LibraryItem { target: f.target.clone(), genre: f.group.clone(), on: group == list.at && self.way.target(self.tv()) == Some(place), ..self.item(place, c, &f.group, logo, now) },
                None => {
                    let (poster, poster_else) = self.logo(&Channel::default(), logo);
                    LibraryItem { title: f.name.clone(), target: f.target.clone(), genre: f.group.clone(), poster, poster_else, ..Default::default() }
                }
            }
        };
        self.kept.iter().enumerate().map(item).collect()
    }

    fn media(&self, now: Time) -> Option<Media> {
        let on = self.on.as_ref()?;
        let Some(at) = on.at else {
            let (said, logo) = self.stranger.as_ref().and_then(|s| Some((&s.said, s.logo.as_ref()?)))?;
            return Some(Media { poster: logo.address.clone(), poster_else: logo.or.clone(), poster_is_logo: true, on: Some(on.spot.clone()), ..said.clone() });
        };
        let c = self.channels().get(at)?;
        let (programme, _) = self.guide.at(&c.guide, now);
        let number = format!("{} · {}", at + 1, c.name);
        let (logo, poster_else) = self.logo(c, self.found(at));
        let poster_is_logo = !logo.is_empty();
        let poster = if poster_is_logo { logo } else { on.poster.clone() };
        let media = match programme {
            Some(p) => Media { subtitle: number, position: Duration::from_secs((now - p.from).max(0) as u64), total: Duration::from_secs((p.to - p.from).max(0) as u64), ..Media::titled(&p.title) },
            None => Media { subtitle: format!("Channel {}", at + 1), ..Media::titled(&c.name) },
        };
        Some(Media { paused: on.paused, poster, poster_else, poster_is_logo, on: Some(on.spot.clone()), ..media })
    }

    /// The list with these in it: the one that is there already, where nothing in it is another.
    fn listing(&mut self, was: Option<&Library>, id: u64, heading: &str, items: Vec<LibraryItem>) -> Arc<LibraryList> {
        let known = was.map(|l| l.list.clone()).filter(|l| l.id == id && l.items == items);
        known.unwrap_or_else(|| {
            self.revision += 1;
            Arc::new(LibraryList { id, revision: self.revision, heading: heading.to_uppercase(), count: items.len().to_string(), look: Look::Channels, items })
        })
    }

    fn show(&mut self) {
        let now = now();
        let was = self.stage.borrow().clone();
        let shown = self.list.clone().filter(|_| self.browse && self.shown);
        let notice = self.notice.as_ref().map(|n| n.0.clone()).unwrap_or_default();
        let library = shown.as_ref().map(|list| {
            let items = list.channels.iter().enumerate().map(|(i, c)| self.item(i, c, &list.group, self.found(i), now)).collect();
            Library { list: self.listing(was.library.as_ref(), self.list_id, &list.group, items), focus: self.focus, notice: notice.clone(), back: false }
        });
        let favourites = shown.as_ref().filter(|_| !self.kept.is_empty()).map(|list| {
            let items = self.favourites(list, now);
            Library { list: self.listing(was.favourites.as_ref(), self.kept_id, "", items), focus: 0, notice, back: false }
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
        let next = Stage { media, library, favourites, open, ..Stage::default() };
        if next != was {
            self.stage.send_replace(next);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{server, server_saying, FakeBox};
    use crate::way::{GATHER, NUMBER_ENDS, SETTLES};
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
    async fn the_channels_the_user_keeps_come_from_all_groups_and_are_gone_to() {
        let list: String = [("News", "One"), ("News", "Two"), ("Films", "Three"), ("Films", "Four")].iter().map(|(group, n)| format!("#EXTINF:-1 tvg-id=\"{n}\" tvg-logo=\"http://x/{n}.png\" group-title=\"{group}\",US: {n}\nhttp://x/{n}\n")).collect();
        let at = now();
        let guide = format!("<tv><programme start=\"{}\" stop=\"{}\" channel=\"Four\"><title>Heat</title></programme></tv>", stamp(at - 600), stamp(at + 600));
        let (address, _) = server(vec![("/output/m3u", format!("#EXTM3U\n{list}").into_bytes()), ("/output/epg", guide.into_bytes())]).await;
        let (tv, the_box) = (LiveTv::start(&entry(&SPEC, &[(field::ADDRESS, &address)])), FakeBox::new());
        tv.links(the_box.clone());
        let stage = tv.ui().unwrap().view;
        let mut set = Set { tv, the_box, stage };
        set.tell(UiIntent::Browse(true));
        set.tell(UiIntent::Shown(true));
        set.the_box.plays(IMPLAYER, "US: One", "");
        let library = set.library(|l| on(l) == Some("1")).await;
        assert_eq!(set.stage.borrow().favourites, None, "none is kept");
        // They are kept by what the list has them as, and one that it does not have any more stays.
        let of = |id: String| Target { id, name: String::new() };
        set.tv.keep(vec![of(target_of("Films", "US: Four")), of(library.list.items[1].target.clone()), of(target_of("Gone", "US: Nine")), of("app.x".into())]);
        let kept = until(&mut set.stage, |s| s.favourites.as_ref().is_some_and(|f| !f.list.items[0].meta.is_empty())).await.favourites.unwrap();
        let told: Vec<_> = kept.list.items.iter().map(|i| (i.title.as_str(), i.genre.as_str(), i.rating.as_str(), i.meta.as_str())).collect();
        assert_eq!(told, [("US: Four", "Films", "2", "Heat"), ("US: Two", "News", "2", ""), ("US: Nine", "Gone", "", "")]);
        // One of the group that is open is gone to at once.
        let go = |target: &str| set.tv.activate(target).unwrap().send(Activate).unwrap();
        go(&library.list.items[1].target);
        assert_eq!(set.tuned().await, [(2, Some(1))]);
        // For another the user is told which to open.
        for (target, says) in [(target_of("Films", "US: Four"), "Open Films on the TV first"), (target_of("Gone", "US: Nine"), "It is not in the list any more")] {
            go(&target);
            until(&mut set.stage.clone(), |s| s.favourites.as_ref().is_some_and(|f| f.notice == says)).await;
        }
        assert!(set.the_box.tuned().is_empty() && set.tv.activate("app.x").is_none());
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
        assert_eq!(*set.the_box.pressed.lock().unwrap(), [RemoteKey::Back], "the app's list goes, though nobody looks at the remote");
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
        for (app, digits, pressed) in [("", false, vec![RemoteKey::Back]), (IPTVX, false, vec![RemoteKey::Select]), ("", true, vec![])] {
            let mut set = set().await;
            set.the_box.digits.store(digits, std::sync::atomic::Ordering::Relaxed);
            set.tell(UiIntent::Shown(true));
            set.the_box.plays(app, "US: Two", "");
            until(&mut set.stage, |s| s.media.is_some()).await;
            set.key(RemoteKey::ChannelUp);
            assert_eq!(set.tuned().await, [(3, Some(1))]);
            let list = if app == IPTVX { AppList::Unknown } else { AppList::OpensByBack };
            assert_eq!(*set.the_box.list.lock().unwrap(), Some(list));
            assert!(set.the_box.pressed.lock().unwrap().is_empty(), "not before the channel is there");
            set.the_box.plays(app, "US: Three", "");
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
            // One that is in no list has its logo all the same, whichever of the two names is the channel's.
            for (title, subtitle) in [("US: HARBOUR", ""), ("A film", "US: HARBOUR")] {
                the_box.plays(IMPLAYER, title, subtitle);
                let media = until(&mut ui.view.clone(), |s| s.media.as_ref().is_some_and(|m| m.title == title)).await.media.unwrap();
                assert_eq!((media.subtitle.as_str(), media.poster, media.poster_is_logo), (subtitle, format!("{at}/united-states/harbour-us.png"), true));
            }
            the_box.plays(IMPLAYER, "US: Nobody knows it here", "");
            until(&mut ui.view.clone(), |s| s.media.is_none()).await;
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
    fn a_guide_is_read_again_before_its_hours_are_over_even_if_one_channel_is_on_all_night() {
        let ago = |hours: u64| SystemTime::now().checked_sub(Duration::from_secs(hours * 3600));
        assert!(is_to_be_read(None, false) && is_to_be_read(ago(7), true) && is_to_be_read(ago(1), false));
        assert!(!is_to_be_read(ago(5), true) && !is_to_be_read(ago(0), false));
        // One that did not come is asked for again, though not at once.
        for (old, knows) in [(GUIDE_AGAIN, true), (GUIDE_OLD, false)] {
            assert!(!is_to_be_read(Some(old_soon(old)), knows) && is_to_be_read(Some(old_soon(old) - 2 * LOOKED_FOR), knows));
        }
    }

    #[tokio::test]
    async fn a_list_that_did_not_come_is_asked_for_again() {
        let (address, asked) = server_saying(vec![("/", 503, Vec::new())]).await;
        let tv = LiveTv::start(&entry(&SPEC, &[(field::ADDRESS, &format!("{address}/list"))]));
        until(&mut tv.status(), |s| s.health == Health::Down).await;
        let before = asked.lock().unwrap().len();
        tokio::time::sleep(RETRY + Duration::from_secs(1)).await;
        assert!(asked.lock().unwrap().len() > before);
    }

    #[test]
    fn what_is_wrong_is_said_and_a_refused_login_is_not_tried_again_soon() {
        let said = |e: &Error| (status_of(e).health, status_of(e).detail);
        assert_eq!(said(&Error::SignedOut), (Health::NotSetUp, "Wrong name or password".into()));
        assert_eq!(said(&Error::Refused { status: 403, said: "x".into() }), (Health::Down, "The server does not let the remote in (403)".into()));
        assert_eq!(said(&Error::Refused { status: 502, said: "The server answered 502".into() }).1, "The server answered 502");
        assert_eq!((again_in(&Error::SignedOut, 0), again_in(&Error::Unreachable(String::new()), 0), again_in(&Error::Unreachable(String::new()), 9)), (RETRY_LOGIN, RETRY, RETRY_AT_MOST));
    }

    /// A list with three groups. The middle one has a channel that is in the last too, at another place.
    fn three_groups() -> String {
        let of = |group: &str, names: &[&str]| names.iter().map(|n| format!("#EXTINF:-1 tvg-logo=\"http://x/{n}.png\" group-title=\"{group}\",{n}\nhttp://x/{n}\n")).collect::<String>();
        format!("#EXTM3U\n{}{}{}", of("Films", &["One", "Two", "Three"]), of("Sport", &["Rowing", "Golf", "Both"]), of("News", &["Both", "Weather", "Seven"]))
    }

    async fn watching(address: &str, more: &[(&'static str, &str)]) -> Set {
        let entry = entry(&SPEC, &[&[(field::ADDRESS, address)], more].concat());
        let (tv, the_box) = (LiveTv::start(&entry), FakeBox::new());
        tv.links(the_box.clone());
        let stage = tv.ui().unwrap().view;
        let set = Set { tv, the_box, stage };
        set.tell(UiIntent::Browse(true));
        set.tell(UiIntent::Shown(true));
        set
    }

    /// So does iMPlayer on an Apple TV, which does not name it, and still takes the app before it to be in front.
    #[tokio::test]
    async fn an_app_that_is_not_named_is_known_by_the_channel_of_any_group() {
        let (address, _) = server(vec![("/list", three_groups().into())]).await;
        for front in [None, Some("org.siloserver.silo"), Some("com.hzapps.implayer-apple")] {
            let mut set = watching(&format!("{address}/list"), &[]).await;
            set.the_box.digits.store(false, std::sync::atomic::Ordering::Relaxed);
            assert_eq!(set.library(|_| true).await.list.heading, "FILMS");
            set.the_box.plays_behind(front, "Golf", Duration::ZERO);
            let there = set.library(|l| l.list.heading == "SPORT").await;
            assert_eq!(on(&there), Some("2"), "{front:?}");
            let media = until(&mut set.stage, |s| s.media.is_some()).await.media.unwrap();
            assert_eq!((media.title.as_str(), media.poster.as_str(), media.poster_is_logo), ("Golf", "http://x/Golf.png", true));
            // And from there it can be led on.
            set.tell(UiIntent::Focus(0));
            set.tell(UiIntent::Select);
            assert_eq!(set.tuned().await, [(1, Some(-1))]);
        }
        // A song may be called as a channel is. It has an end, and is none.
        let mut set = watching(&format!("{address}/list"), &[]).await;
        set.library(|_| true).await;
        for (front, title, total) in [(Some("com.spotify.client"), "Golf", 200), (None, "What nobody knows", 0), (Some("org.siloserver.silo"), "What nobody knows", 0)] {
            set.the_box.plays_behind(front, title, Duration::from_secs(total));
            tokio::time::sleep(Duration::from_millis(100)).await;
            assert!(set.stage.borrow().media.is_none(), "{front:?} {title}");
            assert_eq!(set.library(|_| true).await.list.heading, "FILMS");
        }
    }

    #[tokio::test]
    async fn the_list_goes_to_the_group_the_app_plays_from() {
        let (address, _) = server(vec![("/list", three_groups().into())]).await;
        let address = format!("{address}/list");
        let mut set = watching(&address, &[]).await;
        assert_eq!(set.library(|_| true).await.list.heading, "FILMS", "nothing plays yet");
        set.the_box.plays(IMPLAYER, "Golf", "");
        let there = set.library(|l| l.list.heading == "SPORT").await;
        assert_eq!((on(&there), there.focus, there.list.items.len(), there.notice.as_str()), (Some("2"), 1, 3, ""));
        let media = until(&mut set.stage, |s| s.media.is_some()).await.media.unwrap();
        assert_eq!((media.title.as_str(), media.subtitle.as_str(), media.poster.as_str()), ("Golf", "Channel 2", "http://x/Golf.png"), "Now Playing has its logo and its number");
        assert_eq!(*set.tv.renewed().unwrap().borrow(), [(field::LAST, "Sport".to_string())]);
        // A channel of the group that is open stays in that, wherever else it is, and one nobody knows changes nothing.
        set.the_box.plays(IMPLAYER, "Both", "");
        assert_eq!(set.library(|l| on(l) == Some("3")).await.list.heading, "SPORT");
        set.the_box.plays(IMPLAYER, "What nobody knows", "");
        assert_eq!(set.library(|l| on(l).is_none()).await.list.heading, "SPORT");
        // TiviMate names the programme first.
        set.the_box.plays("ar.tvplayer.tv", "A film", "three");
        assert_eq!(on(&set.library(|l| l.list.heading == "FILMS").await), Some("3"));
        set.the_box.plays("com.netflix.ninja", "Golf", "");
        until(&mut set.stage, |s| s.media.is_none()).await;
        assert_eq!(set.library(|_| true).await.list.heading, "FILMS", "that is no TV app");

        let mut next = watching(&address, &[(field::LAST, "News")]).await;
        assert_eq!(next.library(|_| true).await.list.heading, "NEWS", "it begins where it was");
        let mut picked = watching(&address, &[(field::GROUP, "Sport"), (field::LAST, "News")]).await;
        picked.the_box.plays(IMPLAYER, "Weather", "");
        until(&mut picked.tv.status(), |s| s.health == Health::Up).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(picked.library(|_| true).await.list.heading, "SPORT", "one that was picked stays");
    }

    #[tokio::test]
    async fn a_number_that_leads_to_another_group_tells_which_is_open() {
        let (address, _) = server(vec![("/list", three_groups().into())]).await;
        let mut set = watching(&format!("{address}/list"), &[]).await;
        set.the_box.plays(IMPLAYER, "Two", "");
        set.library(|l| on(l) == Some("2")).await;
        // The first is another channel where the app is: Both is there in News, and the third in Sport.
        set.tell(UiIntent::Focus(0));
        set.tell(UiIntent::Select);
        assert_eq!(set.tuned().await, [(1, Some(-1))]);
        tokio::time::sleep(NUMBER_TAKES).await;
        set.the_box.plays(IMPLAYER, "Both", "");
        let there = set.library(|l| l.list.heading != "FILMS").await;
        assert_eq!((there.list.heading.as_str(), on(&there), there.notice.as_str()), ("NEWS", Some("1"), "The TV app has News open"));
        // Both is in this group too, but the third is that of Sport.
        set.tell(UiIntent::Focus(2));
        set.tell(UiIntent::Select);
        assert_eq!(set.tuned().await, [(3, Some(2))]);
        tokio::time::sleep(NUMBER_TAKES + SETTLES).await;
        set.the_box.plays(IMPLAYER, "Weather", "");
        set.library(|l| on(l) == Some("2")).await;
        set.tell(UiIntent::Focus(2));
        set.tell(UiIntent::Select);
        set.tuned().await;
        tokio::time::sleep(NUMBER_TAKES + SETTLES).await;
        set.the_box.plays(IMPLAYER, "Both", "");
        let there = set.library(|l| l.list.heading == "SPORT").await;
        assert_eq!((on(&there), there.notice.as_str()), (Some("3"), "The TV app has Sport open"));
        // A number that is none of a group here, as with the app's own favourites, says nothing of that.
        set.tell(UiIntent::Focus(0));
        set.tell(UiIntent::Select);
        set.tuned().await;
        tokio::time::sleep(NUMBER_TAKES + SETTLES).await;
        set.the_box.plays(IMPLAYER, "Three", "");
        assert_eq!(set.library(|l| l.list.heading == "FILMS").await.notice, ELSEWHERE);
    }

    #[tokio::test]
    async fn a_box_that_is_led_by_steps_tells_no_group_by_its_place() {
        let (address, _) = server(vec![("/list", three_groups().into())]).await;
        let mut set = watching(&format!("{address}/list"), &[]).await;
        set.the_box.digits.store(false, std::sync::atomic::Ordering::Relaxed);
        set.the_box.plays("com.hzapps.implayer-apple", "Two", "");
        set.library(|l| on(l) == Some("2")).await;
        set.tell(UiIntent::Focus(0));
        set.tell(UiIntent::Select);
        set.tuned().await;
        tokio::time::sleep(NUMBER_TAKES).await;
        set.the_box.plays("com.hzapps.implayer-apple", "Both", "");
        let there = set.library(|l| l.list.heading != "FILMS").await;
        assert_eq!((there.list.heading.as_str(), on(&there)), ("SPORT", Some("3")), "the first that has it, not the one with it in that place");
        assert_eq!(there.notice, ELSEWHERE, "though not where it was sent");
        // What the user does at the TV itself is no news to them.
        set.the_box.plays("com.hzapps.implayer-apple", "Three", "");
        set.library(|l| l.list.heading == "FILMS").await;
        set.the_box.plays("com.hzapps.implayer-apple", "Golf", "");
        assert_eq!(set.library(|l| l.list.heading == "SPORT").await.notice, ELSEWHERE, "that is still the one from before");
    }

    #[tokio::test]
    async fn what_the_tv_says_before_it_can_be_there_does_not_use_up_the_number() {
        let (address, _) = server(vec![("/list", three_groups().into())]).await;
        let mut set = watching(&format!("{address}/list"), &[]).await;
        set.the_box.plays(IMPLAYER, "Two", "");
        set.library(|l| on(l) == Some("2")).await;
        set.tell(UiIntent::Focus(0));
        set.tell(UiIntent::Select);
        set.tuned().await;
        // It was still on its way to this one, and says so twice.
        set.the_box.plays(IMPLAYER, "Three", "");
        tokio::time::sleep(NUMBER_TAKES + SETTLES).await;
        set.the_box.stage.send_modify(|s| s.media.as_mut().unwrap().paused = true);
        tokio::time::sleep(SETTLES).await;
        set.the_box.plays(IMPLAYER, "Both", "");
        let there = set.library(|l| l.list.heading != "FILMS").await;
        assert_eq!((there.list.heading.as_str(), on(&there), there.notice.as_str()), ("NEWS", Some("1"), "The TV app has News open"));
    }

    #[tokio::test]
    async fn what_is_on_is_not_taken_for_a_channel_where_the_app_names_both() {
        let (address, _) = server(vec![("/list", three_groups().into())]).await;
        let mut set = watching(&format!("{address}/list"), &[]).await;
        // Weather is a programme here, on a channel of another group than the channel Weather.
        set.the_box.plays(TIVIMATE, "Weather", "Golf");
        let there = set.library(|l| l.list.heading != "FILMS").await;
        assert_eq!((there.list.heading.as_str(), on(&there)), ("SPORT", Some("2")));
        set.the_box.plays(TIVIMATE, "Rowing", "Golf");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(on(&set.library(|_| true).await), Some("2"), "nor within a group");
        set.the_box.plays(TIVIMATE, "Rowing", "Weather");
        assert_eq!(on(&set.library(|l| l.list.heading == "NEWS").await), Some("2"), "though that is a channel of the group it leaves");
        set.the_box.plays(TIVIMATE, "Seven", "One in no list");
        assert_eq!(set.library(|l| on(l).is_none()).await.list.heading, "NEWS");
    }

    #[tokio::test]
    async fn no_second_guide_is_read_beside_one_that_is_on_its_way() {
        let list: String = (0..2).flat_map(|g| (0..5100).map(move |n| format!("#EXTINF:-1 tvg-id=\"{g}-{n}\" group-title=\"Group {g}\",Channel {g}-{n}\nhttp://x/{g}/{n}\n"))).collect();
        let at = now();
        let guide = format!("<tv><programme start=\"{}\" stop=\"{}\" channel=\"1-0\"><title>The Open</title></programme></tv>", stamp(at - 600), stamp(at + 1200));
        let (address, asked) = crate::testing::slow_server(vec![("/output/m3u", list.into()), ("/output/epg", guide.into_bytes())], "/output/epg", Duration::from_millis(400)).await;
        let mut set = watching(&address, &[]).await;
        set.library(|l| l.list.heading == "GROUP 0").await;
        let guides = || asked.lock().unwrap().iter().filter(|path| path.starts_with("/output/epg")).count();
        for (channel, heading) in [("Channel 1-0", "GROUP 1"), ("Channel 0-0", "GROUP 0"), ("Channel 1-0", "GROUP 1")] {
            set.the_box.plays(IMPLAYER, channel, "");
            set.library(|l| l.list.heading == heading).await;
        }
        assert_eq!(guides(), 1, "one at a time, however often it goes elsewhere");
        set.library(|l| l.list.items[0].meta == "The Open").await;
        assert_eq!(guides(), 2, "and then that of the group it is at");
    }

    #[tokio::test]
    async fn one_guide_is_read_for_all_groups() {
        let at = now();
        let show = |channel: &str, title: &str| format!("<programme start=\"{}\" stop=\"{}\" channel=\"{channel}\"><title>{title}</title></programme>", stamp(at - 600), stamp(at + 1200));
        let guide = format!("<tv>{}{}</tv>", show("Two", "Rain Man"), show("Golf", "The Open"));
        let list = three_groups().replace("tvg-logo=\"http://x/Two.png\"", "tvg-id=\"Two\"").replace("tvg-logo=\"http://x/Golf.png\"", "tvg-id=\"Golf\"");
        let (address, asked) = server(vec![("/output/m3u", list.into()), ("/output/epg", guide.into_bytes())]).await;
        let mut set = watching(&address, &[]).await;
        set.library(|l| l.list.items[1].meta == "Rain Man").await;
        set.the_box.plays(IMPLAYER, "Golf", "");
        set.library(|l| l.list.heading == "SPORT" && l.list.items[1].meta == "The Open").await;
        set.the_box.plays(IMPLAYER, "Two", "");
        set.library(|l| l.list.heading == "FILMS" && l.list.items[1].meta == "Rain Man").await;
        assert_eq!(asked.lock().unwrap().iter().filter(|path| path.starts_with("/output/epg")).count(), 1);
    }

    #[tokio::test]
    async fn a_servers_first_group_is_there_at_once_and_the_others_when_they_come() {
        const ME: &str = "/player_api.php?username=me&password=secret";
        let of = |more: &str| -> &'static str { Box::leak(format!("{ME}{more}").into_boxed_str()) };
        let groups = br#"[{"category_id":"4","category_name":"Films"},{"category_id":"5","category_name":"US| SPORTS "}]"#;
        let all = br#"[{"name":"One","stream_id":11,"category_id":"4"},{"name":"Rowing","stream_id":21,"category_id":"5"}]"#;
        for (status, heading, playing) in [(200, "US| SPORTS", Some("1")), (500, "FILMS", None)] {
            let (address, _) = crate::testing::server_saying(vec![
                (of("&action=get_live_categories"), 200, groups.to_vec()),
                (of("&action=get_live_streams&category_id=4"), 200, br#"[{"name":"One","stream_id":11}]"#.to_vec()),
                (of("&action=get_live_streams"), status, all.to_vec()),
                (of("&action=get_short_epg"), 200, b"{}".to_vec()),
                (of(""), 200, br#"{"user_info":{"auth":1}}"#.to_vec()),
            ])
            .await;
            for is_named in [true, false] {
                let mut set = watching(&address, &[(field::USER, "me"), (field::PASSWORD, "secret")]).await;
                // It may play already as the first group comes.
                if is_named { set.the_box.plays(IMPLAYER, "Rowing", "") } else { set.the_box.plays_behind(Some("org.siloserver.silo"), "Rowing", Duration::ZERO) }
                set.library(|_| true).await;
                tokio::time::sleep(Duration::from_millis(300)).await;
                let there = set.library(|l| l.list.heading == heading).await;
                assert_eq!((on(&there), set.tv.status().borrow().health), (playing, Health::Up), "{is_named}");
                // As the setup keeps it, or it would be saved over and over.
                let kept = set.tv.renewed().unwrap().borrow().clone();
                assert_eq!(kept, if status == 200 { vec![(field::LAST, "US| SPORTS".to_string())] } else { Vec::new() });
            }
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
        let nobody = LiveTv::start(&entry(&SPEC, &[(field::ADDRESS, "http://127.0.0.1:1")]));
        assert_eq!(until(&mut nobody.status(), |s| s.health != Health::Connecting).await.detail, "Nothing answers at port 1");
    }
}
