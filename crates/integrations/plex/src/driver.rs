//! Plex as r3cui lists it.

use crate::api::{Api, Profile, Switched, Way, PLEX_TV};
use crate::server::Plex;
use crate::signin::SignIn;
use r3cui_sdk::api::*;
use r3cui_sdk::DriverEntry;
use shelf::driver::{Shelf, PLAY_ON_FIELD, SEEN_FIELD};
use shelf::http::uuid;
use std::sync::Arc;

pub mod field {
    pub const SERVER: &str = "server";
    /// Whose library it is, of the account's Plex Home, and the PIN they may have.
    pub const PROFILE: &str = "profile";
    pub const PIN: &str = "pin";
    /// The account's token.
    pub const TOKEN: &str = "token";
    /// This remote's id at Plex.
    pub const CLIENT: &str = "client";
    /// Where the server was last reached, its id, and the token for it.
    pub const ADDRESS: &str = "address";
    pub const MACHINE: &str = "machine";
    pub const SERVER_TOKEN: &str = "server_token";
    /// What switching to the profile gave.
    pub const PROFILE_LOGIN: &str = "profile_login";
}

const fn hidden(key: &'static str, label: &'static str) -> Field {
    Field { key, label, kind: FieldKind::Credential, required: false, default: None }
}

pub static SPEC: Spec = Spec {
    id: "plex",
    name: "Plex",
    trademark: Trademark::None,
    // The same drawing as `marks`, of Plex's chevron.
    icon: "M6.5 2h5l6 10-6 10h-5l6-10z",
    fields: &[
        Field { key: field::SERVER, label: "Server", kind: FieldKind::Target(TargetKind::Server), required: false, default: None },
        Field { key: field::PROFILE, label: "Profile", kind: FieldKind::Target(TargetKind::Profile), required: false, default: None },
        Field { key: field::PIN, label: "Profile PIN", kind: FieldKind::Secret, required: false, default: None },
        PLAY_ON_FIELD,
        VIEWER_FIELD,
        SEEN_FIELD,
        hidden(field::TOKEN, "Token"),
        hidden(field::CLIENT, "Client"),
        hidden(field::ADDRESS, "Address"),
        hidden(field::MACHINE, "Server's id"),
        hidden(field::SERVER_TOKEN, "Server's token"),
        hidden(field::PROFILE_LOGIN, "Profile's token"),
    ],
    provides: Provides { remote: true, ui: true, library: true, ..Provides::NOTHING },
    address: None,
    pairing: Some(Pairing::Shown),
    many: false,
    taught: None,
    apps: &["com.plexapp.android", "com.plexapp.plex"],
};

/// What the app lists to carry this integration.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &SPEC, start: |e| Arc::new(start(&plex_tv(), e)) };

/// `R3CUI_PLEX_TV` names a stand-in, to try the app with.
fn plex_tv() -> String {
    std::env::var("R3CUI_PLEX_TV").unwrap_or_else(|_| PLEX_TV.into())
}

pub fn start(plex_tv: &str, setup: &DriverEntry) -> Shelf {
    let text = |key| setup.text(key).unwrap_or_default();
    let shelf = match setup.text(field::TOKEN) {
        None => Shelf::idle(&SPEC, Status::new(Health::NotPaired)),
        Some(token) => {
            let chosen = setup.text(field::SERVER);
            let way = Way { address: text(field::ADDRESS), machine: text(field::MACHINE), token: text(field::SERVER_TOKEN) };
            let client = setup.text(field::CLIENT).unwrap_or_else(uuid);
            let profile = setup.text(field::PROFILE).map(|name| Profile { name, pin: setup.text(field::PIN) });
            let kept = setup.text(field::PROFILE_LOGIN).and_then(|t| Switched::read(&t));
            Shelf::start(Plex::new(Api::new(plex_tv, client, token, chosen, way, profile, kept)), setup)
        }
    };
    let plex_tv = plex_tv.to_string();
    shelf.with_pairing(move || -> PairStart {
        let plex_tv = plex_tv.clone();
        Box::pin(async move { Ok(Box::new(SignIn::start(plex_tv).await?) as Box<dyn Pairer>) })
    })
}
