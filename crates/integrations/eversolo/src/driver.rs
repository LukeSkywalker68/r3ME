//! The Eversolo driver: the streamer as global volume, inputs and power, its playback under the buttons, and the track with
//! its cover on the screen.

use crate::http::{Player, Query, Silence, PORT};
use crate::playing::{settled, stage};
use crate::wake::{self, Card};
use crate::wire::{self, Loudness, Socket, Sockets, Waking};
use r3cui_sdk::api::*;
use r3cui_sdk::run::is_over;
use r3cui_sdk::DriverEntry;
use serde_json::Value;
use std::collections::VecDeque;
use std::net::SocketAddr;
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

pub mod field {
    pub const HOST: &str = "host";
    pub const PORT: &str = "port";
    /// The network card's address, to wake it with. The streamer says it itself, and it is kept.
    pub const MAC: &str = "mac";
}

pub static SPEC: Spec = Spec {
    id: "eversolo",
    name: "Eversolo",
    trademark: Trademark::None,
    // A streamer drawn for r3cui: the maker's logo is theirs.
    icon: "M3 5h18a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM3.2 7.2v9.6h11.6V7.2zM5.2 12h1.6v3H5.2zM8.2 9.2h1.6V15H8.2zM11.2 10.8h1.6V15h-1.6zM18.9 9.5a2.5 2.5 0 1 0 0 5 2.5 2.5 0 0 0 0-5z",
    fields: &[
        Field { key: field::HOST, label: "Address", kind: FieldKind::Text, required: true, default: None },
        Field { key: field::PORT, label: "Port", kind: FieldKind::Port, required: false, default: Some("9529") },
        Field { key: field::MAC, label: "Hardware address", kind: FieldKind::Credential, required: false, default: None },
    ],
    provides: Provides { remote: true, ui: true, volume: true, source: true, power: true, actions: &[TargetKind::Command], ..Provides::NOTHING },
    address: Some(field::HOST),
    pairing: None,
    many: false,
    taught: None,
    apps: &[],
};

/// What the app lists to carry this integration.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| std::sync::Arc::new(Eversolo::start(e)) };

/// What is asked, and what does something.
mod path {
    pub const STATE: &str = "/ZidooMusicControl/v2/getState";
    pub const SOCKETS: &str = "/ZidooMusicControl/v2/getInputAndOutputList";
    pub const MODEL: &str = "/ZidooControlCenter/getModel";
    pub const PLAY_PAUSE: &str = "/ZidooMusicControl/v2/playOrPause";
    pub const NEXT: &str = "/ZidooMusicControl/v2/playNext";
    pub const PREVIOUS: &str = "/ZidooMusicControl/v2/playLast";
    pub const SEEK: &str = "/ZidooMusicControl/v2/seekTo";
    pub const VOLUME: &str = "/ZidooMusicControl/v2/setDevicesVolume";
    pub const MUTE: &str = "/ZidooMusicControl/v2/setMuteVolume";
    pub const INPUT: &str = "/ZidooMusicControl/v2/setInputList";
    pub const OUTPUT: &str = "/ZidooMusicControl/v2/setOutInputList";
    pub const POWER: &str = "/ZidooMusicControl/v2/setPowerOption";
    pub const DISPLAY: &str = "/ZidooMusicControl/v2/changVUDisplay";
    pub const KEY: &str = "/ZidooControlCenter/RemoteControl/sendkey";
}

/// The keys of its own remote control that have no request of their own.
mod key {
    pub const VOLUME_UP: &str = "Key.VolumeUp";
    pub const VOLUME_DOWN: &str = "Key.VolumeDown";
    pub const SCREEN_ON: &str = "Key.Screen.ON";
    pub const SCREEN_OFF: &str = "Key.Screen.OFF";
}

/// What a key can be set to have it do when held, besides choosing an output.
pub const DISPLAY_ON: &str = "command.display.on";
pub const DISPLAY_OFF: &str = "command.display.off";
pub const METERS: &str = "command.vu";
pub const SPECTRUM: &str = "command.spectrum";
/// What the id of an output begins with, before its tag.
pub const OUTPUT: &str = "command.output.";

/// The top of the volume.
const FULL: i32 = 100;
/// Unanswered this often in a row, it is off or out of reach: one time may be the Wi-Fi.
const MISSES: u32 = 2;

