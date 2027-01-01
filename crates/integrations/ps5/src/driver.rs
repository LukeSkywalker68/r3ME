//! The PlayStation 5 driver: a controller's buttons in an input's remote slot, and waking and rest mode as global power. What plays
//! there is not its to say: an activity has that from the PlayStation Network integration of the original UI.

use crate::{account, discovery, pair, Button, Console, Credentials, Endpoint, Error, Session, PIN_LEN};
use r3cui_sdk::activities::{names, Activities, List, State};
use r3cui_sdk::api::*;
use r3cui_sdk::DriverEntry;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;
use tokio::time::{sleep_until, Instant};

pub mod field {
    pub const HOST: &str = "host";
    pub const ACCOUNT: &str = "account";
    /// The activity it is played with, by the core's id.
    pub const ACTIVITY: &str = "activity";
    pub const CREDENTIALS: &str = "credentials";
}

pub static SPEC: Spec = Spec {
    id: "ps5",
    name: "PlayStation 5",
    trademark: Trademark::Registered,
    // Sony's mark, from the simple-icons set (CC0).
    icon: "M8.984 2.596v17.547l3.915 1.261V6.688c0-.69.304-1.151.794-.991.636.18.76.814.76 1.505v5.875c2.441 1.193 4.362-.002 4.362-3.152 0-3.237-1.126-4.675-4.438-5.827-1.307-.448-3.728-1.186-5.39-1.502zm4.656 16.241l6.296-2.275c.715-.258.826-.625.246-.818-.586-.192-1.637-.139-2.357.123l-4.205 1.5V14.98l.24-.085s1.201-.42 2.913-.615c1.696-.18 3.785.03 5.437.661 1.848.601 2.04 1.472 1.576 2.072-.465.6-1.622 1.036-1.622 1.036l-8.544 3.107V18.86zM1.807 18.6c-1.9-.545-2.214-1.668-1.352-2.32.801-.586 2.16-1.052 2.16-1.052l5.615-2.013v2.313L4.205 17c-.705.271-.825.632-.239.826.586.195 1.637.15 2.343-.12L8.247 17v2.074c-.12.03-.256.044-.39.073-1.939.331-3.996.196-6.038-.479z",
    fields: &[
        Field { key: field::HOST, label: "Address", kind: FieldKind::Text, required: true, default: None },
        Field { key: field::ACCOUNT, label: "Account ID or sign-in address", kind: FieldKind::Text, required: true, default: None },
        Field { key: field::ACTIVITY, label: "Activity", kind: FieldKind::Target(TargetKind::Activity), required: false, default: None },
        Field { key: field::CREDENTIALS, label: "Credentials", kind: FieldKind::Credential, required: false, default: None },
    ],
    provides: Provides { remote: true, power: true, actions: &[TargetKind::Command], ..Provides::NOTHING },
    address: Some(field::HOST),
    pairing: Some(Pairing::Typed { code_len: PIN_LEN }),
    many: false,
    taught: None,
    apps: &[],
};

pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| Arc::new(Ps5::start(e)) };

/// How often it is asked how it is, and how often while it is waking or going to rest.
const LOOKS_EVERY: Duration = Duration::from_secs(10);
const LOOKS_SOON: Duration = Duration::from_secs(2);
/// That takes it up to so long. A real one is silent for most of it, and does not hear that it is to wake then.
const TURNS_WITHIN: Duration = Duration::from_secs(90);
/// Without a press for so long the session is given up. While it is there the PS5 sends its picture, and nobody else can have one.
const IDLE: Duration = Duration::from_secs(60);
/// The PS button is held for so long to go to the home screen. Tapped, it opens the control centre.
const HOLDS_HOME: Duration = Duration::from_millis(1200);
/// Any other is down for so long.
const TAP: Duration = Duration::from_millis(80);

