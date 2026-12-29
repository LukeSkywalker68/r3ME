//! The server's values, as far as the remote reads them, and what they are on its screen. Everything may be left out.

use serde::{Deserialize, Deserializer};
use shelf::title::{Title, What};
use std::collections::BTreeMap;

/// The server counts time in ten millionths of a second.
pub const TICKS: f64 = 10_000_000.0;

/// `null` where a value belongs reads as if it was left out.
fn or_default<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(d: D) -> Result<T, D::Error> {
    Option::<T>::deserialize(d).map(Option::unwrap_or_default)
}

macro_rules! wire {
    ($(#[$doc:meta])* $name:ident { $($(#[$fdoc:meta])* $field:ident: $kind:ty,)* }) => {
        $(#[$doc])*
        #[derive(Debug, Clone, Default, PartialEq, Deserialize)]
        #[serde(default, rename_all = "PascalCase")]
        pub struct $name { $($(#[$fdoc])* #[serde(deserialize_with = "or_default")] pub $field: $kind,)* }
    };
}

wire!(Page {
    items: Vec<Item>,
    total_record_count: usize,
});

wire!(Item {
    id: String,
    name: String,
    #[serde(rename = "Type")]
    kind: String,
    collection_type: String,
    production_year: i32,
    run_time_ticks: i64,
    community_rating: f32,
    official_rating: String,
    genres: Vec<String>,
    overview: String,
    series_name: String,
    series_id: String,
    season_id: String,
    /// Of an episode; of a season, its own.
    index_number: Option<i64>,
    parent_index_number: Option<i64>,
    child_count: usize,
    image_tags: BTreeMap<String, String>,
    backdrop_image_tags: Vec<String>,
    parent_backdrop_item_id: String,
    parent_backdrop_image_tags: Vec<String>,
    series_primary_image_tag: String,
    user_data: UserData,
    media_streams: Vec<MediaStream>,
    media_type: String,
    album: String,
    album_id: String,
    album_primary_image_tag: String,
    artists: Vec<String>,
});

wire!(UserData {
    played: bool,
    playback_position_ticks: i64,
    unplayed_item_count: usize,
    played_percentage: f64,
});

wire!(MediaStream {
    index: i64,
    #[serde(rename = "Type")]
    kind: String,
    codec: String,
    profile: String,
    language: String,
    title: String,
    display_title: String,
    channels: i64,
    is_default: bool,
    is_forced: bool,
    is_hearing_impaired: bool,
});

wire!(Session {
    id: String,
    /// Who is signed in there; nobody before anyone is.
    user_id: String,
    user_name: String,
    /// Who watches along.
    additional_users: Vec<SessionUser>,
    /// The app: "Emby for Apple TV", "Infuse-Direct".
    client: String,
    /// When it last asked the server for anything: "2026-12-28T23:57:06.1234567Z".
    last_activity_date: String,
    device_id: String,
    device_name: String,
    /// Where the server hears it from, sometimes with a port.
    remote_end_point: String,
    supports_remote_control: bool,
    playable_media_types: Vec<String>,
    now_playing_item: Option<Item>,
    play_state: PlayState,
});

wire!(SessionUser {
    user_id: String,
    user_name: String,
});

wire!(PlayState {
    position_ticks: i64,
    is_paused: bool,
    audio_stream_index: Option<i64>,
    subtitle_stream_index: Option<i64>,
});

wire!(SignedIn {
    access_token: String,
    user: User,
});

wire!(User {
    id: String,
    name: String,
    policy: Policy,
});

wire!(Policy {
    is_administrator: bool,
    is_disabled: bool,
});

wire!(QuickConnect {
    authenticated: bool,
    secret: String,
    code: String,
});

/// The pictures are drawn this high, or this wide, so the server sends them no larger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    /// On the wall and its cards.
    Wall,
    /// On Now Playing.
    Stage,
}

impl Size {
    fn upright(self) -> &'static str {
        match self {
            Self::Wall => "MaxHeight=300",
            Self::Stage => "MaxHeight=720",
        }
    }

    fn wide(self) -> &'static str {
        match self {
            Self::Wall => "MaxWidth=680",
            Self::Stage => "MaxWidth=480",
        }
    }
}

fn picture(base: &str, id: &str, kind: &str, tag: &str, size: &str) -> String {
    if id.is_empty() || tag.is_empty() { String::new() } else { format!("{base}/Items/{id}/Images/{kind}?{size}&Quality=90&Tag={}", shelf::http::escape(tag)) }
}

impl Item {
    /// Whether it is something a TV can be sent, or a list of such.
    pub fn is_title(&self) -> bool {
        matches!(self.kind.as_str(), "Movie" | "Series" | "Season" | "Episode" | "Video" | "MusicVideo" | "Recording")
    }

    pub fn primary(&self, base: &str, size: Size) -> String {
        picture(base, &self.id, "Primary", self.image_tags.get("Primary").map_or("", String::as_str), size.upright())
    }

    /// Its own picture as a library, which is wide.
    pub fn cover(&self, base: &str) -> String {
        picture(base, &self.id, "Primary", self.image_tags.get("Primary").map_or("", String::as_str), "MaxWidth=480")
    }

    fn backdrop(&self, base: &str, size: Size) -> String {
        let own = || self.backdrop_image_tags.first().map(|tag| picture(base, &self.id, "Backdrop/0", tag, size.wide()));
        let parents = || self.parent_backdrop_image_tags.first().map(|tag| picture(base, &self.parent_backdrop_item_id, "Backdrop/0", tag, size.wide()));
        own().or_else(parents).unwrap_or_default()
    }

    pub fn title(&self, base: &str, size: Size) -> Title {
        let what = match self.kind.as_str() {
            "Movie" => What::Film,
            "Series" => What::Series,
            "Season" => What::Season,
            "Episode" => What::Episode,
            _ => What::Other,
        };
        let is_part = matches!(what, What::Season | What::Episode);
        let of_series = || picture(base, &self.series_id, "Primary", &self.series_primary_image_tag, size.upright());
        let song = self.kind == "Audio" || self.media_type == "Audio";
        let poster = match what {
            // Its own picture is a still.
            What::Episode => of_series(),
            What::Season => Some(self.primary(base, size)).filter(|p| !p.is_empty()).unwrap_or_else(of_series),
            _ if song => Some(picture(base, &self.album_id, "Primary", &self.album_primary_image_tag, size.upright())).filter(|p| !p.is_empty()).unwrap_or_else(|| self.primary(base, size)),
            _ => self.primary(base, size),
        };
        // How much of a series or season was seen comes as a share of it, and as the number of what is left.
        let (left, share) = (self.user_data.unplayed_item_count, self.user_data.played_percentage / 100.0);
        let episodes = match what {
            What::Season if self.child_count > 0 => self.child_count,
            What::Season | What::Series if share > 0.0 && share < 1.0 => (left as f64 / (1.0 - share)).round() as usize,
            _ => left,
        };
        Title {
            id: self.id.clone(),
            what,
            name: self.name.clone(),
            year: self.production_year,
            minutes: (self.run_time_ticks as f64 / TICKS / 60.0).round() as i64,
            rating: self.community_rating,
            certificate: self.official_rating.clone(),
            genres: self.genres.clone(),
            plot: self.overview.clone(),
            poster,
            still: if what == What::Episode { picture(base, &self.id, "Primary", self.image_tags.get("Primary").map_or("", String::as_str), size.wide()) } else { String::new() },
            backdrop: self.backdrop(base, size),
            series: if song { shelf::words::dotted(&[self.artists.join(", "), self.album.clone()]) } else { self.series_name.clone() },
            series_id: if is_part { self.series_id.clone() } else { String::new() },
            season: match what {
                What::Season => self.index_number,
                What::Episode => self.parent_index_number,
                _ => None,
            },
            episode: self.index_number.filter(|_| what == What::Episode),
            position: self.user_data.playback_position_ticks as f64 / TICKS,
            length: self.run_time_ticks as f64 / TICKS,
            watched: self.user_data.played,
            episodes,
            unwatched: left,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const BASE: &str = "http://jf";

    fn title(v: serde_json::Value) -> Title {
        serde_json::from_value::<Item>(v).unwrap().title(BASE, Size::Wall)
    }

    #[test]
    fn a_film_with_its_pictures_and_where_it_was_left() {
        let t = title(json!({
            "Id": "m1", "Name": "Arrival", "Type": "Movie", "ProductionYear": 2016, "RunTimeTicks": 69_600_000_000_i64, "CommunityRating": 7.9, "OfficialRating": "PG-13",
            "Genres": ["Drama"], "ImageTags": { "Primary": "t1" }, "BackdropImageTags": ["b1", "b2"], "UserData": { "PlaybackPositionTicks": 6_960_000_000_i64, "Played": false }, "Overview": null
        }));
        assert_eq!((t.what, t.year, t.minutes, t.length, t.position, t.certificate.as_str()), (What::Film, 2016, 116, 6960.0, 696.0, "PG-13"));
        assert_eq!(t.poster, "http://jf/Items/m1/Images/Primary?MaxHeight=300&Quality=90&Tag=t1");
        assert_eq!(t.backdrop, "http://jf/Items/m1/Images/Backdrop/0?MaxWidth=680&Quality=90&Tag=b1");
    }

    #[test]
    fn an_episode_has_its_series_poster_and_a_still_of_its_own() {
        let t = title(json!({ "Id": "e1", "Name": "Pilot", "Type": "Episode", "SeriesName": "Lost", "SeriesId": "s1", "IndexNumber": 1, "ParentIndexNumber": 2, "ImageTags": { "Primary": "still" }, "SeriesPrimaryImageTag": "st", "ParentBackdropItemId": "s1", "ParentBackdropImageTags": ["pb"] }));
        assert_eq!((t.what, t.season, t.episode, t.series.as_str(), t.series_id.as_str()), (What::Episode, Some(2), Some(1), "Lost", "s1"));
        assert!(t.poster.starts_with("http://jf/Items/s1/Images/Primary") && t.still.starts_with("http://jf/Items/e1/Images/Primary") && t.backdrop.starts_with("http://jf/Items/s1/Images/Backdrop/0"));
    }

    #[test]
    fn how_much_of_a_series_was_seen_comes_as_a_share_of_it() {
        let series = |data: serde_json::Value| title(json!({ "Id": "s", "Type": "Series", "UserData": data }));
        let some = series(json!({ "UnplayedItemCount": 3, "PlayedPercentage": 75.0 }));
        assert_eq!((some.episodes, some.unwatched), (12, 3));
        assert_eq!((series(json!({ "UnplayedItemCount": 10 })).episodes, series(json!({ "Played": true, "PlayedPercentage": 100.0 })).unwatched), (10, 0));
        let season = title(json!({ "Id": "x", "Type": "Season", "IndexNumber": 2, "ChildCount": 10, "SeriesId": "s", "UserData": { "UnplayedItemCount": 4 } }));
        assert_eq!((season.season, season.episodes, season.unwatched), (Some(2), 10, 4));
    }

    #[test]
    fn a_song_says_who_plays_it_and_off_what() {
        let t = title(json!({ "Id": "a", "Name": "Blue in Green", "Type": "Audio", "MediaType": "Audio", "Artists": ["Miles Davis"], "Album": "Kind of Blue", "AlbumId": "al", "AlbumPrimaryImageTag": "c" }));
        assert_eq!(t.playing(), ("Blue in Green".into(), "Miles Davis · Kind of Blue".into()));
        assert!(t.poster.starts_with("http://jf/Items/al/Images/Primary"));
    }
}
