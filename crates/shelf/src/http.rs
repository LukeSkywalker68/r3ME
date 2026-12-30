//! Requests to a media server, and the words for what goes wrong with one.

use serde::de::DeserializeOwned;
use serde::Serialize;
use std::io::Read;
use std::net::IpAddr;
use std::sync::{Arc, RwLock};
use std::time::Duration;

pub const TIMEOUT: Duration = Duration::from_secs(12);
const MAX_BODY: u64 = 16 << 20;
const USER_AGENT: &str = concat!("r3ME/", env!("CARGO_PKG_VERSION"));

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("Unreachable")]
    Unreachable(String),
    /// The login is over: signed out there, or the password was changed.
    #[error("Signed out")]
    SignedOut,
    /// `said` is what the server says, for people.
    #[error("{said}")]
    Refused { status: u16, said: String },
    /// It answers, but not as this server would.
    #[error("Unexpected answer")]
    Strange(String),
    /// Something the user has to do first, in words for them.
    #[error("{0}")]
    Missing(String),
}

/// What `Unreachable` says of a server whose certificate is not to be trusted.
const CERTIFICATE: &str = "Certificate";
/// Of one that was asked over `https`, and answers in plain `http`.
const PLAIN: &str = "Plain";
/// Of one that answers, but with which nothing safe can be agreed on.
const HANDSHAKE: &str = "Handshake";

impl Error {
    /// Why it cannot be reached, in words for people, where there is more to say than that.
    pub fn why_unreachable(&self) -> Option<&'static str> {
        let Self::Unreachable(kind) = self else { return None };
        let is = |of: ureq::ErrorKind| *kind == of.to_string();
        if kind == CERTIFICATE {
            Some("Its certificate is not trusted")
        } else if kind == PLAIN {
            Some("It does not speak https. Try http")
        } else if kind == HANDSHAKE {
            Some("The https connection fails")
        } else if is(ureq::ErrorKind::Dns) {
            Some("There is no such address")
        } else if is(ureq::ErrorKind::ConnectionFailed) {
            Some("Nothing answers at this address")
        } else {
            None
        }
    }

    /// Whether there is nobody at that port of the server, or no such server.
    pub fn is_nobody(&self) -> bool {
        matches!(self, Self::Unreachable(kind) if *kind == ureq::ErrorKind::ConnectionFailed.to_string())
    }

    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Refused { status, .. } => Some(*status),
            _ => None,
        }
    }
}

/// One request: where to, and what goes with it.
#[derive(Debug, Clone)]
pub struct Request {
    method: &'static str,
    url: String,
    headers: Vec<(&'static str, String)>,
    body: Option<Vec<u8>>,
    within: Duration,
}

impl Request {
    pub fn new(method: &'static str, url: impl Into<String>) -> Self {
        Self { method, url: url.into(), headers: vec![("Accept", "application/json".into())], body: None, within: TIMEOUT }
    }

    pub fn get(url: impl Into<String>) -> Self {
        Self::new("GET", url)
    }

    pub fn post(url: impl Into<String>) -> Self {
        Self::new("POST", url)
    }

