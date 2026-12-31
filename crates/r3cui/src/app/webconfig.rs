//! What the web configurator shows and changes (`docs/configurator.md`): every integration's form laid out from its
//! `Spec`, global control and the inputs, as JSON; and the changes a browser asks for, as a new `Modules`. Pure: the
//! session answers the server with these.

use crate::app::global::own_mark;
use crate::app::backgrounds::{self, Shading};
use crate::app::icons;
use crate::app::kept;
use crate::app::logos::{self, Picture};
use crate::app::swatch::{self, SWATCHES};
use crate::app::integrations::{actions, add_one, addable, global_driver, name_of, pins_apps, providers, role_kind, set_field, short, slot_drivers, spec_of, GLOBAL_ROLES};
use host::config::{Background, Binding, Modules, Role, Slot, NOTHING};
use host::known::KnownTargets;
use host::pages::TILES_AT_MOST;
use host::{Host, OwnPage, OwnTile, Pin};
use r3cui_sdk::api::{Driver, FieldKind, Health, Paired, Pairing, Target, TargetKind, Targets};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::sync::Arc;

/// What the server asks of the session, which holds the drivers.
#[derive(Debug)]
pub(crate) enum Call {
    Config,
    Add(String),
    Update(String, Map<String, Value>),
    Remove(String),
    Bind(RoleName, Option<String>, String),
    /// The apps pinned for a box, in their order.
    Apps(String, Vec<Pin>),
    /// A new page of the user's own, by its name.
    AddPage(String),
    /// What such a page is from here on.
    Page(OwnPage),
    /// Its place among the others.
    MovePage(String, usize),
    RemovePage(String),
    /// Does what this button is for.
    Try(OwnTile),
    Input(String, InputPatch),
    AddInput(NewInput),
    RemoveInput(String),
    /// A picture uploaded for an input, which wears it from here on, and the name of its file.
    AddLogo { input: String, file: String, picture: Picture },
    RemoveLogo(String),
    /// A picture uploaded to go behind pages.
    AddBackground { file: String, set: BackgroundPatch, picture: backgrounds::Picture },
    Background(String, BackgroundPatch),
    RemoveBackground(String),
    Paired(String, Paired),
    /// The driver itself, to ask for its targets or to pair, which take a while.
    Driver(String),
    /// What a field of a driver can point at.
    Ask(String, TargetKind),
    /// What a driver answered for its targets, kept for the remote's own pickers.
    Targets { driver: String, kind: TargetKind, targets: Vec<Target> },
}

pub(crate) enum Answer {
    Config(Box<Config>),
    Driver(Arc<dyn Driver>),
    Asked(Targets<'static>),
    Done,
    Failed(String),
}

/// Answers `call`: a change is returned to apply, then the config as it stands after it.
pub(crate) fn change(host: &Host, call: &Call) -> Option<Result<Modules, String>> {
    Some(match call {
        Call::Add(kind) => add(host, kind),
        Call::Update(id, fields) => update(host, id, fields),
        Call::Remove(id) => remove(host, id),
        Call::Bind(role, driver, target) => bind(host, *role, driver.clone(), target.clone()),
        Call::Apps(id, pins) => apps(host, id, pins.clone()),
        Call::AddPage(name) => pages(host, |m| m.add_page(name).is_some(), "Give the page a name. There can be twelve of them."),
        Call::Page(page) if page.tiles.len() > TILES_AT_MOST => Err(format!("A page has room for {TILES_AT_MOST} buttons.")),
        Call::Page(page) => pages(host, |m| m.change_page(page.clone()), NO_PAGE),
        Call::MovePage(id, to) => pages(host, |m| m.move_page(id, *to), NO_PAGE),
        Call::RemovePage(id) => pages(host, |m| m.remove_page(id), NO_PAGE),
        Call::Input(id, patch) => input(host, id, patch),
        Call::AddInput(new) => add_input(host, new),
        Call::RemoveInput(id) => remove_input(host, id),
        Call::AddLogo { input, file, picture } => add_logo(host, input, file, picture),
        Call::RemoveLogo(id) => remove_logo(host, id),
        Call::AddBackground { file, set, picture } => add_background(host, file, set, picture),
        Call::Background(id, patch) => background(host, id, patch),
        Call::RemoveBackground(id) => remove_background(host, id),
        Call::Paired(id, fields) => paired(host, id, fields.clone()),
        Call::Config | Call::Driver(_) | Call::Ask(..) | Call::Targets { .. } | Call::Try(_) => return None,
    })
}

#[derive(Debug, Serialize)]
pub(crate) struct Config {
    remote: Remote,
    integrations: Vec<Integration>,
    addable: Vec<Kind>,
    global: Global,
    inputs: Vec<InputView>,
    /// The user's own pages, and what their buttons can be for beside the inputs: apps and commands, by who has them, and lamps.
    pages: Vec<OwnPage>,
    actions: Vec<ActionView>,
    lamps: Vec<Target>,
    /// What an input about to be made can have in its slots; the ones made have their own lists.
    new_input: NewInputChoices,
    /// The marks and colours an input can be given, as the remote's own pickers offer them.
    marks: Vec<MarkSection>,
    swatches: Vec<SwatchView>,
    backgrounds: BackgroundsView,
}

#[derive(Debug, Serialize)]
struct ActionView {
    driver: String,
    name: String,
    kind: TargetKind,
}

fn hex((r, g, b): (u8, u8, u8)) -> String {
    format!("#{r:02X}{g:02X}{b:02X}")
}

/// How an app is shown while its icon is not known: its mark, if it has one, and whether there is a logo with its name written out.
#[derive(Debug, Serialize)]
pub(crate) struct AppLook {
    name: &'static str,
    path: &'static str,
    /// The mark's, as `#RRGGBB`.
    colour: String,
    logo: bool,
}

pub(crate) fn app_looks(dir: &std::path::Path) -> Vec<AppLook> {
    let look = |name| {
        let mark = marks::app(name);
        AppLook { name, path: mark.map_or("", |m| m.path), colour: hex(mark.map_or((255, 255, 255), |m| m.rgb)), logo: app_logo(dir, name).is_some() }
    };
    marks::app_names().map(look).collect()
}

/// The logo with the name written out, and what kind of file it is.
pub(crate) fn app_logo(dir: &std::path::Path, app: &str) -> Option<(&'static str, Vec<u8>)> {
    let fetched = || Some(("image/png", icons::kept(dir, &icons::wide_name(app)?)?));
    marks::wordmark(app).map(|svg| ("image/svg+xml", svg.to_vec())).or_else(fetched)
}

#[derive(Debug, Serialize)]
struct MarkSection {
    name: &'static str,
    marks: Vec<MarkView>,
}

fn mark_sections(m: &Modules) -> Vec<MarkSection> {
    let mut sections: Vec<MarkSection> = Vec::new();
    for (name, mark) in m.marks() {
        if sections.last().is_none_or(|s| s.name != name) {
            sections.push(MarkSection { name, marks: Vec::new() });
        }
        let view = MarkView { id: mark.id, name: mark.label(), path: mark.path };
        sections.last_mut().expect("just added").marks.push(view);
    }
    sections
}

#[derive(Debug, Serialize)]
struct MarkView {
    id: &'static str,
    name: &'static str,
    path: &'static str,
}

#[derive(Debug, Serialize)]
struct SwatchView {
    id: &'static str,
    name: &'static str,
    /// `#RRGGBB`.
    hex: String,
}

/// The pictures the user uploaded to go behind pages, and which pages there are.
#[derive(Debug, Serialize)]
struct BackgroundsView {
    /// What a picture is cut to: the remote's screen, in pixels.
    screen: (u32, u32),
    pages: Vec<PageView>,
    pictures: Vec<Background>,
}

#[derive(Debug, Serialize)]
struct PageView {
    id: &'static str,
    name: &'static str,
    #[serde(flatten)]
    shading: Shading,
}

fn backgrounds_view(host: &Host) -> BackgroundsView {
    use crate::BackgroundOf::{Apps, Home, Inputs, Library, Menus, Playing};
    let name = |of| match of {
        Home => "Home screen",
        Playing => "Now Playing",
        Apps => "Apps",
        Library => "Library",
        Inputs if host.has_activities() => "Activities",
        Inputs => "Inputs",
        Menus => "Menus",
    };
    BackgroundsView {
        screen: crate::remote::model::get().screen(),
        pages: backgrounds::PAGES.into_iter().map(|of| PageView { id: backgrounds::page_id(of), name: name(of), shading: backgrounds::shading(of) }).collect(),
        pictures: host.modules().backgrounds.clone(),
    }
}

/// What a browser may change about a background; what it leaves out stays.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct BackgroundPatch {
    pub(crate) darker: Option<i8>,
    /// All the pages it is to be behind.
    pub(crate) pages: Option<Vec<String>>,
}

