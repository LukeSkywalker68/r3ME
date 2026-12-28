//! Jellyfin and Emby as r3cui lists them.

use crate::api::{Account, Api, Flavour, Login};
use crate::server::Library;
use crate::signin::SignIn;
use r3cui_sdk::api::*;
use r3cui_sdk::DriverEntry;
use shelf::driver::{Shelf, PLAY_ON_FIELD, SEEN_FIELD};
use shelf::http::{base_url, uuid};
use std::sync::Arc;

pub mod field {
    pub const SERVER: &str = "server";
    pub const USER: &str = "user";
    pub const PASSWORD: &str = "password";
    /// Whose library it is, when that is not the one who signs in.
    pub const PROFILE: &str = "profile";
    pub const TOKEN: &str = "token";
    pub const USER_ID: &str = "user_id";
    /// The account the token was made with.
    pub const ACCOUNT: &str = "account";
    /// This remote's id on the server.
    pub const DEVICE: &str = "device";
}

const fn hidden(key: &'static str, label: &'static str) -> Field {
    Field { key, label, kind: FieldKind::Credential, required: false, default: None }
}

const SERVER: Field = Field { key: field::SERVER, label: "Address", kind: FieldKind::Url, required: true, default: None };
const PASSWORD: Field = Field { key: field::PASSWORD, label: "Password", kind: FieldKind::Secret, required: false, default: None };
const PROFILE: Field = Field { key: field::PROFILE, label: "Profile", kind: FieldKind::Target(TargetKind::Profile), required: false, default: None };
const PROVIDES: Provides = Provides { remote: true, ui: true, library: true, ..Provides::NOTHING };

pub static JELLYFIN: Spec = Spec {
    id: "jellyfin",
    name: "Jellyfin",
    trademark: Trademark::None,
    // Simple Icons (CC0); the mark is the Jellyfin project's.
    icon: "M12 .002C8.826.002-1.398 18.537.16 21.666c1.56 3.129 22.14 3.094 23.682 0C25.384 18.573 15.177 0 12 0zm7.76 18.949c-1.008 2.028-14.493 2.05-15.514 0C3.224 16.9 9.92 4.755 12.003 4.755c2.081 0 8.77 12.166 7.759 14.196zM12 9.198c-1.054 0-4.446 6.15-3.93 7.189.518 1.04 7.348 1.027 7.86 0 .511-1.027-2.874-7.19-3.93-7.19z",
    fields: &[
        SERVER,
        Field { key: field::USER, label: "User name", kind: FieldKind::Text, required: false, default: None },
        PASSWORD,
        PROFILE,
        PLAY_ON_FIELD,
        VIEWER_FIELD,
        SEEN_FIELD,
        hidden(field::TOKEN, "Token"),
        hidden(field::USER_ID, "User"),
        hidden(field::ACCOUNT, "Account"),
        hidden(field::DEVICE, "Device"),
    ],
    provides: PROVIDES,
    address: Some(field::SERVER),
    pairing: Some(Pairing::Shown),
    many: false,
    taught: None,
    // Its TV app, its phone app, and Swiftfin.
    apps: &["org.jellyfin.androidtv", "org.jellyfin.mobile", "org.jellyfin.swiftfin"],
};

pub static EMBY: Spec = Spec {
    id: "emby",
    name: "Emby",
    trademark: Trademark::None,
    // Simple Icons (CC0); the mark is Emby's.
    icon: "M11.041 0c-.007 0-1.456 1.43-3.219 3.176L4.615 6.352l.512.513.512.512-2.819 2.791L0 12.961l1.83 1.848c1.006 1.016 2.438 2.46 3.182 3.209l1.351 1.359.508-.496c.28-.273.515-.498.524-.498.008 0 1.266 1.264 2.794 2.808L12.97 24l.187-.182c.23-.225 5.007-4.95 5.717-5.656l.52-.516-.502-.513c-.276-.282-.5-.52-.496-.53.003-.009 1.264-1.26 2.802-2.783 1.538-1.522 2.8-2.776 2.803-2.785.005-.012-3.617-3.684-6.107-6.193L17.65 4.6l-.505.505c-.279.278-.517.501-.53.497-.013-.005-1.27-1.267-2.793-2.805A449.655 449.655 0 0 0 11.041 0zM9.223 7.367c.091.038 7.951 4.608 7.957 4.627.003.013-1.781 1.056-3.965 2.32a999.898 999.898 0 0 1-3.996 2.307c-.019.006-.026-1.266-.026-4.629 0-3.7.007-4.634.03-4.625Z",
    fields: &[
        SERVER,
        Field { key: field::USER, label: "User name", kind: FieldKind::Text, required: true, default: None },
        PASSWORD,
        PROFILE,
        PLAY_ON_FIELD,
        VIEWER_FIELD,
        SEEN_FIELD,
        hidden(field::TOKEN, "Token"),
        hidden(field::USER_ID, "User"),
        hidden(field::ACCOUNT, "Account"),
        hidden(field::DEVICE, "Device"),
    ],
    provides: PROVIDES,
    address: Some(field::SERVER),
    pairing: None,
    many: false,
    taught: None,
    // The app for TVs, and the one for every Android device.
    apps: &["tv.emby.embyatv", "com.mb.android", "emby.media.emby-tvos"],
};

/// What the app lists to carry these integrations.
pub const INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &JELLYFIN, start: |e| Arc::new(start(Flavour::Jellyfin, e)) };
pub const EMBY_INTEGRATION: r3cui_sdk::Integration = r3cui_sdk::Integration { spec: &EMBY, start: |e| Arc::new(start(Flavour::Emby, e)) };

pub fn start(flavour: Flavour, setup: &DriverEntry) -> Shelf {
    let spec = match flavour {
        Flavour::Jellyfin => &JELLYFIN,
        Flavour::Emby => &EMBY,
    };
    let Some(base) = setup.text(field::SERVER).map(|s| base_url(&s)) else { return Shelf::idle(spec, Status::with(Health::NotSetUp, "Address missing")) };
    let text = |key| setup.text(key).unwrap_or_default();
    let account = setup.text(field::USER).map(|name| Account { name, password: text(field::PASSWORD) });
    let login = Login { token: text(field::TOKEN), user: text(field::USER_ID), account: text(field::ACCOUNT) };
    let by_code = {
        let base = base.clone();
        move || -> PairStart {
            let base = base.clone();
            Box::pin(async move { Ok(Box::new(SignIn::start(base).await?) as Box<dyn Pairer>) })
        }
    };
    let shelf = if account.is_none() && login.token.is_empty() {
        let missing = if flavour == Flavour::Emby { Status::with(Health::NotSetUp, "User name missing") } else { Status::new(Health::NotPaired) };
        Shelf::idle(spec, missing)
    } else {
        let device = setup.text(field::DEVICE).unwrap_or_else(uuid);
        Shelf::start(Library::new(spec, Api::new(flavour, base, device, account, login, setup.text(field::PROFILE))), setup)
    };
    if flavour == Flavour::Jellyfin { shelf.with_pairing(by_code) } else { shelf }
}
