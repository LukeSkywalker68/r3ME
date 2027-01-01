//! The running connection to port 23: connects (and reconnects, backing off), asks how everything is, takes in what the
//! receiver says, and sends it what is asked for, one line at a time and no faster than it can take them.

use crate::endpoint::Endpoint;
use crate::inputs::{self, Input};
use crate::message::{parse, Message};
use crate::state::{Brand, Link, State, Track};
use crate::web::{self, Found};
use r3cui_sdk::api::RemoteKey;
use r3cui_sdk::ws::Backoff;
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;
use tokio::time::Instant;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
/// From one attempt to the next, however much is pressed meanwhile.
const AT_LEAST: Duration = Duration::from_millis(500);
/// What to ask a receiver when it is first there: `?` is the protocol's question mark.
const QUESTIONS: [&str; 9] = ["ZM?", "PW?", "SI?", "MV?", "MU?", "SSVCTZMALIM ?", "MNMEN?", "MS?", "SPPR ?"];
/// And again once it has come on: in standby it answers for little more than its power.
const QUESTIONS_ON: [&str; 7] = ["SI?", "MV?", "MU?", "SSVCTZMALIM ?", "MNMEN?", "MS?", "SPPR ?"];
const THERE: &str = "PW?";
/// Asks for the network player's screen.
const SCREEN: &str = "NSE";
/// What the first line of that screen begins with while something plays; else it is a menu.
const NOW_PLAYING: &str = "Now Playing";
/// The longest line taken: the player's are 96 characters.
const LONGEST: usize = 4096;
/// A volume that was told is taken to be true for as long as the receiver is heard at least this often.
const VOLUME_HOLDS: Duration = Duration::from_secs(40);
/// The most presses that wait their turn.
const WAITING: usize = 8;
pub(crate) const TOP: i32 = 98;

/// Something to ask of the receiver.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Order {
    /// By as little as the receiver does it, which is half a decibel.
    VolumeUp,
    VolumeDown,
    /// By a whole one. It is not told a level for that: the one last heard may be from before the remote slept, and the volume
    /// would jump.
    Louder,
    Quieter,
    /// 0 to 98.
    Volume(i32),
    Mute(bool),
    Power(bool),
    /// An input, by its name. It switches the receiver on first when it is off.
    Input(String),
    Key(RemoteKey),
    /// A line of the protocol, as it is.
    Say(String),
}

type Orders = mpsc::UnboundedReceiver<(Instant, Order)>;

/// Follows a receiver and takes orders for it. Cheap to clone; the connection ends when the last clone is dropped.
#[derive(Clone)]
pub struct Receiver {
    state: watch::Receiver<State>,
    orders: mpsc::UnboundedSender<(Instant, Order)>,
    looked_at: Arc<watch::Sender<bool>>,
}

/// Starts following the receiver on the current tokio runtime. It connects in the background and keeps doing so.
pub fn connect(endpoint: impl Into<Endpoint>) -> Receiver {
    let (state_tx, state) = watch::channel(State::default());
    let (orders, queued) = mpsc::unbounded_channel();
    let (looked_at, looking) = watch::channel(false);
    tokio::spawn(run(endpoint.into(), state_tx, queued, looking));
    Receiver { state, orders, looked_at: Arc::new(looked_at) }
}

impl Receiver {
    pub fn state(&self) -> State {
        self.state.borrow().clone()
    }

    pub fn watch(&self) -> watch::Receiver<State> {
        self.state.clone()
    }

    /// Asks for something. What cannot be sent within a moment is dropped: a press that arrives late is a wrong one.
    pub fn order(&self, order: Order) {
        let _ = self.orders.send((Instant::now(), order));
    }

    /// Whether anyone looks at what the network player plays: it is only asked while so.
    pub fn look(&self, looking: bool) {
        self.looked_at.send_if_modified(|l| std::mem::replace(l, looking) != looking);
    }
}