#[derive(Debug, Serialize)]
struct NewInputChoices {
    remote_choices: Vec<Choice>,
    ui_choices: Vec<Choice>,
}

#[derive(Debug, Serialize)]
struct Remote {
    model: &'static str,
    version: String,
}

#[derive(Debug, Serialize)]
struct Integration {
    id: String,
    kind: String,
    name: String,
    icon: &'static str,
    status: StatusView,
    fields: Vec<FieldView>,
    pairing: Option<PairingView>,
    /// How many keys it has learned; none for one that knows its own.
    learned: Option<usize>,
    /// The apps pinned for it, in their order; `null` for what has none to pin.
    apps: Option<Vec<Pin>>,
}

#[derive(Debug, Serialize)]
struct StatusView {
    health: &'static str,
    text: String,
}

#[derive(Debug, Serialize)]
struct FieldView {
    key: &'static str,
    label: &'static str,
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    target_kind: Option<TargetKind>,
    required: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    value_name: Option<Option<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    set: Option<bool>,
}

#[derive(Debug, Serialize)]
struct PairingView {
    /// How long the code is that the device shows; none when the browser shows the code.
    #[serde(skip_serializing_if = "Option::is_none")]
    code_len: Option<usize>,
}

#[derive(Debug, Serialize)]
struct Kind {
    kind: &'static str,
    name: String,
    icon: &'static str,
}

#[derive(Debug, Serialize)]
struct Global {
    driver: Option<String>,
    roles: Vec<RoleView>,
}

#[derive(Debug, Serialize)]
struct RoleView {
    role: RoleName,
    label: &'static str,
    target_kind: TargetKind,
    bound: Option<Bound>,
    providers: Vec<Choice>,
}

#[derive(Debug, Serialize)]
struct Bound {
    driver: String,
    target: String,
    name: String,
}

#[derive(Debug, Serialize)]
struct Choice {
    driver: String,
    name: String,
}

#[derive(Debug, Serialize)]
struct InputView {
    id: String,
    name: String,
    hidden: bool,
    /// Made by hand: it can be deleted, which an input the Inputs device lists cannot.
    custom: bool,
    /// This and `ui`: `null` while it is left to r3cui, empty for nothing.
    remote: Option<String>,
    ui: Option<String>,
    /// The Inputs device, by name, when the input brings its own buttons.
    own_keys: Option<String>,
    /// What has its buttons and its screen while they are left to r3cui, by name; `null` for nothing.
    own_remote: Option<String>,
    own_screen: Option<String>,
    /// The ids of the mark and colour it was given; `null` for the ones it has by itself.
    icon: Option<String>,
    colour: Option<String>,
    /// The mark it has when given none, as SVG path data.
    own_mark: &'static str,
    remote_choices: Vec<Choice>,
    ui_choices: Vec<Choice>,
}

/// A global role as the API names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RoleName {
    Volume,
    Source,
    Power,
    Voice,
}

impl RoleName {
    fn of(role: Role) -> Self {
        match role {
            Role::Volume => Self::Volume,
            Role::Source => Self::Source,
            Role::Power => Self::Power,
            Role::Voice => Self::Voice,
        }
    }

    fn role(self) -> Role {
        match self {
            Self::Volume => Role::Volume,
            Self::Source => Role::Source,
            Self::Power => Role::Power,
            Self::Voice => Role::Voice,
        }
    }

