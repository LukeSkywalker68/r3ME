//! Android's debugging bridge (ADB), for the two things the Remote protocol cannot do: name the apps a box has, and
//! say what plays in an app that does not speak Cast. It is an extra the user turns on, here and on the box, whose own
//! user has to allow it once; nothing else depends on it. What the box's own commands leave out of what plays, a small program
//! of ours tells, which is put there for it (`helper`).
//!
//! The connection is made when it is needed and given up after a while of silence, so a box is not held on to and a
//! remote that slept never waits on a dead one. The protocol is AOSP's (`adb/protocol.txt`); how it is used follows
//! henrikwidlund's unfoldedcircle-adbtv.

mod helper;
mod key;
mod on;
mod shell;
#[cfg(feature = "testing")]
pub mod testing;
mod wire;

use crate::apps;
use crate::cast::CastMedia;
use crate::endpoint::Endpoint;
use crate::state::{Link, TvState};
use key::Key;
use lookup::Songs;
use on::On;
use std::collections::{HashSet, VecDeque};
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
/// How many apps are asked about at a time: what is asked has to fit into one message.
const NAMES: usize = 40;
/// How often a box is asked what its apps are called, when the connection is lost over it.
const NAME_ROUNDS: u8 = 3;
/// How long everything else waits for the helper, which mostly is done by then, and how long it may take at all: a box that is
/// starting an app has no time for it. A Shield needed half a second, and more than five while Spotify started.
const SOON: Duration = Duration::from_millis(1200);
const AT_MOST: Duration = Duration::from_secs(20);
/// A box the helper failed on this often in a row is left alone with it for a while.
const FAILS: u8 = 2;
const RESTS: Duration = Duration::from_secs(600);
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
    /// Opens an app, and tells whether the box did.
    Open(String, oneshot::Sender<bool>),
    /// Has the box type, by this of `shell::typed`, and tells whether that is known to have gone well.
    Type(String, oneshot::Sender<bool>),
}

impl Command {
    /// Nobody waits for it any more.
    fn is_given_up(&self) -> bool {
        match self {
            Self::Apps(answer) => answer.is_closed(),
            Self::Open(_, answer) | Self::Type(_, answer) => answer.is_closed(),
        }
    }
}

/// Follows a box. Cheap to clone; the following ends when the last clone is dropped.
#[derive(Clone)]
pub struct AdbHandle {
    access: watch::Receiver<Access>,
    playing: watch::Receiver<Option<CastMedia>>,
    wanted: Arc<watch::Sender<bool>>,
    commands: mpsc::UnboundedSender<Command>,
}

/// Starts on the current tokio runtime, by the key the box was paired with. `learned` goes up as the box tells what its
/// apps are called. `None` when that is no key for ADB.
pub fn follow(endpoint: &Endpoint, key_pem: &str, tv: watch::Receiver<TvState>, learned: Arc<watch::Sender<u64>>) -> Option<AdbHandle> {
    let key = Key::from_pem(key_pem)?;
    let (access_tx, access) = watch::channel(Access::default());
    let (playing_tx, playing) = watch::channel(None);
    let (wanted, is_wanted) = watch::channel(false);
    let (commands, queued) = mpsc::unbounded_channel();
    let follower = Follower { endpoint: endpoint.clone(), key, tv, access: access_tx, playing: playing_tx, wanted: is_wanted, commands: queued, waiting: VecDeque::new(), learned, named: HashSet::new(), to_ask: NAME_ROUNDS, on: None, songs: Songs::default(), helper: Health::default(), asked: None };
    tokio::spawn(follower.run());
    Some(AdbHandle { access, playing, wanted: Arc::new(wanted), commands })
}

impl AdbHandle {
    pub fn access(&self) -> watch::Receiver<Access> {
        self.access.clone()
    }

