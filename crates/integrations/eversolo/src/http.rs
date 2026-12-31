//! Asking the streamer: one GET at a time, on threads of their own.

use serde_json::Value;
use std::fmt;
use std::io::Read;
use std::time::Duration;

/// Where the interface is, unless the setup says otherwise.
pub const PORT: u16 = 9529;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const TIMEOUT: Duration = Duration::from_secs(4);
/// How it is it may be asked while it reads a new library or starts a stream: then it is slow to say, and still there.
const PATIENCE: Duration = Duration::from_secs(8);
/// A state is a few kilobytes.
const MAX_BODY: u64 = 1 << 20;
/// What its answers carry in `status` when it did as told.
const DONE: i64 = 200;

pub type Query = Vec<(&'static str, String)>;

/// Why there is no answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Silence {
    /// Nobody answered: it is off, or out of reach.
    Nobody(String),
    /// Somebody did, and not as an Eversolo does.
    Stranger(String),
}

impl fmt::Display for Silence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (Self::Nobody(why) | Self::Stranger(why)) = self;
        f.write_str(why)
    }
}

#[derive(Clone)]
pub struct Player {
    base: String,
    agent: ureq::Agent,
}

impl Player {
    /// At `address` as it was typed; a port in it goes before `port`.
    pub fn new(address: &str, port: u16) -> Self {
        let rest = address.trim().split_once("://").map_or(address.trim(), |(_, rest)| rest);
        let host = rest.split('/').next().unwrap_or(rest);
        let has_port = host.rsplit_once(':').is_some_and(|(name, port)| port.parse::<u16>().is_ok() && (!name.contains(':') || name.ends_with(']')));
        let base = if has_port { format!("http://{host}") } else { format!("http://{host}:{port}") };
        Self { base, agent: ureq::AgentBuilder::new().timeout_connect(CONNECT_TIMEOUT).timeout(TIMEOUT).redirects(0).build() }
    }

    /// `path` on the streamer, as a whole address.
    pub fn url(&self, path: &str) -> String {
        format!("{}{path}", self.base)
    }

    pub async fn ask(&self, path: &'static str) -> Result<Value, Silence> {
        self.ask_within(path, TIMEOUT).await
    }

    /// The same, with more patience.
    pub async fn ask_patiently(&self, path: &'static str) -> Result<Value, Silence> {
        self.ask_within(path, PATIENCE).await
    }

    async fn ask_within(&self, path: &'static str, within: Duration) -> Result<Value, Silence> {
        let body = self.get(path, Vec::new(), within).await?;
        serde_json::from_slice(&body).map_err(|e| Silence::Stranger(format!("{path}: {e}")))
    }

    /// Has it do something; what it says to that matters only when it says no.
    pub async fn tell(&self, path: &'static str, query: Query) -> Result<(), Silence> {
        let body = self.get(path, query, TIMEOUT).await?;
        let status = serde_json::from_slice::<Value>(&body).ok().and_then(|v| crate::wire::number(&v["status"]));
        match status {
            Some(s) if s as i64 != DONE => Err(Silence::Stranger(format!("{path}: answered {s}"))),
            _ => Ok(()),
        }
    }

    async fn get(&self, path: &'static str, query: Query, within: Duration) -> Result<Vec<u8>, Silence> {
        let request = query.iter().fold(self.agent.get(&self.url(path)).timeout(within), |r, (key, value)| r.query(key, value));
        let asked = tokio::task::spawn_blocking(move || {
            let answer = request.call().map_err(|e| match e {
                ureq::Error::Status(status, _) => Silence::Stranger(format!("{path}: HTTP {status}")),
                ureq::Error::Transport(t) => Silence::Nobody(t.to_string()),
            })?;
            let mut body = Vec::new();
            answer.into_reader().take(MAX_BODY).read_to_end(&mut body).map_err(|e| Silence::Nobody(format!("{path}: {e}")))?;
            Ok(body)
        });
        asked.await.map_err(|e| Silence::Nobody(e.to_string()))?
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_taken_as_people_write_it() {
        let url = |typed: &str| Player::new(typed, PORT).url("/x");
        for typed in ["192.168.1.50", " 192.168.1.50 ", "http://192.168.1.50", "http://192.168.1.50/", "192.168.1.50:9529"] {
            assert_eq!(url(typed), "http://192.168.1.50:9529/x", "{typed:?}");
        }
        assert_eq!(url("eversolo.local:8080"), "http://eversolo.local:8080/x", "a port that was typed goes first");
        assert_eq!(url("[fe80::1]"), "http://[fe80::1]:9529/x");
    }
}
