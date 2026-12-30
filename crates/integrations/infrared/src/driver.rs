//! The Infrared driver: one device that knows only infrared. Its keys are learned from its own remote, and again whenever
//! one does not take; what is learned is the buttons, global volume, inputs and power.

use crate::blaster::{Blaster, Refusal};
use crate::burst::Burst;
use crate::through::Through;
use r3cui_sdk::api::*;
use r3cui_sdk::infrared::{Code, Emitter, Format, Infrared as Remote};
use r3cui_sdk::run::PRESS_GAP;
use r3cui_sdk::ws::Backoff;
use r3cui_sdk::DriverEntry;
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, watch};

pub mod field {
    pub const EMITTER: &str = "emitter";
    pub const BLASTER: &str = "blaster";
}

/// What the setup keeps each key's code under.
pub mod key {
    pub const POWER: &str = "power";
    pub const POWER_ON: &str = "power_on";
    pub const POWER_OFF: &str = "power_off";
    pub const VOLUME_UP: &str = "volume_up";
    pub const VOLUME_DOWN: &str = "volume_down";
    pub const MUTE: &str = "mute";
    pub const UP: &str = "up";
    pub const DOWN: &str = "down";
    pub const LEFT: &str = "left";
    pub const RIGHT: &str = "right";
    pub const SELECT: &str = "select";
    pub const BACK: &str = "back";
    pub const HOME: &str = "home";
    pub const MENU: &str = "menu";
    pub const CHANNEL_UP: &str = "channel_up";
    pub const CHANNEL_DOWN: &str = "channel_down";
    pub const PREVIOUS: &str = "previous";
    pub const PLAY_PAUSE: &str = "play_pause";
    pub const NEXT: &str = "next";
    pub const STOP: &str = "stop";
    pub const RECORD: &str = "record";
}

const KEYS: &[TaughtKey] = &[
    TaughtKey { id: key::POWER, label: "Power", section: "Power" },
    TaughtKey { id: key::POWER_ON, label: "On", section: "" },
    TaughtKey { id: key::POWER_OFF, label: "Off", section: "" },
    TaughtKey { id: key::VOLUME_UP, label: "Volume up", section: "Volume" },
    TaughtKey { id: key::VOLUME_DOWN, label: "Volume down", section: "" },
    TaughtKey { id: key::MUTE, label: "Mute", section: "" },
    TaughtKey { id: key::UP, label: "Up", section: "Navigation" },
    TaughtKey { id: key::DOWN, label: "Down", section: "" },
    TaughtKey { id: key::LEFT, label: "Left", section: "" },
    TaughtKey { id: key::RIGHT, label: "Right", section: "" },
    TaughtKey { id: key::SELECT, label: "OK", section: "" },
    TaughtKey { id: key::BACK, label: "Back", section: "" },
    TaughtKey { id: key::HOME, label: "Home", section: "" },
    TaughtKey { id: key::MENU, label: "Menu", section: "" },
    TaughtKey { id: key::CHANNEL_UP, label: "Channel up", section: "Channels" },
    TaughtKey { id: key::CHANNEL_DOWN, label: "Channel down", section: "" },
    TaughtKey { id: key::PREVIOUS, label: "Previous", section: "Playback" },
    TaughtKey { id: key::PLAY_PAUSE, label: "Play", section: "" },
    TaughtKey { id: key::NEXT, label: "Next", section: "" },
    TaughtKey { id: key::STOP, label: "Stop", section: "" },
    TaughtKey { id: key::RECORD, label: "Record", section: "" },
];

