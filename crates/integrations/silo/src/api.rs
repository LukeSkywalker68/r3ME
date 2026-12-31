//! Requests to one Silo server, as the login session the user approved. The access token lives hours and is renewed
//! from the refresh token, which itself is renewed with it: `renewed` hands the newest one out to be kept, since a
//! login session nobody renews ends after a month.

use crate::wire::{Account, Capabilities, HouseholdSession, LiveStreams, LiveViewer, Page, Tokens, Whose};
use base64::Engine as _;
use r3cui_sdk::api::Paired;
use r3cui_sdk::run::is_over;
use serde::de::DeserializeOwned;
use serde::Serialize;
use shelf::http::with_query;
pub use shelf::http::{base_url, escape, uuid};
use std::io::Read;
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime};
use tokio::sync::{watch, Mutex};

pub const TIMEOUT: Duration = Duration::from_secs(12);
const MAX_BODY: u64 = 16 << 20;
/// An access token this close to its end is renewed before it is used.
const RENEW_BEFORE: Duration = Duration::from_secs(120);
/// How often a renewed refresh token is handed out to be kept: each time is a write to the remote's flash.
const KEEP_EVERY: Duration = Duration::from_secs(24 * 3600);
const CLIENT: &str = "r3ME";
const VERSION: &str = env!("CARGO_PKG_VERSION");
const USER_AGENT: &str = concat!("r3ME/", env!("CARGO_PKG_VERSION"));
/// How the remote names itself: Silo shows it on the page that approves its sign-in, in the list of sessions, and to
/// people picking a device on their phone.
pub const DEVICE_NAME: &str = "r3ME remote";
pub const DEVICE_PLATFORM: &str = "Unfolded Circle Remote 3";
/// The longest pause the server asks for that is waited out; a longer one is an answer to give the user.
const WAIT_MOST: Duration = Duration::from_secs(10);
/// However long it says, it is asked again after this.
const PAUSE_MOST: Duration = Duration::from_secs(300);

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("Unreachable")]
    Unreachable(String),
    /// The login session is over: signed out in Silo, or not used for a month.
    #[error("Signed out")]
    SignedOut,
    #[error("Use {0} as the address")]
    Moved(String),
    /// `kind` is what the server calls the problem, such as `conflict`: what to do goes by it, the detail is for people.
    #[error("{detail}")]
    Refused { status: u16, kind: String, detail: String, wait: Option<Duration> },
    #[error("Not a Silo server")]
    NotSilo(String),
}

impl Error {
    pub fn status(&self) -> Option<u16> {
        match self {
            Self::Refused { status, .. } => Some(*status),
            _ => None,
        }
    }

    pub fn kind(&self) -> &str {
        match self {
            Self::Refused { kind, .. } => kind,
            _ => "",
        }
    }

    /// What the request was about has changed meanwhile.
    pub fn is_conflict(&self) -> bool {
        self.kind() == "conflict" || self.status() == Some(409)
    }

    /// The server has no part in this for us, and asking again soon changes nothing.
    pub fn is_unable(&self) -> bool {
        matches!(self.kind(), "permission_denied" | "capability_disabled" | "capability_unsupported") || matches!(self.status(), Some(403 | 404))
    }

    /// The proof of the profile's PIN has run out.
    pub fn wants_pin(&self) -> bool {
        self.kind() == "profile_verification_required"
    }

    fn busy(wait: Duration) -> Self {
        Self::Refused { status: 429, kind: "rate_limited".into(), detail: "The server is busy. Try again in a moment".into(), wait: Some(wait) }
    }
}

/// What the server offers this profile. What it does not say it offers, it does not.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Abilities {
    /// It says what other devices play and passes commands on to them; a server without Redis cannot.
    pub devices: bool,
    /// It starts titles on them.
    pub launch: bool,
    /// It knows where each letter begins in a library.
    pub letters: bool,
    /// The most cards a row of the home page can be asked for; none when it takes no such wish.
    pub row_limit: Option<u32>,
}

#[derive(Clone)]
pub struct Api(Arc<Inner>);

struct Inner {
    base: String,
    agent: RwLock<ureq::Agent>,
    /// This remote, to the server: the same from sign-in on.
    device: String,
    session: Mutex<Session>,
    acting: RwLock<Acting>,
    renewed: watch::Sender<Paired>,
    abilities: RwLock<Abilities>,
    /// The server asked to be left alone until then.
    quiet_until: RwLock<Option<Instant>>,
}

/// A profile to the server: its id, and the proof of its PIN if it has one.
pub type Proven = (String, String);

