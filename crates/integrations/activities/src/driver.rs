//! The Activities driver: the activities set up in the remote's own web configurator, as inputs and power. Picking one
//! starts it, power turns off what is on, and the buttons send what the activity has on them. The steps stay the
//! remote's, whose core runs them.

use crate::board::{Board, Order};
use r3cui_sdk::activities::{Activities as Remote, List};
use r3cui_sdk::api::*;
use r3cui_sdk::run::in_order;
use r3cui_sdk::DriverEntry;
use std::sync::Arc;
use tokio::sync::{mpsc, watch};

pub mod field {
    /// The activity used last, by the core's id: the one power starts.
    pub const LAST: &str = "last";
}

pub static SPEC: Spec = Spec {
    id: "activities",
    name: "Activities",
    trademark: Trademark::None,
    // Three devices and a play sign, drawn for r3cui.
    icon: "M5 3h4a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM15 3h4a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2h-4a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2zM5 13h4a2 2 0 0 1 2 2v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4a2 2 0 0 1 2-2zM13.6 14a1 1 0 0 1 1.52-.85l5 3a1 1 0 0 1 0 1.7l-5 3A1 1 0 0 1 13.6 20z",
    fields: &[Field { key: field::LAST, label: "Last used", kind: FieldKind::Credential, required: false, default: None }],
    provides: Provides { remote: true, volume: true, source: true, power: true, own_keys: true, actions: &[TargetKind::Command], ..Provides::NOTHING },
    address: None,
    pairing: None,
    many: false,
    taught: None,
    apps: &[],
};

/// What the app lists to carry this integration.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| Arc::new(Activities::start(e)) };

/// What a key can run when held: these before an activity's id, or all of them turned off.
const START: &str = "command.start/";
const STOP: &str = "command.stop/";
const STOP_ALL: &str = "command.stop-all";

const NONE_YET: &str = "No activities yet";

/// The core's names for the volume keys; `button_of` has the others.
const VOLUME_UP: &str = "VOLUME_UP";
const VOLUME_DOWN: &str = "VOLUME_DOWN";
const MUTE: &str = "MUTE";

fn button_of(key: RemoteKey) -> &'static str {
    match key {
        RemoteKey::Up => "DPAD_UP",
        RemoteKey::Down => "DPAD_DOWN",
        RemoteKey::Left => "DPAD_LEFT",
        RemoteKey::Right => "DPAD_RIGHT",
        RemoteKey::Select => "DPAD_MIDDLE",
        RemoteKey::Back => "BACK",
        RemoteKey::Home => "HOME",
        RemoteKey::Menu => "MENU",
        RemoteKey::ChannelUp => "CHANNEL_UP",
        RemoteKey::ChannelDown => "CHANNEL_DOWN",
        RemoteKey::Previous => "PREV",
        RemoteKey::PlayPause => "PLAY",
        RemoteKey::Next => "NEXT",
        RemoteKey::Stop => "STOP",
        RemoteKey::Record => "RECORD",
    }
}

