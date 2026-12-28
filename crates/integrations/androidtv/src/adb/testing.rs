//! `FakeAdb`: a box's debugging bridge, for tests and the desktop app. It checks keys as a box does, asks a made-up
//! user about one it does not know, and answers the few commands this client sends, in the words of Android 11.

use super::key::{signed_by, Key, TOKEN};
use super::shell;
use super::wire::{read, write, Connection, Kind, Message, Refusal, AUTH_PUBLIC_KEY, AUTH_SIGNATURE, AUTH_TOKEN};
use std::collections::{BTreeMap, HashSet};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, watch};
use tokio::task::JoinHandle;

/// A look at what a real box says, for whoever works on this. It runs the lines it is given and nothing else.
pub struct Look(Connection<TcpStream>);

impl Look {
    /// The box's user is asked whether to let us in, if it does not know the key: `asks` is called then.
    pub async fn at(host: &str, port: u16, key_pem: &str, asks: impl FnOnce()) -> Result<Self, String> {
        let key = Key::from_pem(key_pem).ok_or("this key is none for ADB")?;
        let stream = tokio::time::timeout(Duration::from_secs(5), TcpStream::connect((host, port))).await.map_err(|_| "it does not answer")?.map_err(|e| e.to_string())?;
        Connection::open(stream, &key, Some(asks)).await.map(Self).map_err(|refusal| match refusal {
            Refusal::Lost(e) => e.to_string(),
            Refusal::Unknown | Refusal::Denied => "it was not allowed on the TV".into(),
        })
    }

    pub async fn says(&mut self, line: &str) -> Result<String, String> {
        self.0.shell(line).await.map_err(|e| e.to_string())
    }

    /// What plays, in the box's own words, and what is made of it while `front` is the app in front.
    pub async fn playing(&mut self, front: Option<&str>) -> Result<(String, String), String> {
        let answer = self.says(shell::PLAYING).await?;
        let made = shell::playing(&answer, front).map_or("nothing".into(), |s| format!("{s:?}"));
        Ok((answer, made))
    }
}

/// What the box's user makes of a client it does not know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FakeUser {
    /// Has not answered yet.
    Thinking,
    /// Allows it, and always.
    Allows,
    Refuses,
}

/// An app's media session.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct FakeSession {
    pub package: String,
    pub title: String,
    /// Of a song its artists. Empty for none, as is the album.
    pub subtitle: String,
    pub album: String,
    pub paused: bool,
    pub position_seconds: u64,
}

struct Shared {
    known: Mutex<HashSet<String>>,
    user: watch::Sender<FakeUser>,
    asked: AtomicUsize,
    let_in: AtomicUsize,
    clients: AtomicUsize,
    tokens: AtomicUsize,
    apps: Mutex<Vec<String>>,
    /// What is under their icons, by the packages; `None` on a box too old to tell.
    labels: Mutex<Option<BTreeMap<String, String>>>,
    named: AtomicUsize,
    opened: Mutex<Vec<String>>,
    session: Mutex<Option<FakeSession>>,
    looks: AtomicUsize,
    asleep: AtomicBool,
    kick: broadcast::Sender<()>,
    started: Instant,
}

pub struct FakeAdb {
    port: u16,
    shared: Arc<Shared>,
    task: JoinHandle<()>,
}

/// How long the fake has been up when it starts.
const UPTIME: Duration = Duration::from_secs(5000);

impl FakeAdb {
    pub async fn start() -> Self {
        Self::start_at("127.0.0.1:0").await
    }