    pub(crate) fn parse(text: &str) -> Option<Self> {
        serde_json::from_value(Value::String(text.to_string())).ok()
    }
}

/// What a browser may change about an input; what it leaves out stays.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct InputPatch {
    name: Option<String>,
    hidden: Option<bool>,
    #[serde(default, deserialize_with = "some")]
    remote: Option<Option<String>>,
    #[serde(default, deserialize_with = "some")]
    ui: Option<Option<String>>,
    #[serde(default, deserialize_with = "some")]
    icon: Option<Option<String>>,
    #[serde(default, deserialize_with = "some")]
    colour: Option<Option<String>>,
}

/// An input to make by hand.
#[derive(Debug, Default, Deserialize)]
pub(crate) struct NewInput {
    name: String,
    #[serde(default)]
    remote: Option<String>,
    #[serde(default)]
    ui: Option<String>,
}

/// Tells a field given as `null` (clear it) from one left out (leave it).
fn some<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Option<String>>, D::Error> {
    Option::<String>::deserialize(d).map(Some)
}

fn health(h: Health) -> &'static str {
    match h {
        Health::Up => "up",
        Health::Connecting => "connecting",
        Health::Down => "down",
        Health::NotSetUp => "not_set_up",
        Health::NotPaired => "not_paired",
    }
}

fn kind_name(kind: FieldKind) -> &'static str {
    match kind {
        FieldKind::Text => "text",
        FieldKind::Url => "url",
        FieldKind::Email => "email",
        FieldKind::Port => "port",
        FieldKind::Secret => "secret",
        FieldKind::Credential => "credential",
        FieldKind::Target(_) => "target",
        FieldKind::AllBut(_) => "all_but",
        FieldKind::Toggle => "toggle",
    }
}

const ROLE_LABELS: [(Role, &str); 4] = [(Role::Volume, "Volume"), (Role::Source, "Inputs"), (Role::Power, "Power"), (Role::Voice, "Voice")];

fn role_label(role: Role) -> &'static str {
    ROLE_LABELS.iter().find(|(r, _)| *r == role).map_or("", |(_, l)| l)
}

fn binding(m: &Modules, role: Role) -> Option<&Binding> {
    match role {
        Role::Volume => m.global.volume.as_ref(),
        Role::Source => m.global.source.as_ref(),
        Role::Power => m.global.power.as_ref(),
        Role::Voice => m.global.voice.as_ref(),
    }
}

pub(crate) fn config(host: &Host, known: &KnownTargets, version: &str) -> Config {
    let m = host.modules();
    let statuses = host.statuses();
    let integrations = m
        .drivers
        .iter()
        .map(|(id, entry)| {
            let spec = spec_of(host, id);
            let status = statuses.iter().find(|(s, ..)| s == id).map(|(_, _, s)| s.clone());
            let fields = spec
                .into_iter()
                .flat_map(|s| s.visible_fields())
                .map(|f| {
                    let mut view = FieldView { key: f.key, label: f.label, kind: kind_name(f.kind), target_kind: None, required: f.required, value: None, value_name: None, set: None };
                    match f.kind {
                        FieldKind::Secret => view.set = Some(entry.text(f.key).is_some()),
                        FieldKind::Toggle => view.value = Some(Value::Bool(entry.flag(f.key))),
                        FieldKind::AllBut(kind) => {
                            view.target_kind = Some(kind);
                            view.value = Some(Value::String(entry.ids(f.key).join(",")));
                        }
                        FieldKind::Target(kind) => {
                            let value = entry.text(f.key);
                            view.target_kind = Some(kind);
                            view.value_name = Some(value.as_deref().and_then(|v| known.name(id, v)).map(str::to_string));
                            view.value = Some(value.map_or(Value::Null, Value::String));
                        }
                        _ => view.value = Some(entry.text(f.key).map_or(Value::Null, Value::String)),
                    }
                    view
                })
                .collect();
            Integration {
                id: id.clone(),
                kind: entry.kind.clone(),
                name: name_of(host, id),
                icon: spec.map_or("", |s| s.icon),
                status: status.map_or(StatusView { health: health(Health::NotSetUp), text: "Unknown type".into() }, |s| StatusView { health: health(s.health), text: s.word().to_string() }),
                fields,
                learned: spec.and_then(|s| s.taught.as_ref()).map(|_| entry.taught().count()),
                apps: pins_apps(host, id).then(|| m.pins(id).to_vec()),
                pairing: spec.and_then(|s| s.pairing).map(|p| PairingView {
                    code_len: match p {
                        Pairing::Typed { code_len } => Some(code_len),
                        Pairing::Shown => None,
                    },
                }),
            }
        })
        .collect();
    let choices = |ids: Vec<String>| ids.into_iter().map(|d| Choice { name: name_of(host, &d), driver: d }).collect::<Vec<_>>();
    let global_id = global_driver(host);
    let roles = GLOBAL_ROLES
        .iter()
        .map(|&role| RoleView {
            role: RoleName::of(role),
            label: role_label(role),
            target_kind: role_kind(role),
            bound: binding(m, role).map(|b| {
                let name = if global_id.as_deref() == Some(b.driver.as_str()) { known.name(&b.driver, &b.target).map_or_else(|| short(&b.target), str::to_string) } else { name_of(host, &b.driver) };
                Bound { driver: b.driver.clone(), target: b.target.clone(), name }
            }),
            providers: choices(providers(host, role)),
        })
        .collect();
    let inputs = host
        .inputs()
        .into_iter()
        .map(|i| {
            let own = host.own_keys(&i).map(str::to_string);
            let remotes = slot_drivers(host, Slot::Remote).into_iter().filter(|d| own.as_ref() != Some(d)).collect();
            InputView {
                own_mark: own_mark(host, &i),
                own_keys: own.as_ref().map(|d| name_of(host, d)),
                own_remote: host.own_remote(&i).map(|d| name_of(host, &d)),
                own_screen: host.own_screen(&i).map(|d| name_of(host, &d)),
                remote: i.keys,
                id: i.id,
                name: i.name,
                hidden: i.hidden,
                custom: i.custom,
                ui: i.screen,
                icon: i.icon,
                colour: i.colour,
                remote_choices: choices(remotes),
                ui_choices: choices(slot_drivers(host, Slot::Ui)),
            }
        })
        .collect();
    Config {
        remote: Remote { model: crate::remote::model::get().name(), version: version.to_string() },
        integrations,
        addable: addable(host).map(|s| Kind { kind: s.id, name: s.title(), icon: s.icon }).collect(),
        global: Global { driver: global_id, roles },
        inputs,
        pages: m.pages.clone(),
        actions: actions(host).into_iter().map(|(driver, kind)| ActionView { name: name_of(host, &driver), driver, kind }).collect(),
        lamps: host.lights().into_iter().flatten().map(|l| Target { id: l.id, name: l.name }).collect(),
        new_input: NewInputChoices { remote_choices: choices(slot_drivers(host, Slot::Remote)), ui_choices: choices(slot_drivers(host, Slot::Ui)) },
        marks: mark_sections(m),
        backgrounds: backgrounds_view(host),
        swatches: SWATCHES.iter().map(|s| SwatchView { id: s.id, name: s.name(), hex: hex(s.rgb) }).collect(),
    }
}

