//! Settings → Integrations: the drivers set up, global control, and the inputs with their slots. Every screen is a
//! list drawn from the host and the driver specs, so a new driver needs no new screen. This is the logic alone: it
//! says what to show and what to do, and the session does it.

use crate::{Dot, InputKind, KeyBadge, NavKey, PhysicalKey, RowGlyph};
use r3cui_sdk::api::{Field, FieldKind, Health, PairError, Paired, Pairing, Provides, ShownCode, Spec, Target, TargetKind, Taught, TAUGHT_INPUT, TAUGHT_KEY, TELLS_APPS};
use crate::app::keypad::{self, Place};
use host::config::NOTHING;
use host::{Binding, Does, HoldAction, Host, Input, KnownTargets, Modules, OwnTile, Pin, Role, Slot, TileSize};
use buttons::Button;
use crate::view::{add_input, inputs_place, status_word};
use crate::app::global::own_mark;
use crate::app::swatch::{self, SWATCHES};
use crate::app::teaching::{self, Act, Entry, Lesson};

#[derive(Debug, Clone, PartialEq)]
enum Screen {
    Root,
    Manage,
    Global,
    PickRole(Role),
    Driver(String),
    PickField { driver: String, key: &'static str },
    /// Which of all it has there are to be (`FieldKind::AllBut`).
    PickMany { driver: String, key: &'static str },
    Remove(String),
    Add,
    Inputs,
    Input(String),
    AddInput,
    DeleteInput(String),
    PickIcon(Marked),
    PickColour(String),
    PickSlot { input: Slotted, slot: Slot },
    Pairing(String),
    /// The keypad: every key of the remote, to pick the one to give an action.
    Keys,
    /// What holding one key does, over the keypad.
    KeyAction(Button),
    /// What `driver` lists of this kind, to run when the key is held.
    PickAction { key: Button, driver: String, kind: TargetKind },
    /// The keys of a device that learns them from another remote.
    Keyed(String),
    /// One of them: learning it, trying it, forgetting it.
    LearnKey { driver: String, key: String },
    /// The apps pinned for a box.
    Apps(String),
    /// One of them: its place, and taking it off.
    App { driver: String, target: String },
    /// Those the box has, to pin or to take off.
    PickApps(String),
    /// A channel of a TV's list: keeping it as a favourite; or its place among those, and taking it off.
    Channel { driver: String, channel: Pin },
    /// A button on a page of the user's own, by its place: that, its size, and taking it off.
    Tile { page: String, at: usize },
}

/// Whose mark the icon picker sets.
#[derive(Debug, Clone, PartialEq)]
enum Marked {
    Input(String),
    Hold(Button),
}

/// Whose slot a picker fills.
#[derive(Debug, Clone, PartialEq)]
enum Slotted {
    Input(String),
    /// The input being added, not made yet.
    New,
}

/// The input being added, until it is made.
#[derive(Debug, Clone, Default, PartialEq)]
struct Draft {
    name: String,
    remote: Option<String>,
    ui: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Row {
    /// A driver's mark, as SVG path data.
    pub icon: &'static str,
    /// The mark stands large, in its own colour.
    pub large: bool,
    pub glyph: RowGlyph,
    pub label: String,
    pub detail: String,
    pub value: String,
    pub chevron: bool,
    pub checked: bool,
    pub dot: Dot,
    /// Erases or removes something: red.
    pub danger: bool,
    /// The detail is a warning.
    pub warn: bool,
    /// The caption of the section this row starts; empty for none.
    pub head: &'static str,
}

/// One tile of a picker that is a grid: a mark, or a colour.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct GridItem {
    /// The caption of the section it is in; empty for none.
    pub section: &'static str,
    pub name: &'static str,
    /// SVG path data; a colour's tile has none.
    pub mark: &'static str,
    pub colour: Option<(u8, u8, u8)>,
    pub checked: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Page {
    pub title: String,
    pub rows: Vec<Row>,
    /// A line over the rows, in the warning colour.
    pub note: String,
    /// The header's round button clears global control.
    pub reset: bool,
    /// The keypad, when this screen is it or sits over it.
    pub keypad: Option<Keypad>,
    /// The screen is a grid of these instead of rows.
    pub grid: Vec<GridItem>,
    /// The screen is this code, for the user to approve elsewhere.
    pub code: Option<ShownCode>,
    /// The screen is this, until what it waits for happens.
    pub waiting: Option<Waiting>,
    pub focus: usize,
    /// How many screens deep: the page slides as this changes.
    pub depth: usize,
}

/// What the user is to do elsewhere before the screen goes on.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Waiting {
    /// The mark of the integration that waits.
    pub icon: &'static str,
    pub headline: String,
    pub message: String,
}

/// The keypad's own content. An action screen over it takes the page's title and rows, so the keypad keeps these.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Keypad {
    pub focused: PhysicalKey,
    pub markers: Vec<Marker>,
    /// An action screen is over it.
    pub sheet: bool,
    pub title: String,
    pub value: String,
    pub row: Row,
}

/// What a key of the photo wears.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Marker {
    pub key: PhysicalKey,
    pub badge: KeyBadge,
    /// The action's mark as path data.
    pub mark: &'static str,
}

/// Where a pairing has got to.
#[derive(Debug, Clone, Default, PartialEq)]
enum Phase {
    /// The device is being contacted.
    #[default]
    Starting,
    /// The device shows its code; the keyboard is up, or was and was left.
    Waiting,
    Checking,
    /// r3cui shows a code, and waits for it to be approved.
    Showing(ShownCode),
    Failed(String),
}

fn code_title() -> &'static str {
    i18n::tr("Pairing code")
}
fn name_caption() -> &'static str {
    i18n::tr("Name")
}
fn code_caption() -> &'static str {
    i18n::tr("Shown on the device")
}
fn code_wrong() -> &'static str {
    i18n::tr("Wrong code, try again")
}

/// What the keyboard types for a setup field. A target field is picked from a list, never typed.
fn input_kind(kind: FieldKind) -> InputKind {
    match kind {
        FieldKind::Url => InputKind::Url,
        FieldKind::Email => InputKind::Email,
        FieldKind::Secret | FieldKind::Credential => InputKind::Password,
        FieldKind::Text | FieldKind::Port | FieldKind::Target(_) | FieldKind::AllBut(_) | FieldKind::Toggle => InputKind::Text,
    }
}

#[derive(Debug, PartialEq)]
pub(crate) enum Effect {
    Stay,
    Apply(Modules),
    /// Apply these, and back to the home screen.
    Done(Modules),
    /// Fetch what a target field can point at from `driver`; `targets_loaded` brings them.
    Load { driver: String, kind: TargetKind },
    Text { title: String, caption: String, text: String, kind: InputKind },
    /// The keyboard for a pairing code of `len` characters.
    Code { title: String, caption: String, len: usize },
    /// Start pairing `driver`, once `apply` (if any) has restarted it with what it needs.
    Pair { driver: String, apply: Option<Modules> },
    /// Give the code to the pairing under way; an empty one waits for the shown code to be approved.
    Finish { code: String },
    /// Drop the pairing or the lesson under way.
    GiveUp,
    /// Have `driver` learn the next key pressed on another remote; `key_learned` brings it.
    Learn { driver: String },
    /// Have `driver` send its key; `key_tried` says how it went.
    Try { driver: String, key: String },
    Leave,
    /// Back to the home screen.
    Home,
    /// Open the configurator's page.
    OpenConfigurator,
}

#[derive(Debug, Clone, PartialEq)]
enum Editing {
    Field { driver: String, key: &'static str },
    Name(String),
    Hold(Button),
    NewName,
    /// A key of the user's own for a device that learns them; its id begins with this.
    NewKey { driver: String, prefix: &'static str },
    Code,
}

#[derive(Default)]
pub(crate) struct Integrations {
    /// The screens open, each with its focused row.
    stack: Vec<(Screen, usize)>,
    /// What the open picker offers; `None` while loading.
    targets: Option<Vec<Target>>,
    /// `targets` is the list this driver gave last time, not a fresh one.
    saved: Option<String>,
    /// Whose list the open picker has asked for.
    asked: Option<(String, TargetKind)>,
    known: KnownTargets,
    editing: Option<Editing>,
    phase: Phase,
    lesson: Lesson,
    draft: Draft,
    /// The key the keypad's ring is on.
    key: PhysicalKey,
    /// Opened from the home screen, where back from the first screen leads.
    from_home: bool,
}

/// The rows of Global control, in order.
pub(crate) const GLOBAL_ROLES: [Role; 4] = [Role::Volume, Role::Source, Role::Power, Role::Voice];

/// What a key can be set to run when held.
const ACTIONS: [TargetKind; 5] = [TargetKind::Script, TargetKind::Button, TargetKind::Scene, TargetKind::App, TargetKind::Command];

fn run_label(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Script => i18n::tr("Run a script"),
        TargetKind::Button => i18n::tr("Press a button"),
        TargetKind::Scene => i18n::tr("Activate a scene"),
        TargetKind::App => i18n::tr("Open an app"),
        TargetKind::Command => i18n::tr("Send a command"),
        _ => "",
    }
}

fn verb(kind: TargetKind) -> &'static str {
    match kind {
        TargetKind::Button => i18n::tr("Presses"),
        TargetKind::Scene => i18n::tr("Activates"),
        TargetKind::App => i18n::tr("Opens"),
        TargetKind::Command => i18n::tr("Sends"),
        _ => i18n::tr("Runs"),
    }
}

/// Which kind of thing the id of something a key runs names.
fn kind_of(target: &str) -> TargetKind {
    let domain = target.split_once('.').map_or(target, |(domain, _)| domain);
    ACTIONS.into_iter().find(|k| k.domain() == domain).unwrap_or(TargetKind::Script)
}

/// The mark a new action wears until it is given another.
fn default_mark(kind: TargetKind) -> &'static marks::Mark {
    match kind {
        TargetKind::Button => &marks::CONTROLLER,
        TargetKind::Scene => &marks::TV,
        _ => marks::GENERIC,
    }
}

/// "Runs script.movie_night": what holding the key does, as the keypad's row says it. An app's or a command's id says
/// nothing to a person, so those name the device.
fn runs(host: &Host, b: &Binding) -> String {
    let id = &b.target;
    match kind_of(id) {
        TargetKind::Button => i18n::trf("Presses {}", &[id]),
        TargetKind::Scene => i18n::trf("Activates {}", &[id]),
        TargetKind::App => i18n::trf("Opens an app on {}", &[&name_of(host, &b.driver)]),
        TargetKind::Command => i18n::trf("Sends a command to {}", &[&name_of(host, &b.driver)]),
        _ => i18n::trf("Runs {}", &[id]),
    }
}

/// The first screen's rows: Global control, Inputs, Manage integrations.
const ROOT_GLOBAL: usize = 0;
const ROOT_INPUTS: usize = 1;
const ROOT_MANAGE: usize = 2;
fn key_actions() -> &'static str {
    i18n::tr("Key actions")
}
fn key_count(count: usize) -> String {
    if count == 0 { no_inputs_shown().to_string() } else { count.to_string() }
}
fn key_actions_detail(host: &Host) -> String {
    match (host.modules().global.holds.len(), actions(host).as_slice()) {
        (0, [(driver, _), rest @ ..]) if rest.iter().all(|(d, _)| d == driver) => i18n::trf("Hold a key to run {}", &[&name_of(host, driver)]),
        (0, _) => i18n::tr("Hold a key to run an action").to_string(),
        (1, _) => i18n::tr("1 key runs an action").to_string(),
        (n, _) => i18n::trf("{} keys run an action", &[&n]),
    }
}
fn learned_keys() -> &'static str {
    i18n::tr("Keys")
}
fn manage_row() -> &'static str {
    i18n::tr("Manage integrations")
}
fn delete_input() -> &'static str {
    i18n::tr("Delete input")
}
fn waiting_row() -> &'static str {
    i18n::tr("Waiting for the source's inputs")
}
fn no_inputs_shown() -> &'static str {
    i18n::tr("None")
}
fn apps_row() -> &'static str {
    i18n::tr("Apps")
}
fn add_app() -> &'static str {
    i18n::tr("Add apps")
}
fn icon_row() -> &'static str {
    i18n::tr("Icon")
}
fn colour_row() -> &'static str {
    i18n::tr("Colour")
}
/// A grid picker's first tile, and the value of its row: the input keeps the mark or colour it would have anyway.
fn automatic() -> &'static str {
    i18n::tr("Automatic")
}
/// What a field left empty does: a driver finds its own profile and player, and goes without anything else.
fn unset(kind: FieldKind) -> &'static str {
    match kind {
        FieldKind::Target(TargetKind::Profile | TargetKind::Viewer | TargetKind::Server | TargetKind::MediaPlayer | TargetKind::Emitter | TargetKind::Group | TargetKind::Country) => automatic(),
        _ => i18n::tr("None"),
    }
}
/// Manage integrations lists one row per driver, then Add and the web row.
fn add_row() -> &'static str {
    i18n::tr("Add integration")
}
fn web_row() -> &'static str {
    i18n::tr("Set up from a computer")
}

/// A setup field's label in the current language: the drivers keep theirs as constants in English.
fn field_label(f: &Field) -> &'static str {
    match f.label {
        "Host" => i18n::tr("Host"),
        "Address" => i18n::tr("Address"),
        "WebSocket port" => i18n::tr("WebSocket port"),
        "Web server port" => i18n::tr("Web server port"),
        "Username" => i18n::tr("Username"),
        "Self-signed" => i18n::tr("Self-signed"),
        "Port" => i18n::tr("Port"),
        "Password" => i18n::tr("Password"),
        "Key" => i18n::tr("Key"),
        "Credential" => i18n::tr("Credential"),
        "Certificate" => i18n::tr("Certificate"),
        "Allow self-signed certificate" => i18n::tr("Allow self-signed certificate"),
        "Access token" => i18n::tr("Access token"),
        "Profile" => i18n::tr("Profile"),
        "Profile PIN" => i18n::tr("Profile PIN"),
        "Play on" => i18n::tr("Play on"),
        "Now Playing shows" => i18n::tr("Now Playing shows"),
        "Name" => i18n::tr("Name"),
        "Send from" => i18n::tr("Send from"),
        "Logos from" => i18n::tr("Logos from"),
        "The list's own logos first" => i18n::tr("The list's own logos first"),
        "Global Caché address" => i18n::tr("Global Caché address"),
        "Developer access (ADB)" => i18n::tr("Developer access (ADB)"),
        "Lights" => i18n::tr("Lights"),
        "Activity" => i18n::tr("Activity"),
        "YouTube TV code" => i18n::tr("YouTube TV code"),
        other => other,
    }
}

fn row(label: impl Into<String>) -> Row {
    Row { label: label.into(), ..Default::default() }
}

pub(crate) fn spec_of(host: &Host, driver: &str) -> Option<&'static Spec> {
    host.registry().spec(&host.modules().drivers.get(driver)?.kind)
}

/// Sets one of a driver's fields as its spec types it; a key its spec doesn't have is left alone.
pub(crate) fn set_field(m: &mut Modules, host: &Host, driver: &str, key: &str, value: &str) {
    let spec = m.drivers.get(driver).and_then(|d| host.registry().spec(&d.kind));
    if let Some(field) = spec.and_then(|s| s.field(key)) {
        m.set_field(driver, field, value);
    }
}

fn icon_of(host: &Host, driver: &str) -> &'static str {
    spec_of(host, driver).map_or("", |s| s.icon)
}

pub(crate) fn name_of(host: &Host, driver: &str) -> String {
    host.name_of(driver)
}

/// The integrations that can be added: those not set up yet, and those there can be several of.
pub(crate) fn addable(host: &Host) -> impl Iterator<Item = &'static Spec> + '_ {
    host.registry().specs().filter(move |s| s.many || !host.modules().drivers.values().any(|d| d.kind == s.id))
}

/// Adds one of type `spec` to `m`, with its defaults: the one there is, or another of a type there can be several of.
pub(crate) fn add_one(m: &mut Modules, host: &Host, spec: &Spec) -> String {
    let defaults = host.registry().defaults(spec.id);
    if spec.many { m.add_another(spec.id, defaults) } else { m.add_driver(spec.id, defaults) }
}

/// The drivers that can fill an input's slot.
pub(crate) fn slot_drivers(host: &Host, slot: Slot) -> Vec<String> {
    host.modules()
        .drivers
        .keys()
        .filter(|id| spec_of(host, id).is_some_and(|s| if slot == Slot::Remote { s.provides.remote } else { s.provides.ui }))
        .cloned()
        .collect()
}

/// Something an input's slot can be set to.
pub(crate) struct SlotChoice {
    /// What the setup keeps for it.
    pub(crate) set: Option<String>,
    /// The driver that fills the slot then.
    pub(crate) driver: Option<String>,
    pub(crate) name: String,
    pub(crate) detail: String,
}

/// What an input's slot can be. First what it is when nothing is set: an input that brings its own buttons keeps them,
/// and for any other a driver is found.
pub(crate) fn slot_choices(host: &Host, input: Option<&Input>, slot: Slot) -> Vec<SlotChoice> {
    let plain = |set: Option<&str>, name: &str| SlotChoice { set: set.map(str::to_string), driver: None, name: name.into(), detail: String::new() };
    let brings_keys = slot == Slot::Remote && input.is_some_and(|i| host.own_keys(i).is_some());
    let own = input.and_then(|i| if slot == Slot::Remote { host.own_remote(i) } else { host.own_screen(i) });
    let name = own.as_deref().map(|d| name_of(host, d)).unwrap_or_default();
    let first = if brings_keys { SlotChoice { detail: i18n::tr("Its own buttons").into(), driver: own.clone(), ..plain(None, &name) } } else { SlotChoice { detail: name, driver: own.clone(), ..plain(None, automatic()) } };
    let others = slot_drivers(host, slot).into_iter().filter(|d| !brings_keys || own.as_ref() != Some(d));
    let others = others.map(|d| SlotChoice { set: Some(d.clone()), name: name_of(host, &d), detail: String::new(), driver: Some(d) });
    [first, plain(Some(NOTHING), i18n::tr("Nothing"))].into_iter().chain(others).collect()
}

