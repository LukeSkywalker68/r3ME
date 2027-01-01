//! `FakeDriver`: a driver with every port, for testing routing with no program behind it. Tests set what it shows
//! and read back what it was sent.

use r3cui_sdk::api::*;
use r3cui_sdk::DriverEntry;
use crate::registry::Registry;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::sync::{mpsc, watch};

pub const FAKE_HOST: &str = "host";

pub static FAKE_GLOBAL: Spec = Spec { id: "fake-global", name: "Fake", trademark: Trademark::None, icon: "", fields: &[], address: None, provides: Provides { global: true, actions: &[TargetKind::Script, TargetKind::Button, TargetKind::Scene], ..Provides::NOTHING }, pairing: None, many: false, taught: None, apps: &[] };
pub static FAKE_PLAYER: Spec = Spec {
    id: "fake-player",
    name: "Fake",
    trademark: Trademark::None,
    icon: "",
    fields: &[Field { key: FAKE_HOST, label: "Host", kind: FieldKind::Text, required: true, default: None }],
    provides: Provides { remote: true, ui: true, links: true, ..Provides::NOTHING },
    address: Some(FAKE_HOST),
    pairing: None,
    many: false,
    taught: None,
    apps: &[],
};

pub const FAKE_PAIRABLE_CREDENTIAL: &str = "credential";
pub static FAKE_PAIRABLE: Spec = Spec {
    id: "fake-pairable",
    name: "Pairable",
    trademark: Trademark::None,
    icon: "",
    fields: &[
        Field { key: FAKE_HOST, label: "Host", kind: FieldKind::Text, required: true, default: None },
        VIEWER_FIELD,
        Field { key: FAKE_PAIRABLE_CREDENTIAL, label: "Credential", kind: FieldKind::Credential, required: false, default: None },
    ],
    provides: Provides { remote: true, ui: true, power: true, links: true, names_front: true, actions: &[TargetKind::App], ..Provides::NOTHING },
    address: Some(FAKE_HOST),
    pairing: Some(Pairing::Typed { code_len: 6 }),
    many: false,
    taught: None,
    apps: &[],
};

/// A device by itself: global volume, inputs and power, taught its keys, and there may be several.
pub static FAKE_DEVICE: Spec = Spec {
    id: "fake-device",
    name: "Device",
    trademark: Trademark::None,
    icon: "",
    fields: &[Field { key: NAME, label: "Name", kind: FieldKind::Text, required: true, default: Some("Device") }],
    provides: Provides { remote: true, volume: true, source: true, power: true, actions: &[TargetKind::Command], ..Provides::NOTHING },
    address: None,
    pairing: None,
    many: true,
    taught: Some(Taught { keys: &[TaughtKey { id: "up", label: "Up", section: "Arrows" }, TaughtKey { id: "down", label: "Down", section: "" }] }),
    apps: &[],
};

/// A device whose inputs bring their own buttons, as activities do.
pub static FAKE_OWN_KEYS: Spec = Spec { id: "fake-own-keys", name: "Own keys", trademark: Trademark::None, icon: "", fields: &[], address: None, provides: Provides { remote: true, ui: true, source: true, power: true, own_keys: true, ..Provides::NOTHING }, pairing: None, many: false, taught: None, apps: &[] };

/// A driver of an app that runs on boxes, as a media server's is.
pub static FAKE_APP: Spec = Spec { id: "fake-app", name: "Films", trademark: Trademark::None, icon: "", fields: &[VIEWER_FIELD], address: None, provides: Provides { remote: true, ui: true, library: true, ..Provides::NOTHING }, pairing: None, many: false, taught: None, apps: &["org.example.films"] };

/// Another of these, with an app of its own.
pub static FAKE_APP_TOO: Spec = Spec { id: "fake-app-too", name: "Series", apps: &["org.example.series"], ..FAKE_APP };

/// The channels of a TV app.
pub static FAKE_TV: Spec = Spec { id: "fake-tv", name: "Channels", provides: Provides { remote: true, ui: true, library: true, channels: true, ..Provides::NOTHING }, apps: &["org.example.tv"], ..FAKE_APP };

