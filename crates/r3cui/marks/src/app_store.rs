//! What the best known TV apps are called in Apple's store, the one place that has both an icon of every app that fills the same
//! square, and for its TV a picture of its logo. Other boxes know the same apps by names of their own.

/// By the app's name, its bundle identifier.
const APPS: &[(&str, &str)] = &[
    ("Acorn TV", "com.rljentertainment.AcornTV"),
    ("Amazon Music", "com.amazon.mp3.AmazonCloudPlayer"),
    ("AMC+", "com.amcplus.amcn"),
    ("Apple TV", "com.apple.tv"),
    ("ARD Mediathek", "de.swr.avp.ard.tablet"),
    ("ARTE", "tv.arte.plus7"),
    ("beIN SPORTS CONNECT", "fr.beinsport.beinsport"),
    ("Bloomberg", "com.bloomberg.Bloomberg"),
    ("BritBox", "com.britbox.us"),
    ("CANAL+", "com.canalplusdistrib.mycanal.prod"),
    ("CBS", "com.cbsbrand.video"),
    ("CBS Sports", "H443NM7F8H.CBSSportsApp"),
    ("Channels", "com.getchannels.dvr"),
    ("Cignal Play", "tv.pilipinaslive.app"),
    ("CNBC", "com.nbcuni.cnbc.cnbcrtipad"),
    ("CNN", "com.cnn.iphone"),
    ("Crunchyroll", "com.crunchyroll.iphone"),
    ("Curiosity Stream", "com.curiosity.curiositystream"),
    ("Dailymotion", "com.dailymotion.dailymotion"),
    ("DAZN", "com.dazn.theApp"),
    ("Deezer", "com.deezer.Deezer"),
    ("DIRECTV", "com.att.tv"),
    ("discovery+", "com.discovery.mobile.discoveryplus"),
    ("Disney+", "com.disney.disneyplus"),
    ("Dropout", "com.collegehumor.chdropout"),
    ("DRTV", "dk.dr.tv"),
    ("Emby", "com.emby.mobile"),
    ("ESPN", "com.espn.ScoreCenter"),
    ("F1 TV", "com.formula1.ott"),
    ("FOX News", "com.foxnews.foxnews"),
    ("FOX One", "com.fox.foxone"),
    ("FOX Sports", "com.uie.foxsports"),
    ("Fubo", "tv.fubo.mobile"),
    ("Globoplay", "com.globo.hydra"),
    ("HBO Max", "com.wbd.stream"),
    ("HDHomeRun", "com.silicondust.hdhomerun"),
    ("Hoopla", "com.hoopladigital.hoopla"),
    ("Hulu", "com.hulu.plus"),
    ("iMPlayer", "com.hzapps.implayer-apple"),
    ("Infuse", "com.firecore.infuse"),
    ("Jellyfin", "org.jellyfin.expo"),
    ("iWant", "com.abscbni.tfctv"),
    ("JioHotstar", "in.startv.hotstar"),
    ("Kanopy", "com.kanopy.Kanopy"),
    // The one app of its makers there is a remote control, with the same logo.
    ("Kodi", "it.joethefox.XBMC-Remote"),
    ("MagentaTV", "de.telekom.magentatv"),
    ("MasterClass", "com.masterclass.production"),
    ("MGM+", "com.epix.epixnow"),
    ("MLB", "com.mlb.AtBatUniversal"),
    ("Movies Anywhere", "com.moviesanywhere.ma"),
    ("MUBI", "com.mubi.mubiapp"),
    ("NBA", "com.nbaimd.gametime.universal"),
    ("NBC Sports", "com.nbcuni.com.nbcsports.liveextra"),
    ("Nebula", "tv.standard.watch"),
    ("Netflix", "com.netflix.Netflix"),
    ("NFL", "com.nfl.gamecenter"),
    ("NHL", "com.nhl.gc1112.free"),
    ("NLZIET", "nl.nlziet.nlziet"),
    ("NPO Start", "nl.omroep.uitzendinggemist"),
    ("NRK TV", "no.nrk.nrktvapp"),
    ("OSN+", "com.osn.go"),
    ("Pandora", "com.pandora"),
    ("Paramount+", "com.cbsvideo.app"),
    ("PBS", "org.pbs.playeripad"),
    ("Peacock", "com.peacocktv.peacock"),
    ("Philo", "com.philo.tv.philo"),
    ("Plex", "com.plexapp.plex"),
    ("Pluto TV", "tv.pluto.ios"),
    ("Prime Video", "com.amazon.aiv.AIVApp"),
    ("Qobuz", "com.qobuz.music"),
    ("RaiPlay", "it.rainet.ipad.raitv"),
    ("RTVE Play", "es.rtve.HDiPad"),
    ("Shudder", "com.sundancenow.shudder"),
    ("Silo", "org.siloserver.silo"),
    ("SiriusXM", "com.siriusxm.siriusxmonline"),
    ("Sony LIV", "com.msmpl.sonyliviphone"),
    ("Spotify", "com.spotify.client"),
    ("STARZ", "com.starz.starzplay"),
    ("STARZPLAY", "com.parsifal.Starz"),
    ("Steam Link", "com.valvesoftware.SteamLink17"),
    ("Surfshark", "com.surfshark.vpnclient.ios"),
    ("SVT Play", "se.svtplay.mobil"),
    ("TED", "com.ted.TED"),
    ("The Criterion Channel", "com.criterionchannel"),
    ("TIDAL", "com.aspiro.TIDAL"),
    ("Tubi", "com.adrise.tubitv"),
    ("TV4 Play", "se.tv4.tv4play"),
    ("TVBAnywhere+", "com.tvbanywhereusa"),
    ("TVNZ+", "nz.co.tvnz.ondemand.iphone"),
    ("Twitch", "tv.twitch"),
    ("UFC", "com.ufc.UFCTV"),
    ("Videoland", "nl.rtl.videoland.v2"),
    // Another app of this name is there too: "vidhub.app".
    ("VidHub", "com.mac.utility.media.hub"),
    ("Vimeo", "com.vimeo"),
    ("Viva One", "com.viva.vivaone"),
    ("Vivamax", "com.vivamax.vivamaxph"),
    ("ViX", "com.univision.prendetv"),
    ("VLC", "org.videolan.vlc-ios"),
    ("WWE", "com.wwe.universal"),
    ("Xfinity Stream", "com.comcast.cim.x2"),
    ("Xumo Play", "com.v.xumo"),
    ("Yle Areena", "com.tieto.yle.areena.for.ipad"),
    ("YouTube", "com.google.ios.youtube"),
    ("YouTube Kids", "com.google.ios.youtubekids"),
    ("YouTube Music", "com.google.ios.youtubemusic"),
    ("YouTube TV", "com.google.ios.youtubeunplugged"),
];