/// What an input's slot is set to, by name.
fn slot_name(host: &Host, set: Option<&str>) -> String {
    match set {
        None => automatic().into(),
        Some(NOTHING) => i18n::tr("Nothing").into(),
        Some(driver) => name_of(host, driver),
    }
}

/// What a global role is bound to: voice to a pipeline, the rest to a media player.
pub(crate) fn role_kind(role: Role) -> TargetKind {
    if role == Role::Voice { TargetKind::Pipeline } else { TargetKind::MediaPlayer }
}

/// The driver that lists media players for global control to pick from. Home Assistant is the only one; one instance
/// per type.
pub(crate) fn global_driver(host: &Host) -> Option<String> {
    host.modules().drivers.keys().find(|id| spec_of(host, id).is_some_and(|s| s.provides.global)).cloned()
}

/// What a key can be set to run when held: each kind of thing each driver lists.
pub(crate) fn actions(host: &Host) -> Vec<(String, TargetKind)> {
    let kinds = |id: &String| spec_of(host, id).map_or(&[][..], |s| s.provides.actions);
    host.modules().drivers.keys().flat_map(|id| kinds(id).iter().map(|k| (id.clone(), *k))).collect()
}

/// The drivers that can take `role` by themselves, with nothing to pick.
pub(crate) fn providers(host: &Host, role: Role) -> Vec<String> {
    let takes = |p: &Provides| match role {
        Role::Volume => p.volume,
        Role::Source => p.source,
        Role::Power => p.power,
        Role::Voice => false,
    };
    host.modules().drivers.keys().filter(|id| spec_of(host, id).is_some_and(|s| takes(&s.provides))).cloned().collect()
}

/// What a button on a page of the user's own is called.
fn tile_name(tile: &OwnTile) -> String {
    match tile.does {
        _ if !tile.name.is_empty() => tile.name.clone(),
        Does::Volume => i18n::tr("Volume").into(),
        Does::Gap => i18n::tr("Room").into(),
        _ => i18n::tr("Button").into(),
    }
}

/// What a picker says when nothing set up can fill it.
fn nothing_for(role: Option<Role>) -> Row {
    match role {
        Some(Role::Voice) => row(i18n::tr("Add Home Assistant first")),
        _ => Row { detail: i18n::tr("Home Assistant, a receiver, a player, infrared or your activities").into(), ..row(i18n::tr("Add a device for it first")) },
    }
}

/// It works as it is added: there is nothing to type in, to pair or to teach.
fn nothing_to_set(spec: Option<&Spec>) -> bool {
    spec.is_some_and(|s| s.visible_fields().next().is_none() && s.pairing.is_none() && s.taught.is_none())
}

/// The keys the driver `id` is taught, if it is taught any.
fn taught_of(host: &Host, id: &str) -> Option<&'static Taught> {
    spec_of(host, id)?.taught.as_ref()
}

/// Whether apps can be pinned for the driver `id`: it is a box, and tells which it has.
pub(crate) fn pins_apps(host: &Host, id: &str) -> bool {
    host.has_apps(id) && spec_of(host, id).is_some_and(|s| s.provides.links)
}

/// An app's logo, for its row.
fn app_mark(name: &str) -> &'static str {
    marks::app(name).map_or(marks::ANY_APP, |a| a.path)
}

/// Why the apps of the box `id` are not its own but the usual ones: the switch that is off.
fn apps_note(host: &Host, id: &str) -> String {
    let entry = host.modules().drivers.get(id);
    let off = spec_of(host, id).and_then(|s| s.field(TELLS_APPS)).filter(|f| entry.is_some_and(|e| !e.flag(f.key)));
    off.map_or_else(String::new, |f| i18n::trf("These are the usual ones. For those it has, turn on {} under Integrations, {}.", &[&field_label(f), &name_of(host, id)]))
}

/// What a binding points at, as a person would say it: the target's name as its driver last gave it, or the driver
/// itself.
fn bound_name(host: &Host, known: &KnownTargets, b: &Binding) -> String {
    if spec_of(host, &b.driver).is_some_and(|s| s.provides.global) { target_name(known, &b.driver, &b.target) } else { name_of(host, &b.driver) }
}

fn target_name(known: &KnownTargets, driver: &str, id: &str) -> String {
    known.name(driver, id).map_or_else(|| short(id), str::to_string)
}

fn input_of(host: &Host, id: &str) -> Option<Input> {
    host.inputs().into_iter().find(|i| i.id == id)
}

impl Integrations {
    /// Opens on the first screen.
    pub(crate) fn open(&mut self) {
        (self.stack, self.targets, self.saved, self.editing, self.phase) = (vec![(Screen::Root, 0)], None, None, None, Phase::default());
        self.lesson = Lesson::Idle;
        self.key = PhysicalKey::Play;
        self.from_home = false;
    }

    /// Opens from the page of the apps pinned for the box `driver`: the apps it has, or the pinned one at `at`.
    pub(crate) fn open_for_apps(&mut self, host: &Host, driver: &str, at: Option<usize>) -> Effect {
        self.open();
        self.stack.clear();
        self.from_home = true;
        match at.and_then(|at| host.modules().pins(driver).get(at)) {
            Some(pin) => {
                self.push(Screen::App { driver: driver.into(), target: pin.target.clone() });
                Effect::Stay
            }
            None => self.pick_apps(driver),
        }
    }

    /// Opens from the page `page` of the user's own: the button at `at`.
    pub(crate) fn open_for_tile(&mut self, page: String, at: usize) {
        self.open();
        self.stack = vec![(Screen::Tile { page, at }, 0)];
        self.from_home = true;
    }

    /// Opens from a channel that is held.
    pub(crate) fn open_for_channel(&mut self, driver: String, channel: Pin) {
        self.open();
        self.stack = vec![(Screen::Channel { driver, channel }, 0)];
        self.from_home = true;
    }

    fn pick_apps(&mut self, driver: &str) -> Effect {
        self.push(Screen::PickApps(driver.into()));
        Effect::Load { driver: driver.into(), kind: TargetKind::App }
    }

    /// Opens where an empty input list is fixed: the Add input screen when there is no Inputs device, the device's own
    /// screen while it has listed none, else the input list (every input is hidden).
    pub(crate) fn open_for_inputs(&mut self, host: &Host) {
        self.open();
        let m = host.modules();
        let inputs = vec![(Screen::Root, ROOT_INPUTS), (Screen::Inputs, 0)];
        self.stack = match &m.global.source {
            _ if !host.inputs().is_empty() => inputs,
            None => [inputs, vec![(Screen::AddInput, 0)]].concat(),
            Some(b) => {
                let at = m.drivers.keys().position(|id| *id == b.driver).unwrap_or(0);
                vec![(Screen::Root, ROOT_MANAGE), (Screen::Manage, at), (Screen::Driver(b.driver.clone()), 0)]
            }
        };
    }

    fn top(&self) -> &Screen {
        self.stack.last().map_or(&Screen::Root, |(s, _)| s)
    }

    fn push(&mut self, screen: Screen) {
        (self.targets, self.saved, self.asked) = (None, None, None);
        self.stack.push((screen, 0));
    }

    pub(crate) fn with_known(known: KnownTargets) -> Self {
        Self { known, ..Self::default() }
    }

    pub(crate) fn known(&self) -> &KnownTargets {
        &self.known
    }

    /// These go by other names from here on, by their drivers. `true` when what is kept changed and should be saved.
    pub(crate) fn renamed(&mut self, all: &[(String, Target)]) -> bool {
        all.iter().filter(|(driver, to)| self.known.rename(driver, to)).count() > 0
    }

    /// A picker is fetching `driver`'s targets: meanwhile it shows the list from last time.
    pub(crate) fn loading(&mut self, driver: &str, kind: TargetKind) {
        self.asked = Some((driver.to_string(), kind));
        if let Some(saved) = self.known.get(driver, kind) {
            (self.targets, self.saved) = (Some(saved.to_vec()), Some(driver.to_string()));
        }
    }

    /// What the driver answered. An empty answer keeps the list from last time on screen; a list is kept for next
    /// time. `true` when what is kept changed and should be saved.
    pub(crate) fn targets_loaded(&mut self, driver: &str, kind: TargetKind, targets: Vec<Target>) -> bool {
        // One that answers late, or was asked by the browser's page, is not to show in another's list.
        if self.asked.as_ref().is_some_and(|(on, wanted)| on != driver || *wanted != kind) {
            return !targets.is_empty() && self.known.put(driver, kind, targets);
        }
        if targets.is_empty() {
            self.targets.get_or_insert_with(Vec::new);
            return false;
        }
        (self.targets, self.saved) = (Some(targets.clone()), None);
        self.known.put(driver, kind, targets)
    }

