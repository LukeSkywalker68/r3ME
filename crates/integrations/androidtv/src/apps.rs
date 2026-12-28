//! Android TV apps by their packages: what people call them, and the link that opens one over the Remote protocol,
//! which has no list of what is installed. The names and links are those of unfoldedcircle's integration-androidtv
//! (`src/apps.py`).

use r3cui_sdk::api::NoAnswer;

struct Known {
    package: &'static str,
    name: &'static str,
    /// Empty for one that is only named, as it is not an app anyone opens from here.
    link: &'static str,
}

const HOME: &str = "Home";
const SCREENSAVER: &str = "Screensaver";

/// The Play Store's link for an app, which opened any there was. Since an update of August 2026 it opens none; a box
/// without that still goes by it.
pub const STORE: &str = "market://launch?id=";

const fn app(package: &'static str, name: &'static str, link: &'static str) -> Known {
    Known { package, name, link }
}

const fn named(package: &'static str, name: &'static str) -> Known {
    Known { package, name, link: "" }
}

/// In the order they are offered while the box cannot be asked what it has.
const KNOWN: &[Known] = &[
    // Its links are for a title or a pairing; one that names neither only opens it.
    app("org.siloserver.silo", "Silo", "silo://home"),
    app("com.google.android.youtube.tv", "YouTube", "https://www.youtube.com"),
    app("com.netflix.ninja", "Netflix", "netflix://"),
    app("com.amazon.amazonvideo.livingroom", "Prime Video", "https://app.primevideo.com"),
    app("com.disney.disneyplus", "Disney+", "https://www.disneyplus.com"),
    app("com.apple.atve.androidtv.appletv", "Apple TV", "https://tv.apple.com"),
    app("com.wbd.stream", "HBO Max", "https://play.hbomax.com"),
    app("com.hbo.hbonow", "HBO Max", "https://play.hbomax.com"),
    app("com.plexapp.android", "Plex", "plex://"),
    app("org.jellyfin.androidtv", "Jellyfin", "market://launch?id=org.jellyfin.androidtv"),
    app("tv.emby.embyatv", "Emby", "embyatv://tv.emby.embyatv/startapp"),
    app("com.stremio.one", "Stremio", "stremio:///board"),
    // Its scheme with nothing in it that names a title only opens it. One is from its own page, the other from Google Play.
    app("com.nuvio.tv", "Nuvio", "nuvio://open"),
    app("com.nuvio.app", "Nuvio", "nuvio://open"),
    app(KODI, "Kodi", "kodi://launch"),
    app("com.spotify.tv.android", "Spotify", "spotify://"),
    app("com.valvesoftware.steamlink", "Steam Link", "steamlink://"),
    app("tv.twitch.android.app", "Twitch", "market://launch?id=tv.twitch.android.app"),
    app("tv.pluto.android", "Pluto TV", "https://pluto.tv/"),
    app("tv.arte.plus7", "ARTE", "arte://display"),
    app("de.swr.avp.ard.tv", "ARD Mediathek", "https://www.ardmediathek.de/"),
    app("com.zdf.android.mediathek", "ZDF Mediathek", "https://www.zdf.de/filme"),
    app("de.telekom.magentatv.tv", "Magenta TV", "atv://de.telekom.magentatv"),
    app("de.exaring.waipu", "Waipu TV", "waipu://tv"),
    app("com.zattoo.player", "Zattoo", "zattoo://zattoo.com"),
    app("nl.rtl.videoland.v2", "Videoland", "videoland-v2://"),
    app("com.ziggo.tv", "Ziggo GO TV", "ziggogo://"),
    app("com.canal.android.canal", "myCANAL", "market://launch?id=com.canal.android.canal"),
    app("ch.quickline.tv.uhd", "Quickline TV", "market://launch?id=ch.quickline.tv.uhd"),
    app("com.android.vending", "Google Play Store", "https://play.google.com/store/"),
    named("com.google.android.youtube.tvunplugged", "YouTube TV"),
    named("com.google.android.youtube.tvmusic", "YouTube Music"),
    named("com.google.android.tvlauncher", HOME),
    named("com.google.android.apps.tv.launcherx", HOME),
    named("com.google.android.leanbacklauncher", HOME),
    named("com.android.systemui", HOME),
    named("com.google.android.backdrop", SCREENSAVER),
    named("com.google.android.apps.tv.dreamx", SCREENSAVER),
    named("com.spocky.projengmenu", HOME),
    named("com.android.tv.settings", "Settings"),
    named("com.google.android.videos", "Google TV"),
    named("com.cbs.ca", "Paramount+"),
    named("com.cbs.ott", "Paramount+"),
    named("com.crunchyroll.crunchyroid", "Crunchyroll"),
    named("com.hulu.livingroomplus", "Hulu"),
    named("com.peacocktv.peacockandroid", "Peacock"),
    named("com.tubitv", "Tubi"),
    named("com.viki.android", "Viki"),
    named("com.soundcloud.android", "SoundCloud"),
    named("deezer.android.tv", "Deezer"),
    named("com.apple.android.music", "Apple Music"),
    named("com.aspiro.tidal", "TIDAL"),
    named("com.qobuz.music", "Qobuz"),
    named("com.amazon.mp3", "Amazon Music"),
    named("com.pandora.android", "Pandora"),
    named("tv.plex.labs.plexamp", "Plexamp"),
    named("com.discovery.dplay", "discovery+"),
    named("com.nousguide.android.rbtv", "Red Bull TV"),
    named("com.swisscom.tv2", "Swisscom blue TV"),
    named("com.talpa.kijk", "KIJK"),
    named("com.teamsmart.videomanager.tv", "SmartTube"),
    named("net.init7.tv", "TV7"),
    named("nl.uitzendinggemist", "NPO Start"),
    named("ch.srgssr.playsuisse.tv", "Play Suisse"),
    named("ch.srf.mobile.srfplayer", "Play SRF"),
    named("homedia.sky.sport", "SKY"),
    named("org.videolan.vlc", "VLC"),
    named("tv.wuaki", "Rakuten TV"),
];

