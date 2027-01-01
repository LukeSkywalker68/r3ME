//! Global control as the screen shows it: the volume and input the host reports, with what was asked here shown
//! until the device confirms it (it can take seconds, and a minute to come on), and the volume scale.

use crate::app::model::{HomeApp, InputEntry, NoInputs, OwnPage, Owner, Pages, PinnedApp, Reach, Source, Tile};
use crate::app::swatch;
use crate::app::optimistic::Optimistic;
use r3cui_sdk::api::{Health, PowerIntent, SourceIntent, Sources, Status, Volume, VolumeIntent};
use host::{Does, Host, Input, OwnTile, Role};
use crate::view::status_word;
use crate::TileKind;
use std::time::{Duration, Instant};

/// How long the slider's level wins outright, and the longest it is shown while the device hasn't reported it.
const SLIDER_HOLD: Duration = Duration::from_millis(1500);
const SLIDER_SETTLE: Duration = Duration::from_secs(6);
/// How long an input picked here is shown before the device's own report wins again.
const SWITCH_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a power change made here is believed before the device's own report wins again.
const POWER_TIMEOUT: Duration = Duration::from_secs(120);
/// An input that is not on this long after it was picked is not waited for any more.
const ARRIVE_WITHIN: Duration = Duration::from_secs(180);

pub(crate) struct Global {
    volume: Optimistic<i32>,
    input: Optimistic<String>,
    /// The input the device last reported, to tell when it moves on its own.
    seen: Option<String>,
    power: Optimistic<bool>,
    /// So a second double tap undoes the first even before the device reports.
    mute: Optimistic<bool>,
    /// The activity that was last heard to have failed.
    failed: Option<u32>,
    /// The input picked here last, until the user is there.
    picked: Option<(String, Instant)>,
}

/// What the screen shows of global control.
#[derive(Debug, Clone, Default)]
pub(crate) struct View {
    pub(crate) volume: i32,
    pub(crate) volume_max: i32,
    /// What level 0 is in decibels, when the device reads so.
    pub(crate) floor_db: Option<i32>,
    /// The volume only goes up and down: there is no level to show or to slide to.
    pub(crate) blind: bool,
    pub(crate) muted: bool,
    /// The input on now, by id.
    pub(crate) input: String,
    /// An input picked here that the device hasn't confirmed yet.
    pub(crate) switching: bool,
    pub(crate) on: bool,
}

impl Default for Global {
    fn default() -> Self {
        Self {
            volume: Optimistic::new(SLIDER_HOLD, SLIDER_SETTLE),
            input: Optimistic::new(Duration::ZERO, SWITCH_TIMEOUT),
            seen: None,
            power: Optimistic::new(Duration::ZERO, POWER_TIMEOUT),
            mute: Optimistic::new(Duration::ZERO, SLIDER_SETTLE),
            failed: None,
            picked: None,
        }
    }
}

impl Global {
    pub(crate) fn view(&self, host: &Host) -> View {
        let v = host.volume().unwrap_or(Volume { level: 0, max: MAX_VOLUME, muted: false, floor_db: None, blind: false });
        let s: Option<Sources> = host.sources();
        let reported = s.as_ref().map(|s| s.current.clone()).unwrap_or_default();
        let chosen = host.chosen();
        View {
            volume: self.volume.resolve(v.level),
            volume_max: v.max,
            floor_db: v.floor_db,
            blind: v.blind,
            muted: self.mute.resolve(v.muted),
            switching: chosen.is_none() && self.input.pending(&reported),
            input: chosen.unwrap_or_else(|| self.input.resolve(reported)),
            // The device is the source of truth: anything short of on is off. With no power binding there is nothing to
            // switch off.
            on: self.power.resolve(host.power().is_none_or(|p| p.on)),
        }
    }

    /// Takes in what the devices say now. An input or power asked for here is waited for until they have it, or until
    /// the activity that was to bring it has failed; what they do after that shows at once.
    pub(crate) fn heard(&mut self, host: &Host) {
        if let Some(p) = host.power() {
            self.power.settle(&p.on);
        }
        if let Some(s) = host.sources() {
            self.input.settle(&s.current);
        }
        let failed = host.progress().filter(|p| p.failed.is_some()).map(|p| p.run);
        if failed.is_some() && failed != self.failed {
            self.power.give_up();
            self.input.give_up();
        }
        self.failed = failed;
    }