    pub(crate) fn page(&self, host: &Host) -> Page {
        let m = host.modules();
        let focus = self.stack.last().map_or(0, |(_, f)| *f);
        let grid = self.grid(host);
        let (title, rows) = match self.top() {
            Screen::Root => {
                let rows = vec![
                    Row { chevron: true, ..row(i18n::tr("Global control")) },
                    Row { value: shown(host), chevron: true, ..row(i18n::tr("Inputs")) },
                    Row { glyph: RowGlyph::More, chevron: true, ..row(manage_row()) },
                ];
                (i18n::tr("Integrations").to_string(), rows)
            }
            Screen::Manage => {
                let statuses = host.statuses();
                let mut rows: Vec<Row> = m
                    .drivers
                    .iter()
                    .map(|(id, entry)| {
                        let status = statuses.iter().find(|(s, ..)| s == id).map(|(_, _, s)| s);
                        let dot = match status.map(|s| s.health) {
                            Some(Health::Up) => Dot::Up,
                            Some(Health::Down) => Dot::Down,
                            _ => Dot::Unknown,
                        };
                        let word = status.map_or_else(|| i18n::tr("Unknown type").to_string(), status_word);
                        let address = spec_of(host, id).and_then(|s| s.address).and_then(|key| entry.text(key));
                        let detail = address.map_or_else(|| word.clone(), |a| format!("{word} · {a}"));
                        Row { icon: icon_of(host, id), detail, chevron: true, dot, ..row(name_of(host, id)) }
                    })
                    .collect();
                if self.addable(host).next().is_some() {
                    rows.push(Row { glyph: RowGlyph::Add, chevron: true, ..row(add_row()) });
                }
                rows.push(Row { glyph: RowGlyph::Computer, chevron: true, detail: i18n::tr("From a browser on the same Wi-Fi").into(), ..row(web_row()) });
                (manage_row().to_string(), rows)
            }
            Screen::Global => {
                let target = |b: &Option<Binding>| b.as_ref().map_or(i18n::tr("None").to_string(), |b| bound_name(host, &self.known, b));
                let rows = vec![
                    Row { value: target(&m.global.volume), chevron: true, detail: i18n::tr("Volume and mute").into(), ..row(i18n::tr("Volume")) },
                    Row { value: target(&m.global.source), chevron: true, detail: i18n::tr("The input list").into(), ..row(i18n::tr("Inputs")) },
                    Row { value: target(&m.power_binding().cloned()), chevron: true, detail: i18n::tr("On and off").into(), ..row(i18n::tr("Power")) },
                    Row { value: target(&m.global.voice), chevron: true, detail: i18n::tr("Where the voice key sends speech").into(), ..row(i18n::tr("Voice")) },
                    Row { head: i18n::tr("Custom"), value: key_count(m.global.holds.len()), detail: key_actions_detail(host), chevron: true, ..row(key_actions()) },
                ];
                (i18n::tr("Global control").to_string(), rows)
            }
            Screen::PickRole(role) => {
                let bound = match role {
                    Role::Volume => &m.global.volume,
                    Role::Source => &m.global.source,
                    Role::Power => &m.power_binding().cloned(),
                    Role::Voice => &m.global.voice,
                };
                let title = match role {
                    Role::Volume => i18n::tr("Volume"),
                    Role::Source => i18n::tr("Inputs"),
                    Role::Power => i18n::tr("Power"),
                    Role::Voice => i18n::tr("Voice"),
                };
                let providers = providers(host, *role);
                let on_provider = bound.as_ref().is_some_and(|b| providers.contains(&b.driver));
                let global = global_driver(host);
                let mut rows = match &global {
                    Some(d) => self.target_rows(d, bound.as_ref().filter(|_| !on_provider).map(|b| b.target.as_str()), Some(!on_provider && bound.is_none())),
                    None if providers.is_empty() => vec![nothing_for(Some(*role))],
                    None => vec![Row { checked: bound.is_none(), ..row(i18n::tr("None")) }],
                };
                rows.extend(providers.iter().map(|id| Row { icon: icon_of(host, id), checked: bound.as_ref().is_some_and(|b| b.driver == *id), ..row(name_of(host, id)) }));
                (self.offline_title(host, title, global.as_deref()), rows)
            }
            Screen::Keys => (key_actions().to_string(), vec![self.key_row(host, self.key)]),
            Screen::KeyAction(button) => (keypad::name(keypad::key_of(*button)).to_string(), self.key_action_rows(host, *button)),
            Screen::PickAction { key, driver, kind } => {
                let current = m.global.holds.get(key).filter(|h| h.binding.driver == *driver).map(|h| h.binding.target.as_str());
                (self.offline_title(host, run_label(*kind), Some(driver)), self.target_rows(driver, current, None))
            }
            Screen::Keyed(id) => (name_of(host, id), taught_of(host, id).map_or_else(Vec::new, |t| teaching::list_rows(t, &m.drivers[id]))),
            Screen::LearnKey { driver, key } => match taught_of(host, driver) {
                Some(t) => (teaching::name(t, key), teaching::key_rows(t, &m.drivers[driver], key, &self.lesson)),
                None => (name_of(host, driver), Vec::new()),
            },
            Screen::Driver(id) => {
                let entry = &m.drivers[id];
                let spec = spec_of(host, id);
                let mut rows: Vec<Row> = spec
                    .into_iter()
                    .flat_map(|s| s.visible_fields())
                    .map(|f| {
                        if f.kind == FieldKind::Toggle {
                            return Row { value: if entry.flag(f.key) { i18n::tr("On") } else { i18n::tr("Off") }.into(), ..row(field_label(f)) };
                        }
                        let value = match (f.kind, entry.text(f.key)) {
                            (FieldKind::AllBut(_), _) => match entry.ids(f.key).len() {
                                0 => i18n::tr("All").to_string(),
                                n => i18n::trf("All but {}", &[&n]),
                            },
                            (FieldKind::Secret, Some(_)) => i18n::tr("Set").to_string(),
                            (FieldKind::Secret, None) | (_, None) if f.required => i18n::tr("Not set").to_string(),
                            (_, None) => unset(f.kind).to_string(),
                            (FieldKind::Target(_), Some(v)) => self.known.name(id, &v).map_or(v.clone(), str::to_string),
                            (_, Some(v)) => v,
                        };
                        Row { value, chevron: true, ..row(field_label(f)) }
                    })
                    .collect();
                if let Some(pairing) = spec.and_then(|s| s.pairing) {
                    let needed = host.statuses().iter().any(|(d, _, s)| d == id && s.health == Health::NotPaired);
                    let how = match pairing {
                        Pairing::Typed { .. } => i18n::tr("Type the code the device shows"),
                        Pairing::Shown => i18n::tr("Shows a code to approve"),
                    };
                    rows.push(Row { value: if needed { i18n::tr("Needed").into() } else { String::new() }, chevron: true, detail: how.into(), ..row(i18n::tr("Pair")) });
                }
                if spec.is_some_and(|s| s.taught.is_some()) {
                    rows.push(Row { value: teaching::count(entry), chevron: true, detail: i18n::tr("Learned from another remote").into(), ..row(learned_keys()) });
                }
                if pins_apps(host, id) {
                    rows.push(Row { value: key_count(m.pins(id).len()), chevron: true, detail: i18n::tr("A swipe away from its input").into(), ..row(apps_row()) });
                }
                if nothing_to_set(spec) {
                    rows.push(Row { chevron: true, detail: i18n::tr("Pick it there for the inputs and power").into(), ..row(i18n::tr("Global control")) });
                }
                rows.push(row(i18n::trf("Remove {}", &[&name_of(host, id)])));
                (name_of(host, id), rows)
            }
            Screen::Apps(id) => {
                let pinned = m.pins(id).iter().map(|p| Row { icon: app_mark(&p.name), large: true, chevron: true, ..row(p.name.clone()) });
                let add = Row { glyph: RowGlyph::Add, large: true, chevron: true, ..row(add_app()) };
                (apps_row().to_string(), pinned.chain([add]).collect())
            }
            Screen::App { driver, target } => {
                let pins = m.pins(driver);
                let at = pins.iter().position(|p| p.target == *target);
                let place = at.map_or_else(String::new, |at| i18n::trf("{} of {}", &[&(at + 1), &pins.len()]));
                let rows = vec![Row { value: place, ..row(i18n::tr("Move up")) }, row(i18n::tr("Move down")), Row { danger: true, ..row(i18n::tr("Remove")) }];
                (at.map_or_else(|| short(target), |at| pins[at].name.clone()), rows)
            }
            Screen::Channel { driver, channel } => {
                let kept = m.pins(driver);
                let rows = match kept.iter().position(|p| p.target == channel.target) {
                    None => vec![Row { glyph: RowGlyph::Add, ..row(i18n::tr("Add to favourites")) }],
                    Some(at) => vec![Row { value: i18n::trf("{} of {}", &[&(at + 1), &kept.len()]), ..row(i18n::tr("Move up")) }, row(i18n::tr("Move down")), Row { danger: true, ..row(i18n::tr("Remove from favourites")) }],
                };
                (channel.name.clone(), rows)
            }
            Screen::Tile { page, at } => {
                let tiles = m.page(page).map(|p| &p.tiles[..]).unwrap_or_default();
                let tile = tiles.get(*at);
                let size = match tile.map(|t| t.size).unwrap_or_default() {
                    TileSize::Small => i18n::tr("Small"),
                    TileSize::Half => i18n::tr("Half"),
                    TileSize::Wide => i18n::tr("Wide"),
                };
                let rows = vec![
                    Row { value: i18n::trf("{} of {}", &[&(at + 1), &tiles.len()]), ..row(i18n::tr("Move up")) },
                    row(i18n::tr("Move down")),
                    Row { value: size.into(), ..row(i18n::tr("Size")) },
                    Row { danger: true, ..row(i18n::tr("Remove")) },
                ];
                (tile.map(tile_name).unwrap_or_default(), rows)
            }
            Screen::PickApps(id) => {
                let is_pinned = |t: &Target| m.pins(id).iter().any(|p| p.target == t.id);
                let rows = match &self.targets {
                    None => vec![row(i18n::tr("Loading…"))],
                    Some(none) if none.is_empty() => vec![row(i18n::tr("Nothing found"))],
                    Some(all) => all.iter().map(|t| Row { icon: app_mark(&t.name), large: true, checked: is_pinned(t), ..row(t.name.clone()) }).collect(),
                };
                (self.offline_title(host, add_app(), Some(id)), rows)
            }
            Screen::Pairing(id) => {
                let name = name_of(host, id);
                let rows = match &self.phase {
                    Phase::Starting => vec![row(i18n::trf("Contacting {}…", &[&name]))],
                    Phase::Waiting => vec![Row { detail: i18n::tr("Shown on the device").into(), chevron: true, ..row(i18n::tr("Enter the code")) }],
                    Phase::Checking => vec![row(i18n::tr("Checking the code…"))],
                    Phase::Showing(_) => vec![],
                    Phase::Failed(why) => vec![Row { detail: why.clone(), ..row(i18n::tr("Try again")) }],
                };
                (i18n::trf("Pair {}", &[&name]), rows)
            }
            Screen::PickField { driver, key } => {
                let label = spec_of(host, driver).and_then(|s| s.fields.iter().find(|f| f.key == *key)).map_or(*key, field_label);
                let current = m.drivers.get(driver).and_then(|d| d.text(key));
                let mut rows = self.target_rows(driver, current.as_deref(), Some(current.is_none()));
                if let (Some(first), Some(f)) = (rows.first_mut(), spec_of(host, driver).and_then(|s| s.field(key))) {
                    first.label = unset(f.kind).into();
                    if f.kind == FieldKind::Target(TargetKind::Activity) {
                        // Theirs are long numbers, which tell nobody anything.
                        rows.iter_mut().for_each(|r| r.detail.clear());
                    }
                }
                (self.offline_title(host, label, Some(driver)), rows)
            }
            Screen::PickMany { driver, key } => {
                let label = spec_of(host, driver).and_then(|s| s.field(key)).map_or(*key, field_label);
                let left_out = m.drivers.get(driver).map(|d| d.ids(key)).unwrap_or_default();
                let rows = match &self.targets {
                    None => vec![row(i18n::tr("Loading…"))],
                    Some(none) if none.is_empty() => vec![row(i18n::tr("Nothing found"))],
                    Some(all) => all.iter().map(|t| Row { checked: !left_out.contains(&t.id), ..row(t.name.clone()) }).collect(),
                };
                (self.offline_title(host, label, Some(driver)), rows)
            }
            Screen::Remove(id) => (i18n::trf("Remove {}?", &[&name_of(host, id)]), vec![row(i18n::trf("Remove {}", &[&name_of(host, id)])), row(i18n::tr("Cancel"))]),
            Screen::Add => {
                let rows = self
                    .addable(host)
                    .map(|s| {
                        let p = &s.provides;
                        let all = p.global || (p.volume && p.source && p.power);
                        let jobs = [(all, i18n::tr("volume, inputs and power")), (p.remote, i18n::tr("buttons")), (p.ui, i18n::tr("screen")), (p.power && !all, i18n::tr("power"))];
                        let jobs: Vec<&str> = jobs.into_iter().filter(|(y, _)| *y).map(|(_, j)| j).collect();
                        Row { icon: s.icon, detail: capitalise(&jobs.join(", ")), chevron: true, ..row(s.title()) }
                    })
                    .collect();
                (add_row().to_string(), rows)
            }
            Screen::Inputs => {
                let rows = host
                    .inputs()
                    .into_iter()
                    .map(|i| Row {
                        icon: host.icon(&i).unwrap_or(""),
                        detail: if i.hidden { i18n::tr("Hidden").into() } else { String::new() },
                        // One found by its name says it already.
                        value: i.screen.as_deref().filter(|d| *d != NOTHING).map(|d| name_of(host, d)).unwrap_or_default(),
                        chevron: true,
                        dot: if i.changed { Dot::Changed } else { Dot::None },
                        ..row(i.name)
                    })
                    .collect::<Vec<_>>();
                let rows = if waiting(host) { [vec![row(waiting_row())], rows].concat() } else { rows };
                let add = Row { glyph: RowGlyph::Add, chevron: true, ..row(add_input()) };
                (inputs_place().to_string(), [rows, vec![add]].concat())
            }
            Screen::Input(id) => match input_of(host, id) {
                Some(i) => {
                    // While a slot is left to r3cui, which driver it found.
                    let found = |driver: &Option<String>, set: &Option<String>, what: &'static str| driver.as_deref().filter(|_| set.is_none()).map_or_else(|| what.to_string(), |d| name_of(host, d));
                    let own = host.own_keys(&i).filter(|_| i.keys.is_none());
                    let mark = i.icon.as_deref().and_then(|icon| host.modules().mark(icon));
                    let renamed = !i.custom && i.name != i.id;
                    let mut rows = vec![
                        Row { value: i.name.clone(), chevron: true, dot: if renamed { Dot::Changed } else { Dot::None }, ..row(i18n::tr("Name")) },
                        Row { icon: mark.map_or_else(|| own_mark(host, &i), |m| m.path), value: mark.map_or(automatic(), |m| m.label()).into(), chevron: true, ..row(icon_row()) },
                        Row { value: i.colour.as_deref().and_then(swatch::by_id).map_or(automatic(), |s| s.name()).into(), chevron: true, ..row(colour_row()) },
                        Row { checked: !i.hidden, ..row(i18n::tr("Show in the list")) },
                        row(i18n::tr("Move up")),
                        row(i18n::tr("Move down")),
                        match own {
                            Some(own) => Row { value: name_of(host, own), chevron: true, detail: i18n::tr("Where the buttons go").into(), ..row(i18n::tr("Remote")) },
                            None => Row { value: slot_name(host, i.keys.as_deref()), chevron: true, detail: found(&i.remote, &i.keys, i18n::tr("Where the buttons go")), ..row(i18n::tr("Remote")) },
                        },
                        Row { value: slot_name(host, i.screen.as_deref()), chevron: true, detail: found(&i.ui, &i.screen, i18n::tr("What the screen shows")), ..row(i18n::tr("Screen")) },
                    ];
                    if i.custom {
                        rows.push(row(delete_input()));
                    } else if i.changed {
                        rows.push(Row { detail: i18n::tr("Its own name, shown, in its own place").into(), ..row(i18n::tr("Reset")) });
                    }
                    (i.name, rows)
                }
                None => (id.clone(), vec![row(i18n::tr("The source no longer lists it"))]),
            },
            Screen::AddInput => {
                let name = &self.draft.name;
                let rows = vec![
                    Row { value: if name.is_empty() { i18n::tr("Not set").into() } else { name.clone() }, chevron: true, ..row(i18n::tr("Name")) },
                    Row { value: slot_name(host, self.draft.remote.as_deref()), chevron: true, detail: i18n::tr("Where the buttons go").into(), ..row(i18n::tr("Remote")) },
                    Row { value: slot_name(host, self.draft.ui.as_deref()), chevron: true, detail: i18n::tr("What the screen shows").into(), ..row(i18n::tr("Screen")) },
                    Row { glyph: RowGlyph::Add, detail: if name.is_empty() { i18n::tr("Give it a name first").into() } else { String::new() }, ..row(add_input()) },
                ];
                (add_input().to_string(), rows)
            }
            Screen::DeleteInput(id) => {
                let name = input_of(host, id).map_or_else(|| id.clone(), |i| i.name);
                (i18n::trf("Delete {}?", &[&name]), vec![row(delete_input()), row(i18n::tr("Cancel"))])
            }
            Screen::PickIcon(_) => (icon_row().to_string(), Vec::new()),
            Screen::PickColour(_) => (colour_row().to_string(), Vec::new()),
            Screen::PickSlot { input, slot } => {
                let current = match input {
                    Slotted::Input(id) => input_of(host, id).and_then(|i| if *slot == Slot::Remote { i.keys } else { i.screen }),
                    Slotted::New => if *slot == Slot::Remote { self.draft.remote.clone() } else { self.draft.ui.clone() },
                };
                let is_on = |c: &SlotChoice| c.set == current;
                let rows = self.slot_choices(host, input, *slot).into_iter();
                let rows = rows.map(|c| Row { icon: c.driver.as_deref().map_or("", |d| icon_of(host, d)), checked: is_on(&c), detail: c.detail, ..row(c.name) }).collect();
                (if *slot == Slot::Remote { i18n::tr("Remote") } else { i18n::tr("Screen") }.to_string(), rows)
            }
        };
        let focus = focus.min(rows.len().max(grid.len()).saturating_sub(1));
        let note = match self.top() {
            Screen::KeyAction(b) if keypad::repeats(*b) && !m.global.holds.contains_key(b) => {
                i18n::trf("Holding {} keeps changing channel. An action takes that hold; a tap still does what it always did.", &[&keypad::name(keypad::key_of(*b)).to_lowercase()])
            }
            Screen::PickApps(id) => apps_note(host, id),
            _ => String::new(),
        };
        let code = match (&self.phase, self.top()) {
            (Phase::Showing(code), Screen::Pairing(_)) => Some(code.clone()),
            _ => None,
        };
        let waiting = match self.top() {
            Screen::LearnKey { driver, .. } if self.lesson == Lesson::Listening => Some(teaching::waiting(icon_of(host, driver))),
            _ => None,
        };
        Page { title, rows, note, reset: matches!(self.top(), Screen::Global), keypad: self.keypad(host), grid, code, waiting, focus, depth: self.stack.len() }
    }

    /// The keypad, while it or an action screen over it is open.
    fn keypad(&self, host: &Host) -> Option<Keypad> {
        let sheet = match self.top() {
            Screen::Keys => false,
            Screen::KeyAction(_) | Screen::PickAction { .. } | Screen::PickIcon(Marked::Hold(_)) => true,
            _ => return None,
        };
        let name = keypad::name(self.key);
        Some(Keypad {
            focused: self.key,
            markers: self.markers(host),
            sheet,
            title: key_actions().into(),
            value: name.into(),
            row: self.key_row(host, self.key),
        })
    }

    /// What every key with an action wears.
    fn markers(&self, host: &Host) -> Vec<Marker> {
        let holds = &host.modules().global.holds;
        keypad::KEYS
            .into_iter()
            .filter_map(|key| {
                let b = keypad::settable(key)?;
                let hold = holds.get(&b)?;
                Some(Marker { key, badge: if keypad::repeats(b) { KeyBadge::Replaces } else { KeyBadge::Action }, mark: marks::by_id(&hold.mark).map_or(marks::GENERIC.path, |m| m.path) })
            })
            .collect()
    }

    /// The row under the keypad: what holding `key` does, or why it does nothing.
    fn key_row(&self, host: &Host, key: PhysicalKey) -> Row {
        let Some(button) = keypad::settable(key) else {
            return Row { glyph: RowGlyph::Lock, detail: keypad::lock_reason(key).into(), ..row(i18n::tr("Locked")) };
        };
        match host.modules().global.holds.get(&button) {
            Some(h) => {
                let replaces = keypad::repeats(button);
                let detail = if replaces { i18n::tr("Replaces: holding keeps changing channel").to_string() } else { runs(host, &h.binding) };
                Row { icon: marks::by_id(&h.mark).map_or(marks::GENERIC.path, |m| m.path), detail, warn: replaces, chevron: true, ..row(h.name.clone()) }
            }
            None => Row { detail: i18n::tr("OK to set one").into(), chevron: true, ..row(i18n::tr("No action")) },
        }
    }

    fn key_action_rows(&self, host: &Host, button: Button) -> Vec<Row> {
        let m = host.modules();
        match m.global.holds.get(&button) {
            Some(h) => {
                let target = self.known.name(&h.binding.driver, &h.binding.target).map_or_else(|| h.name.clone(), str::to_string);
                let mark = marks::by_id(&h.mark);
                let kind = kind_of(&h.binding.target);
                let detail = if matches!(kind, TargetKind::App | TargetKind::Command) { name_of(host, &h.binding.driver) } else { h.binding.target.clone() };
                vec![
                    Row { value: target, detail, chevron: true, ..row(verb(kind)) },
                    Row { value: h.name.clone(), chevron: true, ..row(name_caption()) },
                    Row { icon: mark.map_or(marks::GENERIC.path, |m| m.path), value: mark.map_or("", |m| m.label()).into(), chevron: true, ..row(icon_row()) },
                    Row { danger: true, ..row(i18n::tr("Remove")) },
                ]
            }
            None => {
                let all = actions(host);
                if all.is_empty() {
                    return vec![nothing_for(None)];
                }
                // Whose it is matters once there is more than one to choose from.
                let several = all.iter().any(|(d, _)| *d != all[0].0);
                let detail = |d: &str| if several { name_of(host, d) } else { String::new() };
                all.iter().enumerate().map(|(i, (d, kind))| Row { head: if i == 0 { i18n::tr("When held") } else { "" }, detail: detail(d), chevron: true, ..row(run_label(*kind)) }).collect()
            }
        }
    }

    /// The tiles of the open picker, when it is a grid: Automatic first, then every mark by section, or every colour.
    fn grid(&self, host: &Host) -> Vec<GridItem> {
        match self.top() {
            Screen::PickIcon(Marked::Hold(button)) => {
                let current = host.modules().global.holds.get(button).map(|h| h.mark.as_str());
                action_marks().map(|(section, m)| GridItem { section, name: m.label(), mark: m.path, checked: current == Some(m.id), ..Default::default() }).collect()
            }
            Screen::PickIcon(Marked::Input(id)) => {
                let Some(input) = input_of(host, id) else { return Vec::new() };
                let auto = GridItem { name: automatic(), mark: own_mark(host, &input), checked: input.icon.is_none(), ..Default::default() };
                let marks = host.modules().marks().map(|(section, m)| GridItem { section, name: m.label(), mark: m.path, checked: input.icon.as_deref() == Some(m.id), ..Default::default() });
                let mut tiles: Vec<GridItem> = std::iter::once(auto).chain(marks).collect();
                tiles.insert(upload_tile(host.modules()), GridItem { section: marks::own_section(), name: i18n::tr("Upload a logo"), mark: PLUS, ..Default::default() });
                tiles
            }
            Screen::PickColour(id) => {
                let current = input_of(host, id).and_then(|i| i.colour);
                let auto = GridItem { name: automatic(), mark: marks::GENERIC.path, checked: current.is_none(), ..Default::default() };
                let colours = SWATCHES.iter().map(|s| GridItem { name: s.name(), colour: Some(s.rgb), checked: current.as_deref() == Some(s.id), ..Default::default() });
                std::iter::once(auto).chain(colours).collect()
            }
            _ => Vec::new(),
        }
    }

    /// Opens a grid picker on the tile that is ticked.
    fn push_grid(&mut self, screen: Screen, host: &Host) {
        self.push(screen);
        let ticked = self.grid(host).iter().position(|t| t.checked).unwrap_or(0);
        if let Some((_, focus)) = self.stack.last_mut() {
            *focus = ticked;
        }
    }

    /// "None" (ticked when `none_checked`), then what the picker offers, the current one ticked.
    /// A picker's title, marked when it shows the list from last time because its driver is not connected.
    fn offline_title(&self, host: &Host, title: &str, driver: Option<&str>) -> String {
        let up = |d: &str| host.statuses().iter().any(|(id, _, s)| id == d && s.health == Health::Up);
        match driver {
            Some(d) if self.saved.as_deref() == Some(d) && !up(d) => i18n::trf("{} · offline", &[&title]),
            _ => title.to_string(),
        }
    }