/// What a box shows while nobody uses it, over the app that was in front (`is_standby_app` in the same file).
const SCREENSAVERS: &[&str] = &["com.google.android.backdrop", "com.google.android.apps.tv.dreamx"];

pub fn is_screensaver(package: &str) -> bool {
    SCREENSAVERS.contains(&package)
}

/// Those that play music: what they say of a title is its artists and its album. Beside the ones above there are their
/// editions for phones, which people put on a box as well.
const MUSIC: &[&str] = &[
    "com.spotify.tv.android",
    "com.spotify.music",
    "com.aspiro.tidal",
    "com.google.android.youtube.tvmusic",
    "com.google.android.apps.youtube.music",
    "com.apple.android.music",
    "deezer.android.tv",
    "deezer.android.app",
    "com.qobuz.music",
    "com.amazon.mp3",
    "com.soundcloud.android",
    "com.pandora.android",
    "tv.plex.labs.plexamp",
];

pub fn is_music(package: &str) -> bool {
    MUSIC.iter().any(|m| package.strip_prefix(m).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')))
}

/// The app of this package, or of one made for a certain box, whose name goes on after the usual one's: the Shield's
/// Prime Video ends in `.nvidia`.
fn known(package: &str) -> Option<&'static Known> {
    let own = |k: &&Known| package.strip_prefix(k.package).is_some_and(|rest| rest.starts_with('.'));
    KNOWN.iter().find(|k| k.package == package).or_else(|| KNOWN.iter().find(own))
}

/// Whether this is one of the apps listed here, or an edition of one that goes by its name.
pub fn is_known(package: &str) -> bool {
    known(package).is_some()
}

/// Whether both are one app: some have an edition for a certain box, or had another package before.
pub fn is_same(a: &str, b: &str) -> bool {
    a == b || known(a).zip(known(b)).is_some_and(|(a, b)| a.package == b.package || a.link == b.link && !a.link.is_empty())
}

/// An app as a person names it: the known ones by their name, any other by the last part of its package.
pub fn name(package: &str) -> String {
    if let Some(known) = known(package) {
        return known.name.to_string();
    }
    let last = package.rsplit('.').next().unwrap_or(package);
    let mut chars = last.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// The icon of an app, as Google Play shows it. One made for a certain box is not listed there, but the usual one is. It
/// waits for the net.
pub fn icon(package: &str) -> Result<Option<String>, NoAnswer> {
    let usual = known(package).map(|k| k.package).filter(|usual| *usual != package);
    icon_of(std::iter::once(package).chain(usual), lookup::google_play_icon)
}

/// The first icon there is of these. That there is none is only sure when each of them was told of.
fn icon_of<'a>(listed: impl Iterator<Item = &'a str>, look: impl Fn(&str) -> lookup::Found) -> Result<Option<String>, NoAnswer> {
    let mut none = Ok(None);
    for package in listed {
        match look(package) {
            Ok(Some(icon)) => return Ok(Some(icon)),
            Ok(None) => {}
            Err(lookup::NoAnswer) => none = Err(NoAnswer),
        }
    }
    none
}

