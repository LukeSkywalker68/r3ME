//! The live session: the core connection for the remote's own state (power, battery, Wi-Fi, display, the key
//! backlight), the drivers for everything else, and the event loop that joins them to the screen. The frontend
//! talks to the host's ports and inputs; it never names a driver.

use crate::Configurator;
use crate::Playback;
use crate::Cfg;
use slint::ComponentHandle;
use crate::Kb;
use crate::AppWindow;
use crate::app::global::{self, slide, Global};
use crate::app::icons::Icons;
use crate::app::integrations::{Effect, Integrations};
use crate::app::{backgrounds, backup, logos};
use crate::app::backup::Backup;
use crate::app::prefs::Prefs;
use crate::app::model::{HomeApp, HomeScreen, InputEntry, Model, Other};
use crate::app::software::{self, Software};
use crate::app::voice::{self as voice_key, VoiceKey};
use crate::app::webconfig;
use crate::app::{Later, Settings, UiAction, settings};
use crate::art::{backdrop_pixels, cover, fetch_image_or, poster_pixels, vibrant};
use crate::hardware::feedback;
use buttons::{Route, VolumeKey};
use crate::input::slider;
use crate::remote::activities::News;
use crate::remote::health;
use crate::remote::system::{load_settings, System};
use crate::remote::link::Link;
use crate::remote::wifi::{Outcome, Request, Wifi};
use crate::view::backgrounds::Backgrounds;
use crate::view::favourites::Favourites;
use crate::view::library::Wall;
use crate::view::screen::Screen;
use crate::{Menu, MenuItem, PageId, PowerAction};
use crate::{InputKind, KbPurpose, Picker};
use crate::view::software::show as show_software;
use crate::view::{finish_join, flash_seek, flash_volume, Seeking, render, set_poster_accent, set_status, show_settings, show_tracks, show_volume_going, ui};
use coreapi::{CoreEvent, SystemCommand};
use r3cui_sdk::api::{Health, LibraryItem, LightIntent, LightsIntent, Media, PairError, Pairer, Progress, RemoteKey, Song, Stage, Status, TargetKind, UiIntent, VolumeIntent};
use host::config::{BAD_FILE, KNOWN_FILE};
use host::{Binding, Does, Elsewhere, Host, Input, KnownTargets, Modules, OwnTile, Pin, Role, Store};

use std::collections::BTreeSet;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

pub(crate) const RECONNECT_DELAY: Duration = Duration::from_secs(2);
const CLOCK_TICK: Duration = Duration::from_secs(1);
const DEFAULT_VOLUME_GAP_MS: u64 = 250;
const VOLUME_MAX_WAIT: Duration = Duration::from_millis(600);
const WIFI_REFRESH_AFTER_JOIN: Duration = Duration::from_millis(500);
const WIFI_REFRESH_AFTER_BAND_SWITCH: Duration = Duration::from_secs(10);
const WIFI_REFRESH_AFTER_SCAN: Duration = Duration::from_secs(6);
const WIFI_REFRESH_AFTER_ACTION: Duration = Duration::from_millis(800);

/// What outlives a core reconnect: the drivers and what the screen keeps of them.
pub(crate) struct Frontend {
    pub(crate) host: Host,
    /// Where the Integrations pages save; the demo keeps its setup to itself.
    store: Option<Store>,
    global: Global,
    wall: Wall,
    favourites: Favourites,
    settings: Integrations,
    /// The pairing under way, between the device showing its code and the code being checked.
    pairer: Option<Box<dyn Pairer>>,
    /// The pairing waiting for a verdict, or the lesson waiting for a key, to stop it when the user leaves.
    waiting: Option<tokio::task::AbortHandle>,
    /// The artwork on show, so it is fetched once per item.
    artwork: Artwork,
    poster_run: Newest,
    /// The icons of the apps pinned for TV boxes.
    icons: Icons,
    /// The user's own pictures behind the pages.
    backgrounds: Backgrounds,
    put_away: PutAway,
    home: AtHome,
    latest: Latest,
    /// r3cui's and the firmware's updates, and the web configurator.
    software: Software,
}

/// What there is to the home screen.
#[derive(Default)]
struct AtHome {
    /// The user is there.
    open: bool,
    /// What plays on another device, as of when they last were; and what its picture on the screen was made from.
    other: Option<Elsewhere>,
    art: (String, String, bool),
    run: Newest,
    /// An app they touched, and the input that has to come on first.
    wanted: Option<(String, HomeApp)>,
}

/// What played last, for the remote on its charger: it lights up for what comes next.
struct Latest {
    began: Instant,
    /// Its two lines, as the episodes of a series have one title, and when it was last there.
    known: Option<(String, String, Instant)>,
}

impl Latest {
    /// What plays as the app starts is heard of by then, and is nothing new.
    const STARTS: Duration = Duration::from_secs(30);
    /// The same again after so long is somebody who starts it anew.
    const FORGOTTEN: Duration = Duration::from_secs(300);

    fn new(began: Instant) -> Self {
        Self { began, known: None }
    }

    /// Whether this is something new that plays. What is paused is not, and what goes on after a pause is the same. One whose
    /// picture is still to come is told once that is there.
    fn is_new(&mut self, media: Option<&Media>, now: Instant) -> bool {
        let Some(m) = media.filter(|m| !m.title.is_empty()) else { return false };
        if let Some((title, subtitle, seen)) = &mut self.known {
            if (&*title, &*subtitle) == (&m.title, &m.subtitle) && now.duration_since(*seen) < Self::FORGOTTEN {
                *seen = now;
                return false;
            }
        }
        if m.paused || m.poster_pending {
            return false;
        }
        self.known = Some((m.title.clone(), m.subtitle.clone(), now));
        now.duration_since(self.began) >= Self::STARTS
    }
}

/// What the user has put away, by its run: that stays away. An app that did not open and an activity are counted apart, so
/// that neither brings the other back.
#[derive(Default)]
struct PutAway {
    app: Option<u32>,
    /// With whether it had failed by then: that it failed since is shown.
    activity: Option<(u32, bool)>,
}

impl PutAway {
    /// What is still to be shown of these two: one at a time, the app first.
    fn left(&self, app: Option<Progress>, activity: Option<Progress>) -> Option<Progress> {
        let app = app.filter(|p| self.app != Some(p.run));
        app.or_else(|| activity.filter(|p| self.activity != Some((p.run, p.failed.is_some()))))
    }

    /// The one that is shown of them goes.
    fn put(&mut self, app: Option<Progress>, activity: Option<Progress>) {
        match app.filter(|p| self.app != Some(p.run)) {
            Some(app) => self.app = Some(app.run),
            None => self.activity = activity.map(|p| (p.run, p.failed.is_some())),
        }
    }
}

impl Frontend {
    /// The saved setup, or a first one from the old settings, or none. Within a tokio runtime.
    pub(crate) fn start(weak: slint::Weak<AppWindow>) -> Self {
        let store = store();
        let mut modules = first_modules(&store);
        backgrounds::find(&data_dir(), &mut modules);
        tracing::info!(drivers = ?modules.drivers.keys().collect::<Vec<_>>(), "modules from {}", store.path.display());
        crate::app::icons::tidy(&data_dir());
        let known = KnownTargets::load(&store.known_path());
        // Now, and not once the core is there: they are what the screen looks like.
        let mut backgrounds = Backgrounds::default();
        backgrounds.show(&weak, data_dir(), &modules.backgrounds);
        Self { host: Host::new(crate::app::registry::registry(), modules), store: Some(store), global: Global::default(), wall: Wall::new(weak), favourites: Favourites::default(), settings: Integrations::with_known(known), pairer: None, waiting: None, artwork: Artwork::default(), poster_run: Newest::default(), icons: Icons::default(), backgrounds, put_away: PutAway::default(), home: AtHome::default(), latest: Latest::new(Instant::now()), software: Software::new(crate::remote::selfupdate::current_version(), move || software::kept_pin(&data_dir())) }
    }

    /// Back to a first run after the data folder was wiped: the drivers are stopped and set up again as a first launch
    /// would, and what they last offered is forgotten. Within a tokio runtime.
    pub(crate) fn reset(&mut self) {
        let Some(store) = &self.store else { return };
        let modules = first_modules(store);
        self.settings = Integrations::with_known(KnownTargets::load(&store.known_path()));
        self.icons.forget();
        self.backgrounds.forget();
        self.give_up();
        self.host.apply(modules);
    }

    /// The demo's drivers, set up in memory. Within a tokio runtime. `UC_DEMO_MODULES` names a `modules.json` to use
    /// instead, to try a real integration behind the made-up remote; it is only read.
    #[cfg(feature = "demo")]
    pub(crate) fn demo(weak: slint::Weak<AppWindow>) -> Self {
        let own = std::env::var_os("UC_DEMO_MODULES").map(|path| {
            let text = std::fs::read_to_string(&path).map_err(|e| e.to_string());
            text.and_then(|t| Modules::parse(&t)).unwrap_or_else(|e| panic!("{}: {e}", path.to_string_lossy()))
        });
        let modules = own.unwrap_or_else(crate::app::demo::integration::modules);
        Self { host: Host::new(crate::app::registry::registry(), modules), store: None, global: Global::default(), wall: Wall::new(weak), favourites: Favourites::default(), settings: Integrations::default(), pairer: None, waiting: None, artwork: Artwork::default(), poster_run: Newest::default(), icons: Icons::default(), backgrounds: Backgrounds::default(), put_away: PutAway::default(), home: AtHome::default(), latest: Latest::new(Instant::now()), software: Software::new(crate::remote::selfupdate::current_version(), demo_pins()) }
    }

    /// All that is set up now, for a backup.
    fn backup(&self) -> Backup {
        Backup::of(&data_dir(), self.host.modules(), &crate::remote::selfupdate::current_version().to_string())
    }

    /// Puts what is in a backup in place of all there is. That is kept, to go back to.
    fn bring_back(&mut self, weak: &slint::Weak<AppWindow>, backup: &Backup) -> Result<(), String> {
        let dir = data_dir();
        backup.replace(&self.backup(), &dir).map_err(|e| {
            tracing::error!("bringing a backup back: {e}");
            "The remote could not write all of it. It is as it was before.".to_string()
        })?;
        self.give_up();
        self.settings = Integrations::with_known(KnownTargets::load(&dir.join(KNOWN_FILE)));
        self.backgrounds.forget();
        // What is on now is on, whatever was as the backup was made.
        let current = self.host.modules().current.clone();
        self.apply(Modules { current, ..backup.modules.clone() });
        Backup::forget_others(&backup.modules, &dir);
        clock::load(&dir);
        ui(weak, move |app| Prefs::load(&dir, Prefs::first(settings::get())).show(&app));
        Ok(())
    }

