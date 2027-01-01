//! Runs the drivers `modules.json` sets up and routes between them and the frontend: global control to its
//! bindings, keys and the stage to the current input's slots. The frontend sees ports and inputs, never a driver.

use r3cui_sdk::activities::Activities;
use r3cui_sdk::infrared::Infrared;
use r3cui_sdk::api::{Activate, Climate, ClimateIntent, Driver, KeyLight, Library, Light, LightsIntent, LinkBox, Media, Picture, Power, PowerIntent, PowerPort, Progress, RemoteKey, SourceIntent, SourcePort, Sources, Spec, Stage, Status, Target, TargetKind, Targets, Typing, TypingIntent, TypingPort, UiIntent, UiPort, Voice, VoiceIntent, VoicePort, Volume, VolumeIntent, VolumePort, VIEWER};
use r3cui_sdk::spot::{is_called_after, Spot};
use crate::config::{Binding, DriverEntry, Modules, Role};
use crate::home::Home;
use crate::inputs::{self, Input};
use crate::boxes::Boxes;
use crate::registry::Registry;
use crate::beside::{Beside, Fronts, Launch, Opening, Page, Word};
use buttons::Button;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::watch;
use tokio::task::{JoinHandle, JoinSet};

struct Running {
    entry: DriverEntry,
    driver: Arc<dyn Driver>,
    /// Which start this is, so a port from before a restart is known to be stale.
    start: u64,
}

impl Running {
    /// Whether it can run on with this setup. Whose playback a box shows is for the drivers of its apps to know.
    fn goes_on_with(&self, entry: &DriverEntry) -> bool {
        let rest = |entry: &DriverEntry| {
            let mut entry = entry.clone();
            entry.fields.remove(VIEWER);
            entry
        };
        self.entry == *entry || self.driver.spec().provides.links && rest(&self.entry) == rest(entry)
    }
}

/// A global control port, with what it was bound to.
struct Bound<P> {
    port: P,
    start: u64,
    target: String,
}

/// A key given an action, as the screen shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct KeyHold {
    pub key: Button,
    pub name: String,
    pub mark: &'static str,
}

/// What plays on another device than the one whose screen is on.
#[derive(Clone, Debug, PartialEq)]
pub struct Elsewhere {
    /// The driver of that device.
    pub on: String,
    pub media: Media,
    /// The input with its screen, by id, if there is one.
    pub input: Option<String>,
}

pub struct Host {
    registry: Registry,
    modules: Modules,
    running: BTreeMap<String, Running>,
    volume: Option<Bound<VolumePort>>,
    source: Option<Bound<SourcePort>>,
    power: Option<Bound<PowerPort>>,
    voice: Option<Bound<VoicePort>>,
    key_light: Option<watch::Receiver<Option<KeyLight>>>,
    /// Bumped whenever anything a driver shows changes.
    changed: watch::Sender<u64>,
    forwarders: Vec<JoinHandle<()>>,
    starts: u64,
    /// The drivers told that they are on screen, and whether they were told the remote is awake.
    shown: BTreeMap<String, bool>,
    /// The user sees nothing, whatever the drivers were told: on its charger the remote follows what plays all the same.
    is_dark: bool,
    /// The remote's own infrared, while its core is there.
    infrared: Option<Arc<dyn Infrared>>,
    /// Its activities, likewise.
    activities: Option<Arc<dyn Activities>>,
    /// The boxes set up, for drivers whose own app runs on one.
    boxes: Arc<Boxes>,
    /// The library beside the input's own screen, and the page the user is on.
    beside: Option<Beside>,
    page: Page,
    /// The app opened from here last, and how many were.
    launch: Option<Launch>,
    launches: u32,
    /// The one whose library that is to be.
    opening: Option<Opening>,
    /// What is known of the app in front on a box that does not always say it, and the drivers that find out about theirs,
    /// by their starts.
    fronts: Fronts,
    looks: BTreeMap<String, u64>,
    /// Where the user is led to, until it was asked for.
    leads: Option<Page>,
    /// Where else something played last: it is still told of once that is paused.
    elsewhere: Option<String>,
}

impl Host {
    /// Must be called within a tokio runtime: drivers start their tasks here.
    pub fn new(registry: Registry, modules: Modules) -> Self {
        let mut host = Self {
            registry,
            modules: Modules::default(),
            running: BTreeMap::new(),
            volume: None,
            source: None,
            power: None,
            voice: None,
            key_light: None,
            changed: watch::channel(0).0,
            forwarders: Vec::new(),
            starts: 0,
            shown: BTreeMap::new(),
            is_dark: false,
            infrared: None,
            activities: None,
            boxes: Arc::default(),
            beside: None,
            page: Page::Screen,
            launch: None,
            launches: 0,
            opening: None,
            fronts: Fronts::default(),
            looks: BTreeMap::new(),
            leads: None,
            elsewhere: None,
        };
        host.apply(modules);
        host
    }

    pub fn registry(&self) -> &Registry {
        &self.registry
    }

    pub fn modules(&self) -> &Modules {
        &self.modules
    }

    /// Changes to the setup: drivers whose settings changed restart, removed ones stop, and every binding is made
    /// again.
    pub fn apply(&mut self, modules: Modules) {
        self.running.retain(|id, r| modules.drivers.get(id).is_some_and(|entry| r.goes_on_with(entry)));
        for (id, entry) in &modules.drivers {
            if let Some(r) = self.running.get_mut(id) {
                r.entry.clone_from(entry);
                continue;
            }
            match self.registry.start(entry) {
                Some(driver) => {
                    tracing::info!("driver {id} ({}) started", entry.kind);
                    self.starts += 1;
                    driver.infrared(self.infrared.clone());
                    driver.activities(self.activities.clone());
                    driver.links(self.boxes.clone());
                    // A new one has been told nothing yet.
                    self.shown.remove(id);
                    self.running.insert(id.clone(), Running { entry: entry.clone(), driver, start: self.starts });
                }
                None => tracing::warn!("driver {id}: no driver type {:?}", entry.kind),
            }
        }
        self.shown.retain(|id, _| self.running.contains_key(id));
        self.looks.retain(|id, _| self.running.contains_key(id));
        self.modules = modules;
        for (id, r) in self.running.iter().filter(|(_, r)| r.driver.spec().provides.channels) {
            r.driver.keep(self.modules.pins(id).iter().map(|p| Target { id: p.target.clone(), name: p.name.clone() }).collect());
        }
        self.bind();
    }

    /// The remote's core is there with its infrared, or gone: the drivers that send with it are told.
    pub fn set_infrared(&mut self, infrared: Option<Arc<dyn Infrared>>) {
        self.infrared = infrared;
        for r in self.running.values() {
            r.driver.infrared(self.infrared.clone());
        }
    }

    /// The remote's core is there with its activities, or gone.
    pub fn set_activities(&mut self, activities: Option<Arc<dyn Activities>>) {
        self.activities = activities;
        for r in self.running.values() {
            r.driver.activities(self.activities.clone());
        }
    }

    /// What the driver `id` is called: its own name when there can be several of its type, else its type's.
    pub fn name_of(&self, id: &str) -> String {
        let Some(entry) = self.modules.drivers.get(id) else { return id.to_string() };
        let Some(spec) = self.registry.spec(&entry.kind) else { return id.to_string() };
        entry.text(r3cui_sdk::api::NAME).filter(|_| spec.many).unwrap_or_else(|| spec.name.to_string())
    }

    /// Takes credentials the drivers have renewed by themselves into the setup, for it to be saved; the drivers run on.
    /// Whether there were any.
    pub fn keep_renewed(&mut self) -> bool {
        let mut any = false;
        for (id, r) in &mut self.running {
            let Some(renewed) = r.driver.renewed() else { continue };
            let Some(spec) = self.registry.spec(&r.entry.kind) else { continue };
            for (key, value) in renewed.borrow().iter() {
                if spec.field(key).is_some() && r.entry.text(key).unwrap_or_default() != *value {
                    self.modules.set_field(id, spec.field(key).expect("just found"), value);
                    any = true;
                }
            }
            if let Some(entry) = self.modules.drivers.get(id) {
                r.entry = entry.clone();
            }
        }
        any
    }

    /// Gives the apps that are pinned, or that a held key opens, the name their box has for them, where theirs was only a
    /// guess. Which changed, by their drivers, with their names from here on: the setup is to be saved then.
    pub fn keep_names(&mut self) -> Vec<(String, Target)> {
        let mut changed = Vec::new();
        let driver = |id: &str| self.running.get(id).map(|r| &r.driver);
        let mut goes_by = |of: &str, target: &str, name: &mut String, real: Option<String>| {
            if let Some(real) = real {
                name.clone_from(&real);
                changed.push((of.to_string(), Target { id: target.into(), name: real }));
            }
        };
        for (of, pins) in &mut self.modules.pins {
            for pin in pins {
                let real = driver(of).and_then(|d| d.pinned_name(&pin.target, &pin.name));
                if let Some(real) = &real {
                    self.modules.home.rename(&Home::app(&pin.name), &Home::app(real));
                }
                goes_by(of, &pin.target, &mut pin.name, real);
            }
        }
        for hold in self.modules.global.holds.values_mut().filter(|h| !h.own_name) {
            let Binding { driver: of, target } = &hold.binding;
            let real = driver(of).and_then(|d| d.app_name(target, &hold.name));
            goes_by(of, target, &mut hold.name, real);
        }
        changed
    }

    fn bind(&mut self) {
        for f in self.forwarders.drain(..) {
            f.abort();
        }
        // A binding that hasn't changed keeps its port: a new one starts empty until the driver fills it, and the
        // inputs would blink out meanwhile.
        self.volume = rebind(self.volume.take(), &self.modules.global.volume, &self.running, |d, t| d.volume(t));
        self.source = rebind(self.source.take(), &self.modules.global.source, &self.running, |d, t| d.source(t));
        self.power = rebind(self.power.take(), &self.modules.power_binding().cloned(), &self.running, |d, t| d.power(t));
        self.voice = rebind(self.voice.take(), &self.modules.global.voice, &self.running, |d, t| d.voice(t));
        self.key_light = self.running.values().find_map(|r| r.driver.key_light());
        let boxes = self.running.iter().filter(|(_, r)| r.driver.spec().provides.links);
        let viewer = |id: &String| self.modules.drivers.get(id).and_then(|e| e.text(VIEWER));
        let told = |id: &String| LinkBox { id: id.clone(), name: self.name_of(id), address: self.address(id).unwrap_or_default(), watched: false, here: false, digits: self.running.get(id).is_some_and(|r| r.driver.spec().provides.digits), viewer: viewer(id) };
        self.boxes.set(boxes.map(|(id, r)| (told(id), r.driver.clone())).collect());

        let changed = self.changed.clone();
        let mut watch_all = vec![forward(self.boxes.looked_at(), changed.clone())];
        if let Some(b) = &self.volume {
            watch_all.push(forward(b.port.view.clone(), changed.clone()));
        }
        if let Some(b) = &self.source {
            watch_all.push(forward(b.port.view.clone(), changed.clone()));
        }
        if let Some(b) = &self.power {
            watch_all.push(forward(b.port.view.clone(), changed.clone()));
        }
        if let Some(b) = &self.voice {
            watch_all.push(forward(b.port.view.clone(), changed.clone()));
        }
        if let Some(k) = &self.key_light {
            watch_all.push(forward(k.clone(), changed.clone()));
        }
        for r in self.running.values() {
            watch_all.push(forward(r.driver.status(), changed.clone()));
            if let Some(ui) = r.driver.ui() {
                watch_all.push(forward(ui.view, changed.clone()));
            }
            if let Some(renewed) = r.driver.renewed() {
                watch_all.push(forward(renewed, changed.clone()));
            }
            if let Some(climate) = r.driver.climate() {
                watch_all.push(forward(climate.view, changed.clone()));
            }
            if let Some(sound) = r.driver.sound() {
                watch_all.push(forward(sound, changed.clone()));
                watch_all.extend(r.driver.volume("").map(|port| forward(port.view, changed.clone())));
                watch_all.extend(r.driver.source("").map(|port| forward(port.view, changed.clone())));
                watch_all.extend(r.driver.power("").map(|port| forward(port.view, changed.clone())));
            }
            if let Some(lights) = r.driver.lights() {
                watch_all.push(forward(lights.view, changed.clone()));
            }
            if let Some(typing) = r.driver.typing() {
                watch_all.push(forward(typing.view, changed.clone()));
            }
            if let Some(learned) = r.driver.learned() {
                watch_all.push(forward(learned, changed.clone()));
            }
            if let Some(progress) = r.driver.progress() {
                watch_all.push(forward(progress, changed.clone()));
            }
            if let Some(under_way) = r.driver.under_way() {
                watch_all.push(forward(under_way, changed.clone()));
            }
            if let Some(on) = r.driver.inputs_on() {
                watch_all.push(forward(on, changed.clone()));
            }
        }
        self.forwarders = watch_all;
        self.changed.send_modify(|n| *n += 1);
    }

