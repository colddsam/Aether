//! Google's terms for its Android tools, which only the user can agree to.

use std::path::{Path, PathBuf};

use crate::{SetupError, doing, download};

const REPOSITORY: &str = "https://dl.google.com/android/repository/repository2-3.xml";
const SYSTEMS: &str = "https://dl.google.com/android/repository/sys-img/google_apis/sys-img2-3.xml";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Licence {
    pub id: &'static str,
    pub text: String,
}

/// Those that this computer's packages have, with the list that contains the text.
const NEEDED: &[(&str, &str)] = if cfg!(target_arch = "aarch64") {
    &[("android-sdk-license", REPOSITORY), ("android-sdk-arm-dbt-license", SYSTEMS)]
} else {
    &[("android-sdk-license", REPOSITORY)]
};

fn record(sdk: &Path, id: &str) -> PathBuf {
    sdk.join("licenses").join(id)
}

pub(crate) fn are_accepted(sdk: &Path) -> bool {
    NEEDED.iter().all(|(id, _)| record(sdk, id).is_file())
}

/// Asks Google for the texts.
pub(crate) fn load() -> Result<Vec<Licence>, SetupError> {
    let find = |&(id, url): &(&'static str, &str)| {
        let missing = || SetupError::Failed(format!("Google's licence {id} was not found"));
        let text = find(&download::text(url)?, id).ok_or_else(missing)?;
        Ok(Licence { id, text })
    };
    NEEDED.iter().map(find).collect()
}

/// Remembers it in the way that Google's own tools do: by the checksum of the text.
pub(crate) fn accept(sdk: &Path, licences: &[Licence]) -> Result<(), SetupError> {
    use sha1::{Digest, Sha1};
    let write = || {
        std::fs::create_dir_all(sdk.join("licenses"))?;
        licences.iter().try_for_each(|licence| {
            let sum = Sha1::digest(&licence.text);
            let sum: String = sum.iter().map(|b| format!("{b:02x}")).collect();
            std::fs::write(record(sdk, licence.id), format!("\n{sum}"))
        })
    };
    write().map_err(doing("The licence cannot be recorded"))
}

fn find(list: &str, id: &str) -> Option<String> {
    let (_, rest) = list.split_once(&format!("<license id=\"{id}\""))?;
    let (text, _) = rest.split_once('>')?.1.split_once("</license>")?;
    let mut text = text.trim().to_owned();
    for (code, sign) in
        [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")]
    {
        text = text.replace(code, sign);
    }
    (!text.is_empty()).then(|| tidy(&text))
}

/// Google's tools do the same before they compute the checksum: line breaks inside a paragraph
/// and spaces after other ones do not count.
fn tidy(text: &str) -> String {
    let mut single = String::with_capacity(text.len());
    for c in text.chars() {
        if !(matches!(c, ' ' | '\t') && single.ends_with(char::is_whitespace)) {
            single.push(c);
        }
    }
    let signs: Vec<char> = single.chars().collect();
    let is_break = |i: Option<usize>| i.and_then(|i| signs.get(i)) == Some(&'\n');
    let join = |(i, &c): (usize, &char)| {
        let is_alone = c == '\n' && !is_break(i.checked_sub(1)) && !is_break(Some(i + 1));
        if is_alone { ' ' } else { c }
    };
    signs.iter().enumerate().map(join).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn licences_are_found_and_remembered() {
        let list = "<x><license id=\"a\" type=\"text\">A &amp;lt; &quot;b&quot;\n</license>\
                    <license id=\"c\" type=\"text\">C</license></x>";
        assert_eq!(find(list, "a").unwrap(), "A &lt; \"b\"");
        assert_eq!(find(list, "c").unwrap(), "C");
        assert_eq!(find(list, "d"), None);
        assert_eq!(tidy("1. A\n  b  c\n\n  2. D"), "1. A b c\n\n2. D");

        let sdk = std::env::temp_dir().join(format!("aether-licence-{}", std::process::id()));
        assert!(!are_accepted(&sdk));
        let all: Vec<_> =
            NEEDED.iter().map(|&(id, _)| Licence { id, text: "abc".to_owned() }).collect();
        accept(&sdk, &all).unwrap();
        assert!(are_accepted(&sdk));
        let record = std::fs::read_to_string(record(&sdk, "android-sdk-license")).unwrap();
        assert_eq!(record.trim(), "a9993e364706816aba3e25717850c26c9cd0d89d");
        std::fs::remove_dir_all(sdk).unwrap();
    }
}
