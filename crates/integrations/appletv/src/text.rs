//! The text field that has the focus on the TV, and typing into it: what the TV archives of the field, and the operations it
//! takes, in the form pyatv has them (`plist_payloads/rti_text_operations.py`, `keyed_archiver.py`).

use crate::playing::resolve;
use crate::plist::{decode, encode, Plist};

/// What a field is, as far as the TV says.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Field {
    /// Tells it from all others: `TextField::next_id`.
    pub id: u32,
    /// The TV's own number for the keyboard that is up for it.
    pub(crate) session: Vec<u8>,
    pub text: String,
    /// The app it is in, by its name there.
    pub app: String,
    pub is_search: bool,
}

/// The text may be a password.
impl std::fmt::Debug for Field {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Field").field("id", &self.id).field("app", &self.app).field("is_search", &self.is_search).finish_non_exhaustive()
    }
}

/// Apple's own search app, and how the field of that is set up. What the bits stand for is not known: a field that has all of
/// them the same is one to search with, and of any other nobody can tell that it is no password.
const SEARCH_APP: &str = "com.apple.TVSearch";
const SEARCH_TRAITS: i64 = 0x5410_1A86;

/// Reads what the TV says of the field, without its `id`.
pub(crate) fn read(archive: &[u8]) -> Option<Field> {
    let archive = decode(archive).ok()?;
    let objects = archive.get("$objects")?.as_array()?;
    let at = |path: &[&str]| path.iter().try_fold(archive.get("$top")?, |at, key| resolve(objects, at.get(key)?));
    let word = |path: &[&str]| at(path).and_then(Plist::as_str).unwrap_or_default().to_string();
    let traits = at(&["documentTraits", "tiTraits", "flags"]).and_then(Plist::as_i64);
    tracing::debug!("appletv: a text field in {:?}, {:x?}", word(&["documentTraits", "bId"]), traits);
    Some(Field {
        id: 0,
        session: at(&["sessionUUID"])?.as_data()?.to_vec(),
        text: word(&["documentState", "docSt", "contextBeforeInput"]),
        app: word(&["documentTraits", "locApp"]),
        is_search: word(&["documentTraits", "bId"]) == SEARCH_APP || traits == Some(SEARCH_TRAITS),
    })
}