pub static SPEC: Spec = Spec {
    id: "infrared",
    name: "Infrared",
    trademark: Trademark::None,
    // A remote with its beam, drawn for r3cui.
    icon: "M5.765 5.4A7.2 7.2 0 0 1 18.235 5.4L17.023 6.1A5.8 5.8 0 0 0 6.977 6.1zM8.536 7A4 4 0 0 1 15.464 7L14.252 7.7A2.6 2.6 0 0 0 9.748 7.7zM9.5 10h5a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-5a2 2 0 0 1-2-2v-9a2 2 0 0 1 2-2zM12 11.7a1.3 1.3 0 1 0 0 2.6 1.3 1.3 0 0 0 0-2.6zM10.3 15.8a.9.9 0 1 0 0 1.8.9.9 0 0 0 0-1.8zM13.7 15.8a.9.9 0 1 0 0 1.8.9.9 0 0 0 0-1.8zM10.3 19a.9.9 0 1 0 0 1.8.9.9 0 0 0 0-1.8zM13.7 19a.9.9 0 1 0 0 1.8.9.9 0 0 0 0-1.8z",
    fields: &[
        Field { key: NAME, label: "Name", kind: FieldKind::Text, required: true, default: Some("Infrared") },
        Field { key: field::EMITTER, label: "Send from", kind: FieldKind::Target(TargetKind::Emitter), required: false, default: None },
        Field { key: field::BLASTER, label: "Global Caché address", kind: FieldKind::Text, required: false, default: None },
    ],
    provides: Provides { remote: true, volume: true, source: true, power: true, actions: &[TargetKind::Command], ..Provides::NOTHING },
    address: None,
    pairing: None,
    many: true,
    taught: Some(Taught { keys: KEYS }),
    apps: &[],
};

/// What the app lists to carry this integration.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| Arc::new(Infrared::start(e)) };

/// What the id of a key given to another key to run begins with, before the key's own.
const COMMAND: &str = "command.";
/// What the id of a Global Caché output begins with, before `<module>:<connector>`.
const BLASTER: &str = "gc/";
/// Between a dock and its output.
const PORT: char = '/';
/// A press not sent by then is dropped: nothing should happen in the room long after a key was let go.
const STALE: Duration = Duration::from_secs(1);
/// A digit through an activity is waited for this long, so that those of a number come in order.
const DIGIT_WITHIN: Duration = Duration::from_secs(2);
/// The digits of one number come closer to each other than this, and those of two do not.
const NUMBER_GOES_ON: Duration = Duration::from_secs(1);
/// What an activity lacked is looked for again after this long: the user may just be adding it.
const LOOK_AGAIN: Duration = Duration::from_secs(60);
/// How long a lesson waits for the other remote.
const LESSON: Duration = Duration::from_secs(30);

const NOT_LEARNED: &str = "This key is not learned yet";
const NO_REMOTE: &str = "The remote's infrared is not ready yet";
const NO_EMITTER: &str = "The dock or blaster it is sent from is not there";
const NO_LEARNER: &str = "Learning needs a dock or a Global Caché blaster";
const DOCK_CODE: &str = "Learned with a dock, which this blaster cannot send. Learn it again";
const NOTHING_HEARD: &str = "Nothing was heard. Hold the other remote closer and press again";

/// Where a code goes out.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Way {
    /// By the remote's core: an emitter it knows, and which output.
    Remote { emitter: String, port: Option<String> },
    /// A Global Caché output.
    Blaster { port: String },
}

/// One key pressed, and when.
pub(crate) struct Press {
    pub(crate) key: String,
    pub(crate) at: Instant,
}

struct Inner {
    codes: BTreeMap<String, Code>,
    /// The emitter picked, as `targets` gave its id; none for the best there is.
    picked: Option<String>,
    blaster: Option<Blaster>,
    remote: watch::Sender<Option<Arc<dyn Remote>>>,
    /// The way found last, until it fails.
    way: Mutex<Option<Way>>,
    /// Where the keys come from that were not learned here.
    through: Through,
}

pub struct Infrared {
    inner: Arc<Inner>,
    status: watch::Receiver<Status>,
    keys: mpsc::UnboundedSender<RemoteKey>,
    volume: VolumePort,
    source: SourcePort,
    power: PowerPort,
    pub(crate) presses: mpsc::UnboundedSender<Press>,
}

