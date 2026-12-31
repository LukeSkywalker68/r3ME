//! The account at plex.tv, the way to the server it names, and requests to that server. The way is kept: at home the
//! server is found again without asking plex.tv. The library may be that of another profile of the account's Plex Home,
//! which has a token of its own; what plays is told to the server's owner alone, so that is asked as the account.

use crate::driver::field;
use crate::wire::{Answer, Connection, Container, Home, HomeUser, Pictures, Resource};
use r3cui_sdk::api::Paired;
use serde::de::DeserializeOwned;
use shelf::http::{escape, with_query, Error, Http, Request, Result};
use shelf::server::alike;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant};
use tokio::sync::{watch, Mutex};
use tokio::task::JoinSet;

pub const PLEX_TV: &str = "https://plex.tv";
/// How the remote names itself on the page that approves it and in the list of devices.
const PRODUCT: &str = "r3ME";
const DEVICE_NAME: &str = "Unfolded Circle Remote";
const VERSION: &str = env!("CARGO_PKG_VERSION");
/// How long a server gets to answer at one of its addresses.
const REACH_WITHIN: Duration = Duration::from_secs(5);
/// Once it has answered at one, how long a better one still gets.
const BETTER_WITHIN: Duration = Duration::from_millis(700);
/// The way to the server is not looked for more often than this.
const LOOK_AGAIN: Duration = Duration::from_secs(20);

/// What every request says of who asks.
pub fn headers(client: &str) -> Vec<(&'static str, String)> {
    vec![
        ("X-Plex-Client-Identifier", client.to_string()),
        ("X-Plex-Product", PRODUCT.into()),
        ("X-Plex-Version", VERSION.into()),
        ("X-Plex-Platform", "Unfolded Circle".into()),
        ("X-Plex-Device", "Remote".into()),
        ("X-Plex-Device-Name", DEVICE_NAME.into()),
        ("X-Plex-Provides", "controller".into()),
    ]
}

/// The server and the way to it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Way {
    pub address: String,
    /// The server's id.
    pub machine: String,
    /// For requests to this server alone.
    pub token: String,
}

/// The owner's number on their own server.
const OWNER: i64 = 1;

/// Whose library it is to be, when the setup names somebody.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub pin: Option<String>,
}

/// A profile that was switched to: the number and the token it has on the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Switched {
    pub id: i64,
    pub token: String,
    pub name: String,
}

impl Switched {
    /// As it is kept: the name last, which may have spaces in it.
    pub fn read(text: &str) -> Option<Self> {
        let mut parts = text.splitn(3, ' ');
        Some(Self { id: parts.next()?.parse().ok()?, token: parts.next()?.into(), name: parts.next()?.into() })
    }

    fn write(&self) -> String {
        format!("{} {} {}", self.id, self.token, self.name)
    }
}

/// Whose library the requests are for.
#[derive(Debug, Clone, Default)]
enum Acting {
    /// The account's own.
    #[default]
    Own,
    As(Switched),
    /// Plex did not let the remote switch. It is not tried again by itself: wrong PINs are counted.
    Refused(String),
}

#[derive(Clone)]
pub struct Api(Arc<Inner>);

struct Inner {
    plex_tv: String,
    http: Http,
    client: String,
    account: String,
    /// The server named in the setup.
    chosen: Option<String>,
    profile: Option<Profile>,
    acting: RwLock<Acting>,
    way: RwLock<Way>,
    looked: Mutex<Option<Instant>>,
    renewed: watch::Sender<Paired>,
    commands: AtomicU64,
}

impl Api {
    /// `kept` is the profile switched to last, which holds as long as it is the one wanted.
    pub fn new(plex_tv: &str, client: String, account: String, chosen: Option<String>, way: Way, profile: Option<Profile>, kept: Option<Switched>) -> Self {
        let same = kept.filter(|k| profile.as_ref().is_some_and(|p| alike(&p.name, &k.name)));
        let acting = RwLock::new(same.map_or(Acting::Own, Acting::As));
        Self(Arc::new(Inner { plex_tv: plex_tv.into(), http: Http::default(), client, account, chosen, profile, acting, way: RwLock::new(way), looked: Mutex::default(), renewed: watch::channel(Vec::new()).0, commands: AtomicU64::new(1) }))
    }