    /// Whether the device has moved to another input since it was last asked, as when someone uses its own remote.
    /// The first report is only noted, and one that names no input is none.
    pub(crate) fn device_moved(&mut self, host: &Host) -> bool {
        let Some(now) = host.sources().map(|s| s.current).filter(|now| !now.is_empty()) else { return false };
        self.seen.replace(now.clone()).is_some_and(|before| before != now)
    }

    /// The user picked this input, one of the device's or a hand-made one.
    pub(crate) fn picked(&mut self, id: &str) {
        self.picked = Some((id.to_string(), Instant::now()));
    }

    /// The input picked last is still on its way.
    pub(crate) fn awaits(&self) -> bool {
        self.picked.is_some()
    }

    /// Whether the user has got to the input they picked, said once: the device has it, and all that was to come on for
    /// it is on.
    pub(crate) fn arrived(&mut self, host: &Host) -> bool {
        let Some((id, since)) = &self.picked else { return false };
        let now = self.view(host);
        if now.input != *id || since.elapsed() > ARRIVE_WITHIN {
            self.picked = None;
            return false;
        }
        // What was asked for is only shown to be on.
        let is_on = now.on && host.power().is_none_or(|p| p.on);
        let there = is_on && !now.switching && !host.under_way();
        if there {
            self.picked = None;
        }
        there
    }

    pub(crate) fn select_input(&mut self, host: &Host, id: String) {
        // An activity turns on what it needs, so it is on its way from here: the screen does not say "Off" first.
        if host.has_activities() && host.power().is_some_and(|p| !p.on) {
            self.power.ask(true);
        }
        self.input.ask(id.clone());
        host.send_source(SourceIntent::Select(id));
    }

    /// Switch on if off, off if on.
    pub(crate) fn toggle_power(&mut self, host: &Host, on: bool) {
        self.power.ask(!on);
        host.send_power(PowerIntent::Set(!on));
    }

    /// A slider step to `level`; the slider's pacing decides when it is sent.
    pub(crate) fn slide_to(&mut self, level: i32) {
        self.volume.ask(level);
    }

    /// Follows what this remote last asked for, since the device reports late.
    pub(crate) fn toggle_mute(&mut self, host: &Host, muted: bool) {
        self.mute.ask(!muted);
        host.send_volume(VolumeIntent::Mute(!muted));
    }
}

/// Why there is nothing to pick from, if there is not.
/// The mark an input has when the user gave it none: that of the driver in its slots, or else one found from what
/// the device calls it, or from the name the user gave it.
pub(crate) fn own_mark(host: &Host, input: &Input) -> &'static str {
    let guessed = || [&input.id, &input.name].into_iter().map(|n| marks::guess(n)).find(|m| *m != marks::GENERIC).unwrap_or(marks::GENERIC);
    host.icon(input).unwrap_or_else(|| guessed().path)
}

/// An input as the screen shows it: with the mark and colour the user gave it, or else the mark of the driver in its
/// slots, or else one found from its name. `on` is the one r3cui is on, while that is on: a device that can have several
/// on at once says which.
/// The pages beside the screen of `input`: what there is for the TV box that has it.
pub(crate) fn pages(host: &Host, input: Option<&Input>) -> Pages {
    let own = input.map(|i| own_pages(host, i)).unwrap_or_default();
    let Some(on) = host.box_of(input) else { return Pages { own, ..Pages::default() } };
    let owner = |id: &str| {
        let driver = host.driver(id);
        let status = driver.as_ref().map(|d| d.status().borrow().clone()).filter(|s| s.health != Health::Up);
        Owner { name: host.name_of(id), icon: driver.map_or("", |d| d.spec().icon), trouble: status.as_ref().map(status_word).unwrap_or_default() }
    };
    let pinned = |p: &host::Pin| PinnedApp { target: p.target.clone(), name: p.name.clone() };
    Pages {
        library: host.library(input).map(|(id, _)| owner(id)),
        favourites: host.library(input).is_some_and(|(id, _)| host.keeps_channels(id)),
        apps: host.has_apps(&on).then(|| host.modules().pins(&on).iter().map(pinned).collect()),
        on: host.name_of(&on),
        own,
    }
}