/// Id, name and button of what a key or a button of the user's own can be set to, beside those of the remote.
const COMMANDS: [(&str, &str, Button); 15] = [
    ("command.cross", "Cross", Button::Cross),
    ("command.circle", "Circle", Button::Circle),
    ("command.square", "Square", Button::Square),
    ("command.triangle", "Triangle", Button::Triangle),
    ("command.l1", "L1", Button::L1),
    ("command.r1", "R1", Button::R1),
    ("command.l2", "L2", Button::L2),
    ("command.r2", "R2", Button::R2),
    ("command.l3", "L3", Button::L3),
    ("command.r3", "R3", Button::R3),
    ("command.options", "Options", Button::Options),
    ("command.create", "Create", Button::Create),
    ("command.touchpad", "Touchpad", Button::Touchpad),
    ("command.home", "Home screen", Button::Ps),
    ("command.control_center", "Control centre", Button::Ps),
];
const WAKE: (&str, &str) = ("command.wake", "Turn on");
const REST: (&str, &str) = ("command.rest", "Rest mode");

/// It was asked to be on, or to rest, and has until then.
#[derive(Debug, Clone, Copy)]
struct Turn {
    on: bool,
    until: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Order {
    Press(Button),
    /// To its home screen; or out of rest mode, as on a controller.
    Home,
    Power(bool),
}

fn order_of(target: &str) -> Option<Order> {
    match target {
        t if t == WAKE.0 => Some(Order::Power(true)),
        t if t == REST.0 => Some(Order::Power(false)),
        "command.home" => Some(Order::Home),
        t => COMMANDS.iter().find(|(id, ..)| *id == t).map(|(.., button)| Order::Press(*button)),
    }
}

fn button(key: RemoteKey) -> Option<Order> {
    Some(Order::Press(match key {
        RemoteKey::Up => Button::Up,
        RemoteKey::Down => Button::Down,
        RemoteKey::Left => Button::Left,
        RemoteKey::Right => Button::Right,
        RemoteKey::Select | RemoteKey::PlayPause => Button::Cross,
        RemoteKey::Back => Button::Circle,
        RemoteKey::Menu => Button::Options,
        RemoteKey::Previous | RemoteKey::ChannelDown => Button::L1,
        RemoteKey::Next | RemoteKey::ChannelUp => Button::R1,
        RemoteKey::Record => Button::Create,
        RemoteKey::Home => return Some(Order::Home),
        RemoteKey::Stop => return None,
    }))
}

/// How it is, as far as it told.
#[derive(Debug, Clone, Default, PartialEq)]
struct Seen {
    console: Option<Console>,
    /// It was asked, and did not answer.
    is_away: bool,
    /// Why there was no session the last time, and when that was.
    trouble: Option<(Error, Instant)>,
}

/// So long that is told. Whoever had the PS5 may be gone by then.
const TOLD_FOR: Duration = Duration::from_secs(60);

fn status_of(s: &Seen) -> Status {
    // It is there all the same, and can be sent to rest or woken.
    let told = |why: &str| Status::with(Health::Up, why);
    match s.trouble.as_ref().map(|(why, _)| why) {
        None => {}
        Some(Error::Forgotten | Error::NoSuchAccount) => return Status::with(Health::NotPaired, "Link it again"),
        Some(Error::InUse) => return told("Remote Play is in use"),
        Some(Error::Passcode) => return told("Its user has a passcode"),
        Some(Error::Refused(why)) => return told(&format!("Remote Play: {why}")),
        Some(_) => return told("Remote Play does not answer"),
    }
    Status::new(if s.is_away { Health::Down } else if s.console.is_some() { Health::Up } else { Health::Connecting })
}

pub struct Ps5 {
    endpoint: Option<Endpoint>,
    account: Option<String>,
    status: watch::Receiver<Status>,
    remote: mpsc::UnboundedSender<RemoteKey>,
    power: PowerPort,
    orders: mpsc::UnboundedSender<Order>,
    /// The activity picked, and the core that has it.
    activity: Option<String>,
    core: Mutex<Option<Arc<dyn Activities>>>,
    comes_along: Mutex<Option<AbortHandle>>,
    /// What was typed for the account, and which that is: Sony tells it once for each sign-in, and linking may take several tries.
    known: Arc<Mutex<Option<(String, String)>>>,
}

impl Drop for Ps5 {
    fn drop(&mut self) {
        self.comes_along.lock().unwrap().iter().for_each(AbortHandle::abort);
    }
}

impl Ps5 {
    pub fn start(entry: &DriverEntry) -> Self {
        Self::at(entry.text(field::HOST).map(Endpoint::from), entry)
    }