    /// Back to what was there before the last one. `None` when there is nothing to go back to.
    fn undo_backup(&mut self, weak: &slint::Weak<AppWindow>) -> Option<Result<(), String>> {
        let before = Backup::before(&data_dir())?;
        Some(self.bring_back(weak, &before))
    }

    /// Shows what would be in a backup now.
    fn show_backup(&self, weak: &slint::Weak<AppWindow>) {
        let (counts, can_undo) = (self.backup().counts(), data_dir().join(backup::BEFORE).exists());
        ui(weak, move |app| {
            let g = app.global::<crate::Backup>();
            let rows: Vec<crate::Choice> = counts.iter().map(|c| crate::Choice { label: i18n::tr(c.name).into(), value: c.count.to_string().into(), ..Default::default() }).collect();
            g.set_counts(slint::ModelRc::new(slint::VecModel::from(rows)));
            g.set_can_undo(can_undo);
        });
    }

    /// A browser's request to the web configurator.
    fn web(&mut self, weak: &slint::Weak<AppWindow>, call: webconfig::Call) -> webconfig::Answer {
        use webconfig::{Answer, Call};
        match &call {
            Call::Backup => return Answer::Backup(Box::new(self.backup()), data_dir().join(backup::BEFORE).exists()),
            Call::Restore(_) | Call::Undo => {
                let done = if let Call::Restore(backup) = &call { Some(self.bring_back(weak, backup)) } else { self.undo_backup(weak) };
                if let Err(why) = done.unwrap_or_else(|| Err("There is nothing to go back to.".into())) {
                    return Answer::Failed(why);
                }
            }
            Call::Driver(id) => return self.host.driver(id).map_or_else(|| Answer::Failed(format!("{id} is not running")), Answer::Driver),
            Call::Ask(id, kind) => return self.host.targets(id, *kind).map_or_else(|| Answer::Failed(format!("{id} is not running")), Answer::Asked),
            Call::Try(tile) => return if self.do_tile(tile.clone()) { Answer::Done } else { Answer::Failed("That cannot be done now. Is its device on, and does it have an input?".into()) },
            Call::Targets { driver, kind, targets } => {
                if self.settings.targets_loaded(driver, *kind, targets.clone()) {
                    self.save_known();
                }
                return Answer::Done;
            }
            _ => {}
        }
        match webconfig::change(&self.host, &call) {
            Some(Err(why)) => return Answer::Failed(why),
            Some(Ok(modules)) => {
                // The picture first: one that is listed is there.
                let kept = match &call {
                    Call::AddLogo { picture, .. } => logos::keep(&data_dir(), picture),
                    Call::AddBackground { picture, .. } => backgrounds::keep(&data_dir(), picture),
                    _ => Ok(()),
                };
                if let Err(e) = kept {
                    tracing::warn!("an uploaded picture: {e}");
                    return Answer::Failed("The remote could not save the picture.".into());
                }
                self.apply(modules);
                match &call {
                    // Read anew also if it is one that was there, whose file may have been lost.
                    Call::AddBackground { .. } => self.backgrounds.forget(),
                    Call::RemoveLogo(id) => logos::forget(&data_dir(), id),
                    Call::RemoveBackground(id) => backgrounds::FOLDER.forget(&data_dir(), id),
                    _ => {}
                }
            }
            None => {}
        }
        Answer::Config(Box::new(webconfig::config(&self.host, self.settings.known(), &crate::remote::selfupdate::current_version().to_string())))
    }

    fn save_known(&self) {
        if let Some(store) = &self.store {
            let path = store.known_path();
            if let Err(e) = self.settings.known().save(&path) {
                tracing::warn!("{}: {e}", path.display());
            }
        }
    }

    /// Saves what the drivers have renewed by themselves, such as a login session, and what they have learned of the names of
    /// apps.
    fn keep_renewed(&mut self) {
        let named = self.host.keep_names();
        if self.host.keep_renewed() || !named.is_empty() {
            self.save_modules(self.host.modules());
        }
        // The lists to pick from have them too, from last time.
        if self.settings.renamed(&named) {
            self.save_known();
        }
    }

    fn save_modules(&self, modules: &Modules) {
        if let Some(store) = &self.store {
            if let Err(e) = store.save(modules) {
                tracing::error!("{}: {e}", store.path.display());
            }
        }
    }

    /// Stops the pairing or the lesson under way.
    fn give_up(&mut self) {
        self.pairer = None;
        if let Some(waiting) = self.waiting.take() {
            waiting.abort();
        }
    }

    /// The strip goes forward and back in what plays: shown while the finger is on it, and done as that leaves. `pressed` is how
    /// many keys this slide has made so far, more or fewer than none by where to.
    fn seek(&mut self, weak: &slint::Weak<AppWindow>, overlay: &Arc<AtomicU64>, gesture: &slider::Gesture, pressed: &mut i32) {
        let (all, by) = match gesture {
            slider::Gesture::Steps { by, all: Some(all) } => (*all, Some(*by)),
            slider::Gesture::Slid(all) => (*all, None),
            _ => return,
        };
        let input = self.current();
        let Some(m) = self.host.stage(input.as_ref()).media.filter(|m| !m.total.is_zero() && (m.seekable || self.host.arrows_skip(input.as_ref()))) else {
            return if by.is_some() { flash_seek(weak, overlay, Seeking::Nowhere) };
        };
        if m.seekable {
            let (at, total) = (m.position_at(Instant::now()).as_secs_f64(), m.total.as_secs_f64());
            let to = global::seconds(all, at, total);
            if let Some(by) = by {
                let is_end = to == global::seconds(all - by.signum(), at, total);
                feedback::play(if is_end { feedback::SLIDER_LIMIT } else { feedback::VOLUME });
            } else if to != 0 {
                self.host.send_ui(input.as_ref(), UiIntent::Seek(to));
            }
            return flash_seek(weak, overlay, Seeking::To { at: (at + f64::from(to)).max(0.0), by: to, total, is_done: by.is_none() });
        }
        // Its app cannot be told where to go. Nearly all have the arrows for that while something plays.
        // shortcut: how far a press goes is the app's own, until one is found that needs to be told otherwise.
        let wanted = if by.is_some() { all / global::STEPS_A_PRESS } else { *pressed };
        let (presses, forward) = ((wanted - *pressed).abs(), wanted > *pressed);
        *pressed = if by.is_some() { wanted } else { 0 };
        if presses > 0 {
            feedback::play(feedback::VOLUME);
            let key = if forward { RemoteKey::Right } else { RemoteKey::Left };
            let arrive = (0..presses).all(|_| self.host.press_there(input.as_ref(), key));
            flash_seek(weak, overlay, if arrive { Seeking::Towards { forward } } else { Seeking::Nowhere });
        }
    }

    /// An app that did not open, or how far an activity has got.
    fn progress(&self) -> Option<Progress> {
        self.put_away.left(self.host.not_opened(), self.host.progress())
    }

    /// The user is done with the one on the screen.
    fn put_away(&mut self) {
        self.put_away.put(self.host.not_opened(), self.host.progress());
    }

    /// Changes from the Integrations pages: saved, then applied.
    pub(crate) fn apply(&mut self, modules: Modules) {
        self.save_modules(&modules);
        self.host.apply(modules);
    }

    /// A picture picked on the screen to go behind these pages, or none.
    fn put_behind(&mut self, pages: &[crate::BackgroundOf], picture: Option<&str>) {
        let mut modules = self.host.modules().clone();
        for page in pages {
            modules.set_background(backgrounds::page_id(*page), picture);
        }
        if modules != *self.host.modules() {
            self.apply(modules);
        }
    }

    /// An input picked on the screen. A hand-made one is only remembered here; the device is told nothing. Any other
    /// goes to the device, and r3cui follows it again; so does a hand-made one that stands for an activity.
    fn select(&mut self, id: String) {
        let made = self.host.inputs().into_iter().find(|i| i.custom && i.id == id);
        let activity = made.as_ref().and_then(|i| self.host.activity_of(i));
        let own = made.is_some() && activity.is_none();
        let id = activity.unwrap_or(id);
        let mut modules = self.host.modules().clone();
        modules.current = own.then(|| id.clone());
        if modules != *self.host.modules() {
            self.apply(modules);
        }
        self.home.wanted = None;
        self.global.picked(&id);
        if !own {
            self.global.select_input(&self.host, id);
        }
    }

    fn home_screen(&self, current: Option<&Input>) -> HomeScreen {
        // An activity that failed half-way, or was stopped, is still what is on, as the card over the tiles has it.
        let is_on = current.is_some_and(|i| self.host.is_on(i) == Some(true) || self.global.view(&self.host).on);
        let other = self.home.other.as_ref().map(|o| Other { title: o.media.title.clone(), place: self.host.name_of(&o.on), paused: o.media.paused, leads: o.input.is_some() });
        HomeScreen { apps: global::home_apps(&self.host, current, is_on), arranged: self.host.modules().home.clone(), other }
    }

    /// Opens an app on its box, once that has its input on. `false` when there is none for it.
    fn open_on(&mut self, app: HomeApp) -> bool {
        let current = self.current();
        let is_on = |i: &Input| self.host.is_on(i).unwrap_or_else(|| self.global.view(&self.host).on);
        if self.host.seat_of(current.as_ref()).as_ref() == Some(&app.on) && current.as_ref().is_some_and(is_on) {
            self.home.wanted = None;
            self.host.open_app(&app.on, &app.target, &app.name)
        } else if let Some(input) = self.host.input_with(&app.on) {
            self.select(input.id.clone());
            self.home.wanted = Some((input.id, app));
            true
        } else {
            false
        }
    }

    /// The page of the user's own beside the input, of the place it has there, and the button on that.
    fn own_tile(&self, page: usize, at: usize) -> Option<(String, OwnTile)> {
        let here = self.current()?;
        let page = self.host.modules().pages_beside(&here.id).nth(page)?;
        Some((page.id.clone(), page.tiles.get(at)?.clone()))
    }

    /// The channel in this place of the list beside the input, or among those the user keeps, and whose it is.
    fn channel(&self, at: usize, kept: bool) -> Option<(String, LibraryItem)> {
        let current = self.current();
        let (driver, library) = if kept { self.host.favourites(current.as_ref())? } else { self.host.library(current.as_ref()).and_then(|(id, library)| Some((id, library?)))? };
        let channel = library.list.items.get(at).filter(|i| !i.target.is_empty())?;
        Some((driver.to_string(), channel.clone()))
    }

