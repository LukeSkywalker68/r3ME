//! The Apple TV driver, on r3cui's own client (`crates/integrations/appletv`): the box's buttons in an input's remote slot, what
//! it is playing on its screen slot, and its sleep and wake as global power.

use crate::playing::{Playing, SPOTIFY};
use crate::text;
use crate::{connect, AppleTvHandle, Credentials, Endpoint, HidCommand, Link, MediaCommand, TvState, CODE_LEN};
use lookup::Songs;
use r3cui_sdk::api::*;
use r3cui_sdk::infrared::Answer;
use r3cui_sdk::run::follow;
use r3cui_sdk::DriverEntry;
use std::future::Future;
use std::pin::Pin;
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

pub mod field {
    pub const HOST: &str = "host";
    pub const CREDENTIALS: &str = "credentials";
    /// The Companion port found at pairing, for when the TV is too asleep to be asked.
    pub const PORT: &str = "port";
    /// The code that YouTube on the TV shows to be linked, and from then on the lasting number it was exchanged for.
    pub const YOUTUBE: &str = "youtube";
}

/// What the box lists the paired remote as.
const CLIENT_NAME: &str = "r3cui";

pub static SPEC: Spec = Spec {
    id: "appletv",
    name: "Apple TV",
    trademark: Trademark::Registered,
    // Apple's mark, from the simple-icons set (CC0).
    icon: "M12.152 6.896c-.948 0-2.415-1.078-3.96-1.04-2.04.027-3.91 1.183-4.961 3.014-2.117 3.675-.546 9.103 1.519 12.09 1.013 1.454 2.208 3.09 3.792 3.039 1.52-.065 2.09-.987 3.935-.987 1.831 0 2.35.987 3.96.948 1.637-.026 2.676-1.48 3.676-2.948 1.156-1.688 1.636-3.325 1.662-3.415-.039-.013-3.182-1.221-3.22-4.857-.026-3.04 2.48-4.494 2.597-4.559-1.429-2.09-3.623-2.324-4.39-2.376-2-.156-3.675 1.09-4.61 1.09zM15.53 3.83c.843-1.012 1.4-2.427 1.245-3.83-1.207.052-2.662.805-3.532 1.818-.78.896-1.454 2.338-1.273 3.714 1.338.104 2.715-.688 3.559-1.701",
    fields: &[
        Field { key: field::HOST, label: "Address", kind: FieldKind::Text, required: true, default: None },
        VIEWER_FIELD,
        Field { key: field::CREDENTIALS, label: "Credentials", kind: FieldKind::Credential, required: false, default: None },
        Field { key: field::PORT, label: "Port", kind: FieldKind::Credential, required: false, default: None },
        Field { key: field::YOUTUBE, label: "YouTube TV code", kind: FieldKind::Secret, required: false, default: None },
    ],
    // It names the app that plays, and not one that is only open.
    provides: Provides { remote: true, ui: true, power: true, links: true, actions: &[TargetKind::App], ..Provides::NOTHING },
    address: Some(field::HOST),
    pairing: Some(r3cui_sdk::api::Pairing::Typed { code_len: CODE_LEN }),
    many: false,
    taught: None,
    apps: &[],
};

/// What the app lists to carry this integration.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| std::sync::Arc::new(AppleTv::start(e)) };

/// How long the box gets to wake up for a link, and how long its screen needs from there until it opens one.
const WAKE_WITHIN: Duration = Duration::from_secs(8);
const WAKE_SETTLE: Duration = Duration::from_millis(1200);
/// How long all of it may take, with the box asleep and the way to it lost.
const OPEN_WITHIN: Duration = Duration::from_secs(30);
/// Between two presses that lead through an app's list of channels, where nobody knows how fast that is.
const BETWEEN_STEPS: Duration = Duration::from_millis(350);
/// The same for iMPlayer: it kept up with thirty in a row at this, and at less.
const BETWEEN_FAST_STEPS: Duration = Duration::from_millis(200);
/// So long its list has to open, and half as much again. Presses that come sooner are lost.
const LIST_OPENS: Duration = Duration::from_millis(1500);
/// How often a box that is not connected is tried meanwhile.
const HURRY: Duration = Duration::from_secs(1);
/// A connection that has died shows it this soon after a link was sent over it.
const HOLDS: Duration = Duration::from_millis(1500);
/// So long what Spotify says of a new song is waited for, while the picture of the one before stays on the screen.
const PATIENCE: Duration = Duration::from_secs(3);
/// YouTube is asked so often, so far apart, to take a code while the net is away.
const CODE_TRIES: usize = 6;
const CODE_AGAIN: Duration = Duration::from_secs(5);
/// What the lasting number is kept with, to tell it from a code.
const NUMBER: &str = "screen:";
/// So long a title has to be on before YouTube is asked about it: somebody may be skipping through them, its length may come
/// later, or a picture of its own.
const STANDS: Duration = Duration::from_secs(2);
/// It is asked again so long after, as there may be no answer: on an Apple TV in January 2027 the first was nothing, and the next
/// one right.
const AGAIN: [Duration; 2] = [Duration::from_secs(12), Duration::from_secs(30)];
/// After so long without a connection, as while the remote slept, the app that was open last may have been left long ago.
const FORGOTTEN: Duration = Duration::from_secs(600);

pub struct AppleTv {
    /// The box, once it can be spoken to.
    tv: Option<AppleTvHandle>,
    /// Hears what was opened from here.
    opened: mpsc::UnboundedSender<Opened>,
    status: watch::Receiver<Status>,
    remote: mpsc::UnboundedSender<RemoteKey>,
    ui: UiPort,
    power: PowerPort,
    typing: TypingPort,
    endpoint: Option<Endpoint>,
    renewed: watch::Receiver<Paired>,
}

impl AppleTv {
    pub fn start(entry: &DriverEntry) -> Self {
        let last_port = entry.text(field::PORT).and_then(|p| p.parse().ok());
        Self::with_youtube(entry.text(field::HOST).map(|host| Endpoint::from(host).with_last_port(last_port)), entry.text(field::CREDENTIALS), entry.text(field::YOUTUBE))
    }

    /// Starts on a given endpoint, which may name its port, with the credentials as they are stored.
    pub fn at(endpoint: Option<Endpoint>, credentials: Option<String>) -> Self {
        Self::with_youtube(endpoint, credentials, None)
    }