    pub fn query(mut self, query: &[(&str, &str)]) -> Self {
        self.url = with_query(&self.url, query);
        self
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    pub fn headers(mut self, more: impl IntoIterator<Item = (&'static str, String)>) -> Self {
        self.headers.extend(more);
        self
    }

    pub fn json(mut self, body: &impl Serialize) -> Self {
        // Everything sent here is made of maps, lists and text.
        self.body = Some(serde_json::to_vec(body).unwrap_or_default());
        self.header("Content-Type", "application/json")
    }

    pub fn within(mut self, within: Duration) -> Self {
        self.within = within;
        self
    }
}

/// Connections kept open from one request to the next. Cheap to clone.
#[derive(Clone)]
pub struct Http(Arc<RwLock<ureq::Agent>>);

impl Default for Http {
    fn default() -> Self {
        Self(Arc::new(RwLock::new(agent())))
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().user_agent(USER_AGENT).build()
}

impl Http {
    /// Drops the connections kept open: after a sleep they may be dead, and a request would hang on one.
    pub fn reconnect(&self) {
        *self.0.write().unwrap_or_else(|e| e.into_inner()) = agent();
    }

    pub async fn json<T: DeserializeOwned>(&self, request: Request) -> Result<T> {
        serde_json::from_slice(&self.bytes(request).await?).map_err(|e| Error::Strange(e.to_string()))
    }

    /// For a request whose answer says nothing but that it was taken.
    pub async fn done(&self, request: Request) -> Result<()> {
        self.bytes(request).await.map(drop)
    }

    /// For an answer that is long, or no JSON: `take` reads it as it comes, on a thread that may wait.
    pub async fn read<T: Send + 'static>(&self, request: Request, take: impl FnOnce(&mut dyn Read) -> std::io::Result<T> + Send + 'static) -> Result<T> {
        let agent = self.0.read().unwrap_or_else(|e| e.into_inner()).clone();
        let done = tokio::task::spawn_blocking(move || {
            let answer = call(&agent, request)?;
            take(&mut answer.into_reader()).map_err(|e| Error::Unreachable(e.to_string()))
        });
        done.await.map_err(|e| Error::Unreachable(e.to_string()))?
    }

    async fn bytes(&self, request: Request) -> Result<Vec<u8>> {
        let agent = self.0.read().unwrap_or_else(|e| e.into_inner()).clone();
        tokio::task::spawn_blocking(move || exchange(&agent, request)).await.map_err(|e| Error::Unreachable(e.to_string()))?
    }
}

fn exchange(agent: &ureq::Agent, request: Request) -> Result<Vec<u8>> {
    let mut bytes = Vec::new();
    call(agent, request)?.into_reader().take(MAX_BODY).read_to_end(&mut bytes).map_err(|e| Error::Unreachable(e.to_string()))?;
    // An empty answer (204) reads as "nothing" for any type that has a default.
    Ok(if bytes.is_empty() { b"{}".to_vec() } else { bytes })
}

fn call(agent: &ureq::Agent, request: Request) -> Result<ureq::Response> {
    let mut call = agent.request(request.method, &request.url).timeout(request.within);
    for (name, value) in &request.headers {
        call = call.set(name, value);
    }
    let answer = match (request.body, request.method) {
        (Some(body), _) => call.send_bytes(&body),
        // Some servers want to be told that nothing comes.
        (None, "POST" | "PUT") => call.send_bytes(&[]),
        (None, _) => call.call(),
    };
    match answer {
        Ok(r) => Ok(r),
        Err(ureq::Error::Status(401, _)) => Err(Error::SignedOut),
        Err(ureq::Error::Status(status, r)) => {
            let mut said = String::new();
            let _ = r.into_reader().take(64 << 10).read_to_string(&mut said);
            Err(Error::Refused { status, said: plain(&said).unwrap_or_else(|| format!("The server answered {status}")) })
        }
        // The kind alone: the message can hold the address asked for, and that a token.
        Err(ureq::Error::Transport(t)) => {
            let why = std::error::Error::source(&t).map(ToString::to_string).unwrap_or_default();
            // A connection that is there, but on which nothing safe comes about, is of the same kind as none at all.
            let shaking = t.kind() == ureq::ErrorKind::ConnectionFailed && t.message().is_some_and(|m| m.starts_with("tls"));
            Err(Error::Unreachable(match () {
                () if why.contains("certificate") => CERTIFICATE.into(),
                () if shaking && why.contains("InvalidContentType") => PLAIN.into(),
                () if shaking => HANDSHAKE.into(),
                () => t.kind().to_string(),
            }))
        }
    }
}

/// A refusal's own words, when they are a line for people and no page or data.
fn plain(said: &str) -> Option<String> {
    let said = said.trim().trim_matches('"');
    (!said.is_empty() && said.len() < 160 && !said.starts_with(['<', '{', '['])).then(|| said.to_string())
}

/// The name and the port in an address, with or without what stands before and after them.
pub fn name_and_port(address: &str) -> (&str, Option<u16>) {
    let rest = address.trim().split_once("://").map_or(address.trim(), |(_, rest)| rest);
    let host = rest.split(['/', '?']).next().unwrap_or_default();
    match host.rsplit_once(':').and_then(|(name, port)| Some((name, port.parse().ok()?))) {
        Some((name, port)) => (name, Some(port)),
        None => (host, None),
    }
}

/// Whether a server of this name, or number, is one at home.
pub fn is_at_home(name: &str) -> bool {
    name.parse::<IpAddr>().is_ok() || !name.contains('.') || [".local", ".lan", ".home", ".internal"].iter().any(|end| name.ends_with(end))
}

/// The server's address as typed, made a URL: `https` for a name on the internet, `http` for an address at home.
pub fn base_url(typed: &str) -> String {
    let typed = typed.trim().trim_end_matches('/');
    if typed.contains("://") {
        return typed.to_string();
    }
    let (name, port) = name_and_port(typed);
    let plain = is_at_home(name) || port.is_some_and(|p| p != 443);
    format!("{}://{typed}", if plain { "http" } else { "https" })
}

/// A path or address with a query added to it.
pub fn with_query(path: &str, query: &[(&str, &str)]) -> String {
    let mut out = path.to_string();
    for (key, value) in query {
        out.push(if out.contains('?') { '&' } else { '?' });
        out.push_str(key);
        out.push('=');
        out.push_str(&escape(value));
    }
    out
}

/// Percent-encoded, for a path segment or a query value.
pub fn escape(text: &str) -> String {
    text.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// A random UUID, for a request's id or for what a remote is to a server.
pub fn uuid() -> String {
    let mut b = [0u8; 16];
    if let Err(e) = getrandom::getrandom(&mut b) {
        tracing::error!("no random numbers: {e}");
    }
    (b[6], b[8]) = (b[6] & 0x0F | 0x40, b[8] & 0x3F | 0x80);
    let hex: String = b.iter().map(|b| format!("{b:02x}")).collect();
    [&hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..]].join("-")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_becomes_a_url() {
        for (typed, url) in [
            ("silo.example.org", "https://silo.example.org"),
            (" https://silo.example.org/ ", "https://silo.example.org"),
            ("silo.example.org:443", "https://silo.example.org:443"),
            ("192.168.1.20:8080", "http://192.168.1.20:8080"),
            ("192.168.1.20", "http://192.168.1.20"),
            ("nas.local:8080", "http://nas.local:8080"),
            ("nas", "http://nas"),
        ] {
            assert_eq!(base_url(typed), url);
        }
    }

    #[test]
    fn queries_are_escaped_and_ids_are_version_4() {
        assert_eq!(with_query("/catalog", &[("library_id", "a b"), ("q", "é&")]), "/catalog?library_id=a%20b&q=%C3%A9%26");
        assert_eq!(with_query("/a?b=1", &[("c", "2")]), "/a?b=1&c=2");
        let id = uuid();
        assert_eq!((id.len(), id.as_bytes()[14]), (36, b'4'));
        assert_ne!(id, uuid());
    }

    #[tokio::test]
    async fn one_that_answers_is_not_taken_for_nobody() {
        use std::io::Write;
        // What it says to a greeting it does not understand.
        let asked = |says: &'static [u8]| async move {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let at = listener.local_addr().unwrap();
            let there = std::thread::spawn(move || {
                let (mut to, _) = listener.accept().unwrap();
                let _ = to.read(&mut [0; 2048]);
                let _ = to.write_all(says);
            });
            let e = Http::default().done(Request::get(format!("https://{at}"))).await.unwrap_err();
            there.join().unwrap();
            e
        };
        let plain = asked(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
        assert_eq!((plain.why_unreachable(), plain.is_nobody()), (Some("It does not speak https. Try http"), false));
        let silent = asked(b"").await;
        assert_eq!((silent.why_unreachable(), silent.is_nobody()), (Some("The https connection fails"), false));
        let nobody = Http::default().done(Request::get("https://127.0.0.1:1")).await.unwrap_err();
        assert_eq!((nobody.why_unreachable(), nobody.is_nobody()), (Some("Nothing answers at this address"), true));
    }

    #[test]
    fn only_words_for_people_are_taken_from_a_refusal() {
        assert_eq!(plain("\"Playback is not allowed\"\n").as_deref(), Some("Playback is not allowed"));
        for data in ["", "<html>", "{\"a\":1}", "[]"] {
            assert_eq!(plain(data), None);
        }
    }
}