    /// Does what a button on a page of the user's own is for. `false` when that is gone, or cannot be done.
    fn do_tile(&mut self, tile: OwnTile) -> bool {
        match tile.does {
            Does::Run { driver, target } if TargetKind::App.name_in(&target).is_some() => {
                self.host.has_apps(&driver) && self.open_on(HomeApp { on: driver, target, name: tile.name, place: String::new() })
            }
            Does::Run { driver, target } => self.host.run(&Binding { driver, target }),
            Does::Input { input } => {
                let is_there = self.host.inputs().iter().any(|i| i.id == input);
                if is_there {
                    self.select(input);
                }
                is_there
            }
            Does::Lamp { lamp } => {
                let known = self.host.lights().unwrap_or_default().into_iter().find(|l| l.id == lamp && l.there);
                if let Some(l) = &known {
                    self.host.send_lights(LightsIntent { of: vec![lamp], what: LightIntent::On(!l.on) });
                }
                known.is_some()
            }
            // Its two buttons are the volume keys.
            Does::Volume | Does::Gap => true,
        }
    }

    /// Tells the screen of the input picked last once the user is there: what it is for can be opened then. An app they
    /// asked for on its box goes before that.
    fn arrive(&mut self) {
        if self.global.arrived(&self.host) {
            let current = self.current();
            match self.home.wanted.take().filter(|(input, _)| current.as_ref().is_some_and(|i| i.id == *input)) {
                Some((_, app)) => drop(self.host.open_app(&app.on, &app.target, &app.name)),
                None => drop(self.host.send_ui(current.as_ref(), UiIntent::Picked)),
            }
        } else if !self.global.awaits() {
            self.home.wanted = None;
        }
    }

    /// The device went to another input by itself: r3cui goes with it, off a hand-made one.
    fn follow_device(&mut self) {
        if self.global.device_moved(&self.host) && self.host.modules().current.is_some() {
            let mut modules = self.host.modules().clone();
            modules.current = None;
            self.apply(modules);
        }
    }

    fn current(&self) -> Option<Input> {
        self.host.current(&self.global.view(&self.host).input)
    }

    fn stage(&self) -> Stage {
        self.host.stage(self.current().as_ref())
    }
}

/// The made-up core's PINs, in turn.
#[cfg(feature = "demo")]
fn demo_pins() -> impl FnMut() -> String + Send + 'static {
    let mut next = crate::app::demo::data::WEB_PINS.iter().cycle();
    move || next.next().map(|p| p.to_string()).unwrap_or_default()
}

/// `UC_DATA_HOME` on the remote (the only place it may write), seeded from the archive's `config/`; `./config` on
/// the desktop.
fn store() -> Store {
    let config = config_dir();
    match std::env::var_os("UC_DATA_HOME") {
        Some(data) => Store::new(std::path::Path::new(&data), Some(&config)),
        None => Store::new(&config, None),
    }
}

/// The saved setup, or a first one from the old settings, or none.
fn first_modules(store: &Store) -> Modules {
    match store.load() {
        Ok(Some(m)) => m,
        Ok(None) => {
            let first = settings::get().legacy_modules().unwrap_or_default();
            if first != Modules::default() {
                let _ = store.save(&first).map_err(|e| tracing::warn!("{}: {e}", store.path.display()));
            }
            first
        }
        Err(e) => {
            tracing::error!("{e}: starting with no drivers");
            match store.keep_copy() {
                Ok(()) => tracing::warn!("what was set up is kept as {BAD_FILE}"),
                Err(e) => tracing::error!("{}: {e}", store.path.display()),
            }
            Modules::default()
        }
    }
}

fn config_dir() -> std::path::PathBuf {
    std::env::var_os("UC_CONFIG_HOME").map_or_else(|| "config".into(), std::path::PathBuf::from)
}

/// Where r3cui may write what it keeps: `UC_DATA_HOME` on the remote, `./config` on the desktop.
pub(crate) fn data_dir() -> std::path::PathBuf {
    std::env::var_os("UC_DATA_HOME").map_or_else(config_dir, std::path::PathBuf::from)
}

/// Removes something kept there; it not being there is fine.
pub(crate) fn forget(path: &std::path::Path) -> std::io::Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

struct Session<'a> {
    front: &'a mut Frontend,
    system: System,
    wifi: Wifi,
    voice: VoiceKey,
    /// r3cui's bridge integration, to tell how a voice session ended; none in the demo.
    bridge: Option<r3cui_bridge::link::LinkHandle>,
    /// Demo only: pretend every driver is unreachable.
    links_down: bool,
}

/// The microphone is live for `session`: the haptic cue to talk, and the aurora blooms.
fn live(session: u32) {
    feedback::play(feedback::VOICE_LIVE);
    crate::view::voice::live(session);
}

