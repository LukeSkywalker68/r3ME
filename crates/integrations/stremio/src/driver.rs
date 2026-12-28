//! Stremio and Nuvio as r3cui lists them.

use crate::account::{Account, API, LINK};
use crate::addons::{manifest_url, CINEMETA};
use crate::server::Apps;
use crate::signin::SignIn;
use r3cui_sdk::api::*;
use r3cui_sdk::DriverEntry;
use shelf::driver::{Shelf, PLAY_ON_FIELD, SEEN_FIELD};
use std::sync::Arc;

pub mod field {
    /// Of the account at Stremio.
    pub const KEY: &str = "key";
    /// The addresses of more add-ons.
    pub const ADDONS: &str = "addons";
}

const PROVIDES: Provides = Provides { remote: true, ui: true, library: true, ..Provides::NOTHING };

pub static STREMIO: Spec = Spec {
    id: "stremio",
    name: "Stremio",
    trademark: Trademark::None,
    // Simple Icons (CC0); the mark is Stremio's.
    icon: "M12 0a1.2 1.2 0 0 0-.85.354L.353 11.15c-.47.47-.47 1.227 0 1.697L11.15 23.647a1.2 1.2 0 0 0 1.7 0l10.797-10.8c.47-.47.47-1.226 0-1.696L12.85.354A1.2 1.2 0 0 0 12 0zm-1.674 7.586a.2.2 0 0 1 .002 0 .2.2 0 0 1 .129.04l5.729 4.214a.2.2 0 0 1 0 .323l-5.73 4.213a.2.2 0 0 1-.317-.16v-8.43a.2.2 0 0 1 .187-.2z",
    fields: &[PLAY_ON_FIELD, SEEN_FIELD, Field { key: field::KEY, label: "Key", kind: FieldKind::Credential, required: false, default: None }],
    provides: PROVIDES,
    address: None,
    pairing: Some(Pairing::Shown),
    many: false,
    taught: None,
    apps: &["com.stremio"],
};

pub static NUVIO: Spec = Spec {
    id: "nuvio",
    name: "Nuvio",
    trademark: Trademark::None,
    // The same drawing as `marks`, after Nuvio's own.
    icon: "M7.61 1.54L20.13 8.75A3.75 3.75 0 0 1 20.14 15.24L7.62 22.50A3.75 3.75 0 0 1 1.99 19.25L1.99 4.79A3.75 3.75 0 0 1 7.61 1.54zM6.81 8.62L6.81 15.38A1.52 1.52 0 0 0 9.10 16.70L14.91 13.32A1.52 1.52 0 0 0 14.91 10.68L9.10 7.30A1.52 1.52 0 0 0 6.81 8.62zM9.99 10.08L12.26 11.43A0.66 0.66 0 0 1 12.26 12.57L9.99 13.92A0.66 0.66 0 0 1 8.99 13.36L8.99 10.64A0.66 0.66 0 0 1 9.99 10.08z",
    fields: &[PLAY_ON_FIELD, SEEN_FIELD, Field { key: field::ADDONS, label: "Add-ons", kind: FieldKind::Text, required: false, default: None }],
    provides: PROVIDES,
    address: None,
    pairing: None,
    many: false,
    taught: None,
    // From its own page, and from Google Play.
    apps: &["com.nuvio.tv", "com.nuvio.app"],
};

/// What the app lists to carry these integrations.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &STREMIO, start: |e| Arc::new(stremio(&Services::default(), e)) };
pub const NUVIO_INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &NUVIO, start: |e| Arc::new(nuvio(&Services::default(), e)) };

/// Where the services are.
#[derive(Debug, Clone)]
pub struct Services {
    pub api: String,
    pub link: String,
    /// The manifest of the catalogue both apps start with.
    pub cinemeta: String,
}

/// `R3CUI_STREMIO` and `R3CUI_CINEMETA` name stand-ins, to try the app with.
impl Default for Services {
    fn default() -> Self {
        let at = |name: &str, own: &str| std::env::var(name).unwrap_or_else(|_| own.into());
        Self { api: at("R3CUI_STREMIO", API), link: at("R3CUI_STREMIO", LINK), cinemeta: at("R3CUI_CINEMETA", CINEMETA) }
    }
}

pub fn stremio(at: &Services, setup: &DriverEntry) -> Shelf {
    let shelf = match setup.text(field::KEY) {
        // The account has its own add-ons, the usual one included.
        Some(key) => Shelf::start(Apps::new(&STREMIO, Some(Account::new(&at.api, key)), Vec::new()), setup),
        None => Shelf::idle(&STREMIO, Status::new(Health::NotPaired)),
    };
    let link = at.link.clone();
    shelf.with_pairing(move || -> PairStart {
        let link = link.clone();
        Box::pin(async move { Ok(Box::new(SignIn::start(link).await?) as Box<dyn Pairer>) })
    })
}

pub fn nuvio(at: &Services, setup: &DriverEntry) -> Shelf {
    let typed = setup.text(field::ADDONS).unwrap_or_default();
    let more = typed.split(|c: char| c.is_whitespace() || c == ',').filter(|t| !t.is_empty());
    let mut manifests: Vec<String> = Vec::new();
    for address in more {
        match manifest_url(address) {
            Some(url) => manifests.push(url),
            None => return Shelf::idle(&NUVIO, Status::with(Health::NotSetUp, "An add-on's address begins with https://")),
        }
    }
    // One's own lists first.
    manifests.push(at.cinemeta.clone());
    Shelf::start(Apps::new(&NUVIO, None, manifests), setup)
}
