//! A Stremio account: its library and its add-ons. The remote signs in with a code and has a key from then on.

use crate::addons::Addon;
use crate::wire::{LibraryItem, Manifest};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{json, Value};
use shelf::http::{Error, Http, Request, Result};

pub const API: &str = "https://api.strem.io";
pub const LINK: &str = "https://link.stremio.com";
/// The account's service says so for a key it does not know, or not any more.
const NO_SESSION: i64 = 1;

/// Every answer is one of these two.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
pub(crate) enum Answer<T> {
    Failed { error: Failure },
    Is { result: T },
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct Failure {
    pub(crate) code: i64,
    pub(crate) message: String,
}

#[derive(Debug, Clone)]
pub struct Account {
    api: String,
    key: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct Collection {
    addons: Vec<Entry>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Entry {
    transport_url: String,
    manifest: Value,
}

impl Account {
    pub fn new(api: &str, key: String) -> Self {
        Self { api: api.into(), key }
    }

    async fn ask<T: DeserializeOwned>(&self, http: &Http, what: &str, mut body: Value) -> Result<T> {
        body["authKey"] = json!(self.key);
        match http.json::<Answer<T>>(Request::post(format!("{}/api/{what}", self.api)).json(&body)).await? {
            Answer::Is { result } => Ok(result),
            Answer::Failed { error } if error.code == NO_SESSION => Err(Error::SignedOut),
            Answer::Failed { error } => Err(Error::Refused { status: 200, said: error.message }),
        }
    }

    /// The add-ons, in the user's order.
    pub async fn addons(&self, http: &Http) -> Result<Vec<Addon>> {
        let all: Collection = self.ask(http, "addonCollectionGet", json!({ "type": "AddonCollectionGet", "update": true })).await?;
        let read = |e: Entry| Some(Addon::new(&e.transport_url, serde_json::from_value::<Manifest>(e.manifest).ok()?));
        Ok(all.addons.into_iter().filter_map(read).filter(|a| a.base.starts_with("http")).collect())
    }

    /// The whole library, what was only watched included.
    pub async fn library(&self, http: &Http) -> Result<Vec<LibraryItem>> {
        let all: Vec<Value> = self.ask(http, "datastoreGet", json!({ "collection": "libraryItem", "ids": [], "all": true })).await?;
        let mut items: Vec<LibraryItem> = all.into_iter().filter_map(|v| serde_json::from_value(v).ok()).collect();
        // What was watched last goes first, as in the apps.
        items.sort_by(|a, b| (&b.state.last_watched, &b.changed).cmp(&(&a.state.last_watched, &a.changed)));
        Ok(items)
    }
}