/// Why a connection ended, or never was.
#[derive(Debug, PartialEq, Eq)]
enum End {
    /// Nobody holds the receiver any more.
    Dropped,
    Refused,
    /// It went away, or never answered.
    Lost(&'static str),
}

async fn run(at: Endpoint, state: watch::Sender<State>, mut orders: Orders, mut looking: watch::Receiver<bool>) {
    let mut backoff = Backoff::new();
    let mut early = VecDeque::new();
    loop {
        backoff.begin_attempt();
        let started = Instant::now();
        let shown = *looking.borrow_and_update();
        let ended = match dial(&at).await {
            Ok(stream) => Session::new(&at, &state, shown).serve(stream, &mut orders, &mut looking, &mut early).await,
            Err(end) => end,
        };
        if ended == End::Dropped {
            return;
        }
        backoff.connection_ended(started.elapsed());
        tracing::debug!(host = %at.host, "denon connection ended: {ended:?}");
        state.send_modify(|s| {
            s.link = if ended == End::Refused { Link::Refused } else { Link::Down };
            (s.track, s.menu) = (None, false);
        });
        tokio::select! {
            () = tokio::time::sleep(backoff.delay()) => {}
            // Something is wanted of it, most likely because the remote has just woken: try at once.
            order = orders.recv() => match order {
                Some(order) => {
                    early.retain(|(asked, _): &(Instant, Order)| asked.elapsed() < at.pace.fresh);
                    early.push_back(order);
                    tokio::time::sleep_until(started + AT_LEAST).await;
                }
                None => return,
            },
        }
    }
}

async fn dial(at: &Endpoint) -> Result<TcpStream, End> {
    let stream = match tokio::time::timeout(CONNECT_TIMEOUT, TcpStream::connect((at.host.as_str(), at.control_port))).await {
        Ok(Ok(stream)) => stream,
        Ok(Err(e)) if e.kind() == std::io::ErrorKind::ConnectionRefused => return Err(End::Refused),
        Ok(Err(e)) => {
            tracing::debug!(host = %at.host, "denon: {e}");
            return Err(End::Lost("cannot be reached"));
        }
        Err(_) => return Err(End::Lost("does not answer")),
    };
    let _ = stream.set_nodelay(true);
    Ok(stream)
}

/// The network player's screen, as its lines come in.
#[derive(Default)]
struct Screen {
    plays: bool,
    title: String,
    artist: String,
    album: String,
}

/// A list of the inputs under way over port 23, for a receiver whose web server does not name them.
struct Listing {
    inputs: Vec<Input>,
    hidden: Vec<String>,
    named_all: bool,
    until: Instant,
}

/// An input picked while the receiver was off.
struct Picked {
    code: String,
    /// Not switched to any more after this.
    until: Instant,
    /// Once it has come on: when it takes the input.
    ready: Option<Instant>,
}

/// One connection's life.
struct Session<'a> {
    at: &'a Endpoint,
    state: &'a watch::Sender<State>,
    looking: bool,
    questions: VecDeque<String>,
    presses: VecDeque<(Instant, String)>,
    /// When the next line may go out.
    send_from: Instant,
    began: Instant,
    answered: bool,
    heard: Instant,
    heard_at: SystemTime,
    volume_told: bool,
    /// It was asked whether it is there, since it was last heard.
    asked: bool,
    /// The first press it has met with silence so far.
    pressed: Option<Instant>,
    power: Option<bool>,
    /// Never said by a receiver with one zone: that has only its power.
    main_zone: Option<bool>,
    picked: Option<Picked>,
    refresh: Option<Instant>,
    screen: Screen,
    screen_whole: Option<Instant>,
    next_look: Option<Instant>,
    /// The cover shown was fetched right as its track began, when the receiver may have had the last one's still.
    first_cover: bool,
    /// The web server that answered.
    web: Option<u16>,
    reading: Option<JoinHandle<Option<Found>>>,
    listing: Option<Listing>,
    read_again: Option<Instant>,
}

impl<'a> Session<'a> {
    fn new(at: &'a Endpoint, state: &'a watch::Sender<State>, looking: bool) -> Self {
        let now = Instant::now();
        Self {
            at,
            state,
            looking,
            questions: QUESTIONS.map(String::from).into(),
            presses: VecDeque::new(),
            send_from: now,
            began: now,
            answered: false,
            heard: now,
            asked: false,
            pressed: None,
            power: None,
            main_zone: None,
            heard_at: SystemTime::now(),
            volume_told: false,
            picked: None,
            refresh: None,
            screen: Screen::default(),
            screen_whole: None,
            next_look: None,
            first_cover: false,
            web: None,
            reading: None,
            listing: None,
            read_again: Some(now),
        }
    }