pub(crate) fn id_of(key: RemoteKey) -> &'static str {
    match key {
        RemoteKey::Up => key::UP,
        RemoteKey::Down => key::DOWN,
        RemoteKey::Left => key::LEFT,
        RemoteKey::Right => key::RIGHT,
        RemoteKey::Select => key::SELECT,
        RemoteKey::Back => key::BACK,
        RemoteKey::Home => key::HOME,
        RemoteKey::Menu => key::MENU,
        RemoteKey::ChannelUp => key::CHANNEL_UP,
        RemoteKey::ChannelDown => key::CHANNEL_DOWN,
        RemoteKey::Previous => key::PREVIOUS,
        RemoteKey::PlayPause => key::PLAY_PAUSE,
        RemoteKey::Next => key::NEXT,
        RemoteKey::Stop => key::STOP,
        RemoteKey::Record => key::RECORD,
    }
}

/// What a learned key is called in a list of its own, away from its section's caption.
fn name_of(id: &str) -> String {
    match id {
        key::POWER_ON => "Power on".into(),
        key::POWER_OFF => "Power off".into(),
        _ => {
            let own = id.strip_prefix(TAUGHT_INPUT).or_else(|| id.strip_prefix(TAUGHT_KEY));
            own.or_else(|| KEYS.iter().find(|k| k.id == id).map(|k| k.label)).or_else(|| crate::local::label(id)).unwrap_or(id).to_string()
        }
    }
}

/// The emitter to use when none was picked: a dock, which stands where the device can see it, before the remote itself.
fn best(emitters: &[Emitter]) -> Option<&Emitter> {
    let up = || emitters.iter().filter(|e| e.up);
    up().find(|e| !e.own).or_else(|| up().next())
}

impl Inner {
    fn blaster(&self) -> Result<&Blaster, String> {
        self.blaster.as_ref().ok_or_else(|| NO_EMITTER.to_string())
    }

    async fn emitters(&self) -> Result<(Arc<dyn Remote>, Vec<Emitter>), String> {
        let remote = self.remote.borrow().clone().ok_or(NO_REMOTE)?;
        let emitters = remote.emitters().await?;
        Ok((remote, emitters))
    }

    /// Finds where codes go out, and whether it is there.
    async fn find(&self) -> Result<Way, String> {
        let picked = self.picked.as_deref();
        let way = match (picked.and_then(|p| p.strip_prefix(BLASTER)), picked, &self.blaster) {
            (Some(port), ..) => {
                let ports = self.blaster()?.ports().await.map_err(|e| e.to_string())?;
                let port = ports.into_iter().find(|p| p == port).ok_or(NO_EMITTER)?;
                Way::Blaster { port }
            }
            (None, None, Some(blaster)) => Way::Blaster { port: blaster.ports().await.map_err(|e| e.to_string())?.into_iter().next().ok_or(NO_EMITTER)? },
            (None, picked, _) => {
                let (_, emitters) = self.emitters().await?;
                let (id, port) = match picked {
                    Some(p) => p.split_once(PORT).map_or((p, None), |(id, port)| (id, Some(port))),
                    None => (best(&emitters).ok_or(NO_EMITTER)?.id.as_str(), None),
                };
                let there = emitters.iter().any(|e| e.id == id && e.up);
                there.then(|| Way::Remote { emitter: id.to_string(), port: port.map(str::to_string) }).ok_or(NO_EMITTER)?
            }
        };
        *self.way.lock().unwrap() = Some(way.clone());
        Ok(way)
    }

    async fn send(&self, id: &str) -> Result<(), String> {
        let code = match self.codes.get(id) {
            None if self.through.is_set() => return self.through.send(id).await,
            code => code.ok_or(NOT_LEARNED)?,
        };
        let known = self.way.lock().unwrap().clone();
        let way = match known {
            Some(way) => way,
            None => self.find().await?,
        };
        let sent = match &way {
            Way::Remote { emitter, port } => {
                let remote = self.remote.borrow().clone().ok_or(NO_REMOTE)?;
                remote.send(emitter, port.as_deref(), code).await
            }
            Way::Blaster { port } => {
                let burst = Some(code).filter(|c| c.format == Format::Pronto).and_then(|c| Burst::from_pronto(&c.value)).ok_or(DOCK_CODE)?;
                match self.blaster()?.send(port, &burst).await {
                    // The connection kept may have been lost unnoticed: once more, on a new one.
                    Err(Refusal::Away(_)) => self.blaster()?.send(port, &burst).await,
                    sent => sent,
                }
                .map_err(|e| e.to_string())
            }
        };
        if sent.is_err() {
            *self.way.lock().unwrap() = None;
        }
        sent
    }