    fn with_youtube(endpoint: Option<Endpoint>, credentials: Option<String>, youtube: Option<String>) -> Self {
        let (remote, mut keys) = mpsc::unbounded_channel();
        let (stage, mut ui_intents, ui) = port(Stage::default());
        let (power_view, mut power_intents, power) = port(None);
        let (typing_view, mut typed, typing) = port(Typing::default());
        let (opened, news) = mpsc::unbounded_channel();
        let (kept, renewed) = watch::channel(Vec::new());
        let this = |status| Self { tv: None, opened: opened.clone(), status, remote: remote.clone(), ui: ui.clone(), power: power.clone(), typing: typing.clone(), endpoint: endpoint.clone(), renewed: renewed.clone() };
        let Some(at) = endpoint.clone() else { return this(watch::channel(Status::with(Health::NotSetUp, "Address missing")).1) };
        let Some(stored) = credentials else { return this(watch::channel(Status::new(Health::NotPaired)).1) };
        let credentials: Credentials = match stored.parse() {
            Ok(credentials) => credentials,
            Err(e) => {
                tracing::warn!("appletv {}: {e}", at.host);
                return this(watch::channel(Status::with(Health::NotPaired, "Credentials unusable")).1);
            }
        };
        let tv = connect(at, &credentials);
        let (status_tx, status) = watch::channel(Status::new(Health::Connecting));
        let (screen, screens) = watch::channel(youtube.as_deref().and_then(|y| y.strip_prefix(NUMBER)).map(str::to_string));
        let (looked_at, is_looked_at) = watch::channel(false);
        let (trouble, troubles) = watch::channel("");
        follow(tv.watch(), status_tx.clone(), move |s: &TvState| status_of(s.link, *troubles.borrow()));
        if let Some(code) = youtube.as_deref().and_then(code_in) {
            let tv = tv.watch();
            tokio::spawn(async move {
                let answer = tokio::select! {
                    answer = exchanged(code, lookup::youtube::screen) => answer,
                    () = status_tx.closed() => return,
                };
                trouble.send_replace(match &answer {
                    Ok(Some(_)) => "",
                    Ok(None) => "YouTube did not take the code",
                    Err(lookup::NoAnswer) => "YouTube was not reached",
                });
                status_tx.send_replace(status_of(tv.borrow().link, *trouble.borrow()));
                // Without an answer the code stays, for the next start.
                let Ok(number) = answer else { return };
                kept.send_replace(vec![(field::YOUTUBE, number.as_ref().map_or_else(String::new, |n| format!("{NUMBER}{n}")))]);
                screen.send_replace(number);
            });
        }
        tokio::spawn(show(tv.watch(), news, stage, is_looked_at, screens, lookup::youtube::video));
        follow(tv.watch(), typing_view, |s: &TvState| Typing { field: s.field.as_ref().map(text_field), blind: false });
        tokio::spawn({
            let tv = tv.clone();
            async move {
                while let Some(intent) = typed.recv().await {
                    // No way is known to press the key that ends a field. An app that searches does so as the letters come.
                    let TypingIntent::Text(to, text) = intent else { continue };
                    // What is for a field that is gone goes nowhere.
                    if tv.state().field.is_none_or(|field| field.id != to) {
                        continue;
                    }
                    if let Err(e) = tv.set_text(&text) {
                        tracing::warn!("appletv, typing: {e}");
                    }
                }
            }
        });
        follow(tv.watch(), power_view, |s: &TvState| s.on().filter(|_| s.link == Link::Up).map(|on| Power { on }));
        tokio::spawn({
            let (tv, opened) = (tv.clone(), opened.downgrade());
            async move {
                while let Some(key) = keys.recv().await {
                    let Some(action) = action(key) else { continue };
                    act(&tv, action);
                    if let (Action::Press(HidCommand::Home), Some(opened)) = (action, opened.upgrade()) {
                        let _ = opened.send(Opened::HomeScreen);
                    }
                }
            }
        });
        tokio::spawn({
            let tv = tv.clone();
            async move {
                while let Some(intent) = ui_intents.recv().await {
                    match intent {
                        UiIntent::PlayPause => act(&tv, Action::Press(HidCommand::PlayPause)),
                        UiIntent::Seek(by) => act(&tv, Action::Skip(by)),
                        UiIntent::Shown(now) => drop(looked_at.send_replace(now)),
                        // The box picks its own audio and subtitles, and plays on whether or not it is watched.
                        UiIntent::Audio(_) | UiIntent::Subtitle(_) | UiIntent::Focus(_) | UiIntent::Select | UiIntent::Back | UiIntent::NowPlaying | UiIntent::Picked | UiIntent::Browse(_) | UiIntent::Look(_) => {}
                    }
                }
            }
        });
        tokio::spawn({
            let tv = tv.clone();
            async move {
                // Sleep and wake are each their own command, so there is no state to compare before sending one.
                while let Some(PowerIntent::Set(on)) = power_intents.recv().await {
                    act(&tv, Action::Press(if on { HidCommand::Wake } else { HidCommand::Sleep }));
                }
            }
        });
        Self { tv: Some(tv), ..this(status) }
    }
}

fn text_field(field: &text::Field) -> TextField {
    let sort = if field.is_search { FieldSort::Search } else { FieldSort::Unknown };
    TextField { id: field.id, text: field.text.clone(), hint: if field.is_search { String::new() } else { field.app.clone() }, sort }
}

impl Driver for AppleTv {
    fn spec(&self) -> &'static Spec {
        &SPEC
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

    fn typing(&self) -> Option<TypingPort> {
        Some(self.typing.clone())
    }

    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        Some(self.renewed.clone())
    }

    fn open_link(&self, link: &str) -> Option<Answer<()>> {
        let (tv, link, news) = (self.tv.clone()?, link.to_string(), self.opened.clone());
        Some(Box::pin(async move {
            match tokio::time::timeout(OPEN_WITHIN, open(&tv, &link)).await.unwrap_or(Went::Nowhere) {
                Went::Well => {
                    let _ = app_for(&link).map(|app| news.send(Opened::App(app.into())));
                    Ok(())
                }
                Went::Refused => Err("Apple TV cannot open it. Is the app installed there?".into()),
                Went::Nowhere => {
                    tracing::warn!("appletv {link}: not opened");
                    Err("Apple TV does not answer".into())
                }
            }
        }))
    }

    /// It has no digits. The TV apps have their list of channels under the arrows, and each press goes one further.
    fn tune(&self, to: Tune) -> Option<Answer<()>> {
        let tv = self.tv.clone()?;
        Some(Box::pin(async move {
            let steps = to.steps.ok_or("Which channel is on now is not known yet")?;
            let arrow = if steps < 0 { HidCommand::Up } else { HidCommand::Down };
            let pause = if to.list == AppList::Unknown { BETWEEN_STEPS } else { BETWEEN_FAST_STEPS };
            let opens = (to.list == AppList::OpensByBack).then_some((HidCommand::Menu, LIST_OPENS));
            let arrows = std::iter::repeat_n((arrow, pause), steps.unsigned_abs() as usize);
            for (key, wait) in opens.into_iter().chain(arrows).chain([(HidCommand::Select, pause)]) {
                if key == HidCommand::Select && to.list != AppList::Unknown {
                    // The highlight may still be on its way.
                    tokio::time::sleep(pause).await;
                }
                tv.press(key).map_err(|e| {
                    tracing::warn!("appletv channel {}: {e}", to.number);
                    "Apple TV does not answer".to_string()
                })?;
                tokio::time::sleep(wait).await;
            }
            Ok(())
        }))
    }

    /// It is opened by its bundle identifier as by a link.
    fn open_app(&self, target: &str) -> Option<Answer<()>> {
        self.open_link(TargetKind::App.name_in(target)?)
    }

    fn activate(&self, target: &str) -> Option<ActivatePort> {
        let (tv, bundle, news) = (self.tv.clone()?, TargetKind::App.name_in(target)?.to_string(), self.opened.clone());
        let (tx, mut activations) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(Activate) = activations.recv().await {
                match tokio::time::timeout(OPEN_WITHIN, open(&tv, &bundle)).await {
                    Ok(Went::Well) => drop(news.send(Opened::App(bundle.clone()))),
                    _ => tracing::warn!("appletv {bundle}: not opened"),
                }
            }
        });
        Some(tx)
    }

    /// The TV's own icon of it, or else its store's.
    fn app_icon(&self, target: &str) -> Option<Picture> {
        let (tv, bundle) = (self.tv.clone(), TargetKind::App.name_in(target)?.to_string());
        Some(Box::pin(async move {
            let (own, is_there) = match &tv {
                Some(tv) => (tv.app_icon(&bundle).await, tv.state().link == Link::Up),
                None => (None, false),
            };
            if let Some(icon) = own {
                return Ok(Some(data_address(&icon)));
            }
            let listed = tokio::task::spawn_blocking(move || lookup::app_store_icon(&bundle)).await;
            match listed.unwrap_or(Err(lookup::NoAnswer)) {
                Ok(Some(address)) => Ok(Some(address)),
                // The TV may have one once it is there.
                Ok(None) if is_there => Ok(None),
                _ => Err(NoAnswer),
            }
        }))
    }

    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        Box::pin(async move {
            if kind != TargetKind::App {
                return Vec::new();
            }
            let has = match &self.tv {
                Some(tv) => tv.apps().await,
                None => None,
            };
            let target = |bundle: &str, name: String| Target { id: format!("{}.{bundle}", kind.domain()), name };
            match has {
                Some(apps) => {
                    let mut all: Vec<Target> = apps.into_iter().map(|(id, name)| target(&id, known_app(&id).map_or(name, str::to_string))).collect();
                    all.sort_by_key(|t| t.name.to_lowercase());
                    all
                }
                // While it cannot be asked: the ones most have.
                None => APPS.iter().filter(|(id, _)| *id != AIRPLAY).map(|(id, name)| target(id, (*name).into())).collect(),
            }
        })
    }

    fn pair(&self) -> Option<PairStart> {
        let endpoint = self.endpoint.clone()?;
        Some(Box::pin(async move {
            let pairing = crate::pair(endpoint, CLIENT_NAME).await.map_err(|e| failed(&e))?;
            Ok(Box::new(Pairing(pairing)) as Box<dyn Pairer>)
        }))
    }
}