    async fn serve(mut self, stream: TcpStream, orders: &mut Orders, looking: &mut watch::Receiver<bool>, early: &mut VecDeque<(Instant, Order)>) -> End {
        let (mut read, mut write) = stream.into_split();
        let (mut chunk, mut heard) = ([0u8; 1024], Vec::new());
        early.drain(..).for_each(|(at, order)| self.obey(at, order));
        loop {
            if let Some(why) = self.due(Instant::now()) {
                return End::Lost(why);
            }
            let to_say = !self.presses.is_empty() || !self.questions.is_empty();
            let next = self.next_due();
            tokio::select! {
                got = read.read(&mut chunk) => match got {
                    Ok(0) | Err(_) if !self.answered => return End::Refused,
                    Ok(0) | Err(_) => return End::Lost("it hung up"),
                    Ok(n) => {
                        heard.extend_from_slice(&chunk[..n]);
                        while let Some(end) = heard.iter().position(|b| *b == b'\r') {
                            let line = String::from_utf8_lossy(&heard[..end]).trim_start_matches('\n').to_string();
                            heard.drain(..=end);
                            self.hear(&line);
                        }
                        if heard.len() > LONGEST {
                            return End::Lost("it does not speak the protocol");
                        }
                    }
                },
                () = tokio::time::sleep_until(self.send_from), if to_say => {
                    if let Some(line) = self.next_line() {
                        if write.write_all(format!("{line}\r").as_bytes()).await.is_err() {
                            return End::Lost("it hung up");
                        }
                    }
                }
                order = orders.recv() => match order {
                    Some((at, order)) => self.obey(at, order),
                    None => return End::Dropped,
                },
                Ok(()) = looking.changed() => {
                    self.looking = *looking.borrow_and_update();
                    self.look_from(Instant::now());
                }
                found = async { self.reading.as_mut().expect("checked").await }, if self.reading.is_some() => {
                    self.reading = None;
                    self.read(found.ok().flatten());
                }
                () = tokio::time::sleep_until(next) => {}
            }
        }
    }

    fn now(&self) -> State {
        self.state.borrow().clone()
    }

    /// Changes what is shown; nobody hears of a change that is none.
    fn set(&self, change: impl FnOnce(&mut State)) {
        self.state.send_if_modified(|s| {
            let before = s.clone();
            change(s);
            *s != before
        });
    }

    fn ask(&mut self, question: &str) {
        if !self.questions.iter().any(|q| q == question) {
            self.questions.push_back(question.to_string());
        }
    }

    /// The next line to send: a press before a question, and none that has waited too long.
    fn next_line(&mut self) -> Option<String> {
        let now = Instant::now();
        let press = std::iter::from_fn(|| self.presses.pop_front()).find(|(at, _)| now - *at < self.at.pace.fresh);
        let line = match press {
            Some((_, line)) => {
                self.pressed.get_or_insert(now);
                line
            }
            None => self.questions.pop_front()?,
        };
        self.send_from = now + self.at.pace.gap;
        Some(line)
    }

    fn press(&mut self, at: Instant, line: impl Into<String>) {
        let line = line.into();
        // A level still waiting is overtaken by the next one.
        if let Some(waiting) = self.presses.iter_mut().filter(|_| is_level(&line)).find(|(_, w)| is_level(w)) {
            *waiting = (at, line);
            return;
        }
        if self.presses.len() == WAITING {
            self.presses.pop_front();
        }
        self.presses.push_back((at, line));
    }

    fn obey(&mut self, at: Instant, order: Order) {
        if at.elapsed() > self.at.pace.fresh {
            return;
        }
        match order {
            Order::VolumeUp => self.press(at, "MVUP"),
            Order::VolumeDown => self.press(at, "MVDOWN"),
            Order::Louder => (0..2).for_each(|_| self.press(at, "MVUP")),
            Order::Quieter => (0..2).for_each(|_| self.press(at, "MVDOWN")),
            // From a volume that was true before the remote slept, a touch of the slider would jump.
            Order::Volume(_) if !self.knows_volume() => self.ask("MV?"),
            Order::Volume(level) => {
                let top = self.now().limit.unwrap_or(TOP);
                self.press(at, format!("MV{:02}", level.clamp(0, top)));
            }
            Order::Mute(on) => self.press(at, if on { "MUON" } else { "MUOFF" }),
            Order::Power(on) => {
                self.picked = None;
                self.switch(at, on);
            }
            Order::Input(name) => self.pick(at, &name),
            Order::Key(key) => self.key(at, key),
            Order::Say(line) => self.press(at, line),
        }
    }

