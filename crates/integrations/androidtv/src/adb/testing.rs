//! `FakeAdb`: a box's debugging bridge, for tests and the desktop app. It checks keys as a box does, asks a made-up
//! user about one it does not know, and answers the few commands this client sends, in the words of Android 11.

use super::key::{signed_by, Key, TOKEN};
use super::on::On;
use super::{helper, shell};
use super::wire::{read, write, Connection, Kind, Message, Refusal, AUTH_PUBLIC_KEY, AUTH_SIGNATURE, AUTH_TOKEN};
use lookup::Songs;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::AsyncWrite;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{broadcast, mpsc, watch};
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

    /// All that the session of an app says, by the helper, which is put there for it.
    pub async fn full(&mut self, package: &str) -> Result<String, String> {
        let line = helper::ask(package).ok_or("no package")?;
        let mut said = self.in_its_time(&line).await?;
        if helper::is_missing(&said) {
            for line in helper::put() {
                self.says(&line).await?;
            }
            said = self.in_its_time(&line).await?;
        }
        Ok(said)
    }

    /// As the follower runs it: a box that is starting an app takes long over it.
    async fn in_its_time(&mut self, line: &str) -> Result<String, String> {
        self.0.start(line).await.map_err(|e| e.to_string())?;
        self.0.finished(super::AT_MOST).await.map_err(|e| e.to_string())?.ok_or_else(|| "the helper takes too long".into())
    }

    /// What the remote shows of it, with all that the helper and Spotify have to add.
    pub async fn shown(&mut self, front: Option<&str>) -> Result<String, String> {
        let Some(session) = shell::playing(&self.says(shell::PLAYING).await?, front) else { return Ok("nothing".into()) };
        let (mut on, mut songs) = (On::now(None, session), Songs::default());
        let said = self.full(on.package()).await?;
        on.told(helper::read(&said, on.package(), on.described()));
        if let Some(song) = on.song_at_spotify() {
            songs.ask(&song.track, &song.by, lookup::at_spotify);
            songs.answered().await;
        }
        let media = on.media(&songs, false);
        Ok(format!("{:?} by {:?}, {} s long, picture {}", media.title, media.subtitle, media.total.as_secs(), media.image.chars().take(100).collect::<String>()))
    }

    /// Takes the helper off the box again, and says what of ours is left there.
    pub async fn tidy(&mut self) -> Result<String, String> {
        self.says(&helper::remove()).await
    }

    /// What plays, in the box's own words, and the app that is taken from it, with what is made of that, while `front` is the
    /// app in front.
    pub async fn playing(&mut self, front: Option<&str>) -> Result<(String, Option<(String, String)>), String> {
        let answer = self.says(shell::PLAYING).await?;
        let made = shell::playing(&answer, front).map(|s| (s.package.clone(), format!("{s:?}")));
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
    /// What only the helper finds in it, by its names there: `("android.media.metadata.DURATION", "219701")`.
    pub also: Vec<(String, String)>,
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
    typed: Mutex<Vec<String>>,
    session: Mutex<Option<FakeSession>>,
    looks: AtomicUsize,
    /// The helper as far as it has come, in its letters.
    coming: Mutex<String>,
    has_helper: AtomicBool,
    /// What it answers instead of what there is, on a box it does not work on.
    fails: Mutex<Option<String>>,
    helped: AtomicUsize,
    /// How long that takes.
    helper_takes: Mutex<Duration>,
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
            typed: Mutex::default(),
            session: Mutex::default(),
            looks: AtomicUsize::new(0),
            coming: Mutex::default(),
            has_helper: AtomicBool::new(false),
            fails: Mutex::default(),
            helped: AtomicUsize::new(0),
            helper_takes: Mutex::default(),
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

    /// Drops whoever is connected, as when the net was away.
    pub fn hang_up(&self) {
        let _ = self.shared.kick.send(());
    }

    /// The keys typed on it, a line for each time.
    pub fn typed(&self) -> Vec<String> {
        self.shared.typed.lock().unwrap().clone()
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

    /// Whether it was given the helper, whole.
    pub fn has_helper(&self) -> bool {
        self.shared.has_helper.load(Ordering::SeqCst)
    }

    /// How often that was run.
    pub fn helped(&self) -> usize {
        self.shared.helped.load(Ordering::SeqCst)
    }

    /// How long it takes from now on, while the box goes on with everything else.
    pub fn set_helper_takes(&self, time: Duration) {
        *self.shared.helper_takes.lock().unwrap() = time;
    }

    /// From now on the helper only says this there; `None` for a box it works on.
    pub fn set_helper_fails(&self, saying: Option<&str>) {
        *self.shared.fails.lock().unwrap() = saying.map(str::to_string);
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
    let (mut from, mut to) = tcp.split();
    let (come, coming) = mpsc::unbounded_channel();
    let reading = async {
        while let Ok(message) = read(&mut from).await {
            let _ = come.send(message);
        }
    };
    tokio::select! {
        served = serve(coming, &mut to, shared) => served,
        () = reading => Ok(()),
    }
}

/// A command in the fake's shell, on a stream of its own.
struct Running {
    ours: u32,
    theirs: u32,
    command: String,
    /// When it is done.
    at: Instant,
    /// What it has printed, once it is done, in parts: a box waits for each to be taken before it sends the next.
    left: Option<VecDeque<Vec<u8>>>,
    waits: bool,
}

/// Runs what is asked, each command beside the others.
async fn serve(mut coming: mpsc::UnboundedReceiver<Message>, to: &mut (impl AsyncWrite + Unpin), shared: &Shared) -> io::Result<()> {
    let (mut streams, mut all) = (100, Vec::<Running>::new());
    loop {
        let next = all.iter().enumerate().filter(|(_, run)| !run.waits).min_by_key(|(_, run)| run.at).map(|(i, run)| (i, run.at));
        let message = tokio::select! {
            biased;
            message = coming.recv() => message,
            () = tokio::time::sleep_until(next.map_or_else(Instant::now, |(_, at)| at).into()), if next.is_some() => {
                let Some((i, _)) = next else { continue };
                let run = &mut all[i];
                let command = &run.command;
                let left = run.left.get_or_insert_with(|| {
                    let answer = self::run(command, shared).into_bytes();
                    let (first, second) = answer.split_at(answer.len() / 2);
                    [first, second].map(<[u8]>::to_vec).into()
                });
                match left.pop_front() {
                    Some(part) => {
                        run.waits = true;
                        write(to, Message::new(Kind::Write, run.ours, run.theirs, part)).await?;
                    }
                    None => {
                        write(to, Message::new(Kind::Close, run.ours, run.theirs, [])).await?;
                        all.remove(i);
                    }
                }
                continue;
            }
        };
        let Some(message) = message else { return Ok(()) };
        match message.kind {
            Kind::Open => {
                let (theirs, destination) = (message.arg0, String::from_utf8_lossy(&message.payload).into_owned());
                let Some(command) = destination.strip_prefix("shell:").and_then(|c| c.strip_suffix('\0')) else {
                    write(to, Message::new(Kind::Close, 0, theirs, [])).await?;
                    continue;
                };
                streams += 1;
                write(to, Message::new(Kind::Okay, streams, theirs, [])).await?;
                let is_helper = command.contains("R3cuiSays") && shared.has_helper.load(Ordering::SeqCst);
                let takes = if is_helper { *shared.helper_takes.lock().unwrap() } else { Duration::ZERO };
                all.push(Running { ours: streams, theirs, command: command.into(), at: Instant::now() + takes, left: None, waits: false });
            }
            Kind::Okay => all.iter_mut().filter(|run| (run.theirs, run.ours) == (message.arg0, message.arg1)).for_each(|run| run.waits = false),
            Kind::Close => all.retain(|run| (run.theirs, run.ours) != (message.arg0, message.arg1)),
            _ => {}
        }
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
        _ if command.contains("R3cuiSays") => {
            if !shared.has_helper.load(Ordering::SeqCst) {
                return "r3cui-says: none\n".into();
            }
            shared.helped.fetch_add(1, Ordering::SeqCst);
            let asked = command.split("R3cuiSays ").nth(1).and_then(|rest| rest.split(';').next()).unwrap_or_default();
            shared.fails.lock().unwrap().clone().unwrap_or_else(|| all_said(shared.session.lock().unwrap().as_ref().filter(|s| s.package == asked)))
        }
        _ if command.starts_with("echo '") => {
            let mut coming = shared.coming.lock().unwrap();
            if !command.contains("' >> ") {
                coming.clear();
            }
            coming.push_str(command.split('\'').nth(1).unwrap_or_default());
            String::new()
        }
        _ if command.starts_with("base64 -d < ") => {
            shared.has_helper.store(helper::is_whole(&shared.coming.lock().unwrap()), Ordering::SeqCst);
            String::new()
        }
        shell::STILL_THERE => "here\n".into(),
        _ if command.starts_with("input keyevent ") => {
            let keys = command.trim_start_matches("input keyevent ").split(" && ").next().unwrap_or_default();
            shared.typed.lock().unwrap().push(keys.replace("KEYCODE_", ""));
            format!("{}\n", shell::TYPED)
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

/// What the helper prints of a session.
fn all_said(session: Option<&FakeSession>) -> String {
    let Some(s) = session else { return "sessions=1\n".into() };
    let shown = [("TITLE", &s.title), ("ARTIST", &s.subtitle), ("ALBUM", &s.album)].into_iter().filter(|(_, is)| !is.is_empty());
    let shown = shown.map(|(name, is)| format!("android.media.metadata.{name}={is}\n")).collect::<String>();
    let also = s.also.iter().map(|(name, is)| format!("{name}={is}\n")).collect::<String>();
    format!("sessions=1\npackage={}\n{shown}{also}", s.package)
}

fn sessions(session: Option<&FakeSession>, up: Duration) -> String {
    let record = session.map_or_else(String::new, |s| {
        let or_null = |text: &str| if text.is_empty() { "null".to_string() } else { text.to_string() };
        let (state, speed) = if s.paused { (2, "0.0") } else { (3, "1.0") };
        format!(
            "    {0} {0}/media (userId=0)\n      ownerPid=2817, ownerUid=10088, userId=0\n      package={0}\n      launchIntent=null\n      mediaButtonReceiver=null\n      active=true\n      flags=3\n      rating type=0\n      controllers: 4\n      state=PlaybackState {{state={state}, position={1}, buffered position=0, speed={speed}, updated={2}, actions=1078, custom actions=[], active item id=-1, error=null}}\n      audioAttrs=AudioAttributes: usage=USAGE_MEDIA content=CONTENT_TYPE_MOVIE flags=0x0 tags= bundle=null\n      volumeType=1, controlType=2, max=0, current=0\n      metadata: size={6}, description={3}, {4}, {5}\n      queueTitle=null, size=0\n",
            s.package,
            s.position_seconds * 1000,
            up.as_millis(),
            or_null(&s.title),
            or_null(&s.subtitle),
            or_null(&s.album),
            3 + s.also.len(),
        )
    });
    format!("{:.2} 9000.50\nMEDIA SESSION SERVICE (dumpsys media_session)\n\n1 sessions listeners.\nGlobal priority session is null\nUser Records:\nRecord for full_user=0\n  Media button session is null\n  Sessions Stack - have {} sessions:\n{record}\nAudio playback (lastly played comes first)\n", up.as_secs_f64(), usize::from(session.is_some()))
}