pub(crate) fn add(host: &Host, kind: &str) -> Result<Modules, String> {
    let spec = addable(host).find(|s| s.id == kind).ok_or_else(|| format!("{kind} cannot be added: it is unknown or already set up"))?;
    let mut m = host.modules().clone();
    add_one(&mut m, host, spec);
    Ok(m)
}

pub(crate) fn remove(host: &Host, id: &str) -> Result<Modules, String> {
    known_driver(host, id)?;
    let mut m = host.modules().clone();
    m.remove_driver(id);
    Ok(m)
}

/// Sets the fields given; a secret left out stays, credentials are not the browser's to set.
pub(crate) fn update(host: &Host, id: &str, fields: &Map<String, Value>) -> Result<Modules, String> {
    let spec = known_driver(host, id)?;
    let mut m = host.modules().clone();
    for (key, value) in fields {
        let field = spec.field(key).filter(|f| f.kind != FieldKind::Credential).ok_or_else(|| format!("{} has no field {key}", spec.name))?;
        match (field.kind, value) {
            (FieldKind::Toggle, Value::Bool(on)) => m.set_flag(id, field, *on),
            (FieldKind::Toggle, _) => return Err(format!("{} is on or off", field.label)),
            (_, Value::Null) => m.set_field(id, field, ""),
            (FieldKind::Port, Value::Number(n)) => m.set_field(id, field, &n.to_string()),
            (FieldKind::Port, Value::String(s)) if !s.trim().is_empty() && s.trim().parse::<u16>().is_err() => return Err(format!("{} is a port: a number up to 65535", field.label)),
            (_, Value::String(s)) => m.set_field(id, field, s),
            _ => return Err(format!("{} takes text", field.label)),
        }
    }
    Ok(m)
}

pub(crate) fn bind(host: &Host, role: RoleName, driver: Option<String>, target: String) -> Result<Modules, String> {
    let role = role.role();
    let binding = match driver {
        None => None,
        Some(d) if global_driver(host).as_deref() == Some(d.as_str()) => Some(Binding { driver: d, target }),
        Some(d) if providers(host, role).contains(&d) => Some(Binding { target: d.clone(), driver: d }),
        Some(d) => return Err(format!("{} cannot answer {}", name_of(host, &d), role_label(role))),
    };
    let mut m = host.modules().clone();
    m.bind(role, binding);
    Ok(m)
}

fn apps(host: &Host, id: &str, pins: Vec<Pin>) -> Result<Modules, String> {
    known_driver(host, id)?;
    if !pins_apps(host, id) {
        return Err(format!("{} has no apps to pin", name_of(host, id)));
    }
    let mut m = host.modules().clone();
    m.set_pins(id, pins);
    Ok(m)
}

pub(crate) fn input(host: &Host, id: &str, patch: &InputPatch) -> Result<Modules, String> {
    if !host.inputs().iter().any(|i| i.id == id) {
        return Err(format!("There is no input {id}"));
    }
    let mut m = host.modules().clone();
    if let Some(name) = &patch.name {
        m.rename(id, name);
    }
    if let Some(hidden) = patch.hidden {
        m.set_hidden(id, hidden);
    }
    for (slot, wanted) in [(Slot::Remote, &patch.remote), (Slot::Ui, &patch.ui)] {
        if let Some(driver) = wanted {
            can_fill(host, slot, driver.as_deref())?;
            m.set_slot(id, slot, driver.clone());
        }
    }
    if let Some(icon) = &patch.icon {
        if icon.as_deref().is_some_and(|i| m.mark(i).is_none()) {
            return Err("There is no such icon".into());
        }
        m.set_icon(id, icon.clone());
    }
    if let Some(colour) = &patch.colour {
        if colour.as_deref().is_some_and(|c| swatch::by_id(c).is_none()) {
            return Err("There is no such colour".into());
        }
        m.set_colour(id, colour.clone());
    }
    Ok(m)
}

fn add_logo(host: &Host, input: &str, file: &str, picture: &Picture) -> Result<Modules, String> {
    if !host.inputs().iter().any(|i| i.id == input) {
        return Err(format!("There is no input {input}"));
    }
    let mut m = host.modules().clone();
    if m.logos.len() >= logos::MOST && m.logos.iter().all(|l| l.id != picture.id) {
        return Err(format!("The remote keeps {} logos. Delete one first.", logos::MOST));
    }
    m.add_logo(&picture.id, &kept::named(file, "Logo"));
    m.set_icon(input, Some(picture.id.clone()));
    Ok(m)
}

fn remove_logo(host: &Host, id: &str) -> Result<Modules, String> {
    let mut m = host.modules().clone();
    if m.remove_logo(id) { Ok(m) } else { Err("There is no such logo".into()) }
}