    /// With nothing to list, what is bound still shows, by the name its driver last gave it.
    fn target_rows(&self, driver: &str, current: Option<&str>, none_checked: Option<bool>) -> Vec<Row> {
        let mut rows: Vec<Row> = none_checked.map(|checked| Row { checked, ..row(i18n::tr("None")) }).into_iter().collect();
        // An id that is the name says nothing more under it.
        let named = |id: &str, name: String| Row { detail: if id == name { String::new() } else { id.to_string() }, ..row(name) };
        let bound = current.map(|id| Row { checked: true, ..named(id, target_name(&self.known, driver, id)) });
        match &self.targets {
            None => rows.push(bound.unwrap_or_else(|| row(i18n::tr("Loading…")))),
            Some(t) if t.is_empty() => rows.push(bound.unwrap_or_else(|| row(i18n::tr("Nothing found")))),
            Some(t) => rows.extend(t.iter().map(|t| Row { checked: current == Some(t.id.as_str()), ..named(&t.id, t.name.clone()) })),
        }
        rows
    }

    fn addable<'a>(&self, host: &'a Host) -> impl Iterator<Item = &'static Spec> + 'a {
        addable(host)
    }

    fn slot_choices(&self, host: &Host, input: &Slotted, slot: Slot) -> Vec<SlotChoice> {
        let input = match input {
            Slotted::Input(id) => input_of(host, id),
            Slotted::New => None,
        };
        slot_choices(host, input.as_ref(), slot)
    }

    /// The target a picker row stands for: `None` for the first row, the row's target after; nothing while loading.
    fn picked_target(&self, row: usize) -> Option<Option<String>> {
        match row {
            0 => Some(None),
            n => self.targets.as_ref()?.get(n - 1).map(|t| Some(t.id.clone())),
        }
    }

    pub(crate) fn pick(&mut self, at: usize, host: &Host) -> Effect {
        if let Some((_, focus)) = self.stack.last_mut() {
            *focus = at;
        }
        let mut m = host.modules().clone();
        match self.top().clone() {
            Screen::Root => {
                match at {
                    ROOT_GLOBAL => self.push(Screen::Global),
                    ROOT_INPUTS => self.push(Screen::Inputs),
                    _ => self.push(Screen::Manage),
                }
                Effect::Stay
            }
            Screen::Manage => {
                let drivers: Vec<String> = host.modules().drivers.keys().cloned().collect();
                match at {
                    n if n < drivers.len() => self.push(Screen::Driver(drivers[n].clone())),
                    n if n == drivers.len() && self.addable(host).next().is_some() => self.push(Screen::Add),
                    _ => return Effect::OpenConfigurator,
                }
                Effect::Stay
            }
            Screen::Global if at >= GLOBAL_ROLES.len() => {
                self.push(Screen::Keys);
                Effect::Stay
            }
            Screen::Global => {
                let role = GLOBAL_ROLES[at];
                self.push(Screen::PickRole(role));
                let kind = role_kind(role);
                match global_driver(host) {
                    Some(driver) => Effect::Load { driver, kind },
                    None => Effect::Stay,
                }
            }
            Screen::PickRole(role) => {
                let rows_before_providers = if global_driver(host).is_some() { self.targets.as_ref().map_or(1, |t| t.len().max(1)) } else { 0 };
                let provider = at.checked_sub(rows_before_providers + 1).and_then(|i| providers(host, role).get(i).cloned());
                let binding = match (at, provider) {
                    (0, _) => None,
                    (_, Some(driver)) => Some(Binding { target: driver.clone(), driver }),
                    _ => {
                        let (Some(driver), Some(Some(target))) = (global_driver(host), self.picked_target(at)) else { return Effect::Stay };
                        Some(Binding { driver, target })
                    }
                };
                m.bind(role, binding);
                self.pop();
                Effect::Apply(m)
            }
            Screen::Keys => {
                if let Some(button) = keypad::settable(self.key) {
                    self.push(Screen::KeyAction(button));
                }
                Effect::Stay
            }
            Screen::KeyAction(button) => match m.global.holds.get(&button).cloned() {
                Some(hold) => match at {
                    0 => {
                        let (driver, kind) = (hold.binding.driver, kind_of(&hold.binding.target));
                        self.push(Screen::PickAction { key: button, driver: driver.clone(), kind });
                        Effect::Load { driver, kind }
                    }
                    1 => {
                        self.editing = Some(Editing::Hold(button));
                        Effect::Text { title: keypad::name(keypad::key_of(button)).into(), caption: name_caption().into(), text: hold.name, kind: InputKind::Text }
                    }
                    2 => {
                        self.push_grid(Screen::PickIcon(Marked::Hold(button)), host);
                        Effect::Stay
                    }
                    _ => {
                        m.remove_hold(button);
                        self.pop();
                        Effect::Apply(m)
                    }
                },
                None => match actions(host).into_iter().nth(at) {
                    Some((driver, kind)) => {
                        self.push(Screen::PickAction { key: button, driver: driver.clone(), kind });
                        Effect::Load { driver, kind }
                    }
                    None => Effect::Stay,
                },
            },
            Screen::Keyed(id) => {
                let Some(taught) = taught_of(host, &id) else { return Effect::Stay };
                let ask = |ui: &mut Self, prefix, title: &str| {
                    ui.editing = Some(Editing::NewKey { driver: id.clone(), prefix });
                    Effect::Text { title: title.into(), caption: name_caption().into(), text: String::new(), kind: InputKind::Text }
                };
                match teaching::entries(taught, &m.drivers[&id]).into_iter().nth(at) {
                    Some(Entry::Key(key)) => {
                        self.push(Screen::LearnKey { driver: id.clone(), key: key.id });
                        if key.learned { self.settle(Lesson::Idle) } else { self.listen(id) }
                    }
                    Some(Entry::AddInput) => ask(self, TAUGHT_INPUT, add_input()),
                    Some(Entry::AddKey) => ask(self, TAUGHT_KEY, teaching::add_key()),
                    None => Effect::Stay,
                }
            }
            Screen::LearnKey { driver, key } => {
                let Some(taught) = taught_of(host, &driver) else { return Effect::Stay };
                match teaching::acts(taught, &m.drivers[&driver], &key, &self.lesson).get(at) {
                    Some(Act::Next(next)) => {
                        // The list behind goes along, so leaving returns to the key worked on last.
                        let entries = teaching::entries(taught, &m.drivers[&driver]);
                        let to = entries.iter().position(|e| matches!(e, Entry::Key(k) if k.id == *next)).unwrap_or(0);
                        self.pop();
                        if let Some((_, focus)) = self.stack.last_mut() {
                            *focus = to;
                        }
                        self.push(Screen::LearnKey { driver: driver.clone(), key: next.to_string() });
                        self.listen(driver)
                    }
                    Some(Act::Try) => Effect::Try { driver, key },
                    Some(Act::Learn) => self.listen(driver),
                    Some(Act::Forget) => {
                        m.set_code(&driver, &key, None);
                        self.pop();
                        Effect::Apply(m)
                    }
                    None => Effect::Stay,
                }
            }
            Screen::PickAction { key, driver, kind } => {
                let Some(target) = self.targets.as_ref().and_then(|t| t.get(at)).cloned() else { return Effect::Stay };
                let binding = Binding { driver, target: target.id };
                let action = match m.global.holds.get(&key) {
                    Some(hold) => HoldAction { binding, ..hold.clone() },
                    None => HoldAction::new(binding, &target.name, default_mark(kind).id),
                };
                m.set_hold(key, action);
                self.pop();
                Effect::Apply(m)
            }
            Screen::Driver(id) => {
                let spec = spec_of(host, &id);
                let fields: Vec<&Field> = spec.into_iter().flat_map(|s| s.visible_fields()).collect();
                if spec.is_some_and(|s| s.pairing.is_some()) && at == fields.len() {
                    return self.start_pairing(id, None);
                }
                let keyed = fields.len() + usize::from(spec.is_some_and(|s| s.pairing.is_some()));
                if spec.is_some_and(|s| s.taught.is_some()) && at == keyed {
                    self.push(Screen::Keyed(id));
                    return Effect::Stay;
                }
                if pins_apps(host, &id) && at == keyed + usize::from(spec.is_some_and(|s| s.taught.is_some())) {
                    self.push(Screen::Apps(id));
                    return Effect::Stay;
                }
                if nothing_to_set(spec) && at == 0 {
                    self.push(Screen::Global);
                    return Effect::Stay;
                }
                match fields.get(at).copied() {
                    Some(f) => match f.kind {
                        FieldKind::Toggle => {
                            let on = m.drivers.get(&id).is_some_and(|d| d.flag(f.key));
                            m.set_flag(&id, f, !on);
                            Effect::Apply(m)
                        }
                        FieldKind::Target(kind) => {
                            self.push(Screen::PickField { driver: id.clone(), key: f.key });
                            Effect::Load { driver: id, kind }
                        }
                        FieldKind::AllBut(kind) => {
                            self.push(Screen::PickMany { driver: id.clone(), key: f.key });
                            Effect::Load { driver: id, kind }
                        }
                        kind => {
                            let current = m.drivers.get(&id).and_then(|d| d.text(f.key)).filter(|_| kind != FieldKind::Secret).unwrap_or_default();
                            self.editing = Some(Editing::Field { driver: id.clone(), key: f.key });
                            Effect::Text { title: name_of(host, &id), caption: field_label(f).to_string(), text: current, kind: input_kind(kind) }
                        }
                    },
                    None => {
                        self.push(Screen::Remove(id));
                        Effect::Stay
                    }
                }
            }
            Screen::Apps(id) => match m.pins(&id).get(at).map(|p| p.target.clone()) {
                Some(target) => {
                    self.push(Screen::App { driver: id, target });
                    Effect::Stay
                }
                None => self.pick_apps(&id),
            },
            Screen::App { driver, target } => {
                if at < 2 {
                    m.move_pin(&driver, &target, if at == 0 { -1 } else { 1 });
                    return Effect::Apply(m);
                }
                m.unpin(&driver, &target);
                self.pop();
                if self.stack.is_empty() { Effect::Done(m) } else { Effect::Apply(m) }
            }
            Screen::Channel { driver, channel } => {
                let is_kept = m.pins(&driver).iter().any(|p| p.target == channel.target);
                if is_kept && at < 2 {
                    m.move_pin(&driver, &channel.target, if at == 0 { -1 } else { 1 });
                    return Effect::Apply(m);
                }
                m.toggle_pin(&driver, channel);
                self.pop();
                Effect::Done(m)
            }
            Screen::Tile { page, at: tile } => {
                match at {
                    0 | 1 => {
                        let Some(to) = m.move_tile(&page, tile, if at == 0 { -1 } else { 1 }) else { return Effect::Stay };
                        self.stack.last_mut().expect("it is open").0 = Screen::Tile { page, at: to };
                    }
                    2 => m.tile_mut(&page, tile).into_iter().for_each(OwnTile::resize),
                    _ => {
                        m.remove_tile(&page, tile);
                        self.pop();
                        return Effect::Done(m);
                    }
                }
                Effect::Apply(m)
            }
            Screen::PickApps(driver) => {
                let Some(app) = self.targets.as_ref().and_then(|t| t.get(at)).cloned() else { return Effect::Stay };
                m.toggle_pin(&driver, Pin { target: app.id, name: app.name });
                Effect::Apply(m)
            }
            Screen::PickField { driver, key } => {
                let Some(target) = self.picked_target(at) else { return Effect::Stay };
                set_field(&mut m, host, &driver, key, target.as_deref().unwrap_or(""));
                self.pop();
                Effect::Apply(m)
            }
            Screen::PickMany { driver, key } => {
                let Some(target) = self.targets.as_ref().and_then(|t| t.get(at)) else { return Effect::Stay };
                let mut left_out = m.drivers.get(&driver).map(|d| d.ids(key)).unwrap_or_default();
                match left_out.iter().position(|id| *id == target.id) {
                    Some(at) => drop(left_out.remove(at)),
                    None => left_out.push(target.id.clone()),
                }
                set_field(&mut m, host, &driver, key, &left_out.join(","));
                Effect::Apply(m)
            }
            Screen::Remove(id) => {
                if at == 0 {
                    m.remove_driver(&id);
                    self.pop();
                    self.pop();
                    return Effect::Apply(m);
                }
                self.pop();
                Effect::Stay
            }
            Screen::Add => {
                let Some(spec) = self.addable(host).nth(at) else { return Effect::Stay };
                let id = add_one(&mut m, host, spec);
                self.pop();
                self.push(Screen::Driver(id));
                Effect::Apply(m)
            }
            Screen::Inputs => {
                let all = host.inputs();
                let waiting = usize::from(waiting(host));
                match at.checked_sub(waiting).and_then(|i| all.get(i)) {
                    Some(i) => self.push(Screen::Input(i.id.clone())),
                    None if at == waiting + all.len() => {
                        self.draft = Draft::default();
                        self.push(Screen::AddInput);
                    }
                    None => {}
                }
                Effect::Stay
            }
            Screen::AddInput => match at {
                0 => self.ask_new_name(),
                1 | 2 => {
                    self.push(Screen::PickSlot { input: Slotted::New, slot: if at == 1 { Slot::Remote } else { Slot::Ui } });
                    Effect::Stay
                }
                _ if self.draft.name.trim().is_empty() => self.ask_new_name(),
                _ => {
                    let Draft { name, remote, ui } = std::mem::take(&mut self.draft);
                    m.add_input(&name, remote, ui);
                    self.pop();
                    // It joins the list last, so that is where the list behind keeps its focus.
                    if let Some((_, focus)) = self.stack.last_mut() {
                        *focus = host.inputs().len();
                    }
                    Effect::Apply(m)
                }
            },
            Screen::DeleteInput(id) => {
                if at == 0 {
                    m.remove_input(&id);
                    self.pop();
                    self.pop();
                    return Effect::Apply(m);
                }
                self.pop();
                Effect::Stay
            }
            Screen::Input(id) => {
                let Some(input) = input_of(host, &id) else { return Effect::Stay };
                let order: Vec<String> = host.inputs().into_iter().map(|i| i.id).collect();
                match at {
                    0 => {
                        self.editing = Some(Editing::Name(id.clone()));
                        let title = if input.custom { input.name.clone() } else { input.id.clone() };
                        return Effect::Text { title, caption: name_caption().into(), text: input.name, kind: InputKind::Text };
                    }
                    1 => {
                        self.push_grid(Screen::PickIcon(Marked::Input(id)), host);
                        return Effect::Stay;
                    }
                    2 => {
                        self.push_grid(Screen::PickColour(id), host);
                        return Effect::Stay;
                    }
                    3 => m.set_hidden(&id, !input.hidden),
                    4 | 5 => {
                        let by = if at == 4 { -1 } else { 1 };
                        m.move_input(&order, &id, by);
                        // The list behind keeps its focus on the input that moved.
                        if let Some(at) = order.iter().position(|i| *i == id) {
                            let to = (at as isize + by).clamp(0, order.len() as isize - 1) as usize;
                            if let Some((_, focus)) = self.stack.iter_mut().rev().nth(1) {
                                *focus = to;
                            }
                        }
                    }
                    6 => {
                        self.push(Screen::PickSlot { input: Slotted::Input(id), slot: Slot::Remote });
                        return Effect::Stay;
                    }
                    7 => {
                        self.push(Screen::PickSlot { input: Slotted::Input(id), slot: Slot::Ui });
                        return Effect::Stay;
                    }
                    _ if input.custom => {
                        self.push(Screen::DeleteInput(id));
                        return Effect::Stay;
                    }
                    _ => m.reset_input(&id),
                }
                Effect::Apply(m)
            }
            Screen::PickIcon(Marked::Input(id)) => {
                // The first tile is Automatic: no mark of its own.
                let upload = upload_tile(&m);
                if at == upload {
                    return Effect::OpenConfigurator;
                }
                let nth = if at > upload { at - 1 } else { at };
                let mark = nth.checked_sub(1).and_then(|i| m.marks().nth(i)).map(|(_, mark)| mark.id.to_string());
                m.set_icon(&id, mark);
                self.pop();
                Effect::Apply(m)
            }
            Screen::PickIcon(Marked::Hold(button)) => {
                if let (Some(hold), Some(mark)) = (m.global.holds.get(&button).cloned(), action_marks().nth(at).map(|(_, m)| m)) {
                    m.set_hold(button, HoldAction { mark: mark.id.into(), ..hold });
                }
                self.pop();
                Effect::Apply(m)
            }
            Screen::PickColour(id) => {
                m.set_colour(&id, at.checked_sub(1).and_then(|i| SWATCHES.get(i)).map(|s| s.id.to_string()));
                self.pop();
                Effect::Apply(m)
            }
            Screen::Pairing(id) => match self.phase.clone() {
                Phase::Waiting => self.ask_code(&id, host, code_caption()),
                Phase::Failed(_) => self.start_pairing(id, None),
                Phase::Starting | Phase::Checking | Phase::Showing(_) => Effect::Stay,
            },
            Screen::PickSlot { input, slot } => {
                let Some(driver) = self.slot_choices(host, &input, slot).into_iter().nth(at).map(|c| c.set) else { return Effect::Stay };
                self.pop();
                match input {
                    Slotted::Input(id) => {
                        m.set_slot(&id, slot, driver);
                        Effect::Apply(m)
                    }
                    Slotted::New => {
                        *if slot == Slot::Remote { &mut self.draft.remote } else { &mut self.draft.ui } = driver;
                        Effect::Stay
                    }
                }
            }
        }
    }

    /// The keyboard's Done. A pairable driver whose setup is complete, with nothing paired yet, goes on to pairing.
    pub(crate) fn text_entered(&mut self, text: &str, host: &Host) -> Effect {
        let mut m = host.modules().clone();
        match self.editing.take() {
            None => return Effect::Stay,
            Some(Editing::Code) => {
                self.phase = Phase::Checking;
                return Effect::Finish { code: text.trim().to_string() };
            }
            Some(Editing::Name(input)) => m.rename(&input, text),
            Some(Editing::Hold(button)) => match (text.trim(), m.global.holds.get(&button).cloned()) {
                ("", _) | (_, None) => return Effect::Stay,
                (name, Some(hold)) => {
                    m.set_hold(button, HoldAction { name: name.into(), own_name: true, ..hold });
                }
            },
            Some(Editing::NewName) => {
                self.draft.name = text.trim().to_string();
                return Effect::Stay;
            }
            Some(Editing::NewKey { driver, prefix }) => {
                let name = text.trim();
                if name.is_empty() {
                    return Effect::Stay;
                }
                let key = format!("{prefix}{name}");
                let known = m.drivers.get(&driver).is_some_and(|d| d.code(&key).is_some());
                self.push(Screen::LearnKey { driver: driver.clone(), key });
                return if known { self.settle(Lesson::Idle) } else { self.listen(driver) };
            }
            Some(Editing::Field { driver, key }) => {
                set_field(&mut m, host, &driver, key, text);
                if needs_pairing(&m, &driver, host) {
                    return self.start_pairing(driver, Some(m));
                }
            }
        }
        Effect::Apply(m)
    }

    fn ask_new_name(&mut self) -> Effect {
        self.editing = Some(Editing::NewName);
        Effect::Text { title: add_input().into(), caption: name_caption().into(), text: self.draft.name.clone(), kind: InputKind::Text }
    }

    fn settle(&mut self, lesson: Lesson) -> Effect {
        self.lesson = lesson;
        Effect::Stay
    }

    fn listen(&mut self, driver: String) -> Effect {
        self.lesson = Lesson::Listening;
        Effect::Learn { driver }
    }

    /// The lesson is over: the key's code is kept, or it says why there is none.
    pub(crate) fn key_learned(&mut self, heard: Result<String, String>, host: &Host) -> Effect {
        let Screen::LearnKey { driver, key } = self.top().clone() else { return Effect::Stay };
        match heard {
            Ok(code) => {
                let mut m = host.modules().clone();
                m.set_code(&driver, &key, Some(&code));
                self.lesson = Lesson::Heard;
                if let Some((_, focus)) = self.stack.last_mut() {
                    *focus = 0;
                }
                Effect::Apply(m)
            }
            Err(why) => self.settle(Lesson::Failed(why)),
        }
    }

    /// Sending a key to try it went well, or did not.
    pub(crate) fn key_tried(&mut self, sent: Result<(), String>) {
        if !matches!(self.top(), Screen::LearnKey { .. }) || self.lesson == Lesson::Listening {
            return;
        }
        match sent {
            Err(why) => self.lesson = Lesson::NotSent(why),
            Ok(()) if matches!(self.lesson, Lesson::NotSent(_)) => self.lesson = Lesson::Idle,
            Ok(()) => {}
        }
    }

    fn start_pairing(&mut self, driver: String, apply: Option<Modules>) -> Effect {
        if self.stack.last().is_none_or(|(s, _)| !matches!(s, Screen::Pairing(_))) {
            self.push(Screen::Pairing(driver.clone()));
        }
        self.phase = Phase::Starting;
        Effect::Pair { driver, apply }
    }

    /// The device answered and shows its code, or gave the one to show here, or it did neither.
    pub(crate) fn pair_started(&mut self, started: Result<Option<ShownCode>, PairError>, host: &Host) -> Effect {
        let Screen::Pairing(driver) = self.top().clone() else { return Effect::GiveUp };
        match started {
            Ok(Some(code)) => {
                self.phase = Phase::Showing(code);
                Effect::Finish { code: String::new() }
            }
            Ok(None) => self.ask_code(&driver, host, code_caption()),
            Err(e) => {
                self.phase = Phase::Failed(pair_failure(e));
                Effect::Stay
            }
        }
    }

    /// The pairing's verdict on the code: done, mistyped (the keyboard again), or failed.
    pub(crate) fn pair_checked(&mut self, result: Result<Paired, PairError>, host: &Host) -> Effect {
        let Screen::Pairing(driver) = self.top().clone() else { return Effect::Stay };
        match result {
            Ok(fields) => {
                let mut m = host.modules().clone();
                for (key, value) in fields {
                    set_field(&mut m, host, &driver, key, &value);
                }
                self.pop();
                Effect::Apply(m)
            }
            Err(PairError::WrongCode) => self.ask_code(&driver, host, code_wrong()),
            Err(e) => {
                self.phase = Phase::Failed(pair_failure(e));
                Effect::Stay
            }
        }
    }

    fn ask_code(&mut self, driver: &str, host: &Host, caption: &str) -> Effect {
        let Some(Pairing::Typed { code_len }) = spec_of(host, driver).and_then(|s| s.pairing) else { return Effect::Stay };
        self.phase = Phase::Waiting;
        self.editing = Some(Editing::Code);
        Effect::Code { title: code_title().into(), caption: caption.into(), len: code_len }
    }

    fn pop(&mut self) {
        (self.targets, self.saved, self.asked) = (None, None, None);
        self.stack.pop();
    }

    /// The header's button was held to its end: no role is bound and no key has an action.
    pub(crate) fn reset(&mut self, host: &Host) -> Effect {
        let mut m = host.modules().clone();
        m.reset_global();
        Effect::Apply(m)
    }

    /// The d-pad on the keypad: the ring goes to the nearest key that way.
    pub(crate) fn step(&mut self, dir: NavKey, places: &[Place]) {
        if let (Screen::Keys, Some(key)) = (self.top(), keypad::nearest(self.key, dir, places)) {
            self.key = key;
        }
    }

    /// A press of a key on the keypad takes the ring to it, if the remote has it.
    pub(crate) fn jump(&mut self, key: PhysicalKey, places: &[Place]) {
        if *self.top() == Screen::Keys && places.iter().any(|p| p.key == key) {
            self.key = key;
        }
    }

    /// A touch on a key: the ring goes to it, and a touch on the key it is on opens it.
    pub(crate) fn tap_key(&mut self, key: PhysicalKey, host: &Host) -> Effect {
        if *self.top() != Screen::Keys {
            return Effect::Stay;
        }
        if key == self.key {
            return self.pick(0, host);
        }
        self.key = key;
        Effect::Stay
    }

    /// One screen back; `Leave` from the first, or `Home` if they were opened there.
    pub(crate) fn back(&mut self) -> Effect {
        let waiting = matches!(self.top(), Screen::Pairing(_) | Screen::LearnKey { .. });
        self.pop();
        if self.stack.is_empty() {
            if self.from_home { Effect::Home } else { Effect::Leave }
        } else if waiting {
            (self.phase, self.lesson) = Default::default();
            Effect::GiveUp
        } else {
            Effect::Stay
        }
    }
}