/// The user's own pages beside `here`, with how the lamps and inputs on them are.
fn own_pages(host: &Host, here: &Input) -> Vec<OwnPage> {
    let m = host.modules();
    let mut pages = m.pages_beside(&here.id).peekable();
    if pages.peek().is_none() {
        return Vec::new();
    }
    let (inputs, lights) = (host.inputs(), host.lights().unwrap_or_default());
    let mark = |id: &Option<String>| id.as_deref().and_then(|id| m.mark(id)).map(|mark| mark.path);
    let tile = |t: &OwnTile| {
        let colour = t.colour.as_deref().and_then(swatch::by_id).map(|s| s.rgb);
        let tile = Tile { name: t.name.clone(), mark: mark(&t.mark), shows: t.shows, size: t.size, colour, ..Tile::default() };
        match &t.does {
            Does::Run { target, .. } => Tile { target: target.clone(), ..tile },
            Does::Input { input } => {
                let its = inputs.iter().find(|i| i.id == *input).map(|i| mark(&i.icon).unwrap_or_else(|| own_mark(host, i)));
                Tile { mark: tile.mark.or(its), on: *input == here.id, ..tile }
            }
            Does::Lamp { lamp } => {
                let lamp = lights.iter().find(|l| l.id == *lamp).filter(|l| l.there && l.on);
                Tile { kind: TileKind::Lamp, on: lamp.is_some(), level: lamp.map_or(0, |l| l.level), ..tile }
            }
            Does::Volume => Tile { kind: TileKind::Volume, ..tile },
            Does::Gap => Tile { kind: TileKind::Gap, ..tile },
        }
    };
    pages.map(|p| OwnPage { id: p.id.clone(), name: p.name.clone(), tiles: p.tiles.iter().map(tile).collect() }).collect()
}

/// The pinned apps for the home screen: those of the TV box that is on, and none while something else is. With nothing on they
/// are those of every box that has an input, to start it by; one that several have is there once, and opens on the first.
pub(crate) fn home_apps(host: &Host, current: Option<&Input>, is_on: bool) -> Vec<HomeApp> {
    let here = host.seat_of(current);
    let mut boxes: Vec<String> = Vec::new();
    for input in host.inputs().iter().filter(|i| !i.hidden) {
        boxes.extend(host.box_of(Some(input)).filter(|on| host.has_apps(on) && !boxes.contains(on)));
    }
    boxes.retain(|on| !host.modules().pins(on).is_empty() && (!is_on || here.as_ref() == Some(on)));
    let mut all: Vec<HomeApp> = Vec::new();
    for on in &boxes {
        let place = if boxes.len() > 1 { host.name_of(on) } else { String::new() };
        for pin in host.modules().pins(on) {
            if !all.iter().any(|a| a.on != *on && host::Home::app(&a.name) == host::Home::app(&pin.name)) {
                all.push(HomeApp { on: on.clone(), target: pin.target.clone(), name: pin.name.clone(), place: place.clone() });
            }
        }
    }
    all
}

pub(crate) fn entry(host: &Host, input: Input, on: Option<&str>) -> InputEntry {
    let on = host.is_on(&input).unwrap_or(on == Some(input.id.as_str()));
    let icon = input.icon.as_deref().and_then(|i| host.modules().mark(i)).map_or_else(|| own_mark(host, &input), |m| m.path);
    let colour = input.colour.as_deref().and_then(swatch::by_id);
    InputEntry { id: input.id, name: input.name, icon, colour, on }
}

pub(crate) fn no_inputs(host: &Host, links_down: bool) -> NoInputs {
    let all = host.inputs();
    match host.modules().global.source.as_ref() {
        _ if all.iter().any(|i| !i.hidden) => NoInputs::No,
        _ if !all.is_empty() => NoInputs::Hidden,
        Some(b) => NoInputs::Source(source(host, links_down, &b.driver)),
        None => NoInputs::Nothing,
    }
}

