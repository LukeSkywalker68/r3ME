//! Requests to one server, as the user who signed in here. Signing in gives a token that lasts until it is taken back
//! on the server. With a user name and a password in the setup, a new one is asked for by itself; by a code it was
//! approved with (`signin`), the user signs in again. An administrator may have the library of any other user.

use crate::driver::field;
use crate::wire::{SignedIn, User};
use r3cui_sdk::api::Paired;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use shelf::http::{Error, Http, Request, Result};
use shelf::server::alike;
use std::sync::{Arc, RwLock};
use tokio::sync::watch;

const CLIENT: &str = "r3ME";
/// How the remote names itself in the server's list of devices.
const DEVICE_NAME: &str = "Unfolded Circle Remote";
const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Which of the two servers it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavour {
    Jellyfin,
    Emby,
}

/// A user name and password from the setup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub password: String,
}

/// What signing in gave.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Login {
    pub token: String,
    /// The user's id.
    pub user: String,
    /// The name of the account it was made with; empty for one approved by a code.
    pub account: String,
}

#[derive(Clone)]
pub struct Api(Arc<Inner>);

struct Inner {
    flavour: Flavour,
    base: String,
    http: Http,
    /// This remote, to the server.
    device: String,
    account: Option<Account>,
    /// Whose library it is to be, by name; `None` for the one who signed in.
    profile: Option<String>,
    login: RwLock<Login>,
    /// Who signed in, once the server has said it, and whose library it is.
    me: RwLock<User>,
    whose: RwLock<User>,
    renewed: watch::Sender<Paired>,
}

fn read<T: Clone>(of: &RwLock<T>) -> T {
    of.read().unwrap_or_else(|e| e.into_inner()).clone()
}

fn write<T>(of: &RwLock<T>, to: T) {
    *of.write().unwrap_or_else(|e| e.into_inner()) = to;
}

impl Api {
    pub fn new(flavour: Flavour, base: String, device: String, account: Option<Account>, login: Login, profile: Option<String>) -> Self {
        Self(Arc::new(Inner { flavour, base, http: Http::default(), device, account, profile, login: RwLock::new(login), me: RwLock::default(), whose: RwLock::default(), renewed: watch::channel(Vec::new()).0 }))
    }

    pub fn flavour(&self) -> Flavour {
        self.0.flavour
    }

    pub fn base(&self) -> &str {
        &self.0.base
    }

    pub fn device(&self) -> &str {
        &self.0.device
    }

    pub fn renewed(&self) -> watch::Receiver<Paired> {
        self.0.renewed.subscribe()
    }

    /// The remote was asleep.
    pub fn woke(&self) {
        self.0.http.reconnect();
    }

    fn login(&self) -> Login {
        read(&self.0.login)
    }

    /// Whose library and history it is, by id.
    pub fn user(&self) -> String {
        Some(read(&self.0.whose).id).filter(|id| !id.is_empty()).unwrap_or_else(|| self.login().user)
    }

    /// The users there are for this login to choose from, by name, whose library it is first. Only an administrator is
    /// let into another's.
    pub async fn users(&self) -> Vec<String> {
        let (me, whose) = (read(&self.0.me), read(&self.0.whose));
        let others = if me.policy.is_administrator { self.all().await.map_err(|e| tracing::warn!("users: {e}")).unwrap_or_default() } else { Vec::new() };
        let mut names: Vec<String> = others.into_iter().map(|u| u.name).chain([me.name]).filter(|n| !n.is_empty()).collect();
        names.sort_by_key(|n| (*n != whose.name, n.to_lowercase()));
        names.dedup();
        names
    }

    async fn all(&self) -> Result<Vec<User>> {
        Ok(self.get::<Vec<User>>("/Users", &[]).await?.into_iter().filter(|u| !u.policy.is_disabled).collect())
    }

    /// Finds the user whose library it is to be.
    async fn choose(&self, me: User) -> Result<()> {
        write(&self.0.me, me.clone());
        let whose = match self.0.profile.as_deref().filter(|name| !alike(name, &me.name)) {
            None => me,
            Some(name) if !me.policy.is_administrator => return Err(Error::Missing(format!("Only an administrator can use the profile {name}"))),
            Some(name) => self.all().await?.into_iter().find(|u| alike(&u.name, name)).ok_or_else(|| Error::Missing(format!("There is no user {name}")))?,
        };
        write(&self.0.whose, whose);
        Ok(())
    }

