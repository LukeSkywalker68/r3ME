//! Android's debugging bridge (ADB), for the two things the Remote protocol cannot do: name the apps a box has, and
//! say what plays in an app that does not speak Cast. It is an extra the user turns on, here and on the box, whose own
//! user has to allow it once; nothing else depends on it.
//!
//! The connection is made when it is needed and given up after a while of silence, so a box is not held on to and a
//! remote that slept never waits on a dead one. The protocol is AOSP's (`adb/protocol.txt`); how it is used follows
//! henrikwidlund's unfoldedcircle-adbtv.

mod key;
mod shell;
#[cfg(feature = "testing")]
pub mod testing;
mod wire;

use crate::apps;
use crate::cast::CastMedia;
use crate::endpoint::Endpoint;
use crate::state::{Link, TvState};
use key::Key;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::{sleep, sleep_until, timeout, Instant};
use wire::{Connection, Refusal};

pub const ADB_PORT: u16 = 5555;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// How often a box is asked what plays, while somebody looks.
const LOOK_EVERY: Duration = Duration::from_secs(2);
/// How long a connection nobody needs is kept.
const IDLE: Duration = Duration::from_secs(30);
/// A connection that lasted this long was a good one: a new one is made at once when it is lost.
const LASTED: Duration = Duration::from_secs(5);
/// How long to wait before trying again, from the first failure to the last.
const RETRY: [Duration; 4] = [Duration::from_secs(5), Duration::from_secs(15), Duration::from_secs(30), Duration::from_secs(60)];
/// A position this far from where it should be by now is another one, and not only told late.
const DRIFT: Duration = Duration::from_millis(1500);

/// How this client stands with the box.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Access {
    #[default]
    Connecting,
    /// The box is asking its user whether to allow it.
    Asking,
    Allowed,
    Denied,
    /// Nothing answers: debugging is off on the box.
    Unreachable,
}

enum Command {
    /// The packages of the apps the box has.
    Apps(oneshot::Sender<Vec<String>>),
    Open(String, oneshot::Sender<()>),
}

/// Follows a box. Cheap to clone; the following ends when the last clone is dropped.
#[derive(Clone)]
pub struct AdbHandle {
    access: watch::Receiver<Access>,
    playing: watch::Receiver<Option<CastMedia>>,
    wanted: Arc<watch::Sender<bool>>,
    commands: mpsc::UnboundedSender<Command>,
}

/// Starts on the current tokio runtime, by the key the box was paired with. `None` when that is no key for ADB.
pub fn follow(endpoint: &Endpoint, key_pem: &str, tv: watch::Receiver<TvState>) -> Option<AdbHandle> {
    let key = Key::from_pem(key_pem)?;
    let (access_tx, access) = watch::channel(Access::default());
    let (playing_tx, playing) = watch::channel(None);
    let (wanted, is_wanted) = watch::channel(false);
    let (commands, queued) = mpsc::unbounded_channel();
    let follower = Follower { endpoint: endpoint.clone(), key, tv, access: access_tx, playing: playing_tx, wanted: is_wanted, commands: queued };
    tokio::spawn(follower.run());
    Some(AdbHandle { access, playing, wanted: Arc::new(wanted), commands })
}

impl AdbHandle {
    pub fn access(&self) -> watch::Receiver<Access> {
        self.access.clone()
    }

    pub fn playing(&self) -> watch::Receiver<Option<CastMedia>> {
        self.playing.clone()
    }

    /// Whether anyone wants to know what plays: unwanted, the box is not asked.
    pub fn set_wanted(&self, wanted: bool) {
        self.wanted.send_if_modified(|w| std::mem::replace(w, wanted) != wanted);
    }

    /// The packages of the apps the box has; `None` when it cannot be asked.
    pub async fn apps(&self) -> Option<Vec<String>> {
        let (answer, answered) = oneshot::channel();
        self.commands.send(Command::Apps(answer)).ok()?;
        answered.await.ok().filter(|all| !all.is_empty())
    }

