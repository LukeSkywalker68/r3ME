//! The Android TV driver, on r3cui's own client (`crates/integrations/androidtv`): the box's keys in an input's remote slot, the
//! app in front on its screen slot (and what it plays, when its Cast receiver says), its power key as global power, and
//! its apps for a held key to open. An Nvidia Shield is an entry of its own: the same driver, with what that box does on
//! long and double presses.
//!
//! With developer access (ADB) turned on, the apps are those the box has, and the screen also shows what plays in apps
//! that do not speak Cast. Nothing else waits for it.

use r3cui_sdk::api::*;
use r3cui_sdk::infrared::Answer;
use r3cui_sdk::DriverEntry;
use r3cui_sdk::run::follow;
use crate::adb::{self, Access, AdbHandle};
use crate::apps;
use crate::cast::{self, CastMedia};
use crate::{connect, AndroidTvHandle, Credentials, Direction, Endpoint, KeyCode, Link, TvState};
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use tokio::sync::{mpsc, watch};

pub mod field {
    pub const HOST: &str = "host";
    pub const CERT_PEM: &str = "cert_pem";
    pub const KEY_PEM: &str = "key_pem";
    pub const ADB: &str = "adb";
}

/// What the box lists the paired remote as.
const CLIENT_NAME: &str = "r3cui";
/// The box shows six hexadecimal symbols.
const CODE_LEN: usize = 6;

const FIELDS: &[Field] = &[
    Field { key: field::HOST, label: "Address", kind: FieldKind::Text, required: true, default: None },
    VIEWER_FIELD,
    Field { key: field::ADB, label: "Developer access (ADB)", kind: FieldKind::Toggle, required: false, default: None },
    Field { key: field::CERT_PEM, label: "Certificate", kind: FieldKind::Credential, required: false, default: None },
    Field { key: field::KEY_PEM, label: "Key", kind: FieldKind::Credential, required: false, default: None },
];

pub static SPEC: Spec = Spec {
    id: "androidtv",
    name: "Android TV",
    trademark: Trademark::Unregistered,
    // A television outline on a stand.
    icon: "M18.4395 5.5586c-.675 1.1664-1.352 2.3318-2.0274 3.498-.0366-.0155-.0742-.0286-.1113-.043-1.8249-.6957-3.484-.8-4.42-.787-1.8551.0185-3.3544.4643-4.2597.8203-.084-.1494-1.7526-3.021-2.0215-3.4864a1.1451 1.1451 0 0 0-.1406-.1914c-.3312-.364-.9054-.4859-1.379-.203-.475.282-.7136.9361-.3886 1.5019 1.9466 3.3696-.0966-.2158 1.9473 3.3593.0172.031-.4946.2642-1.3926 1.0177C2.8987 12.176.452 14.772 0 18.9902h24c-.119-1.1108-.3686-2.099-.7461-3.0683-.7438-1.9118-1.8435-3.2928-2.7402-4.1836a12.1048 12.1048 0 0 0-2.1309-1.6875c.6594-1.122 1.312-2.2559 1.9649-3.3848.2077-.3615.1886-.7956-.0079-1.1191a1.1001 1.1001 0 0 0-.8515-.5332c-.5225-.0536-.9392.3128-1.0488.5449zm-.0391 8.461c.3944.5926.324 1.3306-.1563 1.6503-.4799.3197-1.188.0985-1.582-.4941-.3944-.5927-.324-1.3307.1563-1.6504.4727-.315 1.1812-.1086 1.582.4941zM7.207 13.5273c.4803.3197.5506 1.0577.1563 1.6504-.394.5926-1.1038.8138-1.584.4941-.48-.3197-.5503-1.0577-.1563-1.6504.4008-.6021 1.1087-.8106 1.584-.4941z",
    fields: FIELDS,
    provides: Provides { remote: true, ui: true, power: true, links: true, actions: &[TargetKind::App], ..Provides::NOTHING },
    address: Some(field::HOST),
    pairing: Some(r3cui_sdk::api::Pairing::Typed { code_len: CODE_LEN }),
    many: false,
    taught: None,
    apps: &[],
};

/// The Nvidia Shield: an Android TV box, set up beside another one.
pub static SHIELD: Spec = Spec {
    id: "shield",
    name: "Nvidia Shield",
    trademark: Trademark::Unregistered,
    // Simple Icons (CC0); the mark is Nvidia's.
    icon: "M8.948 8.798v-1.43a6.7 6.7 0 0 1 .424-.018c3.922-.124 6.493 3.374 6.493 3.374s-2.774 3.851-5.75 3.851c-.398 0-.787-.062-1.158-.185v-4.346c1.528.185 1.837.857 2.747 2.385l2.04-1.714s-1.492-1.952-4-1.952a6.016 6.016 0 0 0-.796.035m0-4.735v2.138l.424-.027c5.45-.185 9.01 4.47 9.01 4.47s-4.08 4.964-8.33 4.964c-.37 0-.733-.035-1.095-.097v1.325c.3.035.61.062.91.062 3.957 0 6.82-2.023 9.593-4.408.459.371 2.34 1.263 2.73 1.652-2.633 2.208-8.772 3.984-12.253 3.984-.335 0-.653-.018-.971-.053v1.864H24V4.063zm0 10.326v1.131c-3.657-.654-4.673-4.46-4.673-4.46s1.758-1.944 4.673-2.262v1.237H8.94c-1.528-.186-2.73 1.245-2.73 1.245s.68 2.412 2.739 3.11M2.456 10.9s2.164-3.197 6.5-3.533V6.201C4.153 6.59 0 10.653 0 10.653s2.35 6.802 8.948 7.42v-1.237c-4.84-.6-6.492-5.936-6.492-5.936z",
    fields: FIELDS,
    provides: Provides { remote: true, ui: true, power: true, links: true, actions: &[TargetKind::App, TargetKind::Command], ..Provides::NOTHING },
    address: Some(field::HOST),
    pairing: Some(r3cui_sdk::api::Pairing::Typed { code_len: CODE_LEN }),
    many: false,
    taught: None,
    apps: &[],
};