    /// Starts on a given endpoint, which may have other ports.
    pub fn at(endpoint: Option<Endpoint>, entry: &DriverEntry) -> Self {
        let (remote, mut keys) = mpsc::unbounded_channel();
        let (power_view, mut power_intents, power) = port(None);
        let (orders, inbox) = mpsc::unbounded_channel();
        let this = |status| Self { endpoint: endpoint.clone(), account: entry.text(field::ACCOUNT), status, remote: remote.clone(), power: power.clone(), orders: orders.clone(), activity: entry.text(field::ACTIVITY).filter(|a| !a.is_empty()), core: Mutex::default(), comes_along: Mutex::default(), known: Arc::default() };
        let Some(at) = endpoint.clone() else { return this(watch::channel(Status::with(Health::NotSetUp, "Address missing")).1) };
        let credentials = match entry.text(field::CREDENTIALS).map(|kept| kept.parse::<Credentials>()) {
            Some(Ok(credentials)) => credentials,
            None => return this(watch::channel(Status::new(Health::NotPaired)).1),
            Some(Err(e)) => {
                tracing::warn!("ps5 {}: {e}", at.host);
                return this(watch::channel(Status::with(Health::NotPaired, "Link it again")).1);
            }
        };
        let (seen, view) = watch::channel(Seen::default());
        let (status_view, status) = watch::channel(Status::new(Health::Connecting));
        r3cui_sdk::run::follow(view.clone(), status_view, status_of);
        r3cui_sdk::run::follow(view, power_view, |s: &Seen| s.console.as_ref().map(|c| Power { on: c.on }));
        tokio::spawn({
            let orders = orders.clone();
            async move {
                loop {
                    let order = tokio::select! {
                        key = keys.recv() => match key { Some(key) => button(key), None => return },
                        intent = power_intents.recv() => match intent { Some(PowerIntent::Set(on)) => Some(Order::Power(on)), None => return },
                    };
                    order.map(|order| orders.send(order));
                }
            }
        });
        let (turn, turns) = watch::channel(None);
        let seen = Arc::new(seen);
        tokio::spawn(look(at.clone(), credentials.clone(), seen.clone(), turns));
        tokio::spawn(Player { at, credentials, seen, turn, session: None, took_time: false }.run(inbox));
        this(status)
    }