/// A box that names only the app that plays.
pub static FAKE_BOX: Spec = Spec { id: "fake-box", name: "Telly", trademark: Trademark::None, icon: "", fields: &[], address: None, provides: Provides { remote: true, ui: true, links: true, ..Provides::NOTHING }, pairing: None, many: false, taught: None, apps: &[] };

/// The same, and it is known where it is.
pub static FAKE_PLACED: Spec = Spec { id: "fake-placed", name: "Placed", fields: &[Field { key: FAKE_HOST, label: "Host", kind: FieldKind::Text, required: true, default: None }], address: Some(FAKE_HOST), ..FAKE_BOX };

/// The same, and it opens apps.
pub static FAKE_PAD: Spec = Spec { id: "fake-pad", name: "Pad", provides: Provides { remote: true, ..Provides::NOTHING }, ..FAKE_BOX };
pub static FAKE_WAKER: Spec = Spec { id: "fake-waker", name: "Waker", provides: Provides { remote: true, ui: true, links: true, actions: &[TargetKind::App], ..Provides::NOTHING }, ..FAKE_BOX };

/// The channels of an aerial, whose TV says nothing back.
pub static FAKE_AERIAL: Spec = Spec { id: "fake-aerial", name: "Aerial", provides: Provides { remote: true, ui: true, channels: true, ..Provides::NOTHING }, ..FAKE_BOX };

/// It has lamps, some of which may be left out.
pub static FAKE_LAMPS: Spec = Spec { id: "fake-lamps", name: "Lamps", fields: &[Field { key: "left_out", label: "Lights", kind: FieldKind::AllBut(TargetKind::Light), required: false, default: None }], provides: Provides::NOTHING, ..FAKE_BOX };

#[derive(Clone)]
pub struct FakeDriver(Arc<Inner>);

struct Inner {
    spec: &'static Spec,
    status: watch::Sender<Status>,
    volume: (watch::Sender<Option<Volume>>, Mutex<mpsc::UnboundedReceiver<VolumeIntent>>, VolumePort),
    source: (watch::Sender<Option<Sources>>, Mutex<mpsc::UnboundedReceiver<SourceIntent>>, SourcePort),
    power: (watch::Sender<Option<Power>>, Mutex<mpsc::UnboundedReceiver<PowerIntent>>, PowerPort),
    ui: (watch::Sender<Stage>, Mutex<mpsc::UnboundedReceiver<UiIntent>>, UiPort),
    keys: (mpsc::UnboundedSender<RemoteKey>, Mutex<mpsc::UnboundedReceiver<RemoteKey>>),
    bound: Mutex<Vec<String>>,
    activations: Mutex<Vec<(String, mpsc::UnboundedReceiver<Activate>)>>,
    renewed: watch::Sender<Paired>,
    /// What the next lessons end with.
    lessons: Mutex<Vec<Result<String, String>>>,
    tried: Mutex<Vec<String>>,
    infrared: Mutex<Option<Arc<dyn r3cui_sdk::infrared::Infrared>>>,
    activities: Mutex<Option<Arc<dyn r3cui_sdk::activities::Activities>>>,
    /// The one it is watched with.
    activity: Mutex<Option<String>>,
    progress: watch::Sender<Option<Progress>>,
    under_way: watch::Sender<bool>,
    links: Mutex<Option<Arc<dyn Links>>>,
    opened: Mutex<Vec<String>>,
    /// The apps this one was told to open, and why it does not, if it does not.
    apps: Mutex<Vec<String>>,
    /// Those of them that it came to.
    there: Mutex<Vec<String>>,
    refuses: Mutex<Option<String>>,
    /// It answers to that.
    answers: watch::Sender<bool>,
    targets: Mutex<Vec<Target>>,
    /// Apps it knows a better name for: the target, the guess at it, and what it is called.
    names: Mutex<Vec<[String; 3]>>,
    learned: watch::Sender<u64>,
    on: watch::Sender<Vec<String>>,
    lights: Lamps,
    sound: Mutex<Option<watch::Sender<Sound>>>,
}

type Lamps = (watch::Sender<Option<Vec<Light>>>, Mutex<mpsc::UnboundedReceiver<LightsIntent>>, LightsPort);