impl Session<'_> {
    /// A join is over: a failed one takes its saved network away. Whether this ended a join in progress.
    fn end_join(&mut self, link: &Link, weak: &slint::Weak<AppWindow>, outcome: Outcome) -> bool {
        let Some(attempt) = self.wifi.end_join() else { return false };
        if outcome != Outcome::Joined {
            link.forget(&attempt);
        }
        finish_join(weak, outcome);
        true
    }

    async fn join(&mut self, link: &Link, request: Request, later: &mpsc::UnboundedSender<Later>) {
        if !link.join(&mut self.wifi, request, later).await {
            let _ = later.send(Later::Joined(Outcome::Failed));
        }
    }

    /// Put everything on screen, and tell the UI slot whether it is showing.
    fn show(&mut self, weak: &slint::Weak<AppWindow>) {
        let current = self.front.current();
        let on = self.front.global.view(&self.front.host).on;
        let lit = self.system.awake && on;
        // On the charger it does not sleep, and what plays is followed in the dark, to light up for what comes on.
        let glances = self.system.charging && on && crate::view::idle::glances();
        self.front.host.set_dark(!lit);
        self.front.host.follow_library(current.as_ref(), lit || glances);
        let stage = self.front.host.stage(current.as_ref());
        for todo in self.voice.answered(self.front.host.voice().as_ref()) {
            if let (voice_key::Do::Report(msg), Some(bridge)) = (todo, &self.bridge) {
                bridge.send(msg);
            }
        }
        if self.system.awake && self.front.home.open {
            self.front.home.other = self.front.host.elsewhere(current.as_ref());
        }
        let m = self.model(current.as_ref(), &stage);
        self.front.host.show(current.as_ref(), lit || glances, self.system.awake && self.front.home.open);
        self.front.arrive();
        if let Some(on) = self.front.host.box_of(current.as_ref()).filter(|_| lit) {
            self.front.icons.want(weak, &self.front.host, &on);
        }
        if let Some(here) = current.as_ref().filter(|_| lit) {
            self.front.icons.want_on_pages(weak, &self.front.host, &here.id);
        }
        let boxes: BTreeSet<&String> = m.home.apps.iter().filter(|_| self.system.awake && self.front.home.open).map(|app| &app.on).collect();
        for on in boxes {
            self.front.icons.want(weak, &self.front.host, on);
        }
        self.sync_other(weak);
        self.sync_poster(weak, stage.media.as_ref(), m.app_mark);
        self.front.backgrounds.show(weak, data_dir(), &self.front.host.modules().backgrounds);
        show_settings(weak, self.front.settings.page(&self.front.host));
        show_software(weak, self.front.software.view(Instant::now(), self.system.battery));
        crate::view::language::show(weak);
        crate::view::clock::show(weak);
        crate::view::air::show(weak, self.front.host.climate());
        crate::view::amp::show(weak, self.front.host.amp());
        crate::view::lamps::show(weak, self.front.host.lights());
        crate::view::typing::show(weak, self.front.host.typing(current.as_ref()));
        crate::remote::power_saving::show(weak, self.system.power_saving);
        render(weak, &m);
        // What is new is on the screen by then, dark as that is.
        if self.front.latest.is_new(stage.media.as_ref(), Instant::now()) && glances {
            ui(weak, |app| crate::view::idle::glance(&app));
        }
        // After the rest, so that what plays is there as the wall goes, and one gives way to the other.
        let beside = self.front.host.library(current.as_ref()).map(|(id, library)| (self.front.host.name_of(id), library));
        self.front.wall.show(stage.library.as_ref(), beside);
        let favourites = self.front.host.favourites(current.as_ref()).map(|(_, favourites)| favourites);
        self.front.favourites.show(weak, favourites);
        if let Some(to) = self.front.host.leads_to() {
            ui(weak, move |app| crate::view::pages::turn(&app, to));
        }
    }

    fn voice_do(&mut self, link: &Link, later: &mpsc::UnboundedSender<Later>, todo: Vec<voice_key::Do>) {
        for d in todo {
            match d {
                voice_key::Do::Driver(intent) => {
                    match &intent {
                        r3cui_sdk::api::VoiceIntent::Audio { pcm, .. } => crate::app::meter::hear(crate::app::meter::measure(pcm, voice_key::SAMPLE_RATE)),
                        r3cui_sdk::api::VoiceIntent::Cancel { .. } => feedback::stop(),
                        _ => {}
                    }
                    self.front.host.send_voice(intent);
                }
                voice_key::Do::CoreStart(s) => {
                    let link = link.clone();
                    tokio::spawn(async move { link.voice_start(s).await });
                    // The demo has no microphone to wait for: its made-up voice starts at once.
                    if self.bridge.is_none() {
                        live(s);
                    }
                }
                voice_key::Do::Live(s) => live(s),
                voice_key::Do::CoreEnd(s) => {
                    let link = link.clone();
                    tokio::spawn(async move { link.voice_end(s).await });
                }
                voice_key::Do::StartAfter(s, wait) => {
                    feedback::play(feedback::VOICE_WARMING);
                    let later = later.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        let _ = later.send(Later::VoiceStartDue(s));
                    });
                }
                voice_key::Do::EndAfter(s, wait) => {
                    let later = later.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(wait).await;
                        let _ = later.send(Later::VoiceEndDue(s));
                    });
                }
                voice_key::Do::Report(msg) => {
                    if let Some(bridge) = &self.bridge {
                        bridge.send(msg);
                    }
                }
            }
        }
    }

    /// Settings → Integrations: what a pick or back leads to.
    fn settings(&mut self, weak: &slint::Weak<AppWindow>, action: Settings, later: &mpsc::UnboundedSender<Later>) {
        let front = &mut *self.front;
        let effect = match action {
            Settings::Open => {
                front.settings.open();
                front.give_up();
                Effect::Stay
            }
            Settings::OpenForInputs => {
                front.settings.open_for_inputs(&front.host);
                front.give_up();
                let focus = front.settings.page(&front.host).focus as i32;
                ui(weak, move |app| app.go_to(PageId::Integrations, focus));
                Effect::Stay
            }
            Settings::OpenForApps(pinned) => {
                front.give_up();
                let Some(on) = front.host.box_of(front.current().as_ref()) else { return };
                let effect = front.settings.open_for_apps(&front.host, &on, pinned);
                let focus = front.settings.page(&front.host).focus as i32;
                ui(weak, move |app| app.go_to(PageId::Integrations, focus));
                effect
            }
            Settings::OpenForChannel(at, kept) => {
                front.give_up();
                let Some((driver, channel)) = front.channel(at, kept) else { return };
                front.settings.open_for_channel(driver, Pin { target: channel.target, name: channel.title });
                ui(weak, move |app| app.go_to(PageId::Integrations, 0));
                Effect::Stay
            }
            Settings::OpenForTile(page, at) => {
                front.give_up();
                let Some((page, _)) = front.own_tile(page, at) else { return };
                front.settings.open_for_tile(page, at);
                ui(weak, move |app| app.go_to(PageId::Integrations, 0));
                Effect::Stay
            }
            Settings::Pick(i) => front.settings.pick(i, &front.host),
            Settings::Back => front.settings.back(),
            Settings::Step(dir, places) => {
                front.settings.step(dir, &places);
                Effect::Stay
            }
            Settings::Jump(key, places) => {
                front.settings.jump(key, &places);
                Effect::Stay
            }
            Settings::Tap(key) => front.settings.tap_key(key, &front.host),
            Settings::Reset => front.settings.reset(&front.host),
            Settings::Text(text) => {
                let focus = front.settings.page(&front.host).focus as i32;
                ui(weak, move |app| app.go_to(PageId::Integrations, focus));
                front.settings.text_entered(&text, &front.host)
            }
        };
        self.run(weak, effect, later);
    }

    fn run(&mut self, weak: &slint::Weak<AppWindow>, effect: Effect, later: &mpsc::UnboundedSender<Later>) {
        let front = &mut *self.front;
        match effect {
            Effect::Stay => {}
            Effect::Apply(modules) => front.apply(modules),
            Effect::Done(modules) => {
                front.apply(modules);
                ui(weak, |app| app.go_to(PageId::Home, 0));
            }
            Effect::GiveUp => front.give_up(),
            Effect::Load { driver, kind } => {
                front.settings.loading(&driver, kind);
                show_settings(weak, front.settings.page(&front.host));
                if let Some(targets) = front.host.targets(&driver, kind) {
                    let later = later.clone();
                    tokio::spawn(async move {
                        let targets = targets.await;
                        let _ = later.send(Later::Targets { driver, kind, targets });
                    });
                }
            }
            Effect::Text { title, caption, text, kind } => {
                let focus = front.settings.page(&front.host).focus as i32;
                ui(weak, move |app| {
                    app.global::<Kb>().set_purpose(KbPurpose::Text);
                    app.global::<Kb>().set_kind(kind);
                    app.global::<Kb>().set_title(title.into());
                    app.global::<Kb>().set_caption(caption.into());
                    app.global::<Cfg>().set_focus(focus);
                    app.global::<Kb>().invoke_start(text.into());
                    app.go_to(PageId::Keyboard, 0);
                });
            }
            Effect::Code { title, caption, len } => {
                let focus = front.settings.page(&front.host).focus as i32;
                ui(weak, move |app| {
                    app.global::<Kb>().set_purpose(KbPurpose::Code);
                    app.global::<Kb>().set_kind(InputKind::Text);
                    app.global::<Kb>().set_title(title.into());
                    app.global::<Kb>().set_caption(caption.into());
                    app.global::<Kb>().set_min_len(len as i32);
                    app.global::<Cfg>().set_focus(focus);
                    app.global::<Kb>().invoke_start(Default::default());
                    app.go_to(PageId::Keyboard, 0);
                });
            }
            Effect::Pair { driver, apply } => {
                if let Some(modules) = apply {
                    front.apply(modules);
                }
                front.give_up();
                let start = front.host.driver(&driver).and_then(|d| d.pair());
                let later = later.clone();
                tokio::spawn(async move {
                    let started = match start {
                        Some(start) => start.await,
                        None => Err(PairError::Failed(i18n::tr("Set it up first").into())),
                    };
                    let _ = later.send(Later::PairStarted(started));
                });
            }
            Effect::Finish { code } => match front.pairer.take() {
                Some(mut pairer) => {
                    let later = later.clone();
                    let waiting = tokio::spawn(async move {
                        let checked = pairer.finish(&code).await;
                        let _ = later.send(Later::PairChecked(checked, pairer));
                    });
                    front.waiting = Some(waiting.abort_handle());
                }
                None => {
                    let lost = front.settings.pair_checked(Err(PairError::Failed(i18n::tr("Pairing was interrupted").into())), &front.host);
                    self.run(weak, lost, later);
                }
            },
            Effect::Learn { driver } => {
                front.give_up();
                let lesson = front.host.driver(&driver).and_then(|d| d.learn());
                let later = later.clone();
                let waiting = tokio::spawn(async move {
                    let heard = match lesson {
                        Some(lesson) => lesson.await,
                        None => Err(i18n::tr("Set it up first").into()),
                    };
                    let _ = later.send(Later::Learned(heard));
                });
                front.waiting = Some(waiting.abort_handle());
            }
            Effect::Try { driver, key } => {
                if let Some(trial) = front.host.driver(&driver).and_then(|d| d.try_key(&key)) {
                    let later = later.clone();
                    tokio::spawn(async move {
                        let _ = later.send(Later::Tried(trial.await));
                    });
                }
            }
            Effect::Leave => ui(weak, |app| app.go_to(PageId::Menu, app.global::<Menu>().invoke_row(MenuItem::Integrations))),
            Effect::Home => ui(weak, |app| app.go_to(PageId::Home, 0)),
            Effect::OpenConfigurator => ui(weak, |app| {
                app.global::<Configurator>().set_opened_from(PageId::Integrations);
                app.go_to(PageId::Configurator, 0);
            }),
        }
    }

    fn model(&self, current: Option<&Input>, stage: &Stage) -> Model {
        let host = &self.front.host;
        let g = self.front.global.view(host);
        let links: Vec<health::Link> = host
            .statuses()
            .into_iter()
            .map(|(id, name, status)| health::Link { in_use: host.in_use(&id, current), name, status: if self.links_down { Status::new(Health::Down) } else { status } })
            .collect();
        let warning = health::warning(&self.wifi.ssid, &links);
        let input = current.map_or(g.input.clone(), |i| i.id.clone());
        let on = g.on.then_some(input.as_str());
        let inputs: Vec<InputEntry> = host.inputs().into_iter().filter(|i| !i.hidden).map(|i| global::entry(host, i, on)).collect();
        let no_inputs = global::no_inputs(host, self.links_down);
        let reach = |role| global::reach_of(host, self.links_down, role);
        let now = Instant::now();
        let media = stage.media.as_ref();
        let (duration, position) = media.map_or((0.0, 0.0), |m| (m.total.as_secs_f64(), m.position_at(now).as_secs_f64()));
        Model {
            key_light: host.key_light().unwrap_or_default(),
            wifi_ssid: self.wifi.ssid.clone(),
            wifi: self.wifi.networks.clone(),
            wifi_saved: self.wifi.saved.clone(),
            wifi_link: self.wifi.link.clone(),
            wifi_band: self.wifi.band.clone(),
            scanning: self.wifi.scanning,
            warning,
            volume: g.volume,
            has_volume: host.has_volume(),
            volume_blind: g.blind,
            floor_db: g.floor_db,
            volume_reach: reach(Role::Volume),
            power_reach: reach(Role::Power),
            voice_reach: reach(Role::Voice),
            volume_max: g.volume_max,
            muted: g.muted,
            inputs,
            activities: host.has_activities(),
            no_inputs,
            has_voice: host.has_voice(),
            holds: host.holds(),
            voice: self.voice.shown(host.voice().as_ref()).cloned(),
            progress: self.front.progress(),
            input,
            switching: g.switching,
            staged: current.is_some_and(|i| i.ui.is_some()),
            library: stage.library.is_some(),
            own_library: host.has_library(current),
            title: media.map(|m| m.title.clone()).unwrap_or_default(),
            paused: media.is_none_or(|m| m.paused),
            duration,
            position,
            media_format: media.map(|m| m.format.clone()).unwrap_or_default(),
            media_sub: media.map(|m| m.subtitle.clone()).unwrap_or_default(),
            viewer: media.map(|m| m.viewer.clone()).unwrap_or_default(),
            has_audio: media.is_some_and(|m| !m.audio.is_empty()),
            has_subtitles: media.is_some_and(|m| !m.subtitles.is_empty()),
            seekable: media.is_none_or(|m| m.seekable),
            runs_on: media.is_some_and(|m| m.runs_on),
            pages: global::pages(host, current),
            home: self.front.home_screen(current),
            app: stage.app.as_ref().map(|a| a.name.clone()).unwrap_or_default(),
            app_mark: stage.app.as_ref().and_then(|a| marks::app(&a.name)),
            battery: self.system.battery,
            charging: self.system.charging,
            awake: self.system.awake,
            power_on: g.on,
        }
    }

    /// The picture of what plays on another device, in small.
    fn sync_other(&mut self, weak: &slint::Weak<AppWindow>) {
        let Some(media) = self.front.home.other.as_ref().map(|other| &other.media) else { return };
        let now = (media.poster.clone(), media.poster_else.clone(), media.poster_is_logo);
        if now == self.front.home.art {
            return;
        }
        self.front.home.art = now.clone();
        let is_newest = self.front.home.run.begin();
        let weak = weak.clone();
        tokio::task::spawn_blocking(move || {
            let (url, or, is_logo) = now;
            let picture = (!url.is_empty()).then(|| fetch_image_or(&url, &or)).and_then(|p| p.map_err(|e| tracing::info!("what plays elsewhere, {}: {e:#}", crate::art::shown(&url))).ok());
            let picture = picture.map(|p| crate::art::beside_a_line(&p, is_logo));
            ui(&weak, move |app| {
                if is_newest() {
                    app.global::<crate::Tiles>().set_other_picture(picture.map(slint::Image::from_rgba8).unwrap_or_default());
                }
            });
        });
    }

    /// Fetch the artwork whenever what's playing changes: the poster, and behind it the item's backdrop (the poster
    /// again when it has none), blurred. A song that comes without a cover, or with one that may not be its own, gets the one
    /// found for it, and the name of its artist with that where nobody says it. Without either the screen takes the colour of
    /// the app that plays it. What is still to come is waited for.
    fn sync_poster(&mut self, weak: &slint::Weak<AppWindow>, media: Option<&Media>, app: Option<&marks::App>) {
        let now = Artwork::of(media, app);
        if now == self.front.artwork {
            return;
        }
        // Whose the song before was says nothing of this one.
        ui(weak, |app| app.global::<Playback>().set_found_artist(slint::SharedString::default()));
        if media.is_some_and(|m| m.poster_pending) {
            return;
        }
        let (song, in_doubt) = (media.and_then(song_of), media.is_some_and(|m| m.poster_in_doubt));
        let (url, or, is_logo) = (now.url.clone(), now.or.clone(), now.is_logo);
        let (own, fanart) = (now.tint, media.map(|m| m.backdrop.clone()).unwrap_or_default());
        self.front.artwork = now;
        // One asked for before may take longer, and is not to end up over this one.
        let is_newest = self.front.poster_run.begin();
        let weak = weak.clone();
        tokio::task::spawn_blocking(move || {
            let fetch_or = |u: &str, or: &str| (!u.is_empty()).then(|| fetch_image_or(u, or).map_err(|e| tracing::warn!("artwork {}: {e:#}", crate::art::shown(u))).ok()).flatten();
            let fetch = |u: &str| fetch_or(u, "");
            let given = fetch_or(&url, &or).map(|p| if is_logo { crate::art::logo_on_screen(&p) } else { p });
            // One whose address leads nowhere has none, and what is wide is a still of the song's video.
            let is_cover = given.as_ref().is_some_and(|p| !in_doubt && !(song.is_some() && crate::art::is_still(p)));
            let is_nobodys = song.as_ref().is_some_and(|(_, song, _)| song.artist.is_empty());
            let found = song.filter(|(_, song, _)| !is_cover || song.artist.is_empty()).and_then(|(title, song, length)| cover::find(&title, &song, length));
            let artist = found.as_ref().filter(|_| is_nobodys).and_then(|cover| cover.artist.clone()).unwrap_or_default();
            let found = found.filter(|cover| cover.is_sure || !is_cover).and_then(|cover| fetch(&cover.address));
            let (poster, fanart) = (found.or(given), fetch(&fanart));
            let is_logo = is_logo && poster.is_some();
            // A logo is not seen on a copy of itself, least of all a white one.
            let backdrop = fanart.as_ref().or(poster.as_ref().filter(|_| !is_logo)).map(backdrop_pixels);
            let tint = poster.as_ref().and_then(vibrant::accent).or(own);
            let poster = poster.as_ref().map(poster_pixels);
            ui(&weak, move |app| {
                if !is_newest() {
                    return;
                }
                set_poster_accent(&app, tint);
                app.global::<Playback>().set_found_artist(artist.into());
                app.global::<Playback>().set_poster(poster.map(slint::Image::from_rgba8).unwrap_or_default());
                app.global::<Playback>().set_poster_is_logo(is_logo);
                app.global::<Playback>().set_backdrop(backdrop.map(slint::Image::from_rgba8).unwrap_or_default());
            });
        });
    }
}