    /// The box let us in the last time it was asked.
    pub fn is_allowed(&self) -> bool {
        *self.access.borrow() == Access::Allowed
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

    /// Opens an app, on a box that sleeps too; whether the box did. `None` when it cannot be told to.
    pub async fn open(&self, package: &str) -> Option<bool> {
        let (answer, answered) = oneshot::channel();
        self.commands.send(Command::Open(package.to_string(), answer)).ok()?;
        answered.await.ok()
    }

    /// Types this after so many deletions; whether that went well, or may have. `None` when the box cannot be told to, and has got
    /// none of it, and for text with more in it than small letters, digits and room between them.
    pub async fn type_keys(&self, deletions: usize, text: &str) -> Option<bool> {
        let keys = shell::typed(deletions, text)?;
        let (answer, answered) = oneshot::channel();
        self.commands.send(Command::Type(keys, answer)).ok()?;
        answered.await.ok()
    }
}

#[cfg(test)]
impl AdbHandle {
    /// Asks for an app, and does not wait for it.
    pub(crate) fn open_and_go(&self, package: &str) {
        let _ = self.commands.send(Command::Open(package.to_string(), oneshot::channel().0));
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
    /// What was asked and is not done yet. One that is dropped is not answered, which tells whoever asked.
    waiting: VecDeque<Command>,
    learned: Arc<watch::Sender<u64>>,
    /// The apps it was asked the names of.
    named: HashSet<String>,
    /// How often it may still be asked those of all its apps by itself: until it has told them, or was given up on.
    to_ask: u8,
    on: Option<On>,
    songs: Songs,
    helper: Health,
    /// What the helper is at.
    asked: Option<Asked>,
}

/// A question to the helper, which it answers beside everything else.
struct Asked {
    package: String,
    line: String,
    since: Instant,
    /// The box had no helper, and was given it.
    is_given: bool,
}

/// How the helper fares on this box.
#[derive(Default)]
struct Health {
    failures: u8,
    rests_until: Option<Instant>,
}

impl Health {
    fn is_fit(&self) -> bool {
        self.rests_until.is_none_or(|until| Instant::now() >= until)
    }

    fn has_failed(&mut self, why: &str) {
        tracing::info!("adb: the helper on the box failed: {why}");
        self.failures += 1;
        if self.failures >= FAILS {
            *self = Self { failures: 0, rests_until: Some(Instant::now() + RESTS) };
        }
    }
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
        loop {
            // A box that is not there at all is told of by the Remote protocol. What was asked of it is not kept for when
            // it comes back.
            if self.tv.borrow().link != Link::Up {
                let mut tv = self.tv.clone();
                if !self.refusing(async move { tv.wait_for(|tv| tv.link == Link::Up).await.is_ok() }).await {
                    return;
                }
            }
            let asked = self.waiting.len();
            let Some(opened) = self.connect(denied).await else { return };
            let access = match opened {
                Ok(mut connection) => {
                    (denied, failures) = (false, 0);
                    self.set(Access::Allowed);
                    let since = Instant::now();
                    let left = self.serve(&mut connection).await;
                    // What the helper was at goes with the connection, which may be lost over it.
                    let was_asked = self.asked.take().is_some();
                    match left {
                        Left::Dropped => return,
                        Left::Lost(e) => {
                            if was_asked {
                                self.helper.has_failed("the connection was lost");
                            }
                            tracing::debug!(host = %self.endpoint.host, "adb connection lost: {e}");
                            if since.elapsed() > LASTED {
                                continue;
                            }
                        }
                        Left::Idle => {
                            if !self.needed().await {
                                return;
                            }
                            continue;
                        }
                    }
                    Access::Allowed
                }
                Err(refusal) => {
                    // What was asked before this attempt has had it. What came during it gets one of its own: as the
                    // remote wakes, the net may not have been there yet when this one began.
                    self.waiting.drain(..asked.min(self.waiting.len()));
                    if let Refusal::Lost(e) = &refusal {
                        tracing::debug!(host = %self.endpoint.host, "adb: {e}");
                    }
                    denied |= matches!(refusal, Refusal::Denied);
                    if matches!(refusal, Refusal::Lost(_)) { Access::Unreachable } else { Access::Denied }
                }
            };
            self.set(access);
            self.shown(None);
            let again = RETRY[failures.min(RETRY.len() - 1)];
            failures += 1;
            // A user who said no is not worn down by asking for more.
            let goes_on = if access == Access::Denied { self.refusing(sleep(again)).await } else { self.pause(again).await };
            if !goes_on {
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
            let says = |m: &CastMedia| (m.paused, m.total, m.is_partial);
            (&old.title, &old.subtitle, &old.package, &old.image, &old.song) == (&new.title, &new.subtitle, &new.package, &new.image, &new.song) && says(old) == says(new) && expected.abs_diff(new.position) < DRIFT
        };
        self.playing.send_if_modified(|shown| {
            if matches!((&*shown, &now), (Some(old), Some(new)) if same(old, new)) {
                return false;
            }
            std::mem::replace(shown, now.clone()) != now
        });
    }

    /// Keeps what was asked for later. `false` when that is nothing, as every handle is gone.
    fn keep(&mut self, command: Option<Command>) -> bool {
        command.map(|c| self.waiting.push_back(c)).is_some()
    }