    /// The volume was told on this connection, and the receiver has been heard since the remote last slept. Each change is told
    /// at once, and it is asked something when it is quiet for long. By the clock on the wall, as the other one sleeps too.
    fn knows_volume(&self) -> bool {
        self.volume_told && self.heard_at.elapsed().is_ok_and(|ago| ago < VOLUME_HOLDS)
    }

    fn switch(&mut self, at: Instant, on: bool) {
        let one_zone = self.answered && self.main_zone.is_none();
        self.press(at, match (one_zone, on) {
            (false, true) => "ZMON",
            (false, false) => "ZMOFF",
            (true, true) => "PWON",
            (true, false) => "PWSTANDBY",
        });
    }

    fn pick(&mut self, at: Instant, name: &str) {
        let s = self.now();
        let Some(code) = s.inputs.iter().filter(|i| i.name == name).max_by_key(|i| i.used).map(|i| i.code.clone()) else {
            tracing::warn!("denon: no input is called {name}");
            return;
        };
        if s.on == Some(false) {
            // It takes the input only a moment after it has come on.
            self.picked = Some(Picked { code, until: Instant::now() + self.at.pace.come_on, ready: None });
            self.switch(at, true);
        } else {
            self.press(at, format!("SI{code}"));
        }
    }

    fn key(&mut self, at: Instant, key: RemoteKey) {
        let s = self.now();
        let own = |denon: &'static str, marantz: &'static str| if s.brand == Brand::Marantz { marantz } else { denon };
        let line = match key {
            RemoteKey::Up => "MNCUP",
            RemoteKey::Down => "MNCDN",
            RemoteKey::Left => "MNCLT",
            RemoteKey::Right => "MNCRT",
            RemoteKey::Select => "MNENT",
            RemoteKey::Back => "MNRTN",
            // The receiver has no home of its own: its option menu, for what is on now.
            RemoteKey::Home => "MNOPT",
            RemoteKey::Menu => {
                self.set(|s| s.menu = !s.menu);
                if s.menu { "MNMEN OFF" } else { "MNMEN ON" }
            }
            RemoteKey::ChannelUp => own("RCKSK0410945", "RCRC52708105"),
            RemoteKey::ChannelDown => own("RCKSK0410946", "RCRC52708005"),
            RemoteKey::PlayPause => {
                self.set(|s| s.paused = !s.paused);
                own("RCKSK0410992", if s.paused { "NS9A" } else { "NS9B" })
            }
            RemoteKey::Stop => own("RCKSK0410993", "NS9C"),
            RemoteKey::Previous | RemoteKey::Next => {
                let on = key == RemoteKey::Next;
                match self.web.filter(|_| s.brand == Brand::Marantz) {
                    Some(port) => {
                        self.skip(port, on);
                        return;
                    }
                    None => own(if on { "RCKSK0470776" } else { "RCKSK0470777" }, if on { "NS9D" } else { "NS9E" }),
                }
            }
            RemoteKey::Record => return,
        };
        self.press(at, line);
    }

    /// A Marantz skips tracks on its web page.
    fn skip(&self, port: u16, on: bool) {
        let at = self.at.clone();
        tokio::task::spawn_blocking(move || {
            if let Err(e) = web::skip(&at, port, on) {
                tracing::warn!("denon: skipping a track: {e}");
            }
        });
    }