/// `b` with what is to be changed about it.
fn set(mut b: Background, patch: &BackgroundPatch) -> Result<Background, String> {
    if let Some(darker) = patch.darker {
        if !(-100..=100).contains(&darker) {
            return Err("It can be 100 percent darker or lighter at most".into());
        }
        b.darker = darker;
    }
    if let Some(pages) = &patch.pages {
        if let Some(unknown) = pages.iter().find(|p| !backgrounds::is_page(p)) {
            return Err(format!("There is no page {unknown}"));
        }
        // In the order they are offered in, and each once.
        b.pages = backgrounds::PAGES.into_iter().map(backgrounds::page_id).filter(|id| pages.iter().any(|p| p == id)).map(str::to_string).collect();
    }
    Ok(b)
}

fn add_background(host: &Host, file: &str, patch: &BackgroundPatch, picture: &backgrounds::Picture) -> Result<Modules, String> {
    let mut m = host.modules().clone();
    if m.backgrounds.len() >= backgrounds::MOST && m.backgrounds.iter().all(|b| b.id != picture.id) {
        return Err(format!("The remote keeps {} pictures. Delete one first.", backgrounds::MOST));
    }
    m.add_background(set(Background { id: picture.id.clone(), name: kept::named(file, backgrounds::UNNAMED), ..Default::default() }, patch)?);
    Ok(m)
}

fn background(host: &Host, id: &str, patch: &BackgroundPatch) -> Result<Modules, String> {
    let mut m = host.modules().clone();
    let b = m.backgrounds.iter().find(|b| b.id == id).cloned().ok_or("There is no such picture")?;
    m.change_background(set(b, patch)?);
    Ok(m)
}

const NO_PAGE: &str = "There is no such page any more";

/// The setup with a page changed by `how`, which says whether it could be.
fn pages(host: &Host, how: impl FnOnce(&mut Modules) -> bool, why_not: &str) -> Result<Modules, String> {
    let mut m = host.modules().clone();
    if how(&mut m) { Ok(m) } else { Err(why_not.into()) }
}

fn remove_background(host: &Host, id: &str) -> Result<Modules, String> {
    let mut m = host.modules().clone();
    if m.remove_background(id) { Ok(m) } else { Err("There is no such picture".into()) }
}

fn can_fill(host: &Host, slot: Slot, driver: Option<&str>) -> Result<(), String> {
    match driver.filter(|d| *d != NOTHING && !slot_drivers(host, slot).iter().any(|s| s == d)) {
        Some(d) => Err(format!("{} cannot fill that slot", name_of(host, d))),
        None => Ok(()),
    }
}

pub(crate) fn add_input(host: &Host, new: &NewInput) -> Result<Modules, String> {
    can_fill(host, Slot::Remote, new.remote.as_deref())?;
    can_fill(host, Slot::Ui, new.ui.as_deref())?;
    let mut m = host.modules().clone();
    m.add_input(&new.name, new.remote.clone(), new.ui.clone()).ok_or("Give the input a name")?;
    Ok(m)
}

pub(crate) fn remove_input(host: &Host, id: &str) -> Result<Modules, String> {
    let mut m = host.modules().clone();
    if m.remove_input(id) {
        return Ok(m);
    }
    match host.inputs().into_iter().find(|i| i.id == id) {
        Some(i) => Err(format!("{} comes from the Inputs device: hide it instead", i.name)),
        None => Err(format!("There is no input {id}")),
    }
}

/// Stores what a pairing wrote.
pub(crate) fn paired(host: &Host, id: &str, fields: Paired) -> Result<Modules, String> {
    known_driver(host, id)?;
    let mut m = host.modules().clone();
    for (key, value) in fields {
        set_field(&mut m, host, id, key, &value);
    }
    Ok(m)
}

