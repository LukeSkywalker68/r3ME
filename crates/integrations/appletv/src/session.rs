//! The running connection: connects (and reconnects, backing off), verifies the pairing, opens the TV-remote
//! session as pyatv does, and from then on sends what it is asked to and publishes `TvState`. The icons of the TV's apps
//! are asked for as Apple's own remote does, which ratv found out (see `playing`).

use crate::channel::Channel;
use crate::credentials::Credentials;
use crate::endpoint::Endpoint;
use crate::error::{Error, Result};
use crate::opack::Value;
use crate::pairing::dial;
use crate::playing::NowPlaying;
use crate::protocol::{button, event, frame, key, kind, name, request, Attention, HidCommand, MediaCommand, TV_REMOTE_PROTOCOL, TV_REMOTE_SERVICE};
use crate::state::{Link, TvState};
use crate::text::{self, Field};
use crate::verify::verify;
use r3cui_sdk::api::TextField;
use r3cui_sdk::ws::Backoff;
use socket2::{SockRef, TcpKeepalive};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, oneshot, watch, Notify};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(5);
/// The TV says nothing while nothing happens, so a vanished one is noticed by TCP itself: probes after this much
/// silence, this far apart, this many unanswered.
const KEEPALIVE_IDLE: Duration = Duration::from_secs(20);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(5);
const KEEPALIVE_PROBES: u32 = 3;

const CLIENT_MODEL: &str = "iPhone10,6";
const CLIENT_NAME: &str = "r3cui";
const CLIENT_VERSION: &str = "170.18";

#[derive(Debug)]
enum Command {
    Press(HidCommand),
    Media(MediaCommand),
    Skip(i32),
    Launch(String, oneshot::Sender<Answer>),
    /// There is a text to be typed (`AppleTvHandle::typed`).
    Type,
    /// Asks for apps, and hands the answer over.
    Apps(Value, oneshot::Sender<Answer>),
}

/// What the TV said to a request, or how it refused it.
type Answer = std::result::Result<Value, String>;