    fn list(&self) -> Option<watch::Receiver<List>> {
        self.core.lock().unwrap().as_ref().map(|core| core.list())
    }
}

/// Asks it how it is, for as long as anybody wants to know, and has it wake until it has.
async fn look(at: Endpoint, credentials: Credentials, seen: Arc<watch::Sender<Seen>>, mut turns: watch::Receiver<Option<Turn>>) {
    while !seen.is_closed() {
        let now = discovery::look(&at).await;
        // Until it is as it was asked to be, what it says is of before, if it says anything.
        let is_there = |turn: &Turn| now.as_ref().is_ok_and(|c| c.on == turn.on);
        let turning = (*turns.borrow_and_update()).filter(|turn| Instant::now() < turn.until && !is_there(turn));
        if turning.is_some_and(|turn| turn.on) {
            let _ = discovery::wake(&at, &credentials).await;
        }
        seen.send_if_modified(|s| {
            let was = s.clone();
            match now {
                _ if turning.is_some() => {}
                // Whoever had it may be gone once it was off.
                Ok(console) => {
                    let stays = |(why, since): &(Error, Instant)| *why == Error::Forgotten || console.on && since.elapsed() < TOLD_FOR;
                    *s = Seen { trouble: s.trouble.take().filter(stays), console: Some(console), is_away: false };
                }
                Err(_) => (s.console, s.is_away) = (None, true),
            }
            *s != was
        });
        tokio::select! {
            () = tokio::time::sleep(if turning.is_some() { LOOKS_SOON } else { LOOKS_EVERY }) => {}
            turned = turns.changed() => if turned.is_err() { return },
        }
    }
}

/// Does what is asked for, one after the other.
struct Player {
    at: Endpoint,
    credentials: Credentials,
    seen: Arc<watch::Sender<Seen>>,
    turn: watch::Sender<Option<Turn>>,
    session: Option<Session>,
    /// The last order took its time. What was pressed meanwhile was meant to hurry it.
    took_time: bool,
}

impl Player {
    async fn run(mut self, mut orders: mpsc::UnboundedReceiver<Order>) {
        let mut idle = Instant::now();
        loop {
            let order = tokio::select! {
                order = orders.recv() => order,
                () = sleep_until(idle), if self.session.is_some() => {
                    self.session = None;
                    continue;
                }
            };
            let Some(order) = order else { return };
            if let Err(e) = self.carry_out(order).await {
                tracing::warn!("ps5 {}: {order:?}: {e}", self.at.host);
            }
            if std::mem::take(&mut self.took_time) {
                while let Ok(late) = orders.try_recv() {
                    if let Order::Power(on) = late {
                        let _ = self.carry_out(Order::Power(on)).await;
                    }
                }
            }
            idle = Instant::now() + IDLE;
        }
    }

    async fn carry_out(&mut self, order: Order) -> crate::Result<()> {
        let (is_away, is_on) = { let s = self.seen.borrow(); (s.is_away, s.console.as_ref().is_some_and(|c| c.on)) };
        let rests = is_away || !is_on && self.seen.borrow().console.is_some();
        match order {
            Order::Power(true) => self.wake().await,
            Order::Home if rests => self.wake().await,
            Order::Power(false) if rests => Ok(()),
            Order::Power(false) => {
                let went = self.session().await?.rest().await;
                (self.session, self.took_time) = (None, true);
                if went {
                    // Before it says so itself: nothing is to open a session with it now.
                    self.seen.send_modify(|s| s.console.iter_mut().for_each(|c| c.on = false));
                    self.turns_to(false);
                }
                if went { Ok(()) } else { Err(Error::NoAnswer) }
            }
            Order::Press(_) if rests => Err(Error::NotOn),
            Order::Home => self.press(Button::Ps, HOLDS_HOME).await,
            Order::Press(button) => self.press(button, TAP).await,
        }
    }

    async fn press(&mut self, button: Button, time: Duration) -> crate::Result<()> {
        let went = self.session().await?.hold(button, time);
        if went { Ok(()) } else { Err(Error::NoAnswer) }
    }

    async fn wake(&self) -> crate::Result<()> {
        self.turns_to(true);
        discovery::wake(&self.at, &self.credentials).await
    }

    fn turns_to(&self, on: bool) {
        self.turn.send_replace(Some(Turn { on, until: Instant::now() + TURNS_WITHIN }));
    }

