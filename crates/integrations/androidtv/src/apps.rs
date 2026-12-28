//! Android TV apps by their packages: what people call them, and the link that opens one over the Remote protocol,
//! which has no list of what is installed. The names and links are those of unfoldedcircle's integration-androidtv
//! (`src/apps.py`).

use crate::names::NAMES;
use lookup::Listing;
use r3cui_sdk::api::NoAnswer;
use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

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

/// The same by the name of an app, which is all that a Cast receiver tells.
pub fn is_music_by_name(app: &str) -> bool {
    MUSIC.iter().filter_map(|package| known(package)).any(|k| k.name.eq_ignore_ascii_case(app))
}

pub fn is_music(package: &str) -> bool {
    MUSIC.iter().any(|m| package.strip_prefix(m).is_some_and(|rest| rest.is_empty() || rest.starts_with('.')))
}

/// The app of this package, or of one made for a certain box, whose name goes on after the usual one's: the Shield's
/// Prime Video ends in `.nvidia`.
fn known(package: &str) -> Option<&'static Known> {
    let own = |k: &&Known| package.strip_prefix(k.package).is_some_and(|rest| rest.starts_with('.'));
    KNOWN.iter().find(|k| k.package == package).or_else(|| KNOWN.iter().find(own))
}

/// The name of an app that is only named here.
fn listed_name(package: &str) -> Option<&'static str> {
    NAMES.binary_search_by_key(&package, |(of, _)| of).ok().map(|at| NAMES[at].1)
}

/// Whether this is one of the apps listed here, or an edition of one that goes by its name.
pub fn is_known(package: &str) -> bool {
    known(package).is_some() || listed_name(package).is_some()
}

/// Whether the app `front` may be the one `wanted`, by a package that is not known here. It is not known itself, or goes by
/// the same name, as the edition for another make of TV does; or it opens the same links, as those in YouTube's place do.
pub fn may_be(front: &str, wanted: &str) -> bool {
    let (front_is, wanted_is) = (name(front), name(wanted));
    !is_known(front) || front_is == wanted_is || wanted_is == "YouTube" && front_is.starts_with("SmartTube")
}

/// Whether both are one app: some have an edition for a certain box, or had another package before.
pub fn is_same(a: &str, b: &str) -> bool {
    a == b || known(a).zip(known(b)).is_some_and(|(a, b)| a.package == b.package || a.link == b.link && !a.link.is_empty())
}

/// Who said what an app is called.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum By {
    Store,
    /// It stands under the app's icon there.
    Box,
}

/// What an app is called that is not listed here, as it was told.
#[derive(Default)]
struct Told {
    by_store: Option<String>,
    by_box: Option<String>,
}

impl Told {
    /// A box's word goes before a store's.
    fn name(&self) -> Option<&str> {
        self.by_box.as_deref().or(self.by_store.as_deref())
    }
}

/// By their packages: they are the same on every box.
static TOLD: Mutex<BTreeMap<String, Told>> = Mutex::new(BTreeMap::new());

fn told() -> MutexGuard<'static, BTreeMap<String, Told>> {
    TOLD.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Whether the screen has all letters of a name: its font has the Latin, the Greek and the Cyrillic ones.
fn can_be_shown(name: &str) -> bool {
    name.chars().all(|c| matches!(c, '\u{20}'..='\u{24F}' | '\u{370}'..='\u{52F}' | '\u{1E00}'..='\u{1EFF}' | '\u{2010}'..='\u{2026}'))
}

/// Whether a name a box tells was left there by the app's makers and stands nowhere on the TV: "Films-DEV", or the one that
/// every new app begins with.
fn is_left_over(name: &str) -> bool {
    let name = name.to_lowercase();
    ["app", "app_name", "app name", "application", "my application"].contains(&name.as_str())
        || name.split(|c: char| !c.is_alphanumeric()).any(|word| ["dev", "debug", "staging", "qa"].contains(&word))
}

/// Keeps what an app is called. Whether it goes by another name from here on.
pub fn learn(package: &str, by: By, name: &str) -> bool {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 40 || !can_be_shown(name) || is_known(package) || by == By::Box && is_left_over(name) {
        return false;
    }
    let mut told = told();
    let of = told.entry(package.to_string()).or_default();
    let before = of.name().map(str::to_string);
    match by {
        By::Store => of.by_store = Some(name.to_string()),
        By::Box => of.by_box = Some(name.to_string()),
    }
    of.name() != before.as_deref()
}

/// Whether an app only went by this name while no more was known of it: a guess, or what its store says.
pub fn was_only(package: &str, called: &str) -> bool {
    called == guess(package) || told().get(package).is_some_and(|t| t.by_store.as_deref() == Some(called))
}

