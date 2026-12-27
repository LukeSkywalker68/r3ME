//! The receiver's web server, for what port 23 does not say well: which inputs there are and what the user calls them,
//! whose receiver it is, and the volume limit. Blocking: run off the async threads.

use crate::endpoint::Endpoint;
use crate::inputs::{self, Input};
use crate::state::Brand;
use roxmltree::{Document, Node};
use std::io::Read;
use std::time::Duration;

const DEVICE: &str = "/goform/Deviceinfo.xml";
const COMMAND: &str = "/goform/AppCommand.xml";
const PLAYER: &str = "/NetAudio/index.put.asp";
/// The cover of what the network player plays. The part after it keeps one track's from being taken for another's.
pub(crate) const COVER: &str = "/NetAudio/art.asp-jpg?";
const QUESTIONS: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<tx><cmd id="1">GetRenameSource</cmd><cmd id="1">GetDeletedSource</cmd><cmd id="1">GetAllZoneVolume</cmd></tx>"#;
const MAIN_ZONE: &str = "0";
/// `BrandCode` of a Marantz; Denon's is 0.
const MARANTZ: &str = "1";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const TIMEOUT: Duration = Duration::from_secs(5);
const MOST: u64 = 1 << 20;
/// The level that is 0 dB.
const ZERO_DB: f32 = 80.0;

/// What the web server told.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Found {
    /// The port it answers on.
    pub port: u16,
    pub brand: Brand,
    pub inputs: Vec<Input>,
    /// It also told the user's own names and what is hidden, not only which inputs there are.
    pub named: bool,
    /// Said, if at all, as the limit or that there is none.
    pub limit: Option<Option<i32>>,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().redirects(0).timeout_connect(CONNECT_TIMEOUT).timeout(TIMEOUT).build()
}

fn text(answer: Result<ureq::Response, ureq::Error>) -> Option<String> {
    let mut body = Vec::new();
    answer.ok().filter(|r| r.status() == 200)?.into_reader().take(MOST).read_to_end(&mut body).ok()?;
    Some(String::from_utf8_lossy(&body).into_owned())
}

/// Asks at each port in turn, up to the first that knows the receiver.
pub(crate) fn read(at: &Endpoint) -> Option<Found> {
    let agent = agent();
    at.web_ports.iter().find_map(|port| {
        let mut found = device(&text(agent.get(&at.page(*port, DEVICE)).call())?, *port)?;
        let told = agent.post(&at.page(*port, COMMAND)).set("Content-Type", "text/xml; charset=\"utf-8\"").send_string(QUESTIONS);
        if let Some(told) = text(told) {
            set_up(&told, &mut found);
        }
        found.inputs = inputs::tidy(found.inputs);
        Some(found)
    })
}

/// Skips to the next track or the one before, the way the receiver's own web page does.
pub(crate) fn skip(at: &Endpoint, port: u16, on: bool) -> Result<(), String> {
    let command = if on { "PutNetAudioCommand/CurDown" } else { "PutNetAudioCommand/CurUp" };
    let form = [("cmd0", command), ("cmd1", "aspMainZone_WebUpdateStatus/"), ("ZoneName", "MAIN ZONE")];
    agent().post(&at.page(port, PLAYER)).send_form(&form).map(drop).map_err(|e| e.to_string())
}

fn document(xml: &str) -> Option<Document<'_>> {
    Document::parse(xml.trim_start_matches(|c: char| c == '\u{feff}' || c.is_whitespace())).ok()
}

fn child<'a>(node: Node<'a, 'a>, name: &str) -> Option<&'a str> {
    node.children().find(|c| c.has_tag_name(name))?.text().map(str::trim).filter(|t| !t.is_empty())
}

fn all<'a>(node: Node<'a, 'a>, name: &'a str) -> impl Iterator<Item = Node<'a, 'a>> {
    node.descendants().filter(move |n| n.has_tag_name(name))
}

/// The receiver's description of itself: its brand, and the main zone's inputs by the names they came with.
fn device(xml: &str, port: u16) -> Option<Found> {
    let doc = document(xml)?;
    let root = doc.root_element();
    if !root.has_tag_name("Device_Info") {
        return None;
    }
    let brand = if child(root, "BrandCode") == Some(MARANTZ) { Brand::Marantz } else { Brand::Denon };
    let main = all(root, "DeviceZoneCapabilities").find(|z| all(*z, "Zone").any(|zone| child(zone, "No") == Some(MAIN_ZONE)));
    let sources = main.into_iter().flat_map(|zone| all(zone, "InputSource")).flat_map(|list| all(list, "Source"));
    let inputs = sources.filter_map(|s| {
        let func = child(s, "FuncName")?;
        Some(Input { code: inputs::code(func).to_string(), name: child(s, "DefaultName").unwrap_or(func).to_string(), used: true })
    });
    Some(Found { port, brand, inputs: inputs.collect(), named: false, limit: None })
}