/// What became of something that was to be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Went {
    /// The box took it. An older one does not say so.
    Well,
    /// It has no app for that, or may not open it.
    Refused,
    /// It is not there, or wants pairing.
    Nowhere,
}

/// Opens a link or an app, and returns once the box was there to take it. Links are asked for as the remote is picked up,
/// when it has only just woken: the box may not be connected yet, or by a connection that has died meanwhile, which shows
/// only once something is sent.
async fn open(tv: &AppleTvHandle, link: &str) -> Went {
    let asleep = |s: &TvState| s.on() == Some(false);
    let mut state = tv.watch();
    loop {
        tv.hurry();
        match tokio::time::timeout(HURRY, state.wait_for(|s| matches!(s.link, Link::Up | Link::NotPaired))).await {
            Ok(Ok(s)) if s.link == Link::Up => {}
            Ok(_) => return Went::Nowhere,
            Err(_) => continue,
        }
        if asleep(&tv.state()) {
            if tv.press(HidCommand::Wake).is_err() {
                continue;
            }
            if tokio::time::timeout(WAKE_WITHIN, state.wait_for(|s| !asleep(s))).await.is_ok() {
                tokio::time::sleep(WAKE_SETTLE).await;
            }
        }
        let Ok(answer) = tv.launch(link) else { continue };
        let lost = tokio::select! {
            biased;
            Ok(said) = answer => match said {
                Ok(_) => return Went::Well,
                Err(why) => {
                    tracing::warn!("appletv {link}: refused: {why}");
                    return Went::Refused;
                }
            },
            lost = tokio::time::timeout(HOLDS, state.wait_for(|s| s.link != Link::Up)) => lost,
        };
        match lost {
            Err(_) => return Went::Well,
            Ok(lost) if lost.is_err() => return Went::Nowhere,
            Ok(_) => tracing::info!("appletv {link}: the connection was dead; again"),
        }
    }
}

struct Pairing(crate::Pairing);

impl Pairer for Pairing {
    fn finish<'a>(&'a mut self, code: &'a str) -> Pin<Box<dyn Future<Output = Result<Paired, PairError>> + Send + 'a>> {
        Box::pin(async move {
            match self.0.finish(code).await {
                Ok(credentials) => Ok(vec![(field::CREDENTIALS, credentials.to_string()), (field::PORT, self.0.port().to_string())]),
                Err(crate::Error::WrongCode | crate::Error::InvalidCode) => Err(PairError::WrongCode),
                Err(e) => Err(failed(&e)),
            }
        })
    }
}

fn failed(e: &dyn std::fmt::Display) -> PairError {
    PairError::Failed(e.to_string())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Press(HidCommand),
    Media(MediaCommand),
    Skip(i32),
}

fn act(tv: &AppleTvHandle, action: Action) {
    let sent = match action {
        Action::Press(button) => tv.press(button),
        Action::Media(command) => tv.media(command),
        Action::Skip(seconds) => tv.skip(seconds),
    };
    if let Err(e) = sent {
        tracing::warn!("appletv {action:?}: {e}");
    }
}

/// With a word on the `trouble` there was with YouTube's code, if any.
fn status_of(link: Link, trouble: &str) -> Status {
    match link {
        Link::Connecting => Status::new(Health::Connecting),
        Link::Up => Status::with(Health::Up, trouble),
        Link::NotPaired => Status::new(Health::NotPaired),
        Link::Down => Status::new(Health::Down),
    }
}

/// A code as it was typed, without the gaps the TV shows it with. Nothing where it was exchanged already.
fn code_in(kept: &str) -> Option<String> {
    let code: String = kept.chars().filter(char::is_ascii_alphanumeric).collect();
    (!code.is_empty() && !kept.starts_with(NUMBER)).then_some(code)
}

/// What YouTube gives for a code, which is nothing if it does not take it.
async fn exchanged(code: String, take: fn(&str) -> lookup::Found) -> lookup::Found {
    for _ in 0..CODE_TRIES {
        let code = code.clone();
        if let Ok(Ok(number)) = tokio::task::spawn_blocking(move || take(&code)).await {
            return Ok(number);
        }
        tokio::time::sleep(CODE_AGAIN).await;
    }
    Err(lookup::NoAnswer)
}

/// What the box was told from here to have in front.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Opened {
    App(String),
    HomeScreen,
}

/// The app in front, as far as that can be known. The box only names the one that plays: so it is the one that began to
/// last, or was opened from here since.
#[derive(Debug, Default)]
struct Front {
    app: Option<String>,
    /// The one that plays, or has paused, which is told with it.
    plays: Option<(String, bool)>,
    /// Since when the connection is lost, if it was since that was told.
    away: Option<Instant>,
}

impl Front {
    fn seen(&mut self, s: &TvState, now: Instant) {
        // Without a connection nothing is known to have changed.
        if s.link != Link::Up {
            self.away.get_or_insert(now);
            return;
        }
        if s.on() == Some(false) {
            *self = Self::default();
            return;
        }
        // Once it is back, the box tells anew what plays: an app that did before is no news then, unless it had paused and
        // goes on, as somebody has gone back to it.
        if !s.told {
            return;
        }
        if self.away.is_some_and(|since| now.saturating_duration_since(since) >= FORGOTTEN) {
            self.app = None;
        }
        let plays = s.playing.as_ref().and_then(|p| Some((p.app.clone()?, p.paused)));
        let goes_on = |had_paused: bool, paused: bool| self.away.is_some() && had_paused && !paused;
        let is_news = |(app, paused): &&(String, bool)| self.plays.as_ref().is_none_or(|(old, had_paused)| old != app || goes_on(*had_paused, *paused));
        if let Some((app, _)) = plays.as_ref().filter(is_news) {
            self.app = Some(app.clone());
        }
        (self.plays, self.away) = (plays, None);
    }

    fn opened(&mut self, what: Opened) {
        self.app = match what {
            Opened::App(bundle) => Some(bundle),
            Opened::HomeScreen => None,
        };
    }
}

/// A title that may be a video on YouTube, for as long as it stays on.
struct Video {
    title: String,
    /// What it is remembered by. The TV has another identifier for it every time.
    key: String,
    /// How often YouTube was asked about it, and when it may be the next time.
    asked: usize,
    next: Option<Instant>,
}

impl Video {
    /// The one that is `on`, if that has the same title. Its length may still come, and that of a live one grows.
    fn now(on: Option<Self>, playing: &Playing, now: Instant) -> Self {
        match on.filter(|on| on.title == playing.title) {
            Some(on) if on.asked > 0 || on.is_due(now) => on,
            on => Self { title: playing.title.clone(), key: format!("youtube:{} {}", playing.total.as_secs(), playing.title), asked: 0, next: on.map_or(Some(now + STANDS), |on| on.next) },
        }
    }