    /// Opens an app; whether the box did.
    pub async fn open(&self, package: &str) -> bool {
        let (done, opened) = oneshot::channel();
        self.commands.send(Command::Open(package.to_string(), done)).is_ok() && opened.await.is_ok()
    }
}

struct Follower {
    endpoint: Endpoint,
    key: Key,
    tv: watch::Receiver<TvState>,
    access: watch::Sender<Access>,
    playing: watch::Sender<Option<CastMedia>>,
    wanted: watch::Receiver<bool>,
    commands: mpsc::UnboundedReceiver<Command>,
}

/// Why a connection was left.
enum Left {
    /// Nobody needed it any more.
    Idle,
    Lost(std::io::Error),
    /// Every handle is gone.
    Dropped,
}

impl Follower {
    async fn run(mut self) {
        // Its user was asked and did not allow it: not asked again, until the integration starts anew.
        let mut denied = false;
        let mut failures = 0;
        // The first connection is made unasked: so the box's user is asked at once, and what is wrong shows.
        let mut waiting = None;
        loop {
            // A box that is not there at all is told of by the Remote protocol. What was asked of it is not kept for when
            // it comes back.
            if self.tv.borrow().link != Link::Up {
                waiting = None;
                let mut tv = self.tv.clone();
                if !self.meanwhile(async move { tv.wait_for(|tv| tv.link == Link::Up).await.is_ok() }).await {
                    return;
                }
            }
            let opened = match self.connect(denied).await {
                Some(opened) => opened,
                None => return,
            };
            let access = match opened {
                Ok(mut connection) => {
                    (denied, failures) = (false, 0);
                    self.set(Access::Allowed);
                    let since = Instant::now();
                    match self.serve(&mut connection, waiting.take()).await {
                        Left::Dropped => return,
                        Left::Lost(e) => {
                            tracing::debug!(host = %self.endpoint.host, "adb connection lost: {e}");
                            if since.elapsed() > LASTED {
                                continue;
                            }
                        }
                        Left::Idle => {
                            waiting = match self.needed().await {
                                Some(first) => first,
                                None => return,
                            };
                            continue;
                        }
                    }
                    Access::Allowed
                }
                Err(Refusal::Denied) => {
                    denied = true;
                    Access::Denied
                }
                Err(Refusal::Unknown) => Access::Denied,
                Err(Refusal::Lost(e)) => {
                    tracing::debug!(host = %self.endpoint.host, "adb: {e}");
                    Access::Unreachable
                }
            };
            waiting = None;
            self.set(access);
            self.shown(None);
            let again = sleep(RETRY[failures.min(RETRY.len() - 1)]);
            failures += 1;
            if !self.meanwhile(again).await {
                return;
            }
        }
    }

    fn set(&self, access: Access) {
        self.access.send_if_modified(|a| std::mem::replace(a, access) != access);
    }

    /// Shows what plays; the same title going on as it should is no change.
    fn shown(&self, now: Option<CastMedia>) {
        let same = |old: &CastMedia, new: &CastMedia| {
            let expected = if old.paused { old.position } else { old.position + new.measured_at.saturating_duration_since(old.measured_at) };
            (&old.title, &old.subtitle, &old.package, old.paused) == (&new.title, &new.subtitle, &new.package, new.paused) && expected.abs_diff(new.position) < DRIFT
        };
        self.playing.send_if_modified(|shown| {
            if matches!((&*shown, &now), (Some(old), Some(new)) if same(old, new)) {
                return false;
            }
            std::mem::replace(shown, now.clone()) != now
        });
    }

    /// Waits for `wait` with nothing to offer whoever asks. `false` once every handle is gone.
    async fn meanwhile<T>(&mut self, wait: impl std::future::Future<Output = T>) -> bool {
        tokio::pin!(wait);
        loop {
            tokio::select! {
                _ = &mut wait => return true,
                // Dropped unanswered, which tells the one who asked.
                command = self.commands.recv() => if command.is_none() { return false },
            }
        }
    }

