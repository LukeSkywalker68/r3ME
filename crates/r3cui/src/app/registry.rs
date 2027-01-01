//! The integrations this build of r3cui carries: the one list of them. An integration is its own crate on
//! `r3cui-sdk`; carrying another is a dependency in Cargo.toml and a line here.

use host::Registry;
use r3cui_sdk::Integration;

const CARRIED: &[Integration] = &[
    activities::driver::INTEGRATION,
    homeassistant::driver::INTEGRATION,
    silo::driver::INTEGRATION,
    plex::driver::INTEGRATION,
    jellyfin::driver::INTEGRATION,
    jellyfin::driver::EMBY_INTEGRATION,
    stremio::driver::INTEGRATION,
    stremio::driver::NUVIO_INTEGRATION,
    androidtv::driver::SHIELD_INTEGRATION,
    androidtv::driver::INTEGRATION,
    appletv::driver::INTEGRATION,
    denon::driver::INTEGRATION,
    eversolo::driver::INTEGRATION,
    ps5::driver::INTEGRATION,
    infrared::driver::INTEGRATION,
    infrared::local::INTEGRATION,
    livetv::driver::INTEGRATION,
    #[cfg(feature = "demo")]
    crate::app::demo::integration::INTEGRATION,
];

pub(crate) fn registry() -> Registry {
    Registry::of(CARRIED)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};

    #[test]
    fn every_integration_has_a_mark_the_screen_can_draw() {
        for i in CARRIED {
            assert!(i.spec.icon.starts_with(['M', 'm']) || [marks::SILO_ART, marks::NUVIO_ART, marks::EMBY_ART].contains(&i.spec.icon) || marks::sign(i.spec.icon).is_some(), "{}", i.spec.id);
        }
        for (spec, mark) in [(&silo::driver::SPEC, marks::SILO), (&plex::driver::SPEC, marks::PLEX), (&jellyfin::driver::JELLYFIN, marks::JELLYFIN), (&jellyfin::driver::EMBY, marks::EMBY), (&stremio::driver::STREMIO, marks::STREMIO), (&stremio::driver::NUVIO, marks::NUVIO)] {
            assert_eq!(spec.icon, mark.path, "{}", spec.id);
        }
    }

    /// The app in front on a box is one integration's to speak for, and has a logo.
    #[test]
    fn every_app_has_one_integration_that_knows_its_titles() {
        let speakers: Vec<_> = CARRIED.iter().map(|i| i.spec).filter(|s| !s.apps.is_empty()).collect();
        assert_eq!(speakers.len(), 7);
        for spec in &speakers {
            // Live TV is what several apps are for, and none of them.
            assert!(spec.provides.channels || marks::app(spec.name).is_some(), "{}", spec.name);
            for app in spec.apps {
                assert_eq!(speakers.iter().filter(|s| s.speaks_for(app)).count(), 1, "{app}");
            }
        }
    }

    /// Silo lets projects that work with it carry its artwork unmodified, with its notice. A new version is copied from
    /// https://siloserver.org/brand and its sum put here; these files are never edited.
    #[test]
    fn silos_artwork_is_as_silo_supplies_it() {
        const FILES: [(&[u8], &str); 6] = [
            (include_bytes!("../../ui/assets/silo/silo-project-icon.svg"), "43a2148a8cf500213833f65469be7b8a1331769d924401be864932d406f941e9"),
            (include_bytes!("../../ui/assets/silo/silo-mark.svg"), "f559b58a17ba42cea0e36793a1b074ff7c26f30e8c99883a2a0efc5748f2150e"),
            (include_bytes!("../../ui/assets/silo/silo-wordmark-white.svg"), "30c266cedfa34233212731b59950beca01ed54ca5788f0ad4ad919c22839e058"),
            (include_bytes!("../../ui/assets/silo/NOTICE.txt"), "aa53212a2918218c226db45148e75e324613810e3b66314201756c4bace115ab"),
            (include_bytes!("../../../../docs/images/silo/brand/silo-wordmark-dark.svg"), "6e1fa422dc25df3467e56d9a4778a8a78272b4625d74cdd5487d7d9790345b2d"),
            (include_bytes!("../../../../docs/images/silo/brand/silo-wordmark-white.svg"), "30c266cedfa34233212731b59950beca01ed54ca5788f0ad4ad919c22839e058"),
        ];
        for (file, sum) in FILES {
            let own: String = Sha256::digest(file).iter().map(|b| format!("{b:02x}")).collect();
            assert_eq!(own, sum);
        }
    }
}