/// What the picture of what plays is made from: with another of these it is another picture.
#[derive(Debug, Clone, Default, PartialEq)]
struct Artwork {
    /// Where its poster is, and where else, and whether that is a logo.
    url: String,
    or: String,
    is_logo: bool,
    /// While that is nowhere, or may not be its own: the song to find a cover for.
    song: Option<(String, Song, Duration)>,
    /// And the colour that goes without any, of the app that plays it.
    tint: Option<(u8, u8, u8)>,
}

impl Artwork {
    fn of(media: Option<&Media>, app: Option<&marks::App>) -> Self {
        let Some(m) = media else { return Self::default() };
        // Where nobody says whose the song is, the picture is not taken on trust either.
        if !m.poster.is_empty() && !m.poster_in_doubt && m.song.as_ref().is_none_or(|s| !s.artist.is_empty()) {
            return Self { url: m.poster.clone(), or: m.poster_else.clone(), is_logo: m.poster_is_logo, ..Self::default() };
        }
        Self { url: m.poster.clone(), or: m.poster_else.clone(), is_logo: m.poster_is_logo, song: song_of(m), tint: app.map(|a| a.rgb) }
    }
}

/// The song that plays, by its title, whose it is and how long, to the tenth of a second.
fn song_of(m: &Media) -> Option<(String, Song, Duration)> {
    Some((m.title.clone(), m.song.clone()?, Duration::from_millis(m.total.as_secs() * 1000 + u64::from(m.total.subsec_millis() / 100 * 100))))
}

/// Tells the newest of several pieces of work from those begun before it, which may end after it.
#[derive(Default)]
struct Newest(Arc<AtomicU64>);

impl Newest {
    /// Begins another: what it gives says whether that is still the newest.
    fn begin(&self) -> impl Fn() -> bool + Send + 'static {
        let (runs, own) = (self.0.clone(), self.0.fetch_add(1, Ordering::Relaxed) + 1);
        move || runs.load(Ordering::Relaxed) == own
    }
}

/// The picker's rows (label, detail) and the one on now; subtitles start with Off.
fn tracks(media: Option<&Media>, picker: Picker) -> (Vec<(String, String)>, usize) {
    let Some(m) = media else { return (vec![], usize::MAX) };
    let rows = |list: &[r3cui_sdk::api::Track]| list.iter().map(|t| (t.label.clone(), t.detail.clone())).collect::<Vec<_>>();
    match picker {
        Picker::Audio => (rows(&m.audio), m.audio_current.unwrap_or(usize::MAX)),
        Picker::Subtitles => {
            let mut all = vec![(i18n::tr("Off").to_string(), String::new())];
            all.extend(rows(&m.subtitles));
            (all, m.subtitle_current.map_or(0, |i| i + 1))
        }
    }
}

pub(crate) async fn run(weak: &slint::Weak<AppWindow>, actions: &mut mpsc::UnboundedReceiver<UiAction>, front: &mut Frontend) -> anyhow::Result<()> {
    let cfg = coreapi::Config::from_env()?;
    set_status(weak, false, i18n::trf("Connecting to {}…", &[&cfg.url]));
    let (core, events) = coreapi::connect(cfg).await?;
    let (mut system, wifi) = tokio::join!(System::load(&core), Wifi::load(&core));
    system.power_saving = load_settings(weak, &core).await;
    if let Err(e) = core.announce_ui(&crate::remote::selfupdate::current_version().to_string()).await {
        tracing::warn!("telling the core which UI this is: {e}");
    }
    crate::remote::software::finish_pending_revoke(&core).await;
    // Presses made while offline would otherwise fire in a burst on reconnect. The page the user has turned to is none.
    while let Ok(action) = actions.try_recv() {
        match action {
            UiAction::AtPage(page) => front.host.at(page),
            UiAction::AtHome(yes) => front.home.open = yes,
            _ => {}
        }
    }
    serve(weak, actions, front, Link::Core(core), events, system, wifi).await
}

