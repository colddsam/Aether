//! The description of an Android app: in the binary form that phones read, and in the one that app
//! bundles have.

use super::proto::Message;

/// Resource ids of Android's attributes. Phones look for these, not for the names.
const ATTRIBUTES: [(&str, u32); 17] = [
    ("theme", 0x0101_0000),
    ("label", 0x0101_0001),
    ("name", 0x0101_0003),
    ("hasCode", 0x0101_000c),
    ("exported", 0x0101_0010),
    ("screenOrientation", 0x0101_001e),
    ("configChanges", 0x0101_001f),
    ("value", 0x0101_0024),
    ("minSdkVersion", 0x0101_020c),
    ("versionCode", 0x0101_021b),
    ("versionName", 0x0101_021c),
    ("targetSdkVersion", 0x0101_0270),
    ("extractNativeLibs", 0x0101_04ea),
    ("appCategory", 0x0101_0545),
    ("compileSdkVersion", 0x0101_0572),
    ("compileSdkVersionCodename", 0x0101_0573),
    // Not Android's: the only name without an id, so it has to come last.
    ("package", 0),
];
const ANDROID: &str = "http://schemas.android.com/apk/res/android";
const NOTHING: u32 = u32::MAX;

const FULLSCREEN: (u32, &str) =
    (0x0103_012a, "android:style/Theme.DeviceDefault.NoActionBar.Fullscreen");
const SENSOR_LANDSCAPE: u32 = 6;
/// The game handles all of these itself, so that Android does not start it again.
const CONFIG_CHANGES: u32 = 0x4000_3ff4;
const CATEGORY_GAME: u32 = 0;

enum Value<'a> {
    Text(&'a str),
    Number(u32),
    Flags(u32),
    Flag(bool),
    /// Its id and its name.
    Resource(u32, &'a str),
}
use Value::{Flag, Flags, Number, Resource, Text};

struct Element<'a> {
    name: &'a str,
    attributes: Vec<(&'a str, Value<'a>)>,
    children: Vec<Element<'a>>,
}

fn element<'a>(
    name: &'a str,
    attributes: impl IntoIterator<Item = (&'a str, Value<'a>)>,
    children: impl IntoIterator<Item = Element<'a>>,
) -> Element<'a> {
    Element {
        name,
        attributes: attributes.into_iter().collect(),
        children: children.into_iter().collect(),
    }
}

/// What differs between apps.
pub struct App<'a> {
    pub title: &'a str,
    pub id: &'a str,
    pub version: &'a str,
    pub version_code: u32,
    pub oldest_api: u32,
    pub api: u32,
}

/// For an app that phones can install.
pub fn binary(app: &App<'_>) -> Vec<u8> {
    encode(&manifest(app))
}

/// For an app bundle: an `XmlNode` of aapt2's `Resources.proto`.
pub fn protocol_buffer(app: &App<'_>) -> Vec<u8> {
    node(&manifest(app), true)
}

fn manifest<'a>(app: &App<'a>) -> Element<'a> {
    let named = |tag, name| element(tag, [("name", Text(name))], []);
    let activity = element(
        "activity",
        [
            ("name", Text("android.app.NativeActivity")),
            ("exported", Flag(true)),
            ("screenOrientation", Number(SENSOR_LANDSCAPE)),
            ("configChanges", Flags(CONFIG_CHANGES)),
        ],
        [
            element(
                "meta-data",
                [("name", Text("android.app.lib_name")), ("value", Text("aether_player"))],
                [],
            ),
            element(
                "intent-filter",
                [],
                [
                    named("action", "android.intent.action.MAIN"),
                    named("category", "android.intent.category.LAUNCHER"),
                ],
            ),
        ],
    );
    let application = element(
        "application",
        [
            ("theme", Resource(FULLSCREEN.0, FULLSCREEN.1)),
            ("label", Text(app.title)),
            ("hasCode", Flag(false)),
            ("extractNativeLibs", Flag(false)),
            ("appCategory", Number(CATEGORY_GAME)),
        ],
        [activity],
    );
    let versions = element(
        "uses-sdk",
        [("minSdkVersion", Number(app.oldest_api)), ("targetSdkVersion", Number(app.api))],
        [],
    );
    element(
        "manifest",
        [
            ("versionCode", Number(app.version_code)),
            ("versionName", Text(app.version)),
            ("compileSdkVersion", Number(app.api)),
            ("package", Text(app.id)),
        ],
        [versions, application],
    )
}