    /// Learns one key where codes go out, if that can hear, or else at whatever can.
    async fn learn(&self) -> Result<Code, String> {
        let by_blaster = self.picked.as_deref().is_none_or(|p| p.starts_with(BLASTER));
        if let Some(blaster) = self.blaster.as_ref().filter(|_| by_blaster) {
            let burst = blaster.learn(LESSON).await.map_err(|e| match e {
                Refusal::Away(e) if e.kind() == std::io::ErrorKind::TimedOut => NOTHING_HEARD.to_string(),
                e => e.to_string(),
            })?;
            return Ok(Code { format: Format::Pronto, value: burst.to_pronto() });
        }
        let (remote, emitters) = self.emitters().await?;
        let picked = self.picked.as_deref().map(|p| p.split_once(PORT).map_or(p, |(id, _)| id));
        let hears = || emitters.iter().filter(|e| e.up && e.learns);
        let at = hears().find(|e| Some(e.id.as_str()) == picked).or_else(|| hears().next()).ok_or(NO_LEARNER)?;
        match tokio::time::timeout(LESSON, remote.learn(&at.id)).await {
            Ok(heard) => heard,
            Err(_) => Err(NOTHING_HEARD.into()),
        }
    }
}

impl Infrared {
    pub fn start(entry: &DriverEntry) -> Self {
        Self::sending(entry, Through::default(), "No keys learned yet")
    }

    /// What is not learned here goes `through` an activity. `bare` says what is to be done while there is neither.
    pub(crate) fn sending(entry: &DriverEntry, through: Through, bare: &'static str) -> Self {
        let codes: BTreeMap<String, Code> = entry.taught().filter_map(|id| Some((id.to_string(), entry.code(id)?.parse().ok()?))).collect();
        let inputs: Vec<String> = codes.keys().filter_map(|id| id.strip_prefix(TAUGHT_INPUT)).map(str::to_string).collect();
        let inner = Arc::new(Inner {
            codes,
            picked: entry.text(field::EMITTER),
            blaster: entry.text(field::BLASTER).map(|a| Blaster::new(&a)),
            remote: watch::channel(None).0,
            way: Mutex::default(),
            through,
        });
        let (status_tx, status) = watch::channel(Status::new(Health::Connecting));
        tokio::spawn(watch_over(inner.clone(), status_tx, bare));

        let (presses, queued) = mpsc::unbounded_channel();
        tokio::spawn(press(inner.clone(), queued));

        let (keys, key_presses) = mpsc::unbounded_channel();
        forward(key_presses, presses.clone(), |key| Some(id_of(key).to_string()));

        // Nothing comes back over infrared: the mute, the input and the power shown are what was last sent.
        let blind = |muted| Volume { level: 0, max: 100, muted, floor_db: None, blind: true };
        let (volume_view, volume_intents, volume) = port(Some(blind(false)));
        forward(volume_intents, presses.clone(), move |intent| {
            let (id, muted) = match intent {
                VolumeIntent::Up => (key::VOLUME_UP, false),
                VolumeIntent::Down => (key::VOLUME_DOWN, false),
                VolumeIntent::Mute(muted) => (key::MUTE, muted),
                VolumeIntent::Set(_) => return None,
            };
            volume_view.send_if_modified(|v| v.replace(blind(muted)) != Some(blind(muted)));
            Some(id.to_string())
        });
        let (source_view, source_intents, source) = port(Some(Sources { current: inputs.first().cloned().unwrap_or_default(), list: inputs }));
        forward(source_intents, presses.clone(), move |SourceIntent::Select(name)| {
            source_view.send_modify(|s| {
                if let Some(s) = s.as_mut().filter(|s| s.list.contains(&name)) {
                    s.current = name.clone();
                }
            });
            Some(format!("{TAUGHT_INPUT}{name}"))
        });
        let (power_view, power_intents, power) = port(Some(Power { on: true }));
        let has = |id: &str| inner.codes.contains_key(id);
        let (has_on, has_off) = (has(key::POWER_ON), has(key::POWER_OFF));
        // An activity's box may have a key for each, or one for both: which, shows once it is sent.
        let as_the_box_has_it = inner.through.is_set() && !has(key::POWER);
        forward(power_intents, presses.clone(), move |PowerIntent::Set(on)| {
            power_view.send_replace(Some(Power { on }));
            let (own, has_own) = if on { (key::POWER_ON, has_on) } else { (key::POWER_OFF, has_off) };
            Some(if has_own || as_the_box_has_it { own } else { key::POWER }.to_string())
        });
        Self { inner, status, keys, volume, source, power, presses }
    }

