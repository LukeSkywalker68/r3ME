//! Xtream's API, as providers and Dispatcharr speak it: what it answers, turned into channels and programmes.

use crate::guide::{Programme, Time};
use crate::Channel;
use base64::Engine as _;
use serde::{Deserialize, Deserializer};
use serde_json::Value;

/// Numbers come as numbers from some, and as text from others.
fn text<'de, D: Deserializer<'de>>(from: D) -> Result<String, D::Error> {
    Ok(match Value::deserialize(from)? {
        Value::String(s) => s,
        Value::Number(n) => n.to_string(),
        Value::Bool(yes) => i32::from(yes).to_string(),
        _ => String::new(),
    })
}

/// A list, as most servers send it; or numbered entries, as some do; or nothing at all where there is nothing in it.
#[derive(Debug)]
pub struct Many<T>(pub Vec<T>);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Many<T> {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct All<T>(std::marker::PhantomData<T>);
        impl<'de, T: Deserialize<'de>> serde::de::Visitor<'de> for All<T> {
            type Value = Many<T>;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a list")
            }

            fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut all: A) -> Result<Many<T>, A::Error> {
                let mut found = Vec::new();
                while let Some(one) = all.next_element()? {
                    found.push(one);
                }
                Ok(Many(found))
            }

            fn visit_map<A: serde::de::MapAccess<'de>>(self, mut all: A) -> Result<Many<T>, A::Error> {
                let mut found = Vec::new();
                while let Some((_, one)) = all.next_entry::<serde::de::IgnoredAny, T>()? {
                    found.push(one);
                }
                Ok(Many(found))
            }

            fn visit_unit<E>(self) -> Result<Many<T>, E> {
                Ok(Many(Vec::new()))
            }

            fn visit_bool<E>(self, _: bool) -> Result<Many<T>, E> {
                Ok(Many(Vec::new()))
            }
        }
        from.deserialize_any(All(std::marker::PhantomData))
    }
}

/// The login is not taken.
pub const WRONG: &str = "Wrong name or password";

#[derive(Debug, Default, Deserialize)]
pub struct Login {
    #[serde(default)]
    pub user_info: User,
}

#[derive(Debug, Default, Deserialize)]
pub struct User {
    #[serde(default, deserialize_with = "text")]
    pub auth: String,
    #[serde(default, deserialize_with = "text")]
    pub status: String,
}

impl Login {
    /// Why the server lets nobody in with this, in words for the user.
    pub fn refusal(&self) -> Option<&'static str> {
        let status = self.user_info.status.to_lowercase();
        match (self.user_info.auth.as_str(), status.as_str()) {
            // Not all say in so many words that one is let in.
            ("1" | "true", "active" | "trial" | "enabled" | "") | ("", "active" | "trial" | "enabled") => None,
            (_, "expired") => Some("The account has expired"),
            ("1" | "true", _) | (_, "banned" | "disabled") => Some("The account is not active"),
            _ => Some(WRONG),
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct Category {
    #[serde(default, deserialize_with = "text", rename = "category_id")]
    pub id: String,
    #[serde(default, deserialize_with = "text", rename = "category_name")]
    pub name: String,
}

#[derive(Debug, Default, Deserialize)]
pub struct Stream {
    #[serde(default, deserialize_with = "text")]
    name: String,
    #[serde(default, deserialize_with = "text")]
    stream_id: String,
    #[serde(default, deserialize_with = "text")]
    stream_icon: String,
    #[serde(default, deserialize_with = "text")]
    category_id: String,
}

impl Stream {
    /// Some send every channel, whichever group they are asked for.
    pub fn is_of(&self, category: &str) -> bool {
        category.is_empty() || self.category_id.is_empty() || self.category_id == category
    }

    pub fn category(&self) -> &str {
        &self.category_id
    }
}

impl From<Stream> for Channel {
    /// Its programmes are asked for by the stream.
    fn from(s: Stream) -> Self {
        Self { name: s.name.trim().into(), logo: s.stream_icon, guide: s.stream_id }
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct Listings {
    #[serde(default)]
    epg_listings: Vec<Listing>,
}

#[derive(Debug, Default, Deserialize)]
struct Listing {
    #[serde(default, deserialize_with = "text")]
    title: String,
    #[serde(default, deserialize_with = "text")]
    start_timestamp: String,
    #[serde(default, deserialize_with = "text")]
    stop_timestamp: String,
}

impl Listings {
    pub fn programmes(self) -> Vec<Programme> {
        let time = |t: &str| t.parse::<Time>().ok();
        // Titles are packed, though not by everybody. Some plain ones can be unpacked too, such as "Film", but not to words.
        let are_words = |t: &String| !t.chars().any(|c| c.is_control() && !c.is_whitespace());
        let title = |t: &str| base64::engine::general_purpose::STANDARD.decode(t).ok().and_then(|b| String::from_utf8(b).ok()).filter(are_words).unwrap_or_else(|| t.into());
        self.epg_listings.iter().filter_map(|l| Some(Programme { title: title(&l.title).trim().into(), from: time(&l.start_timestamp)?, to: time(&l.stop_timestamp)? })).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_says_why_it_was_refused() {
        let refusal = |json: &str| serde_json::from_str::<Login>(json).unwrap().refusal();
        assert_eq!(refusal(r#"{"user_info":{"auth":1,"status":"Active"}}"#), None);
        assert_eq!(refusal(r#"{"user_info":{"auth":"1","status":"Expired"}}"#), Some("The account has expired"));
        assert_eq!((refusal(r#"{"user_info":{"auth":0}}"#), refusal("{}")), (Some("Wrong name or password"), Some("Wrong name or password")));
    }

    #[test]
    fn channels_and_programmes_come_with_numbers_or_text() {
        let streams: Vec<Stream> = serde_json::from_str(r#"[{"num":3,"name":" One ","stream_id":77,"stream_icon":null},{"name":"Two","stream_id":"78","stream_icon":"http://x/2.png"}]"#).unwrap();
        let channels: Vec<Channel> = streams.into_iter().map(Channel::from).collect();
        assert_eq!(channels[0], Channel { name: "One".into(), logo: String::new(), guide: "77".into() });
        assert_eq!(channels[1].logo, "http://x/2.png");
        let listings: Listings = serde_json::from_str(r#"{"epg_listings":[{"title":"UmFpbiBNYW4=","start_timestamp":"100","stop_timestamp":200},{"title":"Plain, not packed","start_timestamp":200,"stop_timestamp":300},{"title":"Film","start_timestamp":300,"stop_timestamp":400},{"title":"x"}]}"#).unwrap();
        let titles: Vec<_> = listings.programmes().into_iter().map(|p| (p.title, p.from, p.to)).collect();
        assert_eq!(titles, [("Rain Man".into(), 100, 200), ("Plain, not packed".to_string(), 200, 300), ("Film".into(), 300, 400)]);
    }
}