    fn hear(&mut self, line: &str) {
        if line.is_empty() {
            return;
        }
        let now = Instant::now();
        (self.heard, self.asked, self.pressed) = (now, false, None);
        self.heard_at = SystemTime::now();
        if !self.answered {
            self.answered = true;
            self.set(|s| s.link = Link::Up);
        }
        match parse(line) {
            Message::Power(on) => {
                self.power = Some(on);
                if !on && self.main_zone.is_some() {
                    self.main_zone = Some(false);
                }
                self.switched(now);
            }
            Message::MainZone(on) => {
                self.main_zone = Some(on);
                if on {
                    self.power = Some(true);
                }
                self.switched(now);
            }
            Message::Volume(level) => {
                self.volume_told = true;
                self.set(|s| s.volume = Some(level));
            }
            Message::Limit(limit) => self.set(|s| s.limit = limit),
            Message::Muted(muted) => self.set(|s| s.muted = muted),
            Message::Menu(menu) => self.set(|s| s.menu = menu),
            Message::Sound(sound) => self.set(|s| s.sound = sound.into()),
            Message::Preset(preset) => self.set(|s| s.preset = Some(preset)),
            Message::Input(code) => {
                if self.now().input.as_deref() != Some(code) {
                    self.set(|s| (s.input, s.track, s.paused) = (Some(code.to_string()), None, false));
                    self.look_from(now);
                }
            }
            Message::Named { code, name } => match &mut self.listing {
                Some(l) => {
                    l.until = now + self.at.pace.list;
                    l.inputs.push(Input { code: code.into(), name: name.into(), used: true });
                }
                None => self.renamed(now, |i| i.code == code, |i| i.name = name.into()),
            },
            Message::NamedEnd => {
                if let Some(l) = &mut self.listing {
                    l.named_all = true;
                }
            }
            Message::Used { code, used } => match &mut self.listing {
                Some(l) => {
                    l.until = now + self.at.pace.list;
                    if !used {
                        l.hidden.push(code.into());
                    }
                }
                None => self.renamed(now, |i| i.code == code, |i| i.used = used),
            },
            // The hidden ones are asked for last.
            Message::UsedEnd => self.listed(),
            Message::Screen { line, text } => self.screen_line(now, line, text),
            Message::Other => {}
        }
    }

    /// The receiver's power or its main zone's was said: what that makes of the two together.
    fn switched(&mut self, now: Instant) {
        let on = match self.main_zone {
            Some(on) => on && self.power != Some(false),
            None => self.power == Some(true),
        };
        let came_on = on && self.now().on == Some(false);
        self.set(|s| {
            s.on = Some(on);
            if !on {
                (s.track, s.menu, s.paused) = (None, false, false);
            }
        });
        if came_on {
            let ready = now + self.at.pace.settle;
            self.refresh = Some(ready);
            if self.now().inputs.is_empty() {
                self.read_again = Some(now + self.at.pace.settle * 5);
            }
            if let Some(picked) = &mut self.picked {
                picked.ready.get_or_insert(ready);
            }
        }
        self.look_from(now);
    }

    /// Looks at the network player's screen from `at` on, or not at all: only while it is on and anybody looks.
    fn look_from(&mut self, at: Instant) {
        self.next_look = (self.looking && self.now().on_network()).then_some(at);
    }

    fn screen_line(&mut self, now: Instant, line: u8, text: &str) {
        match line {
            0 => self.screen = Screen { plays: text.starts_with(NOW_PLAYING), ..Screen::default() },
            1 => self.screen.title = text.into(),
            2 => self.screen.artist = text.into(),
            4 => self.screen.album = text.into(),
            _ => {}
        }
        self.screen_whole = Some(now + self.at.pace.whole);
    }

    /// The screen is whole: what it plays, if it is not a menu.
    fn show_track(&mut self) {
        let Screen { plays, title, artist, album } = std::mem::take(&mut self.screen);
        let s = self.now();
        if !plays || title.is_empty() || !s.on_network() {
            self.set(|s| s.track = None);
            return;
        }
        let same = s.track.as_ref().is_some_and(|t| (&t.title, &t.artist, &t.album) == (&title, &artist, &album));
        if same && !self.first_cover {
            return;
        }
        let mut hash = DefaultHasher::new();
        (&title, &artist, &album, same).hash(&mut hash);
        let cover = self.web.map(|port| self.at.page(port, &format!("{}{:016x}", web::COVER, hash.finish()))).unwrap_or_default();
        self.first_cover = !same;
        self.set(|s| match &mut s.track {
            Some(track) if same => track.cover = cover,
            track => {
                *track = Some(Track { title, artist, album, cover, since: std::time::Instant::now() });
                s.paused = false;
            }
        });
    }