    /// Introduces this client to the box. `None` once every handle is gone.
    async fn connect(&mut self, denied: bool) -> Option<Result<Connection<TcpStream>, Refusal>> {
        let (at, key, access) = ((self.endpoint.host.clone(), self.endpoint.adb_port), self.key.clone(), self.access.clone());
        let mut opened = None;
        let opening = async {
            let dialled = timeout(CONNECT_TIMEOUT, TcpStream::connect(at)).await.unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()));
            opened = Some(match dialled {
                Ok(tcp) => {
                    let _ = tcp.set_nodelay(true);
                    let ask = || {
                        access.send_replace(Access::Asking);
                    };
                    Connection::open(tcp, &key, (!denied).then_some(ask)).await
                }
                Err(e) => Err(e.into()),
            });
        };
        let there = self.meanwhile(opening).await;
        opened.filter(|_| there)
    }

    /// Waits until the box is needed again: for somebody looking, or for the command given back. `None` once every handle
    /// is gone.
    async fn needed(&mut self) -> Option<Option<Command>> {
        tokio::select! {
            command = self.commands.recv() => command.map(Some),
            looked = self.wanted.wait_for(|w| *w) => looked.is_ok().then_some(None),
        }
    }

    /// One connection's life, beginning with `first`.
    async fn serve(&mut self, connection: &mut Connection<TcpStream>, first: Option<Command>) -> Left {
        let mut next = first;
        let mut look = Instant::now();
        loop {
            if let Some(command) = next.take() {
                if let Err(e) = perform(connection, command).await {
                    return Left::Lost(e);
                }
                // An app just opened, or a key just pressed, is soon seen.
                look = look.min(Instant::now() + LOOK_EVERY / 2);
            }
            let looking = *self.wanted.borrow_and_update();
            if !looking {
                self.shown(None);
            }
            tokio::select! {
                biased;
                command = self.commands.recv() => match command {
                    Some(command) => next = Some(command),
                    None => return Left::Dropped,
                },
                changed = self.wanted.changed() => match changed {
                    Ok(()) => look = Instant::now(),
                    Err(_) => return Left::Dropped,
                },
                () = sleep_until(look), if looking => {
                    if let Err(e) = self.look(connection).await {
                        return Left::Lost(e);
                    }
                    look = Instant::now() + LOOK_EVERY;
                }
                () = sleep(IDLE), if !looking => return Left::Idle,
            }
        }
    }

    /// Asks what plays, unless the box is off.
    async fn look(&mut self, connection: &mut Connection<TcpStream>) -> std::io::Result<()> {
        let (on, front) = {
            let tv = self.tv.borrow();
            (tv.on, tv.current_app.clone())
        };
        let session = if on { shell::playing(&connection.shell(shell::PLAYING).await?, front.as_deref()) } else { None };
        self.shown(session.map(|s| CastMedia {
            subtitle: if s.subtitle.is_empty() && !s.title.is_empty() { apps::name(&s.package) } else { s.subtitle },
            title: if s.title.is_empty() { apps::name(&s.package) } else { s.title },
            package: Some(s.package),
            paused: s.paused,
            position: s.position,
            measured_at: std::time::Instant::now(),
            total: Duration::ZERO,
            image: String::new(),
        }));
        Ok(())
    }
}

/// Does what was asked, and says so; whoever is not answered knows it was not done.
async fn perform(connection: &mut Connection<TcpStream>, command: Command) -> std::io::Result<()> {
    match command {
        Command::Apps(answer) => drop(answer.send(shell::apps(&connection.shell(shell::APPS).await?))),
        Command::Open(package, done) => {
            if let Some(command) = shell::open(&package) {
                if shell::opened(&connection.shell(&command).await?) {
                    let _ = done.send(());
                }
            }
        }
    }
    Ok(())
}