    pub(crate) fn through(&self) -> &Through {
        &self.inner.through
    }
}

/// Makes presses of what a port is asked, for as long as the driver runs.
fn forward<I: Send + 'static>(mut intents: mpsc::UnboundedReceiver<I>, presses: mpsc::UnboundedSender<Press>, mut key: impl FnMut(I) -> Option<String> + Send + 'static) {
    tokio::spawn(async move {
        while let Some(intent) = intents.recv().await {
            if let Some(key) = key(intent) {
                if presses.send(Press { key, at: Instant::now() }).is_err() {
                    return;
                }
            }
        }
    });
}

/// Sends the keys pressed, one after the other.
async fn press(inner: Arc<Inner>, mut queued: mpsc::UnboundedReceiver<Press>) {
    // When a digit did not go out: a number without one of its digits is another one, so the rest of it stays here too.
    let mut cut_off = None::<Instant>;
    while let Some(Press { key, at }) = queued.recv().await {
        let is_digit = key.starts_with("digit_");
        if is_digit && cut_off.is_some_and(|at| at.elapsed() < NUMBER_GOES_ON) {
            cut_off = Some(Instant::now());
            continue;
        }
        if at.elapsed() > STALE && !is_digit {
            tracing::info!("infrared {key}: dropped, the ones before it took too long");
            continue;
        }
        let sent = if inner.through.is_set() && !inner.codes.contains_key(&key) {
            through_within(if is_digit { DIGIT_WITHIN } else { PRESS_GAP }, &inner, &key).await
        } else {
            inner.send(&key).await
        };
        if let Err(e) = sent {
            tracing::warn!("infrared {key}: {e}");
            if is_digit {
                cut_off = Some(Instant::now());
            }
        }
    }
}

/// Sends a key through the activity, and waits no longer than that for its answer: a slow device does not hold up the next key.
async fn through_within(within: Duration, inner: &Arc<Inner>, key: &str) -> Result<(), String> {
    let mut call = Box::pin({
        let (inner, key) = (inner.clone(), key.to_string());
        async move { inner.send(&key).await }
    });
    if let Ok(answer) = tokio::time::timeout(within, &mut call).await {
        return answer;
    }
    let key = key.to_string();
    tokio::spawn(async move {
        if let Err(e) = call.await {
            tracing::warn!("infrared {key}: {e}");
        }
    });
    Ok(())
}

/// Keeps the status of keys that go through an activity, and of those learned besides.
async fn watch_over_activity(inner: Arc<Inner>, status: watch::Sender<Status>) {
    let learned: Vec<usize> = inner.codes.keys().filter_map(|id| id.strip_prefix("digit_")?.parse().ok()).collect();
    let mut remote = inner.remote.subscribe();
    loop {
        remote.borrow_and_update();
        // Before it is looked at: what changes meanwhile is news.
        let mut news = inner.through.news();
        let (mut now, mut is_all) = inner.through.look(&learned).await;
        if now.health == Health::Up && !inner.codes.is_empty() {
            let waits_for_remote = inner.remote.borrow().is_none() && inner.blaster.is_none();
            match inner.find().await {
                Ok(_) => {}
                Err(_) if waits_for_remote => now = Status::new(Health::Connecting),
                Err(why) => (now, is_all) = (Status::with(Health::Down, why), false),
            }
        }
        status.send_if_modified(|s| std::mem::replace(s, now.clone()) != now);
        let look_again = async {
            if is_all {
                std::future::pending::<()>().await;
            }
            tokio::time::sleep(LOOK_AGAIN).await;
        };
        tokio::select! {
            () = news.wait(&inner.through) => {}
            () = look_again => {}
            changed = remote.changed() => if changed.is_err() { return },
            () = status.closed() => return,
        }
    }
}