fn node(element: &Element<'_>, is_root: bool) -> Vec<u8> {
    let mut inner = Message::default();
    if is_root {
        inner = inner.message(1, Message::default().text(1, "android").text(2, ANDROID));
    }
    inner = inner.text(3, element.name);
    for (name, value) in &element.attributes {
        let id = ATTRIBUTES.iter().find(|a| a.0 == *name).map_or(0, |a| a.1);
        let mut attribute = Message::default();
        if id != 0 {
            attribute = attribute.text(1, ANDROID);
        }
        attribute = attribute.text(2, name);
        // The text that the manifest would contain, and what it means.
        let primitive = |field, value: u32| {
            let value = Message::default().number(field, value.into());
            Some(Message::default().message(7, value))
        };
        let (text, meaning) = match value {
            Text(text) => ((*text).to_owned(), None),
            Number(number) => (number.to_string(), primitive(6, *number)),
            Flags(flags) => (format!("{flags:#x}"), primitive(7, *flags)),
            Flag(flag) => (flag.to_string(), primitive(8, (*flag).into())),
            Resource(id, name) => {
                let reference = Message::default().number(2, (*id).into()).text(3, name);
                (format!("@{name}"), Some(Message::default().message(1, reference)))
            }
        };
        attribute = attribute.text(3, &text);
        if id != 0 {
            attribute = attribute.number(5, id.into());
        }
        if let Some(meaning) = meaning {
            attribute = attribute.message(6, meaning);
        }
        inner = inner.message(4, attribute);
    }
    for child in &element.children {
        inner = inner.bytes(5, &node(child, false));
    }
    Message::default().message(1, inner).finish()
}

fn put(out: &mut Vec<u8>, numbers: &[u32]) {
    numbers.iter().for_each(|n| out.extend(n.to_le_bytes()));
}

/// Starts with its kind, the length of its head and its own length.
fn chunk(kind: u16, head: &[u8], body: &[u8]) -> Vec<u8> {
    let mut out = kind.to_le_bytes().to_vec();
    out.extend((8 + head.len() as u16).to_le_bytes());
    put(&mut out, &[(8 + head.len() + body.len()) as u32]);
    out.extend(head);
    out.extend(body);
    out
}

/// Texts are stored once and referred to by number. The names of attributes come first, because
/// the list of resource ids has the same order.
struct Texts<'a>(Vec<&'a str>);

impl<'a> Texts<'a> {
    fn number(&mut self, text: &'a str) -> u32 {
        let known = self.0.iter().position(|t| *t == text);
        known.unwrap_or_else(|| {
            self.0.push(text);
            self.0.len() - 1
        }) as u32
    }

    fn encode(&self) -> Vec<u8> {
        let (mut places, mut data) = (Vec::new(), Vec::new());
        for text in &self.0 {
            put(&mut places, &[data.len() as u32]);
            let units: Vec<u16> = text.encode_utf16().collect();
            // Titles are far shorter than what needs a second number for the length.
            data.extend((units.len() as u16 & 0x7fff).to_le_bytes());
            units.iter().take(0x7fff).chain([&0]).for_each(|u| data.extend(u.to_le_bytes()));
        }
        data.resize(data.len().next_multiple_of(4), 0);
        let mut head = Vec::new();
        // No styles, and texts in UTF-16.
        put(&mut head, &[self.0.len() as u32, 0, 0, 28 + places.len() as u32, 0]);
        chunk(0x0001, &head, &[places, data].concat())
    }
}