/// Its link came with its version 22.
const KODI: &str = "org.xbmc.kodi";

/// A link that may open an app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Way {
    pub link: String,
    /// It is the app's own, and opens it wherever that is installed.
    pub is_own: bool,
}

/// The links that may open an app, to be tried in turn: its own, or else the Play Store's.
pub fn ways(package: &str) -> Vec<Way> {
    let store = || Way { link: format!("{STORE}{package}"), is_own: false };
    match known(package).map(|k| k.link).filter(|link| !link.is_empty() && !link.starts_with(STORE)) {
        Some(link) if package == KODI => vec![Way { link: link.into(), is_own: false }, store()],
        Some(link) => vec![Way { link: link.into(), is_own: true }],
        None => vec![store()],
    }
}

/// The apps offered while the box cannot be asked what it has: their packages and names.
pub fn usual() -> impl Iterator<Item = (&'static str, &'static str)> {
    KNOWN.iter().filter(|k| !k.link.is_empty()).map(|k| (k.package, k.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apps_are_named_as_people_know_them() {
        assert_eq!(name("com.netflix.ninja"), "Netflix");
        assert_eq!((name("com.google.android.tvlauncher"), name("com.google.android.apps.tv.dreamx")), ("Home".to_string(), "Screensaver".to_string()));
        assert_eq!(name("com.amazon.amazonvideo.livingroom.nvidia"), "Prime Video", "the Shield has one of its own");
        assert_eq!(name("com.google.android.youtube.tvunplugged"), "YouTube TV");
        assert_eq!(name("com.google.android.youtube.tvkids"), "Tvkids", "not YouTube itself");
        assert_eq!(name("com.example.weatherbox"), "Weatherbox");
        assert_eq!(name("plain"), "Plain");
        let prime = "com.amazon.amazonvideo.livingroom";
        assert!(is_same(prime, "com.amazon.amazonvideo.livingroom.nvidia") && is_same("com.wbd.stream", "com.hbo.hbonow") && is_same("com.example.weatherbox", "com.example.weatherbox"));
        assert!(!is_same(prime, "com.netflix.ninja") && !is_same("com.hulu.livingroomplus", "com.tubitv") && !is_same("com.example.weatherbox", "com.example.other"));
        let music = ["com.spotify.tv.android", "com.aspiro.tidal", "com.pandora.android.atv", "com.google.android.youtube.tv", "com.netflix.ninja"].map(is_music);
        assert_eq!(music, [true, true, true, false, false]);
    }

    #[test]
    fn that_an_app_has_no_icon_is_only_said_when_the_store_answered() {
        let of = |first: lookup::Found, second: lookup::Found| icon_of(["one", "two"].into_iter(), |p| if p == "one" { first.clone() } else { second.clone() });
        let (none, silent, icon) = (Ok(None), Err(lookup::NoAnswer), Ok(Some("an address".to_string())));
        assert_eq!((of(none.clone(), none.clone()), of(silent.clone(), none.clone()), of(none.clone(), silent.clone())), (Ok(None), Err(NoAnswer), Err(NoAnswer)));
        assert_eq!((of(silent, icon.clone()), of(icon.clone(), none)), (icon.clone().map_err(|_| NoAnswer), icon.map_err(|_| NoAnswer)));
    }

    #[test]
    fn every_app_has_a_link_to_open_it() {
        let ways = |package: &str| ways(package).into_iter().map(|w| (w.link, w.is_own)).collect::<Vec<_>>();
        let own = |link: &str| vec![(link.to_string(), true)];
        assert_eq!(ways("org.siloserver.silo"), own("silo://home"));
        assert_eq!(ways("com.amazon.amazonvideo.livingroom.nvidia"), own("https://app.primevideo.com"));
        assert_eq!(ways("com.example.weatherbox"), [("market://launch?id=com.example.weatherbox".to_string(), false)]);
        assert_eq!(ways("org.jellyfin.androidtv"), [("market://launch?id=org.jellyfin.androidtv".to_string(), false)], "it has none of its own");
        assert_eq!(ways(KODI), [("kodi://launch".to_string(), false), ("market://launch?id=org.xbmc.kodi".to_string(), false)], "an older one knows only the second");
        for (package, _) in usual() {
            assert!(ways(package).iter().all(|(link, _)| link.contains("://")), "{package}");
        }
        let mut packages: Vec<_> = KNOWN.iter().map(|k| k.package).collect();
        packages.sort_unstable();
        packages.dedup();
        assert_eq!(packages.len(), KNOWN.len(), "each is named once");
    }
}