/// What the app lists to carry these integrations.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| std::sync::Arc::new(AndroidTv::start(&SPEC, e)) };
pub const SHIELD_INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SHIELD, start: |e| std::sync::Arc::new(AndroidTv::start(&SHIELD, e)) };

/// How a key is pressed for more than the key itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Press {
    Long,
    Double,
}

/// Something a box does on such a press, for a held key to be set to.
#[derive(Debug, Clone, Copy)]
struct Extra {
    id: &'static str,
    name: &'static str,
    key: KeyCode,
    press: Press,
}

/// The Shield's, from its profile in unfoldedcircle's integration-androidtv (`NVIDIA_SHIELD.json`).
const EXTRAS: [Extra; 4] = [
    Extra { id: "settings", name: "Settings", key: KeyCode::Back, press: Press::Long },
    Extra { id: "all-apps", name: "All apps", key: KeyCode::Home, press: Press::Long },
    Extra { id: "recent-apps", name: "Recent apps", key: KeyCode::Home, press: Press::Double },
    Extra { id: "context-menu", name: "Context menu", key: KeyCode::DpadCenter, press: Press::Long },
];

/// How long a long press is held, as that integration holds it.
const LONG_PRESS: Duration = Duration::from_millis(800);

/// How long the box gets to wake up for a link, and how long its screen needs from there until it opens one.
const WAKE_WITHIN: Duration = Duration::from_secs(8);
const WAKE_SETTLE: Duration = Duration::from_millis(1200);
/// How long all of it may take, with the box asleep and the way to it lost.
const OPEN_WITHIN: Duration = Duration::from_secs(30);
/// How often a box that is not connected is tried meanwhile.
const HURRY: Duration = Duration::from_secs(1);
/// One that has said nothing for so long after a link was sent has not got it: it pings every five seconds.
const TAKEN_WITHIN: Duration = Duration::from_secs(7);

/// The box, once it can be spoken to.
#[derive(Clone)]
struct Reached {
    tv: AndroidTvHandle,
    adb: Option<AdbHandle>,
}

pub struct AndroidTv {
    spec: &'static Spec,
    reached: Option<Reached>,
    status: watch::Receiver<Status>,
    remote: mpsc::UnboundedSender<RemoteKey>,
    ui: UiPort,
    power: PowerPort,
    endpoint: Option<Endpoint>,
    credentials: Option<Credentials>,
}

impl AndroidTv {
    pub fn start(spec: &'static Spec, entry: &DriverEntry) -> Self {
        let credentials = entry.text(field::CERT_PEM).zip(entry.text(field::KEY_PEM)).map(|(cert_pem, key_pem)| Credentials { cert_pem, key_pem });
        Self::at(spec, entry.text(field::HOST).map(Endpoint::new), credentials, entry.flag(field::ADB))
    }

    /// Starts on a given endpoint, which may have ports of its own; with `debugging`, over ADB too.
    pub fn at(spec: &'static Spec, endpoint: Option<Endpoint>, credentials: Option<Credentials>, debugging: bool) -> Self {
        let (remote, mut keys) = mpsc::unbounded_channel();
        let (stage, ui_intents, ui) = port(Stage::default());
        let (power_view, mut power_intents, power) = port(None);
        let this = |status, reached| Self { spec, reached, status, remote: remote.clone(), ui: ui.clone(), power: power.clone(), endpoint: endpoint.clone(), credentials: credentials.clone() };
        let Some(at) = endpoint.clone() else { return this(watch::channel(Status::with(Health::NotSetUp, "Address missing")).1, None) };
        let Some(creds) = credentials.clone() else { return this(watch::channel(Status::new(Health::NotPaired)).1, None) };
        let tv = match connect(at.clone(), &creds) {
            Ok(tv) => tv,
            Err(e) => {
                tracing::warn!("{} {}: {e}", spec.id, at.host);
                return this(watch::channel(Status::with(Health::NotPaired, "Credentials unusable")).1, None);
            }
        };
        let adb = debugging.then(|| adb::follow(&at, &creds.key_pem, tv.watch())).flatten();
        if debugging && adb.is_none() {
            tracing::warn!("{} {}: the pairing's key is none for ADB: pair again to use it", spec.id, at.host);
        }
        let (status_tx, status) = watch::channel(Status::new(Health::Connecting));
        tokio::spawn(tell_status(tv.watch(), adb.as_ref().map(AdbHandle::access), status_tx));
        tokio::spawn(show(tv.clone(), cast::follow(at), adb.clone(), ui_intents, stage));
        follow(tv.watch(), power_view, |s: &TvState| (s.link == Link::Up).then_some(Power { on: s.on }));
        tokio::spawn({
            let tv = tv.clone();
            async move {
                while let Some(key) = keys.recv().await {
                    press(&tv, key_code(key));
                }
            }
        });
        tokio::spawn({
            let tv = tv.clone();
            async move {
                while let Some(PowerIntent::Set(on)) = power_intents.recv().await {
                    if tv.state().on != on {
                        press(&tv, KeyCode::Power);
                    }
                }
            }
        });
        this(status, Some(Reached { tv, adb }))
    }
}

