//! Small helpers for formats made of text.

use crate::Error;

/// Bytes as text. Old files are not always UTF-8.
pub(crate) fn decode(data: &[u8]) -> std::borrow::Cow<'_, str> {
    let data = data.strip_prefix(b"\xef\xbb\xbf").unwrap_or(data);
    String::from_utf8_lossy(data)
}

pub(crate) fn float(word: &str) -> Result<f32, Error> {
    word.parse().map_err(|_| Error::damaged(format!("{word:?} is not a number")))
}

/// Takes `N` numbers from the start.
pub(crate) fn floats<'a, const N: usize>(
    words: &mut impl Iterator<Item = &'a str>,
) -> Result<[f32; N], Error> {
    let mut out = [0.0; N];
    for v in &mut out {
        *v = float(words.next().ok_or_else(|| Error::damaged("a number is missing"))?)?;
    }
    Ok(out)
}

/// A name without spaces and other signs, for formats that cannot have them.
pub(crate) fn plain(name: &str) -> String {
    let name: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || "_-.".contains(c) { c } else { '_' })
        .collect();
    if name.is_empty() { "_".to_owned() } else { name }
}

/// Names that differ from each other.
#[derive(Default)]
pub(crate) struct Names(std::collections::HashSet<String>);

impl Names {
    pub fn free(&mut self, name: String) -> String {
        let mut new = name.clone();
        let mut i = 2;
        while !self.0.insert(new.clone()) {
            new = format!("{name}_{i}");
            i += 1;
        }
        new
    }
}
