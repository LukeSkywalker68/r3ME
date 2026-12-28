//! Words for the screen: Silo's tracks, and those shared with the other media servers.

use crate::wire::{AudioTrack, SubtitleTrack, Version};
use r3cui_sdk::api::Track;
use shelf::words::named;
pub use shelf::words::{certificate, count, dotted, length};

/// What the codec badge reads: the codec, its profile and the channels, such as "truehd Dolby TrueHD + Dolby Atmos 8 channels".
pub fn audio_format(a: &AudioTrack) -> String {
    let mut words = vec![a.codec.as_str(), a.profile.as_str()];
    // Object audio is told by the profile, or only by the name the file gives the track.
    let named = format!("{} {}", a.title, a.embedded_title).to_lowercase();
    if named.contains("atmos") && !a.profile.to_lowercase().contains("atmos") {
        words.push("Atmos");
    }
    if (named.contains("dts:x") || named.contains("dts-x")) && !a.profile.to_lowercase().contains("dts:x") {
        words.push("DTS:X");
    }
    let channels = if a.channels > 0 { format!("{} channels", a.channels) } else { String::new() };
    words.push(&channels);
    words.into_iter().map(str::trim).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

pub fn audio(v: &Version) -> Vec<Track> {
    v.audio_tracks.iter().map(|a| Track { label: named(&a.language, &[&a.title, &a.embedded_title]), detail: audio_format(a) }).collect()
}

/// A file's subtitles in the order Silo numbers them: the ones beside the file first, then those inside it.
pub fn subtitles(v: &Version) -> Vec<Track> {
    let label = |s: &SubtitleTrack| {
        let mut label = named(&s.language, &[&s.title, &s.embedded_title]);
        if s.hearing_impaired && !label.contains("SDH") {
            label.push_str(" SDH");
        }
        if s.forced && !label.to_lowercase().contains("forced") {
            label.push_str(" · Forced");
        }
        Track { label, detail: String::new() }
    };
    let (outside, inside): (Vec<_>, Vec<_>) = v.subtitle_tracks.iter().partition(|s| s.external);
    outside.into_iter().chain(inside).map(label).collect()
}

/// "file:42:audio:1" for the second audio track of file 42.
pub fn track_id(file: &str, kind: &str, index: usize) -> String {
    format!("file:{file}:{kind}:{index}")
}

/// The place of the track `id` names, if it is one of `file`'s.
pub fn track_index(id: &str, file: &str, kind: &str) -> Option<usize> {
    id.strip_prefix(&format!("file:{file}:{kind}:"))?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn subtitles_are_numbered_as_silo_does_outside_ones_first() {
        let sub = |language: &str, external, forced, hearing_impaired| SubtitleTrack { language: language.into(), external, forced, hearing_impaired, ..Default::default() };
        let v = Version { subtitle_tracks: vec![sub("en", false, false, true), sub("nl", true, false, false), sub("fr", false, true, false)], ..Default::default() };
        let labels: Vec<_> = subtitles(&v).into_iter().map(|t| t.label).collect();
        assert_eq!(labels, ["Dutch", "English SDH", "French · Forced"]);
    }

    #[test]
    fn a_format_says_atmos_wherever_the_file_does() {
        let a = AudioTrack { codec: "truehd".into(), channels: 8, embedded_title: "TrueHD Atmos 7.1".into(), ..Default::default() };
        assert_eq!(audio_format(&a), "truehd Atmos 8 channels");
        let b = AudioTrack { codec: "eac3".into(), profile: "Dolby Digital Plus + Dolby Atmos".into(), channels: 6, title: "Atmos".into(), ..Default::default() };
        assert_eq!(audio_format(&b), "eac3 Dolby Digital Plus + Dolby Atmos 6 channels");
    }

    #[test]
    fn a_track_is_known_by_its_file_and_place() {
        assert_eq!(track_index(&track_id("42", "audio", 1), "42", "audio"), Some(1));
        assert_eq!(track_index("file:43:audio:1", "42", "audio"), None, "another file's numbers mean nothing here");
    }
}