/// What the user set up: the inputs' names, which are hidden, and how loud it may get.
fn set_up(xml: &str, found: &mut Found) {
    let Some(doc) = document(xml) else { return };
    let root = doc.root_element();
    for renamed in all(root, "functionrename").flat_map(|l| all(l, "list")) {
        let (Some(func), Some(name)) = (child(renamed, "name"), child(renamed, "rename")) else { continue };
        found.named = true;
        let code = inputs::code(func);
        match found.inputs.iter_mut().find(|i| i.code == code) {
            Some(input) => input.name = name.to_string(),
            None => found.inputs.push(Input { code: code.to_string(), name: name.to_string(), used: true }),
        }
    }
    for listed in all(root, "functiondelete").flat_map(|l| all(l, "list")) {
        let Some(func) = child(listed, "FuncName").or_else(|| child(listed, "name")) else { continue };
        found.named = true;
        if let Some(input) = found.inputs.iter_mut().find(|i| i.code == inputs::code(func)) {
            input.used = child(listed, "use") != Some("0");
        }
    }
    // In decibels, or `OFF`.
    found.limit = all(root, "zone1").find_map(|zone| child(zone, "limit")).map(|l| l.parse::<f32>().ok().map(|db| (ZERO_DB + db) as i32));
}

#[cfg(test)]
mod tests {
    use super::*;

    const ABOUT: &str = r#"
<?xml version="1.0" encoding="utf-8" ?>
<Device_Info><CommApiVers>0301</CommApiVers><BrandCode>1</BrandCode><ModelName>SR6012</ModelName><DeviceZones>2</DeviceZones>
<DeviceZoneCapabilities><Zone><No>0</No></Zone><InputSource><Control>1</Control><List>
<Source><FuncName>CBL/SAT</FuncName><DefaultName>CBL/SAT</DefaultName></Source>
<Source><FuncName>Media Player</FuncName><DefaultName>  Media Player</DefaultName></Source>
<Source><FuncName>AUX2</FuncName><DefaultName>8K</DefaultName></Source>
</List></InputSource></DeviceZoneCapabilities>
<DeviceZoneCapabilities><Zone><No>1</No></Zone><InputSource><List><Source><FuncName>SOURCE</FuncName><DefaultName>SOURCE</DefaultName></Source></List></InputSource></DeviceZoneCapabilities>
</Device_Info>"#;

    fn listed(found: &Found) -> Vec<(&str, &str, bool)> {
        found.inputs.iter().map(|i| (i.code.as_str(), i.name.as_str(), i.used)).collect()
    }

    #[test]
    fn a_receiver_says_whose_it_is_and_what_the_main_zone_has() {
        let found = device(ABOUT, 8080).unwrap();
        assert_eq!((found.brand, found.port, found.named), (Brand::Marantz, 8080, false));
        assert_eq!(listed(&found), [("SAT/CBL", "CBL/SAT", true), ("MPLAY", "Media Player", true), ("AUX2", "8K", true)], "not the other zone's");
        assert_eq!(device("<html><body>Not here</body></html>", 80), None);
        assert_eq!(device("nothing like it", 80), None);
    }

    #[test]
    fn the_users_names_hidden_inputs_and_limit_are_taken() {
        let mut found = device(ABOUT, 8080).unwrap();
        let answer = r#"<?xml version="1.0" encoding="utf-8" ?><rx>
<cmd><functionrename><list><name>Media Player</name><rename>Apple TV        </rename></list><list><name>NETWORK</name><rename>HEOS Music</rename></list></functionrename></cmd>
<cmd><functiondelete><list><name>CBL/SAT</name><FuncName>CBL/SAT</FuncName><use>0</use></list><list><name>AUX2</name><FuncName>AUX2</FuncName><use>1</use></list></functiondelete></cmd>
<cmd><zone1><volume>-42.5</volume><state>variable</state><limit>-10.0</limit></zone1><zone2><volume>-40</volume><limit>OFF</limit></zone2></cmd></rx>"#;
        set_up(answer, &mut found);
        assert_eq!(listed(&found), [("SAT/CBL", "CBL/SAT", false), ("MPLAY", "Apple TV", true), ("AUX2", "8K", true), ("NET", "HEOS Music", true)]);
        assert_eq!((found.named, found.limit), (true, Some(Some(70))));
        set_up("<rx><cmd><zone1><limit>OFF</limit></zone1></cmd></rx>", &mut found);
        assert_eq!(found.limit, Some(None), "it says that there is none");
    }

    #[test]
    fn an_answer_without_names_leaves_the_ones_it_came_with() {
        let mut found = device(ABOUT, 80).unwrap();
        set_up("<rx><error>2</error></rx>", &mut found);
        assert_eq!((found.named, found.limit, found.inputs.len()), (false, None, 3));
        set_up("<rx><cmd>", &mut found);
        assert!(!found.named);
    }
}