    async fn session(&mut self) -> crate::Result<&Session> {
        if self.session.as_ref().is_none_or(|s| !s.is_open()) {
            (self.session, self.took_time) = (None, true);
            let opened = Session::open(&self.at, &self.credentials).await;
            let trouble = opened.as_ref().err().map(|e| (e.clone(), Instant::now()));
            self.seen.send_if_modified(|s| std::mem::replace(&mut s.trouble, trouble.clone()) != trouble);
            self.session = Some(opened?);
            tracing::info!("ps5 {}: a session is open", self.at.host);
        }
        Ok(self.session.as_ref().expect("it is there now"))
    }
}

/// Wakes it as its activity comes on.
async fn come_along(activity: String, mut list: watch::Receiver<List>, orders: mpsc::WeakUnboundedSender<Order>) {
    let mut was_on = None;
    loop {
        let state = match &*list.borrow_and_update() {
            Some(Ok(all)) => all.iter().find(|a| a.id == activity).map(|a| a.state.clone()),
            _ => None,
        };
        let is_on = match state {
            // Its steps run as it goes off, too.
            Some(State::On) => Some(true),
            Some(State::Off) => Some(false),
            _ => was_on,
        };
        if (was_on, is_on) == (Some(false), Some(true)) {
            let Some(orders) = orders.upgrade() else { return };
            let _ = orders.send(Order::Power(true));
        }
        was_on = is_on;
        if list.changed().await.is_err() {
            return;
        }
    }
}

/// What to do about it, for who links it.
fn failed(e: &Error) -> PairError {
    PairError::Failed(match e {
        Error::NoAnswer | Error::Io(_) => "The PS5 does not answer. Is it on, and is this its address?".into(),
        Error::NotOn => "Turn the PS5 on first.".into(),
        Error::NoCode => "Open Settings, System, Remote Play, Link Device on the PS5 first. It shows a number there.".into(),
        Error::NoAccount => "This is no account ID. A PSN name does not work: sign in at Sony, and use the address of the page that says “redirect”.".into(),
        Error::NoSuchAccount => "This account is not on the PS5. Sign in there with it first.".into(),
        Error::Refused(why) => format!("The PS5 was not linked: {why}."),
        e => format!("The PS5 was not linked: {e}."),
    })
}

struct Linking {
    at: Endpoint,
    account: String,
}

impl Pairer for Linking {
    fn finish<'a>(&'a mut self, code: &'a str) -> Pin<Box<dyn Future<Output = Result<Paired, PairError>> + Send + 'a>> {
        Box::pin(async move {
            match pair(&self.at, &self.account, code).await {
                Ok(credentials) => Ok(vec![(field::ACCOUNT, self.account.clone()), (field::CREDENTIALS, credentials.to_string())]),
                Err(Error::WrongCode) => Err(PairError::WrongCode),
                Err(e) => Err(failed(&e)),
            }
        })
    }
}

impl Driver for Ps5 {
    fn spec(&self) -> &'static Spec {
        &SPEC
    }

    fn status(&self) -> watch::Receiver<Status> {
        self.status.clone()
    }

    fn remote(&self) -> Option<mpsc::UnboundedSender<RemoteKey>> {
        Some(self.remote.clone())
    }

    fn power(&self, _target: &str) -> Option<PowerPort> {
        Some(self.power.clone())
    }

    fn pair(&self) -> Option<PairStart> {
        let (at, typed, known) = (self.endpoint.clone()?, self.account.clone()?, self.known.clone());
        Some(Box::pin(async move {
            if !discovery::look(&at).await.map_err(|e| failed(&e))?.on {
                return Err(failed(&Error::NotOn));
            }
            let before = known.lock().unwrap().clone().filter(|(of, _)| *of == typed).map(|(_, account)| account);
            let account = match before {
                Some(account) => account,
                None => account::id_of(&typed).await.map_err(|e| failed(&e))?,
            };
            *known.lock().unwrap() = Some((typed, account.clone()));
            Ok(Box::new(Linking { at, account }) as Box<dyn Pairer>)
        }))
    }