    /// Fires whenever there is something new to show.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.changed.subscribe()
    }

    pub(crate) fn drivers(&self) -> impl Iterator<Item = (&String, &Arc<dyn Driver>)> {
        self.running.iter().map(|(id, r)| (id, &r.driver))
    }

    pub fn driver(&self, id: &str) -> Option<Arc<dyn Driver>> {
        self.running.get(id).map(|r| r.driver.clone())
    }

    /// What a field of the driver `id` can point at. Who may be watching on a box is for the drivers of its apps to say.
    pub fn targets(&self, id: &str, kind: TargetKind) -> Option<Targets<'static>> {
        let own = self.running.get(id)?.driver.clone();
        if kind != TargetKind::Viewer || !own.spec().provides.links {
            return Some(Box::pin(async move { own.targets(kind).await }));
        }
        let asked: Vec<Arc<dyn Driver>> = self.running.values().map(|r| r.driver.clone()).filter(|d| !d.spec().apps.is_empty() && d.spec().field(VIEWER).is_some()).collect();
        Some(Box::pin(async move {
            let mut answers = JoinSet::new();
            for (at, driver) in asked.into_iter().enumerate() {
                answers.spawn(async move { (at, driver.targets(kind).await) });
            }
            let mut answers = answers.join_all().await;
            answers.sort_by_key(|(at, _)| *at);
            let mut all: Vec<Target> = Vec::new();
            for t in answers.into_iter().flat_map(|(_, found)| found) {
                // One person may use several of them.
                if !all.iter().any(|known| known.id.eq_ignore_ascii_case(&t.id)) {
                    all.push(t);
                }
            }
            all
        }))
    }

    pub fn volume(&self) -> Option<Volume> {
        self.volume.as_ref().and_then(|b| b.port.get())
    }

    pub fn has_volume(&self) -> bool {
        self.volume.is_some()
    }

    pub fn send_volume(&self, intent: VolumeIntent) -> bool {
        self.volume.as_ref().map(|b| b.port.send(intent)).is_some()
    }

    pub fn sources(&self) -> Option<Sources> {
        self.source.as_ref().and_then(|b| b.port.get())
    }

    /// An app that is still on its way is given up as the user goes elsewhere.
    pub fn send_source(&self, intent: SourceIntent) -> bool {
        self.launch.iter().for_each(Launch::give_up);
        self.source.as_ref().map(|b| b.port.send(intent)).is_some()
    }

    pub fn power(&self) -> Option<Power> {
        self.power.as_ref().and_then(|b| b.port.get())
    }

    /// So is it as they switch everything off, or it would wake its box again.
    pub fn send_power(&self, intent: PowerIntent) -> bool {
        if matches!(intent, PowerIntent::Set(false)) {
            self.launch.iter().for_each(Launch::give_up);
        }
        self.power.as_ref().map(|b| b.port.send(intent)).is_some()
    }

    /// The driver `role` is bound to gave it a port.
    pub fn bound(&self, role: Role) -> bool {
        match role {
            Role::Volume => self.volume.is_some(),
            Role::Source => self.source.is_some(),
            Role::Power => self.power.is_some(),
            Role::Voice => self.voice.is_some(),
        }
    }

    /// Something is set up to take voice.
    pub fn has_voice(&self) -> bool {
        self.voice.is_some()
    }

    pub fn voice(&self) -> Option<Voice> {
        self.voice.as_ref().and_then(|b| b.port.get())
    }

    pub fn send_voice(&self, intent: VoiceIntent) -> bool {
        self.voice.as_ref().map(|b| b.port.send(intent)).is_some()
    }

    /// The air conditioner, where a driver has one set up. While that is not connected yet, one that does not answer.
    pub fn climate(&self) -> Option<Climate> {
        self.running.values().find_map(|r| r.driver.climate()).map(|port| port.get().unwrap_or_default())
    }

    pub fn send_climate(&self, intent: ClimateIntent) {
        if let Some(port) = self.running.values().find_map(|r| r.driver.climate()) {
            port.send(intent);
        }
    }

    /// The lamps of the driver that has some; `None` while there are none to show.
    pub fn lights(&self) -> Option<Vec<Light>> {
        self.running.values().find_map(|r| r.driver.lights()?.get().filter(|all| !all.is_empty()))
    }

    pub fn send_lights(&self, intent: LightsIntent) {
        if let Some(port) = self.running.values().filter_map(|r| r.driver.lights()).find(|port| port.view.borrow().as_ref().is_some_and(|all| !all.is_empty())) {
            port.send(intent);
        }
    }

    pub fn key_light(&self) -> Option<KeyLight> {
        self.key_light.as_ref().and_then(|k| *k.borrow())
    }

    /// How far something asked for here, that takes several steps, has got.
    pub fn progress(&self) -> Option<Progress> {
        self.running.values().find_map(|r| r.driver.progress()?.borrow().clone())
    }

    /// The app opened from here last, if it did not open, and why. Its runs are counted apart from those of `progress`.
    pub fn not_opened(&self) -> Option<Progress> {
        self.launch.as_ref()?.failure()
    }

    /// Something asked for here is still being done, such as the steps that bring an activity on.
    pub fn under_way(&self) -> bool {
        self.running.values().any(|r| r.driver.under_way().is_some_and(|u| *u.borrow()))
    }

    /// Every input, hidden ones included: the Inputs device's, as far as it has listed them, and the hand-made ones.
    pub fn inputs(&self) -> Vec<Input> {
        let reported = self.sources().map(|s| s.list).unwrap_or_default();
        let mut all = inputs::inputs(&reported, &self.modules);
        for i in &mut all {
            if i.keys.is_none() {
                i.remote = self.own_remote(i);
            }
            if i.screen.is_none() {
                i.ui = self.own_screen(i);
            }
        }
        all
    }

    /// The Inputs device, while there is one.
    fn source_driver(&self) -> Option<&Arc<dyn Driver>> {
        self.modules.global.source.as_ref().and_then(|b| self.running.get(&b.driver)).map(|r| &r.driver)
    }

    /// Whether `input` is on, where its device can have several on at once and says so.
    pub fn is_on(&self, input: &Input) -> Option<bool> {
        let on = self.source_driver().filter(|_| !input.custom)?.inputs_on()?;
        let is_on = on.borrow().contains(&input.id);
        Some(is_on)
    }

    /// The inputs are activities: each brings its own buttons.
    pub fn has_activities(&self) -> bool {
        self.source_driver().is_some_and(|d| d.spec().provides.own_keys)
    }

    /// The driver the keys of `input` go to while the user set none: its own Inputs device, if that takes them, or else
    /// the one that has its screen.
    pub fn own_remote(&self, input: &Input) -> Option<String> {
        let takes_keys = |id: &String| self.modules.drivers.get(id).and_then(|e| self.registry.spec(&e.kind)).is_some_and(|s| s.provides.remote);
        let screen = || if input.screen.is_some() { input.ui.clone() } else { self.watched_with(input).or_else(|| self.called_after(input)) };
        self.own_keys(input).map(str::to_string).or_else(|| screen().filter(takes_keys))
    }

    /// The driver that has the screen of `input` while the user set none: the one that is watched with it, the one it is called
    /// after ("Watch Shield"), or else the one its keys were given to. An activity with none of these has what plays in it told by
    /// the integrations of the original configurator.
    pub fn own_screen(&self, input: &Input) -> Option<String> {
        let has_screen = |id: &String| self.modules.drivers.get(id).and_then(|e| self.registry.spec(&e.kind)).is_some_and(|s| s.provides.ui);
        let of_activity = || self.modules.global.source.as_ref().filter(|_| !input.custom).map(|b| b.driver.clone()).filter(|id| self.is_activities(id) && has_screen(id));
        self.watched_with(input).filter(has_screen).or_else(|| self.called_after(input)).or_else(|| input.keys.clone().filter(has_screen)).or_else(of_activity)
    }

    /// Its inputs are activities, whose screen it has only where nobody else does.
    fn is_activities(&self, id: &str) -> bool {
        self.modules.drivers.get(id).and_then(|e| self.registry.spec(&e.kind)).is_some_and(|s| s.provides.own_keys)
    }

    /// The driver for which the user picked the activity `input` is.
    fn watched_with(&self, input: &Input) -> Option<String> {
        self.running.iter().filter(|_| !input.custom).find(|(_, r)| r.driver.activity().as_ref() == Some(&input.id)).map(|(id, _)| id.clone())
    }

    /// The activity a hand-made `input` stands for, by id: the one that the device on its screen is watched with. Its steps
    /// bring that device onto the TV, which picking a hand-made input does not. One that shows something else is another matter.
    pub fn activity_of(&self, input: &Input) -> Option<String> {
        let on_screen = input.ui.as_ref().filter(|_| input.custom && self.has_activities())?;
        let activity = self.running.get(on_screen)?.driver.activity()?;
        self.inputs().iter().any(|i| !i.custom && i.id == activity && i.ui.as_ref() == Some(on_screen)).then_some(activity)
    }

    /// The driver with a screen that `input` is called after.
    fn called_after(&self, input: &Input) -> Option<String> {
        let provides = |id: &String| self.modules.drivers.get(id).and_then(|e| self.registry.spec(&e.kind)).map(|s| s.provides).filter(|p| p.ui && !p.own_keys);
        let called = |id: &&String| {
            let name = self.name_of(id);
            is_called_after(&input.id, &name) || is_called_after(&input.name, &name)
        };
        let named: Vec<&String> = self.modules.drivers.keys().filter(|id| provides(id).is_some()).filter(called).collect();
        let only = |boxes: bool| {
            let mut these = named.iter().filter(|id| provides(id).is_some_and(|p| p.links == boxes));
            these.next().filter(|_| these.next().is_none()).map(|id| (*id).clone())
        };
        // "Silo on the Shield" is about Silo.
        only(false).or_else(|| only(true))
    }

    /// The Inputs device, when it takes the buttons of `input` itself unless the user has sent them elsewhere. Those of a device
    /// that is watched with it are for that, which knows what its screen needs of them and hands on the rest.
    pub fn own_keys(&self, input: &Input) -> Option<&str> {
        let source = self.modules.global.source.as_ref().filter(|_| !input.custom)?;
        if self.watched_with(input).is_some_and(|id| input.screen.as_ref().is_none_or(|screen| *screen == id)) {
            return None;
        }
        let spec = self.registry.spec(&self.modules.drivers.get(&source.driver)?.kind)?;
        spec.provides.own_keys.then_some(source.driver.as_str())
    }

    /// The input r3cui is on by its own choice, by id: the hand-made one picked, or, with no Inputs device to follow,
    /// the first one shown. `None` means r3cui is on whatever the device has on.
    pub fn chosen(&self) -> Option<String> {
        let all = self.inputs();
        let picked = self.modules.current.as_ref().filter(|id| all.iter().any(|i| i.custom && i.id == **id));
        picked.cloned().or_else(|| all.iter().find(|i| !i.hidden).map(|i| i.id.clone()).filter(|_| self.source.is_none()))
    }

    /// The input whose slots are in use while the one with id `shown` is on (as the frontend shows it, which may be
    /// ahead of what the source has reported).
    pub fn current(&self, shown: &str) -> Option<Input> {
        let all = self.inputs();
        inputs::current(&all, shown).cloned()
    }

    fn ui_of(&self, input: Option<&Input>) -> Option<UiPort> {
        self.running.get(input?.ui.as_deref()?)?.driver.ui()
    }

    /// The driver that knows the titles of the app in front on the box `id`, by its own id.
    fn guest_of(&self, id: &str) -> Option<&str> {
        let host = self.running.get(id).filter(|r| r.driver.spec().provides.links)?;
        let Stage { app, front, .. } = host.driver.ui()?.get();
        // Where the box names no app for what plays, or says nothing of it as of a live channel in Silo, whoever is beside its
        // screen may know. The app it takes to be in front may be the one before.
        let beside = self.beside.as_ref().map(|b| b.driver.as_str());
        if let Some(knows) = beside.filter(|driver| self.channel_on(driver, id).is_some()) {
            return Some(knows);
        }
        let Some(front) = front.or(app.map(|app| app.id)) else { return beside.filter(|id| self.has_channels(id)) };
        self.running.iter().find(|(_, r)| r.driver.spec().speaks_for(&front)).map(|(id, _)| id.as_str())
    }

    /// The live channel on the box `id` that `driver` knows of, where the box does not say itself in which app it plays: a channel
    /// of a TV app that is not named, or one the box says nothing of at all. A film is left to the box, as a server may list that
    /// for a while after it was left.
    fn channel_on(&self, driver: &str, id: &str) -> Option<Media> {
        let running = self.running.get(id).filter(|r| !r.driver.spec().provides.names_front)?;
        let says = running.driver.ui().map(|ui| ui.get()).filter(|says| says.app.is_none())?;
        let media = self.stage_of(driver)?.media?;
        let is_live = self.has_channels(driver) || says.media.is_none() && media.total.is_zero();
        media.on.as_ref().is_some_and(|on| is_live && self.spot(id).is(on)).then_some(media)
    }

    /// The driver that is sure of a live channel on the box `id`, which does not name its app; of several the one whose app was
    /// used last. By the box's name alone nobody is sure: it may be that of a TV in another house.
    fn sure_of(&self, id: &str) -> Option<String> {
        let address = self.address(id).filter(|address| !address.is_empty())?;
        let is_here = |m: &Media| m.on.as_ref().is_some_and(|on| on.address == address);
        // One that is paused is nobody's proof that its app is in front, but it stays if it was.
        let is_sure = |driver: &str, m: &Media| is_here(m) && (!m.paused || self.fronts.was_sure() == Some(driver));
        let all = self.libraries().filter(|(driver, _)| self.channel_on(driver, id).is_some_and(|m| is_sure(driver, &m)));
        all.max_by_key(|(driver, _)| self.stage_of(driver).and_then(|stage| stage.open)).map(|(driver, _)| driver.clone())
    }

    fn has_channels(&self, id: &str) -> bool {
        self.running.get(id).is_some_and(|r| r.driver.spec().provides.channels)
    }

    fn spot(&self, id: &str) -> Spot {
        Spot::new(self.address(id).unwrap_or_default(), self.name_of(id))
    }

    /// For the screen of a box: what plays in the app in front, as the driver that knows its titles has it. Where that
    /// plays is its to say: many people may use a media server.
    fn guest_stage(&self, input: Option<&Input>) -> Option<(UiPort, Stage)> {
        self.guest_on(input?.ui.as_deref()?)
    }

    /// The same for the box `id`.
    fn guest_on(&self, id: &str) -> Option<(UiPort, Stage)> {
        let port = self.running.get(self.guest_of(id)?)?.driver.ui()?;
        let media = port.view.borrow().media.clone()?;
        let here = media.on.as_ref().is_some_and(|on| self.spot(id).is(on));
        here.then(|| (port, Stage { media: Some(media), ..self.stage_of(id).unwrap_or_default() }))
    }

    /// Whether the arrow keys skip in what plays on `input`: an app with channels has them for its list, and where another app is
    /// in front of the one that plays they are for that.
    pub fn arrows_skip(&self, input: Option<&Input>) -> bool {
        let Some(id) = input.and_then(|i| i.ui.as_deref()) else { return false };
        if self.has_channels(self.guest_of(id).unwrap_or(id)) {
            return false;
        }
        self.guest_on(id).is_some() || self.stage_of(id).is_some_and(|s| s.front.is_none())
    }

    /// The devices that play something themselves: the boxes, and players of music. A list of channels only knows which one was
    /// picked here last.
    fn players(&self) -> impl Iterator<Item = &String> {
        let plays = |s: &Spec| s.provides.ui && !s.provides.own_keys && !s.provides.library && !s.provides.channels && s.apps.is_empty();
        self.running.iter().filter(move |(_, r)| plays(r.driver.spec())).map(|(id, _)| id)
    }

    /// The box the user is in front of with `input`, the one on now: that with its screen; or, where the screen is a media
    /// server's, the one its titles play on.
    pub fn seat_of(&self, input: Option<&Input>) -> Option<String> {
        self.box_of(input).or_else(|| {
            let is_server = !self.running.get(input?.ui.as_deref()?)?.driver.spec().apps.is_empty();
            self.boxes.watching(input);
            is_server.then(|| self.boxes.watched()).flatten()
        })
    }

    fn typing_port(&self, input: Option<&Input>) -> Option<TypingPort> {
        self.running.get(&self.seat_of(input)?)?.driver.typing()
    }

    /// What can be typed on the box the user is in front of.
    pub fn typing(&self, input: Option<&Input>) -> Option<Typing> {
        self.typing_port(input).map(|port| port.get())
    }

    pub fn type_there(&self, input: Option<&Input>, intent: TypingIntent) {
        if let Some(port) = self.typing_port(input) {
            port.send(intent);
        }
    }

    /// The input with the screen of the driver `id`: the one that is on, if several have it.
    pub fn input_with(&self, id: &str) -> Option<Input> {
        let all: Vec<Input> = self.inputs().into_iter().filter(|i| !i.hidden && i.ui.as_deref() == Some(id)).collect();
        all.iter().find(|i| self.is_on(i) == Some(true)).or(all.first()).cloned()
    }

    /// What plays on another device than the one with the screen of `input`, as far as they are followed (`show`). One that
    /// is paused is told of only while it was the last to play.
    pub fn elsewhere(&mut self, input: Option<&Input>) -> Option<Elsewhere> {
        let (own, seat) = (input.and_then(|i| i.ui.as_deref()), self.seat_of(input));
        let here = self.stage(input).media.map(|m| m.title).filter(|_| own.is_some_and(|id| self.is_activities(id)));
        let plays = |id: &String| {
            let media = self.guest_on(id).map(|(_, stage)| stage).or_else(|| self.stage_of(id))?.media?;
            // An activity may show the very device by another way.
            (!media.title.is_empty() && here.as_ref() != Some(&media.title)).then(|| (id.clone(), media))
        };
        let all: Vec<(String, Media)> = self.players().filter(|id| Some(id.as_str()) != own && Some(*id) != seat.as_ref()).filter_map(plays).collect();
        let last = |id: &String| self.elsewhere.as_ref() == Some(id);
        let now = all.iter().find(|(id, m)| !m.paused && last(id)).or_else(|| all.iter().find(|(_, m)| !m.paused)).or_else(|| all.iter().find(|(id, _)| last(id)));
        let now = now.map(|(id, media)| Elsewhere { on: id.clone(), media: media.clone(), input: self.input_with(id).map(|i| i.id) });
        self.elsewhere = now.as_ref().map(|e| e.on.clone());
        now
    }

    /// Plays or pauses that.
    pub fn play_pause_on(&self, id: &str) {
        let port = self.guest_on(id).map(|(port, _)| port).or_else(|| self.running.get(id)?.driver.ui());
        if let Some(port) = port {
            port.send(UiIntent::PlayPause);
        }
    }

    pub fn stage(&self, input: Option<&Input>) -> Stage {
        self.guest_stage(input).map(|(_, stage)| stage).or_else(|| self.ui_of(input).map(|p| p.get())).unwrap_or_default()
    }

    /// `false` when the input has nothing in its remote slot. On the page of the library beside it they are for that.
    pub fn key(&mut self, input: Option<&Input>, key: RemoteKey) -> bool {
        if let Some(done) = self.key_in_library(input, key) {
            return done;
        }
        if matches!(self.page, Page::Apps | Page::Favourites) && key == RemoteKey::Back {
            self.leads = Some(Page::Screen);
            return true;
        }
        if let Some(on) = self.box_of(input).filter(|_| key == RemoteKey::Home) {
            self.opening.take_if(|o| o.on == on);
            self.fronts.goes_home(&on, Instant::now());
        }
        // Not every box has keys for channels: what has them beside its screen knows a way on each.
        let channels = self.beside_of(input).map(|b| b.driver.clone()).filter(|id| matches!(key, RemoteKey::ChannelUp | RemoteKey::ChannelDown) && self.has_channels(id));
        self.press(input, channels.or_else(|| input?.remote.clone()), key)
    }

    /// A key for the device in the input's remote slot, whatever page the user is on.
    pub fn press_there(&self, input: Option<&Input>, key: RemoteKey) -> bool {
        self.press(input, input.and_then(|i| i.remote.clone()), key)
    }

    fn press(&self, input: Option<&Input>, to: Option<String>, key: RemoteKey) -> bool {
        let driver = to.as_ref().and_then(|id| self.running.get(id)).map(|r| r.driver.clone());
        if let Some(own) = driver.as_ref().filter(|d| d.spec().provides.own_keys) {
            // An activity may have nothing on a key that the device on its screen has.
            let screen = input.and_then(|i| i.ui.as_ref()).filter(|id| Some(*id) != to.as_ref()).and_then(|id| self.running.get(id));
            own.spare_keys(screen.and_then(|r| r.driver.remote()));
        }
        let remote = driver.and_then(|d| d.remote());
        remote.is_some_and(|r| r.send(key).is_ok())
    }

    /// A key while the user is on the page of the library. `None` for one that is the TV's there too.
    fn key_in_library(&mut self, input: Option<&Input>, key: RemoteKey) -> Option<bool> {
        let b = self.beside_of(input).filter(|_| self.page == Page::Library)?;
        let (driver, inside) = (self.running.get(&b.driver)?.driver.clone(), self.is_inside(b));
        let is_dark = self.is_dark || self.shown.get(&b.driver) == Some(&false);
        let plays = self.stage(input).media.is_some();
        match key {
            // What plays there may be another app's than the one whose library this is.
            RemoteKey::PlayPause if plays => Some(self.send_ui(input, UiIntent::PlayPause)),
            RemoteKey::PlayPause | RemoteKey::Stop | RemoteKey::Previous | RemoteKey::Next | RemoteKey::Record if plays || is_dark || inside.is_none() => None,
            // In the dark the key only wakes the remote: nothing is opened or left that the user does not see.
            RemoteKey::Select | RemoteKey::Back | RemoteKey::Home | RemoteKey::Menu if is_dark => Some(true),
            RemoteKey::Back | RemoteKey::Home if inside != Some(true) => Some(self.leads_out()),
            RemoteKey::Menu => Some(self.leads_out()),
            // There is nothing to move in yet.
            _ if inside.is_none() => Some(true),
            key => Some(driver.remote().is_some_and(|r| r.send(key).is_ok())),
        }
    }

    fn leads_out(&mut self) -> bool {
        self.leads = Some(Page::Screen);
        true
    }

    pub fn send_ui(&mut self, input: Option<&Input>, intent: UiIntent) -> bool {
        // What is done to a title goes to the driver that shows it.
        let to_the_title = matches!(intent, UiIntent::PlayPause | UiIntent::Seek(_) | UiIntent::Audio(_) | UiIntent::Subtitle(_));
        if let Some((driver, is_inside)) = self.looked_at(input).filter(|_| !to_the_title) {
            if intent == UiIntent::NowPlaying || !is_inside && intent == UiIntent::Back {
                return self.leads_out();
            }
            return driver.ui().map(|p| p.send(intent)).is_some();
        }
        let guest = self.guest_stage(input).filter(|_| to_the_title).map(|(port, _)| port);
        guest.or_else(|| self.ui_of(input)).map(|p| p.send(intent)).is_some()
    }

    /// Whether the screen of `input` has a library of its own.
    pub fn has_library(&self, input: Option<&Input>) -> bool {
        input.and_then(|i| self.running.get(i.ui.as_deref()?)).is_some_and(|r| r.driver.spec().provides.library)
    }

    /// The box that has the screen of `input`, by its id.
    pub fn box_of(&self, input: Option<&Input>) -> Option<String> {
        let id = input?.ui.as_deref()?;
        self.running.get(id).filter(|r| r.driver.spec().provides.links).map(|_| id.to_string())
    }

    /// Whether the driver `id` tells which apps its box has, and opens them.
    pub fn has_apps(&self, id: &str) -> bool {
        self.running.get(id).is_some_and(|r| r.driver.spec().provides.actions.contains(&TargetKind::App))
    }

    fn libraries(&self) -> impl Iterator<Item = (&String, &Running)> {
        self.running.iter().filter(|(_, r)| r.driver.spec().provides.library)
    }

    fn library_of(&self, app: &str) -> Option<&String> {
        self.libraries().find(|(_, r)| r.driver.spec().speaks_for(app)).map(|(id, _)| id)
    }

    /// The driver with the library of the app in front on the box `on`, and that of the one which the box itself names.
    fn library_in_front(&mut self, on: &str) -> (Option<String>, Option<String>) {
        let Some((driver, stage)) = self.running.get(on).map(|r| r.driver.clone()).zip(self.stage_of(on)) else { return (None, None) };
        let Stage { app, front, media, .. } = stage;
        let plays = front.is_none() && media.is_some_and(|m| !m.paused);
        let app = front.or(app.map(|app| app.id));
        let its = app.as_deref().and_then(|app| self.library_of(app)).cloned();
        if driver.spec().provides.names_front {
            return (its.clone(), its);
        }
        let used = |r: &Running| r.driver.ui().and_then(|ui| ui.view.borrow().open);
        let open = self.libraries().filter_map(|(id, r)| Some((id.clone(), used(r)?))).collect();
        let told = self.fronts.hear(on, Word { app, its: its.clone(), plays }, open, Instant::now()).map(String::from);
        let sure = self.sure_of(on);
        (self.fronts.sure(sure).or(told), its)
    }

    /// Has it found out which of the apps with a library is open on the box `on`, while that does not always say so.
    fn look(&mut self, on: Option<&str>, awake: bool) {
        let unsure = on.and_then(|on| self.running.get(on)).is_some_and(|r| awake && !r.driver.spec().provides.names_front);
        let now: BTreeMap<String, u64> = self.libraries().filter(|_| unsure).map(|(id, r)| (id.clone(), r.start)).collect();
        let tell = |id: &str, yes: bool| {
            if let Some(ui) = self.running.get(id).and_then(|r| r.driver.ui()) {
                ui.send(UiIntent::Look(yes));
            }
        };
        now.iter().filter(|(id, start)| self.looks.get(*id) != Some(*start)).for_each(|(id, _)| tell(id, true));
        self.looks.keys().filter(|id| !now.contains_key(*id)).for_each(|id| tell(id, false));
        self.looks = now;
    }

    /// Keeps the library beside the screen of `input` that of the app in front there, before it is asked for.
    pub fn set_dark(&mut self, yes: bool) {
        self.is_dark = yes;
    }

    pub fn follow_library(&mut self, input: Option<&Input>, awake: bool) {
        self.boxes.watching(input);
        let failed = self.launch.as_mut().and_then(|l| l.just_failed().then(|| (l.on.clone(), l.library.clone())));
        if let Some((on, _)) = &failed {
            self.fronts.told_in_vain(on);
            self.opening = None;
        }
        let on = self.box_of(input);
        self.look(on.as_deref(), awake);
        let (told, named) = on.as_deref().map_or((None, None), |on| self.library_in_front(on));
        // Until it has answered, a box may still name the app that was there before.
        let there = named.filter(|_| self.launch.as_ref().is_some_and(|l| l.has_answered()));
        self.opening = self.opening.take().filter(|o| o.goes_on(on.as_deref(), there.as_deref(), Instant::now()));
        let front = self.opening.as_ref().map(|o| o.driver.clone()).or(told);
        // A library that was only there for an app that did not open is left.
        let in_vain = failed.is_some_and(|(at, library)| Some(at) == on && library.is_some() && library != front && self.beside.as_ref().map(|b| &b.driver) == library.as_ref());
        let at_library = matches!(self.page, Page::Library | Page::Favourites);
        if in_vain && at_library {
            self.leads = Some(Page::Screen);
        }
        let now = self.beside.take();
        let runs_on = |b: &Beside| input.is_some_and(|i| i.id == b.input) && self.running.get(&b.driver).is_some_and(|r| r.start == b.start);
        // Nothing is taken away under the user, as by the TV's screensaver. On another page it goes.
        let stays = |b: &Beside| front.as_ref().map_or(at_library, |id| *id == b.driver);
        self.beside = match now {
            Some(b) if runs_on(&b) && stays(&b) => Some(b),
            before => {
                let next = front.zip(input).and_then(|(id, input)| Some(Beside::new(&id, self.running.get(&id)?.start, &input.id, self.stage_of(&id)?.left)));
                self.boxes.have_library(next.is_some());
                // The same driver may be the next one's too: then it is only told that.
                if let Some(b) = before.filter(|b| next.as_ref().is_none_or(|n| n.driver != b.driver)) {
                    self.tell_library(&b.driver, false);
                }
                if let Some(b) = &next {
                    self.tell_library(&b.driver, true);
                }
                next
            }
        };
        let stage = self.beside.as_ref().and_then(|b| self.stage_of(&b.driver));
        if let Some((b, stage)) = self.beside.as_mut().zip(stage) {
            if b.sees(&stage) && self.page == Page::Library {
                self.leads = Some(Page::Screen);
            }
        }
    }

    fn stage_of(&self, id: &str) -> Option<Stage> {
        Some(self.running.get(id)?.driver.ui()?.get())
    }

    fn tell_library(&self, id: &str, wanted: bool) {
        if let Some(ui) = self.running.get(id).and_then(|r| r.driver.ui()) {
            ui.send(UiIntent::Browse(wanted));
        }
    }

    fn beside_of(&self, input: Option<&Input>) -> Option<&Beside> {
        self.beside.as_ref().filter(|b| input.is_some_and(|i| i.id == b.input))
    }

    /// Whose library there is beside the screen of `input`, and that library, once it has come.
    pub fn library(&self, input: Option<&Input>) -> Option<(&str, Option<Library>)> {
        let b = self.beside_of(input)?;
        Some((&b.driver, self.stage_of(&b.driver)?.library))
    }

    /// Whether the user keeps channels of the driver `id`.
    pub fn keeps_channels(&self, id: &str) -> bool {
        self.has_channels(id) && !self.modules.pins(id).is_empty()
    }

    /// The channels the user keeps of that, where it is one of channels.
    pub fn favourites(&self, input: Option<&Input>) -> Option<(&str, Library)> {
        let b = self.beside_of(input)?;
        Some((&b.driver, self.stage_of(&b.driver)?.favourites?))
    }

    /// The user has come to this one of the pages of the input on now.
    pub fn at(&mut self, page: Page) {
        self.page = page;
    }

    /// Where the user is led to, told once: out of that library with a key or by starting a title from it, and to where an
    /// app they opened is seen to open, or to its library.
    pub fn leads_to(&mut self) -> Option<Page> {
        self.leads.take()
    }

    /// The driver whose library the user is in, once that has come, and whether they are inside one of its lists.
    fn looked_at(&self, input: Option<&Input>) -> Option<(Arc<dyn Driver>, bool)> {
        let b = self.beside_of(input).filter(|_| self.page == Page::Library)?;
        Some((self.running.get(&b.driver)?.driver.clone(), self.is_inside(b)?))
    }

    /// Whether the user is inside one of its lists: as it is now, or as it was before the remote was dark.
    fn is_inside(&self, b: &Beside) -> Option<bool> {
        self.stage_of(&b.driver)?.library.map(|l| l.back).or(b.inside)
    }

    /// Opens an app on the box `id`, as its driver lists it, by the `name` it goes by here. `false` when it cannot. Should
    /// it not open, `not_opened` tells of that.
    pub fn open_app(&mut self, id: &str, target: &str, name: &str) -> bool {
        // One more tap on an app that is on its way is only impatience.
        if self.launch.as_ref().is_some_and(|l| l.is_opening(id, target)) {
            self.leads = Some(if self.opening.is_some() { Page::Library } else { Page::Screen });
            return true;
        }
        self.leads = Some(Page::Screen);
        (self.launch, self.opening) = (None, None);
        let Some(opening) = self.running.get(id).and_then(|r| r.driver.open_app(target)) else {
            tracing::warn!("{id} cannot open {target}");
            return false;
        };
        self.launches += 1;
        let library = TargetKind::App.name_in(target).and_then(|app| self.library_of(app)).cloned();
        self.launch = Some(Launch::new((id, target), library.clone(), name, self.launches, opening, self.changed.clone()));
        self.fronts.told(id, library.clone(), Instant::now());
        self.opening = library.map(|driver| Opening::new(id, &driver));
        if self.opening.is_some() {
            self.leads = Some(Page::Library);
        }
        true
    }

    pub fn app_icon(&self, id: &str, target: &str) -> Option<Picture> {
        self.running.get(id)?.driver.app_icon(target)
    }

    /// Tells UI drivers whether they are on screen, as that changes: the input's own, the one that knows the app in front
    /// on it, the one whose library is beside it, and the boxes a driver looks at. With `all`, whatever plays anywhere is
    /// looked at, also while nothing is on.
    pub fn show(&mut self, input: Option<&Input>, awake: bool, all: bool) {
        self.boxes.watching(input);
        let mut now: BTreeMap<String, bool> = self.boxes.looked_at().borrow().keys().map(|id| (id.clone(), true)).collect();
        if let Some(own) = input.and_then(|i| i.ui.as_deref()) {
            for id in [Some(own), self.guest_of(own), self.beside.as_ref().map(|b| b.driver.as_str())].into_iter().flatten() {
                *now.entry(id.to_string()).or_default() |= awake;
            }
        }
        if all {
            let guests = self.players().filter_map(|id| self.guest_of(id));
            now.extend(self.players().map(String::as_str).chain(guests).map(|id| (id.to_string(), true)));
        }
        now.retain(|id, _| self.running.contains_key(id));
        let tell = |id: &String, shown: bool| {
            if let Some(p) = self.running.get(id).and_then(|r| r.driver.ui()) {
                p.send(UiIntent::Shown(shown));
            }
        };
        self.shown.keys().filter(|id| !now.contains_key(*id)).for_each(|id| tell(id, false));
        now.iter().filter(|(id, awake)| self.shown.get(*id) != Some(*awake)).for_each(|(id, awake)| tell(id, *awake));
        self.shown = now;
    }

    /// One row per driver set up: its instance id, its name and how it is.
    pub fn statuses(&self) -> Vec<(String, String, Status)> {
        self.running.iter().map(|(id, r)| (id.clone(), self.name_of(id), r.driver.status().borrow().clone())).collect()
    }

    /// Where the driver `id` reaches its device, as set up.
    pub fn address(&self, id: &str) -> Option<String> {
        let entry = self.modules.drivers.get(id)?;
        entry.text(self.registry.spec(&entry.kind)?.address?)
    }

    /// The mark of the driver the user gave `input`'s screen to, or else of the one that has its buttons, or of the one
    /// found for its screen.
    pub fn icon(&self, input: &Input) -> Option<&'static str> {
        let mark = |slot: &Option<String>| Some(self.running.get(slot.as_deref()?)?.driver.mark(&input.id)).filter(|i| !i.is_empty());
        mark(&input.screen).or_else(|| mark(&input.remote)).or_else(|| mark(&input.ui))
    }

    /// The keys that run something when held, with the mark each wears (a generic one when it was removed).
    pub fn holds(&self) -> Vec<KeyHold> {
        let mark = |id: &str| marks::by_id(id).unwrap_or(marks::GENERIC).path;
        self.modules.global.holds.iter().map(|(key, h)| KeyHold { key: *key, name: h.name.clone(), mark: mark(&h.mark) }).collect()
    }

    /// Has a driver do what a held key or a button of the user's pages is set to. `false` when it is gone, or cannot.
    pub fn run(&self, Binding { driver, target }: &Binding) -> bool {
        let Some(port) = self.running.get(driver).and_then(|r| r.driver.activate(target)) else {
            tracing::warn!("{driver} cannot run {target}");
            return false;
        };
        port.send(Activate).is_ok()
    }

    /// Runs what holding `button` is set to. `false` when it has no action, or its driver is gone or gives no port.
    pub fn run_hold(&self, button: Button) -> bool {
        self.modules.global.holds.get(&button).is_some_and(|hold| self.run(&hold.binding))
    }

    /// Whether global control or `input` relies on the driver `id`.
    pub fn in_use(&self, id: &str, input: Option<&Input>) -> bool {
        let g = &self.modules.global;
        let bound = [&g.volume, &g.source, &g.voice].into_iter().flatten().chain(self.modules.power_binding()).any(|b| b.driver == id);
        bound || input.is_some_and(|i| i.remote.as_deref() == Some(id) || i.ui.as_deref() == Some(id))
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        for f in self.forwarders.drain(..) {
            f.abort();
        }
    }
}