/// Keeps the status: whether there is anything to send, and something to send it with.
async fn watch_over(inner: Arc<Inner>, status: watch::Sender<Status>, bare: &str) {
    if inner.through.is_set() {
        return watch_over_activity(inner, status).await;
    }
    if inner.codes.is_empty() {
        status.send_replace(Status::with(Health::NotSetUp, bare));
        return status.closed().await;
    }
    let mut remote = inner.remote.subscribe();
    let mut backoff = Backoff::new();
    loop {
        let waits_for_remote = inner.remote.borrow().is_none() && inner.blaster.is_none();
        backoff.begin_attempt();
        let now = match inner.find().await {
            _ if waits_for_remote => Status::new(Health::Connecting),
            Ok(_) => Status::new(Health::Up),
            Err(why) => Status::with(Health::Down, why),
        };
        let up = now.health == Health::Up;
        status.send_if_modified(|s| std::mem::replace(s, now.clone()) != now);
        if up {
            backoff = Backoff::new();
        }
        let look_again = async {
            // While it is up, a key that does not go out is what tells otherwise.
            if up {
                while inner.way.lock().unwrap().is_some() {
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            } else {
                tokio::time::sleep(backoff.delay()).await;
            }
        };
        tokio::select! {
            () = look_again => {}
            changed = remote.changed() => if changed.is_err() { return },
            () = status.closed() => return,
        }
    }
}

impl Driver for Infrared {
    fn spec(&self) -> &'static Spec {
        &SPEC
    }

    fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    fn remote(&self) -> Option<mpsc::UnboundedSender<RemoteKey>> {
        Some(self.keys.clone())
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

    fn activate(&self, target: &str) -> Option<ActivatePort> {
        let key = target.strip_prefix(COMMAND).filter(|k| self.inner.codes.contains_key(*k))?.to_string();
        let (tx, activations) = mpsc::unbounded_channel();
        forward(activations, self.presses.clone(), move |Activate| Some(key.clone()));
        Some(tx)
    }

    fn infrared(&self, remote: Option<Arc<dyn Remote>>) {
        *self.inner.way.lock().unwrap() = None;
        self.inner.remote.send_replace(remote);
    }

    fn learn(&self) -> Option<Lesson> {
        let inner = self.inner.clone();
        Some(Box::pin(async move { inner.learn().await.map(|code| code.to_string()) }))
    }

    fn try_key(&self, id: &str) -> Option<Trial> {
        let (inner, id) = (self.inner.clone(), id.to_string());
        Some(Box::pin(async move { inner.send(&id).await }))
    }

    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        Box::pin(async move {
            match kind {
                TargetKind::Command => self.inner.codes.keys().map(|id| Target { id: format!("{COMMAND}{id}"), name: name_of(id) }).collect(),
                TargetKind::Emitter => {
                    let ports = match &self.inner.blaster {
                        Some(b) => b.ports().await.map_err(|e| tracing::warn!("infrared blaster: {e}")).unwrap_or_default(),
                        None => Vec::new(),
                    };
                    let blaster = ports.into_iter().map(|p| Target { name: format!("Global Caché · {p}"), id: format!("{BLASTER}{p}") });
                    let emitters = self.inner.emitters().await.map_err(|e| tracing::warn!("infrared emitters: {e}")).map(|(_, e)| e).unwrap_or_default();
                    let own = emitters.into_iter().flat_map(|e| {
                        // One output is the emitter itself; with several, the emitter's usual one is offered first.
                        let several = if e.ports.len() > 1 { e.ports } else { Vec::new() };
                        let ports = several.into_iter().map(|p| Target { id: format!("{}{PORT}{}", e.id, p.id), name: format!("{} · {}", e.name, p.name) }).collect::<Vec<_>>();
                        std::iter::once(Target { id: e.id, name: e.name }).chain(ports)
                    });
                    own.chain(blaster).collect()
                }
                _ => Vec::new(),
            }
        })
    }
}