/// What an app is called that has long been `called` this, if that is something else now. The name was never more than what
/// was known then, so it goes for what is listed here or a box tells. While there is no more to be known, it is what the app
/// is called everywhere, unless it was a guess: its store is only asked once.
pub fn since_called(package: &str, called: &str) -> Option<String> {
    let is_guess = called == guess(package);
    let by_store_only = told().get(package).is_none_or(|t| t.by_box.is_none()) && !is_known(package);
    if by_store_only && !is_guess {
        if sure_name(package).is_none() {
            learn(package, By::Store, called);
        }
        return None;
    }
    sure_name(package).filter(|name| name != called)
}

/// What an app is called, if that is known.
pub fn sure_name(package: &str) -> Option<String> {
    let here = known(package).map(|k| k.name).or_else(|| listed_name(package));
    here.map(str::to_string).or_else(|| told().get(package).and_then(Told::name).map(str::to_string))
}

/// What an app might be called, by the last part of its package.
pub fn guess(package: &str) -> String {
    let last = package.rsplit('.').next().unwrap_or(package);
    let mut chars = last.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// An app as a person names it, as far as that is known.
pub fn name(package: &str) -> String {
    sure_name(package).unwrap_or_else(|| guess(package))
}

/// The name in a store's title, which its maker often goes on from: "NBA: Live Games & Scores".
fn in_title(title: &str) -> &str {
    let ends = [": ", " - ", " \u{2013} ", " \u{2014} ", " | ", " (", " for Android"].iter().filter_map(|mark| title.find(mark)).filter(|at| *at > 0).min();
    title[..ends.unwrap_or(title.len())].trim()
}

/// Apps whose icon is that of another listing. Nuvio's from its maker's own page has none, and on that of Emby's app for TVs
/// is written "ANDROID TV".
const ICON_OF: &[(&str, &str)] = &[("com.nuvio.tv", "com.nuvio.app"), ("tv.emby.embyatv", "com.mb.android")];

/// The icon of an app, as Google Play shows it. One made for a certain box is not listed there, but the usual one is. It
/// waits for the net.
pub fn icon(package: &str) -> Result<Option<String>, NoAnswer> {
    let usual = known(package).map(|k| k.package).filter(|usual| *usual != package);
    let other = ICON_OF.iter().find(|(own, _)| *own == package).map(|(_, other)| *other);
    icon_of(other.into_iter().chain([package]).chain(usual), |listed| {
        let found = lookup::google_play(listed)?;
        if let Some(title) = found.as_ref().and_then(|l| l.title.as_deref()).filter(|_| listed == package) {
            learn(package, By::Store, in_title(title));
        }
        Ok(found)
    })
}

/// The first icon there is of these. That there is none is only sure when each of them was told of.
fn icon_of<'a>(listed: impl Iterator<Item = &'a str>, look: impl Fn(&str) -> Result<Option<Listing>, lookup::NoAnswer>) -> Result<Option<String>, NoAnswer> {
    let mut none = Ok(None);
    for package in listed {
        match look(package).map(|l| l.and_then(|l| l.icon)) {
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
        assert_eq!(name("com.google.android.youtube.tvkids"), "YouTube Kids", "not YouTube itself");
        assert_eq!(name("com.example.weatherbox"), "Weatherbox");
        assert_eq!(name("plain"), "Plain");
        let prime = "com.amazon.amazonvideo.livingroom";
        assert!(is_same(prime, "com.amazon.amazonvideo.livingroom.nvidia") && is_same("com.wbd.stream", "com.hbo.hbonow") && is_same("com.example.weatherbox", "com.example.weatherbox"));
        assert!(!is_same(prime, "com.netflix.ninja") && !is_same("com.hulu.livingroomplus", "com.tubitv") && !is_same("com.example.weatherbox", "com.example.other"));
        let music = ["com.spotify.tv.android", "com.aspiro.tidal", "com.pandora.android.atv", "com.google.android.youtube.tv", "com.netflix.ninja"].map(is_music);
        assert_eq!(music, [true, true, true, false, false]);
        assert_eq!(["Spotify", "tidal", "YouTube", ""].map(is_music_by_name), [true, true, false, false]);
    }

    #[test]
    fn an_app_that_is_not_listed_here_goes_by_what_it_is_told_to_be() {
        let app = "com.example.gametime.club2011";
        assert_eq!((name(app), sure_name(app)), ("Club2011".to_string(), None), "a guess");
        assert!(learn(app, By::Store, "Club: Live") && !learn(app, By::Store, "Club: Live"));
        assert!(learn(app, By::Box, " Club ") && !learn(app, By::Store, "Another"), "the box shows it under its icon");
        assert_eq!((name(app), sure_name(app).as_deref()), ("Club".to_string(), Some("Club")));
        assert!(!learn("com.netflix.ninja", By::Box, "N") && !learn("com.example.x", By::Box, "  ") && !learn("com.example.x", By::Box, &"long ".repeat(10)));
        assert!(!learn("com.example.x", By::Box, "\u{52D5}\u{753B}"), "the screen has no such letters");
        assert_eq!((name("com.netflix.ninja"), name("com.example.x")), ("Netflix".to_string(), "X".to_string()));
        for left in ["Films-DEV", "My Application", "app_name", "Films (debug)"] {
            assert!(!learn("com.example.left.over", By::Box, left), "{left}");
        }
        assert!(learn("com.example.left.over", By::Box, "Devour"));
    }

    #[test]
    fn only_a_name_that_was_no_more_than_a_guess_is_put_right() {
        let app = "com.example.stands.film2009";
        assert!(was_only(app, "Film2009") && !was_only(app, "Films"));
        learn(app, By::Store, "Films: All of them");
        assert!(was_only(app, "Films: All of them"), "the box may know better");
        assert!(was_only("com.nbaimd.gametime.nba2011", "Nba2011") && !was_only("com.nbaimd.gametime.nba2011", "Basketball"));
    }

    #[test]
    fn a_pinned_app_goes_by_the_best_name_there_is() {
        let app = "com.example.pinned.film2010";
        assert_eq!((since_called(app, "Film2010"), sure_name(app)), (None, None), "a guess teaches nothing");
        assert_eq!((since_called(app, "Films by store"), sure_name(app).as_deref()), (None, Some("Films by store")), "it was asked for before the restart");
        assert_eq!(since_called(app, "Film2010").as_deref(), Some("Films by store"));
        learn(app, By::Box, "Films");
        assert_eq!((since_called(app, "Films by store").as_deref(), since_called(app, "An older name").as_deref(), since_called(app, "Films")), (Some("Films"), Some("Films"), None));
        assert_eq!((since_called("com.nbaimd.gametime.nba2011", "NBA App").as_deref(), since_called("com.netflix.ninja", "Netflix")), (Some("NBA"), None));
    }

    #[test]
    fn an_edition_for_another_tv_may_be_the_app_that_is_wanted() {
        let tv = "com.apple.atve.androidtv.appletv";
        assert!(may_be("com.example.appletv.edition", tv) && may_be("com.apple.atve.sony.appletv", tv));
        assert!(!may_be("com.netflix.ninja", tv) && !may_be("com.nbaimd.gametime.nba2011", tv), "those are others");
        assert!(may_be("com.teamsmart.videomanager.tv", "com.google.android.youtube.tv") && !may_be("com.teamsmart.videomanager.tv", tv));
    }

    #[test]
    fn every_name_is_there_once_and_can_be_shown() {
        assert_eq!((name("com.nbaimd.gametime.nba2011").as_str(), name("com.gotv.nflgamecenter.us.lite").as_str(), name("ar.tvplayer.tv").as_str()), ("NBA", "NFL", "TiviMate"));
        assert!(NAMES.windows(2).all(|two| two[0].0 < two[1].0), "they are searched by halves");
        for (package, name) in NAMES {
            assert!(known(package).is_none(), "{package} is known already");
            assert!(can_be_shown(name) && !name.is_empty() && name.trim() == *name && name.chars().count() < 30, "{package}: {name}");
        }
        assert!(KNOWN.iter().all(|k| can_be_shown(k.name)));
    }

    #[test]
    fn a_stores_title_begins_with_the_name() {
        for (title, is) in [("NBA: Live Games & Scores", "NBA"), ("Spotify - Music and Podcasts", "Spotify"), ("Netflix", "Netflix"), ("VLC for Android", "VLC"), ("Send files to TV (SFTTV)", "Send files to TV"), ("X-plore File Manager", "X-plore File Manager"), ("Tubi \u{2013} Movies", "Tubi"), (": odd", ": odd")] {
            assert_eq!(in_title(title), is);
        }
    }

    #[test]
    fn that_an_app_has_no_icon_is_only_said_when_the_store_answered() {
        let listed = |icon: lookup::Found| icon.map(|icon| Some(Listing { icon, title: None }));
        let of = |first: lookup::Found, second: lookup::Found| icon_of(["one", "two"].into_iter(), |p| listed(if p == "one" { first.clone() } else { second.clone() }));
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
