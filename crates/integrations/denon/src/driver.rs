//! The Denon driver: the receiver as global volume, inputs and power, its own menus under the buttons, and what its network
//! player plays on the screen.

use crate::link::TOP;
use crate::{commands, connect, sound, Endpoint, Link, Order, Receiver, State};
use r3cui_sdk::api::*;
use r3cui_sdk::run::follow;
use r3cui_sdk::DriverEntry;
use tokio::sync::{mpsc, watch};

pub mod field {
    pub const HOST: &str = "host";
    pub const FINE: &str = "fine_volume";
}

pub static SPEC: Spec = Spec {
    id: "denonavr",
    name: "Denon AVR",
    trademark: Trademark::Registered,
    // A receiver drawn for r3cui: the makers' logos are theirs.
    icon: "M3 5h18a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2H3a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2zM4 18h3v1.5H4zM17 18h3v1.5h-3zM7 8.5a3 3 0 1 0 0 6 3 3 0 0 0 0-6zM7 10.3a1.2 1.2 0 0 1 0 2.4 1.2 1.2 0 0 1 0-2.4zM12 8.5v3h8v-3zM12 13.3v1.5h1.5v-1.5zM15.2 13.3v1.5h1.5v-1.5zM18.4 13.3v1.5h1.6v-1.5z",
    fields: &[
        Field { key: field::HOST, label: "Address", kind: FieldKind::Text, required: true, default: None },
        Field { key: field::FINE, label: "Volume in half steps", kind: FieldKind::Toggle, required: false, default: None },
    ],
    provides: Provides { remote: true, ui: true, volume: true, source: true, power: true, actions: &[TargetKind::Command], ..Provides::NOTHING },
    address: Some(field::HOST),
    pairing: None,
    many: false,
    taught: None,
    apps: &[],
};

/// What the app lists to carry this integration.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| std::sync::Arc::new(Denon::start(e)) };

/// Level 0 in decibels.
const FLOOR_DB: i32 = -80;

pub struct Denon {
    status: watch::Receiver<Status>,
    remote: mpsc::UnboundedSender<RemoteKey>,
    volume: VolumePort,
    source: SourcePort,
    power: PowerPort,
    ui: UiPort,
    sound: watch::Receiver<Sound>,
    receiver: Option<Receiver>,
}

impl Denon {
    pub fn start(entry: &DriverEntry) -> Self {
        Self::at(entry.text(field::HOST).map(Endpoint::new), entry.flag(field::FINE))
    }

    /// Starts on a given endpoint, which may have ports of its own. The volume goes by a whole decibel unless it is `fine`.
    pub fn at(endpoint: Option<Endpoint>, fine: bool) -> Self {
        let (remote, mut keys) = mpsc::unbounded_channel();
        let (volume_view, volume_intents, volume) = port(None);
        let (source_view, source_intents, source) = port(None);
        let (power_view, power_intents, power) = port(None);
        let (stage, mut ui_intents, ui) = port(Stage::default());
        let (sound_view, sound) = watch::channel(Sound::default());
        let Some(at) = endpoint else {
            let status = watch::channel(Status::with(Health::NotSetUp, "Address missing")).1;
            return Self { status, remote, volume, source, power, ui, sound, receiver: None };
        };
        let receiver = connect(at);
        let (status_tx, status) = watch::channel(Status::new(Health::Connecting));
        follow(receiver.watch(), status_tx, |s: &State| status_of(s.link));
        follow(receiver.watch(), volume_view, volume_of);
        follow(receiver.watch(), source_view, sources_of);
        follow(receiver.watch(), power_view, |s: &State| s.on.map(|on| Power { on }));
        follow(receiver.watch(), stage, stage_of);
        follow(receiver.watch(), sound_view, sound::of);
        pass_on(&receiver, volume_intents, move |i| match i {
            VolumeIntent::Up if !fine => Order::Louder,
            VolumeIntent::Down if !fine => Order::Quieter,
            VolumeIntent::Up => Order::VolumeUp,
            VolumeIntent::Down => Order::VolumeDown,
            VolumeIntent::Set(level) => Order::Volume(level),
            VolumeIntent::Mute(on) => Order::Mute(on),
        });
        pass_on(&receiver, source_intents, |SourceIntent::Select(name)| Order::Input(name));
        pass_on(&receiver, power_intents, |PowerIntent::Set(on)| Order::Power(on));
        tokio::spawn({
            let receiver = receiver.clone();
            async move {
                while let Some(key) = keys.recv().await {
                    receiver.order(Order::Key(key));
                }
            }
        });
        tokio::spawn({
            let receiver = receiver.clone();
            async move {
                while let Some(intent) = ui_intents.recv().await {
                    match intent {
                        UiIntent::Shown(shown) => receiver.look(shown),
                        UiIntent::PlayPause => receiver.order(Order::Key(RemoteKey::PlayPause)),
                        // The receiver tells no position, and its player has nothing to choose from or to browse here.
                        UiIntent::Seek(_) | UiIntent::Audio(_) | UiIntent::Subtitle(_) | UiIntent::Focus(_) | UiIntent::Select | UiIntent::Back | UiIntent::NowPlaying | UiIntent::Picked | UiIntent::Browse(_) | UiIntent::Look(_) => {}
                    }
                }
            }
        });
        Self { status, remote, volume, source, power, ui, sound, receiver: Some(receiver) }
    }
}

