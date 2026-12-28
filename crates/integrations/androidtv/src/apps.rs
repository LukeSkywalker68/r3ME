//! Android TV apps by their packages: what people call them, and the link that opens one over the Remote protocol,
//! which has no list of what is installed. The names and links are those of unfoldedcircle's integration-androidtv
//! (`src/apps.py`).

struct Known {
    package: &'static str,
    name: &'static str,
    /// Empty for one that is only named, as it is not an app anyone opens from here.
    link: &'static str,
}

const HOME: &str = "Home";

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
    app("org.xbmc.kodi", "Kodi", "market://launch?id=org.xbmc.kodi"),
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

/// The app of this package, or of one made for a certain box, whose name goes on after the usual one's: the Shield's
/// Prime Video ends in `.nvidia`.
fn known(package: &str) -> Option<&'static Known> {
    let own = |k: &&Known| package.strip_prefix(k.package).is_some_and(|rest| rest.starts_with('.'));
    KNOWN.iter().find(|k| k.package == package).or_else(|| KNOWN.iter().find(own))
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

/// The link that opens an app: its own, or the Play Store's for any it can start.
pub fn link(package: &str) -> String {
    known(package).filter(|k| !k.link.is_empty()).map_or_else(|| format!("market://launch?id={package}"), |k| k.link.to_string())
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
        assert_eq!(name("com.google.android.tvlauncher"), "Home");
        assert_eq!(name("com.amazon.amazonvideo.livingroom.nvidia"), "Prime Video", "the Shield has one of its own");
        assert_eq!(name("com.google.android.youtube.tvunplugged"), "YouTube TV");
        assert_eq!(name("com.google.android.youtube.tvkids"), "Tvkids", "not YouTube itself");
        assert_eq!(name("com.example.weatherbox"), "Weatherbox");
        assert_eq!(name("plain"), "Plain");
    }

    #[test]
    fn every_app_has_a_link_to_open_it() {
        assert_eq!(link("org.siloserver.silo"), "silo://home");
        assert_eq!(link("com.amazon.amazonvideo.livingroom.nvidia"), "https://app.primevideo.com");
        assert_eq!(link("com.example.weatherbox"), "market://launch?id=com.example.weatherbox");
        for (package, _) in usual() {
            assert!(link(package).contains("://"), "{package}");
        }
        let mut packages: Vec<_> = KNOWN.iter().map(|k| k.package).collect();
        packages.sort_unstable();
        packages.dedup();
        assert_eq!(packages.len(), KNOWN.len(), "each is named once");
    }
}