/// Resolves when `watched` changes: `false` once it never will again. Without anything to watch, never.
async fn changed<T>(watched: &mut Option<watch::Receiver<T>>) -> bool {
    match watched {
        Some(watched) => watched.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

/// Keeps the status: the box's own, and a word on developer access while that waits for something.
async fn tell_status(mut state: watch::Receiver<TvState>, mut access: Option<watch::Receiver<Access>>, status: watch::Sender<Status>) {
    loop {
        let now = status_of(state.borrow_and_update().link, access.as_mut().map(|a| *a.borrow_and_update()));
        status.send_if_modified(|s| std::mem::replace(s, now.clone()) != now);
        let more = tokio::select! {
            r = state.changed() => r.is_ok(),
            more = changed(&mut access) => more,
            () = status.closed() => false,
        };
        if !more {
            return;
        }
    }
}

/// Keeps the stage, and takes what is done on it. What plays is only followed while its screen is looked at: from the
/// Cast receiver, or while that says nothing, over ADB.
async fn show(tv: AndroidTvHandle, casting: cast::CastHandle, adb: Option<AdbHandle>, mut intents: mpsc::UnboundedReceiver<UiIntent>, stage: watch::Sender<Stage>) {
    let (mut state, mut cast, mut told) = (tv.watch(), casting.watch(), adb.as_ref().map(AdbHandle::playing));
    let mut shown = false;
    loop {
        let cast_media = cast.borrow_and_update().clone();
        if let Some(adb) = &adb {
            adb.set_wanted(shown && cast_media.is_none());
        }
        let playing = cast_media.or_else(|| told.as_mut().and_then(|t| t.borrow_and_update().clone()));
        let now = stage_of(&state.borrow_and_update(), playing.as_ref());
        stage.send_if_modified(|s| std::mem::replace(s, now.clone()) != now);
        let more = tokio::select! {
            r = state.changed() => r.is_ok(),
            r = cast.changed() => r.is_ok(),
            more = changed(&mut told) => more,
            () = stage.closed() => false,
            intent = intents.recv() => {
                match intent {
                    Some(UiIntent::Shown(now)) => {
                        shown = now;
                        casting.set_wanted(shown);
                    }
                    Some(UiIntent::PlayPause) => press(&tv, KeyCode::MediaPlayPause),
                    Some(UiIntent::Seek(by)) => casting.seek_by(by),
                    Some(UiIntent::Audio(_) | UiIntent::Subtitle(_) | UiIntent::Focus(_) | UiIntent::Select | UiIntent::Back | UiIntent::NowPlaying | UiIntent::Picked) => {}
                    None => return,
                }
                true
            }
        };
        if !more {
            return;
        }
    }
}

impl Reached {
    /// Opens an app over ADB, which starts any there is; else by its link.
    async fn open(&self, package: &str) {
        if let Some(adb) = &self.adb {
            if adb.open(package).await {
                return;
            }
        }
        if let Err(e) = self.tv.launch(&apps::link(package)) {
            tracing::warn!("androidtv {package}: {e}");
        }
    }

    async fn run(&self, extra: Extra) {
        let send = |direction| {
            if let Err(e) = self.tv.send_key(extra.key, direction) {
                tracing::warn!("androidtv {}: {e}", extra.id);
            }
        };
        match extra.press {
            Press::Long => {
                send(Direction::StartLong);
                tokio::time::sleep(LONG_PRESS).await;
                send(Direction::EndLong);
            }
            Press::Double => (0..2).for_each(|_| send(Direction::Short)),
        }
    }
}

/// What the id of a target names: a package, or one of `EXTRAS`.
enum Action {
    Open(String),
    Run(Extra),
}

fn id_of(kind: TargetKind, name: &str) -> String {
    format!("{}.{name}", kind.domain())
}

fn action_of(target: &str) -> Option<Action> {
    let (domain, name) = target.split_once('.')?;
    match domain {
        d if d == TargetKind::App.domain() && !name.is_empty() => Some(Action::Open(name.to_string())),
        d if d == TargetKind::Command.domain() => EXTRAS.into_iter().find(|e| e.id == name).map(Action::Run),
        _ => None,
    }
}

impl Driver for AndroidTv {
    fn spec(&self) -> &'static Spec {
        self.spec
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

    fn power(&self, _target: &str) -> Option<PowerPort> {
        Some(self.power.clone())
    }

    fn activate(&self, target: &str) -> Option<ActivatePort> {
        let (reached, action) = (self.reached.clone()?, action_of(target)?);
        let (tx, mut activations) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(Activate) = activations.recv().await {
                match &action {
                    Action::Open(package) => reached.open(package).await,
                    Action::Run(extra) => reached.run(*extra).await,
                }
            }
        });
        Some(tx)
    }

    fn open_link(&self, link: &str) -> Option<Answer<()>> {
        let (tv, link, name) = (self.reached.clone()?.tv, link.to_string(), self.spec.name);
        Some(Box::pin(async move {
            let opened = tokio::time::timeout(OPEN_WITHIN, open(&tv, &link)).await.unwrap_or(false);
            opened.then_some(()).ok_or_else(|| {
                tracing::warn!("androidtv {link}: not opened");
                format!("{name} does not answer")
            })
        }))
    }

    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        Box::pin(async move {
            if !self.spec.provides.actions.contains(&kind) {
                return Vec::new();
            }
            if kind == TargetKind::Command {
                return EXTRAS.iter().map(|e| Target { id: id_of(kind, e.id), name: e.name.into() }).collect();
            }
            let has = match self.reached.as_ref().and_then(|r| r.adb.as_ref()) {
                Some(adb) => adb.apps().await,
                None => None,
            };
            let target = |package: &str, name: String| Target { id: id_of(kind, package), name };
            match has {
                Some(packages) => {
                    let mut all: Vec<Target> = packages.iter().map(|p| target(p, apps::name(p))).collect();
                    all.sort_by_key(|t| t.name.to_lowercase());
                    all
                }
                None => apps::usual().map(|(package, name)| target(package, name.into())).collect(),
            }
        })
    }

    fn pair(&self) -> Option<PairStart> {
        let endpoint = self.endpoint.clone()?;
        let existing = self.credentials.clone();
        Some(Box::pin(async move {
            let credentials = match existing {
                Some(c) => c,
                None => tokio::task::spawn_blocking(Credentials::generate).await.map_err(|e| failed(&e))?.map_err(|e| failed(&e))?,
            };
            let pairing = crate::pair(endpoint, &credentials, CLIENT_NAME).await.map_err(|e| failed(&e))?;
            Ok(Box::new(Pairing { pairing, credentials }) as Box<dyn Pairer>)
        }))
    }
}

