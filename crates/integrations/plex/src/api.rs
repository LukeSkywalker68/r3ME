//! The account at plex.tv, the way to the server it names, and requests to that server. The way is kept: at home the
//! server is found again without asking plex.tv.

use crate::driver::field;
use crate::wire::{Answer, Connection, Container, Pictures, Resource};
use r3cui_sdk::api::Paired;
use serde::de::DeserializeOwned;
use shelf::http::{escape, with_query, Error, Http, Request, Result};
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

#[derive(Clone)]
pub struct Api(Arc<Inner>);

struct Inner {
    plex_tv: String,
    http: Http,
    client: String,
    account: String,
    /// The server named in the setup.
    chosen: Option<String>,
    way: RwLock<Way>,
    looked: Mutex<Option<Instant>>,
    renewed: watch::Sender<Paired>,
    commands: AtomicU64,
}

impl Api {
    pub fn new(plex_tv: &str, client: String, account: String, chosen: Option<String>, way: Way) -> Self {
        Self(Arc::new(Inner { plex_tv: plex_tv.into(), http: Http::default(), client, account, chosen, way: RwLock::new(way), looked: Mutex::default(), renewed: watch::channel(Vec::new()).0, commands: AtomicU64::new(1) }))
    }

    pub fn way(&self) -> Way {
        self.0.way.read().unwrap_or_else(|e| e.into_inner()).clone()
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
        let url = format!("{}/api/v2/resources", self.0.plex_tv);
        let all: Vec<Resource> = self.0.http.json(self.signed(Request::get(url).query(&[("includeHttps", "1"), ("includeRelay", "1")]), &self.0.account)).await?;
        let mut servers: Vec<Resource> = all.into_iter().filter(|r| r.provides.split(',').any(|p| p == "server")).collect();
        servers.sort_by_key(|s| (!s.owned, !s.presence));
        Ok(servers)
    }

    /// Makes sure that the server is reached: by the way kept, or by another one plex.tv knows.
    pub async fn sign_on(&self) -> Result<()> {
        let way = self.way();
        if !way.address.is_empty() && self.identity(&way.address, REACH_WITHIN).await.is_ok_and(|machine| machine == way.machine) {
            // It is there; whether it still takes the token shows with the first request.
            match self.ask("/library/sections", &[], &way).await {
                Err(Error::SignedOut) => {}
                other => return other.map(drop),
            }
        }
        self.look_for_it().await
    }

    async fn look_for_it(&self) -> Result<()> {
        *self.0.looked.lock().await = Some(Instant::now());
        let servers = self.servers().await?;
        let server = match &self.0.chosen {
            Some(name) => servers.into_iter().find(|s| s.name.trim().eq_ignore_ascii_case(name.trim())).ok_or_else(|| Error::Missing(format!("{name} is not on this Plex account")))?,
            None => servers.into_iter().next().ok_or_else(|| Error::Missing("There is no server on this Plex account".into()))?,
        };
        let address = self.reach(&server).await.ok_or_else(|| Error::Unreachable(format!("{} at none of its {} addresses", server.name, server.connections.len())))?;
        let way = Way { address, machine: server.client_identifier, token: server.access_token.unwrap_or_else(|| self.0.account.clone()) };
        tracing::info!("plex: {} is reached at {}", server.name, way.address);
        if way != self.way() {
            self.0.renewed.send_replace(vec![(field::ADDRESS, way.address.clone()), (field::MACHINE, way.machine.clone()), (field::SERVER_TOKEN, way.token.clone())]);
            *self.0.way.write().unwrap_or_else(|e| e.into_inner()) = way;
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

    async fn ask(&self, path: &str, query: &[(&str, &str)], way: &Way) -> Result<Container> {
        let request = self.signed(Request::get(format!("{}{path}", way.address)).query(query), &way.token);
        Ok(self.0.http.json::<Answer>(request).await?.container)
    }

    pub async fn get(&self, path: &str, query: &[(&str, &str)]) -> Result<Container> {
        let way = self.way();
        match self.ask(path, query, &way).await {
            // The server has moved, or the remote has: from home to elsewhere, say. Or it has taken back its token.
            Err(e @ (Error::Unreachable(_) | Error::SignedOut)) => {
                let recently = self.0.looked.lock().await.is_some_and(|t| t.elapsed() < LOOK_AGAIN);
                if recently || self.look_for_it().await.is_err() {
                    return Err(e);
                }
                self.ask(path, query, &self.way()).await
            }
            other => other,
        }
    }

    pub async fn post<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        let way = self.way();
        self.0.http.json(self.signed(Request::post(format!("{}{path}", way.address)).query(query), &way.token)).await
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
        with_query(&format!("{}/photo/:/transcode", way.address), &[("width", &width.to_string()), ("height", &height.to_string()), ("minSize", "1"), ("upscale", "1"), ("url", path), ("X-Plex-Token", &way.token)])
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