fn drain<T>(rx: &Mutex<mpsc::UnboundedReceiver<T>>) -> Vec<T> {
    let mut rx = rx.lock().unwrap();
    std::iter::from_fn(|| rx.try_recv().ok()).collect()
}

impl FakeDriver {
    pub fn new(spec: &'static Spec) -> Self {
        let (v, vr, vp) = port(None);
        let (s, sr, sp) = port(None);
        let (pw, pwr, pwp) = port(None);
        let (u, ur, up) = port(Stage::default());
        let (ktx, krx) = mpsc::unbounded_channel();
        let (l, lr, lp) = port(None);
        Self(Arc::new(Inner {
            spec,
            status: watch::channel(Status::new(Health::Connecting)).0,
            volume: (v, Mutex::new(vr), vp),
            source: (s, Mutex::new(sr), sp),
            power: (pw, Mutex::new(pwr), pwp),
            ui: (u, Mutex::new(ur), up),
            keys: (ktx, Mutex::new(krx)),
            bound: Mutex::default(),
            activations: Mutex::default(),
            renewed: watch::channel(Vec::new()).0,
            lessons: Mutex::default(),
            tried: Mutex::default(),
            infrared: Mutex::default(),
            activities: Mutex::default(),
            activity: Mutex::default(),
            progress: watch::channel(None).0,
            under_way: watch::channel(false).0,
            links: Mutex::default(),
            opened: Mutex::default(),
            apps: Mutex::default(),
            there: Mutex::default(),
            refuses: Mutex::default(),
            answers: watch::channel(true).0,
            targets: Mutex::default(),
            names: Mutex::default(),
            learned: watch::channel(0).0,
            on: watch::channel(Vec::new()).0,
            lights: (l, Mutex::new(lr), lp),
            sound: Mutex::default(),
        }))
    }

    pub fn set_status(&self, s: Status) {
        self.0.status.send_replace(s);
    }

    pub fn set_volume(&self, v: Volume) {
        self.0.volume.0.send_replace(Some(v));
    }

    pub fn set_activity(&self, name: Option<&str>) {
        *self.0.activity.lock().unwrap() = name.map(str::to_string);
    }

    pub fn set_sources(&self, s: Sources) {
        self.0.source.0.send_replace(Some(s));
    }

    pub fn set_power(&self, p: Power) {
        self.0.power.0.send_replace(Some(p));
    }

    pub fn set_lights(&self, all: Vec<Light>) {
        self.0.lights.0.send_replace(Some(all));
    }

    /// It is an AV receiver from here on.
    pub fn set_sound(&self, sound: Sound) {
        *self.0.sound.lock().unwrap() = Some(watch::channel(sound).0);
    }

    pub fn lights_intents(&self) -> Vec<LightsIntent> {
        drain(&self.0.lights.1)
    }

    pub fn set_stage(&self, s: Stage) {
        self.0.ui.0.send_replace(s);
    }

    /// What any field of it can point at.
    pub fn set_targets(&self, targets: Vec<Target>) {
        *self.0.targets.lock().unwrap() = targets;
    }

    /// The driver has renewed its credentials by itself.
    pub fn renew(&self, fields: Paired) {
        self.0.renewed.send_replace(fields);
    }

    /// What the next lesson ends with; one with nothing left to give waits for ever.
    pub fn teach(&self, code: Result<&str, &str>) {
        self.0.lessons.lock().unwrap().push(code.map(str::to_string).map_err(str::to_string));
    }

    /// The keys tried out, in order.
    pub fn tried(&self) -> Vec<String> {
        self.0.tried.lock().unwrap().clone()
    }

    pub fn has_infrared(&self) -> bool {
        self.0.infrared.lock().unwrap().is_some()
    }

    pub fn has_activities(&self) -> bool {
        self.0.activities.lock().unwrap().is_some()
    }

    /// What opens links on the box the user watches, as the host handed it over.
    pub fn handed_links(&self) -> Option<Arc<dyn Links>> {
        self.0.links.lock().unwrap().clone()
    }

    /// The links this one was told to open.
    pub fn links_opened(&self) -> Vec<String> {
        self.0.opened.lock().unwrap().clone()
    }