/// How often the streamer is asked how it is.
#[derive(Debug, Clone, Copy)]
pub struct Tempo {
    /// While its screen is looked at, and for `eager` after a command.
    pub close: Duration,
    /// The rest of the time.
    pub idle: Duration,
    /// While it does not answer.
    pub away: Duration,
    /// While it does not answer and may any moment: for `boot` after it was woken or was last heard, and for `eager` once
    /// it is looked at or told something.
    pub rousing: Duration,
    /// How long after a command it is asked what came of it.
    pub after: Duration,
    pub eager: Duration,
    pub boot: Duration,
    /// It answered so short a time ago that it is on. After that it may have been switched off elsewhere since.
    pub fresh: Duration,
    /// A press that waited this long, for a slow answer or for it to be back, is no longer meant.
    pub stale: Duration,
}

impl Default for Tempo {
    fn default() -> Self {
        let ms = Duration::from_millis;
        Self { close: ms(1500), idle: ms(5000), away: ms(10_000), rousing: ms(2000), after: ms(300), eager: ms(8000), boot: ms(90_000), fresh: ms(2500), stale: ms(1000) }
    }
}

pub struct Eversolo {
    status: watch::Receiver<Status>,
    volume: VolumePort,
    source: SourcePort,
    power: PowerPort,
    ui: UiPort,
    remote: mpsc::UnboundedSender<RemoteKey>,
    renewed: watch::Receiver<Paired>,
    outputs: watch::Receiver<Vec<Socket>>,
    orders: mpsc::UnboundedSender<Queued>,
}

impl Eversolo {
    pub fn start(entry: &DriverEntry) -> Self {
        Self::at(entry, wake::EVERYBODY, Tempo::default())
    }

    /// Starts with its wake-up packets going to `wake_to`, and at a tempo of its own.
    pub fn at(entry: &DriverEntry, wake_to: SocketAddr, tempo: Tempo) -> Self {
        let (orders, queue) = mpsc::unbounded_channel();
        let (volume_view, volume_rx, volume) = port(None);
        let (source_view, source_rx, source) = port(None);
        let (power_view, power_rx, power) = port(None);
        let (stage_view, ui_rx, ui) = port(Stage::default());
        let (remote, remote_rx) = mpsc::unbounded_channel();
        let (renewed_view, renewed) = watch::channel(Vec::new());
        let (outputs_view, outputs) = watch::channel(Vec::new());
        let host = entry.text(field::HOST);
        let first = if host.is_some() { Status::new(Health::Connecting) } else { Status::with(Health::NotSetUp, "Address missing") };
        let (status_view, status) = watch::channel(first);
        if let Some(host) = host {
            stamp(remote_rx, &orders, Order::Key);
            stamp(volume_rx, &orders, Order::Volume);
            stamp(source_rx, &orders, |SourceIntent::Select(name)| Order::Source(name));
            stamp(power_rx, &orders, |PowerIntent::Set(on)| Order::Power(on));
            stamp(ui_rx, &orders, Order::Ui);
            let port = entry.text(field::PORT).and_then(|p| p.parse().ok()).unwrap_or(PORT);
            let views = Views { status: status_view, volume: volume_view, source: source_view, power: power_view, stage: stage_view, renewed: renewed_view, outputs: outputs_view };
            let brain = Brain {
                player: Player::new(&host, port),
                card: entry.text(field::MAC).and_then(|m| wake::card(&m)),
                views,
                wake_to,
                tempo,
                link: Link::Unknown,
                misses: 0, heard: SystemTime::now(),
                leaving: false,
                shown: false,
                eager: Instant::now(),
                due: Instant::now(),
                sent: Instant::now(),
                settled: Instant::now(),
                loudness: None,
                level: None,
                sockets: Sockets::default(),
                next_display: METERS,
            };
            tokio::spawn(brain.run(queue));
        }
        Self { status, volume, source, power, ui, remote, renewed, outputs, orders }
    }
}

