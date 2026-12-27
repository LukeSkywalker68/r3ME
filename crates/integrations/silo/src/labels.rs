//! Words for the screen: languages, tracks, certificates and lengths.

use crate::wire::{AudioTrack, SubtitleTrack, Version};
use r3cui_sdk::api::Track;

/// The language of a file's tag, which is BCP 47 ("en", "pt-BR") or, from older scans, ISO 639-2 ("eng").
pub fn language(tag: &str) -> Option<&'static str> {
    let code = tag.split(['-', '_']).next().unwrap_or_default().to_ascii_lowercase();
    Some(match code.as_str() {
        "en" | "eng" => "English",
        "ar" | "ara" => "Arabic",
        "bg" | "bul" => "Bulgarian",
        "ca" | "cat" => "Catalan",
        "zh" | "chi" | "zho" => "Chinese",
        "hr" | "hrv" => "Croatian",
        "cs" | "cze" | "ces" => "Czech",
        "da" | "dan" => "Danish",
        "nl" | "dut" | "nld" => "Dutch",
        "et" | "est" => "Estonian",
        "fi" | "fin" => "Finnish",
        "fr" | "fre" | "fra" => "French",
        "de" | "ger" | "deu" => "German",
        "el" | "gre" | "ell" => "Greek",
        "he" | "heb" => "Hebrew",
        "hi" | "hin" => "Hindi",
        "hu" | "hun" => "Hungarian",
        "is" | "ice" | "isl" => "Icelandic",
        "id" | "ind" => "Indonesian",
        "it" | "ita" => "Italian",
        "ja" | "jpn" => "Japanese",
        "ko" | "kor" => "Korean",
        "lv" | "lav" => "Latvian",
        "lt" | "lit" => "Lithuanian",
        "ms" | "may" | "msa" => "Malay",
        "no" | "nb" | "nn" | "nor" | "nob" => "Norwegian",
        "fa" | "per" | "fas" => "Persian",
        "pl" | "pol" => "Polish",
        "pt" | "por" => "Portuguese",
        "ro" | "rum" | "ron" => "Romanian",
        "ru" | "rus" => "Russian",
        "sr" | "srp" => "Serbian",
        "sk" | "slo" | "slk" => "Slovak",
        "sl" | "slv" => "Slovenian",
        "es" | "spa" => "Spanish",
        "sv" | "swe" => "Swedish",
        "th" | "tha" => "Thai",
        "tr" | "tur" => "Turkish",
        "uk" | "ukr" => "Ukrainian",
        "vi" | "vie" => "Vietnamese",
        _ => return None,
    })
}

/// The language, and the track's own name where it says something more.
fn named(tag: &str, own: &[&str]) -> String {
    let own = own.iter().map(|o| o.trim()).find(|o| !o.is_empty()).unwrap_or_default();
    match language(tag) {
        Some(name) if own.is_empty() || own.eq_ignore_ascii_case(name) || own.eq_ignore_ascii_case(tag) => name.to_string(),
        Some(name) if own.to_lowercase().contains(&name.to_lowercase()) => own.to_string(),
        Some(name) => format!("{name} ({own})"),
        None if !own.is_empty() => own.to_string(),
        None => "Unknown".to_string(),
    }
}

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

/// A certificate as the badges are named ("PG-13").
pub fn certificate(raw: &str) -> String {
    let code = raw.trim().trim_start_matches("Rated ").trim().to_uppercase();
    match code.as_str() {
        "NOT RATED" | "UNRATED" | "NR" => "NR".into(),
        _ => code,
    }
}

/// "2h 05m", "42 min".
pub fn length(minutes: i64) -> String {
    match minutes {
        ..=0 => String::new(),
        1..=59 => format!("{minutes} min"),
        _ => format!("{}h {:02}m", minutes / 60, minutes % 60),
    }
}

/// "1,240 films", "1 film".
pub fn count(n: usize, one: &str, many: &str) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, d) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(d);
    }
    format!("{out} {}", if n == 1 { one } else { many })
}

/// The parts that say something, with dots between them.
pub fn dotted(parts: &[String]) -> String {
    parts.iter().filter(|p| !p.is_empty()).cloned().collect::<Vec<_>>().join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tracks_are_named_by_language_and_what_their_own_name_adds() {
        assert_eq!(named("en", &["", ""]), "English");
        assert_eq!(named("eng", &["English"]), "English");
        assert_eq!(named("pt-BR", &["Brazilian Portuguese"]), "Brazilian Portuguese");
        assert_eq!(named("en", &["", "Director's commentary"]), "English (Director's commentary)");
        assert_eq!(named("und", &["Commentary"]), "Commentary");
        assert_eq!(named("", &[]), "Unknown");
    }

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
    fn small_words() {
        assert_eq!((certificate("Rated PG-13"), certificate("Not Rated"), certificate("tv-ma")), ("PG-13".into(), "NR".into(), "TV-MA".into()));
        assert_eq!((length(125), length(42), length(0)), ("2h 05m".into(), "42 min".into(), String::new()));
        assert_eq!((count(1240, "film", "films"), count(1, "film", "films"), count(1234567, "x", "x")), ("1,240 films".into(), "1 film".into(), "1,234,567 x".into()));
        assert_eq!(track_index(&track_id("42", "audio", 1), "42", "audio"), Some(1));
        assert_eq!(track_index("file:43:audio:1", "42", "audio"), None, "another file's numbers mean nothing here");
    }
}