fn rebind<P>(old: Option<Bound<P>>, binding: &Option<Binding>, running: &BTreeMap<String, Running>, make: impl Fn(&dyn Driver, &str) -> Option<P>) -> Option<Bound<P>> {
    let b = binding.as_ref()?;
    let r = running.get(&b.driver)?;
    if let Some(old) = old.filter(|o| o.start == r.start && o.target == b.target) {
        return Some(old);
    }
    Some(Bound { port: make(r.driver.as_ref(), &b.target)?, start: r.start, target: b.target.clone() })
}

fn forward<T: Send + Sync + 'static>(mut rx: watch::Receiver<T>, changed: watch::Sender<u64>) -> JoinHandle<()> {
    tokio::spawn(async move {
        while rx.changed().await.is_ok() {
            changed.send_modify(|n| *n += 1);
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3cui_sdk::api::{Health, Media, Target, TargetKind};
    use crate::config::{HoldAction, Role, Slot};
    use crate::testing::{FakeDriver, Fakes, FAKE_GLOBAL, FAKE_HOST, FAKE_PLAYER};
    use std::time::Duration;

    fn setup() -> (Host, Fakes) {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_GLOBAL.id, Default::default());
        m.add_driver(FAKE_PLAYER.id, Default::default());
        m.bind(Role::Volume, Some(Binding { driver: FAKE_GLOBAL.id.into(), target: "receiver".into() }));
        m.bind(Role::Source, Some(Binding { driver: FAKE_GLOBAL.id.into(), target: "receiver".into() }));
        m.bind(Role::Power, Some(Binding { driver: FAKE_GLOBAL.id.into(), target: "switch".into() }));
        m.set_slot("KODI", Slot::Remote, Some(FAKE_PLAYER.id.into()));
        m.set_slot("KODI", Slot::Ui, Some(FAKE_PLAYER.id.into()));
        (Host::new(fakes.registry(), m), fakes)
    }

    fn report_sources(fake: &FakeDriver, current: &str) {
        fake.set_sources(Sources { current: current.into(), list: vec!["TV".into(), "KODI".into()] });
    }

    fn hold(target: &str, mark: &str) -> HoldAction {
        HoldAction::new(Binding { driver: FAKE_PLAYER.id.into(), target: target.into() }, "Movie night", mark)
    }

    #[tokio::test]
    async fn holding_a_key_runs_its_action_on_its_driver() {
        let (mut host, fakes) = setup();
        let player = fakes.get(FAKE_PLAYER.id);
        let mut m = host.modules().clone();
        assert!(m.set_hold(Button::Play, hold("script.movie_night", "tv")));
        host.apply(m);
        assert!(!host.run_hold(Button::Stop), "no action on it");
        assert!(host.run_hold(Button::Play));
        assert_eq!(player.activated(), ["script.movie_night"]);
        assert_eq!(player.keys(), [], "the hold is not also a tap");
    }

    #[tokio::test]
    async fn a_hold_whose_driver_is_gone_does_nothing() {
        let (mut host, fakes) = setup();
        let mut m = host.modules().clone();
        m.set_hold(Button::Play, HoldAction { binding: Binding { driver: "gone".into(), target: "script.x".into() }, ..hold("", "tv") });
        host.apply(m);
        assert!(!host.run_hold(Button::Play));
        assert_eq!(fakes.get(FAKE_PLAYER.id).activated(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn the_holds_are_listed_with_their_marks_and_a_removed_mark_is_generic() {
        let (mut host, _fakes) = setup();
        let mut m = host.modules().clone();
        m.set_hold(Button::Play, hold("script.a", "tv"));
        m.set_hold(Button::Record, hold("script.b", "no-such-mark"));
        host.apply(m);
        let holds = host.holds();
        assert_eq!(holds.iter().map(|h| h.key).collect::<Vec<_>>(), [Button::Play, Button::Record]);
        assert_eq!(holds[0].mark, marks::by_id("tv").unwrap().path);
        assert_eq!(holds[1].mark, marks::GENERIC.path);
    }

    #[tokio::test]
    async fn a_drivers_address_is_its_address_field() {
        let (mut host, _fakes) = setup();
        assert_eq!(host.address(FAKE_PLAYER.id), None, "not filled in");
        assert_eq!(host.address(FAKE_GLOBAL.id), None, "has no address field");
        let mut m = host.modules().clone();
        m.drivers.get_mut(FAKE_PLAYER.id).unwrap().fields.insert(FAKE_HOST.into(), "192.0.2.20".into());
        host.apply(m);
        assert_eq!(host.address(FAKE_PLAYER.id).as_deref(), Some("192.0.2.20"));
    }

    #[tokio::test]
    async fn credentials_a_driver_renews_are_kept_without_restarting_it() {
        use crate::testing::{FAKE_PAIRABLE, FAKE_PAIRABLE_CREDENTIAL};
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_PAIRABLE.id, Default::default());
        let mut host = Host::new(fakes.registry(), m);
        assert!(!host.keep_renewed(), "nothing renewed yet");
        let mut changes = host.changes();
        changes.mark_unchanged();
        fakes.get(FAKE_PAIRABLE.id).renew(vec![(FAKE_PAIRABLE_CREDENTIAL, "new".into())]);
        tokio::time::timeout(Duration::from_secs(2), changes.changed()).await.expect("the frontend hears of it").unwrap();
        assert!(host.keep_renewed());
        assert_eq!(host.modules().drivers[FAKE_PAIRABLE.id].text(FAKE_PAIRABLE_CREDENTIAL).as_deref(), Some("new"));
        assert!(!host.keep_renewed(), "kept once");
        fakes.get(FAKE_PAIRABLE.id).renew(vec![(FAKE_PAIRABLE_CREDENTIAL, String::new())]);
        assert!(host.keep_renewed() && host.modules().drivers[FAKE_PAIRABLE.id].text(FAKE_PAIRABLE_CREDENTIAL).is_none(), "one that is of no use is taken out");
        assert!(!host.keep_renewed(), "once too");
        host.apply(host.modules().clone());
        assert_eq!(fakes.started(FAKE_PAIRABLE.id), 1, "it runs on with them");
    }

    #[tokio::test]
    async fn keys_go_to_the_current_inputs_remote_slot() {
        let (mut host, fakes) = setup();
        let (global, player) = (fakes.get(FAKE_GLOBAL.id), fakes.get(FAKE_PLAYER.id));
        assert!(host.inputs().is_empty(), "the source hasn't reported yet");
        report_sources(&global, "KODI");
        let kodi = host.current("KODI");
        assert!(host.key(kodi.as_ref(), RemoteKey::Up));
        assert!(!host.key(host.current("TV").as_ref(), RemoteKey::Down), "TV has no remote slot");
        tokio::task::yield_now().await;
        assert_eq!(player.keys(), [RemoteKey::Up]);
        assert!(global.keys().is_empty());
    }

    #[tokio::test]
    async fn volume_and_source_go_to_their_bindings() {
        let (host, fakes) = setup();
        let global = fakes.get(FAKE_GLOBAL.id);
        global.set_volume(Volume { level: 40, max: 72, muted: false, floor_db: None, blind: false });
        assert_eq!(host.volume().map(|v| v.level), Some(40));
        assert!(host.send_volume(VolumeIntent::Up));
        assert!(host.send_source(SourceIntent::Select("TV".into())));
        tokio::task::yield_now().await;
        assert_eq!(global.volume_intents(), [VolumeIntent::Up]);
        assert_eq!(global.source_intents(), [SourceIntent::Select("TV".into())]);
        assert_eq!(global.targets_bound(), ["receiver", "receiver", "switch"]);
        global.set_power(Power { on: true });
        assert_eq!(host.power(), Some(Power { on: true }));
        assert!(host.send_power(PowerIntent::Set(false)));
        tokio::task::yield_now().await;
        assert_eq!(global.power_intents(), [PowerIntent::Set(false)]);
    }

    #[tokio::test]
    async fn the_stage_follows_the_input_and_ui_drivers_hear_when_shown() {
        let (mut host, fakes) = setup();
        let (global, player) = (fakes.get(FAKE_GLOBAL.id), fakes.get(FAKE_PLAYER.id));
        report_sources(&global, "KODI");
        player.set_stage(Stage { media: Some(Media::titled("2001")), ..Stage::default() });
        let kodi = host.current("KODI");
        assert_eq!(host.stage(kodi.as_ref()).media.unwrap().title, "2001");
        assert_eq!(host.stage(host.current("TV").as_ref()), Stage::default(), "an empty slot is a blank stage");
        host.show(kodi.as_ref(), true, false);
        host.show(kodi.as_ref(), true, false);
        host.show(host.current("TV").as_ref(), true, false);
        tokio::task::yield_now().await;
        assert_eq!(player.ui_intents(), [UiIntent::Shown(true), UiIntent::Shown(false)]);
    }

    /// A box called "Pairable" and an app called "Films", with inputs made by hand of these names.
    fn with_screens(names: [&str; 5]) -> (Host, Fakes, Vec<String>) {
        use crate::testing::{FAKE_APP, FAKE_PAIRABLE};
        let fakes = Fakes::default();
        let mut m = Modules::default();
        for spec in [&FAKE_APP, &FAKE_PAIRABLE] {
            m.add_driver(spec.id, Default::default());
        }
        m.drivers.get_mut(FAKE_PAIRABLE.id).unwrap().fields.insert(FAKE_HOST.into(), "192.0.2.20".into());
        let ids = names.iter().map(|n| m.add_input(n, None, None).unwrap()).collect();
        (Host::new(fakes.registry(), m), fakes, ids)
    }

    #[tokio::test]
    async fn an_input_has_the_screen_of_what_it_is_called_after_until_the_user_sets_one() {
        use crate::config::NOTHING;
        use crate::testing::{FAKE_APP, FAKE_PAIRABLE};
        let (mut host, _fakes, ids) = with_screens(["Watch PAIRABLE Pro", "Films", "Films on Pairable", "Tuner", "Den"]);
        let screens = |host: &Host| host.inputs().iter().map(|i| i.ui.clone().unwrap_or_default()).collect::<Vec<_>>();
        assert_eq!(screens(&host), [FAKE_PAIRABLE.id, FAKE_APP.id, FAKE_APP.id, "", ""], "of an app and its box, it is about the app");

        let mut m = host.modules().clone();
        m.set_slot(&ids[0], Slot::Ui, Some(NOTHING.into()));
        m.set_slot(&ids[1], Slot::Ui, Some(FAKE_PAIRABLE.id.into()));
        m.set_slot(&ids[4], Slot::Remote, Some(FAKE_PAIRABLE.id.into()));
        host.apply(Modules::parse(&m.to_json()).unwrap());
        assert_eq!(screens(&host), ["", FAKE_PAIRABLE.id, FAKE_APP.id, "", FAKE_PAIRABLE.id], "the user's word goes first; else it goes along with the buttons");
        assert_eq!(host.inputs()[0].screen.as_deref(), Some(NOTHING));
        let keys = |host: &Host| host.inputs().iter().map(|i| i.remote.clone().unwrap_or_default()).collect::<Vec<_>>();
        assert_eq!(keys(&host), ["", FAKE_PAIRABLE.id, FAKE_APP.id, "", FAKE_PAIRABLE.id], "the keys go along with the screen");
        m.set_slot(&ids[2], Slot::Remote, Some(FAKE_PAIRABLE.id.into()));
        m.set_slot(&ids[1], Slot::Remote, Some(NOTHING.into()));
        host.apply(m.clone());
        assert_eq!(keys(&host), ["", "", FAKE_PAIRABLE.id, "", FAKE_PAIRABLE.id], "unless they were sent elsewhere, or nowhere");
        assert_eq!(screens(&host)[2], FAKE_APP.id);

        m.set_slot(&ids[0], Slot::Ui, None);
        m.remove_driver(FAKE_PAIRABLE.id);
        host.apply(m);
        assert_eq!(screens(&host), ["", FAKE_APP.id, FAKE_APP.id, "", ""], "with the box gone nothing is found for its own, and what was set to it is found anew");
    }

    #[tokio::test]
    async fn an_activity_has_the_screen_and_the_keys_of_the_device_that_is_watched_with_it() {
        use crate::testing::{FAKE_OWN_KEYS, FAKE_PAIRABLE, FAKE_PLAYER};
        let (fakes, mut m) = (Fakes::default(), Modules::default());
        let mut host = Host::new(fakes.registry(), m.clone());
        for id in [FAKE_OWN_KEYS.id, FAKE_PAIRABLE.id, FAKE_PLAYER.id] {
            m.add_driver(id, Default::default());
        }
        m.bind(Role::Source, Some(Binding { driver: FAKE_OWN_KEYS.id.into(), target: String::new() }));
        host.apply(m.clone());
        let list = ["Watch the aerial", "Pairable"].map(String::from).to_vec();
        fakes.get(FAKE_OWN_KEYS.id).set_sources(Sources { current: list[0].clone(), list });
        let of = |host: &Host, n: usize| {
            let i = host.inputs()[n].clone();
            (i.ui.unwrap_or_default(), i.remote.unwrap_or_default())
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!((of(&host, 0), of(&host, 1)), (pair(FAKE_OWN_KEYS.id, FAKE_OWN_KEYS.id), pair(FAKE_PAIRABLE.id, FAKE_OWN_KEYS.id)), "an activity has its own buttons, and a screen where nobody else has one");
        let elsewhere: Vec<_> = host.players().cloned().collect();
        assert!(!elsewhere.contains(&FAKE_OWN_KEYS.id.to_string()), "what plays in an activity is no device of its own");
        fakes.get(FAKE_PAIRABLE.id).set_activity(Some("Watch the aerial"));
        assert_eq!(of(&host, 0), pair(FAKE_PAIRABLE.id, FAKE_PAIRABLE.id));
        assert_eq!(host.own_keys(&host.inputs()[0]), None);
        m.set_slot("Watch the aerial", Slot::Ui, Some(FAKE_PLAYER.id.into()));
        host.apply(m.clone());
        assert_eq!(of(&host, 0), pair(FAKE_PLAYER.id, FAKE_OWN_KEYS.id), "with another screen they are the activity's again");
        m.set_slot("Watch the aerial", Slot::Ui, None);
        m.set_slot("Watch the aerial", Slot::Remote, Some(FAKE_OWN_KEYS.id.into()));
        host.apply(m);
        assert_eq!(of(&host, 0), pair(FAKE_PAIRABLE.id, FAKE_OWN_KEYS.id), "the user's word goes first");
    }

    /// As a games console, of whose game only the integrations of the original configurator know.
    #[tokio::test]
    async fn a_device_without_a_screen_has_the_keys_alone_of_its_activity() {
        use crate::testing::{FAKE_OWN_KEYS, FAKE_PAD};
        let (fakes, mut m) = (Fakes::default(), Modules::default());
        [&FAKE_OWN_KEYS, &FAKE_PAD].iter().for_each(|spec| drop(m.add_driver(spec.id, Default::default())));
        m.bind(Role::Source, Some(Binding { driver: FAKE_OWN_KEYS.id.into(), target: String::new() }));
        let host = Host::new(fakes.registry_of(&[&FAKE_OWN_KEYS, &FAKE_PAD]), m);
        fakes.get(FAKE_OWN_KEYS.id).set_sources(Sources { current: "Play".into(), list: vec!["Play".into()] });
        fakes.get(FAKE_PAD.id).set_activity(Some("Play"));
        let input = host.inputs().remove(0);
        assert_eq!((input.ui.as_deref(), input.remote.as_deref()), (Some(FAKE_OWN_KEYS.id), Some(FAKE_PAD.id)));
    }

    #[tokio::test]
    async fn a_hand_made_input_stands_for_the_activity_its_device_is_watched_with() {
        use crate::config::NOTHING;
        use crate::testing::{FAKE_OWN_KEYS, FAKE_PAIRABLE};
        let (fakes, mut m) = (Fakes::default(), Modules::default());
        let mut host = Host::new(fakes.registry(), m.clone());
        for id in [FAKE_OWN_KEYS.id, FAKE_PAIRABLE.id] {
            m.add_driver(id, Default::default());
        }
        m.bind(Role::Source, Some(Binding { driver: FAKE_OWN_KEYS.id.into(), target: String::new() }));
        let made = m.add_input("Channels", None, Some(FAKE_PAIRABLE.id.into())).unwrap();
        let plain = m.add_input("Radio", None, None).unwrap();
        host.apply(m.clone());
        let list = ["Watch the aerial", "Film night"].map(String::from).to_vec();
        fakes.get(FAKE_OWN_KEYS.id).set_sources(Sources { current: list[1].clone(), list });
        let of = |host: &Host, id: &str| host.activity_of(host.inputs().iter().find(|i| i.id == id).unwrap());
        assert_eq!(of(&host, &made), None, "it is watched with none");
        fakes.get(FAKE_PAIRABLE.id).set_activity(Some("Watch the aerial"));
        assert_eq!(of(&host, &made).as_deref(), Some("Watch the aerial"));
        assert_eq!((of(&host, &plain), of(&host, "Watch the aerial")), (None, None));
        m.set_slot("Watch the aerial", Slot::Ui, Some(NOTHING.into()));
        host.apply(m.clone());
        assert_eq!(of(&host, &made), None, "there its screen would be gone");
        m.set_slot("Watch the aerial", Slot::Ui, None);
        host.apply(m);
        assert!(of(&host, &made).is_some());
        fakes.get(FAKE_PAIRABLE.id).set_activity(Some("One that is gone"));
        assert_eq!(of(&host, &made), None);
    }

    #[tokio::test]
    async fn a_boxs_screen_shows_what_plays_in_the_app_in_front_as_its_own_driver_has_it() {
        use crate::testing::{FAKE_APP, FAKE_PAIRABLE};
        use r3cui_sdk::api::App;
        let (mut host, fakes, ids) = with_screens(["Pairable", "a", "b", "c", "d"]);
        let (tv, films) = (fakes.get(FAKE_PAIRABLE.id), fakes.get(FAKE_APP.id));
        let input = host.current(&ids[0]);
        let app = |id: &str| Some(App { id: id.into(), name: "an app".into() });
        let raw = Media { on: None, ..Media::titled("as the box has it") };
        let film = |on: Spot| Media { on: Some(on), ..Media::titled("as the app has it") };
        let title = |host: &Host| host.stage(input.as_ref()).media.map(|m| m.title).unwrap_or_default();

        tv.set_stage(Stage { media: Some(raw.clone()), app: app("com.example.other"), ..Stage::default() });
        films.set_stage(Stage { media: Some(film(Spot::new("192.0.2.20", "Living room"))), ..Stage::default() });
        host.show(input.as_ref(), true, false);
        assert_eq!((title(&host).as_str(), films.ui_intents()), ("as the box has it", vec![]), "another app is in front");

        tv.set_stage(Stage { media: Some(raw), app: app("org.example.films.nvidia"), ..Stage::default() });
        host.show(input.as_ref(), true, false);
        assert_eq!(title(&host), "as the app has it");
        assert_eq!(host.stage(input.as_ref()).app.unwrap().name, "an app", "the rest is the box's");
        assert_eq!((films.ui_intents(), tv.ui_intents()), (vec![UiIntent::Shown(true)], vec![UiIntent::Shown(true)]));

        host.send_ui(input.as_ref(), UiIntent::Seek(10));
        host.send_ui(input.as_ref(), UiIntent::Back);
        assert_eq!((films.ui_intents(), tv.ui_intents()), (vec![UiIntent::Seek(10)], vec![UiIntent::Back]), "a title is the app's to move, and the rest the box's");

        for (on, here) in [(Spot::new("192.0.2.21", "Pairable"), false), (Spot::new("", "PAIRABLE 4K"), true), (Spot::new("", "Living room"), false)] {
            films.set_stage(Stage { media: Some(film(on.clone())), ..Stage::default() });
            assert_eq!(title(&host) == "as the app has it", here, "{on:?}");
        }
        host.show(input.as_ref(), false, false);
        host.show(None, true, false);
        assert_eq!((films.ui_intents(), tv.ui_intents()), (vec![UiIntent::Shown(false); 2], vec![UiIntent::Shown(false); 2]));
    }

    #[tokio::test]
    async fn what_plays_on_another_device_is_told_and_can_be_paused_there() {
        use crate::testing::{FAKE_APP, FAKE_PAIRABLE};
        use r3cui_sdk::api::App;
        let fakes = Fakes::default();
        let mut m = Modules::default();
        for spec in [&FAKE_PLAYER, &FAKE_PAIRABLE, &FAKE_APP, &FAKE_GLOBAL] {
            m.add_driver(spec.id, Default::default());
        }
        let ids = ["Watch Fake", "Pairable", "Radio"].map(|name| m.add_input(name, None, None).unwrap());
        let mut host = Host::new(fakes.registry(), m);
        let (player, tv, films) = (fakes.get(FAKE_PLAYER.id), fakes.get(FAKE_PAIRABLE.id), fakes.get(FAKE_APP.id));
        let [watch, pairable, radio] = ids.clone().map(|id| host.current(&id));
        let plays = |title: &str, paused: bool| Stage { media: Some(Media { paused, ..Media::titled(title) }), ..Stage::default() };
        let told = |host: &mut Host, input: &Option<Input>| host.elsewhere(input.as_ref()).map(|e| (e.on, e.media.title, e.input));
        assert_eq!(told(&mut host, &watch), None);

        // Only while it is asked for are the others followed.
        host.show(watch.as_ref(), true, false);
        assert_eq!((player.ui_intents(), tv.ui_intents()), (vec![UiIntent::Shown(true)], vec![]));
        host.show(watch.as_ref(), true, true);
        assert_eq!((player.ui_intents(), tv.ui_intents(), films.ui_intents()), (vec![], vec![UiIntent::Shown(true)], vec![]));

        tv.set_stage(plays("a film", true));
        assert_eq!(told(&mut host, &watch), None, "it was paused all along");
        tv.set_stage(plays("a film", false));
        let film = |title: &str| Some((FAKE_PAIRABLE.id.to_string(), title.to_string(), Some(ids[1].clone())));
        assert_eq!(told(&mut host, &watch), film("a film"));
        assert_eq!(told(&mut host, &pairable), None, "that is on its own screen");
        assert_eq!(told(&mut host, &radio), film("a film"));
        tv.set_stage(plays("a film", true));
        assert_eq!(told(&mut host, &radio), film("a film"), "paused, it can be played on");
        player.set_stage(plays("a song", false));
        assert_eq!(told(&mut host, &radio).map(|e| e.1).as_deref(), Some("a song"), "what plays goes before what does not");
        tv.set_stage(plays("a film", false));
        assert_eq!(told(&mut host, &radio).map(|e| e.1).as_deref(), Some("a song"), "and stays while it does");
        player.set_stage(plays("a song", true));

        // The app's own driver knows more of it, and is the one to pause it.
        let on = Some(Spot::new("", "Pairable"));
        tv.set_stage(Stage { app: Some(App { id: "org.example.films".into(), name: "Films".into() }), ..plays("as the box has it", false) });
        films.set_stage(Stage { media: Some(Media { on, ..Media::titled("as the app has it") }), ..Stage::default() });
        host.show(watch.as_ref(), true, true);
        assert_eq!((told(&mut host, &watch), films.ui_intents()), (film("as the app has it"), vec![UiIntent::Shown(true)]));
        host.play_pause_on(FAKE_PAIRABLE.id);
        host.play_pause_on(FAKE_PLAYER.id);
        host.play_pause_on("gone");
        assert_eq!((films.ui_intents(), tv.ui_intents(), player.ui_intents()), (vec![UiIntent::PlayPause], vec![], vec![UiIntent::PlayPause]));
        // Whose screen is a media server's has the box that plays its titles in front of them.
        let mut m = host.modules().clone();
        let cinema = m.add_input("Pairable cinema", None, Some(FAKE_APP.id.into())).unwrap();
        host.apply(m);
        let cinema = host.current(&cinema);
        assert_eq!((host.box_of(cinema.as_ref()), host.seat_of(cinema.as_ref()).as_deref()), (None, Some(FAKE_PAIRABLE.id)));
        assert_eq!((told(&mut host, &cinema), host.seat_of(radio.as_ref())), (None, None), "that is no other device");
        tv.ui_intents();
        films.ui_intents();
        player.ui_intents();
        host.show(watch.as_ref(), false, false);
        assert_eq!((tv.ui_intents(), films.ui_intents(), player.ui_intents()), (vec![UiIntent::Shown(false)], vec![UiIntent::Shown(false)], vec![UiIntent::Shown(false)]), "in the dark none is");
    }

    #[tokio::test]
    async fn a_channel_that_was_picked_once_is_not_what_plays_elsewhere() {
        use crate::testing::FAKE_AERIAL;
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_AERIAL.id, Default::default());
        let mut host = Host::new(fakes.registry_of(&[&FAKE_AERIAL]), m);
        fakes.get(FAKE_AERIAL.id).set_stage(Stage { media: Some(Media::titled("Channel 7")), ..Stage::default() });
        assert_eq!(host.elsewhere(None), None);
        host.show(None, true, true);
        assert_eq!(fakes.get(FAKE_AERIAL.id).ui_intents(), []);
    }

    #[tokio::test]
    async fn lamps_come_from_the_driver_that_has_some() {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        for spec in [&FAKE_PLAYER, &FAKE_GLOBAL] {
            m.add_driver(spec.id, Default::default());
        }
        let host = Host::new(fakes.registry(), m);
        let (none, home) = (fakes.get(FAKE_GLOBAL.id), fakes.get(FAKE_PLAYER.id));
        assert_eq!(host.lights(), None);
        none.set_lights(vec![]);
        let lamp = Light { id: "light.a".into(), ..Light::default() };
        home.set_lights(vec![lamp.clone()]);
        assert_eq!(host.lights(), Some(vec![lamp]));
        let off = LightsIntent { of: vec!["light.a".into()], what: r3cui_sdk::api::LightIntent::On(false) };
        host.send_lights(off.clone());
        assert_eq!((none.lights_intents(), home.lights_intents()), (vec![], vec![off]));
    }

    #[tokio::test]
    async fn whose_playback_a_box_shows_is_picked_from_those_its_apps_know() {
        use crate::testing::{FAKE_APP, FAKE_PAIRABLE};
        use r3cui_sdk::api::VIEWER_FIELD;
        let (mut host, fakes, _) = with_screens(["a", "b", "c", "d", "e"]);
        let (films, tv) = (fakes.get(FAKE_APP.id), fakes.get(FAKE_PAIRABLE.id));
        let who = |names: &[&str]| names.iter().map(|n| Target { id: n.to_string(), name: n.to_string() }).collect::<Vec<_>>();
        films.set_targets(who(&["Ann", "Kids", "ann"]));
        tv.set_targets(who(&["not a person"]));
        assert_eq!(host.targets(FAKE_PAIRABLE.id, TargetKind::Viewer).unwrap().await, who(&["Ann", "Kids"]), "each once");
        assert_eq!(host.targets(FAKE_APP.id, TargetKind::Viewer).unwrap().await.len(), 3);
        assert_eq!(host.targets(FAKE_PAIRABLE.id, TargetKind::App).unwrap().await, who(&["not a person"]), "anything else is its own to say");
        assert!(host.targets("gone", TargetKind::Viewer).is_none());

        let links = films.handed_links().unwrap();
        assert_eq!(links.boxes()[0].viewer, None);
        let mut m = host.modules().clone();
        m.set_field(FAKE_PAIRABLE.id, &VIEWER_FIELD, "Kids");
        host.apply(m);
        assert_eq!((links.boxes()[0].viewer.as_deref(), fakes.started(FAKE_PAIRABLE.id)), (Some("Kids"), 1), "it is told, and the box runs on");
        let mut m = host.modules().clone();
        m.set_field(FAKE_PAIRABLE.id, FAKE_PAIRABLE.field(FAKE_HOST).unwrap(), "192.0.2.21");
        host.apply(m);
        assert_eq!(fakes.started(FAKE_PAIRABLE.id), 2);
    }

    #[tokio::test]
    async fn an_app_that_goes_by_a_guess_at_its_name_gets_the_real_one() {
        use crate::testing::FAKE_PAIRABLE;
        use crate::Pin;
        let (mut host, fakes, _) = with_screens(["a", "b", "c", "d", "e"]);
        let pin = |target: &str, name: &str| Pin { target: target.into(), name: name.into() };
        let opens = |name: &str| HoldAction::new(Binding { driver: FAKE_PAIRABLE.id.into(), target: "app.a".into() }, name, "tv");
        let mut m = host.modules().clone();
        m.set_pins(FAKE_PAIRABLE.id, vec![pin("app.a", "Club2011"), pin("app.b", "B")]);
        assert!(m.set_hold(Button::Play, opens("Club2011")) && m.set_hold(Button::Next, opens("Basketball")) && m.set_hold(Button::Prev, HoldAction { own_name: true, ..opens("Club2011") }));
        m.home.take_off(&Home::app("Club2011"));
        host.apply(m);
        assert!(host.keep_names().is_empty(), "nothing is known of them yet");
        let mut changes = host.changes();
        changes.borrow_and_update();
        fakes.get(FAKE_PAIRABLE.id).learn("app.a", "Club2011", "Club");
        changes.changed().await.unwrap();
        let changed = (FAKE_PAIRABLE.id.to_string(), Target { id: "app.a".into(), name: "Club".into() });
        assert_eq!(host.keep_names(), [changed.clone(), changed], "the pinned one and the key's, so the setup is to be saved");
        assert!(host.keep_names().is_empty(), "once");
        assert_eq!(host.modules().home.off, [Home::app("Club")], "still off the home screen");
        assert_eq!(host.modules().pins(FAKE_PAIRABLE.id), [pin("app.a", "Club"), pin("app.b", "B")]);
        let called = |button| host.modules().global.holds[&button].name.as_str();
        assert_eq!((called(Button::Play), called(Button::Next), called(Button::Prev)), ("Club", "Basketball", "Club2011"), "the user's own name for it stays, also when it is what one would guess");
    }

    #[tokio::test]
    async fn a_box_is_followed_while_a_driver_looks_at_it() {
        use crate::testing::{FAKE_APP, FAKE_PAIRABLE};
        let (mut host, fakes, ids) = with_screens(["Films", "a", "b", "c", "d"]);
        let (tv, links) = (fakes.get(FAKE_PAIRABLE.id), fakes.get(FAKE_APP.id).handed_links().unwrap());
        let input = host.current(&ids[0]);
        host.show(input.as_ref(), true, false);
        let mut changes = host.changes();
        changes.mark_unchanged();
        let (first, second) = (links.look(FAKE_PAIRABLE.id).unwrap(), links.look(FAKE_PAIRABLE.id).unwrap());
        tokio::time::timeout(Duration::from_secs(1), changes.changed()).await.expect("the frontend hears of it").unwrap();
        host.show(input.as_ref(), true, false);
        tv.set_stage(Stage { media: Some(Media::titled("2001")), ..Stage::default() });
        assert_eq!(first.stage.borrow().media.as_ref().unwrap().title, "2001");
        drop(first);
        host.show(input.as_ref(), true, false);
        assert_eq!(tv.ui_intents(), [UiIntent::Shown(true)], "somebody still looks");
        drop(second);
        host.show(input.as_ref(), true, false);
        assert_eq!(tv.ui_intents(), [UiIntent::Shown(false)]);
        assert!(links.press(FAKE_PAIRABLE.id, RemoteKey::PlayPause) && !links.press("gone", RemoteKey::PlayPause));
        assert!(links.look("gone").is_none());
        assert_eq!(tv.keys(), [RemoteKey::PlayPause]);
    }

    #[tokio::test]
    async fn a_driver_set_up_anew_is_told_again_that_it_is_on_screen() {
        let (mut host, fakes) = setup();
        report_sources(&fakes.get(FAKE_GLOBAL.id), "KODI");
        host.show(host.current("KODI").as_ref(), true, false);
        let mut m = host.modules().clone();
        m.set_field(FAKE_PLAYER.id, FAKE_PLAYER.field(FAKE_HOST).unwrap(), "elsewhere");
        host.apply(m);
        host.show(host.current("KODI").as_ref(), true, false);
        assert_eq!(fakes.get(FAKE_PLAYER.id).ui_intents(), [UiIntent::Shown(true)]);
    }

    #[tokio::test]
    async fn changes_wake_the_frontend() {
        let (host, fakes) = setup();
        let mut changes = host.changes();
        changes.borrow_and_update();
        fakes.get(FAKE_PLAYER.id).set_status(Status::new(Health::Up));
        tokio::time::timeout(Duration::from_secs(1), changes.changed()).await.unwrap().unwrap();
        assert_eq!(host.statuses().iter().map(|(id, _, s)| (id.as_str(), s.health)).collect::<Vec<_>>(), [(FAKE_GLOBAL.id, Health::Connecting), (FAKE_PLAYER.id, Health::Up)]);
        assert!(host.in_use(FAKE_GLOBAL.id, None));
        report_sources(&fakes.get(FAKE_GLOBAL.id), "KODI");
        assert!(host.in_use(FAKE_PLAYER.id, host.current("KODI").as_ref()) && !host.in_use(FAKE_PLAYER.id, None));
    }

    #[tokio::test]
    async fn without_a_source_only_what_is_made_by_hand_is_an_input() {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_PLAYER.id, Default::default());
        let mut host = Host::new(fakes.registry(), m.clone());
        assert!(host.inputs().is_empty() && host.chosen().is_none());
        assert!(!host.key(host.current("").as_ref(), RemoteKey::Select), "nothing to send keys to");
        assert_eq!(host.volume(), None);
        assert!(!host.send_volume(VolumeIntent::Up));

        let id = m.add_input("Shield", Some(FAKE_PLAYER.id.into()), None).unwrap();
        host.apply(m);
        assert_eq!(host.chosen().as_deref(), Some(id.as_str()), "the first one shown is on");
        assert!(host.key(host.current(&id).as_ref(), RemoteKey::Select));
    }

    #[tokio::test]
    async fn a_picked_hand_made_input_is_on_beside_the_sources_and_goes_when_deleted() {
        let (mut host, fakes) = setup();
        report_sources(&fakes.get(FAKE_GLOBAL.id), "TV");
        let mut m = host.modules().clone();
        let id = m.add_input("Shield", Some(FAKE_PLAYER.id.into()), None).unwrap();
        host.apply(m.clone());
        assert_eq!(host.inputs().iter().map(|i| i.name.as_str()).collect::<Vec<_>>(), ["TV", "KODI", "Shield"]);
        assert_eq!(host.chosen(), None, "the device's current input stays on until one is picked here");

        m.current = Some(id.clone());
        host.apply(m.clone());
        assert_eq!(host.chosen().as_deref(), Some(id.as_str()));
        assert!(host.key(host.current(&id).as_ref(), RemoteKey::Up));
        tokio::task::yield_now().await;
        assert_eq!(fakes.get(FAKE_PLAYER.id).keys(), [RemoteKey::Up]);

        m.set_hidden("TV", true);
        host.apply(m.clone());
        assert_eq!(host.chosen().as_deref(), Some(id.as_str()), "hiding another changes nothing");
        m.remove_input(&id);
        host.apply(m);
        assert_eq!(host.chosen(), None);
        assert!(host.current(&id).is_none());
    }

    #[tokio::test]
    async fn other_changes_keep_global_control_bound() {
        let (mut host, fakes) = setup();
        report_sources(&fakes.get(FAKE_GLOBAL.id), "KODI");
        let mut m = host.modules().clone();
        m.set_hidden("TV", true);
        host.apply(m);
        assert_eq!(fakes.get(FAKE_GLOBAL.id).targets_bound().len(), 3, "not asked for new ports");
        assert_eq!(host.inputs().len(), 2, "the inputs never blink out");
    }

    #[tokio::test]
    async fn power_follows_the_source_until_it_has_its_own_binding() {
        let (mut host, fakes) = setup();
        let global = fakes.get(FAKE_GLOBAL.id);
        let mut m = host.modules().clone();
        m.bind(Role::Power, None);
        host.apply(m);
        assert_eq!(global.targets_bound(), ["receiver", "receiver", "switch", "receiver"], "rebound to the source's target");
        assert!(host.send_power(PowerIntent::Set(true)));
        let mut m = host.modules().clone();
        m.bind(Role::Source, None);
        host.apply(m);
        assert!(!host.send_power(PowerIntent::Set(true)), "nothing to switch");
        assert_eq!(host.power(), None);
    }

    #[tokio::test]
    async fn removing_a_driver_stops_it_and_unbinds() {
        let (mut host, fakes) = setup();
        let mut m = host.modules().clone();
        m.remove_driver(FAKE_GLOBAL.id);
        host.apply(m);
        assert!(!host.send_volume(VolumeIntent::Up));
        assert_eq!(fakes.started(FAKE_PLAYER.id), 1, "an unchanged driver keeps running");
        let mut m = host.modules().clone();
        m.set_field(FAKE_PLAYER.id, FAKE_PLAYER.field(FAKE_HOST).unwrap(), "elsewhere");
        host.apply(m);
        assert_eq!(fakes.started(FAKE_PLAYER.id), 2, "a changed one restarts");
    }

    /// The remote's infrared, as a driver is handed it: nothing is asked of it here.
    struct Blaster;
    impl Infrared for Blaster {
        fn emitters(&self) -> r3cui_sdk::infrared::Answer<Vec<r3cui_sdk::infrared::Emitter>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn send(&self, _: &str, _: Option<&str>, _: &r3cui_sdk::infrared::Code) -> r3cui_sdk::infrared::Answer<()> {
            Box::pin(async { Ok(()) })
        }
        fn learn(&self, _: &str) -> r3cui_sdk::infrared::Answer<r3cui_sdk::infrared::Code> {
            Box::pin(std::future::pending())
        }
    }

    #[tokio::test]
    async fn drivers_have_the_remotes_infrared_while_its_core_is_there() {
        let (mut host, fakes) = setup();
        assert!(!fakes.get(FAKE_PLAYER.id).has_infrared());
        host.set_infrared(Some(Arc::new(Blaster)));
        assert!(fakes.get(FAKE_PLAYER.id).has_infrared());
        let mut m = host.modules().clone();
        m.add_another(crate::testing::FAKE_DEVICE.id, Default::default());
        host.apply(m);
        assert!(fakes.get(crate::testing::FAKE_DEVICE.id).has_infrared(), "one started later has it from the start");
        host.set_infrared(None);
        assert!(!fakes.get(FAKE_PLAYER.id).has_infrared());
    }

    /// The remote's activities, as a driver is handed them: nothing is asked of them here.
    struct Nothing;
    impl Activities for Nothing {
        fn list(&self) -> watch::Receiver<r3cui_sdk::activities::List> {
            watch::channel(None).1
        }
        fn edits(&self) -> watch::Receiver<u64> {
            watch::channel(0).1
        }
        fn set(&self, _: &str, _: bool) -> r3cui_sdk::activities::Answer<()> {
            Box::pin(async { Ok(()) })
        }
        fn press(&self, _: &str, _: &str) -> r3cui_sdk::activities::Answer<bool> {
            Box::pin(async { Ok(true) })
        }
        fn devices(&self, _: &str) -> r3cui_sdk::activities::Answer<Vec<r3cui_sdk::activities::Device>> {
            Box::pin(async { Ok(Vec::new()) })
        }
        fn send(&self, _: &str, _: &str) -> r3cui_sdk::activities::Answer<()> {
            Box::pin(async { Ok(()) })
        }
    }

    #[tokio::test]
    async fn drivers_have_the_remotes_activities_and_say_how_far_one_is() {
        let (mut host, fakes) = setup();
        host.set_activities(Some(Arc::new(Nothing)));
        let mut m = host.modules().clone();
        m.add_another(crate::testing::FAKE_DEVICE.id, Default::default());
        host.apply(m);
        let device = fakes.get(crate::testing::FAKE_DEVICE.id);
        assert!(device.has_activities() && fakes.get(FAKE_PLAYER.id).has_activities());
        let mut changes = host.changes();
        changes.mark_unchanged();
        assert_eq!(host.progress(), None);
        let going = Progress { run: 1, name: "Watch TV".into(), step: 2, of: 3, ..Default::default() };
        device.set_progress(Some(going.clone()));
        tokio::time::timeout(Duration::from_secs(1), changes.changed()).await.expect("the frontend hears of it").unwrap();
        assert_eq!(host.progress(), Some(going));
        host.set_activities(None);
        assert!(!device.has_activities());
    }

    #[tokio::test]
    async fn an_input_that_brings_its_own_buttons_has_them_until_they_go_elsewhere() {
        use crate::testing::FAKE_OWN_KEYS;
        let (mut host, fakes) = setup();
        let mut m = host.modules().clone();
        m.add_driver(FAKE_OWN_KEYS.id, Default::default());
        let made = m.add_input("Shield", None, None).unwrap();
        m.bind(Role::Source, Some(Binding { driver: FAKE_OWN_KEYS.id.into(), target: FAKE_OWN_KEYS.id.into() }));
        host.apply(m.clone());
        let source = fakes.get(FAKE_OWN_KEYS.id);
        report_sources(&source, "TV");
        assert_eq!(host.inputs().iter().map(|i| i.remote.as_deref()).collect::<Vec<_>>(), [Some(FAKE_OWN_KEYS.id), Some(FAKE_PLAYER.id), None], "not one made by hand");
        assert!(host.key(host.current("TV").as_ref(), RemoteKey::Up) && host.key(host.current("KODI").as_ref(), RemoteKey::Down));
        assert!(!host.key(host.current(&made).as_ref(), RemoteKey::Left));
        assert_eq!((source.keys(), fakes.get(FAKE_PLAYER.id).keys()), (vec![RemoteKey::Up], vec![RemoteKey::Down]));

        m.bind(Role::Source, Some(Binding { driver: FAKE_GLOBAL.id.into(), target: "receiver".into() }));
        host.apply(m);
        report_sources(&fakes.get(FAKE_GLOBAL.id), "TV");
        assert!(!host.key(host.current("TV").as_ref(), RemoteKey::Up), "a receiver's have none of their own");
    }
}