    fn activate(&self, target: &str) -> Option<ActivatePort> {
        let (order, orders) = (order_of(target)?, self.orders.clone());
        let (tx, mut rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Some(Activate) = rx.recv().await {
                let _ = orders.send(order);
            }
        });
        Some(tx)
    }

    fn activities(&self, remote: Option<Arc<dyn Activities>>) {
        let now = self.activity.clone().zip(remote.as_ref()).map(|(activity, core)| tokio::spawn(come_along(activity, core.list(), self.orders.downgrade())).abort_handle());
        std::mem::replace(&mut *self.comes_along.lock().unwrap(), now).iter().for_each(AbortHandle::abort);
        *self.core.lock().unwrap() = remote;
    }

    fn activity(&self) -> Option<String> {
        let (activity, list) = (self.activity.as_ref()?, self.list()?);
        let list = list.borrow();
        let all = list.as_ref()?.as_ref().ok()?;
        let at = all.iter().position(|a| a.id == *activity)?;
        names(all).into_iter().nth(at)
    }

    fn targets(&self, kind: TargetKind) -> Targets<'_> {
        let list = self.list();
        Box::pin(async move {
            match kind {
                TargetKind::Command => COMMANDS.iter().map(|(id, name, _)| (*id, *name)).chain([WAKE, REST]).map(|(id, name)| Target { id: id.into(), name: name.into() }).collect(),
                TargetKind::Activity => {
                    let Some(mut list) = list else { return Vec::new() };
                    let _ = tokio::time::timeout(Duration::from_secs(5), list.wait_for(Option::is_some)).await;
                    let list = list.borrow();
                    let Some(Ok(all)) = &*list else { return Vec::new() };
                    all.iter().zip(names(all)).map(|(a, name)| Target { id: a.id.clone(), name }).collect()
                }
                _ => Vec::new(),
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{FakePs5, ACCOUNT};
    use r3cui_sdk::testing::{entry, until};

    const ID: &str = "578437695752307201";

    fn linked(ps5: &FakePs5) -> Ps5 {
        let credentials = ps5.link().to_string();
        Ps5::at(Some(ps5.endpoint()), &entry(&SPEC, &[(field::HOST, "127.0.0.1"), (field::ACCOUNT, ID), (field::CREDENTIALS, &credentials)]))
    }

    fn taps(all: &[Button]) -> Vec<(u8, bool)> {
        all.iter().flat_map(|b| [(*b as u8, true), (*b as u8, false)]).collect()
    }

    #[tokio::test]
    async fn it_is_linked_with_the_code_on_its_screen() {
        let ps5 = FakePs5::start().await;
        let driver = |account: &str| Ps5::at(Some(ps5.endpoint()), &entry(&SPEC, &[(field::HOST, "127.0.0.1"), (field::ACCOUNT, account)]));
        assert_eq!(driver(ID).status().borrow().health, Health::NotPaired);
        let why = |e: PairError| match e { PairError::Failed(why) => why, PairError::WrongCode => "wrong code".into() };
        assert!(why(driver("somebody").pair().unwrap().await.err().unwrap()).contains("A PSN name does not work"));
        let mut pairer = driver(ID).pair().unwrap().await.ok().unwrap();
        assert!(why(pairer.finish("12345678").await.unwrap_err()).contains("Link Device"), "it shows no code");
        ps5.show_code(Some(1_234_567));
        for wrong in ["12345678", "123", "abcdefgh"] {
            assert_eq!(pairer.finish(wrong).await.unwrap_err(), PairError::WrongCode, "{wrong}");
        }
        let paired = pairer.finish("01234567").await.unwrap();
        assert_eq!(paired[0], (field::ACCOUNT, ACCOUNT.to_string()));
        let mut stranger = driver("1").pair().unwrap().await.ok().unwrap();
        ps5.show_code(Some(1));
        assert!(why(stranger.finish("00000001").await.unwrap_err()).contains("not on the PS5"));
        // A sign-in at Sony is good once: it is not used up on a PS5 that is off, nor asked for again.
        ps5.set_on(false);
        let once = "https://remoteplay.dl.playstation.net/remoteplay/redirect?code=abc";
        let signed_in = driver(once);
        *signed_in.known.lock().unwrap() = Some((once.into(), ACCOUNT.into()));
        assert!(why(signed_in.pair().unwrap().await.err().unwrap()).contains("on first"));
        ps5.set_on(true);
        assert!(signed_in.pair().unwrap().await.is_ok());
        ps5.set_on(false);
        assert!(why(driver(ID).pair().unwrap().await.err().unwrap()).contains("on first"));
    }

    #[tokio::test]
    async fn the_keys_are_those_of_a_controller() {
        let ps5 = FakePs5::start().await;
        let driver = linked(&ps5);
        until(&mut driver.status(), |s| s.health == Health::Up).await;
        let keys = driver.remote().unwrap();
        keys.send(RemoteKey::Select).unwrap();
        ps5.until("a tap", |p| p.presses() == 2).await;
        for key in [RemoteKey::Down, RemoteKey::Stop, RemoteKey::Back, RemoteKey::Menu] {
            keys.send(key).unwrap();
        }
        driver.activate("command.touchpad").unwrap().send(Activate).unwrap();
        ps5.until("five taps", |p| p.presses() == 10).await;
        assert_eq!(ps5.buttons(), taps(&[Button::Cross, Button::Down, Button::Circle, Button::Options, Button::Touchpad]));
        let pressed = Instant::now();
        keys.send(RemoteKey::Home).unwrap();
        ps5.until("the PS button", |p| p.presses() == 2).await;
        assert!(pressed.elapsed() >= HOLDS_HOME, "held, it leads to the home screen");
        assert_eq!((ps5.buttons(), ps5.sessions(), ps5.faults()), (taps(&[Button::Ps]), 1, vec![]));
        assert!(driver.activate("command.none").is_none());
        assert_eq!(driver.targets(TargetKind::Command).await.len(), COMMANDS.len() + 2);
    }

    #[tokio::test]
    async fn it_goes_to_rest_and_wakes() {
        let ps5 = FakePs5::start().await;
        let driver = linked(&ps5);
        let power = driver.power("").unwrap();
        let mut view = power.view.clone();
        until(&mut view, |p| *p == Some(Power { on: true })).await;
        power.send(PowerIntent::Set(false));
        ps5.until("rest mode", |p| !p.is_on()).await;
        until(&mut view, |p| *p == Some(Power { on: false })).await;
        // A key does not wake it, but for that of the PS button.
        driver.remote().unwrap().send(RemoteKey::Up).unwrap();
        driver.remote().unwrap().send(RemoteKey::Home).unwrap();
        ps5.until("it wakes", |p| p.wakes() > 0 && p.is_on()).await;
        until(&mut view, |p| *p == Some(Power { on: true })).await;
        assert_eq!((ps5.buttons(), ps5.faults()), (vec![], vec![]));
    }

    /// As a real one does for most of a minute.
    #[tokio::test]
    async fn one_that_is_silent_as_it_goes_to_rest_is_not_away_and_wakes_after_all() {
        let ps5 = FakePs5::start().await;
        let driver = linked(&ps5);
        let (power, mut status) = (driver.power("").unwrap(), driver.status());
        until(&mut status, |s| s.health == Health::Up).await;
        power.send(PowerIntent::Set(false));
        ps5.until("rest mode", |p| !p.is_on()).await;
        ps5.set_silent(true);
        until(&mut power.view.clone(), |p| *p == Some(Power { on: false })).await;
        // That is asked for while it hears nothing.
        power.send(PowerIntent::Set(true));
        tokio::time::sleep(Duration::from_secs(4)).await;
        assert_eq!((ps5.is_on(), status.borrow().clone()), (false, Status::new(Health::Up)));
        ps5.set_silent(false);
        ps5.until("it wakes", FakePs5::is_on).await;
        until(&mut power.view.clone(), |p| *p == Some(Power { on: true })).await;
        assert_eq!(ps5.faults(), Vec::<String>::new());
    }

    #[tokio::test]
    async fn a_session_nobody_hears_of_any_more_is_opened_anew() {
        let ps5 = FakePs5::start().await;
        let driver = linked(&ps5);
        until(&mut driver.status(), |s| s.health == Health::Up).await;
        let keys = driver.remote().unwrap();
        keys.send(RemoteKey::Up).unwrap();
        ps5.until("a tap", |p| p.presses() == 2).await;
        // It goes on for as long as the picture comes.
        tokio::time::sleep(Duration::from_secs(2)).await;
        keys.send(RemoteKey::Up).unwrap();
        ps5.until("another", |p| p.presses() == 4).await;
        assert_eq!(ps5.sessions(), 1);
        ps5.set_silent(true);
        tokio::time::sleep(Duration::from_secs(2)).await;
        ps5.set_silent(false);
        keys.send(RemoteKey::Down).unwrap();
        ps5.until("the next", |p| p.presses() == 6).await;
        assert_eq!((ps5.sessions(), ps5.faults()), (2, vec![]));
    }

    #[tokio::test]
    async fn keys_for_one_that_is_away_do_not_pile_up() {
        let ps5 = FakePs5::start().await;
        let driver = linked(&ps5);
        ps5.set_silent(true);
        until(&mut driver.status(), |s| s.health == Health::Down).await;
        for _ in 0..20 {
            driver.remote().unwrap().send(RemoteKey::Down).unwrap();
        }
        ps5.set_on(false);
        ps5.set_silent(false);
        driver.power("").unwrap().send(PowerIntent::Set(true));
        ps5.until("it wakes at once", FakePs5::is_on).await;
        assert_eq!((ps5.presses(), ps5.sessions()), (0, 0));
    }

    #[tokio::test]
    async fn why_there_is_no_session_is_told() {
        let ps5 = FakePs5::start().await;
        let driver = linked(&ps5);
        let (mut status, keys) = (driver.status(), driver.remote().unwrap());
        until(&mut status, |s| s.health == Health::Up).await;
        ps5.set_in_use(true);
        keys.send(RemoteKey::Up).unwrap();
        until(&mut status, |s| *s == Status::with(Health::Up, "Remote Play is in use")).await;
        ps5.set_in_use(false);
        ps5.set_passcode(true);
        keys.send(RemoteKey::Up).unwrap();
        until(&mut status, |s| s.detail == "Its user has a passcode").await;
        ps5.set_passcode(false);
        keys.send(RemoteKey::Up).unwrap();
        until(&mut status, |s| *s == Status::new(Health::Up)).await;
        // The session ends on the other side, and the next key has a new one.
        ps5.until("a tap", |p| p.presses() == 2).await;
        ps5.set_on(false);
        ps5.set_on(true);
        ps5.forget();
        tokio::time::sleep(Duration::from_millis(100)).await;
        keys.send(RemoteKey::Up).unwrap();
        assert_eq!(until(&mut status, |s| s.health == Health::NotPaired).await.detail, "Link it again");
    }

    #[tokio::test]
    async fn it_wakes_with_its_activity_and_goes_by_its_name() {
        use activities::testing::FakeActivities;
        let (ps5, core) = (FakePs5::start().await, FakeActivities::with(&["Films", "Play"]));
        let credentials = ps5.link().to_string();
        let driver = Ps5::at(Some(ps5.endpoint()), &entry(&SPEC, &[(field::HOST, "127.0.0.1"), (field::ACCOUNT, ID), (field::CREDENTIALS, &credentials), (field::ACTIVITY, "play")]));
        ps5.set_on(false);
        assert_eq!(driver.activity(), None);
        driver.activities(Some(Arc::new(core.clone())));
        assert_eq!(driver.activity().as_deref(), Some("Play"));
        assert_eq!(driver.targets(TargetKind::Activity).await.len(), 2);
        tokio::time::sleep(Duration::from_millis(50)).await;
        core.set_state("films", State::On);
        for state in [State::Running(Default::default()), State::Off] {
            core.set_state("play", state);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        assert!(!ps5.is_on(), "the one is another, and the other has only run its steps to go off");
        core.set_state("play", State::On);
        ps5.until("it wakes", FakePs5::is_on).await;
    }
}