fn dict(pairs: impl IntoIterator<Item = (&'static str, Plist)>) -> Plist {
    Plist::Dict(pairs.into_iter().map(|(key, value)| (key.to_string(), value)).collect())
}

fn class(name: &str) -> Plist {
    let name = Plist::Str(name.into());
    dict([("$classname", name.clone()), ("$classes", Plist::Array(vec![name, Plist::Str("NSObject".into())]))])
}

/// An operation on the text of the field `session`: something typed (`insertionText`), or all of it made this (`textToAssert`).
fn operation(session: &[u8], typed: Option<&str>, asserted: Option<&str>) -> Vec<u8> {
    use Plist::{Int, Str, Uid};
    let typed = typed.map(|text| ("insertionText", Str(text.into())));
    let output = [("$class", Uid(3))].into_iter().chain(typed.is_some().then_some(("insertionText", Uid(7))));
    let operations = [("$class", Uid(6)), ("targetSessionUUID", Uid(4)), ("keyboardOutput", Uid(2))].into_iter().chain(asserted.is_some().then_some(("textToAssert", Uid(7))));
    let text = typed.map(|(_, text)| text).or(asserted.map(|text| Str(text.into())));
    let objects = [
        Str("$null".into()),
        dict(operations),
        dict(output),
        class("TIKeyboardOutput"),
        dict([("NS.uuidbytes", Plist::Data(session.to_vec())), ("$class", Uid(5))]),
        class("NSUUID"),
        class("RTITextOperations"),
    ];
    encode(&dict([
        ("$version", Int(100_000)),
        ("$archiver", Str("RTIKeyedArchiver".into())),
        ("$top", dict([("textOperations", Uid(1))])),
        ("$objects", Plist::Array(objects.into_iter().chain(text).collect())),
    ]))
}

pub(crate) fn insert(session: &[u8], text: &str) -> Vec<u8> {
    operation(session, Some(text), None)
}

pub(crate) fn clear(session: &[u8]) -> Vec<u8> {
    operation(session, None, Some(""))
}

/// The other side of these, for the fake TV: what it says of a field, and what it was told to do with one.
#[cfg(any(test, feature = "testing"))]
pub(crate) mod there {
    use super::*;

    pub(crate) fn archive(field: &Field, traits: i64) -> Vec<u8> {
        use Plist::{Data, Int, Str, Uid};
        let objects = vec![
            Str("$null".into()),
            dict([("docSt", Uid(2))]),
            dict([("contextBeforeInput", Uid(3))]),
            Str(field.text.clone()),
            dict([("bId", Uid(5)), ("locApp", Uid(6)), ("tiTraits", Uid(7))]),
            Str("com.fake.player".into()),
            Str(field.app.clone()),
            dict([("flags", Int(traits))]),
            Data(field.session.clone()),
        ];
        encode(&dict([("$version", Int(100_000)), ("$archiver", Str("NSKeyedArchiver".into())), ("$top", dict([("documentTraits", Uid(4)), ("sessionUUID", Uid(8)), ("documentState", Uid(1))])), ("$objects", Plist::Array(objects))]))
    }

    /// The field an operation is for, what it makes of all the text, and what it types after that.
    pub(crate) fn told(operation: &[u8]) -> Option<(Vec<u8>, Option<String>, Option<String>)> {
        let archive = decode(operation).ok()?;
        let objects = archive.get("$objects")?.as_array()?;
        let at = |path: &[&str]| path.iter().try_fold(archive.get("$top")?, |at, key| resolve(objects, at.get(key)?));
        let word = |path: &[&str]| at(path).and_then(Plist::as_str).map(String::from);
        Some((at(&["textOperations", "targetSessionUUID", "NS.uuidbytes"])?.as_data()?.to_vec(), word(&["textOperations", "textToAssert"]), word(&["textOperations", "keyboardOutput", "insertionText"])))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As an Apple TV sent it (pyatv issue 1716).
    const RECORDED: &[u8] = include_bytes!("../tests/vectors/text-field.bplist");

    #[test]
    fn what_a_tv_says_of_its_search_is_read() {
        let field = read(RECORDED).unwrap();
        assert_eq!((field.text.as_str(), field.app.as_str(), field.is_search, field.session.len()), ("Testeraaaa", "Search", true, 16));
        assert!(!format!("{field:?}").contains("Tester"), "not for a log");
        assert!(read(b"bplist00").is_none());
        let other = there::archive(&Field { text: "x".into(), session: vec![7; 16], ..Field::default() }, 0);
        assert!(!read(&other).unwrap().is_search);
    }

    /// `text-insert.bplist` and `text-clear.bplist` are what pyatv makes of the same.
    #[test]
    fn what_is_typed_says_the_same_as_pyatv_does() {
        let session: Vec<u8> = (1..=16).collect();
        for (ours, theirs) in [(insert(&session, "Amélie 2"), &include_bytes!("../tests/vectors/text-insert.bplist")[..]), (clear(&session), &include_bytes!("../tests/vectors/text-clear.bplist")[..])] {
            assert_eq!(unfolded(&ours), unfolded(theirs));
        }
    }

    /// The operations with every reference followed, and what is in them in one order.
    fn unfolded(archive: &[u8]) -> String {
        fn of(objects: &[Plist], value: &Plist) -> String {
            match value {
                Plist::Uid(index) => of(objects, &objects[*index as usize]),
                Plist::Dict(pairs) => {
                    let mut all: Vec<String> = pairs.iter().map(|(key, value)| format!("{key}: {}", of(objects, value))).collect();
                    all.sort();
                    format!("{{{}}}", all.join(", "))
                }
                other => format!("{other:?}"),
            }
        }
        let archive = decode(archive).unwrap();
        let objects = archive.get("$objects").and_then(Plist::as_array).unwrap();
        format!("{} {} {}", of(objects, archive.get("$top").unwrap()), of(objects, archive.get("$version").unwrap()), of(objects, archive.get("$archiver").unwrap()))
    }
}