    /// Waits for `wait` with nothing to offer whoever asks. `false` once every handle is gone.
    async fn refusing<T>(&mut self, wait: impl std::future::Future<Output = T>) -> bool {
        self.waiting.clear();
        tokio::pin!(wait);
        loop {
            tokio::select! {
                // First: whoever saw the same come true may ask at once.
                biased;
                _ = &mut wait => return true,
                command = self.commands.recv() => if command.is_none() { return false },
            }
        }
    }

    /// Waits before the next attempt, unless something is asked for: that is not to wait as well. `false` once every
    /// handle is gone.
    async fn pause(&mut self, pause: Duration) -> bool {
        if !self.waiting.is_empty() {
            return true;
        }
        tokio::select! {
            () = sleep(pause) => true,
            command = self.commands.recv() => self.keep(command),
        }
    }

    /// Introduces this client to the box. What is asked meanwhile is kept for when that is done, but not while the box's
    /// user is asked: that may take minutes. `None` once every handle is gone.
    async fn connect(&mut self, denied: bool) -> Option<Result<Connection<TcpStream>, Refusal>> {
        let (at, key, access) = ((self.endpoint.host.clone(), self.endpoint.adb_port), self.key.clone(), self.access.clone());
        let mut stands = access.subscribe();
        let opening = async move {
            let dialled = timeout(CONNECT_TIMEOUT, TcpStream::connect(at)).await.unwrap_or_else(|_| Err(std::io::ErrorKind::TimedOut.into()));
            let tcp = dialled?;
            let _ = tcp.set_nodelay(true);
            let ask = || {
                access.send_replace(Access::Asking);
            };
            Connection::open(tcp, &key, (!denied).then_some(ask)).await
        };
        tokio::pin!(opening);
        loop {
            tokio::select! {
                biased;
                opened = &mut opening => return Some(opened),
                Ok(()) = stands.changed() => {}
                command = self.commands.recv() => if !self.keep(command) { return None },
            }
            if *stands.borrow() == Access::Asking {
                self.waiting.clear();
            }
        }
    }

    /// Waits until the box is needed again: for somebody looking, or for what is asked. `false` once every handle is gone.
    async fn needed(&mut self) -> bool {
        let command = tokio::select! {
            command = self.commands.recv() => command,
            looked = self.wanted.wait_for(|w| *w) => return looked.is_ok(),
        };
        self.keep(command)
    }

    /// One connection's life.
    async fn serve(&mut self, connection: &mut Connection<TcpStream>) -> Left {
        // What waited for this connection. Should it be lost over one of these, that is not tried on another.
        let mut first = self.waiting.len();
        let mut look = Instant::now();
        loop {
            while let Some(command) = self.waiting.pop_front() {
                if let Err((e, command)) = self.perform(connection, command).await {
                    // An older connection may have died long ago, as while the remote slept.
                    if first == 0 {
                        self.waiting.push_front(command);
                    }
                    return Left::Lost(e);
                }
                first = first.saturating_sub(1);
                // An app just opened, or a key just pressed, is soon seen.
                look = look.min(Instant::now() + LOOK_EVERY / 2);
            }
            // Some may be pinned by a guess at their name, so that is asked for once, when nobody waits for anything.
            if self.to_ask > 0 {
                self.to_ask -= 1;
                if let Err(e) = self.apps(connection).await {
                    return Left::Lost(e);
                }
                continue;
            }
            let looking = *self.wanted.borrow_and_update();
            if !looking {
                self.shown(None);
            }
            tokio::select! {
                biased;
                command = self.commands.recv() => if !self.keep(command) { return Left::Dropped },
                changed = self.wanted.changed() => match changed {
                    Ok(()) => look = Instant::now(),
                    Err(_) => return Left::Dropped,
                },
                () = sleep_until(look), if looking => {
                    if let Err(e) = self.look(connection).await {
                        return Left::Lost(e);
                    }
                    look = Instant::now() + if self.asked.is_some() { SOON / 2 } else { LOOK_EVERY };
                }
                () = self.songs.answered(), if looking && self.songs.is_asking() => self.show(),
                () = sleep(IDLE), if !looking => return Left::Idle,
            }
        }
    }

    /// The packages of the apps the box has. What it calls those that are not known here is asked the first time.
    async fn apps(&mut self, connection: &mut Connection<TcpStream>) -> std::io::Result<Vec<String>> {
        let all = shell::apps(&connection.shell(shell::APPS).await?);
        let new: Vec<String> = all.iter().filter(|p| !apps::is_known(p) && !self.named.contains(*p)).cloned().collect();
        for some in new.chunks(NAMES) {
            let Some(line) = shell::names(some) else { continue };
            let told = connection.shell(&line).await?;
            if shell::named(&told).filter(|(package, name)| apps::learn(package, apps::By::Box, name)).count() > 0 {
                self.learned.send_modify(|n| *n += 1);
            }
            self.named.extend(some.iter().cloned());
        }
        self.to_ask = 0;
        Ok(all)
    }