    pub fn way(&self) -> Way {
        self.0.way.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn acting(&self) -> Acting {
        self.0.acting.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    fn act(&self, acting: Acting) {
        *self.0.acting.write().unwrap_or_else(|e| e.into_inner()) = acting;
    }

    /// The token for the library.
    fn token(&self) -> String {
        match self.acting() {
            Acting::As(profile) => profile.token,
            _ => self.way().token,
        }
    }

    /// Whether it is the one whose library this is, by the number they have on the server.
    pub fn is_me(&self, id: i64) -> bool {
        id == if let Acting::As(profile) = self.acting() { profile.id } else { OWNER }
    }

    /// Hands out what is to be kept.
    fn keep(&self) {
        let way = self.way();
        let mut all = vec![(field::ADDRESS, way.address), (field::MACHINE, way.machine), (field::SERVER_TOKEN, way.token)];
        if let Acting::As(profile) = self.acting() {
            all.push((field::PROFILE_LOGIN, profile.write()));
        }
        self.0.renewed.send_replace(all);
    }

    pub fn renewed(&self) -> watch::Receiver<Paired> {
        self.0.renewed.subscribe()
    }

    /// The remote was asleep.
    pub fn woke(&self) {
        self.0.http.reconnect();
    }

    fn signed(&self, request: Request, token: &str) -> Request {
        request.headers(headers(&self.0.client)).header("X-Plex-Token", token)
    }

    /// The account's servers, its own first and those that are there before others.
    pub async fn servers(&self) -> Result<Vec<Resource>> {
        self.servers_of(&self.0.account).await
    }

    async fn servers_of(&self, token: &str) -> Result<Vec<Resource>> {
        let url = format!("{}/api/v2/resources", self.0.plex_tv);
        let all: Vec<Resource> = self.0.http.json(self.signed(Request::get(url).query(&[("includeHttps", "1"), ("includeRelay", "1")]), token)).await?;
        let mut servers: Vec<Resource> = all.into_iter().filter(|r| r.provides.split(',').any(|p| p == "server")).collect();
        servers.sort_by_key(|s| (!s.owned, !s.presence));
        Ok(servers)
    }

    /// The profiles of the account's Plex Home, its own first. None for an account that is in no Home.
    pub async fn profiles(&self) -> Result<Vec<HomeUser>> {
        let ask = |path: &str| self.signed(Request::get(format!("{}/api/v2/{path}", self.0.plex_tv)), &self.0.account);
        let (home, me) = tokio::join!(self.0.http.json::<Home>(ask("home/users")), self.0.http.json::<HomeUser>(ask("user")));
        let mut users = match home {
            Ok(home) => home.users,
            Err(Error::Refused { status: 400 | 403 | 404, .. }) => Vec::new(),
            Err(e) => return Err(e),
        };
        users.retain(|u| !u.uuid.is_empty() && !u.name().is_empty());
        let own = me?.uuid;
        users.iter_mut().for_each(|u| u.own = u.uuid == own);
        users.sort_by_key(|u| (!u.own, u.name().to_lowercase()));
        Ok(users)
    }

    /// Becomes the profile the setup names, for the library.
    async fn switch(&self) -> Result<()> {
        let Some(wanted) = &self.0.profile else { return Ok(()) };
        if let Acting::Refused(why) = self.acting() {
            return Err(Error::Missing(why));
        }
        let users = self.profiles().await?;
        let refused = |why: String| {
            self.act(Acting::Refused(why.clone()));
            Err(Error::Missing(why))
        };
        let Some(user) = users.iter().find(|u| alike(u.name(), &wanted.name)) else { return refused(format!("There is no profile {} in this Plex Home", wanted.name)) };
        if user.own {
            self.act(Acting::Own);
            return Ok(());
        }
        let pin = wanted.pin.as_deref().unwrap_or_default();
        if user.protected && pin.is_empty() {
            return refused("Profile PIN missing".into());
        }
        let mut request = Request::post(format!("{}/api/v2/home/users/{}/switch", self.0.plex_tv, escape(&user.uuid)));
        if user.protected {
            request = request.query(&[("pin", pin)]);
        }
        let token = match self.0.http.json::<HomeUser>(self.signed(request, &self.0.account)).await {
            Ok(HomeUser { auth_token: Some(token), .. }) if !token.is_empty() => token,
            Ok(_) => return Err(Error::Strange("no token for the profile".into())),
            Err(Error::SignedOut | Error::Refused { status: 403 | 422, .. }) => return refused(if user.protected { "Wrong profile PIN".into() } else { format!("Plex does not let the remote use {}", wanted.name) }),
            Err(e) => return Err(e),
        };
        let machine = self.way().machine;
        let server = self.servers_of(&token).await?.into_iter().find(|s| s.client_identifier == machine);
        let Some(token) = server.and_then(|s| s.access_token) else { return refused(format!("{} may not use this server", wanted.name)) };
        tracing::info!("plex: the library is another profile's");
        self.act(Acting::As(Switched { id: user.id, token, name: wanted.name.clone() }));
        self.keep();
        Ok(())
    }

    /// Makes sure that the server is reached: by the way kept, or by another one plex.tv knows.
    pub async fn sign_on(&self) -> Result<()> {
        let way = self.way();
        if !way.address.is_empty() && self.identity(&way.address, REACH_WITHIN).await.is_ok_and(|machine| machine == way.machine) {
            // It is there; whether it still takes the token shows with the first request.
            match self.ask("/library/sections", &[], &way.token).await {
                Err(Error::SignedOut) => {}
                Err(e) => return Err(e),
                // A profile switched to before may still hold as well.
                Ok(_) => match self.acting() {
                    Acting::As(profile) if self.ask("/library/sections", &[], &profile.token).await.is_ok() => return Ok(()),
                    _ => return self.switch().await,
                },
            }
        }
        self.look_for_it().await?;
        self.switch().await
    }

    async fn look_for_it(&self) -> Result<()> {
        *self.0.looked.lock().await = Some(Instant::now());
        let servers = self.servers().await?;
        let server = match &self.0.chosen {
            Some(name) => servers.into_iter().find(|s| s.name.trim().eq_ignore_ascii_case(name.trim())).ok_or_else(|| Error::Missing("The chosen server is not on this Plex account".into()))?,
            None => servers.into_iter().next().ok_or_else(|| Error::Missing("There is no server on this Plex account".into()))?,
        };
        let address = self.reach(&server).await.ok_or_else(|| Error::Unreachable(format!("{} at none of its {} addresses", server.name, server.connections.len())))?;
        let way = Way { address, machine: server.client_identifier, token: server.access_token.unwrap_or_else(|| self.0.account.clone()) };
        tracing::info!("plex: the server is reached at {}", way.address);
        if way != self.way() {
            *self.0.way.write().unwrap_or_else(|e| e.into_inner()) = way;
            self.keep();
        }
        Ok(())
    }

    async fn identity(&self, address: &str, within: Duration) -> Result<String> {
        let answer: Answer = self.0.http.json(Request::get(format!("{address}/identity")).within(within)).await?;
        Ok(answer.container.machine_identifier)
    }

    /// The best of a server's addresses that it answers at.
    async fn reach(&self, server: &Resource) -> Option<String> {
        let mut tried = JoinSet::new();
        for (rank, address) in addresses(server) {
            let (this, machine) = (self.clone(), server.client_identifier.clone());
            tried.spawn(async move { (rank, this.identity(&address, REACH_WITHIN).await.is_ok_and(|m| m == machine).then_some(address)) });
        }
        let (mut best, mut until): (Option<(usize, String)>, _) = (None, Instant::now() + 2 * REACH_WITHIN);
        while let Ok(Some(Ok((rank, address)))) = tokio::time::timeout_at(until.into(), tried.join_next()).await {
            let Some(address) = address else { continue };
            if best.as_ref().is_none_or(|(b, _)| rank < *b) {
                best = Some((rank, address));
            }
            if rank == 0 {
                break;
            }
            until = until.min(Instant::now() + BETTER_WITHIN);
        }
        best.map(|(_, address)| address)
    }

    async fn ask(&self, path: &str, query: &[(&str, &str)], token: &str) -> Result<Container> {
        let request = self.signed(Request::get(format!("{}{path}", self.way().address)).query(query), token);
        Ok(self.0.http.json::<Answer>(request).await?.container)
    }

    /// Something of the library, as the profile it is for.
    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Container> {
        self.again(path, query, Self::token).await
    }

    /// Something that only the server's owner is told, whoever the library is for.
    pub async fn get_as_owner(&self, path: &str) -> Result<Container> {
        self.again(path, &[], |this| this.way().token).await
    }

    async fn again(&self, path: &str, query: &[(&str, &str)], token: impl Fn(&Self) -> String) -> Result<Container> {
        match self.ask(path, query, &token(self)).await {
            // The server has moved, or the remote has: from home to elsewhere, say. Or it has taken back its token.
            Err(e @ (Error::Unreachable(_) | Error::SignedOut)) => {
                let recently = self.0.looked.lock().await.is_some_and(|t| t.elapsed() < LOOK_AGAIN);
                if recently || self.look_for_it().await.is_err() || self.switch().await.is_err() {
                    return Err(e);
                }
                self.ask(path, query, &token(self)).await
            }
            other => other,
        }
    }

    pub async fn post<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        self.0.http.json(self.signed(Request::post(format!("{}{path}", self.way().address)).query(query), &self.token())).await
    }

    /// Tells a player something, by way of the server, which has found it on its network.
    pub async fn tell(&self, player: &str, command: &str, query: &[(&str, &str)]) -> Result<()> {
        let way = self.way();
        let number = self.0.commands.fetch_add(1, Ordering::Relaxed).to_string();
        let request = Request::get(format!("{}/player/playback/{command}", way.address)).query(query).query(&[("commandID", &number)]);
        self.0.http.done(self.signed(request, &way.token).header("X-Plex-Target-Client-Identifier", player)).await
    }
}

impl Pictures for Api {
    /// Pictures are fetched by their address alone, so that carries the token; logs leave it out.
    fn picture(&self, path: &str, width: u32, height: u32) -> String {
        if path.is_empty() {
            return String::new();
        }
        let way = self.way();
        with_query(&format!("{}/photo/:/transcode", way.address), &[("width", &width.to_string()), ("height", &height.to_string()), ("minSize", "1"), ("upscale", "1"), ("url", path), ("X-Plex-Token", &self.token())])
    }
}

/// Where a server may be reached, the best first: at home, from outside, and by way of Plex.
fn addresses(server: &Resource) -> Vec<(usize, String)> {
    let of = |rank: usize, c: &Connection| {
        // The name Plex makes for an address at home is one some routers refuse to look up.
        let plain = (rank == 0 && !server.https_required && !c.address.is_empty()).then(|| (1, format!("http://{}:{}", if c.address.contains(':') { format!("[{}]", c.address) } else { c.address.clone() }, c.port)));
        [Some((rank, c.uri.trim_end_matches('/').to_string())), plain]
    };
    let rank = |c: &Connection| if c.relay { 3 } else if c.local { 0 } else { 2 };
    let mut all: Vec<(usize, String)> = server.connections.iter().flat_map(|c| of(rank(c), c)).flatten().filter(|(_, a)| !a.is_empty()).collect();
    all.sort();
    all.dedup();
    all
}

/// The link the Plex app takes for a title: on Android TV it plays it from this second on.
pub fn link(way: &Way, title: &str, from: f64, is_apple: bool) -> String {
    let key = format!("/library/metadata/{}", escape(title));
    if is_apple {
        return with_query("plex://play/", &[("metadataKey", &key), ("server", &way.machine)]);
    }
    format!("plex://server://{}/com.plexapp.plugins.library{key}?viewOffset={}&autoPlay=1", way.machine, (from * 1000.0) as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_at_home_is_tried_there_first_and_by_plexs_own_servers_last() {
        let c = |uri: &str, address: &str, local, relay| Connection { uri: uri.into(), address: address.into(), port: 32400, local, relay };
        let server = |https_required| Resource { https_required, connections: vec![c("https://relay", "1.2.3.4", false, true), c("https://out", "5.6.7.8", false, false), c("https://192-168-1-9.x.plex.direct:32400", "192.168.1.9", true, false)], ..Default::default() };
        let all = |https| addresses(&server(https)).into_iter().map(|(_, a)| a).collect::<Vec<_>>();
        assert_eq!(all(false), ["https://192-168-1-9.x.plex.direct:32400", "http://192.168.1.9:32400", "https://out", "https://relay"]);
        assert_eq!(all(true).len(), 3, "a server that wants https is not asked without");
    }

    #[test]
    fn a_link_names_the_server_the_title_and_where_it_was_left() {
        let way = Way { machine: "abc".into(), ..Default::default() };
        assert_eq!(link(&way, "123", 61.5, false), "plex://server://abc/com.plexapp.plugins.library/library/metadata/123?viewOffset=61500&autoPlay=1");
        assert_eq!(link(&way, "123", 0.0, true), "plex://play/?metadataKey=%2Flibrary%2Fmetadata%2F123&server=abc");
    }
}