    fn is_due(&self, now: Instant) -> bool {
        self.next.is_some_and(|at| at <= now)
    }
}

type AskYoutube = fn(&str, &str, Duration) -> Result<lookup::Said, lookup::NoAnswer>;

/// Keeps the stage. YouTube is asked about a video over its link to `screen`, as `ask` does, and only while the stage is looked
/// at, or may light up the remote on its charger: the TV shows that it was linked to.
async fn show(mut state: watch::Receiver<TvState>, mut opened: mpsc::UnboundedReceiver<Opened>, stage: watch::Sender<Stage>, mut looked_at: watch::Receiver<bool>, mut screen: watch::Receiver<Option<String>>, ask: AskYoutube) {
    let (mut front, mut songs, mut video) = (Front::default(), Songs::default(), None::<Video>);
    let mut patience = Instant::now();
    loop {
        let moment = Instant::now();
        let now = {
            let mut s = state.borrow_and_update().clone();
            // While the connection is gone it is not told: then the one before may be on still.
            if s.told {
                video = s.playing.as_ref().filter(|p| may_be_youtubes(p)).map(|p| Video::now(video.take(), p, moment));
            }
            if let (Some(playing), Some(on)) = (s.playing.as_mut(), &mut video) {
                let screen = screen.borrow_and_update().clone().filter(|_| *looked_at.borrow_and_update());
                // One after the other: what was asked goes on, whatever is on since.
                if let (Some(screen), true) = (screen, on.is_due(moment) && !songs.is_asking()) {
                    let (title, length) = (on.title.clone(), playing.total);
                    (on.next, on.asked) = (AGAIN.get(on.asked).map(|after| moment + *after), on.asked + 1);
                    songs.forget_unanswered();
                    songs.ask(&on.key, "", move |_, _| ask(&screen, &title, length));
                }
                if songs.said(&on.key).is_some() {
                    (playing.app, playing.identifier) = (Some(YOUTUBE.into()), Some(on.key.clone()));
                }
            }
            front.seen(&s, moment);
            if s.playing.as_ref().and_then(song_at_spotify).is_some_and(|song| songs.ask(song, "", lookup::at_spotify)) {
                patience = Instant::now() + PATIENCE;
            }
            stage_of(&s, front.app.as_deref(), &songs, Instant::now() < patience)
        };
        stage.send_if_modified(|s| std::mem::replace(s, now.clone()) != now);
        let next = video.as_ref().and_then(|on| on.next).unwrap_or(moment);
        tokio::select! {
            r = state.changed() => if r.is_err() { return },
            Some(what) = opened.recv() => front.opened(what),
            () = songs.answered(), if songs.is_asking() => {}
            Ok(()) = looked_at.changed() => {}
            Ok(()) = screen.changed() => {}
            () = tokio::time::sleep_until(next), if moment < next => {}
            () = tokio::time::sleep_until(patience), if songs.is_asking() && Instant::now() < patience => {}
            () = stage.closed() => return,
        }
    }
}

/// What is playing while the box is awake, under the name of the app playing it, and the app in `front` where that is
/// another one, or nothing plays: it may have been left since. The picture travels as a `data:` address: the box hands
/// over the image itself, not somewhere to fetch it. A song in Spotify has what that says of it, in `songs`, for which it
/// `waits` a while: its app may give a picture of its own for each of them. What YouTube knows of a video is there too.
fn stage_of(s: &TvState, front: Option<&str>, songs: &Songs, waits: bool) -> Stage {
    let Some(playing) = s.playing.as_ref().filter(|_| s.on() != Some(false)) else { return Stage { front: front.map(str::to_string), ..Stage::default() } };
    let app = playing.app.as_deref().map(|id| App { id: id.into(), name: app_name(id) });
    let is_episode = playing.identifier.as_ref().is_some_and(|i| i.starts_with("spotify:episode:"));
    let is_music = playing.app.as_deref().is_some_and(|id| MUSIC.contains(&id)) && !is_episode;
    let song = song_at_spotify(playing);
    let poster_pending = waits && song.is_some_and(|song| songs.is_asking_about(song));
    let said = playing.identifier.as_deref().and_then(|of| songs.said(of)).cloned().unwrap_or_default();
    // Else nobody says whose it is.
    let artist = said.artist.unwrap_or_default();
    let subtitle = match &app {
        _ if poster_pending => String::new(),
        Some(app) if artist.is_empty() => app.name.clone(),
        _ => artist.clone(),
    };
    let is_own_cover = said.cover.is_some();
    let media = Media {
        subtitle,
        paused: playing.paused,
        position: playing.position,
        measured_at: playing.measured_at,
        total: playing.total,
        seekable: true,
        poster: said.cover.or_else(|| playing.artwork.as_deref().map(data_address)).unwrap_or_default(),
        // The cover Spotify has for the very song is right, whoever it is by.
        song: (is_music && !(is_own_cover && artist.is_empty())).then(|| Song { artist, album: String::new() }),
        poster_in_doubt: is_music && !is_own_cover && (playing.is_former || song.is_some()),
        poster_pending,
        ..Media::titled(&playing.title)
    };
    let front = front.filter(|front| playing.app.as_deref() != Some(*front)).map(str::to_string);
    Stage { media: Some(media), app, front, ..Stage::default() }
}

/// Its app gives neither its name nor a picture, as seen in January 2027. Others do that too.
fn may_be_youtubes(playing: &Playing) -> bool {
    playing.app.is_none() && playing.artwork.is_none()
}

/// What Spotify calls the song that plays, if it is one of its.
fn song_at_spotify(playing: &Playing) -> Option<&str> {
    playing.identifier.as_deref().filter(|identifier| identifier.starts_with("spotify:track:"))
}

const DATA_PREFIX: &str = "data:image;base64,";

fn data_address(image: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(DATA_PREFIX.len() + image.len().div_ceil(3) * 4);
    out.push_str(DATA_PREFIX);
    for chunk in image.chunks(3) {
        let bits = chunk.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)) << (8 * (3 - chunk.len()));
        for i in 0..4 {
            let symbol = ALPHABET[(bits >> (18 - 6 * i)) as usize & 0x3F] as char;
            out.push(if i <= chunk.len() { symbol } else { '=' });
        }
    }
    out
}

/// Those that play songs, whose cover may be looked for by their name.
const MUSIC: &[&str] = &[SPOTIFY, "com.aspiro.TIDAL"];

const YOUTUBE: &str = "com.google.ios.youtube";

/// What plays from another device: no app to open.
const AIRPLAY: &str = "com.apple.TVAirPlay";

const APPS: &[(&str, &str)] = &[
    ("com.apple.TVWatchList", "Apple TV"),
    ("com.apple.TVMusic", "Music"),
    ("com.apple.TVPhotos", "Photos"),
    ("com.apple.podcasts", "Podcasts"),
    (AIRPLAY, "AirPlay"),
    ("com.netflix.Netflix", "Netflix"),
    (YOUTUBE, "YouTube"),
    ("com.disney.disneyplus", "Disney+"),
    ("com.amazon.aiv.AIVApp", "Prime Video"),
    ("com.wbd.stream", "HBO Max"),
    ("com.plexapp.plex", "Plex"),
    (SPOTIFY, "Spotify"),
    ("com.aspiro.TIDAL", "TIDAL"),
    ("tv.twitch", "Twitch"),
    ("org.jellyfin.swiftfin", "Jellyfin"),
    ("emby.media.emby-tvos", "Emby"),
    ("org.siloserver.silo", "Silo"),
    ("com.firecore.infuse", "Infuse"),
];