    /// Does what was asked, and says how it went. Something that nobody waits for any more is not done, and what the
    /// connection was lost over is given back.
    async fn perform(&mut self, connection: &mut Connection<TcpStream>, command: Command) -> Result<(), (std::io::Error, Command)> {
        if command.is_given_up() {
            return Ok(());
        }
        match command {
            Command::Apps(answer) => match self.apps(connection).await {
                Ok(all) => drop(answer.send(all)),
                Err(e) => return Err((e, Command::Apps(answer))),
            },
            Command::Open(package, answer) => {
                let said = match shell::open(&package) {
                    Some(line) => connection.shell(&line).await,
                    None => Ok(String::new()),
                };
                match said {
                    Ok(said) => drop(answer.send(shell::opened(&said))),
                    Err(e) => return Err((e, Command::Open(package, answer))),
                }
            }
            Command::Type(keys, answer) => {
                // A connection that died unnoticed is found out before, as nothing is to be typed twice.
                if let Err(e) = connection.shell(shell::STILL_THERE).await {
                    return Err((e, Command::Type(keys, answer)));
                }
                let said = connection.shell(&keys).await;
                let _ = answer.send(said.as_ref().is_ok_and(|said| said.contains(shell::TYPED)));
                if let Err(e) = said {
                    return Err((e, Command::Type(keys, oneshot::channel().0)));
                }
            }
        }
        Ok(())
    }

    /// Asks what plays, unless the box is off.
    async fn look(&mut self, connection: &mut Connection<TcpStream>) -> std::io::Result<()> {
        let (on, front) = {
            let tv = self.tv.borrow();
            (tv.on, tv.current_app.clone())
        };
        let session = if on { shell::playing(&connection.shell(shell::PLAYING).await?, front.as_deref()) } else { None };
        self.on = session.map(|session| On::now(self.on.take(), session));
        self.ask_helper(connection).await?;
        if let Some(song) = self.on.as_ref().and_then(On::song_at_spotify) {
            self.songs.ask(&song.track, &song.by, lookup::at_spotify);
        }
        self.show();
        Ok(())
    }

    /// Asks the helper about what is on, if there may be more to say of it, and takes its answer. When that takes longer, it
    /// is taken at a later look. A box that does not have the helper yet is given it.
    async fn ask_helper(&mut self, connection: &mut Connection<TcpStream>) -> std::io::Result<()> {
        if self.asked.is_none() && self.helper.is_fit() {
            let Some(on) = self.on.as_ref().filter(|on| on.is_to_be_asked()) else { return Ok(()) };
            let (package, Some(line)) = (on.package().to_string(), helper::ask(on.package())) else { return Ok(()) };
            connection.start(&line).await?;
            self.asked = Some(Asked { package, line, since: Instant::now(), is_given: false });
            self.show();
        }
        let (package, said) = loop {
            let Some(asked) = &mut self.asked else { return Ok(()) };
            let gone = asked.since.elapsed();
            let Some(said) = connection.finished(SOON.saturating_sub(gone)).await? else {
                if gone > AT_MOST {
                    self.asked = None;
                    self.helper.has_failed("it takes too long");
                    connection.give_up().await?;
                }
                return Ok(());
            };
            if asked.is_given || !helper::is_missing(&said) {
                break (std::mem::take(&mut asked.package), said);
            }
            tracing::info!("adb: giving the box the helper that says what plays");
            for line in helper::put() {
                connection.shell(&line).await?;
            }
            (asked.is_given, asked.since) = (true, Instant::now());
            connection.start(&asked.line).await?;
        };
        self.asked = None;
        if !helper::has_worked(&said) {
            let why = said.lines().find(|line| line.starts_with("failed=")).or(said.lines().next());
            self.helper.has_failed(why.unwrap_or("it says nothing"));
            return Ok(());
        }
        self.helper = Health::default();
        // Another app may have come up meanwhile. That is asked about at the next look.
        if let Some(on) = self.on.as_mut().filter(|on| on.package() == package) {
            on.told(helper::read(&said, &package, on.described()));
        }
        Ok(())
    }

    /// Shows what is on with all that is known of it.
    fn show(&self) {
        self.shown(self.on.as_ref().map(|on| on.media(&self.songs, self.asked.is_some())));
    }
}