/// Opens a link, and returns once the box was there to take it. Links are asked for as the remote is picked up, when it
/// has only just woken: the box may not be connected yet, or by a connection that has died meanwhile, which shows only
/// once something is sent. So it is sent again until the box is heard from after it. `false` when it wants pairing.
async fn open(tv: &AndroidTvHandle, link: &str) -> bool {
    let (mut state, mut heard) = (tv.watch(), tv.heard());
    loop {
        tv.hurry();
        match tokio::time::timeout(HURRY, state.wait_for(|s| matches!(s.link, Link::Up | Link::NotPaired))).await {
            Ok(Ok(s)) if s.link == Link::Up => {}
            Ok(_) => return false,
            Err(_) => continue,
        }
        if !tv.state().on {
            if tv.press(KeyCode::Power).is_err() {
                continue;
            }
            // One that does not say it is awake may be all the same.
            let awake = tokio::time::timeout(WAKE_WITHIN, state.wait_for(|s| s.on || s.link != Link::Up)).await;
            if awake.is_ok_and(|s| s.is_ok_and(|s| s.link != Link::Up)) {
                continue;
            }
            tokio::time::sleep(WAKE_SETTLE).await;
        }
        heard.borrow_and_update();
        if tv.launch(link).is_err() {
            continue;
        }
        tokio::select! {
            more = heard.changed() => return more.is_ok(),
            _ = state.wait_for(|s| s.link != Link::Up) => tracing::info!("androidtv {link}: the connection was dead; again"),
            () = tokio::time::sleep(TAKEN_WITHIN) => tracing::info!("androidtv {link}: no sign of the box; again"),
        }
    }
}

struct Pairing {
    pairing: crate::Pairing,
    credentials: Credentials,
}

impl Pairer for Pairing {
    fn finish<'a>(&'a mut self, code: &'a str) -> Pin<Box<dyn Future<Output = Result<Paired, PairError>> + Send + 'a>> {
        Box::pin(async move {
            match self.pairing.finish(code).await {
                Ok(()) => Ok(vec![(field::CERT_PEM, self.credentials.cert_pem.clone()), (field::KEY_PEM, self.credentials.key_pem.clone())]),
                Err(crate::Error::WrongCode | crate::Error::InvalidCode) => Err(PairError::WrongCode),
                Err(e) => Err(failed(&e)),
            }
        })
    }
}

fn failed(e: &dyn std::fmt::Display) -> PairError {
    PairError::Failed(e.to_string())
}

fn press(tv: &AndroidTvHandle, key: KeyCode) {
    if let Err(e) = tv.press(key) {
        tracing::warn!("androidtv {key:?}: {e}");
    }
}

/// The box is up without developer access too, so what that waits for is only a word on it.
fn status_of(link: Link, access: Option<Access>) -> Status {
    match (link, access) {
        (Link::Connecting, _) => Status::new(Health::Connecting),
        (Link::NotPaired, _) => Status::new(Health::NotPaired),
        (Link::Down, _) => Status::new(Health::Down),
        (Link::Up, Some(Access::Asking)) => Status::with(Health::Up, "Allow debugging on the TV"),
        (Link::Up, Some(Access::Denied)) => Status::with(Health::Up, "Debugging was not allowed on the TV"),
        (Link::Up, Some(Access::Unreachable)) => Status::with(Health::Up, "Turn on network debugging on the TV"),
        (Link::Up, Some(Access::Connecting | Access::Allowed) | None) => Status::new(Health::Up),
    }
}