/// Whom the requests are for.
#[derive(Debug, Clone, Default)]
pub struct Acting {
    pub profile: Option<Proven>,
    /// What it is called.
    pub name: String,
    /// The household's first profile, if the remote can act as that: it alone is told what the others play.
    pub manager: Option<Proven>,
    /// The names of all the account's profiles.
    pub names: Vec<String>,
}

impl Acting {
    /// Whose the playback is that the server lists for this profile.
    pub fn whose(&self) -> Whose {
        self.profile.as_ref().map_or(Whose::Unknown, |(id, _)| Whose::Of(id.clone(), self.name.clone()))
    }
}

struct Session {
    refresh: String,
    access: Option<(String, Instant)>,
    kept: Option<SystemTime>,
}

enum Body {
    None,
    Json(Vec<u8>),
}

/// What a request that needs a login goes with.
#[derive(Clone, Copy)]
struct Who<'a> {
    token: &'a str,
    profile: Option<&'a Proven>,
}

impl Api {
    /// `refresh` empty: only what needs no login works.
    pub fn new(base: String, device: String, refresh: String) -> Self {
        Self(Arc::new(Inner { base, agent: RwLock::new(agent()), device, session: Mutex::new(Session { refresh, access: None, kept: None }), acting: RwLock::default(), renewed: watch::channel(Vec::new()).0, abilities: RwLock::default(), quiet_until: RwLock::default() }))
    }

    /// Drops the connections kept open: after a sleep they may be dead, and a request would hang on one.
    pub fn reconnect(&self) {
        *self.0.agent.write().unwrap_or_else(|e| e.into_inner()) = agent();
    }

    /// The server's address, as set up.
    pub fn address(&self) -> &str {
        &self.0.base
    }

    /// This remote's id on the server.
    pub fn device(&self) -> &str {
        &self.0.device
    }

    /// The id Silo's own apps make of the server's address: the address in base64, as URLs have it.
    pub fn server_id(&self) -> String {
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(&self.0.base)
    }

    pub fn renewed(&self) -> watch::Receiver<Paired> {
        self.0.renewed.subscribe()
    }

    /// Hands something out to be kept in this remote's setup, along with what was handed out before.
    pub fn keep(&self, key: &'static str, value: String) {
        self.0.renewed.send_modify(|all| match all.iter_mut().find(|(k, _)| *k == key) {
            Some((_, kept)) => *kept = value,
            None => all.push((key, value)),
        });
    }

    /// The profile every request acts as.
    pub fn act_as(&self, acting: Acting) {
        *self.0.acting.write().unwrap_or_else(|e| e.into_inner()) = acting;
    }

    pub fn acting(&self) -> Acting {
        self.0.acting.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// What every profile of the account plays now.
    pub async fn household(&self) -> Result<Vec<HouseholdSession>> {
        let refused = || Error::Refused { status: 403, kind: "permission_denied".into(), detail: "The first profile has a PIN".into(), wait: None };
        let manager = self.acting().manager.ok_or_else(refused)?;
        Ok(self.signed::<Page<HouseholdSession>>("GET", "/profiles/household/sessions", Body::None, TIMEOUT, Some(manager)).await?.items)
    }

    pub async fn account(&self) -> Result<Account> {
        self.get("/account/me", &[]).await
    }

    /// Who of the account `me`, which is the one signed in, watches a live channel now. Only an administrator is told, and only
    /// as the household's first profile.
    pub async fn live(&self, me: &Account) -> Result<Vec<LiveViewer>> {
        let refused = |detail: &str| Error::Refused { status: 403, kind: "permission_denied".into(), detail: detail.into(), wait: None };
        let manager = self.acting().manager.ok_or_else(|| refused("The first profile has a PIN"))?;
        if me.role != "admin" {
            return Err(refused("Only an administrator is told"));
        }
        let all = self.signed::<LiveStreams>("GET", "/admin/tv/streams", Body::None, TIMEOUT, Some(manager)).await?.viewers;
        let ours = all.into_iter().filter(|v| v.user_id == me.id && v.state != "ended" && !v.session_id.is_empty());
        Ok(ours.map(|v| LiveViewer { channel_logo_url: self.link(&v.channel_logo_url), ..v }).collect())
    }

    /// What the server offered when it was last asked, with `look`.
    pub fn abilities(&self) -> Abilities {
        *self.0.abilities.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Asks the server what it offers: after signing in, for another profile, and when the remote was put down for a
    /// while. A server that does not know the question offers nothing of it.
    pub async fn look(&self) -> Result<()> {
        let ask = |path: &'static str| async move {
            match self.get::<Capabilities>(path, &[]).await {
                Err(e @ Error::Refused { .. }) if !e.wants_pin() => {
                    tracing::info!("silo {path}: {e}");
                    Ok(Capabilities::default())
                }
                other => other,
            }
        };
        let (playback, catalog, home) = tokio::try_join!(ask("/playback/capabilities"), ask("/catalog/search/capabilities"), ask("/home/capabilities"))?;
        let now = Abilities {
            devices: playback.has("remote_devices_v1"),
            launch: playback.has("playback_launch_v1"),
            letters: catalog.usable() && catalog.letter_index,
            row_limit: Some(home.row_item_limit_max).filter(|most| home.usable() && *most > 0),
        };
        tracing::info!("silo offers {now:?}");
        *self.0.abilities.write().unwrap_or_else(|e| e.into_inner()) = now;
        Ok(())
    }

    /// Where a link the server gave leads: its own pictures come as paths.
    pub fn link(&self, url: &str) -> String {
        if !url.starts_with('/') {
            return url.to_string();
        }
        let host = self.0.base.find("://").map_or(0, |i| i + 3);
        let origin = self.0.base[host..].find('/').map_or(self.0.base.as_str(), |i| &self.0.base[..host + i]);
        format!("{origin}{url}")
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        self.signed("GET", &with_query(path, query), Body::None, TIMEOUT, self.acting().profile).await
    }

    pub async fn post<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize, within: Duration) -> Result<T> {
        self.signed("POST", path, json(body)?, within, self.acting().profile).await
    }

