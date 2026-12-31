//! The core's media players, as far as r3cui needs them: what plays on one that is in an activity. Each belongs to an integration
//! set up in the remote's own web configurator, which tells the core of it.

use crate::entities::{lenient, ChangeKind};
use crate::{messages, EntityId, LangMap, Request};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// The entity type of a media player.
const MEDIA_PLAYER: &str = "media_player";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PlayerState {
    Unavailable,
    Off,
    Standby,
    /// It is on, and does not say whether it plays.
    On,
    Playing,
    Paused,
    Buffering,
    /// `UNKNOWN`, or one the spec doesn't list.
    #[default]
    #[serde(other)]
    Unknown,
}

/// What a player tells of itself, or what has changed of that: then what is not there has not. What it takes back is empty.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct PlayerAttributes {
    #[serde(default, deserialize_with = "lenient")]
    pub state: Option<PlayerState>,
    #[serde(default, deserialize_with = "taken_back")]
    pub media_title: Option<String>,
    #[serde(default, deserialize_with = "taken_back")]
    pub media_artist: Option<String>,
    #[serde(default, deserialize_with = "taken_back")]
    pub media_album: Option<String>,
    /// Where the picture is, or the picture itself.
    #[serde(default, deserialize_with = "taken_back")]
    pub media_image_url: Option<String>,
    /// `MUSIC`, `GAME`, ...
    #[serde(default, deserialize_with = "taken_back")]
    pub media_type: Option<String>,
    /// Both in seconds.
    #[serde(default, deserialize_with = "seconds")]
    pub media_duration: Option<f64>,
    #[serde(default, deserialize_with = "seconds")]
    pub media_position: Option<f64>,
}

/// A text; one that is `null` or no text is empty, as it is there no more.
fn taken_back<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    Ok(Some(Value::deserialize(d)?.as_str().unwrap_or_default().to_string()))
}

fn seconds<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
    Ok(Some(Value::deserialize(d)?.as_f64().filter(|s| s.is_finite() && *s > 0.0).unwrap_or_default()))
}

impl PlayerAttributes {
    /// Takes in what has changed.
    pub fn update(&mut self, now: PlayerAttributes) {
        fn put<T>(old: &mut Option<T>, new: Option<T>) {
            if new.is_some() {
                *old = new;
            }
        }
        put(&mut self.state, now.state);
        put(&mut self.media_title, now.media_title);
        put(&mut self.media_artist, now.media_artist);
        put(&mut self.media_album, now.media_album);
        put(&mut self.media_image_url, now.media_image_url);
        put(&mut self.media_type, now.media_type);
        put(&mut self.media_duration, now.media_duration);
        put(&mut self.media_position, now.media_position);
    }
}

/// An entity as a player has it. One of another kind has no such attributes.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Player {
    #[serde(default)]
    pub entity_type: Option<String>,
    #[serde(default, deserialize_with = "lenient")]
    pub name: Option<LangMap>,
    /// What it can be told: `play_pause`, `seek`, ...
    #[serde(default, deserialize_with = "lenient")]
    pub features: Option<Vec<String>>,
    #[serde(default)]
    pub attributes: PlayerAttributes,
}

impl Player {
    pub fn is_one(&self) -> bool {
        self.entity_type.as_deref() == Some(MEDIA_PLAYER)
    }

    pub fn can(&self, what: &str) -> bool {
        self.features.iter().flatten().any(|f| f == what)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GetPlayer {
    pub entity_id: EntityId,
}

impl Request for GetPlayer {
    const MSG: &'static str = messages::GET_ENTITY;
    type Reply = Player;
}

/// The event `entity_change` of a player.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct PlayerChange {
    pub event_type: ChangeKind,
    pub entity_id: EntityId,
    #[serde(default)]
    pub new_state: Option<Player>,
}

impl PlayerChange {
    pub(crate) fn is_a_players(data: &Value) -> bool {
        data.get("entity_type").and_then(Value::as_str) == Some(MEDIA_PLAYER)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_player_keeps_what_a_change_does_not_name_and_drops_what_it_takes_back() {
        let of = |v: Value| serde_json::from_value::<PlayerAttributes>(v).unwrap();
        let mut a = of(json!({"state": "PLAYING", "media_title": "Astro", "media_image_url": "http://x/a.png", "media_duration": 200, "media_position": 3.5, "volume": 12}));
        a.update(of(json!({"media_position": 4})));
        assert_eq!((a.media_title.as_deref(), a.media_position, a.media_duration, a.state), (Some("Astro"), Some(4.0), Some(200.0), Some(PlayerState::Playing)));
        a.update(of(json!({"state": "DANCING", "media_title": null, "media_image_url": "", "media_duration": "long"})));
        assert_eq!((a.media_title.as_deref(), a.media_image_url.as_deref(), a.media_duration, a.state), (Some(""), Some(""), Some(0.0), Some(PlayerState::Unknown)));
    }

    #[test]
    fn only_a_media_player_is_one() {
        let of = |kind: &str| serde_json::from_value::<Player>(json!({"entity_type": kind, "features": ["on_off", "seek"], "attributes": {"state": "ON"}})).unwrap();
        assert!(of("media_player").is_one() && of("media_player").can("seek") && !of("media_player").can("play_pause") && !of("remote").is_one());
        assert!(serde_json::from_value::<Player>(json!({})).is_ok_and(|p| !p.is_one()));
    }
}