/// The app in front while the box is on, or the one that is known to play, and over it what plays.
fn stage_of(s: &TvState, playing: Option<&CastMedia>) -> Stage {
    if !s.on {
        return Stage::default();
    }
    let media = playing.map(|playing| Media {
        subtitle: playing.subtitle.clone(),
        paused: playing.paused,
        position: playing.position,
        measured_at: playing.measured_at,
        total: playing.total,
        // Over Cast, which is also where a length comes from.
        seekable: !playing.total.is_zero(),
        poster: playing.image.clone(),
        ..Media::titled(&playing.title)
    });
    let app = playing.and_then(|p| p.package.as_deref()).or(s.current_app.as_deref());
    Stage { media, app: app.map(|package| App { id: package.into(), name: apps::name(package) }), ..Stage::default() }
}

fn key_code(key: RemoteKey) -> KeyCode {
    match key {
        RemoteKey::Up => KeyCode::DpadUp,
        RemoteKey::Down => KeyCode::DpadDown,
        RemoteKey::Left => KeyCode::DpadLeft,
        RemoteKey::Right => KeyCode::DpadRight,
        RemoteKey::Select => KeyCode::DpadCenter,
        RemoteKey::Back => KeyCode::Back,
        RemoteKey::Home => KeyCode::Home,
        RemoteKey::Menu => KeyCode::Menu,
        RemoteKey::ChannelUp => KeyCode::ChannelUp,
        RemoteKey::ChannelDown => KeyCode::ChannelDown,
        RemoteKey::Previous => KeyCode::MediaPrevious,
        RemoteKey::PlayPause => KeyCode::MediaPlayPause,
        RemoteKey::Next => KeyCode::MediaNext,
        RemoteKey::Stop => KeyCode::MediaStop,
        RemoteKey::Record => KeyCode::MediaRecord,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use r3cui_sdk::testing::until;
    use crate::adb::testing::{FakeAdb, FakeSession, FakeUser};
    use crate::testing::{FakeCasting, FakeTv};
    use std::sync::OnceLock;

    async fn paired() -> (FakeTv, Credentials) {
        let tv = FakeTv::start().await;
        // Making a key is slow, so the tests share one.
        static CREDENTIALS: OnceLock<Credentials> = OnceLock::new();
        let credentials = tokio::task::spawn_blocking(|| CREDENTIALS.get_or_init(|| Credentials::generate().unwrap()).clone()).await.unwrap();
        let mut pairing = crate::pair(tv.endpoint(), &credentials, CLIENT_NAME).await.unwrap();
        let shown = tv.code().wait_for(Option::is_some).await.unwrap().clone().unwrap();
        pairing.finish(&shown).await.unwrap();
        (tv, credentials)
    }

    async fn driver(tv: &FakeTv, credentials: &Credentials) -> AndroidTv {
        let d = AndroidTv::at(&SPEC, Some(tv.endpoint()), Some(credentials.clone()), false);
        until(&mut d.status(), |s| s.health == Health::Up).await;
        d
    }

    fn youtube() -> App {
        App { id: "com.google.android.youtube.tv".into(), name: "YouTube".into() }
    }

    async fn keys_reach(tv: &FakeTv, wanted: &[(KeyCode, Direction)]) {
        for _ in 0..100 {
            if tv.keys() == wanted {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(tv.keys(), wanted);
    }

    #[tokio::test]
    async fn no_address_is_not_set_up_and_no_credentials_is_not_paired() {
        let d = AndroidTv::at(&SPEC, None, None, false);
        assert_eq!(d.status().borrow().health, Health::NotSetUp);
        assert!(d.pair().is_none(), "nothing to pair with");
        let d = AndroidTv::at(&SPEC, Some(Endpoint::new("127.0.0.1")), None, false);
        assert_eq!(d.status().borrow().word(), "Needs pairing");
        assert!(d.pair().is_some());
    }

    #[tokio::test]
    async fn keys_arrive_mapped() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        for key in [RemoteKey::Up, RemoteKey::Select, RemoteKey::Home, RemoteKey::PlayPause] {
            d.remote().unwrap().send(key).unwrap();
        }
        keys_reach(&tv, &[(KeyCode::DpadUp, Direction::Short), (KeyCode::DpadCenter, Direction::Short), (KeyCode::Home, Direction::Short), (KeyCode::MediaPlayPause, Direction::Short)]).await;
    }

    #[tokio::test]
    async fn power_follows_the_box_and_is_pressed_only_on_a_difference() {
        let (tv, credentials) = paired().await;
        tv.set_on(true);
        let d = driver(&tv, &credentials).await;
        let power = d.power("").unwrap();
        let mut view = power.view.clone();
        until(&mut view, |p| *p == Some(Power { on: true })).await;
        power.send(PowerIntent::Set(true));
        power.send(PowerIntent::Set(false));
        keys_reach(&tv, &[(KeyCode::Power, Direction::Short)]).await;
        tv.set_on(false);
        until(&mut view, |p| *p == Some(Power { on: false })).await;
    }

    #[tokio::test]
    async fn the_screen_shows_the_app_in_front_while_on() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let mut stage = d.ui().unwrap().view.clone();
        tv.set_on(true);
        tv.set_app("com.netflix.ninja");
        until(&mut stage, |s| s.app == Some(App { id: "com.netflix.ninja".into(), name: "Netflix".into() })).await;
        tv.set_on(false);
        until(&mut stage, |s| *s == Stage::default()).await;
    }

    fn film() -> FakeCasting {
        FakeCasting { app: "YouTube".into(), title: "Big Buck Bunny".into(), subtitle: "Blender Foundation".into(), image: "http://tv.test/bunny.jpg".into(), total_seconds: 596.0, position_seconds: 60.0, paused: false }
    }

    #[tokio::test]
    async fn the_screen_shows_what_the_cast_receiver_plays_only_while_it_is_looked_at() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let ui = d.ui().unwrap();
        let mut stage = ui.view.clone();
        tv.set_on(true);
        tv.set_app("com.google.android.youtube.tv");
        tv.cast(film());
        until(&mut stage, |s| s.app == Some(youtube())).await;
        assert_eq!((stage.borrow().media.clone(), tv.cast_senders()), (None, 0), "nobody is looking yet");

        ui.send(UiIntent::Shown(true));
        until(&mut stage, |s| s.media.is_some()).await;
        let shown = stage.borrow().clone();
        let media = shown.media.unwrap();
        assert_eq!((media.title.as_str(), media.subtitle.as_str(), media.paused), ("Big Buck Bunny", "Blender Foundation", false));
        assert_eq!((media.position, media.total, media.poster.as_str()), (Duration::from_secs(60), Duration::from_secs(596), "http://tv.test/bunny.jpg"));
        assert_eq!(shown.app, Some(youtube()));

        tv.set_cast_paused(true);
        until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;
        ui.send(UiIntent::Seek(30));
        for _ in 0..100 {
            if tv.seeks() == [90.0] {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(tv.seeks(), [90.0]);
        ui.send(UiIntent::PlayPause);
        keys_reach(&tv, &[(KeyCode::MediaPlayPause, Direction::Short)]).await;

        tv.set_on(false);
        until(&mut stage, |s| *s == Stage::default()).await;
        tv.set_on(true);
        until(&mut stage, |s| s.media.is_some()).await;
        ui.send(UiIntent::Shown(false));
        until(&mut stage, |s| s.media.is_none()).await;
        for _ in 0..100 {
            if tv.cast_senders() == 0 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert_eq!(tv.cast_senders(), 0, "the receiver is left alone when nobody looks");
    }

    #[tokio::test]
    async fn a_box_that_forgot_us_needs_pairing() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        tv.forget_clients();
        tv.kick();
        until(&mut d.status(), |s| s.health == Health::NotPaired).await;
    }

    #[tokio::test]
    async fn pairing_hands_back_the_credentials_and_a_wrong_code_can_be_retyped() {
        let tv = FakeTv::start().await;
        let d = AndroidTv::at(&SPEC, Some(tv.endpoint()), None, false);
        let Ok(mut pairer) = d.pair().unwrap().await else { panic!("pairing starts") };
        let shown = tv.code().wait_for(Option::is_some).await.unwrap().clone().unwrap();
        // The same tail with another first byte: the code's own check refuses it here, before the TV hears of it.
        let wrong = format!("{:02X}{}", u8::from_str_radix(&shown[..2], 16).unwrap() ^ 0xFF, &shown[2..]);
        assert_eq!(pairer.finish(&wrong).await, Err(PairError::WrongCode));
        let stored = pairer.finish(&shown).await.unwrap();
        assert_eq!(stored.iter().map(|(k, _)| *k).collect::<Vec<_>>(), [field::CERT_PEM, field::KEY_PEM]);
        assert_eq!(tv.paired_clients(), 1);
    }

    async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..500 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never happened: {what}");
    }

    /// The driver with developer access on, and the box's side of that.
    async fn debugging(spec: &'static Spec, user: FakeUser) -> (FakeTv, FakeAdb, AndroidTv) {
        let (tv, credentials) = paired().await;
        let adb = FakeAdb::start().await;
        adb.set_user(user);
        adb.set_apps(&["org.siloserver.silo/.tv.MainTvActivity", "com.amazon.amazonvideo.livingroom.nvidia/com.amazon.ignition.IgnitionActivity", "com.netflix.ninja/.MainActivity"]);
        let d = AndroidTv::at(spec, Some(tv.endpoint().with_adb_port(adb.port())), Some(credentials), true);
        (tv, adb, d)
    }

    async fn says(d: &AndroidTv, word: &str) {
        let status = until(&mut d.status(), |s| s.health == Health::Up && s.word() == word).await;
        assert_eq!(status.health, Health::Up, "the box is up either way");
    }

    /// Developer access is there. The status says no more than that the box is, so the box is asked.
    async fn let_in(d: &AndroidTv, adb: &FakeAdb) {
        eventually("it is let in", || adb.let_in() > 0).await;
        let adb = d.reached.as_ref().unwrap().adb.as_ref().unwrap();
        until(&mut adb.access(), |a| *a == Access::Allowed).await;
        says(d, "Connected").await;
    }

    fn open(d: &AndroidTv, target: &str) {
        d.activate(target).unwrap().send(Activate).unwrap();
    }

    fn names(targets: &[Target]) -> Vec<&str> {
        targets.iter().map(|t| t.name.as_str()).collect()
    }

    #[test]
    fn both_entries_are_whole() {
        for spec in [&SPEC, &SHIELD] {
            assert!(spec.icon.starts_with('M') && spec.address == Some(field::HOST), "{}", spec.id);
            assert_eq!(spec.visible_fields().map(|f| f.label).collect::<Vec<_>>(), ["Address", "Now Playing shows", "Developer access (ADB)"]);
        }
        assert_eq!((SHIELD.id, SHIELD.title().as_str()), ("shield", "Nvidia Shield™"));
        let entry = r3cui_sdk::testing::entry(&SHIELD, &[]);
        assert!(!entry.flag(field::ADB), "developer access is off unless turned on");
    }

    #[tokio::test]
    async fn without_developer_access_the_usual_apps_open_by_their_links() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let apps = d.targets(TargetKind::App).await;
        assert_eq!(names(&apps)[..3], ["Silo", "YouTube", "Netflix"]);
        assert_eq!(apps[0].id, "app.org.siloserver.silo");
        open(&d, &apps[0].id);
        open(&d, "app.com.example.weatherbox");
        eventually("both links", || tv.launches().len() == 2).await;
        let mut links = tv.launches();
        links.sort();
        assert_eq!(links, ["market://launch?id=com.example.weatherbox", "silo://home"]);
        assert!(d.targets(TargetKind::Command).await.is_empty() && d.activate("script.x").is_none() && d.activate("command.nothing").is_none());
        let nowhere = AndroidTv::at(&SPEC, None, None, true);
        assert!(nowhere.activate("app.com.netflix.ninja").is_none());
        assert!(!nowhere.targets(TargetKind::App).await.is_empty(), "a key can be set before the box is there");
    }

    #[tokio::test]
    async fn a_link_wakes_the_box_and_opens_in_the_app_that_takes_it() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        tv.set_on(false);
        until(&mut d.power("").unwrap().view.clone(), |p| *p == Some(Power { on: false })).await;
        let opened = tokio::spawn(d.open_link("silo://play/film-3?type=movie").unwrap());
        keys_reach(&tv, &[(KeyCode::Power, Direction::Short)]).await;
        assert_eq!(tv.launches(), Vec::<String>::new(), "not before it is awake");
        tv.set_on(true);
        assert_eq!(opened.await.unwrap(), Ok(()));
        eventually("the link", || tv.launches() == ["silo://play/film-3?type=movie"]).await;
        assert_eq!(d.open_link("silo://home").unwrap().await, Ok(()));
        assert_eq!(tv.keys().len(), 1, "it is on: no key would do it good");

        // As the remote wakes the old connection is dead, or there is none.
        for lost_already in [false, true] {
            let before = tv.launches().len();
            tv.kick();
            if lost_already {
                until(&mut d.status(), |s| s.health == Health::Down).await;
            }
            assert_eq!(d.open_link("silo://play/film-4").unwrap().await, Ok(()));
            eventually("the link after all", || tv.launches().len() == before + 1).await;
        }

        tv.forget_clients();
        until(&mut d.status(), |s| s.health == Health::NotPaired).await;
        assert_eq!(d.open_link("silo://home").unwrap().await, Err("Android TV does not answer".into()));
        assert!(AndroidTv::at(&SPEC, None, None, false).open_link("silo://home").is_none(), "there is no box yet");
    }

    #[tokio::test]
    async fn a_shield_and_another_box_run_side_by_side() {
        let ((shield_tv, credentials), (tv, _)) = (paired().await, paired().await);
        let shield = AndroidTv::at(&SHIELD, Some(shield_tv.endpoint()), Some(credentials.clone()), false);
        let other = driver(&tv, &credentials).await;
        until(&mut shield.status(), |s| s.health == Health::Up).await;
        assert_eq!((shield.spec().id, other.spec().id), ("shield", "androidtv"));
        let commands = shield.targets(TargetKind::Command).await;
        assert_eq!(names(&commands), ["Settings", "All apps", "Recent apps", "Context menu"]);
        other.remote().unwrap().send(RemoteKey::Up).unwrap();

        open(&shield, &commands[2].id);
        keys_reach(&shield_tv, &[(KeyCode::Home, Direction::Short), (KeyCode::Home, Direction::Short)]).await;
        let pressed = std::time::Instant::now();
        open(&shield, &commands[0].id);
        eventually("a long press", || shield_tv.keys().len() == 4).await;
        assert_eq!(shield_tv.keys()[2..], [(KeyCode::Back, Direction::StartLong), (KeyCode::Back, Direction::EndLong)]);
        assert!(pressed.elapsed() >= LONG_PRESS, "it is held");
        keys_reach(&tv, &[(KeyCode::DpadUp, Direction::Short)]).await;
    }

    #[tokio::test]
    async fn the_boxs_user_is_asked_once_and_then_its_own_apps_are_there() {
        let (tv, adb, d) = debugging(&SHIELD, FakeUser::Thinking).await;
        says(&d, "Allow debugging on the TV").await;
        assert_eq!(names(&d.targets(TargetKind::App).await)[0], "Silo", "nobody waits for the user");
        d.remote().unwrap().send(RemoteKey::Select).unwrap();
        keys_reach(&tv, &[(KeyCode::DpadCenter, Direction::Short)]).await;

        adb.set_user(FakeUser::Allows);
        let_in(&d, &adb).await;
        let apps = d.targets(TargetKind::App).await;
        assert_eq!(names(&apps), ["Netflix", "Prime Video", "Silo"], "what it has, by name");
        open(&d, &apps[1].id);
        eventually("the app opens", || adb.opened() == ["com.amazon.amazonvideo.livingroom.nvidia"]).await;
        assert_eq!(tv.launches(), Vec::<String>::new(), "not by a link as well");

        let again = AndroidTv::at(&SPEC, Some(tv.endpoint().with_adb_port(adb.port())), d.credentials.clone(), true);
        eventually("it is let in again", || adb.let_in() >= 2).await;
        says(&again, "Connected").await;
        assert_eq!(adb.asked(), 1, "by the key it was allowed with");
    }

    #[tokio::test]
    async fn a_refusal_is_told_and_nothing_else_suffers() {
        let (tv, adb, d) = debugging(&SHIELD, FakeUser::Refuses).await;
        says(&d, "Debugging was not allowed on the TV").await;
        assert_eq!(names(&d.targets(TargetKind::App).await)[0], "Silo");
        open(&d, "app.com.netflix.ninja");
        eventually("the link", || tv.launches() == ["netflix://"]).await;
        d.remote().unwrap().send(RemoteKey::Home).unwrap();
        keys_reach(&tv, &[(KeyCode::Home, Direction::Short)]).await;
        assert_eq!((adb.asked(), adb.let_in()), (1, 0));
    }

    #[tokio::test]
    async fn debugging_that_is_off_on_the_box_leaves_the_rest_working() {
        let (tv, credentials) = paired().await;
        let port = FakeAdb::start().await.port();
        let d = AndroidTv::at(&SPEC, Some(tv.endpoint().with_adb_port(port)), Some(credentials), true);
        says(&d, "Turn on network debugging on the TV").await;
        d.remote().unwrap().send(RemoteKey::PlayPause).unwrap();
        keys_reach(&tv, &[(KeyCode::MediaPlayPause, Direction::Short)]).await;
        let ui = d.ui().unwrap();
        ui.send(UiIntent::Shown(true));
        tv.cast(film());
        until(&mut ui.view.clone(), |s| s.media.is_some()).await;
    }

    #[tokio::test]
    async fn an_app_adb_cannot_open_opens_by_its_link() {
        let (tv, adb, d) = debugging(&SPEC, FakeUser::Allows).await;
        let_in(&d, &adb).await;
        open(&d, "app.com.plexapp.android");
        eventually("one it does not have", || tv.launches() == ["plex://"]).await;
        assert_eq!(adb.opened(), Vec::<String>::new());
        drop(adb);
        open(&d, "app.com.netflix.ninja");
        eventually("debugging turned off since", || tv.launches().len() == 2).await;
        assert_eq!(tv.launches()[1], "netflix://");
    }

    #[tokio::test]
    async fn an_app_is_not_opened_later_when_the_box_was_away() {
        let (tv, adb, d) = debugging(&SPEC, FakeUser::Allows).await;
        let_in(&d, &adb).await;
        tv.forget_clients();
        until(&mut d.status(), |s| s.health == Health::NotPaired).await;
        drop(adb);
        open(&d, "app.com.netflix.ninja");
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(tv.launches(), Vec::<String>::new(), "it is given up, not kept");
    }

    #[tokio::test]
    async fn the_box_is_let_go_with_the_driver() {
        let (_tv, adb, d) = debugging(&SHIELD, FakeUser::Allows).await;
        let_in(&d, &adb).await;
        assert_eq!(adb.clients(), 1);
        drop(d);
        eventually("it hangs up", || adb.clients() == 0).await;
        let (_tv, adb, d) = debugging(&SHIELD, FakeUser::Thinking).await;
        says(&d, "Allow debugging on the TV").await;
        drop(d);
        eventually("it hangs up while the user thinks", || adb.clients() == 0).await;
    }

    #[tokio::test]
    async fn what_plays_in_any_app_shows_while_cast_says_nothing() {
        let (tv, adb, d) = debugging(&SHIELD, FakeUser::Allows).await;
        let session = FakeSession { package: "org.siloserver.silo".into(), title: "Hello, Dolly!".into(), subtitle: String::new(), paused: false, position_seconds: 60 };
        tv.set_app("org.siloserver.silo");
        adb.play(Some(session.clone()));
        let_in(&d, &adb).await;
        let ui = d.ui().unwrap();
        let mut stage = ui.view.clone();
        until(&mut stage, |s| s.app.as_ref().is_some_and(|a| a.name == "Silo")).await;
        assert_eq!((adb.looks(), stage.borrow().media.is_none()), (0, true), "nobody is looking yet");

        ui.send(UiIntent::Shown(true));
        let media = until(&mut stage, |s| s.media.is_some()).await.media.unwrap();
        assert_eq!((media.title.as_str(), media.subtitle.as_str(), media.paused), ("Hello, Dolly!", "Silo", false));
        assert_eq!((media.position.as_secs(), media.total), (60, Duration::ZERO), "a session does not say how long it is");
        adb.play(Some(FakeSession { paused: true, ..session }));
        until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;

        tv.cast(film());
        until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "Big Buck Bunny")).await;
        tv.stop_casting();
        until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "Hello, Dolly!")).await;
        tv.set_app("com.google.android.tvlauncher");
        until(&mut stage, |s| s.media.is_none()).await;

        // One that does not say what it plays is there by its name, with how far it is.
        tv.set_app("com.netflix.ninja");
        adb.play(Some(FakeSession { package: "com.netflix.ninja".into(), title: String::new(), subtitle: String::new(), paused: false, position_seconds: 754 }));
        let on = until(&mut stage, |s| s.media.is_some()).await;
        let media = on.media.unwrap();
        assert_eq!((media.title.as_str(), media.subtitle.as_str(), media.position.as_secs(), media.seekable, on.app.unwrap().id.as_str()), ("Netflix", "", 754, false, "com.netflix.ninja"));

        ui.send(UiIntent::Shown(false));
        tokio::time::sleep(Duration::from_millis(100)).await;
        let looks = adb.looks();
        tokio::time::sleep(Duration::from_millis(2300)).await;
        assert_eq!(adb.looks(), looks, "it is left alone when nobody looks");
    }
}