/// Whether `role` can be used. `links_down` is the demo's every-driver-down toggle.
pub(crate) fn reach_of(host: &Host, links_down: bool, role: Role) -> Reach {
    reach(host.modules().binding(role).map(|b| source(host, links_down, &b.driver)), host.bound(role))
}

pub(crate) fn ready(host: &Host, links_down: bool, role: Role) -> bool {
    reach_of(host, links_down, role) == Reach::Ready
}

/// `bound` is what the role is bound to, if anything; `port` that its driver gave it a port. Only a driver that cannot
/// work (down, or not set up or paired) stops a bound role: one still connecting is let through, as it may be up any
/// moment and its port takes what is sent.
pub(crate) fn reach(bound: Option<Source>, port: bool) -> Reach {
    let Some(source) = bound else { return Reach::NotSetUp };
    match source.status.health {
        Health::Down | Health::NotSetUp | Health::NotPaired => Reach::Source(source),
        Health::Up | Health::Connecting if port => Reach::Ready,
        Health::Up | Health::Connecting => Reach::NotSetUp,
    }
}

/// The driver `id` as a notice names it; one that is not running is not set up.
pub(crate) fn source(host: &Host, links_down: bool, id: &str) -> Source {
    let running = host.statuses().into_iter().find(|(d, ..)| d == id);
    Source {
        name: running.as_ref().map_or_else(|| id.to_string(), |(_, name, _)| name.clone()),
        icon: host.modules().drivers.get(id).and_then(|d| host.registry().spec(&d.kind)).map_or("", |s| s.icon),
        address: host.address(id),
        status: match running {
            None => Status::new(Health::NotSetUp),
            Some(_) if links_down => Status::new(Health::Down),
            Some((.., status)) => status,
        },
    }
}