impl Driver for Eversolo {
    fn spec(&self) -> &'static Spec {
        &SPEC
    }

    fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    fn volume(&self, _target: &str) -> Option<VolumePort> {
        Some(self.volume.clone())
    }

    fn source(&self, _target: &str) -> Option<SourcePort> {
        Some(self.source.clone())
    }

    fn power(&self, _target: &str) -> Option<PowerPort> {
        Some(self.power.clone())
    }

    fn remote(&self) -> Option<mpsc::UnboundedSender<RemoteKey>> {
        Some(self.remote.clone())
    }

    fn ui(&self) -> Option<UiPort> {
        Some(self.ui.clone())
    }

    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        Some(self.renewed.clone())
    }

    fn activate(&self, target: &str) -> Option<ActivatePort> {
        let (port, pressed) = mpsc::unbounded_channel();
        let target = target.to_string();
        stamp(pressed, &self.orders, move |Activate| Order::Command(target.clone()));
        Some(port)
    }

    /// The outputs in use and what the display can do. Nothing before the streamer has said which outputs it has: the
    /// app then goes on showing the ones it said last time.
    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        let outputs = self.outputs.borrow().clone();
        Box::pin(async move {
            if kind != TargetKind::Command || outputs.is_empty() {
                return Vec::new();
            }
            let output = |o: Socket| Target { id: format!("{OUTPUT}{}", o.tag), name: format!("Output {}", o.name) };
            let display = [(DISPLAY_ON, "Display on"), (DISPLAY_OFF, "Display off"), (METERS, "VU meters"), (SPECTRUM, "Spectrum")];
            outputs.into_iter().map(output).chain(display.map(|(id, name)| Target { id: id.into(), name: name.into() })).collect()
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Order {
    Key(RemoteKey),
    Volume(VolumeIntent),
    Source(String),
    Power(bool),
    Ui(UiIntent),
    Command(String),
}

impl Order {
    /// It says where to go rather than which way: the last one is enough.
    fn is_absolute(&self) -> bool {
        matches!(self, Self::Volume(VolumeIntent::Set(_) | VolumeIntent::Mute(_)) | Self::Source(_))
    }

    /// It takes a streamer that is on: all but switching it on, and what is not for it at all.
    fn needs_an_answer(&self) -> bool {
        !matches!(self, Self::Power(_) | Self::Ui(UiIntent::Shown(_) | UiIntent::Picked))
    }

    /// Whether `self`, still to come, makes `earlier` needless.
    fn overrides(&self, earlier: &Self) -> bool {
        earlier.is_absolute() && std::mem::discriminant(self) == std::mem::discriminant(earlier) && match (self, earlier) {
            (Self::Volume(a), Self::Volume(b)) => std::mem::discriminant(a) == std::mem::discriminant(b),
            _ => true,
        }
    }
}

struct Queued {
    order: Order,
    at: Instant,
}

/// Puts what comes in on a port into the one queue, with when it came.
fn stamp<T: Send + 'static>(mut from: mpsc::UnboundedReceiver<T>, orders: &mpsc::UnboundedSender<Queued>, order: impl Fn(T) -> Order + Send + 'static) {
    let orders = orders.downgrade();
    tokio::spawn(async move {
        while let Some(intent) = from.recv().await {
            let Some(orders) = orders.upgrade() else { return };
            let _ = orders.send(Queued { order: order(intent), at: Instant::now() });
        }
    });
}

struct Views {
    status: watch::Sender<Status>,
    volume: watch::Sender<Option<Volume>>,
    source: watch::Sender<Option<Sources>>,
    power: watch::Sender<Option<Power>>,
    stage: watch::Sender<Stage>,
    renewed: watch::Sender<Paired>,
    outputs: watch::Sender<Vec<Socket>>,
}

fn put<T: PartialEq>(view: &watch::Sender<T>, value: T) {
    view.send_if_modified(|v| {
        let changed = *v != value;
        *v = value;
        changed
    });
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Link {
    /// It was not heard yet.
    Unknown,
    Here,
    Away,
}

/// One look at the streamer: all it says of itself.
struct Look {
    asked: Instant,
    heard: Instant,
    state: Value,
    /// What it can play from and to, if it said so this time.
    sockets: Option<Sockets>,
    /// Asked for once each time it comes back.
    model: Option<Value>,
}

async fn look(player: Player, with_model: bool) -> Result<Look, Silence> {
    let asked = Instant::now();
    let state = player.ask_patiently(path::STATE).await?;
    let heard = Instant::now();
    if !wire::is_state(&state) {
        return Err(Silence::Stranger("not an Eversolo's state".into()));
    }
    let known = |what: Result<Value, Silence>| what.map_err(|e| tracing::debug!("eversolo: {e}")).ok();
    let sockets = known(player.ask(path::SOCKETS).await).as_ref().and_then(Sockets::read);
    let model = if with_model { known(player.ask(path::MODEL).await) } else { None };
    Ok(Look { asked, heard, state, sockets, model })
}

/// The one task that talks to the streamer.
struct Brain {
    player: Player,
    /// What it is woken by, once it said so.
    card: Option<Card>,
    views: Views,
    wake_to: SocketAddr,
    tempo: Tempo,
    link: Link,
    misses: u32,
    /// When it last answered.
    heard: SystemTime,
    /// It was told to switch off: the next silence is just that.
    leaving: bool,
    shown: bool,
    /// Until when it is asked often.
    eager: Instant,
    /// When it is asked next.
    due: Instant,
    /// When it was last told anything.
    sent: Instant,
    /// When it was last told something after which a look from before is no longer true.
    settled: Instant,
    loudness: Option<Loudness>,
    /// The level before it was muted: muted, it says zero.
    level: Option<i32>,
    sockets: Sockets,
    /// What the Menu key puts on the display next.
    next_display: &'static str,
}

impl Brain {
    /// Runs until nobody can give an order any more: the driver is gone.
    async fn run(mut self, mut orders: mpsc::UnboundedReceiver<Queued>) {
        let mut queue: VecDeque<Queued> = VecDeque::new();
        // What was asked of it while it does not answer. It may be back: the remote has slept, not the streamer.
        let mut held: Vec<Queued> = Vec::new();
        let mut looking: Option<JoinHandle<Result<Look, Silence>>> = None;
        loop {
            while let Ok(next) = orders.try_recv() {
                queue.push_back(next);
            }
            if let Some(next) = queue.pop_front() {
                if self.link == Link::Away && next.order.needs_an_answer() {
                    self.follow_up(Duration::ZERO, self.tempo.eager);
                    held.push(next);
                } else if !queue.iter().any(|later| later.order.overrides(&next.order)) {
                    self.obey(next).await;
                }
                if !looking.as_ref().is_some_and(JoinHandle::is_finished) {
                    continue;
                }
            }
            tokio::select! {
                answer = async { looking.as_mut().expect("checked").await }, if looking.is_some() => {
                    looking = None;
                    self.hear(answer.unwrap_or_else(|e| Err(Silence::Nobody(e.to_string()))));
                    held.retain(|q| q.at.elapsed() <= self.tempo.stale);
                    if self.link == Link::Here {
                        held.drain(..).rev().for_each(|q| queue.push_front(q));
                    }
                }
                next = orders.recv() => match next {
                    Some(next) => queue.push_back(next),
                    None => return,
                },
                () = tokio::time::sleep_until(self.due.into()), if looking.is_none() => {
                    looking = Some(tokio::spawn(look(self.player.clone(), self.link != Link::Here)));
                }
            }
        }
    }

    /// Asks again no later than `wait` from now, and often for a while.
    fn follow_up(&mut self, wait: Duration, often_for: Duration) {
        let now = Instant::now();
        self.due = self.due.min(now + wait);
        self.eager = self.eager.max(now + often_for);
    }

    async fn obey(&mut self, Queued { order, at }: Queued) {
        match order {
            Order::Power(on) => return self.switch(on).await,
            Order::Ui(UiIntent::Shown(shown)) => {
                self.shown = shown;
                if shown {
                    self.follow_up(Duration::ZERO, self.tempo.eager);
                }
                return;
            }
            _ => {}
        }
        if !order.is_absolute() && at.elapsed() > self.tempo.stale {
            return tracing::debug!("eversolo: {order:?} came too late");
        }
        match order {
            Order::Key(key) => self.press(key).await,
            Order::Volume(VolumeIntent::Up) => self.louder(path::KEY, vec![("key", key::VOLUME_UP.into())]).await,
            Order::Volume(VolumeIntent::Down) => self.louder(path::KEY, vec![("key", key::VOLUME_DOWN.into())]).await,
            Order::Volume(VolumeIntent::Set(level)) => {
                if let Some(max) = self.loudness.map(|l| l.max) {
                    self.louder(path::VOLUME, vec![("volume", Loudness::step(level, max).to_string())]).await;
                }
            }
            Order::Volume(VolumeIntent::Mute(on)) => self.louder(path::MUTE, vec![("isMute", i32::from(on).to_string())]).await,
            Order::Source(name) => match self.sockets.inputs.iter().find(|i| i.name == name).cloned() {
                Some(i) => self.go(path::INPUT, vec![("tag", i.tag), ("index", i.index.to_string())]).await,
                None => tracing::warn!("eversolo: there is no input {name:?}"),
            },
            Order::Ui(UiIntent::PlayPause) => self.play_pause().await,
            Order::Ui(UiIntent::Seek(by)) => self.seek(by).await,
            Order::Ui(_) => {}
            Order::Command(target) => self.command(&target).await,
            Order::Power(_) => {}
        }
    }

    /// Its own remote control has no arrows for menus: those that make sense for music go through the tracks.
    async fn press(&mut self, key: RemoteKey) {
        match key {
            RemoteKey::PlayPause | RemoteKey::Select => self.play_pause().await,
            RemoteKey::Next | RemoteKey::Right => self.go(path::NEXT, Vec::new()).await,
            RemoteKey::Previous | RemoteKey::Left => self.go(path::PREVIOUS, Vec::new()).await,
            // It knows no stop: what plays is paused, and what is not is left as it is.
            RemoteKey::Stop => {
                if is_over(self.heard, self.tempo.fresh) {
                    // It may have been paused elsewhere since, and would go on.
                    let now = look(self.player.clone(), false).await;
                    self.hear(now);
                }
                if self.views.stage.borrow().media.as_ref().is_some_and(|m| !m.paused) {
                    self.play_pause().await;
                }
            }
            RemoteKey::Menu => self.command(self.next_display).await,
            RemoteKey::Up | RemoteKey::Down | RemoteKey::Back | RemoteKey::Home | RemoteKey::ChannelUp | RemoteKey::ChannelDown | RemoteKey::Record => {}
        }
    }

    async fn command(&mut self, target: &str) {
        match target {
            DISPLAY_ON => self.go(path::KEY, vec![("key", key::SCREEN_ON.into())]).await,
            DISPLAY_OFF => self.go(path::KEY, vec![("key", key::SCREEN_OFF.into())]).await,
            METERS | SPECTRUM => {
                let spectrum = target == SPECTRUM;
                self.next_display = if spectrum { METERS } else { SPECTRUM };
                self.go(path::DISPLAY, vec![("openType", i32::from(spectrum).to_string())]).await;
            }
            _ => match self.sockets.outputs.iter().find(|o| target.strip_prefix(OUTPUT) == Some(&o.tag)).cloned() {
                Some(o) => self.go(path::OUTPUT, vec![("tag", o.tag), ("index", o.index.to_string())]).await,
                None => tracing::warn!("eversolo: it has no {target}"),
            },
        }
    }

    async fn play_pause(&mut self) {
        if !self.tell(path::PLAY_PAUSE, Vec::new()).await {
            return;
        }
        self.views.stage.send_if_modified(|s| {
            let Some(m) = &mut s.media else { return false };
            let now = Instant::now();
            (m.position, m.measured_at, m.paused) = (m.position_at(now), now, !m.paused);
            true
        });
    }

    async fn seek(&mut self, by: i32) {
        let now = Instant::now();
        let from = self.views.stage.borrow().media.as_ref().filter(|m| !m.total.is_zero()).map(|m| (m.position_at(now), m.total));
        let Some((from, total)) = from else { return };
        let step = Duration::from_secs(by.unsigned_abs().into());
        let to = if by < 0 { from.saturating_sub(step) } else { (from + step).min(total) };
        if self.tell(path::SEEK, vec![("time", to.as_millis().to_string())]).await {
            self.views.stage.send_modify(|s| {
                if let Some(m) = &mut s.media {
                    (m.position, m.measured_at) = (to, Instant::now());
                }
            });
        }
    }

    /// A command after which only what it says next is true. Whether it was carried out.
    async fn tell(&mut self, path: &'static str, query: Query) -> bool {
        let done = self.send(path, query).await;
        self.settled = Instant::now();
        done
    }

    /// The same, when there is nothing to do about a no.
    async fn go(&mut self, path: &'static str, query: Query) {
        self.tell(path, query).await;
    }

    /// The same for the volume, which goes up press by press: every look on the way is welcome.
    async fn louder(&mut self, path: &'static str, query: Query) {
        self.send(path, query).await;
    }

    async fn send(&mut self, path: &'static str, query: Query) -> bool {
        let sent = self.player.tell(path, query).await;
        if let Err(e) = &sent {
            tracing::warn!("eversolo: {e}");
        }
        self.sent = Instant::now();
        self.follow_up(self.tempo.after, self.tempo.eager);
        sent.is_ok()
    }

    async fn switch(&mut self, on: bool) {
        match (on, self.link) {
            (true, Link::Here) if !self.leaving && self.misses == 0 && !is_over(self.heard, self.tempo.fresh) => {}
            (true, _) => match self.card {
                Some(card) => {
                    if let Err(e) = wake::wake(card, self.wake_to).await {
                        tracing::warn!("eversolo: waking it: {e}");
                    }
                    self.follow_up(self.tempo.rousing, self.tempo.boot);
                }
                None => tracing::warn!("eversolo: it never said what to wake it by"),
            },
            (false, Link::Away) => {}
            (false, _) => self.leaving = self.tell(path::POWER, vec![("tag", "poweroff".into())]).await,
        }
    }

    fn hear(&mut self, answer: Result<Look, Silence>) {
        match answer {
            Ok(look) => {
                let before_the_last = look.asked < self.sent;
                if look.asked >= self.settled {
                    self.take(look);
                }
                let wait = if before_the_last { self.tempo.after } else if self.is_eager() || self.shown { self.tempo.close } else { self.tempo.idle };
                self.due = Instant::now() + wait;
            }
            Err(why) => {
                self.misses += 1;
                let passing = self.link == Link::Here && self.misses < MISSES && !self.leaving;
                if !passing {
                    self.lose(&why);
                }
                let wait = if passing { self.tempo.close } else if self.is_eager() { self.tempo.rousing } else { self.tempo.away };
                self.due = Instant::now() + wait;
            }
        }
    }

    fn is_eager(&self) -> bool {
        Instant::now() < self.eager
    }

    fn take(&mut self, look: Look) {
        if self.link != Link::Here {
            tracing::info!("eversolo: {} answers", look.model.as_ref().and_then(|m| wire::text(&m["model"])).unwrap_or("it"));
            self.leaving = false;
            match wire::waking(&look.state, look.model.as_ref()) {
                Waking::By(card) => {
                    self.card = Some(card);
                    put(&self.views.renewed, vec![(field::MAC, card.map(|b| format!("{b:02X}")).join(":"))]);
                }
                Waking::Never => self.card = None,
                // What was kept from before is as good.
                Waking::Unsaid => {}
            }
        }
        (self.link, self.misses, self.heard) = (Link::Here, 0, SystemTime::now());
        self.loudness = Loudness::read(&look.state);
        let volume = self.loudness.map(|l| {
            let level = if l.muted && l.now == 0 { self.level.unwrap_or(0) } else { l.level() };
            self.level = Some(level);
            Volume { level, max: FULL, muted: l.muted, floor_db: None, blind: false }
        });
        put(&self.views.volume, volume);
        if let Some(sockets) = look.sockets {
            let list = sockets.inputs.iter().map(|i| i.name.clone()).collect();
            put(&self.views.source, Some(Sources { current: sockets.input.clone().unwrap_or_default(), list }));
            put(&self.views.outputs, sockets.outputs.clone());
            self.sockets = sockets;
        }
        put(&self.views.power, Some(Power { on: true }));
        let next = settled(&self.views.stage.borrow(), stage(&look.state, &self.player, look.heard));
        put(&self.views.stage, next);
        put(&self.views.status, Status::new(Health::Up));
    }

    /// It does not answer. One that can be woken is taken to be off: the power key stays of use. Its inputs stay listed,
    /// as they are the same ones when it is back.
    fn lose(&mut self, why: &Silence) {
        if self.link != Link::Away {
            tracing::info!("eversolo: {why}");
        }
        if self.link == Link::Here && !self.leaving {
            // Nobody switched it off here: the Wi-Fi may be back any moment.
            self.eager = self.eager.max(Instant::now() + self.tempo.boot);
        }
        (self.link, self.leaving) = (Link::Away, false);
        let (status, power) = match (why, self.card) {
            (Silence::Stranger(_), _) => (Status::with(Health::Down, "Not an Eversolo"), None),
            (Silence::Nobody(_), Some(_)) => (Status::with(Health::Up, "Off, or out of reach"), Some(Power { on: false })),
            (Silence::Nobody(_), None) => (Status::new(Health::Down), None),
        };
        put(&self.views.volume, None);
        put(&self.views.stage, Stage::default());
        put(&self.views.power, power);
        put(&self.views.status, status);
    }
}