fn known_driver(host: &Host, id: &str) -> Result<&'static r3cui_sdk::api::Spec, String> {
    spec_of(host, id).ok_or_else(|| format!("There is no integration {id}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use host::testing::{Fakes, FAKE_HOST, FAKE_PAIRABLE_CREDENTIAL};
    use serde_json::json;

    fn host() -> (Host, Fakes) {
        let fakes = Fakes::default();
        let mut m = Modules::default();
        m.add_driver("fake-global", Default::default());
        m.add_driver("fake-pairable", Default::default());
        (Host::new(fakes.registry(), m), fakes)
    }

    fn json_of(host: &Host) -> Value {
        serde_json::to_value(config(host, &KnownTargets::default(), "1.2.3")).unwrap()
    }

    #[tokio::test]
    async fn the_forms_are_laid_out_from_each_spec() {
        let (host, _fakes) = host();
        let c = json_of(&host);
        assert_eq!(c["remote"]["version"], "1.2.3");
        let pairable = c["integrations"].as_array().unwrap().iter().find(|i| i["id"] == "fake-pairable").unwrap();
        assert_eq!(pairable["fields"], json!([
            { "key": "host", "label": "Host", "kind": "text", "required": true, "value": null },
            { "key": "viewer", "label": "Now Playing shows", "kind": "target", "target_kind": "viewer", "required": false, "value": null, "value_name": null },
        ]), "credentials stay out");
        assert_eq!(pairable["pairing"], json!({ "code_len": 6 }));
        assert_eq!(c["addable"][0]["kind"], "fake-player");
        assert_eq!(c["global"]["driver"], "fake-global");
        assert_eq!(c["global"]["roles"][3], json!({ "role": "voice", "label": "Voice", "target_kind": "pipeline", "bound": null, "providers": [] }));
        assert_eq!(c["global"]["roles"][2]["providers"], json!([{ "driver": "fake-pairable", "name": "Pairable" }]));
    }

    #[tokio::test]
    async fn pages_are_made_changed_put_in_order_and_taken_away() {
        let (mut host, _fakes) = host();
        let mut does = |call: Call| {
            let answer = change(&host, &call).expect("it changes something");
            answer.map(|m| { host.apply(m); json_of(&host)["pages"].clone() })
        };
        does(Call::AddPage("Movie night".into())).unwrap();
        let both = does(Call::AddPage("Music".into())).unwrap();
        assert_eq!(both, json!([{ "id": "page-1", "name": "Movie night", "tiles": [] }, { "id": "page-2", "name": "Music", "tiles": [] }]));
        assert!(does(Call::AddPage(" ".into())).is_err());
        // As a browser sends it.
        let page: OwnPage = serde_json::from_value(json!({ "id": "page-1", "name": "Films", "inputs": ["custom-1"], "tiles": [{ "does": "run", "driver": "fake-pairable", "target": "app.films", "name": "Films", "size": "half", "colour": "red" }, { "does": "volume" }] })).unwrap();
        let changed = does(Call::Page(page.clone())).unwrap();
        assert_eq!((&changed[0]["name"], &changed[0]["tiles"][0]["size"], &changed[0]["tiles"][1]["does"]), (&json!("Films"), &json!("half"), &json!("volume")));
        let too_many = OwnPage { tiles: vec![page.tiles[1].clone(); TILES_AT_MOST + 1], ..page.clone() };
        assert_eq!(does(Call::Page(too_many)), Err("A page has room for 48 buttons.".into()), "and none is left out without a word");
        assert_eq!(does(Call::MovePage("page-2".into(), 0)).unwrap()[0]["name"], "Music");
        assert_eq!(does(Call::RemovePage("page-2".into())).unwrap().as_array().unwrap().len(), 1);
        for gone in [Call::Page(OwnPage { id: "page-2".into(), ..page }), Call::MovePage("page-2".into(), 0), Call::RemovePage("page-2".into())] {
            assert_eq!(does(gone), Err(NO_PAGE.into()));
        }
        assert!(json_of(&host)["actions"].as_array().unwrap().contains(&json!({ "driver": "fake-pairable", "name": "Pairable", "kind": "app" })));
    }

    #[test]
    fn an_app_has_its_logo_and_one_that_is_not_known_has_none() {
        let dir = std::env::temp_dir().join("r3cui-no-icons");
        let looks = app_looks(&dir);
        let of = |name: &str| looks.iter().find(|l| l.name == name).map(|l| (l.logo, !l.path.is_empty()));
        assert_eq!((of("Netflix"), of("Disney+"), of("ESPN"), of("Weatherbox")), (Some((true, true)), Some((true, false)), Some((false, false)), None), "one is fetched later");
        assert_eq!(app_logo(&dir, "netflix").map(|(kind, svg)| (kind, svg.is_empty())), Some(("image/svg+xml", false)));
        assert!(app_logo(&dir, "../../modules").is_none());
    }

    #[tokio::test]
    async fn fields_change_as_typed_and_credentials_are_not_the_browsers() {
        let (mut host, _fakes) = host();
        host.apply(update(&host, "fake-pairable", json!({ "host": " tv.local " }).as_object().unwrap()).unwrap());
        assert_eq!(host.modules().drivers["fake-pairable"].text(FAKE_HOST).as_deref(), Some("tv.local"));
        assert!(update(&host, "fake-pairable", json!({ FAKE_PAIRABLE_CREDENTIAL: "x" }).as_object().unwrap()).is_err());
        assert!(update(&host, "nobody", &Map::new()).is_err());
        host.apply(paired(&host, "fake-pairable", vec![(FAKE_PAIRABLE_CREDENTIAL, "secret".into())]).unwrap());
        assert_eq!(host.modules().drivers["fake-pairable"].text(FAKE_PAIRABLE_CREDENTIAL).as_deref(), Some("secret"));
    }

    #[tokio::test]
    async fn roles_bind_to_the_global_drivers_targets_or_a_power_provider() {
        let (mut host, _fakes) = host();
        host.apply(bind(&host, RoleName::Volume, Some("fake-global".into()), "media_player.amp".into()).unwrap());
        host.apply(bind(&host, RoleName::Power, Some("fake-pairable".into()), String::new()).unwrap());
        let m = host.modules();
        assert_eq!(m.global.volume, Some(Binding { driver: "fake-global".into(), target: "media_player.amp".into() }));
        assert_eq!(m.global.power, Some(Binding { driver: "fake-pairable".into(), target: "fake-pairable".into() }));
        assert!(bind(&host, RoleName::Volume, Some("fake-pairable".into()), "x".into()).is_err(), "not a global driver");
        assert_eq!(json_of(&host)["global"]["roles"][0]["bound"]["name"], "amp", "named as the remote names it");
        host.apply(bind(&host, RoleName::Volume, None, String::new()).unwrap());
        assert_eq!(host.modules().global.volume, None);
    }

    #[tokio::test]
    async fn a_boxs_apps_are_pinned_in_the_order_given() {
        let (mut host, _fakes) = host();
        let of = |host: &Host, id: &str| json_of(host)["integrations"].as_array().unwrap().iter().find(|i| i["id"] == id).unwrap()["apps"].clone();
        assert_eq!((of(&host, "fake-pairable"), of(&host, "fake-global")), (json!([]), Value::Null));
        let pins = json!([{ "target": "app.b", "name": "B" }, { "target": "app.a", "name": "A" }]);
        host.apply(apps(&host, "fake-pairable", serde_json::from_value(pins.clone()).unwrap()).unwrap());
        assert_eq!(of(&host, "fake-pairable"), pins);
        assert!(apps(&host, "fake-global", Vec::new()).is_err() && apps(&host, "nobody", Vec::new()).is_err());
    }

    #[tokio::test]
    async fn an_input_that_brings_its_own_buttons_says_whose_they_are() {
        use host::testing::FAKE_OWN_KEYS;
        let (mut host, fakes) = host();
        host.apply(add(&host, FAKE_OWN_KEYS.id).unwrap());
        host.apply(bind(&host, RoleName::Source, Some(FAKE_OWN_KEYS.id.into()), String::new()).unwrap());
        fakes.get(FAKE_OWN_KEYS.id).set_sources(r3cui_sdk::api::Sources { current: "Film".into(), list: vec!["Film".into()] });
        let film = |host: &Host| json_of(host)["inputs"].as_array().unwrap().iter().find(|i| i["id"] == "Film").unwrap().clone();
        assert_eq!((&film(&host)["remote"], &film(&host)["own_keys"]), (&Value::Null, &json!("Own keys")));
        let others: Vec<String> = film(&host)["remote_choices"].as_array().unwrap().iter().map(|c| c["driver"].as_str().unwrap().into()).collect();
        assert!(!others.is_empty() && !others.contains(&FAKE_OWN_KEYS.id.to_string()), "{others:?}");
        host.apply(input(&host, "Film", &InputPatch { remote: Some(Some(others[0].clone())), ..Default::default() }).unwrap());
        assert_eq!(film(&host)["remote"], json!(others[0]));
    }

    #[tokio::test]
    async fn adding_and_removing_an_integration() {
        let (mut host, _fakes) = host();
        host.apply(add(&host, "fake-player").unwrap());
        assert!(add(&host, "fake-player").is_err(), "one of each");
        assert_eq!(json_of(&host)["addable"].as_array().unwrap().iter().map(|k| &k["kind"]).collect::<Vec<_>>(), [&json!("fake-device"), &json!("fake-own-keys"), &json!("fake-app")], "but there can be several of a fake-device");
        host.apply(remove(&host, "fake-player").unwrap());
        assert!(!host.modules().drivers.contains_key("fake-player"));
        for id in ["fake-device", "fake-device-2"] {
            host.apply(add(&host, "fake-device").unwrap());
            assert!(host.modules().drivers.contains_key(id));
        }
        let mut m = host.modules().clone();
        m.set_code("fake-device", "up", Some("HEX:1"));
        host.apply(m);
        let learned: Vec<Value> = json_of(&host)["integrations"].as_array().unwrap().iter().map(|i| i["learned"].clone()).collect();
        assert_eq!(learned, [json!(1), json!(0), json!(null), json!(null)], "only of those that learn their keys, and never the codes");
        assert!(!json_of(&host).to_string().contains("HEX:1"));
        host.apply(bind(&host, RoleName::Volume, Some("fake-device-2".into()), String::new()).unwrap());
        assert_eq!(host.modules().global.volume, Some(Binding { driver: "fake-device-2".into(), target: "fake-device-2".into() }), "a device is volume by itself");
    }

    #[tokio::test]
    async fn inputs_are_made_by_hand_and_deleted_but_a_devices_are_only_hidden() {
        let (mut host, fakes) = host();
        host.apply(add(&host, "fake-player").unwrap());
        assert_eq!(json_of(&host)["inputs"], json!([]), "nothing made up");
        assert_eq!(json_of(&host)["new_input"]["remote_choices"], json!([{ "driver": "fake-pairable", "name": "Pairable" }, { "driver": "fake-player", "name": "Fake" }]), "what a new input's slots can hold");
        let new = |v: Value| serde_json::from_value::<NewInput>(v).unwrap();
        assert!(add_input(&host, &new(json!({ "name": "  " }))).is_err());
        assert!(add_input(&host, &new(json!({ "name": "Shield", "remote": "fake-global" }))).is_err(), "not a driver for that slot");
        host.apply(add_input(&host, &new(json!({ "name": " Shield ", "remote": "fake-player", "ui": null }))).unwrap());
        let inputs = json_of(&host)["inputs"].clone();
        let id = inputs[0]["id"].as_str().unwrap().to_string();
        assert_eq!((&inputs[0]["name"], &inputs[0]["custom"], &inputs[0]["remote"], &inputs[0]["ui"]), (&json!("Shield"), &json!(true), &json!("fake-player"), &json!(null)));
        assert_eq!(inputs[0]["own_screen"], json!("Fake"), "left to itself, its screen goes along with its buttons");
        let mut screen = |to: Value| {
            let patch: InputPatch = serde_json::from_value(json!({ "ui": to })).unwrap();
            host.apply(input(&host, &id, &patch).unwrap());
            (json_of(&host)["inputs"][0]["ui"].clone(), host.current(&id).unwrap().ui)
        };
        assert_eq!(screen(json!("")), (json!(""), None), "nothing at all");
        assert_eq!(screen(json!("fake-player")), (json!("fake-player"), Some("fake-player".into())));
        assert_eq!(screen(json!(null)), (json!(null), Some("fake-player".into())));

        let patch: InputPatch = serde_json::from_value(json!({ "name": "Shield TV", "hidden": true })).unwrap();
        host.apply(input(&host, &id, &patch).unwrap());
        assert_eq!(json_of(&host)["inputs"][0]["name"], "Shield TV");
        host.apply(remove_input(&host, &id).unwrap());
        assert_eq!(json_of(&host)["inputs"], json!([]));
        assert!(remove_input(&host, &id).is_err());

        let mut m = host.modules().clone();
        m.bind(Role::Source, Some(Binding { driver: "fake-global".into(), target: "receiver".into() }));
        host.apply(m);
        fakes.get("fake-global").set_sources(r3cui_sdk::api::Sources { current: "TV".into(), list: vec!["TV".into()] });
        assert_eq!(json_of(&host)["inputs"][0]["custom"], false);
        assert!(remove_input(&host, "TV").is_err_and(|e| e.contains("hide it")), "only hidden, never deleted");
    }

    #[tokio::test]
    async fn an_uploaded_logo_goes_to_its_input_and_can_be_given_to_others() {
        let (mut host, _fakes) = host();
        let mut m = host.modules().clone();
        let ids = ["Shield", "TV"].map(|name| m.add_input(name, None, None).unwrap());
        host.apply(m);
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_pixel(30, 20, image::Rgba([200, 0, 0, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let picture = logos::read(png.get_ref()).unwrap();
        let logo = |input: &str| Call::AddLogo { input: input.into(), file: "our-shield.png".into(), picture: picture.clone() };
        assert!(change(&host, &logo("no-such")).unwrap().is_err());
        assert_eq!(json_of(&host)["marks"][0]["name"], marks::SECTIONS[0].name, "no section for none");
        host.apply(change(&host, &logo(&ids[0])).unwrap().unwrap());
        let json = json_of(&host);
        assert_eq!(json["marks"][0], json!({ "name": "Your own", "marks": [{ "id": picture.id, "name": "our shield", "path": picture.id }] }));
        assert_eq!((&json["inputs"][0]["icon"], &json["inputs"][1]["icon"]), (&json!(picture.id), &Value::Null));
        host.apply(input(&host, &ids[1], &serde_json::from_value(json!({ "icon": picture.id })).unwrap()).unwrap());
        assert_eq!(json_of(&host)["inputs"][1]["icon"], json!(picture.id));

        host.apply(change(&host, &Call::RemoveLogo(picture.id.clone())).unwrap().unwrap());
        let json = json_of(&host);
        assert_eq!((&json["inputs"][0]["icon"], &json["inputs"][1]["icon"], json["marks"].as_array().unwrap().len()), (&Value::Null, &Value::Null, marks::SECTIONS.len()));
        assert!(change(&host, &Call::RemoveLogo(picture.id.clone())).unwrap().is_err());

        let mut m = host.modules().clone();
        (0..logos::MOST).for_each(|i| m.add_logo(&format!("own:{i}"), "x"));
        host.apply(m);
        assert!(change(&host, &logo(&ids[0])).unwrap().is_err_and(|e| e.contains("Delete one first")));
    }

    #[tokio::test]
    async fn an_uploaded_background_goes_behind_the_pages_it_is_for() {
        let (mut host, _fakes) = host();
        let shown = |host: &Host| json_of(host)["backgrounds"].clone();
        assert_eq!((&shown(&host)["pictures"], &shown(&host)["screen"]), (&json!([]), &json!([480, 800])));
        assert_eq!(shown(&host)["pages"][4]["name"], "Inputs");
        assert!(shown(&host)["pages"][5]["least"].as_f64() > shown(&host)["pages"][0]["least"].as_f64(), "what the browser's preview goes by");
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbImage::from_pixel(48, 80, image::Rgb([200, 0, 0])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let picture = backgrounds::read(png.get_ref()).unwrap();
        let set = |darker: Option<i8>, pages: Option<&[&str]>| BackgroundPatch { darker, pages: pages.map(|p| p.iter().map(|p| p.to_string()).collect()) };
        let add = |set: BackgroundPatch| Call::AddBackground { file: "our_beach.jpg".into(), set, picture: picture.clone() };
        for wrong in [set(Some(101), None), set(None, Some(&["home", "cellar"]))] {
            assert!(change(&host, &add(wrong)).unwrap().is_err());
        }
        host.apply(change(&host, &add(set(None, Some(&["menus", "home", "home"])))).unwrap().unwrap());
        assert_eq!(shown(&host)["pictures"], json!([{ "id": picture.id, "name": "our beach", "pages": ["home", "menus"] }]), "each once, in their order");

        let patch = |set: BackgroundPatch| Call::Background(picture.id.clone(), set);
        host.apply(change(&host, &patch(set(Some(-30), None))).unwrap().unwrap());
        assert_eq!(shown(&host)["pictures"][0], json!({ "id": picture.id, "name": "our beach", "pages": ["home", "menus"], "darker": -30 }), "what is left out stays");
        host.apply(change(&host, &patch(set(None, Some(&[])))).unwrap().unwrap());
        assert_eq!(shown(&host)["pictures"][0], json!({ "id": picture.id, "name": "our beach", "darker": -30 }), "kept, behind none");
        assert!(change(&host, &Call::Background("no-such".into(), set(None, None))).unwrap().is_err());

        let mut m = host.modules().clone();
        (0..backgrounds::MOST).for_each(|i| m.add_background(Background { id: format!("{i}"), ..Default::default() }));
        host.apply(m);
        assert!(change(&host, &add(set(None, None))).unwrap().is_ok(), "that one is there already");
        host.apply(change(&host, &Call::RemoveBackground(picture.id.clone())).unwrap().unwrap());
        assert!(change(&host, &Call::RemoveBackground(picture.id.clone())).unwrap().is_err());
        assert!(change(&host, &add(set(None, None))).unwrap().is_err_and(|e| e.contains("Delete one first")));
    }

    #[tokio::test]
    async fn an_input_is_given_a_mark_and_a_colour_the_remote_knows() {
        let (mut host, _fakes) = host();
        let mut m = host.modules().clone();
        let id = m.add_input("TV", None, None).unwrap();
        host.apply(m);
        let patch = |v: Value| serde_json::from_value::<InputPatch>(v).unwrap();
        let shown = |host: &Host| json_of(host)["inputs"][0].clone();
        assert!(json_of(&host)["marks"][0]["marks"][0]["path"].as_str().is_some_and(|p| !p.is_empty()));
        assert_eq!(json_of(&host)["swatches"][0], json!({ "id": "red", "name": "Red", "hex": "#E8343A" }));
        assert_eq!((&shown(&host)["icon"], shown(&host)["own_mark"].as_str()), (&Value::Null, Some(marks::GENERIC.path)));
        assert!(input(&host, &id, &patch(json!({ "icon": "no-such" }))).is_err());
        assert!(input(&host, &id, &patch(json!({ "colour": "#123456" }))).is_err(), "a colour is one of the swatches");
        host.apply(input(&host, &id, &patch(json!({ "icon": "kodi", "colour": "green" }))).unwrap());
        assert_eq!((&shown(&host)["icon"], &shown(&host)["colour"]), (&json!("kodi"), &json!("green")));
        host.apply(input(&host, &id, &patch(json!({ "icon": null, "name": "Telly" }))).unwrap());
        let tv = shown(&host);
        assert_eq!((&tv["icon"], &tv["colour"], &tv["name"]), (&Value::Null, &json!("green"), &json!("Telly")), "null takes it away; left out stays");
    }

    #[test]
    fn an_input_patch_tells_null_from_left_out() {
        let p: InputPatch = serde_json::from_value(json!({ "remote": null, "name": "Kodi" })).unwrap();
        assert_eq!((p.remote, p.ui, p.name.as_deref()), (Some(None), None, Some("Kodi")));
        assert_eq!(RoleName::parse("source"), Some(RoleName::Source));
        assert_eq!(RoleName::parse("bass"), None);
    }
}