/// The session proper, over a link to the remote: `run`'s core, or the demo's stand-in.
pub(crate) async fn serve(
    weak: &slint::Weak<AppWindow>,
    actions: &mut mpsc::UnboundedReceiver<UiAction>,
    front: &mut Frontend,
    link: Link,
    mut events: mpsc::Receiver<coreapi::Event>,
    system: System,
    wifi: Wifi,
) -> anyhow::Result<()> {
    let mut bridge = link.bridge();
    let mut session = Session { front, system, wifi, voice: VoiceKey::default(), bridge: bridge.as_ref().map(|r| r.handle.clone()), links_down: false };
    session.front.host.set_infrared(Some(link.infrared()));
    let (activities, activity_news) = link.activities();
    session.front.host.set_activities(Some(activities));
    session.show(weak);
    set_status(weak, true, String::new());

    let overlay = Arc::new(AtomicU64::new(0));
    let (later_tx, mut later_rx) = mpsc::unbounded_channel::<Later>();
    software::run(session.front.software.on_connect(Instant::now()), &link, &later_tx, weak);
    {
        let (link, later) = (link.clone(), later_tx.clone());
        tokio::spawn(async move {
            match link.localization().await {
                Ok(cfg) => drop(later.send(Later::Localization(cfg))),
                Err(e) => tracing::warn!("the remote's language and time zone: {e}"),
            }
            match link.time_zones().await {
                Ok(names) => drop(later.send(Later::TimeZones(names))),
                Err(e) => tracing::warn!("the core's time zones: {e}"),
            }
        });
    }
    let keys = link.backlight();
    if let (Some(keys), Some(mode)) = (&keys, session.system.mode) {
        keys.on_power_mode(mode);
    }
    let refresh_wifi = |delay: Duration| {
        let (link, tx) = (link.clone(), later_tx.clone());
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            let _ = tx.send(Later::Wifi(link.scan().await));
        });
    };
    let mut tick = tokio::time::interval(CLOCK_TICK);
    let mut changes = session.front.host.changes();
    let mut reported_volume = session.front.host.volume().map(|v| v.level);
    let mut volume_gate = slider::Pacer::new(Duration::from_millis(settings::get().volume_interval_ms.unwrap_or(DEFAULT_VOLUME_GAP_MS)), VOLUME_MAX_WAIT);
    // What the slides over a volume without a level have not made a press of yet.
    let mut slid = 0;
    // The keys the slide under way has made, where the strip goes forward and back.
    let mut pressed = 0;
    // Spawns the timer a `Send::Later` asks for, or sends at once.
    let pace = |gate: &mut slider::Pacer, send: slider::Send, host: &Host| match send {
        slider::Send::Now(v) => {
            tracing::info!("slider volume {v} (from {} moves)", gate.take_merged());
            host.send_volume(VolumeIntent::Set(v));
        }
        slider::Send::Later(wait) => {
            let tx = later_tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(wait).await;
                let _ = tx.send(Later::SendVolume);
            });
        }
        slider::Send::Wait => {}
    };
    loop {
        tokio::select! {
            _ = tick.tick() => {
                if session.wifi.join_timed_out(Instant::now()) {
                    let _ = later_tx.send(Later::Joined(Outcome::TimedOut));
                }
                software::run(session.front.software.tick(Instant::now()), &link, &later_tx, weak);
                if let Some(server) = clock::change(|c| c.due(Instant::now())) {
                    let (link, later) = (link.clone(), later_tx.clone());
                    tokio::spawn(async move {
                        let answer = link.time_offset(&server).await;
                        let _ = later.send(Later::TimeSynced { server, answer });
                    });
                }
                if statistics::enabled() {
                    statistics::tick(session.system.awake, !session.wifi.ssid.is_empty());
                }
                session.show(weak);
            }
            Ok(()) = changes.changed() => {
                session.front.keep_renewed();
                session.front.global.heard(&session.front.host);
                session.front.follow_device();
                let level = session.front.host.volume().map(|v| v.level);
                if level != reported_volume {
                    reported_volume = level;
                    if let Some(v) = level {
                        let send = volume_gate.reported(v, Instant::now());
                        pace(&mut volume_gate, send, &session.front.host);
                    }
                }
                session.show(weak);
            }
            Some(event) = next_bridge(&mut bridge) => {
                let todo = session.voice.bridge(event);
                session.voice_do(&link, &later_tx, todo);
                session.show(weak);
            }
            Some(later) = later_rx.recv() => {
                match later {
                    Later::VoiceStartDue(s) => {
                        let todo = session.voice.start_due(s);
                        session.voice_do(&link, &later_tx, todo);
                    }
                    Later::VoiceEndDue(s) => {
                        let todo = session.voice.end_due(s);
                        session.voice_do(&link, &later_tx, todo);
                    }
                    Later::Wifi(found) => session.wifi.found(found),
                    Later::PowerSaving(cfg) => session.system.power_saving = Some(cfg),
                    // A language r3cui has no words for keeps the one it speaks.
                    Later::Localization(cfg) => {
                        match i18n::find(&cfg.language_code) {
                            Some(index) => crate::view::language::speak(weak, index),
                            None => tracing::info!("the remote speaks {}, which r3cui does not", cfg.language_code),
                        }
                        clock::change(|c| c.localized(&cfg.time_zone, cfg.time_format_24h));
                        lookup::channels::at_home_in(&cfg.time_zone);
                    }
                    Later::TimeZones(names) => clock::change(|c| c.zones_named(names)),
                    Later::TimeSynced { server, answer } => clock::change(|c| c.synced(&server, answer, Instant::now())),
                    Later::Targets { driver, kind, targets } => {
                        let front = &mut *session.front;
                        if front.settings.targets_loaded(&driver, kind, targets) {
                            front.save_known();
                        }
                    }
                    Later::PairStarted(started) => {
                        let front = &mut *session.front;
                        let effect = match started {
                            Ok(pairer) => {
                                let shown = pairer.shown();
                                front.pairer = Some(pairer);
                                front.settings.pair_started(Ok(shown), &front.host)
                            }
                            Err(e) => front.settings.pair_started(Err(e), &front.host),
                        };
                        session.run(weak, effect, &later_tx);
                    }
                    Later::PairChecked(checked, pairer) => {
                        let front = &mut *session.front;
                        front.waiting = None;
                        if checked == Err(PairError::WrongCode) {
                            front.pairer = Some(pairer);
                        }
                        let effect = front.settings.pair_checked(checked, &front.host);
                        session.run(weak, effect, &later_tx);
                    }
                    Later::Learned(heard) => {
                        let front = &mut *session.front;
                        front.waiting = None;
                        let effect = front.settings.key_learned(heard, &front.host);
                        session.run(weak, effect, &later_tx);
                    }
                    Later::Tried(sent) => session.front.settings.key_tried(sent),
                    Later::Software(event) => software::run(session.front.software.on_event(event, Instant::now()), &link, &later_tx, weak),
                    Later::SendVolume => {
                        let send = volume_gate.due(Instant::now());
                        pace(&mut volume_gate, send, &session.front.host);
                    }
                    Later::Joined(outcome) => {
                        if session.end_join(&link, weak, outcome) && outcome == Outcome::Joined {
                            refresh_wifi(WIFI_REFRESH_AFTER_JOIN);
                        }
                    }
                    Later::JoinStatus(status) => {
                        if session.wifi.joined_by(&status) && session.end_join(&link, weak, Outcome::Joined) {
                            refresh_wifi(WIFI_REFRESH_AFTER_JOIN);
                        }
                    }
                }
                session.show(weak);
            }
            ev = events.recv() => {
                let Some(ev) = ev else { break };
                tracing::debug!(msg = %ev.msg, cat = ?ev.cat, data = %ev.data, "event");
                match ev.typed() {
                    CoreEvent::PowerModeChange(p) => {
                        session.system.on_power_mode(&p);
                        if let Some(keys) = &keys {
                            keys.on_power_mode(p.mode);
                        }
                        session.show(weak);
                    }
                    CoreEvent::BatteryStatus(b) => {
                        session.system.on_battery(&b);
                        session.show(weak);
                    }
                    CoreEvent::WifiChange(w) => {
                        let response = session.wifi.on_event(&w);
                        if let Some(outcome) = response.outcome {
                            let _ = later_tx.send(Later::Joined(outcome));
                        }
                        if response.check {
                            let (link, tx) = (link.clone(), later_tx.clone());
                            tokio::spawn(async move {
                                if let Some(status) = link.wifi_status().await {
                                    let _ = tx.send(Later::JoinStatus(status));
                                }
                            });
                        }
                        if response.refresh {
                            refresh_wifi(Duration::ZERO);
                        }
                    }
                    CoreEvent::SoftwareUpdate(update) => {
                        let commands = session.front.software.on_event(software::Event::FirmwareUpdate(update), Instant::now());
                        software::run(commands, &link, &later_tx, weak);
                        session.show(weak);
                    }
                    CoreEvent::ActivityChange(change) => drop(activity_news.send(News::Activity(change))),
                    CoreEvent::PlayerChange(change) => drop(activity_news.send(News::Player(change))),
                    CoreEvent::Assistant(_) | CoreEvent::Other => {}
                }
            }
            Some(action) = actions.recv() => {
                let front = &mut *session.front;
                match action {
                    UiAction::Button(b) => match b.route() {
                        // The overlay says why, and nothing is sent.
                        Some(Route::Volume(_)) if !global::ready(&front.host, session.links_down, Role::Volume) => flash_volume(weak, &overlay),
                        Some(Route::Volume(VolumeKey::Mute)) => {
                            flash_volume(weak, &overlay);
                            let muted = front.global.view(&front.host).muted;
                            front.global.toggle_mute(&front.host, muted);
                        }
                        Some(Route::Volume(key)) => {
                            show_volume_going(weak, key == VolumeKey::Up);
                            flash_volume(weak, &overlay);
                            feedback::play(feedback::VOLUME);
                            front.host.send_volume(if key == VolumeKey::Up { VolumeIntent::Up } else { VolumeIntent::Down });
                        }
                        Some(Route::Remote(key)) => {
                            let current = front.current();
                            if !front.host.key(current.as_ref(), key) {
                                tracing::info!("{key:?}: nothing in this input's remote slot");
                            }
                        }
                        None => {}
                    },
                    UiAction::Hold(button) => {
                        front.host.run_hold(button);
                    }
                    UiAction::PlayPause => {
                        front.host.send_ui(front.current().as_ref(), UiIntent::PlayPause);
                    }
                    UiAction::Seek(by) => {
                        front.host.send_ui(front.current().as_ref(), UiIntent::Seek(by));
                    }
                    UiAction::Climate(intent) => front.host.send_climate(intent),
                    UiAction::Amp(intent) => front.host.tell_amp(intent),
                    UiAction::Lights(intent) => front.host.send_lights(intent),
                    UiAction::Type(intent) => front.host.type_there(front.current().as_ref(), intent),
                    UiAction::AtHome(yes) => front.home.open = yes,
                    UiAction::OpenHomeApp(app) => drop(front.open_on(app)),
                    UiAction::ArrangeHome(home) if home != front.host.modules().home => front.apply(Modules { home, ..front.host.modules().clone() }),
                    UiAction::ArrangeHome(_) => {}
                    UiAction::GoElsewhere => {
                        if let Some(input) = front.home.other.as_ref().and_then(|other| other.input.clone()) {
                            front.select(input);
                            ui(weak, |app| app.go_to(PageId::Home, 0));
                        }
                    }
                    UiAction::PlayPauseElsewhere => {
                        if let Some(other) = &front.home.other {
                            front.host.play_pause_on(&other.on);
                        }
                    }
                    UiAction::Library(intent) => {
                        front.host.send_ui(front.current().as_ref(), intent);
                    }
                    UiAction::AtPage(page) => front.host.at(page),
                    UiAction::OpenApp(at) => {
                        let on = front.host.box_of(front.current().as_ref()).unwrap_or_default();
                        if let Some(pin) = front.host.modules().pins(&on).get(at).cloned() {
                            front.host.open_app(&on, &pin.target, &pin.name);
                        }
                    }
                    UiAction::OpenFavourite(at) => {
                        if let Some((driver, channel)) = front.channel(at, true) {
                            front.host.run(&Binding { driver, target: channel.target });
                        }
                    }
                    UiAction::TapTile(page, at) => {
                        if let Some((_, tile)) = front.own_tile(page, at) {
                            front.do_tile(tile);
                        }
                    }
                    UiAction::OpenPicker(p) => {
                        let (rows, current) = tracks(front.stage().media.as_ref(), p);
                        show_tracks(weak, rows, current);
                    }
                    UiAction::PickTrack(p, i) => {
                        let intent = match p {
                            Picker::Audio => UiIntent::Audio(i),
                            Picker::Subtitles => UiIntent::Subtitle(i.checked_sub(1)),
                        };
                        front.host.send_ui(front.current().as_ref(), intent);
                    }
                    UiAction::SelectInput(id) => front.select(id),
                    UiAction::Power(what) => link.system_command(match what {
                        PowerAction::Restart => SystemCommand::Reboot,
                        PowerAction::PowerOff => SystemCommand::PowerOff,
                    }),
                    UiAction::PowerHeld if !global::ready(&front.host, session.links_down, Role::Power) => {}
                    UiAction::PowerHeld => {
                        let on = front.global.view(&front.host).on;
                        // An app may be waiting for just that to come on.
                        if on {
                            front.home.wanted = None;
                        }
                        front.global.toggle_power(&front.host, on);
                    }
                    UiAction::Backlight(wanted) => {
                        if let Some(keys) = &keys {
                            keys.show(wanted);
                        }
                    }
                    UiAction::Display { brightness, auto } => link.set_display(brightness, auto),
                    UiAction::VoiceKey { down: true } if !global::ready(&front.host, session.links_down, Role::Voice) => {}
                    UiAction::VoiceKey { down } => {
                        let todo = if down { session.voice.press(Instant::now(), session.front.host.voice().as_ref()) } else { session.voice.release(Instant::now(), link.voice_grace()) };
                        session.voice_do(&link, &later_tx, todo);
                    }
                    UiAction::Wake => link.wake(),
                    UiAction::VoiceDismiss => session.voice.dismiss(session.front.host.voice().as_ref()),
                    UiAction::ActivityDismiss => front.put_away(),
                    UiAction::Slider(gesture) if crate::app::onboarding::strip_goes(crate::app::onboarding::on_screen(), &gesture) == crate::app::onboarding::Strip::Tour => {
                        let weak = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            if let Some(app) = weak.upgrade() {
                                match gesture {
                                    slider::Gesture::Steps { by, .. } => app.global::<crate::Onboard>().invoke_slide(by),
                                    slider::Gesture::Slid(_) => {}
                                    slider::Gesture::DoubleTap => app.global::<crate::Onboard>().invoke_toggle_mute(),
                                }
                            }
                        });
                    }
                    UiAction::Slider(gesture) if slider::seeks() && gesture != slider::Gesture::DoubleTap => front.seek(weak, &overlay, &gesture, &mut pressed),
                    UiAction::Slider(slider::Gesture::Slid(_)) => {}
                    UiAction::Slider(_) if !global::ready(&front.host, session.links_down, Role::Volume) => flash_volume(weak, &overlay),
                    UiAction::Slider(slider::Gesture::Steps { by: n, .. }) if front.global.view(&front.host).blind => {
                        let presses = global::presses(&mut slid, n);
                        if presses != 0 {
                            show_volume_going(weak, presses > 0);
                            feedback::play(feedback::VOLUME);
                        }
                        flash_volume(weak, &overlay);
                        for _ in 0..presses.abs() {
                            front.host.send_volume(if presses > 0 { VolumeIntent::Up } else { VolumeIntent::Down });
                        }
                    }
                    UiAction::Slider(slider::Gesture::Steps { by: n, .. }) => {
                        let g = front.global.view(&front.host);
                        let v = slide(g.volume, n, g.volume_max);
                        feedback::play(if v == g.volume { feedback::SLIDER_LIMIT } else { feedback::VOLUME });
                        front.global.slide_to(v);
                        flash_volume(weak, &overlay);
                        let send = volume_gate.offer(v, Instant::now());
                        pace(&mut volume_gate, send, &front.host);
                    }
                    UiAction::Slider(slider::Gesture::DoubleTap) => {
                        feedback::play(feedback::SLIDER_MUTE);
                        flash_volume(weak, &overlay);
                        let muted = front.global.view(&front.host).muted;
                        front.global.toggle_mute(&front.host, muted);
                    }
                    UiAction::WifiBand => {
                        link.toggle_band(&mut session.wifi).await;
                        // The remote reconnects on the new band; look again once it has.
                        refresh_wifi(link.settle(WIFI_REFRESH_AFTER_BAND_SWITCH));
                    }
                    UiAction::WifiScan => {
                        link.start_scan(&mut session.wifi);
                        // The saved networks need no scan.
                        refresh_wifi(Duration::ZERO);
                        // SCAN_COMPLETED normally brings the results sooner; this covers a missed event.
                        refresh_wifi(link.settle(WIFI_REFRESH_AFTER_SCAN));
                    }
                    UiAction::WifiRefresh => refresh_wifi(Duration::ZERO),
                    UiAction::WifiJoin { ssid, hex, password, saved } => session.join(&link, Request { ssid, hex, password, saved }, &later_tx).await,
                    UiAction::WifiDisconnect => {
                        link.disconnect();
                        refresh_wifi(link.settle(WIFI_REFRESH_AFTER_ACTION));
                    }
                    UiAction::WifiForget(id) => {
                        link.forget_saved(id);
                        refresh_wifi(link.settle(WIFI_REFRESH_AFTER_ACTION));
                    }
                    UiAction::WifiRetry => {
                        if let Some(request) = session.wifi.last.clone() {
                            session.join(&link, request, &later_tx).await;
                        }
                    }
                    UiAction::WifiCancel => {
                        if let Some(attempt) = session.wifi.end_join() {
                            link.forget(&attempt);
                        }
                    }
                    UiAction::Integrations(action) => session.settings(weak, action, &later_tx),
                    UiAction::Background { pages, picture } => front.put_behind(&pages, picture.as_deref()),
                    UiAction::Reset => front.reset(),
                    UiAction::BackupOpened => front.show_backup(weak),
                    UiAction::BackupUndo => {
                        if let Some(Err(why)) = front.undo_backup(weak) {
                            tracing::warn!("{why}");
                        }
                        front.show_backup(weak);
                    }
                    UiAction::Software(action) => software::run(front.software.act(action, Instant::now()), &link, &later_tx, weak),
                    UiAction::PowerSaving(setting, index) => {
                        let next = session.system.power_saving.and_then(|cfg| crate::remote::power_saving::picked(cfg, setting, index));
                        if let Some(next) = next {
                            let (link, later) = (link.clone(), later_tx.clone());
                            tokio::spawn(async move {
                                match link.set_power_saving(next).await {
                                    Ok(cfg) => drop(later.send(Later::PowerSaving(cfg))),
                                    Err(e) => tracing::warn!("set_power_saving_cfg: {e}"),
                                }
                            });
                        }
                    }
                    UiAction::Language(index) => {
                        crate::view::language::speak(weak, index);
                        let (link, code) = (link.clone(), i18n::LANGUAGES[i18n::current()].code);
                        tokio::spawn(async move {
                            if let Err(e) = link.set_language(code).await {
                                tracing::warn!("setting the remote's language to {code}: {e}");
                            }
                        });
                    }
                    UiAction::Clock(action) => {
                        let tell = clock::change(|c| c.act(action, chrono::Utc::now()));
                        if let Err(e) = clock::save(&data_dir()) {
                            tracing::warn!("the clock's settings were not saved: {e}");
                        }
                        let link = link.clone();
                        tokio::spawn(async move {
                            let told = match tell {
                                clock::Tell::Nothing => Ok(()),
                                clock::Tell::Zone(name) => {
                                    lookup::channels::at_home_in(&name);
                                    link.set_time_zone(name).await
                                }
                                clock::Tell::H24(h24) => link.set_time_format(h24).await,
                            };
                            if let Err(e) = told {
                                tracing::warn!("set_localization_cfg: {e}");
                            }
                        });
                    }
                    UiAction::Web(call, reply) => {
                        let _ = reply.send(front.web(weak, call));
                    }
                    #[cfg(feature = "demo")]
                    UiAction::DemoKey(key) => crate::app::demo::toggle(key, &mut session.system, &mut session.links_down),
                    #[cfg(not(feature = "demo"))]
                    UiAction::DemoKey(_) => {}
                }
                session.show(weak);
            }
        }
    }
    session.front.host.set_infrared(None);
    session.front.host.set_activities(None);
    Ok(())
}