    /// What the web server told. With no names from it they are asked for here.
    fn read(&mut self, found: Option<Found>) {
        let named = found.as_ref().is_some_and(|f| f.named);
        if let Some(found) = found {
            self.web = Some(found.port);
            let plain_will_do = named || self.now().inputs.is_empty();
            self.set(|s| {
                s.brand = found.brand;
                if let Some(limit) = found.limit {
                    s.limit = limit;
                }
                if plain_will_do && !found.inputs.is_empty() {
                    s.inputs = found.inputs;
                }
            });
            // A track that was there first has no cover yet.
            if self.now().track.is_some_and(|t| t.cover.is_empty()) {
                self.first_cover = true;
                self.look_from(Instant::now());
            }
        }
        if !named {
            self.listing = Some(Listing { inputs: Vec::new(), hidden: Vec::new(), named_all: false, until: Instant::now() + self.at.pace.list });
            self.ask("SSFUN ?");
            self.ask("SSSOD ?");
        }
    }

    /// The list from port 23 is whole, or as whole as it gets.
    fn listed(&mut self) {
        let Some(mut list) = self.listing.take() else { return };
        if !list.named_all {
            tracing::debug!(host = %self.at.host, "denon: the list of inputs ended early");
        }
        for input in &mut list.inputs {
            input.used = !list.hidden.contains(&input.code);
        }
        if !list.inputs.is_empty() {
            self.set(|s| s.inputs = inputs::tidy(list.inputs));
        } else if self.now().inputs.is_empty() {
            self.read_again = Some(Instant::now() + self.at.pace.again);
        }
    }

    /// An input's name or use was changed on the receiver: it is so here at once, and then all of them are read again.
    fn renamed(&mut self, now: Instant, which: impl Fn(&Input) -> bool, change: impl FnOnce(&mut Input)) {
        self.set(|s| {
            if let Some(input) = s.inputs.iter_mut().find(|i| which(i)) {
                change(input);
            }
        });
        self.read_again = Some(now + self.at.pace.renamed);
    }

    /// When there is next something to do unasked.
    fn next_due(&self) -> Instant {
        let p = &self.at.pace;
        let answer = (!self.answered).then_some(self.began + p.answer);
        let probe = self.pressed.map(|at| at + if self.asked { p.lost } else { p.probe });
        let quiet = self.heard + if self.asked { p.gone } else { p.quiet };
        let picked = self.picked.as_ref().map(|i| i.ready.unwrap_or(i.until));
        let listing = self.listing.as_ref().map(|l| l.until);
        [answer, probe, picked, self.refresh, self.screen_whole, self.next_look, listing, self.read_again.filter(|_| self.reading.is_none())].into_iter().flatten().fold(quiet, Instant::min)
    }

    /// Does what is due. The receiver is given up when it says why.
    fn due(&mut self, now: Instant) -> Option<&'static str> {
        let p = self.at.pace;
        let past = |at: Option<Instant>| at.is_some_and(|at| at <= now);
        if !self.answered && past(Some(self.began + p.answer)) {
            return Some("it does not answer");
        }
        if past(Some(self.heard + p.gone)) || past(self.pressed.map(|at| at + p.lost)) {
            return Some("it fell silent");
        }
        if !self.asked && (past(Some(self.heard + p.quiet)) || past(self.pressed.map(|at| at + p.probe))) {
            self.asked = true;
            self.questions.push_front(THERE.into());
        }
        if past(self.refresh) {
            self.refresh = None;
            QUESTIONS_ON.iter().for_each(|q| self.ask(q));
        }
        if let Some(picked) = self.picked.take_if(|i| past(Some(i.ready.unwrap_or(i.until)))) {
            match picked.ready {
                Some(_) => self.press(now, format!("SI{}", picked.code)),
                None => tracing::warn!("denon: it did not come on for {}", picked.code),
            }
        }
        if past(self.screen_whole) {
            self.screen_whole = None;
            self.show_track();
        }
        if past(self.next_look) {
            self.next_look = Some(now + p.look);
            self.ask(SCREEN);
        }
        if past(self.listing.as_ref().map(|l| l.until)) {
            self.listed();
        }
        if self.reading.is_none() && past(self.read_again) {
            self.read_again = None;
            let at = self.at.clone();
            self.reading = Some(tokio::task::spawn_blocking(move || web::read(&at)));
        }
        None
    }
}

fn is_level(line: &str) -> bool {
    line.strip_prefix("MV").is_some_and(|l| !l.is_empty() && l.bytes().all(|b| b.is_ascii_digit()))
}
