//! The logos of TV apps as their brands have them: `ui/assets/apps`, where a notice says where each is from. They have their own
//! colours, in the version for a dark ground, and nothing here changes those.

macro_rules! file {
    ($name:literal) => {
        file!($name, ".svg")
    };
    ($name:literal, $kind:literal) => {
        include_bytes!(concat!("../../ui/assets/apps/", $name, $kind))
    };
}

/// The logo with its name written out, for a wide button, by the app's name.
const WORDMARKS: &[(&str, &[u8])] = &[
    ("Silo", include_bytes!("../../ui/assets/silo/silo-wordmark-white.svg")),
    ("Apple Music", file!("apple-music")),
    ("Apple TV", file!("apple-tv")),
    ("Crunchyroll", file!("crunchyroll")),
    ("Disney+", file!("disney-plus")),
    ("HBO Max", file!("hbo-max")),
    ("Hulu", file!("hulu")),
    ("Jellyfin", file!("jellyfin")),
    ("Kodi", file!("kodi", ".png")),
    ("Netflix", file!("netflix")),
    ("Nuvio", file!("nuvio", ".png")),
    ("Paramount+", file!("paramount-plus")),
    ("Plex", file!("plex")),
    ("Prime Video", file!("prime-video")),
    ("Spotify", file!("spotify")),
    ("Stremio", file!("stremio", ".png")),
    ("TIDAL", file!("tidal")),
    ("Tubi", file!("tubi")),
    ("Twitch", file!("twitch")),
    ("YouTube", file!("youtube")),
    ("YouTube Music", file!("youtube-music")),
];

/// The sign alone, by what stands in a path's place for it.
const SIGNS: &[(&str, &[u8])] = &[
    ("art:jellyfin", file!("jellyfin-icon")),
    ("art:netflix", file!("netflix-icon")),
    // Its sign is the name.
    ("art:plex", file!("plex")),
    ("art:youtube", file!("youtube-icon")),
    ("art:youtube-music", file!("youtube-music-icon")),
];

/// Whether a logo is a PNG file. The others are SVG files.
pub fn is_png(logo: &[u8]) -> bool {
    logo.starts_with(b"\x89PNG")
}

/// The logo of the app of this name with that name written out, as an SVG or PNG file.
pub fn wordmark(app: &str) -> Option<&'static [u8]> {
    WORDMARKS.iter().find(|(name, _)| name.eq_ignore_ascii_case(app)).map(|(_, svg)| *svg)
}

/// The names of the apps with such a logo.
pub(crate) fn written() -> impl Iterator<Item = &'static str> {
    WORDMARKS.iter().map(|(name, _)| *name)
}

/// The sign that is meant by `art`, as an SVG file.
pub fn sign(art: &str) -> Option<&'static [u8]> {
    SIGNS.iter().find(|(name, _)| *name == art).map(|(_, svg)| *svg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_logo_is_a_drawing_of_its_own() {
        for (name, svg) in WORDMARKS.iter().chain(SIGNS) {
            if is_png(svg) {
                continue;
            }
            let text = std::str::from_utf8(svg).unwrap();
            assert!(text.contains("<svg") && text.contains("viewBox") && !text.contains("<script") && !text.contains("href=\"http"), "{name}");
        }
        assert!(wordmark("plex").is_some() && wordmark("Weatherbox").is_none() && sign("art:plex").is_some() && sign("art:silo").is_none());
    }

    #[test]
    fn an_app_that_is_drawn_by_a_file_has_that_file() {
        let drawn = crate::apps::all().filter(|a| crate::is_art(a.path) && ![crate::SILO_ART, crate::NUVIO_ART, crate::EMBY_ART].contains(&a.path));
        assert!(drawn.map(|a| assert!(sign(a.path).is_some(), "{}", a.name)).count() >= SIGNS.len());
    }
}