/// Hands what a port is asked for on to the receiver.
fn pass_on<I: Send + 'static>(receiver: &Receiver, mut intents: mpsc::UnboundedReceiver<I>, order: impl Fn(I) -> Order + Send + 'static) {
    let receiver = receiver.clone();
    tokio::spawn(async move {
        while let Some(intent) = intents.recv().await {
            receiver.order(order(intent));
        }
    });
}

impl Driver for Denon {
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

    fn sound(&self) -> Option<watch::Receiver<Sound>> {
        self.receiver.as_ref().map(|_| self.sound.clone())
    }

    fn activate(&self, target: &str) -> Option<ActivatePort> {
        let receiver = self.receiver.clone()?;
        let line = commands::line(target, receiver.state().brand)?;
        let (tx, mut rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(Activate) = rx.recv().await {
                receiver.order(Order::Say(line.clone()));
            }
        });
        Some(tx)
    }

    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        let brand = self.receiver.as_ref().map(|r| r.state().brand).unwrap_or_default();
        Box::pin(async move { if kind == TargetKind::Command { commands::list(brand) } else { Vec::new() } })
    }
}

fn status_of(link: Link) -> Status {
    match link {
        Link::Connecting => Status::new(Health::Connecting),
        Link::Up => Status::new(Health::Up),
        Link::Refused => Status::with(Health::Down, "Refused, maybe in use"),
        Link::Down => Status::new(Health::Down),
    }
}

fn volume_of(s: &State) -> Option<Volume> {
    Some(Volume { level: s.volume? / 10, max: s.limit.unwrap_or(TOP), muted: s.muted, floor_db: Some(FLOOR_DB), blind: false })
}

/// Not before the names are known: an input that changes its name looks like another one to whoever follows.
fn sources_of(s: &State) -> Option<Sources> {
    if s.inputs.is_empty() || s.input.is_none() {
        return None;
    }
    Some(Sources { current: s.input_name().unwrap_or_default(), list: s.inputs.iter().filter(|i| i.used).map(|i| i.name.clone()).collect() })
}

/// What the network player plays, while it does.
fn stage_of(s: &State) -> Stage {
    let media = s.track.as_ref().map(|t| Media {
        subtitle: [t.artist.as_str(), t.album.as_str()].into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" · "),
        paused: s.paused,
        // The receiver does not tell how far it is, or how long it runs.
        measured_at: t.since,
        poster: t.cover.clone(),
        song: (!t.artist.is_empty()).then(|| Song { artist: t.artist.clone(), album: t.album.clone() }),
        ..Media::titled(&t.title)
    });
    Stage { media, ..Stage::default() }
}