/// Those that go by another one on the Apple TV.
const ON_TV: &[(&str, &str)] = &[("Emby", "emby.media.emby-tvos"), ("Jellyfin", "org.jellyfin.swiftfin")];

/// Their picture there is only a sign, which does not say what the app is called.
const WORDLESS: &[&str] = &["Channels", "Dailymotion", "Deezer", "iMPlayer", "Infuse", "Nebula", "Steam Link", "Surfshark", "The Criterion Channel", "TV4 Play", "VidHub", "VLC"];

/// What the app of this name is called on an Apple TV.
pub fn on_apple_tv(name: &str) -> Option<&'static str> {
    ON_TV.iter().find(|(app, _)| app.eq_ignore_ascii_case(name)).map(|(_, id)| *id).or_else(|| app_store(name))
}

/// It is not in Apple's store, and its icon is its logo.
const ELSEWHERE: &str = "TiviMate";

/// The names of all these apps.
pub fn names() -> impl Iterator<Item = &'static str> {
    APPS.iter().map(|(name, _)| *name).chain([ELSEWHERE])
}

/// Whether the logo of the app of this name says it; `None` for one that is not known.
pub fn logo_says_name(name: &str) -> Option<bool> {
    app_store(name).or(Some(ELSEWHERE).filter(|app| app.eq_ignore_ascii_case(name))).map(|_| !WORDLESS.iter().any(|app| app.eq_ignore_ascii_case(name)))
}

/// The bundle identifier in Apple's store of the app of this name.
pub fn app_store(name: &str) -> Option<&'static str> {
    APPS.iter().find(|(app, _)| app.eq_ignore_ascii_case(name)).map(|(_, id)| *id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_is_found_by_its_name_and_is_there_once() {
        assert_eq!((app_store("netflix"), app_store("Weatherbox")), (Some("com.netflix.Netflix"), None));
        let names: std::collections::BTreeSet<String> = APPS.iter().map(|(name, _)| name.to_lowercase()).collect();
        assert_eq!(names.len(), APPS.len());
        assert!(ON_TV.iter().map(|(name, _)| name).chain(WORDLESS).all(|name| app_store(name).is_some()));
        assert_eq!((on_apple_tv("emby"), on_apple_tv("Netflix")), (Some("emby.media.emby-tvos"), app_store("Netflix")));
        assert_eq!((logo_says_name("Hulu"), logo_says_name("vidhub"), logo_says_name("Weatherbox")), (Some(true), Some(false), None));
        assert_eq!((logo_says_name("tivimate"), app_store("TiviMate")), (Some(true), None));
    }
}