    /// What every request says of who asks, as both servers want it.
    fn headers(&self, token: &str) -> Vec<(&'static str, String)> {
        let who = format!("Client=\"{CLIENT}\", Device=\"{DEVICE_NAME}\", DeviceId=\"{}\", Version=\"{VERSION}\"", self.0.device);
        match self.0.flavour {
            Flavour::Jellyfin if token.is_empty() => vec![("Authorization", format!("MediaBrowser {who}"))],
            Flavour::Jellyfin => vec![("Authorization", format!("MediaBrowser {who}, Token=\"{token}\""))],
            Flavour::Emby => {
                let mut all = vec![("X-Emby-Authorization", format!("Emby {who}"))];
                all.extend((!token.is_empty()).then(|| ("X-Emby-Token", token.to_string())));
                all
            }
        }
    }

    fn request(&self, method: &'static str, path: &str, query: &[(&str, &str)], token: &str) -> Request {
        let request = Request::new(method, format!("{}{path}", self.0.base)).headers(self.headers(token));
        if self.0.flavour == Flavour::Jellyfin {
            return request.query(query);
        }
        // Emby's own names begin with a capital.
        let names: Vec<String> = query.iter().map(|(k, _)| k[..1].to_ascii_uppercase() + &k[1..]).collect();
        request.query(&names.iter().zip(query).map(|(name, (_, value))| (name.as_str(), *value)).collect::<Vec<_>>())
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str, query: &[(&str, &str)]) -> Result<T> {
        self.0.http.json(self.request("GET", path, query, &self.login().token)).await
    }

    /// For something the server is told to do.
    pub async fn post(&self, path: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<()> {
        let request = self.request("POST", path, query, &self.login().token);
        self.0.http.done(if let Some(body) = body { request.json(&body) } else { request }).await
    }

    /// A request that needs no login.
    pub async fn open<T: DeserializeOwned>(&self, method: &'static str, path: &str, query: &[(&str, &str)], body: Option<Value>) -> Result<T> {
        let request = self.request(method, path, query, "");
        self.0.http.json(if let Some(body) = body { request.json(&body) } else { request }).await
    }

    /// Makes sure that the login holds, or signs in with the account of the setup.
    pub async fn sign_on(&self) -> Result<()> {
        let login = self.login();
        let mine = self.0.account.as_ref().is_none_or(|a| a.name == login.account);
        if !login.token.is_empty() && mine {
            // Emby has no address for whoever asks.
            let me = match self.0.flavour {
                Flavour::Jellyfin => "/Users/Me".to_string(),
                Flavour::Emby => format!("/Users/{}", login.user),
            };
            match self.get::<User>(&me, &[]).await {
                Err(Error::SignedOut) if self.0.account.is_some() => {}
                Err(e) => return Err(e),
                Ok(me) => return self.choose(me).await,
            }
        }
        let account = self.0.account.clone().ok_or(Error::SignedOut)?;
        let body = json!({ "Username": account.name, "Pw": account.password });
        let signed = self.open::<SignedIn>("POST", "/Users/AuthenticateByName", &[], Some(body)).await.map_err(|e| match e {
            Error::SignedOut => Error::Missing("Wrong user name or password".into()),
            // A blocked account, or one that may not sign in from outside.
            Error::Refused { status: 403, .. } => Error::Missing("This user may not sign in here".into()),
            e => e,
        })?;
        let me = signed.user.clone();
        self.take(signed, account.name)?;
        self.choose(me).await
    }

    /// Takes up a login the server has given, and hands it out for the setup to keep.
    pub fn take(&self, signed: SignedIn, account: String) -> Result<()> {
        if signed.access_token.is_empty() || signed.user.id.is_empty() {
            return Err(Error::Strange("no token".into()));
        }
        let login = Login { token: signed.access_token, user: signed.user.id, account };
        self.0.renewed.send_replace(kept(&login, &self.0.device));
        write(&self.0.login, login);
        Ok(())
    }
}

/// A login as the setup keeps it.
pub fn kept(login: &Login, device: &str) -> Paired {
    vec![(field::TOKEN, login.token.clone()), (field::USER_ID, login.user.clone()), (field::ACCOUNT, login.account.clone()), (field::DEVICE, device.to_string())]
}
