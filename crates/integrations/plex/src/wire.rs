//! Plex's values, as far as the remote reads them, and what they are on its screen. Everything may be left out.

use serde::{Deserialize, Deserializer};
use serde_json::Value;
use shelf::title::{Title, What};
use shelf::words::dotted;

/// A yes or no, which comes as one, as a number or as text.
fn yes<'de, D: Deserializer<'de>>(d: D) -> Result<bool, D::Error> {
    Ok(match Value::deserialize(d)? {
        Value::Bool(yes) => yes,
        Value::Number(n) => n.as_i64() == Some(1),
        Value::String(s) => s == "1" || s == "true",
        _ => false,
    })
}

/// Every answer of a server is in one of these.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Answer {
    #[serde(rename = "MediaContainer")]
    pub container: Container,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Container {
    pub size: usize,
    /// All there are, of which `metadata` is a part.
    pub total_size: usize,
    pub machine_identifier: String,
    #[serde(rename = "playQueueID")]
    pub play_queue_id: i64,
    pub token: String,
    #[serde(rename = "Metadata")]
    pub metadata: Vec<Item>,
    #[serde(rename = "Directory")]
    pub directory: Vec<Directory>,
    #[serde(rename = "Hub")]
    pub hub: Vec<Hub>,
    #[serde(rename = "Server")]
    pub server: Vec<Client>,
    #[serde(rename = "Account")]
    pub account: Vec<UserInfo>,
}

/// Somebody the server knows. Its owner is number 1 there, and anybody else has the number of their Plex account.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct UserInfo {
    pub id: Number,
    #[serde(alias = "name")]
    pub title: String,
}

/// A library, or a letter in one.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Directory {
    pub key: String,
    pub title: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub size: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Hub {
    pub hub_identifier: String,
    #[serde(rename = "Metadata")]
    pub metadata: Vec<Item>,
}

