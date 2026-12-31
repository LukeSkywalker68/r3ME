//! What the best known TV apps are called on an Apple TV. Apple's list of apps has a picture by that name which their makers drew
//! for it, in one shape for all (`lookup::apple_tv_picture`), and other boxes know the same apps by names of their own.

/// By the app's name, its bundle identifier.
const APPS: &[(&str, &str)] = &[
    ("Acorn TV", "com.rljentertainment.AcornTV"),
    ("Amazon Music", "com.amazon.mp3.AmazonCloudPlayer"),
    ("AMC+", "com.amcplus.amcn"),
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
    ("Emby", "emby.media.emby-tvos"),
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
    ("Jellyfin", "org.jellyfin.swiftfin"),
    ("JioHotstar", "in.startv.hotstar"),
    ("Kanopy", "com.kanopy.Kanopy"),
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
    ("YouTube TV", "com.google.ios.youtubeunplugged"),
];

/// An app that is on no Apple TV, by its name and what an Android TV calls it. The icon its store shows has its whole logo on it, so
/// that is its picture.
const BY_ICON: (&str, &str) = ("TiviMate", "ar.tvplayer.tv");

/// Whether the picture of the app of this name is made of its icon.
pub fn pictured_by_icon(name: &str) -> bool {
    BY_ICON.0.eq_ignore_ascii_case(name)
}

/// The bundle identifier on an Apple TV of the app of this name.
pub fn apple_tv(name: &str) -> Option<&'static str> {
    APPS.iter().find(|(app, _)| app.eq_ignore_ascii_case(name)).map(|(_, id)| *id)
}

/// The name of the app that is called this there.
pub fn apple_tv_name(id: &str) -> Option<&'static str> {
    APPS.iter().chain([&BY_ICON]).find(|(_, known)| *known == id).map(|(app, _)| *app)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_is_found_by_its_name_and_is_there_once() {
        assert_eq!((apple_tv("netflix"), apple_tv("Weatherbox")), (Some("com.netflix.Netflix"), None));
        assert_eq!((apple_tv_name("com.netflix.Netflix"), apple_tv_name("com.example")), (Some("Netflix"), None));
        assert_eq!((apple_tv("TiviMate"), apple_tv_name("ar.tvplayer.tv"), pictured_by_icon("tivimate")), (None, Some("TiviMate"), true));
        let names: std::collections::BTreeSet<String> = APPS.iter().map(|(name, _)| name.to_lowercase()).collect();
        assert_eq!(names.len(), APPS.len());
    }
}