/// What the ports ask for, one after the other.
enum Ask {
    /// By the name it has in the list of inputs.
    Pick(String),
    Start(String),
    Stop(String),
    Power(bool),
    Button(&'static str),
    /// The core would not do what was ordered.
    Refused(Order, String),
}

pub struct Activities {
    remote: watch::Sender<Option<Arc<dyn Remote>>>,
    asks: mpsc::UnboundedSender<Ask>,
    keys: mpsc::UnboundedSender<RemoteKey>,
    volume: VolumePort,
    source: SourcePort,
    power: PowerPort,
    status: watch::Receiver<Status>,
    progress: watch::Receiver<Option<Progress>>,
    under_way: watch::Receiver<bool>,
    /// Those that are on, by name.
    on: watch::Receiver<Vec<String>>,
    renewed: watch::Receiver<Paired>,
    /// Every activity's id and name.
    all: watch::Receiver<Vec<(String, String)>>,
}

impl Activities {
    pub fn start(entry: &DriverEntry) -> Self {
        let (asks, asked) = mpsc::unbounded_channel();
        let (keys, presses) = mpsc::unbounded_channel();
        forward(presses, asks.clone(), |key| Some(Ask::Button(button_of(key))));

        // An activity never says how loud it is: the mute shown is what was last sent.
        let blind = |muted| Volume { level: 0, max: 100, muted, floor_db: None, blind: true };
        let (volume_view, volume_intents, volume) = port(Some(blind(false)));
        forward(volume_intents, asks.clone(), move |intent| {
            let (button, muted) = match intent {
                VolumeIntent::Up => (VOLUME_UP, false),
                VolumeIntent::Down => (VOLUME_DOWN, false),
                VolumeIntent::Mute(muted) => (MUTE, muted),
                VolumeIntent::Set(_) => return None,
            };
            show(&volume_view, Some(blind(muted)));
            Some(Ask::Button(button))
        });
        let (sources, source_intents, source) = port(None);
        forward(source_intents, asks.clone(), |SourceIntent::Select(name)| Some(Ask::Pick(name)));
        let (is_on, power_intents, power) = port(None);
        forward(power_intents, asks.clone(), |PowerIntent::Set(on)| Some(Ask::Power(on)));

        let (health, status) = watch::channel(Status::new(Health::Connecting));
        let (going, progress) = watch::channel(None);
        let (busy, under_way) = watch::channel(false);
        let (last, renewed) = watch::channel(Vec::new());
        let (named, all) = watch::channel(Vec::new());
        let (up, on) = watch::channel(Vec::new());
        let views = Views { status: health, sources, power: is_on, progress: going, under_way: busy, on: up, last, all: named };
        let remote = watch::channel(None).0;
        let desk = Desk { board: Board::new(entry.text(field::LAST)), remote: remote.subscribe(), list: None, asks: asks.downgrade(), views };
        tokio::spawn(desk.run(asked));
        Self { remote, asks, keys, volume, source, power, status, progress, under_way, on, renewed, all }
    }
}

/// Asks what a port is asked, for as long as the driver runs.
fn forward<I: Send + 'static>(mut intents: mpsc::UnboundedReceiver<I>, asks: mpsc::UnboundedSender<Ask>, mut ask: impl FnMut(I) -> Option<Ask> + Send + 'static) {
    tokio::spawn(async move {
        while let Some(intent) = intents.recv().await {
            if ask(intent).is_some_and(|ask| asks.send(ask).is_err()) {
                return;
            }
        }
    });
}

/// Puts a value on show, if it is another one.
fn show<T: PartialEq>(view: &watch::Sender<T>, now: T) {
    view.send_if_modified(|v| {
        let changed = *v != now;
        *v = now;
        changed
    });
}

struct Views {
    status: watch::Sender<Status>,
    sources: watch::Sender<Option<Sources>>,
    power: watch::Sender<Option<Power>>,
    progress: watch::Sender<Option<Progress>>,
    under_way: watch::Sender<bool>,
    on: watch::Sender<Vec<String>>,
    last: watch::Sender<Paired>,
    all: watch::Sender<Vec<(String, String)>>,
}

/// The driver's one task: everything asked for passes over it, and everything shown comes from its board.
struct Desk {
    board: Board,
    remote: watch::Receiver<Option<Arc<dyn Remote>>>,
    list: Option<watch::Receiver<List>>,
    asks: mpsc::WeakUnboundedSender<Ask>,
    views: Views,
}

/// The list's next change. There is none while the remote's core is away.
async fn changed(list: &mut Option<watch::Receiver<List>>) -> bool {
    match list {
        Some(list) => list.changed().await.is_ok(),
        None => std::future::pending().await,
    }
}

impl Desk {
    async fn run(mut self, mut asked: mpsc::UnboundedReceiver<Ask>) {
        loop {
            tokio::select! {
                handed = self.remote.changed() => {
                    if handed.is_err() {
                        return;
                    }
                    self.list = self.remote.borrow_and_update().as_ref().map(|r| r.list());
                }
                open = changed(&mut self.list) => if !open {
                    self.list = None;
                },
                Some(ask) = asked.recv() => {
                    self.look();
                    self.act(ask).await;
                }
            }
            self.look();
            self.show();
        }
    }

    /// Takes in the list as it stands. What was last listed is kept while the core is away.
    fn look(&mut self) {
        let listed = self.list.as_mut().and_then(|l| l.borrow_and_update().clone());
        let status = match listed {
            None => Status::new(Health::Connecting),
            Some(Err(why)) => Status::with(Health::Down, why),
            Some(Ok(all)) => {
                let none = all.is_empty();
                self.board.listed(all);
                if none { Status::with(Health::NotSetUp, NONE_YET) } else { Status::new(Health::Up) }
            }
        };
        show(&self.views.status, status);
    }