/// A plus, as a mark.
const PLUS: &str = "M10.9 4.5h2.2v6.4h6.4v2.2h-6.4v6.4h-2.2v-6.4H4.5v-2.2h6.4z";

/// Where in an input's icon picker the tile stands that leads to the page logos are uploaded on: after Automatic and the
/// logos there are.
fn upload_tile(m: &Modules) -> usize {
    1 + m.logos.len()
}

/// The marks a key's action can wear, with their sections: all but Silo's artwork, which by its rules stands for Silo and
/// nothing else.
fn action_marks() -> impl Iterator<Item = (&'static str, &'static marks::Mark)> {
    marks::SECTIONS.iter().flat_map(|s| s.marks.iter().filter(|m| m.path != marks::SILO_ART).map(move |m| (s.label(), m)))
}

/// Whether `driver` can be paired, has all it needs to be, and has nothing paired yet.
fn needs_pairing(m: &Modules, driver: &str, host: &Host) -> bool {
    let (Some(entry), Some(spec)) = (m.drivers.get(driver), spec_of(host, driver)) else { return false };
    let has = |f: &Field| entry.text(f.key).is_some();
    spec.pairing.is_some() && spec.fields.iter().filter(|f| f.required).all(has) && spec.fields.iter().filter(|f| f.kind == FieldKind::Credential).all(|f| !has(f))
}

fn pair_failure(e: PairError) -> String {
    match e {
        PairError::WrongCode => i18n::tr("Wrong code").into(),
        PairError::Failed(why) => why,
    }
}

/// The Inputs row of the first screen: how many are shown.
fn shown(host: &Host) -> String {
    match host.inputs().iter().filter(|i| !i.hidden).count() {
        0 => no_inputs_shown().to_string(),
        n => i18n::trf("{} shown", &[&n]),
    }
}

/// An Inputs device is set up and has listed none yet.
fn waiting(host: &Host) -> bool {
    host.modules().global.source.is_some() && host.inputs().is_empty()
}

/// An entity id without its domain: `media_player.receiver` → `receiver`.
pub(crate) fn short(target: &str) -> String {
    target.split_once('.').map_or(target, |(_, name)| name).to_string()
}