/// What becomes of an answer that nobody stops for: it is made sense of by what was asked, or handed over.
enum Awaited {
    Here(&'static str),
    There(&'static str, oneshot::Sender<Answer>),
}

type Outbox = Arc<Mutex<Option<mpsc::UnboundedSender<Command>>>>;

/// Follows an Apple TV and sends it commands. Cheap to clone; the connection ends when the last clone is dropped.
#[derive(Clone)]
pub struct AppleTvHandle {
    state: watch::Receiver<TvState>,
    outbox: Outbox,
    hurry: Arc<Notify>,
    /// What is to be in the text field next. The TV takes a moment over each, and of several only the last counts.
    typed: Typed,
}

type Typed = Arc<Mutex<Option<String>>>;

/// Starts following the TV on the current tokio runtime. It connects in the background and keeps doing so.
pub fn connect(endpoint: impl Into<Endpoint>, credentials: &Credentials) -> AppleTvHandle {
    let (state_tx, state) = watch::channel(TvState::default());
    let (outbox, hurry, typed) = (Outbox::default(), Arc::<Notify>::default(), Typed::default());
    tokio::spawn(run(endpoint.into(), credentials.clone(), state_tx, outbox.clone(), hurry.clone(), typed.clone()));
    AppleTvHandle { state, outbox, hurry, typed }
}

impl AppleTvHandle {
    pub fn state(&self) -> TvState {
        self.state.borrow().clone()
    }

    pub fn watch(&self) -> watch::Receiver<TvState> {
        self.state.clone()
    }

    /// Tries to connect now, rather than after the pause under way.
    pub fn hurry(&self) {
        self.hurry.notify_waiters();
    }

    /// A button, pressed and released.
    pub fn press(&self, button: HidCommand) -> Result<()> {
        self.send(Command::Press(button))
    }

    pub fn media(&self, command: MediaCommand) -> Result<()> {
        self.send(Command::Media(command))
    }

    /// Moves what is playing on by so many seconds, or back.
    pub fn skip(&self, seconds: i32) -> Result<()> {
        self.send(Command::Skip(seconds))
    }

    /// Opens an app by its bundle identifier (`com.netflix.Netflix`), or a URL in whichever app claims it. What comes back
    /// hears whether the TV did, which some never say.
    pub fn launch(&self, bundle_id_or_url: &str) -> Result<oneshot::Receiver<Answer>> {
        let (answer, answered) = oneshot::channel();
        self.send(Command::Launch(bundle_id_or_url.into(), answer))?;
        Ok(answered)
    }

    /// Makes this all there is in the text field that has the focus. Nothing happens without one.
    pub fn set_text(&self, text: &str) -> Result<()> {
        *self.typed.lock().unwrap() = Some(text.into());
        self.send(Command::Type)
    }

    /// The apps the TV has: their bundle identifiers, in order, and their names. `None` when it cannot be asked.
    pub async fn apps(&self) -> Option<Vec<(String, String)>> {
        let named = |(id, name): &(Value, Value)| Some((id.as_str()?.to_string(), name.as_str()?.to_string()));
        let mut apps: Vec<(String, String)> = self.ask_for_apps(content([])).await?.entries().iter().filter_map(named).collect();
        apps.sort();
        Some(apps).filter(|all| !all.is_empty())
    }

    /// The icon of an app, as the TV's home screen has it: a wide PNG. `None` from a TV too old to hand it over.
    pub async fn app_icon(&self, bundle: &str) -> Option<Vec<u8>> {
        // A TV tells of them by their places, which are in the order of their identifiers.
        let apps = self.apps().await?;
        let place = apps.iter().position(|(id, _)| id == bundle)?;
        for at in std::iter::once(place).chain((0..apps.len()).filter(|at| *at != place)) {
            let (id, icon) = self.app_at(at).await?;
            if id == bundle {
                return icon;
            }
        }
        None
    }

    async fn app_at(&self, place: usize) -> Option<(String, Option<Vec<u8>>)> {
        // One at a time: the pictures of a dozen make an answer longer than a TV's messages may be.
        let which = [(key::INCLUDE_METADATA, Value::Bool(true)), (key::RANGE_START, Value::from(place.to_string())), (key::RANGE_COUNT, Value::from("1")), (key::USE_PNG, Value::Bool(true))];
        let answer = self.ask_for_apps(content(which)).await?;
        let (id, about) = answer.get(key::APP_INFOS)?.entries().first()?;
        Some((id.as_str()?.to_string(), about.get(key::APP_IMAGE).and_then(Value::as_data).map(<[u8]>::to_vec)))
    }

    async fn ask_for_apps(&self, which: Value) -> Option<Value> {
        let (answer, answered) = oneshot::channel();
        self.send(Command::Apps(which, answer)).ok()?;
        tokio::time::timeout(REQUEST_TIMEOUT, answered).await.ok()?.ok()?.ok()
    }

    fn send(&self, command: Command) -> Result<()> {
        let outbox = self.outbox.lock().unwrap();
        outbox.as_ref().ok_or(Error::NotConnected)?.send(command).map_err(|_| Error::NotConnected)
    }
}

async fn run(mut endpoint: Endpoint, credentials: Credentials, state: watch::Sender<TvState>, outbox: Outbox, hurry: Arc<Notify>, typed: Typed) {
    let mut backoff = Backoff::new();
    let mut last = None;
    loop {
        backoff.begin_attempt();
        let started = Instant::now();
        let ended = tokio::select! {
            ended = follow(&mut endpoint, &credentials, &state, &outbox, &typed, &mut last) => ended,
            () = state.closed() => return,
        };
        *outbox.lock().unwrap() = None;
        backoff.connection_ended(started.elapsed());
        let link = if matches!(ended, Error::NotPaired) { Link::NotPaired } else { Link::Down };
        tracing::debug!(host = %endpoint.host, "appletv connection ended: {ended}");
        state.send_replace(TvState::down(link));
        tokio::select! {
            () = tokio::time::sleep(backoff.delay()) => {}
            () = hurry.notified() => {}
            () = state.closed() => return,
        }
    }
}

fn keep_alive(tcp: &TcpStream) {
    let probes = TcpKeepalive::new().with_time(KEEPALIVE_IDLE).with_interval(KEEPALIVE_INTERVAL).with_retries(KEEPALIVE_PROBES);
    if let Err(e) = SockRef::from(tcp).set_tcp_keepalive(&probes) {
        tracing::debug!("appletv: no TCP keepalive: {e}");
    }
}

/// One connection's life; returns why it ended.
async fn follow(endpoint: &mut Endpoint, credentials: &Credentials, state: &watch::Sender<TvState>, outbox: &Outbox, typed: &Typed, last: &mut Option<Field>) -> Error {
    let (tcp, port) = match dial(endpoint).await {
        Ok(dialled) => dialled,
        Err(e) => return e,
    };
    endpoint.last_port = Some(port);
    keep_alive(&tcp);
    let mut session = Session { channel: Channel::new(tcp), next_xid: u64::from(u16::from_le_bytes(crate::crypto::random())), waiting: HashMap::new(), now_playing: NowPlaying::default(), typed, is_typing: false, is_new: true, last, state };
    let (commands, mut queued) = mpsc::unbounded_channel();
    let result: Result<()> = async {
        verify(&mut session.channel, credentials).await?;
        session.open(credentials).await?;
        state.send_modify(|s| s.link = Link::Up);
        *outbox.lock().unwrap() = Some(commands);
        loop {
            tokio::select! {
                incoming = session.channel.recv() => {
                    let (_, message) = incoming?;
                    session.take(&message);
                }
                Some(command) = queued.recv() => session.perform(command).await?,
            }
        }
    }
    .await;
    result.err().unwrap_or(Error::Closed)
}

struct Session<'a> {
    channel: Channel<TcpStream>,
    next_xid: u64,
    /// Requests not waited for, by transaction.
    waiting: HashMap<u64, Awaited>,
    now_playing: NowPlaying,
    typed: &'a Typed,
    /// The field is being asked for anew: that it goes for a moment is this client's own doing.
    is_typing: bool,
    /// The TV has not said yet whether a text field has the focus.
    is_new: bool,
    /// The one that had it last, over whichever connection.
    last: &'a mut Option<Field>,
    state: &'a watch::Sender<TvState>,
}

fn content<const N: usize>(pairs: [(&'static str, Value); N]) -> Value {
    Value::dict(pairs)
}

impl Session<'_> {
    fn xid(&mut self) -> u64 {
        self.next_xid += 1;
        self.next_xid
    }

    /// Sends a request and leaves its answer to `take`.
    async fn ask(&mut self, what: &'static str, content: Value) -> Result<u64> {
        self.ask_for(what, content, Awaited::Here(what)).await
    }

    async fn ask_for(&mut self, what: &'static str, content: Value, awaited: Awaited) -> Result<u64> {
        let xid = self.xid();
        self.waiting.insert(xid, awaited);
        self.channel.send(frame::ENCRYPTED_OPACK, &request(what, content, xid)).await?;
        Ok(xid)
    }

    /// Sends a request and waits for its answer, taking in whatever else arrives meanwhile.
    async fn call(&mut self, what: &'static str, content: Value) -> Result<Value> {
        let xid = self.ask(what, content).await?;
        self.waiting.remove(&xid);
        tokio::time::timeout(REQUEST_TIMEOUT, async {
            loop {
                let (_, message) = self.channel.recv().await?;
                if message.get(key::KIND).and_then(Value::as_u64) == Some(kind::RESPONSE) && message.get(key::XID).and_then(Value::as_u64) == Some(xid) {
                    return match message.get(key::ERROR_MESSAGE).and_then(Value::as_str) {
                        Some(error) => Err(Error::Remote(error.into())),
                        None => Ok(message.get(key::CONTENT).cloned().unwrap_or(Value::Null)),
                    };
                }
                self.take(&message);
            }
        })
        .await
        .map_err(|_| Error::Timeout)?
    }

    async fn tell(&mut self, what: &'static str, content: Value) -> Result<()> {
        let xid = self.xid();
        self.channel.send(frame::ENCRYPTED_OPACK, &event(what, content, xid)).await
    }

    /// The opening pyatv's `CompanionAPI.connect` makes, less the touch session this remote does not use. A tvOS 26 TV acts on nothing until `TVRCSessionStart`; older ones do not know it and say so.
    async fn open(&mut self, credentials: &Credentials) -> Result<()> {
        let id = String::from_utf8_lossy(&credentials.client_id).replace('-', "");
        let device_id = id.as_bytes().chunks(2).take(6).map(|pair| String::from_utf8_lossy(pair).to_uppercase()).collect::<Vec<_>>().join(":");
        let about = content([
            ("_bf", Value::Int(0)),
            ("_cf", Value::Int(512)),
            ("_clFl", Value::Int(128)),
            // Without an identifier here the TV pushes no power state.
            ("_i", Value::from(id.chars().take(12).collect::<String>())),
            ("_idsID", Value::Data(credentials.client_id.clone())),
            ("_pubID", Value::from(device_id)),
            ("_sf", Value::Int(256)),
            ("_sv", Value::from(CLIENT_VERSION)),
            ("model", Value::from(CLIENT_MODEL)),
            ("name", Value::from(CLIENT_NAME)),
        ]);
        self.call(name::SYSTEM_INFO, about).await?;
        let session_id = u64::from(u32::from_le_bytes(crate::crypto::random()));
        self.call(name::SESSION_START, content([(key::SERVICE_TYPE, Value::from(TV_REMOTE_SERVICE)), (key::SESSION_ID, Value::Int(session_id))])).await?;
        match self.call(name::TV_REMOTE_SESSION_START, content([(key::PROTOCOL_VERSION, Value::from(TV_REMOTE_PROTOCOL))])).await {
            Ok(_) => {}
            Err(e @ (Error::Remote(_) | Error::Timeout)) => tracing::debug!("appletv: no TV remote session: {e}"),
            Err(e) => return Err(e),
        }
        // Some tvOS builds never answer this one, so it is not waited for; the events below tell the same.
        self.ask(name::FETCH_ATTENTION, content([])).await?;
        for wanted in [name::SYSTEM_STATUS, name::TV_SYSTEM_STATUS, name::NOW_PLAYING] {
            self.tell(name::INTEREST, content([(key::REGISTER_EVENTS, Value::Array(vec![Value::from(wanted)]))])).await?;
        }
        // The TV answers this with nothing, and then sends what is playing as an event.
        self.ask(name::FETCH_NOW_PLAYING, content([])).await?;
        self.ask(name::TEXT_START, content([])).await?;
        Ok(())
    }

    /// Takes in a message that nobody is waiting for: an event (the power state, what is playing), or the answer
    /// to an `ask`.
    fn take(&mut self, message: &Value) {
        let body = message.get(key::CONTENT);
        let attention = || body.and_then(|c| c.get(key::STATE)).and_then(Value::as_u64).and_then(Attention::from_code);
        match message.get(key::KIND).and_then(Value::as_u64) {
            Some(kind::EVENT) => {
                let event = message.get(key::NAME).and_then(Value::as_str).unwrap_or_default();
                if event == name::SYSTEM_STATUS || event == name::TV_SYSTEM_STATUS {
                    self.set_attention(attention());
                } else if event == name::NOW_PLAYING {
                    self.set_playing(body.and_then(|c| c.get(key::NOW_PLAYING_INFO)).and_then(Value::as_data));
                } else if event == name::TEXT_STARTED || event == name::TEXT_STOPPED && !self.is_typing {
                    self.set_field(body);
                }
            }
            Some(kind::RESPONSE) => {
                let Some(asked) = message.get(key::XID).and_then(Value::as_u64).and_then(|xid| self.waiting.remove(&xid)) else { return };
                let said = message.get(key::ERROR_MESSAGE).and_then(Value::as_str).map(String::from);
                let error = said.or_else(|| message.get(key::ERROR_CODE).and_then(Value::as_u64).filter(|code| *code != 0).map(|code| format!("error {code}")));
                if let (Awaited::Here(what) | Awaited::There(what, _), Some(error)) = (&asked, &error) {
                    tracing::debug!("appletv: {what} failed: {error}");
                }
                match (asked, error) {
                    (Awaited::Here(name::FETCH_ATTENTION), None) => self.set_attention(attention()),
                    (Awaited::Here(name::TEXT_START), None) => self.set_field(body),
                    (Awaited::Here(_), _) => {}
                    (Awaited::There(_, answer), None) => drop(answer.send(Ok(body.cloned().unwrap_or(Value::Null)))),
                    (Awaited::There(_, answer), Some(error)) => drop(answer.send(Err(error))),
                }
            }
            _ => {}
        }
    }

    fn set_attention(&self, attention: Option<Attention>) {
        if attention.is_some() {
            self.state.send_if_modified(|s| std::mem::replace(&mut s.attention, attention) != attention);
        }
    }

    /// Takes in which text field has the focus, if `body` tells of one. It is the one that had it last while the TV has the same
    /// keyboard up for it, while it is asked for anew, or where it is just as it was before the connection went.
    fn set_field(&mut self, body: Option<&Value>) {
        let field = body.and_then(|c| c.get(key::TEXT)).and_then(Value::as_data).and_then(text::read);
        let (is_typing, is_first) = (self.is_typing, std::mem::replace(&mut self.is_new, false));
        let field = field.map(|field| {
            let is_same = |was: &&Field| is_typing || was.session == field.session || is_first && (&was.app, &was.text) == (&field.app, &field.text);
            let id = self.last.as_ref().filter(is_same).map_or_else(TextField::next_id, |was| was.id);
            Field { id, ..field }
        });
        if field.is_some() {
            self.last.clone_from(&field);
        }
        self.state.send_if_modified(|s| std::mem::replace(&mut s.field, field.clone()) != field);
    }

    /// Makes `text` what is in the field, as pyatv does: the field is asked for anew first, for what is in it by now.
    async fn type_text(&mut self, text: String) -> Result<()> {
        if self.state.borrow().field.is_none() {
            return Ok(());
        }
        self.is_typing = true;
        let answer = match self.call(name::TEXT_STOP, content([])).await {
            Ok(_) => self.call(name::TEXT_START, content([])).await,
            Err(e) => Err(e),
        };
        match answer {
            Ok(body) => self.set_field(Some(&body)),
            Err(e @ (Error::Remote(_) | Error::Timeout)) => tracing::warn!("appletv: the text field: {e}"),
            Err(e) => return Err(e),
        }
        self.is_typing = false;
        let Some(field) = self.state.borrow().field.clone() else { return Ok(()) };
        // A field that says it is empty may hide what is in it, as one for a password: that is taken out first.
        if let Some(more) = text.strip_prefix(&field.text).filter(|_| !field.text.is_empty()) {
            if more.is_empty() {
                return Ok(());
            }
            self.change(text::insert(&field.session, more)).await?;
        } else {
            self.change(text::clear(&field.session)).await?;
            if !text.is_empty() {
                self.change(text::insert(&field.session, &text)).await?;
            }
        }
        self.last.iter_mut().for_each(|last| last.text.clone_from(&text));
        self.state.send_modify(|s| s.field.iter_mut().for_each(|field| field.text.clone_from(&text)));
        Ok(())
    }

    async fn change(&mut self, operation: Vec<u8>) -> Result<()> {
        self.tell(name::TEXT_CHANGE, content([(key::TEXT_VERSION, Value::Int(1)), (key::TEXT, Value::Data(operation))])).await
    }

    fn set_playing(&mut self, archive: Option<&[u8]>) {
        let Some(archive) = archive else { return };
        if tracing::enabled!(tracing::Level::TRACE) {
            tracing::trace!("appletv: what is playing, as the TV says it:\n  {}", crate::playing::told(archive).join("\n  "));
        }
        match self.now_playing.apply(archive, Instant::now(), SystemTime::now()) {
            Ok(()) => {
                let playing = self.now_playing.playing();
                self.state.send_if_modified(|s| {
                    let is_first = !std::mem::replace(&mut s.told, true);
                    std::mem::replace(&mut s.playing, playing.clone()) != playing || is_first
                });
            }
            Err(e) => tracing::debug!("appletv: what is playing could not be read: {e}"),
        }
    }

    async fn perform(&mut self, command: Command) -> Result<()> {
        match command {
            Command::Press(hid) => {
                // Sleep and wake are not held: pyatv sends only their release, and so does this.
                let states: &[u64] = if matches!(hid, HidCommand::Sleep | HidCommand::Wake) { &[button::UP] } else { &[button::DOWN, button::UP] };
                for &state in states {
                    self.ask(name::HID, content([(key::BUTTON_STATE, Value::Int(state)), (key::HID_COMMAND, Value::Int(hid.code()))])).await?;
                }
            }
            Command::Media(media) => {
                self.ask(name::MEDIA, content([(key::MEDIA_COMMAND, Value::Int(media.code()))])).await?;
            }
            Command::Skip(seconds) => {
                self.ask(name::MEDIA, content([(key::MEDIA_COMMAND, Value::Int(MediaCommand::SkipBy.code())), (key::SKIP_SECONDS, Value::Float(f64::from(seconds)))])).await?;
            }
            Command::Type => {
                let typed = self.typed.lock().unwrap().take();
                if let Some(text) = typed {
                    self.type_text(text).await?;
                }
            }
            Command::Launch(target, answer) => {
                let by = if target.contains("://") { key::URL } else { key::BUNDLE_ID };
                self.ask_for(name::LAUNCH_APP, content([(by, Value::from(target))]), Awaited::There(name::LAUNCH_APP, answer)).await?;
            }
            Command::Apps(which, answer) => {
                self.ask_for(name::FETCH_APPS, which, Awaited::There(name::FETCH_APPS, answer)).await?;
            }
        }
        Ok(())
    }
}