fn encode(root: &Element<'_>) -> Vec<u8> {
    let mut texts = Texts(ATTRIBUTES.iter().map(|a| a.0).collect());
    // Every part of the tree has a line number and a comment, which nobody needs.
    let mut place = Vec::new();
    put(&mut place, &[1, NOTHING]);
    let mut namespace = Vec::new();
    put(&mut namespace, &[texts.number("android"), texts.number(ANDROID)]);

    let mut tree = chunk(0x0100, &place, &namespace);
    write(root, &mut texts, &place, &mut tree);
    tree.extend(chunk(0x0101, &place, &namespace));

    let mut ids = Vec::new();
    ATTRIBUTES.iter().filter(|a| a.1 != 0).for_each(|a| put(&mut ids, &[a.1]));
    chunk(0x0003, &[], &[texts.encode(), chunk(0x0180, &[], &ids), tree].concat())
}

fn write<'a>(element: &Element<'a>, texts: &mut Texts<'a>, place: &[u8], out: &mut Vec<u8>) {
    let id = |name: &str| ATTRIBUTES.iter().find(|a| a.0 == name).map_or(0, |a| a.1);
    // Phones expect them in the order of their ids, and those without one at the end.
    let mut attributes: Vec<_> = element.attributes.iter().collect();
    attributes.sort_by_key(|(name, _)| id(name).wrapping_sub(1));

    let name = [NOTHING, texts.number(element.name)];
    let mut body = Vec::new();
    put(&mut body, &name);
    // Where the attributes start, how long each is and how many there are.
    for number in [20u16, 20, attributes.len() as u16, 0, 0, 0] {
        body.extend(number.to_le_bytes());
    }
    for (name, value) in attributes {
        let namespace = if id(name) == 0 { NOTHING } else { texts.number(ANDROID) };
        let (raw, kind, data) = match value {
            Text(text) => (texts.number(text), 0x03, texts.number(text)),
            Number(number) => (NOTHING, 0x10, *number),
            Flags(flags) => (NOTHING, 0x11, *flags),
            Flag(flag) => (NOTHING, 0x12, if *flag { u32::MAX } else { 0 }),
            Resource(id, _) => (NOTHING, 0x01, *id),
        };
        put(&mut body, &[namespace, texts.number(name), raw, 8 | kind << 24, data]);
    }
    out.extend(chunk(0x0102, place, &body));
    for child in &element.children {
        write(child, texts, place, out);
    }
    let mut end = Vec::new();
    put(&mut end, &name);
    out.extend(chunk(0x0103, place, &end));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_manifest_is_well_formed() {
        let ids: Vec<_> = ATTRIBUTES.iter().map(|a| a.1).filter(|&id| id != 0).collect();
        assert!(ids.is_sorted());
        let app = App {
            title: "Münzjagd",
            id: "com.example.coins",
            version: "1.2",
            version_code: 1_002_000,
            oldest_api: 26,
            api: 36,
        };
        let file = binary(&app);
        let number = |at: usize| u32::from_le_bytes(file[at..at + 4].try_into().unwrap()) as usize;
        assert_eq!((number(0), number(4)), (0x0008_0003, file.len()));
        // The parts fill the file exactly, and what is opened gets closed.
        let (mut at, mut depth, mut elements) = (8, 0, 0);
        while at < file.len() {
            match number(at) & 0xffff {
                0x0100 => depth += 1,
                0x0102 => (depth, elements) = (depth + 1, elements + 1),
                0x0101 | 0x0103 => depth -= 1,
                _ => {}
            }
            assert_eq!(number(at + 4) % 4, 0);
            at += number(at + 4);
        }
        assert_eq!((at, depth, elements), (file.len(), 0, 8));
        let title: Vec<u8> = "Münzjagd".encode_utf16().flat_map(u16::to_le_bytes).collect();
        assert!(file.windows(title.len()).any(|w| w == title));
    }
}