fn capitalise(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3cui_sdk::api::Sources;
    use r3cui_sdk::api::PairError;
    use host::testing::{Fakes, FAKE_DEVICE, FAKE_OWN_KEYS, FAKE_PAIRABLE, FAKE_PAIRABLE_CREDENTIAL, FAKE_PLAYER};

    fn setup() -> (Host, Fakes, Integrations) {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver("fake-global", Default::default());
        m.bind(Role::Source, Some(Binding { driver: "fake-global".into(), target: "receiver".into() }));
        let host = Host::new(fakes.registry(), m);
        fakes.get("fake-global").set_sources(Sources { current: "TV".into(), list: vec!["TV".into(), "KODI".into()] });
        let mut ui = Integrations::default();
        ui.open();
        (host, fakes, ui)
    }

    fn labels(p: &Page) -> Vec<&str> {
        p.rows.iter().map(|r| r.label.as_str()).collect()
    }

    /// Picks the row labelled `label`, applying what it changes.
    fn tap(ui: &mut Integrations, host: &mut Host, label: &str) -> Effect {
        let at = ui.page(host).rows.iter().position(|r| r.label == label).unwrap_or_else(|| panic!("no {label:?} in {:?}", labels(&ui.page(host))));
        let effect = ui.pick(at, host);
        if let Effect::Apply(m) = &effect {
            host.apply(m.clone());
        }
        effect
    }

    /// Picks a grid picker's tile, applying what it changes.
    fn pick_tile(ui: &mut Integrations, host: &mut Host, at: usize) {
        let Effect::Apply(m) = ui.pick(at, host) else { panic!("picking tile {at} changed nothing") };
        host.apply(m);
    }

    /// The keyboard's Done, applying what it changes.
    fn type_text(ui: &mut Integrations, host: &mut Host, text: &str) -> Effect {
        let effect = ui.text_entered(text, host);
        if let Effect::Apply(m) = &effect {
            host.apply(m.clone());
        }
        effect
    }

    #[tokio::test]
    async fn one_with_nothing_to_set_leads_to_where_it_is_used_and_brings_its_buttons() {
        let (mut host, fakes, mut ui) = setup();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, add_row());
        tap(&mut ui, &mut host, FAKE_OWN_KEYS.name);
        assert_eq!(labels(&ui.page(&host)), ["Global control", "Remove Own keys"], "nothing to type in");
        assert_eq!(tap(&mut ui, &mut host, "Global control"), Effect::Stay);
        tap(&mut ui, &mut host, "Inputs");
        tap(&mut ui, &mut host, FAKE_OWN_KEYS.name);
        assert_eq!(host.modules().global.source.as_ref().unwrap().driver, FAKE_OWN_KEYS.id);
        fakes.get(FAKE_OWN_KEYS.id).set_sources(Sources { current: "Film".into(), list: vec!["Film".into()] });

        let mut m = host.modules().clone();
        m.add_driver(FAKE_PLAYER.id, Default::default());
        let made = m.add_input("Shield", None, None).unwrap();
        host.apply(m);
        ui.open();
        tap(&mut ui, &mut host, "Inputs");
        tap(&mut ui, &mut host, "Film");
        assert_eq!(ui.page(&host).rows[6].value, FAKE_OWN_KEYS.name, "its buttons are there without being asked for");
        tap(&mut ui, &mut host, "Remote");
        let choices = |ui: &Integrations, host: &Host| ui.page(host).rows.iter().map(|r| (r.label.clone(), r.checked)).collect::<Vec<_>>();
        assert_eq!(choices(&ui, &host), [("Own keys".into(), true), ("Nothing".into(), false), ("Fake".into(), false)], "first, and only there");
        let Effect::Apply(m) = ui.pick(2, &host) else { panic!("a slot was filled") };
        host.apply(m);
        assert_eq!(host.current("Film").unwrap().remote.as_deref(), Some(FAKE_PLAYER.id));
        ui.push(Screen::PickSlot { input: Slotted::Input("Film".into()), slot: Slot::Remote });
        assert_eq!(choices(&ui, &host), [("Own keys".into(), false), ("Nothing".into(), false), ("Fake".into(), true)]);
        let Effect::Apply(m) = ui.pick(0, &host) else { panic!("back to its own") };
        host.apply(m);
        assert_eq!((host.current("Film").unwrap().remote.as_deref(), host.modules().input("Film")), (Some(FAKE_OWN_KEYS.id), None));
        ui.push(Screen::PickSlot { input: Slotted::Input(made), slot: Slot::Remote });
        assert_eq!(choices(&ui, &host)[0], ("Automatic".into(), true), "one made by hand has none of its own");
        ui.push(Screen::PickSlot { input: Slotted::Input("Film".into()), slot: Slot::Ui });
        assert_eq!(choices(&ui, &host)[..2], [("Automatic".into(), true), ("Nothing".into(), false)], "a screen is found for each");
    }

    #[tokio::test]
    async fn a_screen_is_found_for_an_input_until_the_user_wants_another_or_none() {
        let (mut host, _fakes, mut ui) = setup();
        let mut m = host.modules().clone();
        m.add_driver(FAKE_PLAYER.id, Default::default());
        let den = m.add_input("Watch the Fake", None, None).unwrap();
        host.apply(m);
        tap(&mut ui, &mut host, "Inputs");
        assert_eq!(ui.page(&host).rows.iter().map(|r| (r.label.as_str(), r.value.as_str())).collect::<Vec<_>>()[2], ("Watch the Fake", ""), "its name says it");
        tap(&mut ui, &mut host, "Watch the Fake");
        let row = |ui: &Integrations, host: &Host| (ui.page(host).rows[7].value.clone(), ui.page(host).rows[7].detail.clone());
        assert_eq!(row(&ui, &host), ("Automatic".into(), "Fake".into()), "and which one");
        tap(&mut ui, &mut host, "Screen");
        let page = ui.page(&host);
        assert_eq!(page.rows.iter().map(|r| (r.label.as_str(), r.detail.as_str(), r.checked)).collect::<Vec<_>>(), [("Automatic", "Fake", true), ("Nothing", "", false), ("Fake", "", false)]);
        tap(&mut ui, &mut host, "Nothing");
        assert_eq!((row(&ui, &host), host.current(&den).unwrap().ui), (("Nothing".into(), "What the screen shows".into()), None));
        tap(&mut ui, &mut host, "Screen");
        assert_eq!(ui.page(&host).rows.iter().position(|r| r.checked), Some(1));
        tap(&mut ui, &mut host, "Automatic");
        assert_eq!((host.modules().input(&den).unwrap().ui.as_deref(), host.current(&den).unwrap().ui.as_deref()), (None, Some(FAKE_PLAYER.id)));
        let keys = |ui: &Integrations, host: &Host| (ui.page(host).rows[6].value.clone(), ui.page(host).rows[6].detail.clone());
        assert_eq!(keys(&ui, &host), ("Automatic".into(), "Fake".into()), "the keys go along with the screen");
        tap(&mut ui, &mut host, "Remote");
        tap(&mut ui, &mut host, "Nothing");
        assert_eq!((keys(&ui, &host), host.current(&den).unwrap().remote), (("Nothing".into(), "Where the buttons go".into()), None));
    }

    #[tokio::test]
    async fn adding_a_driver_and_putting_it_in_an_inputs_slots() {
        let (mut host, _fakes, mut ui) = setup();
        assert_eq!(labels(&ui.page(&host)), ["Global control", "Inputs", manage_row()]);
        assert!(ui.page(&host).rows[ROOT_MANAGE].value.is_empty());
        tap(&mut ui, &mut host, manage_row());
        assert_eq!(labels(&ui.page(&host)), ["Fake", add_row(), web_row()]);
        assert_eq!(tap(&mut ui, &mut host, web_row()), Effect::OpenConfigurator);
        tap(&mut ui, &mut host, add_row());
        assert!(matches!(tap(&mut ui, &mut host, "Fake"), Effect::Apply(_)));
        assert_eq!(labels(&ui.page(&host)), ["Host", "Remove Fake"], "straight into its setup");
        assert_eq!(ui.page(&host).rows[0].value, "Not set");
        let Effect::Text { title, text, .. } = tap(&mut ui, &mut host, "Host") else { panic!("asks for text") };
        assert_eq!((title.as_str(), text.as_str()), ("Fake", ""));
        type_text(&mut ui, &mut host, "theater.local");
        assert_eq!(ui.page(&host).rows[0].value, "theater.local");

        ui.back();
        let manage = ui.page(&host);
        assert_eq!(manage.rows[1].label, "Fake", "the new one is listed");
        assert_eq!(manage.rows[1].detail, "Connecting · theater.local", "its status, then its address");
        assert!(manage.rows[1].chevron && manage.rows[1].value.is_empty());
        ui.back();
        tap(&mut ui, &mut host, "Inputs");
        tap(&mut ui, &mut host, "KODI");
        tap(&mut ui, &mut host, "Screen");
        assert_eq!(labels(&ui.page(&host)), ["Automatic", "Nothing", "Fake"]);
        tap(&mut ui, &mut host, "Fake");
        assert_eq!(host.current("KODI").unwrap().ui.as_deref(), Some("fake-player"));
        assert_eq!(ui.page(&host).rows[7].value, "Fake", "back on the input, its screen slot filled");
        assert_eq!(ui.page(&host).focus, 7, "on the row it left from");
    }

    #[tokio::test]
    async fn inputs_are_renamed_hidden_moved_and_reset_with_a_mark() {
        let (mut host, _fakes, mut ui) = setup();
        tap(&mut ui, &mut host, "Inputs");
        assert_eq!(labels(&ui.page(&host)), ["TV", "KODI", add_input()]);
        tap(&mut ui, &mut host, "KODI");
        tap(&mut ui, &mut host, "Move up");
        tap(&mut ui, &mut host, "Show in the list");
        assert!(matches!(tap(&mut ui, &mut host, "Name"), Effect::Text { .. }));
        type_text(&mut ui, &mut host, "Kodi");
        assert_eq!(ui.page(&host).title, "Kodi");
        ui.back();
        let inputs = ui.page(&host);
        assert_eq!(labels(&inputs), ["Kodi", "TV", add_input()]);
        assert_eq!(inputs.focus, 0, "the focus followed it up");
        assert_eq!((inputs.rows[0].dot, inputs.rows[0].detail.as_str()), (Dot::Changed, "Hidden"));
        assert_eq!(inputs.rows[1].dot, Dot::Changed, "placed by the move too");
        tap(&mut ui, &mut host, "Kodi");
        tap(&mut ui, &mut host, "Reset");
        ui.back();
        assert_eq!(labels(&ui.page(&host)), ["TV", "KODI", add_input()]);
    }

    #[tokio::test]
    async fn global_control_is_picked_from_the_drivers_targets() {
        let (mut host, _fakes, mut ui) = setup();
        tap(&mut ui, &mut host, "Global control");
        let effect = tap(&mut ui, &mut host, "Volume");
        assert_eq!(effect, Effect::Load { driver: "fake-global".into(), kind: TargetKind::MediaPlayer });
        assert_eq!(labels(&ui.page(&host)), ["None", "Loading…"]);
        assert_eq!(ui.pick(1, &host), Effect::Stay, "nothing to pick while loading");
        ui.targets_loaded("fake-global", TargetKind::MediaPlayer, vec![Target { id: "media_player.amp".into(), name: "Amp".into() }]);
        tap(&mut ui, &mut host, "Amp");
        assert_eq!(host.modules().global.volume, Some(Binding { driver: "fake-global".into(), target: "media_player.amp".into() }));
        assert_eq!(ui.page(&host).rows[0].value, "Amp", "by the name its driver gave");
    }

    #[tokio::test]
    async fn pickers_show_what_is_bound_and_the_list_from_last_time_while_offline() {
        let (mut host, fakes, mut ui) = setup();
        let receiver = Target { id: "receiver".into(), name: "Receiver".into() };
        tap(&mut ui, &mut host, "Global control");
        tap(&mut ui, &mut host, "Inputs");
        let page = ui.page(&host);
        assert_eq!((labels(&page), page.rows[1].checked), (vec!["None", "receiver"], true), "bound, shown while loading");
        assert!(ui.targets_loaded("fake-global", TargetKind::MediaPlayer, vec![receiver.clone()]), "kept for next time");

        let mut ui = Integrations::with_known(ui.known().clone());
        ui.open();
        tap(&mut ui, &mut host, "Global control");
        assert_eq!(ui.page(&host).rows[1].value, "Receiver", "named as the driver last named it");
        fakes.get("fake-global").set_status(r3cui_sdk::api::Status::new(Health::Down));
        tap(&mut ui, &mut host, "Inputs");
        ui.loading("fake-global", TargetKind::MediaPlayer);
        assert!(!ui.targets_loaded("fake-global", TargetKind::MediaPlayer, Vec::new()), "nothing new to keep");
        let page = ui.page(&host);
        assert_eq!((page.title.as_str(), labels(&page)), ("Inputs · offline", vec!["None", "Receiver"]));
    }

    #[tokio::test]
    async fn an_empty_input_list_opens_where_it_is_fixed() {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver("fake-global", Default::default());
        let mut host = Host::new(fakes.registry(), m.clone());
        let mut ui = Integrations::default();
        ui.open_for_inputs(&host);
        assert_eq!(ui.page(&host).title, add_input(), "no Inputs device and nothing made: where one is made");
        ui.back();
        assert_eq!(ui.page(&host).title, "Inputs");
        ui.back();
        assert_eq!(ui.page(&host).focus, ROOT_INPUTS);

        m.bind(Role::Source, Some(Binding { driver: "fake-global".into(), target: "receiver".into() }));
        host.apply(m.clone());
        ui.open_for_inputs(&host);
        assert_eq!(ui.page(&host).title, "Fake", "the source has listed nothing: its own screen");
        assert_eq!(ui.back(), Effect::Stay);
        assert_eq!(ui.page(&host).focus, 0, "back lands on its row in Manage");
        ui.back();
        assert_eq!(ui.page(&host).focus, ROOT_MANAGE, "and Manage on its row");

        fakes.get("fake-global").set_sources(Sources { current: "TV".into(), list: vec!["TV".into()] });
        m.set_hidden("TV", true);
        host.apply(m);
        ui.open_for_inputs(&host);
        assert_eq!(ui.page(&host).title, "Inputs", "all hidden: the input list");
    }

    fn without_a_source() -> (Host, Fakes, Integrations) {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver("fake-player", Default::default());
        let host = Host::new(fakes.registry(), m);
        let mut ui = Integrations::default();
        ui.open();
        (host, fakes, ui)
    }

    #[tokio::test]
    async fn nothing_is_offered_until_an_input_is_made_by_hand() {
        let (mut host, _fakes, mut ui) = without_a_source();
        assert_eq!(ui.page(&host).rows[ROOT_INPUTS].value, "None");
        tap(&mut ui, &mut host, "Inputs");
        assert_eq!(labels(&ui.page(&host)), [add_input()], "no waiting row: nothing is waited for");

        tap(&mut ui, &mut host, add_input());
        let blank = ui.page(&host);
        assert_eq!((blank.title.as_str(), labels(&blank)), (add_input(), vec!["Name", "Remote", "Screen", add_input()]));
        assert_eq!((blank.rows[0].value.as_str(), blank.rows[1].value.as_str(), blank.rows[3].detail.as_str()), ("Not set", "Automatic", "Give it a name first"));
        assert!(matches!(tap(&mut ui, &mut host, add_input()), Effect::Text { .. }), "no name yet: asks for one");
        type_text(&mut ui, &mut host, "  Shield ");
        assert_eq!(ui.page(&host).rows[0].value, "Shield");
        tap(&mut ui, &mut host, "Remote");
        assert_eq!(labels(&ui.page(&host)), ["Automatic", "Nothing", "Fake"], "the same picker every input has");
        tap(&mut ui, &mut host, "Fake");
        assert_eq!(ui.page(&host).rows[1].value, "Fake", "back on the new input's page");
        assert!(host.inputs().is_empty(), "not made until asked");

        assert!(matches!(tap(&mut ui, &mut host, add_input()), Effect::Apply(_)));
        let list = ui.page(&host);
        assert_eq!((list.title.as_str(), labels(&list), list.focus), ("Inputs", vec!["Shield", add_input()], 0)); // focus: on the new input
        let own = host.inputs();
        assert_eq!((own.len(), own[0].custom, own[0].remote.as_deref(), own[0].ui.as_deref()), (1, true, Some("fake-player"), Some("fake-player")), "its screen goes along with its buttons");
        ui.back();
        assert_eq!(ui.page(&host).rows[ROOT_INPUTS].value, "1 shown");
        tap(&mut ui, &mut host, "Inputs");
        tap(&mut ui, &mut host, add_input());
        assert_eq!(ui.page(&host).rows[0].value, "Not set", "the next one starts blank");
    }

    #[tokio::test]
    async fn an_input_made_by_hand_is_renamed_hidden_and_deleted_after_asking() {
        let (mut host, _fakes, mut ui) = without_a_source();
        let mut m = host.modules().clone();
        m.add_input("Shield", None, None);
        host.apply(m);
        tap(&mut ui, &mut host, "Inputs");
        tap(&mut ui, &mut host, "Shield");
        let rows = ui.page(&host);
        assert_eq!(labels(&rows), ["Name", icon_row(), colour_row(), "Show in the list", "Move up", "Move down", "Remote", "Screen", delete_input()]);
        assert_eq!(rows.rows[0].dot, Dot::None, "its name is not a change from anything");
        assert!(matches!(tap(&mut ui, &mut host, "Name"), Effect::Text { title, .. } if title == "Shield"));
        type_text(&mut ui, &mut host, "Nvidia Shield");
        assert_eq!(ui.page(&host).title, "Nvidia Shield");
        tap(&mut ui, &mut host, "Show in the list");
        ui.back();
        assert_eq!(ui.page(&host).rows[0].detail, "Hidden");
        ui.back();
        assert_eq!(ui.page(&host).rows[ROOT_INPUTS].value, "None", "hidden ones are not shown");
        tap(&mut ui, &mut host, "Inputs");
        tap(&mut ui, &mut host, "Nvidia Shield");

        tap(&mut ui, &mut host, delete_input());
        assert_eq!((ui.page(&host).title.as_str(), labels(&ui.page(&host))), ("Delete Nvidia Shield?", vec![delete_input(), "Cancel"]));
        tap(&mut ui, &mut host, "Cancel");
        assert_eq!(ui.page(&host).title, "Nvidia Shield");
        tap(&mut ui, &mut host, delete_input());
        tap(&mut ui, &mut host, delete_input());
        assert!(host.inputs().is_empty() && host.modules().inputs.is_empty());
        assert_eq!(labels(&ui.page(&host)), [add_input()], "back on the list it was deleted from");
    }

    #[tokio::test]
    async fn an_input_is_given_a_mark_and_a_colour_from_grids_that_open_on_the_choice() {
        let (mut host, _fakes, mut ui) = without_a_source();
        let mut m = host.modules().clone();
        let id = m.add_input("Shield", None, None).unwrap();
        host.apply(m);
        tap(&mut ui, &mut host, "Inputs");
        tap(&mut ui, &mut host, "Shield");
        assert_eq!(ui.page(&host).rows[1].value, automatic());

        tap(&mut ui, &mut host, icon_row());
        let page = ui.page(&host);
        assert!(page.rows.is_empty() && page.grid.len() == 2 + marks::all().count());
        assert_eq!((page.grid[0].name, page.grid[0].checked, page.focus), (automatic(), true, 0));
        assert_eq!(page.grid[0].mark, marks::guess("Shield").path, "Automatic shows the mark it would have");
        assert_eq!((page.grid[1].section, page.grid[1].name, page.grid[2].section), ("Your own", "Upload a logo", marks::SECTIONS[0].name));
        assert!(matches!(ui.pick(1, &host), Effect::OpenConfigurator), "where a logo is uploaded");
        assert_eq!(ui.page(&host).grid.len(), page.grid.len(), "and back here from there");
        let nvidia = page.grid.iter().position(|t| t.name == "Nvidia").unwrap();
        pick_tile(&mut ui, &mut host, nvidia);
        assert_eq!(host.current(&id).unwrap().icon.as_deref(), Some("nvidia"));
        assert_eq!((ui.page(&host).title.as_str(), ui.page(&host).rows[1].value.as_str()), ("Shield", "Nvidia"));
        tap(&mut ui, &mut host, icon_row());
        assert_eq!(ui.page(&host).focus, nvidia, "opens on the one it has");
        ui.back();

        // One that was uploaded is the first of all, and is given like any other.
        let mut m = host.modules().clone();
        m.add_logo("own:7", "Our TV");
        host.apply(m);
        tap(&mut ui, &mut host, icon_row());
        let page = ui.page(&host);
        assert_eq!((page.grid[1].section, page.grid[1].name, page.grid[1].mark, page.focus), ("Your own", "Our TV", "own:7", nvidia + 1));
        pick_tile(&mut ui, &mut host, 1);
        assert_eq!((host.current(&id).unwrap().icon.as_deref(), ui.page(&host).rows[1].value.as_str(), ui.page(&host).rows[1].icon), (Some("own:7"), "Our TV", "own:7"));

        tap(&mut ui, &mut host, colour_row());
        let green = ui.page(&host).grid.iter().position(|t| t.name == "Green").unwrap();
        pick_tile(&mut ui, &mut host, green);
        assert_eq!((host.current(&id).unwrap().colour.as_deref(), ui.page(&host).rows[2].value.as_str()), (Some("green"), "Green"));
        tap(&mut ui, &mut host, colour_row());
        pick_tile(&mut ui, &mut host, 0);
        assert_eq!(host.current(&id).unwrap().colour, None, "Automatic takes it away");
    }

    #[tokio::test]
    async fn a_devices_inputs_can_be_hidden_but_not_deleted_and_hand_made_ones_join_them() {
        let (mut host, _fakes, mut ui) = setup();
        let mut m = host.modules().clone();
        m.add_input("Shield", None, None);
        host.apply(m);
        tap(&mut ui, &mut host, "Inputs");
        assert_eq!(labels(&ui.page(&host)), ["TV", "KODI", "Shield", add_input()]);
        tap(&mut ui, &mut host, "KODI");
        assert_eq!(labels(&ui.page(&host)), ["Name", icon_row(), colour_row(), "Show in the list", "Move up", "Move down", "Remote", "Screen"]);
        tap(&mut ui, &mut host, "Move down");
        ui.back();
        assert_eq!(labels(&ui.page(&host)), ["TV", "Shield", "KODI", add_input()], "moved past the hand-made one: one list");
    }

    #[tokio::test]
    async fn a_source_with_no_inputs_yet_is_waited_for_and_adding_is_still_offered() {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver("fake-global", Default::default());
        m.bind(Role::Source, Some(Binding { driver: "fake-global".into(), target: "receiver".into() }));
        let mut host = Host::new(fakes.registry(), m);
        let mut ui = Integrations::default();
        ui.open();
        tap(&mut ui, &mut host, "Inputs");
        assert_eq!(labels(&ui.page(&host)), [waiting_row(), add_input()]);
        assert_eq!(ui.pick(0, &host), Effect::Stay);
        assert_eq!(ui.page(&host).title, "Inputs", "the waiting row leads nowhere");
        tap(&mut ui, &mut host, add_input());
        assert_eq!(ui.page(&host).title, add_input());
    }

    #[tokio::test]
    async fn the_inputs_row_counts_what_is_shown() {
        let (mut host, _fakes, ui) = setup();
        assert_eq!(ui.page(&host).rows[ROOT_INPUTS].value, "2 shown");
        let mut m = host.modules().clone();
        m.set_hidden("TV", true);
        m.set_hidden("KODI", true);
        host.apply(m);
        assert_eq!(ui.page(&host).rows[ROOT_INPUTS].value, "None");
    }

    #[tokio::test]
    async fn power_is_a_third_row_that_follows_inputs_until_picked() {
        let (mut host, _fakes, mut ui) = setup();
        tap(&mut ui, &mut host, "Global control");
        let page = ui.page(&host);
        assert_eq!(labels(&page), ["Volume", "Inputs", "Power", "Voice", key_actions()]);
        assert_eq!(page.rows[2].value, "receiver", "follows the inputs binding");
        tap(&mut ui, &mut host, "Power");
        ui.targets_loaded("fake-global", TargetKind::MediaPlayer, vec![Target { id: "media_player.tv".into(), name: "TV".into() }]);
        tap(&mut ui, &mut host, "TV");
        assert_eq!(host.modules().global.power, Some(Binding { driver: "fake-global".into(), target: "media_player.tv".into() }));
        assert_eq!(host.modules().global.source.as_ref().unwrap().target, "receiver", "inputs untouched");
        assert_eq!(ui.page(&host).rows[2].value, "TV", "by the name its driver gave");
    }

    #[tokio::test]
    async fn removing_asks_first_and_back_leaves_from_the_top() {
        let (mut host, _fakes, mut ui) = setup();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, "Fake");
        tap(&mut ui, &mut host, "Remove Fake");
        tap(&mut ui, &mut host, "Cancel");
        assert_eq!(ui.page(&host).title, "Fake");
        tap(&mut ui, &mut host, "Remove Fake");
        tap(&mut ui, &mut host, "Remove Fake");
        assert!(host.modules().drivers.is_empty() && host.modules().global.source.is_none());
        assert_eq!(ui.page(&host).title, manage_row(), "back on the list it was removed from");
        assert_eq!(ui.back(), Effect::Stay);
        assert_eq!(ui.page(&host).title, "Integrations");
        assert_eq!(ui.back(), Effect::Leave);
    }

    fn pairable() -> (Host, Integrations) {
        let mut m = Modules::default();
        m.add_driver(FAKE_PAIRABLE.id, Default::default());
        let host = Host::new(Fakes::default().registry(), m);
        let mut ui = Integrations::default();
        ui.open();
        (host, ui)
    }

    #[tokio::test]
    async fn credentials_are_not_rows_and_pairing_has_its_own() {
        let (mut host, mut ui) = pairable();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, "Pairable");
        assert_eq!(labels(&ui.page(&host)), ["Host", "Now Playing shows", "Pair", "Apps", "Remove Pairable"]);
        tap(&mut ui, &mut host, "Remove Pairable");
        assert_eq!(labels(&ui.page(&host)), ["Remove Pairable", "Cancel"]);
    }

    fn apps() -> Vec<Target> {
        ["Netflix", "Silo", "YouTube"].map(|name| Target { id: format!("app.{}", name.to_lowercase()), name: name.into() }).to_vec()
    }

    #[tokio::test]
    async fn apps_are_pinned_put_in_order_and_taken_off() {
        let (mut host, mut ui) = pairable();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, "Pairable");
        assert_eq!(ui.page(&host).rows[3].value, "None");
        tap(&mut ui, &mut host, "Apps");
        assert_eq!(labels(&ui.page(&host)), ["Add apps"]);
        assert_eq!(tap(&mut ui, &mut host, "Add apps"), Effect::Load { driver: FAKE_PAIRABLE.id.into(), kind: TargetKind::App });
        assert_eq!(labels(&ui.page(&host)), ["Loading…"]);
        ui.loading(FAKE_PAIRABLE.id, TargetKind::App);
        let another = vec![Target { id: "app.of.another.box".into(), name: "Netflix".into() }];
        assert!(ui.targets_loaded(FAKE_PAIRABLE.id, TargetKind::Command, another.clone()), "another list of the same one");
        assert!(ui.targets_loaded("another-box", TargetKind::App, another.clone()), "kept for that box");
        assert_eq!(labels(&ui.page(&host)), ["Loading…"], "its answer came late");
        ui.targets_loaded(FAKE_PAIRABLE.id, TargetKind::App, apps());
        ui.targets_loaded("another-box", TargetKind::App, another);
        for name in ["YouTube", "Netflix", "Silo", "Silo"] {
            tap(&mut ui, &mut host, name);
        }
        assert_eq!(ui.page(&host).rows.iter().map(|r| (r.label.as_str(), r.checked)).collect::<Vec<_>>(), [("Netflix", true), ("Silo", false), ("YouTube", true)], "a second pick takes it off");
        ui.back();
        assert_eq!(labels(&ui.page(&host)), ["YouTube", "Netflix", "Add apps"], "in the order they were pinned");
        tap(&mut ui, &mut host, "Netflix");
        assert_eq!((ui.page(&host).title.as_str(), ui.page(&host).rows[0].value.as_str()), ("Netflix", "2 of 2"));
        tap(&mut ui, &mut host, "Move up");
        assert_eq!(ui.page(&host).rows[0].value, "1 of 2");
        ui.back();
        tap(&mut ui, &mut host, "YouTube");
        tap(&mut ui, &mut host, "Remove");
        assert_eq!(labels(&ui.page(&host)), ["Netflix", "Add apps"]);
        ui.back();
        assert_eq!(ui.page(&host).rows[3].value, "1");
    }

    #[tokio::test]
    async fn which_lamps_there_are_is_picked_by_leaving_some_out() {
        use host::testing::FAKE_LAMPS;
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver(FAKE_LAMPS.id, Default::default());
        let (mut host, mut ui) = (Host::new(fakes.registry_of(&[&FAKE_LAMPS]), m), Integrations::default());
        ui.open();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, "Lamps");
        assert_eq!(ui.page(&host).rows[0].value, "All");
        assert_eq!(tap(&mut ui, &mut host, "Lights"), Effect::Load { driver: FAKE_LAMPS.id.into(), kind: TargetKind::Light });
        assert_eq!(labels(&ui.page(&host)), ["Loading…"]);
        ui.loading(FAKE_LAMPS.id, TargetKind::Light);
        let lamps = ["Desk", "Hall", "Shelf"].map(|name| Target { id: format!("light.{}", name.to_lowercase()), name: name.into() });
        ui.targets_loaded(FAKE_LAMPS.id, TargetKind::Light, lamps.to_vec());
        let checked = |ui: &Integrations, host: &Host| ui.page(host).rows.iter().map(|r| r.checked).collect::<Vec<_>>();
        assert_eq!(checked(&ui, &host), [true; 3]);
        for name in ["Hall", "Shelf", "Desk", "Hall"] {
            tap(&mut ui, &mut host, name);
        }
        assert_eq!(checked(&ui, &host), [false, true, false]);
        assert_eq!(host.modules().drivers[FAKE_LAMPS.id].ids("left_out"), ["light.shelf", "light.desk"]);
        ui.back();
        assert_eq!(ui.page(&host).rows[0].value, "All but 2");
    }

    #[tokio::test]
    async fn opened_from_the_home_screen_the_apps_lead_back_there() {
        let (mut host, mut ui) = pairable();
        assert_eq!(ui.open_for_apps(&host, FAKE_PAIRABLE.id, None), Effect::Load { driver: FAKE_PAIRABLE.id.into(), kind: TargetKind::App });
        ui.targets_loaded(FAKE_PAIRABLE.id, TargetKind::App, apps());
        tap(&mut ui, &mut host, "Silo");
        assert_eq!(ui.back(), Effect::Home);
        assert_eq!(ui.open_for_apps(&host, FAKE_PAIRABLE.id, Some(0)), Effect::Stay);
        assert_eq!(ui.page(&host).title, "Silo");
        let Effect::Done(without) = ui.pick(2, &host) else { panic!("there is nothing more to see of it") };
        assert!(without.pins.is_empty());
        ui.open();
        assert_eq!(ui.back(), Effect::Leave, "from the menu it leads to the menu");
    }

    #[tokio::test]
    async fn a_held_button_is_moved_resized_and_taken_off() {
        use host::{OwnPage, TileShows};
        let (mut host, mut ui) = pairable();
        let mut m = host.modules().clone();
        let page = m.add_page("Movie night").unwrap();
        let tile = |name: &str, does| OwnTile { does, size: TileSize::Wide, name: name.into(), mark: None, shows: TileShows::Logo, colour: None };
        let app = |name: &str| tile(name, Does::Run { driver: FAKE_PAIRABLE.id.into(), target: format!("app.{name}") });
        m.change_page(OwnPage { id: page.clone(), tiles: vec![app("One"), app("Two"), tile("", Does::Volume)], ..OwnPage::default() });
        host.apply(m);
        ui.open_for_tile(page.clone(), 1);
        let shown = |ui: &Integrations, host: &Host| { let p = ui.page(host); (p.title, p.rows[0].value.clone(), p.rows[2].value.clone()) };
        assert_eq!(shown(&ui, &host), ("Two".into(), "2 of 3".into(), "Wide".into()));
        tap(&mut ui, &mut host, "Move up");
        tap(&mut ui, &mut host, "Move up");
        tap(&mut ui, &mut host, "Size");
        assert_eq!(shown(&ui, &host), ("Two".into(), "1 of 3".into(), "Small".into()), "it stays the one that was held");
        let Effect::Done(without) = ui.pick(3, &host) else { panic!("there is nothing more to see of it") };
        assert_eq!(without.page(&page).unwrap().tiles.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(), ["One", ""]);
        host.apply(without);
        ui.open_for_tile(page, 1);
        assert_eq!(ui.page(&host).title, "Volume");
        assert_eq!(ui.back(), Effect::Home);
    }

    #[tokio::test]
    async fn a_channel_that_is_held_is_kept_put_in_order_and_taken_off() {
        use host::testing::{Fakes, FAKE_TV};
        let mut m = Modules::default();
        m.add_driver(FAKE_TV.id, Default::default());
        let channel = |name: &str| Pin { target: format!("channel.News.{name}"), name: name.into() };
        m.set_pins(FAKE_TV.id, vec![channel("One")]);
        let mut host = Host::new(Fakes::default().registry_of(&[&FAKE_TV]), m);
        let mut ui = Integrations::default();
        let labels = |ui: &Integrations, host: &Host| ui.page(host).rows.into_iter().map(|r| r.label).collect::<Vec<_>>();
        ui.open_for_channel(FAKE_TV.id.into(), channel("Two"));
        assert_eq!((ui.page(&host).title, labels(&ui, &host)), ("Two".to_string(), vec!["Add to favourites".to_string()]));
        let Effect::Done(kept) = ui.pick(0, &host) else { panic!("it is kept, and that is all") };
        host.apply(kept);
        let names = |host: &Host| host.modules().pins(FAKE_TV.id).iter().map(|p| p.name.clone()).collect::<Vec<_>>();
        assert_eq!((names(&host), host.keeps_channels(FAKE_TV.id)), (vec!["One".to_string(), "Two".into()], true));
        ui.open_for_channel(FAKE_TV.id.into(), channel("Two"));
        assert_eq!(ui.page(&host).rows[0].value, "2 of 2");
        let Effect::Apply(moved) = ui.pick(0, &host) else { panic!("the user may move it on") };
        host.apply(moved);
        assert_eq!(names(&host), ["Two", "One"]);
        let Effect::Done(without) = ui.pick(2, &host) else { panic!("it is gone, and so is its page") };
        host.apply(without);
        assert_eq!(names(&host), ["One"]);
    }

    #[tokio::test]
    async fn whose_playback_a_box_shows_is_found_out_until_somebody_is_picked() {
        let (mut host, mut ui) = pairable();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, "Pairable");
        let value = |ui: &Integrations, host: &Host| ui.page(host).rows[1].value.clone();
        assert_eq!(value(&ui, &host), automatic());
        let effect = tap(&mut ui, &mut host, "Now Playing shows");
        assert_eq!(effect, Effect::Load { driver: "fake-pairable".into(), kind: TargetKind::Viewer });
        let person = |name: &str| Target { id: name.into(), name: name.into() };
        ui.targets_loaded("fake-pairable", TargetKind::Viewer, vec![person("Ann"), person("Kids")]);
        assert_eq!(labels(&ui.page(&host)), [automatic(), "Ann", "Kids"]);
        tap(&mut ui, &mut host, "Kids");
        assert_eq!(value(&ui, &host), "Kids");
        tap(&mut ui, &mut host, "Now Playing shows");
        ui.targets_loaded("fake-pairable", TargetKind::Viewer, vec![person("Ann"), person("Kids")]);
        assert!(ui.page(&host).rows[2].checked);
        tap(&mut ui, &mut host, automatic());
        assert_eq!(value(&ui, &host), automatic());
    }

    #[tokio::test]
    async fn a_picked_activity_goes_by_its_name_and_not_by_the_cores_number() {
        use host::testing::FAKE_BOX;
        static TUNER: Spec = Spec { id: "tuner", name: "Tuner", fields: &[Field { key: "activity", label: "Activity", kind: FieldKind::Target(TargetKind::Activity), required: false, default: None }], ..FAKE_BOX };
        let mut m = Modules::default();
        m.add_driver(TUNER.id, Default::default());
        let mut host = Host::new(Fakes::default().registry_of(&[&TUNER]), m);
        let mut ui = Integrations::default();
        ui.open();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, "Tuner");
        assert_eq!(ui.page(&host).rows[0].value, "None");
        assert_eq!(tap(&mut ui, &mut host, "Activity"), Effect::Load { driver: TUNER.id.into(), kind: TargetKind::Activity });
        let list = vec![Target { id: "uc.main.4f1c".into(), name: "Watch the aerial".into() }];
        ui.targets_loaded(TUNER.id, TargetKind::Activity, list);
        assert_eq!(ui.page(&host).rows.iter().map(|r| (r.label.as_str(), r.detail.as_str())).collect::<Vec<_>>(), [("None", ""), ("Watch the aerial", "")]);
        tap(&mut ui, &mut host, "Watch the aerial");
        assert_eq!(host.modules().drivers[TUNER.id].text("activity").as_deref(), Some("uc.main.4f1c"));
        assert_eq!(ui.page(&host).rows[0].value, "Watch the aerial");
    }

    #[tokio::test]
    async fn setting_the_host_starts_pairing_and_the_code_finishes_it() {
        let (mut host, mut ui) = pairable();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, "Pairable");
        assert!(matches!(tap(&mut ui, &mut host, "Host"), Effect::Text { .. }));
        let Effect::Pair { driver, apply: Some(m) } = ui.text_entered("10.0.0.5", &host) else { panic!("goes on to pairing") };
        assert_eq!(driver, FAKE_PAIRABLE.id);
        host.apply(m);
        assert_eq!(ui.page(&host).title, "Pair Pairable");
        assert_eq!(labels(&ui.page(&host)), ["Contacting Pairable…"]);

        let Effect::Code { len, .. } = ui.pair_started(Ok(None), &host) else { panic!("asks for the code") };
        assert_eq!(len, 6);
        assert_eq!(ui.text_entered("1A2B3C", &host), Effect::Finish { code: "1A2B3C".into() });
        assert_eq!(labels(&ui.page(&host)), ["Checking the code…"]);

        let Effect::Code { caption, .. } = ui.pair_checked(Err(PairError::WrongCode), &host) else { panic!("asks again") };
        assert_eq!(caption, "Wrong code, try again");
        assert_eq!(ui.text_entered("1A2B3D", &host), Effect::Finish { code: "1A2B3D".into() });

        let Effect::Apply(m) = ui.pair_checked(Ok(vec![(FAKE_PAIRABLE_CREDENTIAL, "secret".into())]), &host) else { panic!("stores the credentials") };
        host.apply(m);
        assert_eq!(host.modules().drivers[FAKE_PAIRABLE.id].text(FAKE_PAIRABLE_CREDENTIAL).as_deref(), Some("secret"));
        assert_eq!(ui.page(&host).title, "Pairable", "back on the driver's page");
    }

    #[tokio::test]
    async fn a_code_to_approve_elsewhere_is_shown_until_it_is() {
        let (mut host, mut ui) = pairable();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, "Pairable");
        let shown = ShownCode { code: "4821 7730".into(), page: "https://x/activate".into(), link: "https://x/activate?code=48217730".into() };
        let start = |ui: &mut Integrations, host: &mut Host| {
            tap(ui, host, "Pair");
            assert_eq!(ui.pair_started(Ok(Some(shown.clone())), host), Effect::Finish { code: String::new() }, "waits at once");
            assert_eq!(ui.page(host).code.as_ref(), Some(&shown));
        };
        start(&mut ui, &mut host);
        assert_eq!(ui.back(), Effect::GiveUp, "leaving the page drops it");
        assert_eq!(ui.page(&host).code, None);
        start(&mut ui, &mut host);
        let Effect::Apply(m) = ui.pair_checked(Ok(vec![(FAKE_PAIRABLE_CREDENTIAL, "session".into())]), &host) else { panic!("stores the session") };
        assert_eq!(m.drivers[FAKE_PAIRABLE.id].text(FAKE_PAIRABLE_CREDENTIAL).as_deref(), Some("session"));
        assert_eq!((ui.page(&host).title.as_str(), ui.page(&host).code), ("Pairable", None));
    }

    #[tokio::test]
    async fn a_failed_pairing_can_be_tried_again_and_a_paired_driver_is_not_paired_on_host_edit() {
        let (mut host, mut ui) = pairable();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, "Pairable");
        let Effect::Pair { .. } = tap(&mut ui, &mut host, "Pair") else { panic!("starts pairing") };
        assert_eq!(ui.pair_started(Err(PairError::Failed("No answer".into())), &host), Effect::Stay);
        assert_eq!(ui.page(&host).rows[0].detail, "No answer");
        assert!(matches!(tap(&mut ui, &mut host, "Try again"), Effect::Pair { apply: None, .. }));
        ui.back();
        assert_eq!(ui.page(&host).title, "Pairable");

        let mut m = host.modules().clone();
        m.set_field(FAKE_PAIRABLE.id, FAKE_PAIRABLE.field(FAKE_PAIRABLE_CREDENTIAL).unwrap(), "secret");
        host.apply(m);
        tap(&mut ui, &mut host, "Host");
        assert!(matches!(ui.text_entered("10.0.0.6", &host), Effect::Apply(_)), "already paired: just saved");
    }

    #[tokio::test]
    async fn power_can_be_bound_to_a_driver_that_offers_it() {
        let (mut host, mut ui) = pairable();
        tap(&mut ui, &mut host, "Global control");
        assert_eq!(ui.page(&host).rows[2].value, "None");
        tap(&mut ui, &mut host, "Power");
        assert_eq!(labels(&ui.page(&host)), ["None", "Pairable"]);
        tap(&mut ui, &mut host, "Pairable");
        assert_eq!(host.modules().global.power, Some(Binding { driver: FAKE_PAIRABLE.id.into(), target: FAKE_PAIRABLE.id.into() }));
        assert_eq!(ui.page(&host).rows[2].value, "Pairable");
        tap(&mut ui, &mut host, "Power");
        assert!(ui.page(&host).rows[1].checked);
        tap(&mut ui, &mut host, "None");
        assert_eq!(host.modules().global.power, None);
    }

    fn scripts() -> Vec<Target> {
        vec![Target { id: "script.movie_night".into(), name: "Movie night".into() }, Target { id: "script.goodnight".into(), name: "Goodnight".into() }]
    }

    /// Opens Key actions with the ring on `key`, and its action screen when the key takes one.
    fn open_key(ui: &mut Integrations, host: &mut Host, key: PhysicalKey) {
        tap(ui, host, "Global control");
        tap(ui, host, key_actions());
        ui.key = key;
        ui.pick(0, host);
    }

    #[tokio::test]
    async fn a_key_is_given_a_script_renamed_given_a_mark_and_cleared() {
        let (mut host, _fakes, mut ui) = setup();
        let page = {
            tap(&mut ui, &mut host, "Global control");
            ui.page(&host)
        };
        assert_eq!((page.rows[4].head, page.rows[4].value.as_str(), page.rows[4].detail.as_str()), ("Custom", "None", "Hold a key to run Fake"));
        tap(&mut ui, &mut host, key_actions());
        assert_eq!(ui.page(&host).keypad.as_ref().map(|k| (k.focused, k.sheet)), Some((PhysicalKey::Play, false)));
        assert_eq!(labels(&ui.page(&host)), ["No action"]);
        ui.key = PhysicalKey::Stop;
        assert_eq!(labels(&ui.page(&host)), ["No action"]);

        ui.pick(0, &host);
        let page = ui.page(&host);
        assert_eq!((page.title.as_str(), labels(&page), page.keypad.as_ref().map(|k| k.sheet)), ("Stop", vec!["Run a script", "Press a button", "Activate a scene"], Some(true)));
        assert_eq!(page.rows[0].head, "When held");
        assert_eq!(tap(&mut ui, &mut host, "Run a script"), Effect::Load { driver: "fake-global".into(), kind: TargetKind::Script });
        ui.targets_loaded("fake-global", TargetKind::Script, scripts());
        tap(&mut ui, &mut host, "Goodnight");
        let hold = host.modules().global.holds[&Button::Stop].clone();
        assert_eq!((hold.binding.target.as_str(), hold.name.as_str(), hold.mark.as_str()), ("script.goodnight", "Goodnight", marks::GENERIC.id));
        assert_eq!(labels(&ui.page(&host)), ["Runs", "Name", icon_row(), "Remove"], "back on the action screen, which now shows it");
        assert_eq!(ui.page(&host).rows[0].value, "Goodnight");

        assert!(matches!(tap(&mut ui, &mut host, "Name"), Effect::Text { title, text, .. } if title == "Stop" && text == "Goodnight"));
        type_text(&mut ui, &mut host, " Night ");
        assert_eq!(host.modules().global.holds[&Button::Stop].name, "Night");
        assert!(matches!(type_text_blank(&mut ui, &mut host), Effect::Stay), "a blank name changes nothing");

        tap(&mut ui, &mut host, icon_row());
        let page = ui.page(&host);
        assert!(page.rows.is_empty() && page.grid.len() == action_marks().count(), "every mark an action can wear, and no Automatic");
        let tv = page.grid.iter().position(|t| t.name == "TV").unwrap();
        pick_tile(&mut ui, &mut host, tv);
        assert_eq!(host.modules().global.holds[&Button::Stop].mark, "tv");
        assert_eq!(ui.page(&host).rows[2].value, "TV");

        tap(&mut ui, &mut host, "Runs");
        assert_eq!(ui.page(&host).title, run_label(TargetKind::Script));
        ui.targets_loaded("fake-global", TargetKind::Script, scripts());
        tap(&mut ui, &mut host, "Movie night");
        let hold = &host.modules().global.holds[&Button::Stop];
        assert_eq!((hold.binding.target.as_str(), hold.name.as_str(), hold.mark.as_str()), ("script.movie_night", "Night", "tv"), "a new target keeps the name and mark");

        tap(&mut ui, &mut host, "Remove");
        assert!(host.modules().global.holds.is_empty());
        assert_eq!(ui.page(&host).keypad.map(|k| k.sheet), Some(false), "back on the keypad");
    }

    fn type_text_blank(ui: &mut Integrations, host: &mut Host) -> Effect {
        ui.editing = Some(Editing::Hold(Button::Stop));
        type_text(ui, host, "  ")
    }

    #[tokio::test]
    async fn a_locked_key_opens_nothing_and_says_why() {
        let (mut host, _fakes, mut ui) = setup();
        tap(&mut ui, &mut host, "Global control");
        tap(&mut ui, &mut host, key_actions());
        for (key, why) in [(PhysicalKey::Home, "Belongs to Global control"), (PhysicalKey::Menu, "Opens Settings"), (PhysicalKey::Voice, "Push to talk"), (PhysicalKey::Left, "Moves around every screen")] {
            ui.key = key;
            let page = ui.page(&host);
            assert_eq!((page.rows[0].label.as_str(), page.rows[0].detail.as_str(), page.rows[0].glyph), ("Locked", why, RowGlyph::Lock));
            assert_eq!(ui.pick(0, &host), Effect::Stay);
            assert_eq!(ui.page(&host).keypad.map(|k| k.sheet), Some(false), "{key:?} opened nothing");
        }
        let pad = ui.page(&host).keypad.unwrap();
        assert!(!pad.markers.iter().any(|m| m.key == PhysicalKey::Power || m.key == PhysicalKey::Play));
    }

    #[tokio::test]
    async fn channel_keys_warn_that_a_hold_replaces_what_it_did() {
        let (mut host, _fakes, mut ui) = setup();
        open_key(&mut ui, &mut host, PhysicalKey::ChannelUp);
        let page = ui.page(&host);
        assert!(page.note.starts_with("Holding channel up keeps changing channel"));
        tap(&mut ui, &mut host, "Press a button");
        ui.targets_loaded("fake-global", TargetKind::Button, vec![Target { id: "button.garage".into(), name: "Garage".into() }]);
        tap(&mut ui, &mut host, "Garage");
        assert_eq!(host.modules().global.holds[&Button::ChannelUp].mark, marks::CONTROLLER.id);
        assert_eq!(ui.page(&host).rows[0].label, "Presses");
        assert_eq!(ui.page(&host).note, "");
        ui.back();
        let page = ui.page(&host);
        assert_eq!((page.rows[0].warn, page.rows[0].detail.as_str()), (true, "Replaces: holding keeps changing channel"));
        assert!(page.keypad.unwrap().markers.iter().any(|m| m.key == PhysicalKey::ChannelUp && m.badge == KeyBadge::Replaces));
    }

    #[tokio::test]
    async fn without_a_driver_for_actions_the_screen_says_to_add_one() {
        let (mut host, _fakes, mut ui) = without_a_source();
        open_key(&mut ui, &mut host, PhysicalKey::Play);
        assert_eq!(labels(&ui.page(&host)), ["Add a device for it first"]);
        assert_eq!(ui.pick(0, &host), Effect::Stay);
    }

    #[tokio::test]
    async fn resetting_clears_the_roles_and_every_key_action() {
        let (mut host, _fakes, mut ui) = setup();
        open_key(&mut ui, &mut host, PhysicalKey::Play);
        tap(&mut ui, &mut host, "Run a script");
        ui.targets_loaded("fake-global", TargetKind::Script, scripts());
        tap(&mut ui, &mut host, "Goodnight");
        ui.back();
        ui.back();
        let page = ui.page(&host);
        assert!(page.reset);
        assert_eq!(page.rows[4].value, "1");
        assert_eq!(page.rows[4].detail, "1 key runs an action");
        let Effect::Apply(m) = ui.reset(&host) else { panic!("applies") };
        host.apply(m);
        assert_eq!(host.modules().global, Default::default());
        assert!(host.modules().drivers.contains_key("fake-global"), "the drivers stay");
        assert_eq!(ui.page(&host).rows[0].value, "None");
        assert!(!ui.page(&host).keypad.is_some());
    }

    #[tokio::test]
    async fn the_ring_steps_and_jumps_only_on_the_keypad_and_to_keys_the_remote_has() {
        let (mut host, _fakes, mut ui) = setup();
        let places = vec![Place { key: PhysicalKey::Play, x: 0.0, y: 100.0, w: 50.0, h: 50.0 }, Place { key: PhysicalKey::Next, x: 100.0, y: 100.0, w: 50.0, h: 50.0 }, Place { key: PhysicalKey::Home, x: 0.0, y: 0.0, w: 150.0, h: 50.0 }];
        ui.step(NavKey::Right, &places);
        assert_eq!(ui.key, PhysicalKey::Play, "not on the keypad yet");
        tap(&mut ui, &mut host, "Global control");
        tap(&mut ui, &mut host, key_actions());
        ui.step(NavKey::Right, &places);
        assert_eq!(ui.key, PhysicalKey::Next);
        ui.step(NavKey::Up, &places);
        assert_eq!(ui.key, PhysicalKey::Home);
        ui.jump(PhysicalKey::Stop, &places);
        assert_eq!(ui.key, PhysicalKey::Home, "the remote has no such key");
        ui.jump(PhysicalKey::Play, &places);
        assert_eq!(ui.key, PhysicalKey::Play);
        assert_eq!(ui.tap_key(PhysicalKey::Next, &host), Effect::Stay);
        assert_eq!(ui.key, PhysicalKey::Next, "a touch moves the ring");
        ui.tap_key(PhysicalKey::Next, &host);
        assert!(matches!(ui.page(&host).keypad, Some(Keypad { sheet: true, .. })), "and a second opens the key");
        ui.step(NavKey::Left, &places);
        assert_eq!(ui.key, PhysicalKey::Next, "the ring stays put under an action screen");
    }

    /// The list of keys, or a key's page, as (label, value) pairs.
    fn listed(ui: &Integrations, host: &Host) -> Vec<(String, String)> {
        ui.page(host).rows.into_iter().map(|r| (r.label, r.value)).collect()
    }

    fn with_device() -> (Host, Fakes, Integrations) {
        let (mut host, fakes, mut ui) = setup();
        tap(&mut ui, &mut host, manage_row());
        tap(&mut ui, &mut host, add_row());
        tap(&mut ui, &mut host, "Device");
        (host, fakes, ui)
    }

    #[tokio::test]
    async fn a_device_by_itself_can_be_volume_inputs_and_power_beside_the_media_players() {
        let (mut host, _fakes, mut ui) = with_device();
        ui.open();
        tap(&mut ui, &mut host, "Global control");
        for (row, role) in [("Volume", Role::Volume), ("Inputs", Role::Source), ("Power", Role::Power)] {
            assert!(matches!(tap(&mut ui, &mut host, row), Effect::Load { .. }));
            ui.targets_loaded("fake-global", TargetKind::MediaPlayer, vec![Target { id: "media_player.a".into(), name: "Receiver".into() }, Target { id: "media_player.b".into(), name: "Speaker".into() }]);
            assert_eq!(labels(&ui.page(&host)), ["None", "Receiver", "Speaker", "Device"], "{row}");
            tap(&mut ui, &mut host, "Device");
            assert_eq!(host.modules().binding(role), Some(&Binding { driver: FAKE_DEVICE.id.into(), target: FAKE_DEVICE.id.into() }));
            assert!(host.bound(role), "{row}");
        }
        assert_eq!(ui.page(&host).rows[0].value, "Device");
        tap(&mut ui, &mut host, "Volume");
        ui.targets_loaded("fake-global", TargetKind::MediaPlayer, vec![Target { id: "media_player.b".into(), name: "Speaker".into() }]);
        tap(&mut ui, &mut host, "Speaker");
        assert_eq!(host.modules().global.volume.as_ref().map(|b| b.target.as_str()), Some("media_player.b"), "the rows above still pick a player");
    }

    #[tokio::test]
    async fn there_can_be_several_of_a_device_each_by_its_own_name() {
        let (mut host, _fakes, mut ui) = with_device();
        assert_eq!(ui.page(&host).title, "Device");
        tap(&mut ui, &mut host, "Name");
        type_text(&mut ui, &mut host, "TV");
        ui.back();
        tap(&mut ui, &mut host, add_row());
        tap(&mut ui, &mut host, "Device");
        ui.back();
        assert_eq!(host.modules().drivers.keys().collect::<Vec<_>>(), ["fake-device", "fake-device-2", "fake-global"]);
        assert_eq!(&labels(&ui.page(&host))[..3], ["TV", "Device", "Fake"]);
        tap(&mut ui, &mut host, "Device");
        tap(&mut ui, &mut host, "Remove Device");
        tap(&mut ui, &mut host, "Remove Device");
        assert_eq!(host.statuses().iter().map(|(_, name, _)| name.as_str()).collect::<Vec<_>>(), ["TV", "Fake"], "only that one is gone");
    }

    #[tokio::test]
    async fn a_key_is_learned_tried_learned_again_and_forgotten() {
        let (mut host, fakes, mut ui) = with_device();
        let learn = |ui: &mut Integrations, host: &mut Host, heard: Result<&str, &str>| {
            assert!(ui.page(host).waiting.is_some() && ui.page(host).rows.is_empty(), "it waits for the key");
            let Effect::Apply(m) = ui.key_learned(heard.map(str::to_string).map_err(str::to_string), host) else { return };
            host.apply(m);
        };
        assert_eq!(ui.page(&host).rows[1].value, "None");
        tap(&mut ui, &mut host, "Keys");
        assert_eq!(labels(&ui.page(&host)), ["Up", "Down", "Add input", "Add a key"]);
        assert_eq!(ui.page(&host).rows.iter().map(|r| r.head).collect::<Vec<_>>(), ["Arrows", "", "Inputs", "More keys"]);

        assert_eq!(tap(&mut ui, &mut host, "Up"), Effect::Learn { driver: "fake-device".into() }, "a key without a code is learned at once");
        learn(&mut ui, &mut host, Err("Nothing was heard"));
        assert_eq!((labels(&ui.page(&host)), ui.page(&host).rows[0].detail.as_str()), (vec!["Try again"], "Nothing was heard"));
        tap(&mut ui, &mut host, "Try again");
        learn(&mut ui, &mut host, Ok("HEX:1"));
        assert_eq!(ui.page(&host).waiting, None);
        assert_eq!(listed(&ui, &host), [("Next key", "Down"), ("Try it", ""), ("Learn again", ""), ("Forget", "")].map(|(a, b)| (a.into(), b.into())));
        assert_eq!(tap(&mut ui, &mut host, "Try it"), Effect::Try { driver: "fake-device".into(), key: "up".into() });
        ui.key_tried(Err("The dock is not there".into()));
        assert_eq!((ui.page(&host).rows[0].label.as_str(), ui.page(&host).rows[0].warn), ("Try it", true));
        ui.key_tried(Ok(()));
        assert!(!ui.page(&host).rows[0].warn);

        tap(&mut ui, &mut host, "Learn again");
        learn(&mut ui, &mut host, Err("Nothing was heard"));
        assert_eq!(host.modules().drivers["fake-device"].code("up"), Some("HEX:1"), "the old code stays until there is a new one");
        tap(&mut ui, &mut host, "Try again");
        learn(&mut ui, &mut host, Ok("HEX:2"));
        assert_eq!(host.modules().drivers["fake-device"].code("up"), Some("HEX:2"));

        assert_eq!(tap(&mut ui, &mut host, "Next key"), Effect::Learn { driver: "fake-device".into() });
        assert_eq!(ui.page(&host).title, "Down");
        assert_eq!(ui.back(), Effect::GiveUp, "leaving ends the lesson");
        assert_eq!((listed(&ui, &host)[0].1.as_str(), ui.page(&host).focus), ("Learned", 1));
        tap(&mut ui, &mut host, "Up");
        tap(&mut ui, &mut host, "Forget");
        assert_eq!(host.modules().drivers["fake-device"].taught().count(), 0);
        assert_eq!(fakes.started("fake-device"), 4, "one start, and one for each change of a code");
    }

    #[tokio::test]
    async fn inputs_and_keys_of_ones_own_are_learned_under_their_names() {
        let (mut host, _fakes, mut ui) = with_device();
        tap(&mut ui, &mut host, "Keys");
        for (add, name) in [("Add input", "HDMI 1"), ("Add a key", "Zoom")] {
            assert!(matches!(tap(&mut ui, &mut host, add), Effect::Text { title, .. } if title == add));
            assert_eq!(type_text(&mut ui, &mut host, name), Effect::Learn { driver: "fake-device".into() });
            assert_eq!(ui.page(&host).title, name);
            let Effect::Apply(m) = ui.key_learned(Ok("HEX:7".into()), &host) else { panic!("kept") };
            host.apply(m);
            assert_eq!(labels(&ui.page(&host)), ["Try it", "Learn again", "Forget"], "one of one's own is followed by none");
            ui.back();
        }
        assert_eq!(labels(&ui.page(&host)), ["Up", "Down", "HDMI 1", "Add input", "Zoom", "Add a key"]);
        assert_eq!(ui.page(&host).rows.iter().map(|r| r.head).collect::<Vec<_>>(), ["Arrows", "", "Inputs", "", "More keys", ""]);
        assert_eq!(host.modules().drivers["fake-device"].taught().collect::<Vec<_>>(), ["input.HDMI 1", "key.Zoom"]);
        tap(&mut ui, &mut host, "Add input");
        assert_eq!(type_text(&mut ui, &mut host, " HDMI 1 "), Effect::Stay, "a name there is already opens that key");
        assert_eq!(labels(&ui.page(&host)), ["Try it", "Learn again", "Forget"]);
    }

    #[tokio::test]
    async fn a_held_key_picks_from_every_driver_that_lists_something() {
        let (mut host, _fakes, mut ui) = with_device();
        ui.open();
        tap(&mut ui, &mut host, "Global control");
        tap(&mut ui, &mut host, key_actions());
        ui.pick(0, &host);
        let rows = ui.page(&host).rows;
        assert_eq!(rows.iter().map(|r| (r.label.as_str(), r.detail.as_str())).collect::<Vec<_>>(), [("Send a command", "Device"), ("Run a script", "Fake"), ("Press a button", "Fake"), ("Activate a scene", "Fake")]);
        assert_eq!(tap(&mut ui, &mut host, "Send a command"), Effect::Load { driver: "fake-device".into(), kind: TargetKind::Command });
        ui.targets_loaded("fake-device", TargetKind::Command, vec![Target { id: "command.zoom".into(), name: "Zoom".into() }]);
        tap(&mut ui, &mut host, "Zoom");
        let rows = ui.page(&host).rows;
        assert_eq!((rows[0].label.as_str(), rows[0].value.as_str(), rows[0].detail.as_str()), ("Sends", "Zoom", "Device"));
        ui.back();
        assert_eq!(ui.page(&host).rows[0].detail, "Sends a command to Device");
    }
}