/// Full scale when the volume has no limit of its own.
pub(crate) const MAX_VOLUME: i32 = 100;
/// The strip is 100 steps from silence to the volume limit; never less than one level a step.
pub(crate) fn slide(from: i32, steps: i32, max: i32) -> i32 {
    let by = (steps as f64 * max as f64 / 100.0).round() as i32;
    let by = if by == 0 { steps.signum() } else { by };
    (from + by).clamp(0, max)
}
/// How far the strip moves for one press of a volume that only goes up and down, in its 100 steps.
pub(crate) const STEPS_A_PRESS: i32 = 5;
/// The presses a slide of `steps` makes, with what earlier slides left over: up above zero, down below.
pub(crate) fn presses(left_over: &mut i32, steps: i32) -> i32 {
    *left_over += steps;
    let presses = *left_over / STEPS_A_PRESS;
    *left_over %= STEPS_A_PRESS;
    presses
}
/// The most seconds the strip goes for one of its 100 steps: all of it is about eight minutes of a film, or a whole song.
const SECONDS_A_STEP: f64 = 5.0;
/// So many before its end a title is not left with it.
const BEFORE_THE_END: f64 = 5.0;
/// The seconds `steps` on the strip go in a title that is at `at` of `total` seconds.
pub(crate) fn seconds(steps: i32, at: f64, total: f64) -> i32 {
    let by = f64::from(steps) * (total / 100.0).clamp(1.0, SECONDS_A_STEP);
    by.clamp(-at.max(0.0), (total - BEFORE_THE_END - at).max(0.0)).round() as i32
}
pub(crate) fn volume_percent(volume: i32, max: i32) -> i32 {
    ((volume.max(0) as f64 / max.max(1) as f64) * 100.0).round().min(100.0) as i32
}
/// The device's own reading of `volume`, whose level 0 is `floor` decibels; empty for one that has none.
pub(crate) fn volume_db(volume: i32, floor: Option<i32>) -> String {
    let Some(floor) = floor else { return String::new() };
    match volume + floor {
        db if db < 0 => format!("−{} dB", -db),
        0 => "0 dB".to_string(),
        db => format!("+{db} dB"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_scale() {
        assert_eq!(volume_db(62, Some(-80)), "−18 dB");
        assert_eq!(volume_db(80, Some(-80)), "0 dB");
        assert_eq!(volume_db(62, None), "", "a player that knows no decibels");
        assert_eq!(volume_percent(72, 72), 100);
        assert_eq!(volume_percent(36, 72), 50);
        assert_eq!(volume_percent(80, 72), 100);
        assert_eq!(slide(0, 100, 72), 72);
        assert_eq!(slide(36, 1, 72), 37);
        assert_eq!(slide(36, -50, 72), 0);
        let mut left = 0;
        assert_eq!([3, 3, 9, -20, -1].map(|n| presses(&mut left, n)), [0, 1, 2, -4, 0], "a volume without a level is pressed up and down");
    }

    fn bound(health: Health) -> Option<Source> {
        Some(Source { name: "Home Assistant".into(), icon: "", address: None, status: Status::new(health) })
    }

    #[test]
    fn a_role_is_ready_only_when_bound_to_a_driver_that_can_work() {
        assert_eq!(reach(None, false), Reach::NotSetUp, "nothing bound");
        assert_eq!(reach(bound(Health::Up), true), Reach::Ready);
        assert_eq!(reach(bound(Health::Connecting), true), Reach::Ready, "connecting is not called broken");
        assert_eq!(reach(bound(Health::Up), false), Reach::NotSetUp, "a driver that gives the role no port");
    }

    #[tokio::test]
    async fn each_role_is_read_from_its_binding_and_its_drivers_status() {
        use host::testing::{Fakes, FAKE_GLOBAL};
        use host::{Binding, Modules};
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_GLOBAL.id, Default::default());
        m.bind(Role::Volume, Some(Binding { driver: FAKE_GLOBAL.id.into(), target: "receiver".into() }));
        let host = Host::new(fakes.registry(), m);
        let fake = fakes.get(FAKE_GLOBAL.id);
        fake.set_status(Status::new(Health::Up));
        assert_eq!(reach_of(&host, false, Role::Volume), Reach::Ready);
        assert_eq!(reach_of(&host, false, Role::Power), Reach::NotSetUp, "no power, and no source for it to follow");
        assert_eq!(reach_of(&host, false, Role::Voice), Reach::NotSetUp);
        assert!(matches!(reach_of(&host, true, Role::Volume), Reach::Source(s) if s.status.health == Health::Down), "every driver down");
        fake.set_status(Status::new(Health::Down));
        assert!(matches!(reach_of(&host, false, Role::Volume), Reach::Source(s) if s.name == FAKE_GLOBAL.name && s.status.health == Health::Down));
        assert_eq!(reach_of(&host, false, Role::Voice), Reach::NotSetUp, "unbound stays not set up while the driver is down");
    }

    #[tokio::test]
    async fn the_home_screen_has_the_apps_of_the_box_that_is_on_and_all_of_them_with_nothing_on() {
        use host::testing::{Fakes, FAKE_PAIRABLE, FAKE_WAKER};
        use host::{Modules, Pin};
        let fakes = Fakes::default();
        let mut m = Modules::default();
        let pin = |target: &str, name: &str| Pin { target: target.into(), name: name.into() };
        for spec in [&FAKE_PAIRABLE, &FAKE_WAKER] {
            m.add_driver(spec.id, Default::default());
        }
        let (waker, pairable) = (m.add_input("Waker", None, None).unwrap(), m.add_input("Pairable", None, None).unwrap());
        m.set_pins(FAKE_WAKER.id, vec![pin("app.a", "Films"), pin("app.b", "Music")]);
        let mut host = Host::new(fakes.registry_of(&[&FAKE_PAIRABLE, &FAKE_WAKER]), m.clone());
        let told = |host: &Host, on: &str, is_on: bool| home_apps(host, host.current(on).as_ref(), is_on).into_iter().map(|a| format!("{} {} {}", a.name, a.target, a.place)).collect::<Vec<_>>();
        assert_eq!(told(&host, &waker, true), ["Films app.a ", "Music app.b "], "with one box there is no need to say which");
        m.set_pins(FAKE_PAIRABLE.id, vec![pin("app.y", "Series"), pin("app.x", "FILMS")]);
        host.apply(m.clone());
        assert_eq!(told(&host, &waker, true), ["Films app.a ", "Music app.b "]);
        assert_eq!(told(&host, &pairable, true), ["Series app.y ", "FILMS app.x "]);
        assert_eq!(told(&host, &pairable, false), ["Films app.a Waker", "Music app.b Waker", "Series app.y Pairable"], "what both have is there once");
        let other = m.add_input("Record player", None, None).unwrap();
        host.apply(m.clone());
        assert_eq!(told(&host, &other, true), Vec::<String>::new(), "something else is on");
        m.set_hidden(&pairable, true);
        host.apply(m);
        assert_eq!(told(&host, &waker, false).len(), 2, "a box without an input has no apps there");
    }

    #[tokio::test]
    async fn an_empty_list_says_why_and_the_device_moving_is_noticed() {
        use host::testing::{Fakes, FAKE_GLOBAL};
        use host::{Binding, Modules};
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_GLOBAL.id, Default::default());
        let mut host = Host::new(fakes.registry(), m.clone());
        assert_eq!(no_inputs(&host, false), NoInputs::Nothing);
        let id = m.add_input("Shield", None, None).unwrap();
        m.set_hidden(&id, true);
        host.apply(m.clone());
        assert_eq!(no_inputs(&host, false), NoInputs::Hidden);
        m.set_hidden(&id, false);
        host.apply(m.clone());
        assert_eq!(no_inputs(&host, false), NoInputs::No);

        m.remove_input(&id);
        m.bind(Role::Source, Some(Binding { driver: FAKE_GLOBAL.id.into(), target: "receiver".into() }));
        host.apply(m);
        assert!(matches!(no_inputs(&host, false), NoInputs::Source(s) if s.name == FAKE_GLOBAL.name), "the device has listed none: it is named");

        let mut global = Global::default();
        let set = |current: &str| fakes.get(FAKE_GLOBAL.id).set_sources(Sources { current: current.into(), list: vec!["A".into(), "B".into()] });
        assert!(!global.device_moved(&host), "nothing reported yet");
        set("A");
        assert!(!global.device_moved(&host), "the first report is only noted");
        assert!(!global.device_moved(&host));
        set("B");
        assert!(global.device_moved(&host));
        assert!(!global.device_moved(&host));
    }

    #[tokio::test]
    async fn what_was_asked_for_is_waited_for_and_no_longer() {
        use host::testing::{Fakes, FAKE_OWN_KEYS};
        use host::{Binding, Modules};
        use r3cui_sdk::api::{Power, Progress};
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_OWN_KEYS.id, Default::default());
        m.bind(Role::Source, Some(Binding { driver: FAKE_OWN_KEYS.id.into(), target: FAKE_OWN_KEYS.id.into() }));
        let host = Host::new(fakes.registry(), m);
        let fake = fakes.get(FAKE_OWN_KEYS.id);
        let report = |current: &str, on| {
            fake.set_sources(Sources { current: current.into(), list: vec!["Film".into(), "TV".into()] });
            fake.set_power(Power { on });
        };
        let mut global = Global::default();
        let now = |global: &mut Global| {
            global.heard(&host);
            let v = global.view(&host);
            (v.input, v.on, v.switching)
        };
        report("TV", true);
        global.toggle_power(&host, true);
        assert_eq!(now(&mut global), ("TV".into(), false, false), "off as asked, before the device is");
        report("TV", false);
        assert!(!now(&mut global).1);
        global.select_input(&host, "Film".into());
        assert_eq!(now(&mut global), ("Film".into(), true, true), "it is coming on");
        fake.set_progress(Some(Progress { run: 9, failed: Some("The TV does not answer".into()), ..Default::default() }));
        assert_eq!(now(&mut global), ("TV".into(), false, false), "or not");
        fake.set_progress(None);
        now(&mut global);
        global.select_input(&host, "Film".into());
        report("Film", true);
        assert_eq!(now(&mut global), ("Film".into(), true, false), "picking one brought it on: the off is over");
        report("TV", true);
        assert_eq!(now(&mut global).0, "TV", "gone back by itself");

        global.toggle_power(&host, true);
        assert!(!now(&mut global).1);
        let failed = |run| Some(Progress { run, failed: Some("The TV does not answer".into()), ..Default::default() });
        fake.set_progress(failed(1));
        assert!(now(&mut global).1, "it could not: still on, for power to turn off once more");
        global.toggle_power(&host, true);
        assert!(!now(&mut global).1, "the old failure is not the new try's");
        fake.set_progress(None);
        now(&mut global);
        fake.set_progress(failed(2));
        assert!(now(&mut global).1);
    }

    #[tokio::test]
    async fn the_user_is_at_an_input_once_all_for_it_is_on() {
        use host::testing::{Fakes, FAKE_OWN_KEYS};
        use host::{Binding, Modules};
        use r3cui_sdk::api::Power;
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_OWN_KEYS.id, Default::default());
        m.bind(Role::Source, Some(Binding { driver: FAKE_OWN_KEYS.id.into(), target: FAKE_OWN_KEYS.id.into() }));
        let own = m.add_input("Silo", None, None).unwrap();
        let mut host = Host::new(fakes.registry(), m.clone());
        let fake = fakes.get(FAKE_OWN_KEYS.id);
        let report = |current: &str, on| {
            fake.set_sources(Sources { current: current.into(), list: vec!["Film".into(), "TV".into()] });
            fake.set_power(Power { on });
        };
        let mut global = Global::default();
        report("TV", true);
        global.heard(&host);
        assert!(!global.arrived(&host), "nothing was picked");

        let pick = |id: &str, global: &mut Global| {
            global.picked(id);
            global.select_input(&host, id.into());
        };
        pick("Film", &mut global);
        assert!(!global.arrived(&host), "the device is still at the TV");
        fake.set_under_way(true);
        report("Film", true);
        global.heard(&host);
        assert!(!global.arrived(&host), "its steps are still being run");
        fake.set_under_way(false);
        assert!(global.arrived(&host));
        assert!(!global.arrived(&host), "said once");
        pick("Film", &mut global);
        global.heard(&host);
        assert!(global.arrived(&host), "picked again, though it was on");

        pick("TV", &mut global);
        report("TV", false);
        global.heard(&host);
        assert!(!global.arrived(&host), "not while it is off");
        report("Film", true);
        global.heard(&host);
        assert!(!global.arrived(&host) && global.picked.is_none(), "gone elsewhere meanwhile");

        m.current = Some(own.clone());
        host.apply(m);
        global.picked(&own);
        assert!(global.arrived(&host), "a hand-made one is there at once");
    }

    #[test]
    fn an_unreachable_driver_is_not_called_not_set_up() {
        assert_eq!(reach(bound(Health::Down), true), Reach::Source(bound(Health::Down).unwrap()));
        for unfinished in [Health::NotSetUp, Health::NotPaired] {
            assert_eq!(reach(bound(unfinished), true), Reach::Source(bound(unfinished).unwrap()));
        }
    }

    /// Several activities may be on; of a receiver's inputs, and of those made by hand, it is the one r3cui is on.
    #[tokio::test]
    async fn an_input_says_whether_it_is_on() {
        use host::testing::{Fakes, FAKE_DEVICE, FAKE_OWN_KEYS};
        use host::{Binding, Modules};
        let fakes = Fakes::default();
        let of = |kind: &str| {
            let mut m = Modules::default();
            m.add_driver(kind, Default::default());
            m.bind(Role::Source, Some(Binding { driver: kind.into(), target: kind.into() }));
            m.add_input("By hand", None, None).unwrap();
            let host = Host::new(fakes.registry(), m);
            fakes.get(kind).set_sources(Sources { current: "Film".into(), list: vec!["Film".into(), "Music".into(), "TV".into()] });
            host
        };
        let on = |host: &Host, now: Option<&str>| host.inputs().into_iter().map(|i| entry(host, i, now)).filter(|i| i.on).map(|i| i.name).collect::<Vec<_>>();
        let activities = of(FAKE_OWN_KEYS.id);
        fakes.get(FAKE_OWN_KEYS.id).set_inputs_on(&["Music", "Film"]);
        assert_eq!((on(&activities, Some("Film")), activities.has_activities()), (vec!["Film".to_string(), "Music".into()], true));
        let own = activities.inputs().into_iter().find(|i| i.custom).unwrap().id;
        assert_eq!(on(&activities, Some(&own)), ["Film", "Music", "By hand"]);
        let receiver = of(FAKE_DEVICE.id);
        assert_eq!((on(&receiver, Some("TV")), on(&receiver, None), receiver.has_activities()), (vec!["TV".to_string()], vec![], false));
    }
}