/// A player the server has found on its own network.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Client {
    pub name: String,
    pub address: String,
    pub machine_identifier: String,
    pub product: String,
    pub protocol_capabilities: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Tag {
    pub tag: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Item {
    pub rating_key: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub title: String,
    pub year: i32,
    /// This and `view_offset` are in thousandths of a second.
    pub duration: i64,
    pub view_offset: i64,
    pub view_count: i64,
    pub rating: f32,
    pub audience_rating: f32,
    pub content_rating: String,
    #[serde(rename = "Genre")]
    pub genre: Vec<Tag>,
    pub summary: String,
    pub thumb: String,
    pub art: String,
    pub index: Option<i64>,
    pub parent_rating_key: String,
    pub parent_title: String,
    pub parent_index: Option<i64>,
    pub parent_thumb: String,
    pub grandparent_rating_key: String,
    pub grandparent_title: String,
    pub grandparent_thumb: String,
    pub grandparent_art: String,
    pub leaf_count: usize,
    pub viewed_leaf_count: usize,
    #[serde(rename = "Media")]
    pub media: Vec<Media>,
    /// These three are of what plays: who, where to, and by which way.
    #[serde(rename = "User")]
    pub user: Option<UserInfo>,
    #[serde(rename = "Player")]
    pub player: Option<PlayerInfo>,
    #[serde(rename = "Session")]
    pub session: Option<SessionInfo>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct SessionInfo {
    /// "lan", "wan" or "cellular".
    pub location: String,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Media {
    pub selected: bool,
    #[serde(rename = "Part")]
    pub part: Vec<Part>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Part {
    #[serde(rename = "Stream")]
    pub stream: Vec<Stream>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Stream {
    pub id: Number,
    /// 1 video, 2 audio, 3 subtitles.
    pub stream_type: i64,
    pub selected: bool,
    pub codec: String,
    pub profile: String,
    pub channels: i64,
    pub language_code: String,
    pub language_tag: String,
    pub title: String,
    pub display_title: String,
    pub extended_display_title: String,
    pub forced: bool,
    pub hearing_impaired: bool,
}

/// What plays has its numbers as text.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Number {
    Is(i64),
    Text(String),
}

impl Default for Number {
    fn default() -> Self {
        Self::Is(0)
    }
}

impl Number {
    pub fn get(&self) -> i64 {
        match self {
            Self::Is(n) => *n,
            Self::Text(t) => t.parse().unwrap_or_default(),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlayerInfo {
    pub title: String,
    pub address: String,
    /// It is on the server's own network. The address of any other says nothing: every house has a 192.168.1.20.
    #[serde(deserialize_with = "yes")]
    pub local: bool,
    pub machine_identifier: String,
    pub product: String,
    pub platform: String,
    pub state: String,
}

/// A server or a player of the account, as plex.tv lists it.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Resource {
    pub name: String,
    pub provides: String,
    pub client_identifier: String,
    /// For requests to it.
    pub access_token: Option<String>,
    pub owned: bool,
    pub presence: bool,
    pub https_required: bool,
    pub connections: Vec<Connection>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Connection {
    pub address: String,
    pub port: u16,
    pub uri: String,
    pub local: bool,
    /// By way of Plex's own servers, which is slow.
    pub relay: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Pin {
    pub id: i64,
    pub code: String,
    pub expires_in: u64,
    pub auth_token: Option<String>,
}

/// One of a Plex Home, and what switching to them gives.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct HomeUser {
    pub id: i64,
    pub uuid: String,
    pub title: String,
    pub username: Option<String>,
    /// There is a PIN to it.
    #[serde(deserialize_with = "yes")]
    pub protected: bool,
    /// For requests to plex.tv.
    pub auth_token: Option<String>,
    /// It is the account the remote is signed in to.
    #[serde(skip)]
    pub own: bool,
}

impl HomeUser {
    pub fn name(&self) -> &str {
        if self.title.is_empty() { self.username.as_deref().unwrap_or_default() } else { &self.title }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Home {
    pub users: Vec<HomeUser>,
}

/// Where a picture goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Size {
    Wall,
    Stage,
}

/// Makes the address of one of the server's pictures, this wide and high.
pub trait Pictures {
    fn picture(&self, path: &str, width: u32, height: u32) -> String;
}

impl Item {
    pub fn title(&self, pictures: &impl Pictures, size: Size) -> Title {
        let what = match self.kind.as_str() {
            "movie" => What::Film,
            "show" => What::Series,
            "season" => What::Season,
            "episode" => What::Episode,
            _ => What::Other,
        };
        let first = |of: &[&str]| of.iter().find(|p| !p.is_empty()).map(|p| p.to_string()).unwrap_or_default();
        let is_song = self.kind == "track";
        let upright = match what {
            What::Episode => first(&[&self.grandparent_thumb, &self.parent_thumb]),
            What::Season => first(&[&self.thumb, &self.parent_thumb]),
            _ if is_song => first(&[&self.parent_thumb, &self.thumb, &self.grandparent_thumb]),
            _ => self.thumb.clone(),
        };
        let (high, wide) = match size {
            Size::Wall => ((204, 306), (680, 383)),
            Size::Stage => ((480, 720), (480, 270)),
        };
        let of_seconds = |ms: i64| ms as f64 / 1000.0;
        Title {
            id: self.rating_key.clone(),
            what,
            name: self.title.clone(),
            year: self.year,
            minutes: (of_seconds(self.duration) / 60.0).round() as i64,
            rating: if self.audience_rating > 0.0 { self.audience_rating } else { self.rating },
            certificate: self.content_rating.clone(),
            genres: self.genre.iter().map(|g| g.tag.clone()).collect(),
            plot: self.summary.clone(),
            // A cover is square: it is asked for as high as it is wide.
            poster: pictures.picture(&upright, if is_song { high.1 } else { high.0 }, high.1),
            still: if what == What::Episode { pictures.picture(&self.thumb, wide.0, wide.1) } else { String::new() },
            backdrop: pictures.picture(&first(&[&self.art, &self.grandparent_art]), wide.0, wide.1),
            series: match what {
                What::Season => self.parent_title.clone(),
                _ if is_song => dotted(&[self.grandparent_title.clone(), self.parent_title.clone()]),
                _ => self.grandparent_title.clone(),
            },
            series_id: match what {
                What::Season => self.parent_rating_key.clone(),
                What::Episode => self.grandparent_rating_key.clone(),
                _ => String::new(),
            },
            season: match what {
                What::Season => self.index,
                What::Episode => self.parent_index,
                _ => None,
            },
            episode: self.index.filter(|_| what == What::Episode),
            position: of_seconds(self.view_offset),
            length: of_seconds(self.duration),
            // One begun again after it was seen is not over.
            watched: self.view_count > 0 && self.view_offset == 0,
            episodes: self.leaf_count,
            unwatched: self.leaf_count.saturating_sub(self.viewed_leaf_count),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Plain;
    impl Pictures for Plain {
        fn picture(&self, path: &str, width: u32, height: u32) -> String {
            if path.is_empty() { String::new() } else { format!("{path} {width}x{height}") }
        }
    }

    fn title(v: serde_json::Value) -> Title {
        serde_json::from_value::<Item>(v).unwrap().title(&Plain, Size::Wall)
    }

    #[test]
    fn a_film_and_where_it_was_left() {
        let t = title(json!({ "ratingKey": "12", "type": "movie", "title": "Arrival", "year": 2016, "duration": 6_960_000, "viewOffset": 696_000, "viewCount": 1, "rating": 9.4, "audienceRating": 8.2, "contentRating": "PG-13", "Genre": [{ "tag": "Drama" }], "thumb": "/t", "art": "/a" }));
        assert_eq!((t.id.as_str(), t.what, t.minutes, t.position, t.length, t.rating), ("12", What::Film, 116, 696.0, 6960.0, 8.2));
        assert!(!t.watched, "it is being watched again");
        assert_eq!((t.poster.as_str(), t.backdrop.as_str(), t.genres[0].as_str()), ("/t 204x306", "/a 680x383", "Drama"));
    }

    #[test]
    fn an_episode_and_its_season_name_their_series() {
        let t = title(json!({ "ratingKey": "7", "type": "episode", "title": "Pilot", "grandparentTitle": "Lost", "grandparentRatingKey": "1", "grandparentThumb": "/show", "grandparentArt": "/art", "parentIndex": 2, "index": 4, "thumb": "/still" }));
        assert_eq!((t.series.as_str(), t.series_id.as_str(), t.season, t.episode), ("Lost", "1", Some(2), Some(4)));
        assert_eq!((t.poster.as_str(), t.still.as_str(), t.backdrop.as_str()), ("/show 204x306", "/still 680x383", "/art 680x383"));
        let s = title(json!({ "ratingKey": "2", "type": "season", "title": "Season 2", "index": 2, "parentTitle": "Lost", "parentRatingKey": "1", "leafCount": 24, "viewedLeafCount": 20 }));
        assert_eq!((s.series.as_str(), s.series_id.as_str(), s.season, s.episodes, s.unwatched), ("Lost", "1", Some(2), 24, 4));
    }

    #[test]
    fn a_session_says_who_and_whether_at_home_in_any_way() {
        let of = |local: serde_json::Value| serde_json::from_value::<Item>(json!({ "User": { "id": "1", "title": "ann" }, "Player": { "local": local }, "Session": { "location": "lan" } })).unwrap();
        for (local, is) in [(json!(true), true), (json!("1"), true), (json!(1), true), (json!(false), false), (json!("0"), false), (json!(null), false)] {
            assert_eq!(of(local.clone()).player.unwrap().local, is, "{local}");
        }
        let item = of(json!(true));
        assert_eq!((item.user.as_ref().unwrap().id.get(), item.user.unwrap().title.as_str(), item.session.unwrap().location.as_str()), (1, "ann", "lan"));
        assert_eq!(serde_json::from_value::<UserInfo>(json!({ "id": 7, "name": "bob" })).unwrap().title, "bob");
    }

    #[test]
    fn a_number_may_come_as_text() {
        let s: Stream = serde_json::from_value(json!({ "id": "1234", "streamType": 2 })).unwrap();
        assert_eq!((s.id.get(), serde_json::from_value::<Stream>(json!({ "id": 5 })).unwrap().id.get()), (1234, 5));
    }
}