    pub async fn start_at(addr: &str) -> Self {
        let listener = TcpListener::bind(addr).await.expect("bind the fake's debugging port");
        let port = listener.local_addr().unwrap().port();
        let shared = Arc::new(Shared {
            known: Mutex::default(),
            user: watch::channel(FakeUser::Thinking).0,
            asked: AtomicUsize::new(0),
            let_in: AtomicUsize::new(0),
            clients: AtomicUsize::new(0),
            tokens: AtomicUsize::new(0),
            apps: Mutex::default(),
            labels: Mutex::default(),
            named: AtomicUsize::new(0),
            opened: Mutex::default(),
            session: Mutex::default(),
            looks: AtomicUsize::new(0),
            asleep: AtomicBool::new(false),
            kick: broadcast::channel(1).0,
            started: Instant::now(),
        });
        let task = tokio::spawn(accept(listener, shared.clone()));
        Self { port, shared, task }
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn set_user(&self, user: FakeUser) {
        self.shared.user.send_replace(user);
    }

    /// How often its user was asked about a client.
    pub fn asked(&self) -> usize {
        self.shared.asked.load(Ordering::SeqCst)
    }

    /// How many connections were let in.
    pub fn let_in(&self) -> usize {
        self.shared.let_in.load(Ordering::SeqCst)
    }

    /// The clients connected now.
    pub fn clients(&self) -> usize {
        self.shared.clients.load(Ordering::SeqCst)
    }

    /// The apps it has, each as `package/activity`.
    pub fn set_apps(&self, activities: &[&str]) {
        *self.shared.apps.lock().unwrap() = activities.iter().map(|a| a.to_string()).collect();
    }

    /// What its apps are called, by their packages.
    pub fn set_labels(&self, labels: &[(&str, &str)]) {
        *self.shared.labels.lock().unwrap() = Some(labels.iter().map(|(package, name)| (package.to_string(), name.to_string())).collect());
    }

    /// How often it was asked what apps are called.
    pub fn named(&self) -> usize {
        self.shared.named.load(Ordering::SeqCst)
    }

    /// The packages opened, in order.
    pub fn opened(&self) -> Vec<String> {
        self.shared.opened.lock().unwrap().clone()
    }

    pub fn play(&self, session: Option<FakeSession>) {
        *self.shared.session.lock().unwrap() = session;
    }

    /// How often it was asked what plays.
    pub fn looks(&self) -> usize {
        self.shared.looks.load(Ordering::SeqCst)
    }

    /// Asleep, a box is still there for its debugging bridge.
    pub fn set_asleep(&self, asleep: bool) {
        self.shared.asleep.store(asleep, Ordering::SeqCst);
    }

    pub fn is_asleep(&self) -> bool {
        self.shared.asleep.load(Ordering::SeqCst)
    }

    /// Debugging is turned off until `turn_on`: nothing answers, and whoever is connected is hung up on.
    pub async fn turn_off(&mut self) {
        self.task.abort();
        let _ = (&mut self.task).await;
        let _ = self.shared.kick.send(());
    }

    /// Whom its user allowed before is still let in.
    pub async fn turn_on(&mut self) {
        let listener = TcpListener::bind(("127.0.0.1", self.port)).await.expect("bind the fake's debugging port again");
        self.task = tokio::spawn(accept(listener, self.shared.clone()));
    }
}

/// Debugging is turned off: nothing answers any more, and whoever is connected is hung up on.
impl Drop for FakeAdb {
    fn drop(&mut self) {
        self.task.abort();
        let _ = self.shared.kick.send(());
    }
}

async fn accept(listener: TcpListener, shared: Arc<Shared>) {
    loop {
        let Ok((tcp, _)) = listener.accept().await else { return };
        let shared = shared.clone();
        tokio::spawn(async move {
            let mut kicked = shared.kick.subscribe();
            shared.clients.fetch_add(1, Ordering::SeqCst);
            tokio::select! {
                _ = client(tcp, &shared) => {}
                _ = kicked.recv() => {}
            }
            shared.clients.fetch_sub(1, Ordering::SeqCst);
        });
    }
}

async fn client(mut tcp: TcpStream, shared: &Shared) -> io::Result<()> {
    if read(&mut tcp).await?.kind != Kind::Connect {
        return Ok(());
    }
    if !authorise(&mut tcp, shared).await? {
        return Ok(());
    }
    shared.let_in.fetch_add(1, Ordering::SeqCst);
    write(&mut tcp, Message::connect(b"device::ro.product.name=fake;ro.product.model=FakeTV;ro.product.device=fake;features=cmd,shell_v2")).await?;
    let mut streams = 100;
    loop {
        let message = read(&mut tcp).await?;
        if message.kind != Kind::Open {
            continue;
        }
        let (theirs, destination) = (message.arg0, String::from_utf8_lossy(&message.payload).into_owned());
        let Some(command) = destination.strip_prefix("shell:").and_then(|c| c.strip_suffix('\0')) else {
            write(&mut tcp, Message::new(Kind::Close, 0, theirs, [])).await?;
            continue;
        };
        streams += 1;
        write(&mut tcp, Message::new(Kind::Okay, streams, theirs, [])).await?;
        let answer = run(command, shared);
        // In two parts: a box waits for each to be taken before it sends the next.
        let (first, second) = answer.as_bytes().split_at(answer.len() / 2);
        for part in [first, second] {
            write(&mut tcp, Message::new(Kind::Write, streams, theirs, part)).await?;
            let taken = read(&mut tcp).await?;
            if (taken.kind, taken.arg0, taken.arg1) != (Kind::Okay, theirs, streams) {
                return Ok(());
            }
        }
        write(&mut tcp, Message::new(Kind::Close, streams, theirs, [])).await?;
    }
}

/// Whether the client is let in: by a key known, or by the user.
async fn authorise(tcp: &mut TcpStream, shared: &Shared) -> io::Result<bool> {
    loop {
        let token = [shared.tokens.fetch_add(1, Ordering::SeqCst) as u8; TOKEN];
        write(tcp, Message::new(Kind::Auth, AUTH_TOKEN, 0, token)).await?;
        let answer = read(tcp).await?;
        match (answer.kind, answer.arg0) {
            (Kind::Auth, AUTH_SIGNATURE) => {
                if shared.known.lock().unwrap().iter().any(|key| signed_by(key, &token, &answer.payload)) {
                    return Ok(true);
                }
            }
            (Kind::Auth, AUTH_PUBLIC_KEY) => {
                let key = String::from_utf8_lossy(&answer.payload).trim_end_matches('\0').to_string();
                shared.asked.fetch_add(1, Ordering::SeqCst);
                let mut user = shared.user.subscribe();
                let allowed = tokio::select! {
                    answered = user.wait_for(|user| *user != FakeUser::Thinking) => matches!(answered.as_deref(), Ok(FakeUser::Allows)),
                    // Nothing more is said to a box that asks, so this is the client hanging up.
                    _ = read(tcp) => false,
                };
                if allowed {
                    shared.known.lock().unwrap().insert(key);
                    return Ok(true);
                }
                return Ok(false);
            }
            _ => return Ok(false),
        }
    }
}

fn run(command: &str, shared: &Shared) -> String {
    match command {
        shell::APPS => {
            let apps = shared.apps.lock().unwrap();
            let one = |(i, app): (usize, &String)| format!("  Activity #{i}:\n    priority=0 preferredOrder=0 match=0x108000 specificIndex=-1 isDefault=false\n    {app}\n");
            format!("{} activities found:\n{}", apps.len(), apps.iter().enumerate().map(one).collect::<String>())
        }
        shell::PLAYING => {
            shared.looks.fetch_add(1, Ordering::SeqCst);
            sessions(shared.session.lock().unwrap().as_ref(), UPTIME + shared.started.elapsed())
        }
        _ if command.contains("cmd overlay lookup") => {
            shared.named.fetch_add(1, Ordering::SeqCst);
            let labels = shared.labels.lock().unwrap();
            let name = |package: &str| labels.as_ref().map_or("Unknown command: lookup", |all| all.get(package).map_or("", String::as_str)).to_string();
            let asked = command.trim_start_matches("for p in ").split(';').next().unwrap_or_default().split(' ');
            asked.map(|package| format!("{package}={}\n", name(package))).collect()
        }
        _ => {
            let (first, then) = command.split_once("; monkey ").unwrap_or(("", command));
            let woken = if first == shell::WAKE && shared.asleep.swap(false, Ordering::SeqCst) { "woken\n" } else { "" };
            match then.split(' ').skip_while(|word| *word != "-p").nth(1) {
                Some(package) if shared.apps.lock().unwrap().iter().any(|app| app.split('/').next() == Some(package)) => {
                    shared.opened.lock().unwrap().push(package.to_string());
                    format!("{woken}Events injected: 1\n## Network stats: elapsed time=12ms (0ms mobile, 0ms wifi, 12ms not connected)\n")
                }
                Some(_) => format!("{woken}** No activities found to run, monkey aborted.\n"),
                None => format!("/system/bin/sh: {command}: not found\n"),
            }
        }
    }
}

fn sessions(session: Option<&FakeSession>, up: Duration) -> String {
    let record = session.map_or_else(String::new, |s| {
        let or_null = |text: &str| if text.is_empty() { "null".to_string() } else { text.to_string() };
        let (state, speed) = if s.paused { (2, "0.0") } else { (3, "1.0") };
        format!(
            "    {0} {0}/media (userId=0)\n      ownerPid=2817, ownerUid=10088, userId=0\n      package={0}\n      launchIntent=null\n      mediaButtonReceiver=null\n      active=true\n      flags=3\n      rating type=0\n      controllers: 4\n      state=PlaybackState {{state={state}, position={1}, buffered position=0, speed={speed}, updated={2}, actions=1078, custom actions=[], active item id=-1, error=null}}\n      audioAttrs=AudioAttributes: usage=USAGE_MEDIA content=CONTENT_TYPE_MOVIE flags=0x0 tags= bundle=null\n      volumeType=1, controlType=2, max=0, current=0\n      metadata: size=6, description={3}, {4}, {5}\n      queueTitle=null, size=0\n",
            s.package,
            s.position_seconds * 1000,
            up.as_millis(),
            or_null(&s.title),
            or_null(&s.subtitle),
            or_null(&s.album),
        )
    });
    format!("{:.2} 9000.50\nMEDIA SESSION SERVICE (dumpsys media_session)\n\n1 sessions listeners.\nGlobal priority session is null\nUser Records:\nRecord for full_user=0\n  Media button session is null\n  Sessions Stack - have {} sessions:\n{record}\nAudio playback (lastly played comes first)\n", up.as_secs_f64(), usize::from(session.is_some()))
}