    /// Reads something that needs no login.
    pub async fn ask<T: DeserializeOwned>(&self, path: &str) -> Result<T> {
        self.send("GET", path, Body::None, TIMEOUT, None).await
    }

    /// A request that needs no login.
    pub async fn open<T: DeserializeOwned>(&self, path: &str, body: &impl Serialize) -> Result<T> {
        self.send("POST", path, json(body)?, TIMEOUT, None).await
    }

    async fn signed<T: DeserializeOwned>(&self, method: &'static str, path: &str, body: Body, within: Duration, profile: Option<Proven>) -> Result<T> {
        let token = self.access(None).await?;
        let who = |token| Some(Who { token, profile: profile.as_ref() });
        let again = match &body {
            Body::None => Body::None,
            Body::Json(b) => Body::Json(b.clone()),
        };
        match self.send(method, path, body, within, who(&token)).await {
            // The server ended the token early (it was restarted with another key, say): once more with a new one.
            Err(e) if e.status() == Some(401) => {
                let token = self.access(Some(&token)).await?;
                self.send(method, path, again, within, who(&token)).await.map_err(|e| if e.status() == Some(401) { Error::SignedOut } else { e })
            }
            other => other,
        }
    }

    /// The access token, renewed when it is about to end or is the `refused` one.
    async fn access(&self, refused: Option<&str>) -> Result<String> {
        let mut session = self.0.session.lock().await;
        if let Some((token, until)) = &session.access {
            if Some(token.as_str()) != refused && Instant::now() + RENEW_BEFORE < *until {
                return Ok(token.clone());
            }
        }
        if session.refresh.is_empty() {
            return Err(Error::SignedOut);
        }
        let body = json(&serde_json::json!({ "refresh_token": session.refresh }))?;
        let new: Tokens = match self.send("POST", "/auth/refresh", body, TIMEOUT, None).await {
            Err(e) if matches!(e.status(), Some(400 | 401 | 403 | 422)) => {
                tracing::warn!("silo: the login session is over: {e}");
                (session.refresh, session.access) = (String::new(), None);
                return Err(Error::SignedOut);
            }
            other => other?,
        };
        session.access = Some((new.access_token.clone(), Instant::now() + Duration::from_secs(new.expires_in)));
        if !new.refresh_token.is_empty() {
            session.refresh = new.refresh_token;
            if session.kept.is_none_or(|at| is_over(at, KEEP_EVERY)) {
                session.kept = Some(SystemTime::now());
                self.keep(crate::driver::field::SESSION, session.refresh.clone());
            }
        }
        Ok(new.access_token)
    }

    /// How much longer the server wants to be left alone.
    fn pause(&self) -> Duration {
        let until = *self.0.quiet_until.read().unwrap_or_else(|e| e.into_inner());
        until.map_or(Duration::ZERO, |t| t.saturating_duration_since(Instant::now()))
    }