/// The apps that r3cui opens by addresses of their own.
const SCHEMES: &[(&str, &str)] = &[("plex", "com.plexapp.plex"), ("silo", "org.siloserver.silo")];

/// The app that a link opens, which may be the app's own identifier. Any other shows once it plays something.
fn app_for(link: &str) -> Option<&str> {
    match link.split_once("://") {
        Some((scheme, _)) => SCHEMES.iter().find(|(s, _)| *s == scheme).map(|(_, app)| *app),
        None => Some(link),
    }
}

fn known_app(bundle: &str) -> Option<&'static str> {
    APPS.iter().find(|(b, _)| *b == bundle).map(|(_, name)| *name)
}

/// An app as a person names it: the known ones by their name, any other by the last part of its identifier.
fn app_name(bundle: &str) -> String {
    if let Some(name) = known_app(bundle) {
        return name.to_string();
    }
    let last = bundle.rsplit('.').next().unwrap_or(bundle);
    let mut chars = last.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The Siri Remote's Back is the box's Menu, and its TV button, the way to the home screen, is Home. It has no menu
/// key, so r3cui's Menu is the TV button too. The box has no stop or record.
fn action(key: RemoteKey) -> Option<Action> {
    Some(match key {
        RemoteKey::Up => Action::Press(HidCommand::Up),
        RemoteKey::Down => Action::Press(HidCommand::Down),
        RemoteKey::Left => Action::Press(HidCommand::Left),
        RemoteKey::Right => Action::Press(HidCommand::Right),
        RemoteKey::Select => Action::Press(HidCommand::Select),
        RemoteKey::Back => Action::Press(HidCommand::Menu),
        RemoteKey::Home | RemoteKey::Menu => Action::Press(HidCommand::Home),
        RemoteKey::ChannelUp => Action::Press(HidCommand::ChannelUp),
        RemoteKey::ChannelDown => Action::Press(HidCommand::ChannelDown),
        RemoteKey::PlayPause => Action::Press(HidCommand::PlayPause),
        RemoteKey::Previous => Action::Media(MediaCommand::PreviousTrack),
        RemoteKey::Next => Action::Media(MediaCommand::NextTrack),
        RemoteKey::Stop => Action::Media(MediaCommand::Pause),
        RemoteKey::Record => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakeAppleTv, FakePlaying};
    use crate::Attention;
    use r3cui_sdk::testing::until;
    use std::time::Duration;

    async fn shown_code(tv: &FakeAppleTv) -> String {
        tv.code().wait_for(Option::is_some).await.unwrap().clone().unwrap()
    }

    async fn paired() -> (FakeAppleTv, String) {
        let tv = FakeAppleTv::start().await;
        let mut pairing = crate::pair(tv.endpoint(), CLIENT_NAME).await.unwrap();
        let credentials = pairing.finish(&shown_code(&tv).await).await.unwrap();
        (tv, credentials.to_string())
    }

    async fn driver(tv: &FakeAppleTv, credentials: &str) -> AppleTv {
        let d = AppleTv::at(Some(tv.endpoint()), Some(credentials.into()));
        until(&mut d.status(), |s| s.health == Health::Up).await;
        d
    }

    async fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        for _ in 0..100 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("never happened: {what}");
    }

    #[tokio::test]
    async fn no_address_is_not_set_up_and_no_credentials_is_not_paired() {
        let d = AppleTv::at(None, None);
        assert_eq!(d.status().borrow().health, Health::NotSetUp);
        assert!(d.pair().is_none(), "nothing to pair with");
        let d = AppleTv::at(Some(Endpoint::new("127.0.0.1")), None);
        assert_eq!(d.status().borrow().word(), "Needs pairing");
        assert!(d.pair().is_some());
        let d = AppleTv::at(Some(Endpoint::new("127.0.0.1")), Some("not credentials".into()));
        assert_eq!(d.status().borrow().health, Health::NotPaired);
    }

    #[tokio::test]
    async fn the_setup_is_read_from_its_entry() {
        let entry = r3cui_sdk::testing::entry(&SPEC, &[(field::HOST, "tv.local"), (field::PORT, "49153")]);
        let d = AppleTv::start(&entry);
        assert_eq!(d.endpoint, Some(Endpoint::new("tv.local").with_last_port(Some(49153))));
        let entry = r3cui_sdk::testing::entry(&SPEC, &[(field::HOST, "127.0.0.1:7001")]);
        assert_eq!(AppleTv::start(&entry).endpoint, Some(Endpoint::new("127.0.0.1").with_port(7001)));
    }

    #[tokio::test]
    async fn keys_arrive_mapped() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        for key in [RemoteKey::Up, RemoteKey::Select, RemoteKey::Back, RemoteKey::Home, RemoteKey::Menu, RemoteKey::Record, RemoteKey::PlayPause, RemoteKey::Next, RemoteKey::Stop] {
            d.remote().unwrap().send(key).unwrap();
        }
        eventually("the keys", || tv.presses().len() == 6 && tv.media().len() == 2).await;
        assert_eq!(tv.presses(), [HidCommand::Up, HidCommand::Select, HidCommand::Menu, HidCommand::Home, HidCommand::Home, HidCommand::PlayPause]);
        assert_eq!(tv.media(), [MediaCommand::NextTrack, MediaCommand::Pause]);
    }

    #[tokio::test]
    async fn what_is_typed_gets_into_the_field_that_has_the_focus() {
        let (tv, credentials) = paired().await;
        tv.set_field(Some("up"));
        let d = driver(&tv, &credentials).await;
        let typing = d.typing().unwrap();
        let mut view = typing.view.clone();
        let field = until(&mut view, |t| t.field.is_some()).await.field.unwrap();
        assert_eq!((field.text.as_str(), field.sort), ("up", FieldSort::Unknown), "there already as the remote came");
        let first = field.id;
        for text in ["up at", "the last", "the last harbour", "", "é 😀"] {
            typing.send(TypingIntent::Text(first, text.into()));
            tokio::time::timeout(Duration::from_secs(5), async { while tv.text().as_deref() != Some(text) { tokio::time::sleep(Duration::from_millis(5)).await } }).await.expect(text);
        }
        // So many at once that only the last can count, and the field is the same all along.
        for n in 1..=40 {
            typing.send(TypingIntent::Text(first, "a".repeat(n)));
        }
        until(&mut view, |t| t.field.as_ref().is_some_and(|f| f.text.len() == 40)).await;
        tokio::time::timeout(Duration::from_secs(5), async { while tv.text().map(|t| t.len()) != Some(40) { tokio::time::sleep(Duration::from_millis(5)).await } }).await.expect("all of it");
        assert_eq!(view.borrow().field.as_ref().map(|f| f.id), Some(first));
        // The remote sleeps, and wakes up to the same field.
        tv.kick();
        until(&mut view, |t| t.field.is_none()).await;
        assert_eq!(until(&mut view, |t| t.field.is_some()).await.field.unwrap().id, first);
        tv.set_field(None);
        until(&mut view, |t| t.field.is_none()).await;
        typing.send(TypingIntent::Text(first, "nowhere".into()));
        // One that hides what is in it, as for a password.
        tv.set_hidden_field();
        let secret = until(&mut view, |t| t.field.is_some()).await.field.unwrap().id;
        assert_ne!(secret, first);
        typing.send(TypingIntent::Text(first, "not for this one".into()));
        for text in ["s", "se", "sec"] {
            typing.send(TypingIntent::Text(secret, text.into()));
            tokio::time::timeout(Duration::from_secs(5), async { while tv.text().as_deref() != Some(text) { tokio::time::sleep(Duration::from_millis(5)).await } }).await.expect(text);
        }
    }

    #[tokio::test]
    async fn power_follows_the_box_and_sleeps_and_wakes_it() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let power = d.power("").unwrap();
        let mut view = power.view.clone();
        until(&mut view, |p| *p == Some(Power { on: true })).await;
        power.send(PowerIntent::Set(false));
        until(&mut view, |p| *p == Some(Power { on: false })).await;
        assert_eq!(tv.attention(), Attention::Asleep);
        power.send(PowerIntent::Set(true));
        until(&mut view, |p| *p == Some(Power { on: true })).await;
        tv.set_attention(Attention::Screensaver);
        tv.set_attention(Attention::Asleep);
        until(&mut view, |p| *p == Some(Power { on: false })).await;
        assert_eq!(tv.presses(), [HidCommand::Sleep, HidCommand::Wake]);
    }

    #[test]
    fn apps_are_named_as_people_know_them() {
        assert_eq!(app_name("com.netflix.Netflix"), "Netflix");
        assert_eq!(app_name("com.apple.TVWatchList"), "Apple TV");
        assert_eq!(app_name("com.example.weatherbox"), "Weatherbox");
    }

    #[test]
    fn a_picture_becomes_a_data_address() {
        assert_eq!(data_address(b"Man"), "data:image;base64,TWFu");
        assert_eq!(data_address(b"Ma"), "data:image;base64,TWE=");
        assert_eq!(data_address(b"M"), "data:image;base64,TQ==");
        assert_eq!(data_address(&[0xFB, 0xFF, 0xFE]), "data:image;base64,+//+");
    }

    #[tokio::test]
    async fn the_screen_shows_what_is_playing_while_the_box_is_awake() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let mut stage = d.ui().unwrap().view.clone();
        assert_eq!(*stage.borrow(), Stage::default());
        tv.play(FakePlaying { title: "Severance".into(), app: "com.apple.TVWatchList".into(), total_seconds: 3000.0, position_seconds: 60.0, paused: false, artwork: Some(b"Man".to_vec()), ..Default::default() });
        until(&mut stage, |s| s.media.is_some()).await;
        let shown = stage.borrow().clone();
        let media = shown.media.unwrap();
        assert_eq!((media.title.as_str(), media.subtitle.as_str(), media.paused, media.total), ("Severance", "Apple TV", false, Duration::from_secs(3000)));
        assert_eq!(media.poster, "data:image;base64,TWFu");
        assert_eq!(shown.app, Some(App { id: "com.apple.TVWatchList".into(), name: "Apple TV".into() }));

        tv.set_paused(true);
        until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.paused)).await;
        tv.set_attention(Attention::Asleep);
        until(&mut stage, |s| *s == Stage::default()).await;
        tv.set_attention(Attention::Awake);
        until(&mut stage, |s| s.media.is_some()).await;
        tv.stop();
        let after = until(&mut stage, |s| s.media.is_none()).await;
        assert_eq!((after.app, after.front.as_deref()), (None, Some("com.apple.TVWatchList")), "the last one known of, which may have been left");
    }

    #[tokio::test]
    async fn a_song_whose_picture_is_that_of_the_one_before_is_looked_for_by_its_name() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let mut stage = d.ui().unwrap().view.clone();
        let play = |app: &str, title: &str, picture: &[u8]| tv.play(FakePlaying { title: title.into(), app: app.into(), total_seconds: 165.0, position_seconds: 1.0, paused: false, artwork: Some(picture.to_vec()), ..Default::default() });
        for (app, title, picture, is_music, in_doubt) in [
            ("com.spotify.client", "Midnight Sun", &b"one"[..], true, false),
            ("com.spotify.client", "Sports car", b"one", true, true),
            ("com.spotify.client", "Sports car", b"two", true, false),
            ("com.apple.TVWatchList", "Severance", b"two", false, false),
        ] {
            play(app, title, picture);
            let address = data_address(picture);
            let on = until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == title && m.poster == address)).await.media.unwrap();
            assert_eq!((on.song, on.poster_in_doubt, on.total), (is_music.then(Song::default), in_doubt, Duration::from_secs(165)), "{title}, {address}");
        }
    }

    /// Something that has played for a second, in an app and with what that calls it.
    fn plays(app: &str, title: &str, identifier: &str) -> TvState {
        let playing = Playing { title: title.into(), app: Some(app.into()), identifier: Some(identifier.into()), paused: false, position: Duration::from_secs(1), measured_at: std::time::Instant::now(), total: Duration::from_millis(219_500), artwork: Some(b"Man"[..].into()), is_former: false };
        TvState { link: Link::Up, attention: Some(Attention::Awake), playing: Some(playing), told: true, field: None }
    }

    #[tokio::test]
    async fn a_song_in_spotify_has_the_cover_and_the_artist_that_spotify_says() {
        fn never(_: &str, _: &str) -> Result<lookup::Said, lookup::NoAnswer> {
            Err(lookup::NoAnswer)
        }
        const SONG: &str = "spotify:track:0m2bl5wAuJ";
        let (tv, mut songs) = (plays(SPOTIFY, "Oye Como Va", SONG), Songs::default());
        let shown = |songs: &Songs, waits: bool| stage_of(&tv, None, songs, waits).media.unwrap();
        let parts = |m: Media| (m.subtitle, m.poster, m.song.map(|s| s.artist), m.poster_in_doubt, m.poster_pending);
        songs.ask(SONG, "", never);
        assert_eq!(parts(shown(&songs, true)), (String::new(), data_address(b"Man"), Some(String::new()), true, true), "there is more to come");
        let nothing = ("Spotify".to_string(), data_address(b"Man"), Some(String::new()), true, false);
        assert_eq!(parts(shown(&songs, false)), nothing, "that takes too long: it is looked for by its name, as its app may have the same picture for every video");
        songs.answered().await;
        assert_eq!(parts(shown(&songs, true)), nothing, "there is no answer");
        let cover = "https://i.example/cover".to_string();
        let mut says = |cover: Option<&String>, artist: Option<&str>| {
            songs = Songs::default();
            songs.tell(SONG, Some(lookup::Said { cover: cover.cloned(), artist: artist.map(str::to_string) }));
            parts(shown(&songs, true))
        };
        assert_eq!(says(Some(&cover), Some("Santana")), ("Santana".into(), cover.clone(), Some("Santana".into()), false, false));
        assert_eq!(says(Some(&cover), None), ("Spotify".into(), cover.clone(), None, false, false), "it is the right one all the same");
        assert_eq!(says(None, Some("Santana")), ("Santana".into(), data_address(b"Man"), Some("Santana".into()), true, false));
        for (app, identifier) in [(SPOTIFY, "spotify:episode:6f4mUfjnJhgUP8L06ZlOhG"), ("com.apple.TVWatchList", "film-1")] {
            let media = stage_of(&plays(app, "Up", identifier), None, &songs, true).media.unwrap();
            assert_eq!((media.song, media.poster_in_doubt, media.poster_pending, media.poster), (None, false, false, data_address(b"Man")), "{identifier}");
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_video_on_youtube_has_its_picture_and_its_channel_once_that_is_known() {
        static ASKED: std::sync::Mutex<Vec<(String, u64)>> = std::sync::Mutex::new(Vec::new());
        fn ask(screen: &str, title: &str, length: Duration) -> Result<lookup::Said, lookup::NoAnswer> {
            ASKED.lock().unwrap().push((title.into(), length.as_secs()));
            let is_known = screen == "tv-1" && !title.starts_with("Channel") && (title != "Later" || asked_about(title) == 3);
            if !is_known { Err(lookup::NoAnswer) } else { Ok(lookup::Said { cover: Some(format!("https://i.example/{title}.jpg")), artist: Some("Somebody".into()) }) }
        }
        fn asked_about(title: &str) -> usize {
            ASKED.lock().unwrap().iter().filter(|(of, _)| of == title).count()
        }
        let asked = || std::mem::take(&mut *ASKED.lock().unwrap());
        // As the TV told of one in January 2027: no app, no picture, and another identifier each time.
        let on = |title: &str, seconds: u64| {
            let mut tv = plays("", title, "A45A-1664");
            tv.playing = tv.playing.map(|p| Playing { app: None, artwork: None, total: Duration::from_secs(seconds), ..p });
            tv
        };
        let (tv, state) = watch::channel(plays("com.plexapp.plex", "Up", "film-1"));
        let ((stage, mut shown), (looks, looked_at), (linked, screen)) = (watch::channel(Stage::default()), watch::channel(false), watch::channel(None));
        let (_opens, opened) = mpsc::unbounded_channel();
        tokio::spawn(show(state, opened, stage, looked_at, screen, ask));
        let wait = |seconds: u64| tokio::time::sleep(Duration::from_secs(seconds));
        wait(1).await;
        tv.send_replace(on("The sea", 1234));
        wait(9).await;
        linked.send_replace(Some("tv-1".to_string()));
        wait(9).await;
        assert!(asked().is_empty(), "nobody looks");
        looks.send_replace(true);
        let now = until(&mut shown, |s| s.app.as_ref().is_some_and(|a| a.id == YOUTUBE)).await;
        let media = now.media.unwrap();
        assert_eq!((now.front, media.subtitle.as_str(), media.poster.as_str(), media.song), (None, "Somebody", "https://i.example/The sea.jpg", None), "and Plex is no more in front");
        // That of a live one grows.
        tv.send_replace(on("The sea", 1260));
        wait(5).await;
        assert!(shown.borrow_and_update().app.is_some() && asked() == [("The sea".to_string(), 1234)]);
        for (title, seconds) in [("One", 300), ("Two", 300), ("Three", 0), ("Three", 400)] {
            tv.send_replace(on(title, seconds));
            tokio::time::sleep(Duration::from_millis(900)).await;
        }
        wait(5).await;
        assert_eq!(asked(), [("Three".to_string(), 400)], "the others were skipped, and it told its length later");
        for (title, seconds) in [("A short", 45), ("The sea", 1234)] {
            tv.send_replace(on(title, seconds));
            wait(5).await;
        }
        assert!(asked() == [("A short".to_string(), 45)] && shown.borrow_and_update().app.is_some(), "that of before is known");
        for again in 0..2 {
            tv.send_replace(on("Channel 5", 0));
            wait(300).await;
            let now = shown.borrow_and_update().clone();
            assert_eq!((now.app, now.media.unwrap().poster.as_str(), asked().len()), (None, "", 3), "another app has nothing from YouTube: {again}");
            tv.send_replace(TvState::default());
            wait(5).await;
            tv.send_replace(on("Channel 5", 0));
            wait(300).await;
            assert!(asked().is_empty(), "only the connection was gone");
            tv.send_replace(on("The sea", 1234));
            wait(5).await;
        }
        tv.send_replace(on("Later", 700));
        wait(40).await;
        assert!(shown.borrow_and_update().app.is_none() && asked_about("Later") == 2);
        wait(10).await;
        assert!(shown.borrow_and_update().app.is_some(), "the answer may come later");
    }

    #[tokio::test(start_paused = true)]
    async fn the_code_from_youtube_is_exchanged_once() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        assert_eq!([" 123 456-789 012", "1O3", "screen:RQ12abc", " "].map(code_in), [Some("123456789012".to_string()), Some("1O3".into()), None, None], "a mistyped one is refused, not kept");
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        fn take(code: &str) -> lookup::Found {
            // The net is away the first time.
            if ASKED.fetch_add(1, Ordering::SeqCst) == 0 { Err(lookup::NoAnswer) } else { Ok((code == "123").then(|| "RQ12abc".into())) }
        }
        assert_eq!((exchanged("123".into(), take).await, exchanged("9".into(), take).await, ASKED.load(Ordering::SeqCst)), (Ok(Some("RQ12abc".into())), Ok(None), 3));
        assert_eq!(exchanged("123".into(), |_| Err(lookup::NoAnswer)).await, Err(lookup::NoAnswer), "that is not refused");
        assert_eq!([(Link::Up, "a word"), (Link::Up, ""), (Link::Down, "a word")].map(|(link, trouble)| status_of(link, trouble).word().to_string()), ["a word", "Connected", "Unreachable"]);
    }

    #[test]
    fn an_app_that_was_open_before_the_remote_slept_for_long_may_have_been_left() {
        let (now, away) = (Instant::now(), TvState { link: Link::Down, ..TvState::default() });
        let idle = TvState { playing: None, ..plays("", "", "") };
        let after = |minutes: u64, s: &TvState| {
            let mut front = Front::default();
            front.seen(&idle, now);
            front.opened(Opened::App("emby.media.emby-tvos".into()));
            front.seen(&away, now);
            // It is tried again and again.
            front.seen(&away, now + Duration::from_secs(60 * minutes - 1));
            front.seen(s, now + Duration::from_secs(60 * minutes));
            front.app
        };
        assert_eq!((after(9, &idle).as_deref(), after(10, &idle)), (Some("emby.media.emby-tvos"), None));
        assert_eq!(after(60, &plays("com.plexapp.plex", "Up", "")).as_deref(), Some("com.plexapp.plex"));
    }

    #[tokio::test]
    async fn the_app_in_front_is_the_one_opened_from_here_or_the_one_that_began_to_play_since() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let mut stage = d.ui().unwrap().view.clone();
        let open = |app: &str| d.activate(&format!("app.{app}")).unwrap().send(Activate).unwrap();
        let plays = |app: &str, title: &str| tv.play(FakePlaying { title: title.into(), app: app.into(), total_seconds: 100.0, position_seconds: 1.0, paused: false, ..Default::default() });
        open("com.plexapp.plex");
        assert_eq!(until(&mut stage, |s| s.front.is_some()).await, Stage { front: Some("com.plexapp.plex".into()), ..Stage::default() }, "nothing plays in it yet");
        plays("com.spotify.client", "A song");
        let song = until(&mut stage, |s| s.media.is_some()).await;
        assert_eq!((song.app.unwrap().name.as_str(), song.front), ("Spotify", None));
        open("com.plexapp.plex");
        let behind = until(&mut stage, |s| s.front.is_some()).await;
        assert_eq!((behind.app.unwrap().name.as_str(), behind.front.as_deref()), ("Spotify", Some("com.plexapp.plex")), "the song plays on behind it");
        plays("com.spotify.client", "The next song");
        assert_eq!(until(&mut stage, |s| s.media.as_ref().is_some_and(|m| m.title == "The next song")).await.front.as_deref(), Some("com.plexapp.plex"));
        for (link, app) in [("com.netflix.Netflix", "com.netflix.Netflix"), ("silo://home", "org.siloserver.silo")] {
            assert_eq!(d.open_link(link).unwrap().await, Ok(()));
            until(&mut stage, |s| s.front.as_deref() == Some(app)).await;
        }
        d.remote().unwrap().send(RemoteKey::Home).unwrap();
        until(&mut stage, |s| s.front.is_none()).await;
        tv.set_attention(Attention::Asleep);
        until(&mut stage, |s| *s == Stage::default()).await;
    }

    #[tokio::test]
    async fn an_app_that_is_only_paused_is_no_news_when_the_connection_is_back() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let mut stage = d.ui().unwrap().view.clone();
        let paused = |app: &str| tv.play(FakePlaying { title: "Up".into(), app: app.into(), total_seconds: 100.0, position_seconds: 1.0, paused: true, ..Default::default() });
        paused("com.plexapp.plex");
        until(&mut stage, |s| s.media.is_some()).await;
        assert_eq!(d.open_app("app.org.siloserver.silo").unwrap().await, Ok(()));
        until(&mut stage, |s| s.front.is_some()).await;
        for _ in 0..2 {
            tv.kick();
            until(&mut stage, |s| s.media.is_none()).await;
            let back = until(&mut stage, |s| s.media.is_some()).await;
            assert_eq!((back.app.unwrap().name.as_str(), back.front.as_deref()), ("Plex", Some("org.siloserver.silo")), "it was left for that one");
        }
        // It is once it goes on: somebody has gone back to it.
        tv.kick();
        until(&mut stage, |s| s.media.is_none()).await;
        tv.set_paused(false);
        assert_eq!(until(&mut stage, |s| s.media.as_ref().is_some_and(|m| !m.paused)).await.front, None);
        // Another one is, whenever it began.
        tv.kick();
        until(&mut stage, |s| s.media.is_none()).await;
        paused("com.netflix.Netflix");
        until(&mut stage, |s| s.app.as_ref().is_some_and(|a| a.name == "Netflix") && s.front.is_none()).await;
    }

    #[tokio::test]
    async fn the_screens_play_and_seek_reach_the_box() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let ui = d.ui().unwrap();
        ui.send(UiIntent::PlayPause);
        ui.send(UiIntent::Seek(-15));
        ui.send(UiIntent::Shown(true));
        eventually("the screen's commands", || tv.presses() == [HidCommand::PlayPause] && tv.skips() == [-15.0]).await;
    }

    #[tokio::test]
    async fn a_channel_is_gone_to_step_by_step() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let began = std::time::Instant::now();
        assert_eq!(d.tune(Tune { number: 5, steps: Some(2), list: AppList::OpensByBack }).unwrap().await, Ok(()));
        assert!(began.elapsed() > LIST_OPENS, "the list has to be there first");
        assert_eq!(d.tune(Tune { number: 4, steps: Some(-1), list: AppList::Up }).unwrap().await, Ok(()));
        use HidCommand::{Down, Menu, Select, Up};
        eventually("the presses", || tv.presses() == [Menu, Down, Down, Select, Up, Select]).await;
        assert!(d.tune(Tune { number: 5, steps: None, list: AppList::OpensByBack }).unwrap().await.is_err(), "there is no way to count from");
        assert_eq!(tv.presses().len(), 6);
        assert!(AppleTv::at(None, None).tune(Tune { number: 5, steps: Some(2), list: AppList::Unknown }).is_none(), "there is no box yet");
    }

    #[tokio::test]
    async fn a_link_wakes_the_box_and_opens_in_the_app_that_takes_it() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let mut power = d.power("").unwrap().view;
        until(&mut power, |p| *p == Some(Power { on: true })).await;
        assert_eq!(d.open_link("silo://home").unwrap().await, Ok(()));
        eventually("the link", || tv.launches() == ["silo://home"]).await;
        assert_eq!(tv.presses(), []);
        tv.set_attention(Attention::Asleep);
        until(&mut power, |p| *p == Some(Power { on: false })).await;
        assert_eq!(d.open_link("silo://play/film-3?type=movie").unwrap().await, Ok(()));
        eventually("the title", || tv.launches().len() == 2).await;
        assert_eq!((tv.presses(), tv.launches()[1].as_str()), (vec![HidCommand::Wake], "silo://play/film-3?type=movie"));

        // As the remote wakes the old connection is dead, or there is none.
        tv.set_attention(Attention::Awake);
        for lost_already in [false, true] {
            let before = tv.launches().len();
            tv.kick();
            if lost_already {
                until(&mut d.status(), |s| s.health == Health::Down).await;
            }
            assert_eq!(d.open_link("silo://play/film-4").unwrap().await, Ok(()));
            eventually("the link after all", || tv.launches().len() > before).await;
        }
        assert!(AppleTv::at(None, None).open_link("silo://home").is_none(), "there is no box yet");
    }

    #[tokio::test]
    async fn an_app_that_is_not_installed_is_told_of() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        tv.lacks("plex://");
        let why = d.open_link("plex://").unwrap().await.unwrap_err();
        assert!(why.contains("installed"), "{why}");
        tv.lacks("com.example.gone");
        assert_eq!(d.open_app("app.com.example.gone").unwrap().await, Err(why), "one that was pinned and has been removed since");
        assert!(d.open_app("script.x").is_none());
        assert_eq!(d.open_link("silo://home").unwrap().await, Ok(()), "it is there all the same");
        assert_eq!(tv.launches(), ["silo://home"]);
    }

    #[tokio::test]
    async fn its_apps_are_listed_with_their_icons_and_opened() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        let app = |id: &str, name: &str| crate::testing::FakeApp { id: id.into(), name: name.into(), icon: name.as_bytes().to_vec() };
        tv.set_apps(vec![app("com.netflix.Netflix", "Netflix"), app("com.apple.TVWatchList", "TV"), app("com.example.films", "Films")]);
        let apps = d.targets(TargetKind::App).await;
        assert_eq!(apps.iter().map(|t| (t.id.as_str(), t.name.as_str())).collect::<Vec<_>>(), [("app.com.apple.TVWatchList", "Apple TV"), ("app.com.example.films", "Films"), ("app.com.netflix.Netflix", "Netflix")]);
        assert_eq!(d.app_icon("app.com.netflix.Netflix").unwrap().await, Ok(Some(data_address(b"Netflix"))));
        assert!(d.targets(TargetKind::Command).await.is_empty() && d.app_icon("script.x").is_none() && d.activate("app.").is_none());

        // It is woken first, as for a link.
        tv.set_attention(Attention::Asleep);
        until(&mut d.power("").unwrap().view.clone(), |p| *p == Some(Power { on: false })).await;
        d.activate("app.com.netflix.Netflix").unwrap().send(Activate).unwrap();
        eventually("the app", || tv.launches() == ["com.netflix.Netflix"]).await;
        assert_eq!(tv.presses(), [HidCommand::Wake]);

        let nowhere = AppleTv::at(None, None);
        assert!(nowhere.activate("app.com.netflix.Netflix").is_none());
        assert!(nowhere.targets(TargetKind::App).await.iter().any(|t| t.name == "Netflix"), "a key can be set before the box is there");
    }

    #[tokio::test]
    async fn a_box_that_forgot_us_needs_pairing() {
        let (tv, credentials) = paired().await;
        let d = driver(&tv, &credentials).await;
        tv.forget_clients();
        until(&mut d.status(), |s| s.health == Health::NotPaired).await;
    }

    #[tokio::test]
    async fn pairing_hands_back_what_to_store_and_a_wrong_code_can_be_retyped() {
        let tv = FakeAppleTv::start().await;
        let d = AppleTv::at(Some(tv.endpoint()), None);
        let Ok(mut pairer) = d.pair().unwrap().await else { panic!("pairing starts") };
        let shown = shown_code(&tv).await;
        let wrong = if shown == "0000" { "0001" } else { "0000" };
        assert_eq!(pairer.finish(wrong).await, Err(PairError::WrongCode));
        assert_eq!(pairer.finish("abcd").await, Err(PairError::WrongCode));
        let stored = pairer.finish(&shown_code(&tv).await).await.unwrap();
        assert_eq!(stored.iter().map(|(k, _)| *k).collect::<Vec<_>>(), [field::CREDENTIALS, field::PORT]);
        assert_eq!(stored[1].1, tv.endpoint().port.unwrap().to_string());
        assert_eq!(tv.paired_clients(), 1);

        let d = driver(&tv, &stored[0].1).await;
        d.remote().unwrap().send(RemoteKey::Select).unwrap();
        eventually("a key with the stored credentials", || tv.presses() == [HidCommand::Select]).await;
    }
}