/// The bridge's next event; never resolves without a bridge.
async fn next_bridge(bridge: &mut Option<r3cui_bridge::link::Link>) -> Option<r3cui_bridge::link::LinkEvent> {
    match bridge {
        Some(r) => r.events.recv().await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_setup_that_cannot_be_read_is_kept_when_another_is_saved() {
        let dir = std::env::temp_dir().join(format!("r3cui-bad-setup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let store = Store::new(&dir, None);
        std::fs::write(&store.path, r#"{ "drivers": { "shield": { "typ"#).unwrap();
        assert_eq!(first_modules(&store), Modules::default());
        store.save(&Modules::default()).unwrap();
        assert!(std::fs::read_to_string(dir.join(BAD_FILE)).unwrap().contains("shield"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn another_song_is_another_picture_only_while_it_brings_none() {
        let song = |title: &str, poster: &str| Media { poster: poster.into(), song: Some(Song { artist: "Santana".into(), album: "Abraxas".into() }), ..Media::titled(title) };
        let spotify = marks::app("Spotify");
        let of = |m: &Media| Artwork::of(Some(m), spotify);
        assert_ne!(of(&song("Oye Como Va", "")), of(&song("Samba Pa Ti", "")), "its cover is looked for by its name");
        assert_eq!(of(&song("Oye Como Va", "a.jpg")), of(&song("Samba Pa Ti", "a.jpg")));
        assert_eq!(of(&song("Oye Como Va", "a.jpg")).tint, None, "the picture has colours of its own");
        let doubted = |title: &str| Media { poster_in_doubt: true, ..song(title, "a.jpg") };
        assert_ne!(of(&doubted("Oye Como Va")), of(&doubted("Samba Pa Ti")), "that may still be the one before");
        assert_ne!(of(&doubted("Oye Como Va")), of(&song("Oye Como Va", "a.jpg")));
        let nobodys = |title: &str| Media { song: Some(Song::default()), ..song(title, "a.jpg") };
        assert_ne!(of(&nobodys("Oye Como Va")), of(&nobodys("Samba Pa Ti")));
        assert_eq!((of(&Media::titled("A film")).tint, Artwork::of(None, spotify)), (spotify.map(|a| a.rgb), Artwork::default()));
    }

    /// The window is kept, as the front has only a weak hold of it.
    fn front(host: Host) -> (AppWindow, Frontend) {
        let app = crate::view::library::tests::a_window();
        let front = Frontend { host, store: None, global: Global::default(), wall: Wall::new(app.as_weak()), favourites: Favourites::default(), settings: Integrations::default(), pairer: None, waiting: None, artwork: Artwork::default(), poster_run: Newest::default(), icons: Icons::default(), backgrounds: Backgrounds::default(), put_away: PutAway::default(), home: AtHome::default(), latest: Latest::new(Instant::now()), software: Software::new("0.0.0".parse().unwrap(), || "0000".to_string()) };
        (app, front)
    }

    #[tokio::test]
    async fn a_button_of_the_users_own_does_what_it_is_for() {
        use host::testing::{Fakes, FAKE_WAKER, FAKE_GLOBAL, FAKE_LAMPS};
        use host::{OwnPage, TileShows, TileSize};
        use r3cui_sdk::api::Light;
        let fakes = Fakes::default();
        let mut m = Modules::default();
        let specs = [&FAKE_WAKER, &FAKE_GLOBAL, &FAKE_LAMPS];
        for spec in specs {
            m.add_driver(spec.id, Default::default());
        }
        let films = m.add_input("Films", None, Some(FAKE_WAKER.id.into())).unwrap();
        let music = m.add_input("Music", None, None).unwrap();
        m.current = Some(music.clone());
        let page = m.add_page("Movie night").unwrap();
        let run = |driver: &str, target: &str| Does::Run { driver: driver.into(), target: target.into() };
        let does = [run(FAKE_WAKER.id, "app.films"), run(FAKE_GLOBAL.id, "scene.dim"), Does::Lamp { lamp: "light.sofa".into() }, Does::Input { input: films.clone() }, run(FAKE_GLOBAL.id, "app.films"), Does::Input { input: "gone".into() }];
        let tiles = does.into_iter().map(|does| OwnTile { does, size: TileSize::Half, name: "Films".into(), mark: None, shows: TileShows::Logo, colour: None }).collect();
        m.change_page(OwnPage { id: page.clone(), tiles, ..OwnPage::default() });
        let (_app, mut front) = front(Host::new(fakes.registry_of(&specs), m));
        let (telly, home, lamps) = (fakes.get(FAKE_WAKER.id), fakes.get(FAKE_GLOBAL.id), fakes.get(FAKE_LAMPS.id));
        let mut press = |at: usize| {
            let (of, tile) = front.own_tile(0, at).expect("it is beside every input");
            assert_eq!(of, page);
            let done = front.do_tile(tile);
            (done, front.current().map(|i| i.id))
        };
        assert_eq!(press(2), (false, Some(music.clone())), "there is no such lamp");
        lamps.set_lights(vec![Light { id: "light.sofa".into(), there: true, on: true, ..Light::default() }]);
        assert!(press(2).0);
        assert_eq!(lamps.lights_intents(), [LightsIntent { of: vec!["light.sofa".into()], what: LightIntent::On(false) }]);
        assert_eq!((press(1).0, home.activated()), (true, vec!["scene.dim".to_string()]));
        assert_eq!((press(4).0, press(5).0), (false, false), "it has no apps, and there is no such input");
        assert_eq!(press(0), (true, Some(films.clone())), "the app is for another box: its input comes first");
        assert!(telly.apps_opened().is_empty());
        assert_eq!(press(3), (true, Some(films.clone())));
        let mut m = front.host.modules().clone();
        m.set_hidden(&films, true);
        m.current = Some(music);
        front.apply(m);
        let (_, app) = front.own_tile(0, 0).unwrap();
        assert!(!front.do_tile(app), "there is no input to watch it on");
        assert!(front.own_tile(1, 0).is_none() && front.own_tile(0, 6).is_none());
    }

    #[tokio::test]
    async fn the_strip_goes_forward_and_back_in_what_plays() {
        use host::testing::{Fakes, FAKE_PAIRABLE};
        use slider::Gesture::{Slid, Steps};
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_PAIRABLE.id, Default::default());
        m.current = m.add_input("Watch", Some(FAKE_PAIRABLE.id.into()), Some(FAKE_PAIRABLE.id.into()));
        let (app, mut front) = front(Host::new(fakes.registry_of(&[&FAKE_PAIRABLE]), m));
        let (tv, weak, overlay) = (fakes.get(FAKE_PAIRABLE.id), app.as_weak(), Arc::default());
        let plays = |seekable, front: Option<&str>| tv.set_stage(Stage { media: Some(Media { total: Duration::from_secs(6000), position: Duration::from_secs(60), paused: true, seekable, ..Media::titled("Up") }), front: front.map(Into::into), ..Stage::default() });
        let mut slide = |all: i32| {
            tv.ui_intents();
            tv.keys();
            let mut pressed = 0;
            front.seek(&weak, &overlay, &Steps { by: 1, all: None }, &mut pressed);
            for all in [all / 2, all] {
                front.seek(&weak, &overlay, &Steps { by: all, all: Some(all) }, &mut pressed);
            }
            assert!(tv.ui_intents().is_empty(), "only as the finger leaves");
            front.seek(&weak, &overlay, &Slid(all), &mut pressed);
            assert_eq!(pressed, 0);
            (tv.ui_intents(), tv.keys())
        };
        plays(true, None);
        assert_eq!(slide(6), (vec![UiIntent::Seek(30)], vec![]));
        assert_eq!(slide(-40), (vec![UiIntent::Seek(-60)], vec![]), "no further than to where it begins");
        assert_eq!(slide(0), (vec![], vec![]), "the finger came back");
        plays(false, None);
        assert_eq!(slide(-11), (vec![], vec![RemoteKey::Left; 2]), "its app cannot be told: as with the arrows");
        plays(false, Some("com.example.launcher"));
        assert_eq!(slide(20), (vec![], vec![]), "they are for what is in front of it");
        tv.set_stage(Stage::default());
        assert_eq!(slide(20), (vec![], vec![]), "nothing plays");
    }

    #[tokio::test]
    async fn an_app_on_the_home_screen_opens_once_its_box_is_on() {
        use host::testing::{Fakes, FAKE_BOX, FAKE_OWN_KEYS, FAKE_WAKER};
        use host::{Binding, Pin};
        use r3cui_sdk::api::{Power, SourceIntent, Sources};
        let fakes = Fakes::default();
        let mut m = Modules::default();
        for spec in [&FAKE_OWN_KEYS, &FAKE_WAKER, &FAKE_BOX] {
            m.add_driver(spec.id, Default::default());
        }
        m.bind(Role::Source, Some(Binding { driver: FAKE_OWN_KEYS.id.into(), target: FAKE_OWN_KEYS.id.into() }));
        m.set_pins(FAKE_WAKER.id, vec![Pin { target: "app.films".into(), name: "Films".into() }]);
        let host = Host::new(fakes.registry_of(&[&FAKE_OWN_KEYS, &FAKE_WAKER, &FAKE_BOX]), m);
        let (_app, mut front) = front(host);
        let (activities, waker, telly) = (fakes.get(FAKE_OWN_KEYS.id), fakes.get(FAKE_WAKER.id), fakes.get(FAKE_BOX.id));
        let list = vec!["Watch Waker".to_string(), "Watch Telly".into()];
        let is_on = |name: &str| {
            activities.set_sources(Sources { current: name.into(), list: list.clone() });
            activities.set_inputs_on(&[name]);
            activities.set_power(Power { on: !name.is_empty() });
        };
        is_on("Watch Telly");
        assert!(front.home_screen(front.current().as_ref()).apps.is_empty(), "those of a box that is not on");
        is_on("");
        let films = front.home_screen(front.current().as_ref()).apps.remove(0);
        assert_eq!(films.name, "Films");
        front.open_on(films.clone());
        front.arrive();
        assert_eq!((activities.source_intents(), waker.apps_opened()), (vec![SourceIntent::Select("Watch Waker".into())], vec![]), "its activity comes first");
        activities.set_under_way(true);
        is_on("Watch Waker");
        front.global.heard(&front.host);
        front.arrive();
        assert!(waker.apps_opened().is_empty(), "that is not done yet");
        activities.set_under_way(false);
        front.arrive();
        front.arrive();
        assert_eq!(waker.apps_opened(), ["app.films"], "once");
        assert!(!waker.ui_intents().contains(&UiIntent::Picked), "and nothing else of the input's own");
        // The box answers, or one more tap would only be impatience.
        tokio::time::sleep(Duration::from_millis(20)).await;
        front.open_on(films.clone());
        assert_eq!((waker.apps_opened().len(), activities.source_intents()), (2, vec![]), "it is on: at once");

        // Whoever goes elsewhere before it is on does not want it any more.
        is_on("");
        front.open_on(films.clone());
        front.select("Watch Telly".into());
        front.arrive();
        is_on("Watch Waker");
        front.global.heard(&front.host);
        front.arrive();
        assert_eq!((waker.apps_opened().len(), telly.apps_opened().len()), (2, 0));
        // One that failed is none of those that are on, and is what is on all the same: it does not bring the apps of every box.
        activities.set_inputs_on(&[]);
        assert!(front.current().is_some_and(|i| i.id == "Watch Telly") && front.home_screen(front.current().as_ref()).apps.is_empty());

        // A hand-made input is only gone to, unless what is on its screen is watched with an activity: then it is that.
        activities.source_intents();
        let mut m = front.host.modules().clone();
        let made = m.add_input("Channels", None, Some(FAKE_BOX.id.into())).unwrap();
        front.apply(m);
        front.select(made.clone());
        assert_eq!((front.current().map(|i| i.id), activities.source_intents()), (Some(made.clone()), vec![]));
        telly.set_activity(Some("Watch Telly"));
        front.select(made);
        assert_eq!((front.host.modules().current.clone(), activities.source_intents()), (None, vec![SourceIntent::Select("Watch Telly".into())]));
    }

    #[test]
    fn only_another_title_that_plays_is_new() {
        let began = Instant::now();
        let mut latest = Latest::new(began);
        let mut is_new = |second: u64, media: Option<Media>| latest.is_new(media.as_ref(), began + Duration::from_secs(second));
        let plays = |title: &str, subtitle: &str| Some(Media { subtitle: subtitle.into(), ..Media::titled(title) });
        let paused = |title: &str| Some(Media { paused: true, ..Media::titled(title) });
        assert!(!is_new(2, plays("Up", "")) && !is_new(40, plays("Up", "")), "it played before the app was there");
        assert!(!is_new(41, paused("Down")) && is_new(42, plays("Down", "")) && !is_new(43, plays("Down", "")));
        assert!(!is_new(44, None) && !is_new(60, plays("Down", "")) && !is_new(61, plays("", "")), "the same again");
        assert!((62..2000).all(|second| !is_new(second, paused("Down"))) && !is_new(2000, plays("Down", "")), "a long pause");
        assert!(is_new(2400, plays("Down", "")), "another evening");
        assert!(is_new(2401, plays("A series", "S1 E1")) && is_new(2402, plays("A series", "S1 E2")));
        let coming = Media { poster_pending: true, ..Media::titled("Brave") };
        assert!(!is_new(2403, Some(coming.clone())) && is_new(2405, Some(Media { poster_pending: false, ..coming })), "with its own picture");
    }

    #[test]
    fn what_was_put_away_stays_away_whatever_else_is() {
        let of = |name: &str, run: u32, why: Option<&str>| Some(Progress { name: name.into(), run, failed: why.map(str::to_string), ..Default::default() });
        let (app, activity) = (of("Twitch", 1, Some("It did not open")), of("Watch a film", 1, None));
        let named = |p: Option<Progress>| p.map(|p| p.name).unwrap_or_default();
        let mut away = PutAway::default();
        assert_eq!(named(away.left(app.clone(), activity.clone())), "Twitch", "one after the other");
        away.put(app.clone(), activity.clone());
        assert_eq!(named(away.left(app.clone(), activity.clone())), "Watch a film", "though both are the first of their kind");
        away.put(app.clone(), activity.clone());
        assert_eq!(away.left(app.clone(), activity), None);
        assert_eq!(away.left(app.clone(), None), None, "the activity is over, and brings the app back no more than before");
        assert_eq!(named(away.left(app, of("Watch a film", 1, Some("The TV does not answer")))), "Watch a film", "it failed since");
        assert_eq!(named(away.left(of("Twitch", 2, Some("It did not open")), None)), "Twitch", "another try");
    }

    #[test]
    fn only_the_newest_picture_asked_for_is_shown() {
        let all = Newest::default();
        let first = all.begin();
        assert!(first());
        let second = all.begin();
        assert!(!first() && second(), "however long the first one takes");
    }
}