    fn show(&self) {
        if self.views.status.borrow().health == Health::Connecting {
            return;
        }
        // Before the activity is said to be the one on now: whoever waits for it to be on then knows that it is not yet.
        show(&self.views.under_way, self.board.is_under_way());
        show(&self.views.on, self.board.on());
        show(&self.views.sources, Some(self.board.sources()));
        show(&self.views.power, Some(Power { on: self.board.is_on() }));
        show(&self.views.progress, self.board.progress());
        show(&self.views.last, self.board.current().map(|id| (field::LAST, id.to_string())).into_iter().collect());
        show(&self.views.all, self.board.all());
    }

    async fn act(&mut self, ask: Ask) {
        let Some(remote) = self.remote.borrow().clone() else {
            tracing::info!("activities: the remote's core is away");
            return;
        };
        let orders = match ask {
            Ask::Pick(name) => self.board.pick(&name).into_iter().collect(),
            Ask::Start(id) => self.board.start(&id).into_iter().collect(),
            Ask::Stop(id) => self.board.stop(&id).into_iter().collect(),
            Ask::Power(on) => self.board.power(on),
            Ask::Refused(order, why) => {
                self.board.refused(&order, why);
                return;
            }
            Ask::Button(button) => {
                let Some(id) = self.board.current().map(str::to_string) else { return };
                let press = remote.press(&id, button);
                let sent = async move { press.await.map(|any| if !any { tracing::info!("{id} has nothing on {button}") }) };
                return in_order(format!("activity button {button}"), sent).await;
            }
        };
        for order in orders {
            tracing::info!("activity {}: {}", order.id, if order.on { "start" } else { "turn off" });
            let (answer, asks) = (remote.set(&order.id, order.on), self.asks.clone());
            tokio::spawn(async move {
                if let Err(why) = answer.await {
                    tracing::warn!("activity {}: {why}", order.id);
                    if let Some(asks) = asks.upgrade() {
                        let _ = asks.send(Ask::Refused(order, why));
                    }
                }
            });
        }
    }
}

impl Driver for Activities {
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
        Some(self.keys.clone())
    }

    fn activate(&self, target: &str) -> Option<ActivatePort> {
        let target = target.to_string();
        let ask = move || match (target.strip_prefix(START), target.strip_prefix(STOP)) {
            (Some(id), _) => Some(Ask::Start(id.to_string())),
            (_, Some(id)) => Some(Ask::Stop(id.to_string())),
            _ => (target == STOP_ALL).then_some(Ask::Power(false)),
        };
        ask()?;
        let (tx, activations) = mpsc::unbounded_channel();
        forward(activations, self.asks.clone(), move |Activate| ask());
        Some(tx)
    }

    fn activities(&self, remote: Option<Arc<dyn Remote>>) {
        self.remote.send_replace(remote);
    }

    fn progress(&self) -> Option<watch::Receiver<Option<Progress>>> {
        Some(self.progress.clone())
    }

    fn under_way(&self) -> Option<watch::Receiver<bool>> {
        Some(self.under_way.clone())
    }

    fn inputs_on(&self) -> Option<watch::Receiver<Vec<String>>> {
        Some(self.on.clone())
    }

    /// Not a credential, but kept the same way: the activity power starts, from one day to the next.
    fn renewed(&self) -> Option<watch::Receiver<Paired>> {
        Some(self.renewed.clone())
    }

    /// Each activity has the mark its own name suggests.
    fn mark(&self, _input: &str) -> &'static str {
        ""
    }

    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        let all = if kind == TargetKind::Command { self.all.borrow().clone() } else { Vec::new() };
        Box::pin(async move {
            let starts = all.iter().map(|(id, name)| Target { id: format!("{START}{id}"), name: format!("Start {name}") });
            let stops = all.iter().map(|(id, name)| Target { id: format!("{STOP}{id}"), name: format!("Stop {name}") });
            let stop_all = (!all.is_empty()).then(|| Target { id: STOP_ALL.into(), name: "Stop everything".into() });
            starts.chain(stops).chain(stop_all).collect()
        })
    }
}