    /// One request, held back while the server asked for a pause. Reading is tried again after one it asked for just
    /// now; anything else is not, since nobody knows what became of it.
    async fn send<T: DeserializeOwned>(&self, method: &'static str, path: &str, body: Body, within: Duration, who: Option<Who<'_>>) -> Result<T> {
        let mut body = Some(body);
        for last in [false, true] {
            let pause = self.pause();
            if pause > WAIT_MOST {
                return Err(Error::busy(pause));
            }
            tokio::time::sleep(pause).await;
            match self.send_now(method, path, body.take().unwrap_or(Body::None), within, who).await {
                Err(e @ Error::Refused { wait: Some(wait), .. }) => {
                    let until = Instant::now() + wait.min(PAUSE_MOST);
                    *self.0.quiet_until.write().unwrap_or_else(|e| e.into_inner()) = Some(until);
                    if last || method != "GET" || wait > WAIT_MOST {
                        return Err(e);
                    }
                }
                other => return other,
            }
        }
        unreachable!("the last try returns")
    }

    async fn send_now<T: DeserializeOwned>(&self, method: &'static str, path: &str, body: Body, within: Duration, who: Option<Who<'_>>) -> Result<T> {
        let mut request = self.0.agent.read().unwrap_or_else(|e| e.into_inner()).request(method, &format!("{}/api/v2{path}", self.0.base)).timeout(within);
        request = request.set("Accept", "application/json").set("X-Silo-Device-Id", &self.0.device).set("X-Silo-Device-Name", DEVICE_NAME).set("X-Silo-Device-Platform", DEVICE_PLATFORM);
        request = request.set("X-Silo-Client", CLIENT).set("X-Silo-Client-Version", VERSION);
        if let Some(Who { token, profile }) = who {
            request = request.set("Authorization", &format!("Bearer {token}"));
            if let Some((profile, proof)) = profile {
                request = request.set("X-Profile-Id", profile);
                if !proof.is_empty() {
                    request = request.set("X-Profile-Token", proof);
                }
            }
        }
        let answer = tokio::task::spawn_blocking(move || exchange(request, body)).await.map_err(|e| Error::Unreachable(e.to_string()))??;
        serde_json::from_slice(&answer).map_err(|e| Error::NotSilo(e.to_string()))
    }
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().redirects(0).user_agent(USER_AGENT).build()
}

fn exchange(request: ureq::Request, body: Body) -> Result<Vec<u8>> {
    let answer = match body {
        Body::None => request.call(),
        Body::Json(b) => request.set("Content-Type", "application/json").send_bytes(&b),
    };
    match answer {
        Ok(r) if (300..400).contains(&r.status()) => {
            let to = r.header("Location").unwrap_or_default();
            Err(Error::Moved(to.split("/api/v2").next().unwrap_or(to).to_string()))
        }
        Ok(r) => {
            let mut bytes = Vec::new();
            r.into_reader().take(MAX_BODY).read_to_end(&mut bytes).map_err(|e| Error::Unreachable(e.to_string()))?;
            // An empty answer (204) reads as "nothing" for any type that has a default.
            Ok(if bytes.is_empty() { b"{}".to_vec() } else { bytes })
        }
        Err(ureq::Error::Status(status, r)) => {
            #[derive(Default, serde::Deserialize)]
            #[serde(default)]
            struct Problem {
                #[serde(rename = "type")]
                kind: String,
                detail: String,
                title: String,
            }
            let wait = r.header("Retry-After").and_then(|s| s.trim().parse().ok()).map(Duration::from_secs).filter(|_| matches!(status, 429 | 503));
            let mut bytes = Vec::new();
            let _ = r.into_reader().take(64 << 10).read_to_end(&mut bytes);
            let p: Problem = serde_json::from_slice(&bytes).unwrap_or_default();
            let detail = [p.detail, p.title].into_iter().find(|t| !t.is_empty()).unwrap_or_else(|| format!("The server answered {status}"));
            // `https://…/problems/conflict`: the last part is the one that says it.
            let kind = p.kind.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or_default().to_string();
            Err(Error::Refused { status, kind, detail, wait })
        }
        // The kind alone: the message can hold the address asked for.
        Err(ureq::Error::Transport(t)) => Err(Error::Unreachable(t.kind().to_string())),
    }
}

fn json(body: &impl Serialize) -> Result<Body> {
    serde_json::to_vec(body).map(Body::Json).map_err(|e| Error::NotSilo(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_on_the_servers_origin() {
        let api = Api::new("https://silo.example.org/media".into(), String::new(), String::new());
        assert_eq!(api.link("/images/a.webp?sig=1"), "https://silo.example.org/images/a.webp?sig=1");
        assert_eq!(api.link("https://cdn.example.org/a.webp"), "https://cdn.example.org/a.webp");
        assert_eq!(api.link(""), "");
    }
}