    /// The apps this one was told to open, by their targets.
    pub fn apps_opened(&self) -> Vec<String> {
        self.0.apps.lock().unwrap().clone()
    }

    /// It learns that the app `target`, which was `called` this by a guess, has another name.
    pub fn learn(&self, target: &str, called: &str, name: &str) {
        self.0.names.lock().unwrap().push([target, called, name].map(String::from));
        self.0.learned.send_modify(|n| *n += 1);
    }

    /// Those of them that were not given up before `answer`.
    pub fn apps_there(&self) -> Vec<String> {
        self.0.there.lock().unwrap().clone()
    }

    /// Opens no app from here on, for this reason.
    pub fn refuse(&self, why: &str) {
        *self.0.refuses.lock().unwrap() = Some(why.into());
    }

    /// How opening an app went is not told until `answer`.
    pub fn hold_answers(&self) {
        self.0.answers.send_replace(false);
    }

    pub fn answer(&self) {
        self.0.answers.send_replace(true);
    }

    pub fn set_progress(&self, p: Option<Progress>) {
        self.0.progress.send_replace(p);
    }

    /// These inputs are on; only one whose inputs bring their own buttons says so.
    pub fn set_inputs_on(&self, names: &[&str]) {
        self.0.on.send_replace(names.iter().map(|n| n.to_string()).collect());
    }

    pub fn set_under_way(&self, yes: bool) {
        self.0.under_way.send_replace(yes);
    }

    pub fn keys(&self) -> Vec<RemoteKey> {
        drain(&self.0.keys.1)
    }

    pub fn volume_intents(&self) -> Vec<VolumeIntent> {
        drain(&self.0.volume.1)
    }

    pub fn source_intents(&self) -> Vec<SourceIntent> {
        drain(&self.0.source.1)
    }

    pub fn power_intents(&self) -> Vec<PowerIntent> {
        drain(&self.0.power.1)
    }

    pub fn ui_intents(&self) -> Vec<UiIntent> {
        drain(&self.0.ui.1)
    }

    /// The targets that were activated, in order.
    pub fn activated(&self) -> Vec<String> {
        let mut all = self.0.activations.lock().unwrap();
        let mut done = Vec::new();
        for (target, rx) in all.iter_mut() {
            while rx.try_recv().is_ok() {
                done.push(target.clone());
            }
        }
        done
    }

    /// The targets global control was bound to, in order.
    pub fn targets_bound(&self) -> Vec<String> {
        self.0.bound.lock().unwrap().clone()
    }
}

impl Driver for FakeDriver {
    fn spec(&self) -> &'static Spec {
        self.0.spec
    }

    fn status(&self) -> watch::Receiver<Status> {
        self.0.status.subscribe()
    }

    fn volume(&self, target: &str) -> Option<VolumePort> {
        self.0.bound.lock().unwrap().push(target.to_string());
        Some(self.0.volume.2.clone())
    }

    fn source(&self, target: &str) -> Option<SourcePort> {
        self.0.bound.lock().unwrap().push(target.to_string());
        Some(self.0.source.2.clone())
    }

    fn power(&self, target: &str) -> Option<PowerPort> {
        self.0.bound.lock().unwrap().push(target.to_string());
        Some(self.0.power.2.clone())
    }

    fn sound(&self) -> Option<watch::Receiver<Sound>> {
        self.0.sound.lock().unwrap().as_ref().map(watch::Sender::subscribe)
    }

    fn lights(&self) -> Option<LightsPort> {
        Some(self.0.lights.2.clone())
    }

    fn activate(&self, target: &str) -> Option<ActivatePort> {
        let (tx, rx) = mpsc::unbounded_channel();
        self.0.activations.lock().unwrap().push((target.to_string(), rx));
        Some(tx)
    }

    fn remote(&self) -> Option<mpsc::UnboundedSender<RemoteKey>> {
        Some(self.0.keys.0.clone())
    }

    fn ui(&self) -> Option<UiPort> {
        Some(self.0.ui.2.clone())
    }

    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        Some(self.0.renewed.subscribe())
    }

    fn learn(&self) -> Option<Lesson> {
        let mut lessons = self.0.lessons.lock().unwrap();
        let next = (!lessons.is_empty()).then(|| lessons.remove(0));
        Some(Box::pin(async move {
            match next {
                Some(code) => code,
                None => std::future::pending().await,
            }
        }))
    }

    fn try_key(&self, id: &str) -> Option<Trial> {
        self.0.tried.lock().unwrap().push(id.to_string());
        Some(Box::pin(async { Ok(()) }))
    }

    fn infrared(&self, remote: Option<Arc<dyn r3cui_sdk::infrared::Infrared>>) {
        *self.0.infrared.lock().unwrap() = remote;
    }

    fn activities(&self, remote: Option<Arc<dyn r3cui_sdk::activities::Activities>>) {
        *self.0.activities.lock().unwrap() = remote;
    }

    fn activity(&self) -> Option<String> {
        self.0.activity.lock().unwrap().clone()
    }

    fn links(&self, boxes: Arc<dyn Links>) {
        *self.0.links.lock().unwrap() = Some(boxes);
    }

    fn open_link(&self, link: &str) -> Option<r3cui_sdk::infrared::Answer<()>> {
        self.0.opened.lock().unwrap().push(link.to_string());
        Some(Box::pin(async { Ok(()) }))
    }

    fn open_app(&self, target: &str) -> Option<r3cui_sdk::infrared::Answer<()>> {
        self.0.spec.provides.actions.contains(&TargetKind::App).then_some(())?;
        self.0.apps.lock().unwrap().push(target.to_string());
        let answer = self.0.refuses.lock().unwrap().clone().map_or(Ok(()), Err);
        let (mut answers, inner, target) = (self.0.answers.subscribe(), self.0.clone(), target.to_string());
        Some(Box::pin(async move {
            let _ = answers.wait_for(|yes| *yes).await;
            inner.there.lock().unwrap().push(target);
            answer
        }))
    }

    fn app_name(&self, target: &str, called: &str) -> Option<String> {
        self.0.names.lock().unwrap().iter().find(|[of, guess, _]| of == target && guess == called).map(|[_, _, name]| name.clone())
    }

    fn learned(&self) -> Option<watch::Receiver<u64>> {
        Some(self.0.learned.subscribe())
    }

    fn targets(&self, _kind: TargetKind) -> Targets<'_> {
        Box::pin(async { self.0.targets.lock().unwrap().clone() })
    }

    fn progress(&self) -> Option<watch::Receiver<Option<Progress>>> {
        Some(self.0.progress.subscribe())
    }

    fn under_way(&self) -> Option<watch::Receiver<bool>> {
        Some(self.0.under_way.subscribe())
    }

    fn inputs_on(&self) -> Option<watch::Receiver<Vec<String>>> {
        self.0.spec.provides.own_keys.then(|| self.0.on.subscribe())
    }
}

/// The fakes a registry started, by driver type, and how often each was started.
#[derive(Clone, Default)]
pub struct Fakes(Arc<Mutex<HashMap<String, (FakeDriver, usize)>>>);

impl Fakes {
    pub fn registry(&self) -> Registry {
        self.registry_of(&[&FAKE_GLOBAL, &FAKE_PLAYER, &FAKE_PAIRABLE, &FAKE_DEVICE, &FAKE_OWN_KEYS, &FAKE_APP])
    }

    /// One with these alone.
    pub fn registry_of(&self, specs: &[&'static Spec]) -> Registry {
        let start = |spec: &'static Spec| -> crate::registry::Start {
            let fakes = self.clone();
            Box::new(move |e: &DriverEntry| {
                let fake = FakeDriver::new(spec);
                let mut all = fakes.0.lock().unwrap();
                let starts = all.get(&e.kind).map_or(0, |(_, n)| *n);
                all.insert(e.kind.clone(), (fake.clone(), starts + 1));
                Arc::new(fake)
            })
        };
        specs.iter().fold(Registry::new(), |all, spec| all.with(spec, start(spec)))
    }

    pub fn get(&self, kind: &str) -> FakeDriver {
        self.0.lock().unwrap()[kind].0.clone()
    }

    pub fn started(&self, kind: &str) -> usize {
        self.0.lock().unwrap().get(kind).map_or(0, |(_, n)| *n)
    }
}
