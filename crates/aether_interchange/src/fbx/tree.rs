//! The tree of named elements that FBX files are made of, as binary or text.

use std::io::{Read, Write};

use flate2::Compression;
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;

use crate::Error;
use crate::text::decode;

pub(super) const MAGIC: &[u8] = b"Kaydara FBX Binary  \0\x1a\0";
const MAX_DEPTH: usize = 64;
/// Bytes that a list may take once it is unpacked.
const MAX_LIST: usize = 1 << 30;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Value {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
    Raw(Vec<u8>),
    Ints(Vec<i64>),
    Floats(Vec<f64>),
    /// Written as 32 bits, as most readers want numbers of points.
    Shorts(Vec<i32>),
    Singles(Vec<f32>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(super) struct Element {
    pub name: String,
    pub values: Vec<Value>,
    pub children: Vec<Element>,
}

impl Element {
    pub fn new(name: &str, values: Vec<Value>) -> Self {
        Self { name: name.to_owned(), values, children: Vec::new() }
    }
    pub fn with(mut self, children: impl IntoIterator<Item = Element>) -> Self {
        self.children.extend(children);
        self
    }
    pub fn child(&self, name: &str) -> Option<&Element> {
        self.children.iter().find(|c| c.name == name)
    }
    pub fn all<'a>(&'a self, name: &'a str) -> impl Iterator<Item = &'a Element> {
        self.children.iter().filter(move |c| c.name == name)
    }
    pub fn int(&self, i: usize) -> Option<i64> {
        match self.values.get(i)? {
            Value::Int(v) => Some(*v),
            Value::Float(v) => Some(*v as i64),
            Value::Bool(v) => Some(i64::from(*v)),
            _ => None,
        }
    }
    pub fn float(&self, i: usize) -> Option<f64> {
        match self.values.get(i)? {
            Value::Int(v) => Some(*v as f64),
            Value::Float(v) => Some(*v),
            Value::Bool(v) => Some(f64::from(u8::from(*v))),
            _ => None,
        }
    }
    pub fn text(&self, i: usize) -> Option<&str> {
        match self.values.get(i)? {
            Value::Text(v) => Some(v),
            _ => None,
        }
    }
    /// The numbers of a child, whether they are one list or many values.
    pub fn floats(&self, child: &str) -> Vec<f64> {
        let Some(child) = self.child(child) else { return Vec::new() };
        match child.values.first() {
            Some(Value::Floats(v)) => v.clone(),
            Some(Value::Ints(v)) => v.iter().map(|v| *v as f64).collect(),
            _ => (0..child.values.len()).filter_map(|i| child.float(i)).collect(),
        }
    }
    pub fn ints(&self, child: &str) -> Vec<i64> {
        let Some(child) = self.child(child) else { return Vec::new() };
        match child.values.first() {
            Some(Value::Ints(v)) => v.clone(),
            Some(Value::Floats(v)) => v.iter().map(|v| *v as i64).collect(),
            _ => (0..child.values.len()).filter_map(|i| child.int(i)).collect(),
        }
    }
}

pub(super) fn parse(data: &[u8]) -> Result<Element, Error> {
    if data.starts_with(MAGIC) {
        let mut reader = Binary { data, at: MAGIC.len(), is_wide: false };
        let version = reader.u32()?;
        if version < 7000 {
            return Err(too_old());
        }
        reader.is_wide = version >= 7500;
        let mut root = Element::default();
        while let Some(element) = reader.element(0)? {
            root.children.push(element);
        }
        return Ok(root);
    }
    let text = decode(data);
    if !text.contains("FBXHeaderExtension") {
        return Err(Error::damaged("it is not an FBX file"));
    }
    let mut words = Words { rest: &text };
    let mut root = Element::default();
    while let Some(element) = read_text(&mut words, 0)? {
        root.children.push(element);
    }
    let header = root.child("FBXHeaderExtension");
    let version = header.and_then(|h| h.child("FBXVersion")?.int(0));
    if version.is_some_and(|v| v < 7000) { Err(too_old()) } else { Ok(root) }
}

fn too_old() -> Error {
    Error::unsupported("the FBX file is older than version 7.0; save it as FBX 2011 or later")
}

struct Binary<'a> {
    data: &'a [u8],
    at: usize,
    is_wide: bool,
}

impl<'a> Binary<'a> {
    fn take(&mut self, count: usize) -> Result<&'a [u8], Error> {
        let end = self.at.checked_add(count);
        let part = end.and_then(|end| self.data.get(self.at..end));
        self.at += count.min(self.data.len());
        part.ok_or_else(|| Error::damaged("it is cut off"))
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }
    fn u32(&mut self) -> Result<u32, Error> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    fn offset(&mut self) -> Result<usize, Error> {
        if self.is_wide {
            usize::try_from(u64::from_le_bytes(self.array()?)).map_err(Error::damaged)
        } else {
            Ok(self.u32()? as usize)
        }
    }

    /// `None` at the end of a list.
    fn element(&mut self, depth: usize) -> Result<Option<Element>, Error> {
        if depth > MAX_DEPTH {
            return Err(Error::damaged("its elements are nested too deeply"));
        }
        let start = self.at;
        let (end, count, _) = (self.offset()?, self.offset()?, self.offset()?);
        let length = self.take(1)?[0];
        if end == 0 {
            return Ok(None);
        }
        if end <= start || end > self.data.len() {
            return Err(Error::damaged("an element ends in the wrong place"));
        }
        let name = String::from_utf8_lossy(self.take(length.into())?).into_owned();
        let mut element = Element { name, ..Element::default() };
        for _ in 0..count {
            element.values.push(self.value()?);
        }
        while self.at < end {
            match self.element(depth + 1)? {
                Some(child) => element.children.push(child),
                None => break,
            }
        }
        self.at = end;
        Ok(Some(element))
    }

    fn list(&mut self, size: usize) -> Result<Vec<u8>, Error> {
        let (count, encoding, length) = (self.u32()? as usize, self.u32()?, self.u32()? as usize);
        let bytes = count.checked_mul(size).filter(|&b| b <= MAX_LIST);
        let bytes = bytes.ok_or(Error::Limit("a list in the file is too long"))?;
        if encoding == 0 {
            return Ok(self.take(bytes)?.to_vec());
        }
        let mut out = Vec::new();
        ZlibDecoder::new(self.take(length)?)
            .take(bytes as u64)
            .read_to_end(&mut out)
            .map_err(Error::damaged)?;
        if out.len() == bytes { Ok(out) } else { Err(Error::damaged("a list is cut off")) }
    }

    fn value(&mut self) -> Result<Value, Error> {
        fn numbers<const N: usize, T>(bytes: &[u8], read: fn([u8; N]) -> T) -> Vec<T> {
            bytes.as_chunks::<N>().0.iter().map(|b| read(*b)).collect()
        }
        Ok(match self.take(1)?[0] {
            b'Y' => Value::Int(i16::from_le_bytes(self.array()?).into()),
            b'C' | b'B' => Value::Bool(self.take(1)?[0] != 0),
            b'I' => Value::Int(i32::from_le_bytes(self.array()?).into()),
            b'L' => Value::Int(i64::from_le_bytes(self.array()?)),
            b'F' => Value::Float(f32::from_le_bytes(self.array()?).into()),
            b'D' => Value::Float(f64::from_le_bytes(self.array()?)),
            b'S' => {
                let length = self.u32()? as usize;
                Value::Text(String::from_utf8_lossy(self.take(length)?).into_owned())
            }
            b'R' => {
                let length = self.u32()? as usize;
                Value::Raw(self.take(length)?.to_vec())
            }
            b'f' => Value::Floats(numbers(&self.list(4)?, |b| f32::from_le_bytes(b).into())),
            b'd' => Value::Floats(numbers(&self.list(8)?, f64::from_le_bytes)),
            b'i' => Value::Ints(numbers(&self.list(4)?, |b| i32::from_le_bytes(b).into())),
            b'l' => Value::Ints(numbers(&self.list(8)?, i64::from_le_bytes)),
            b'b' | b'c' => Value::Ints(self.list(1)?.into_iter().map(i64::from).collect()),
            _ => return Err(Error::damaged("a value has an unknown type")),
        })
    }
}

struct Words<'a> {
    rest: &'a str,
}

#[derive(Debug, PartialEq)]
enum Word<'a> {
    Name(&'a str),
    Text(&'a str),
    Plain(&'a str),
    Sign(char),
}

impl<'a> Words<'a> {
    fn next(&mut self) -> Option<Word<'a>> {
        loop {
            self.rest = self.rest.trim_start();
            if !self.rest.starts_with(';') {
                break;
            }
            self.rest = self.rest.split_once('\n').map_or("", |(_, rest)| rest);
        }
        let first = self.rest.chars().next()?;
        if let '{' | '}' | ',' | '*' = first {
            self.rest = &self.rest[1..];
            return Some(Word::Sign(first));
        }
        if first == '"' {
            let (text, rest) = self.rest[1..].split_once('"')?;
            self.rest = rest;
            return Some(Word::Text(text));
        }
        let is_end = |c: char| c.is_whitespace() || matches!(c, '{' | '}' | ',' | ':');
        let end = self.rest.find(is_end).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        if let Some(rest) = rest.strip_prefix(':') {
            self.rest = rest;
            return Some(Word::Name(word));
        }
        self.rest = rest;
        Some(Word::Plain(word))
    }
    fn peek(&mut self) -> Option<Word<'a>> {
        let rest = self.rest;
        let word = self.next();
        self.rest = rest;
        word
    }
}

fn plain_value(word: &str) -> Value {
    if let Ok(v) = word.parse() {
        Value::Int(v)
    } else if let Ok(v) = word.parse() {
        Value::Float(v)
    } else {
        match word {
            "T" | "Y" => Value::Bool(true),
            "F" | "N" => Value::Bool(false),
            _ => Value::Text(word.to_owned()),
        }
    }
}

fn read_text(words: &mut Words<'_>, depth: usize) -> Result<Option<Element>, Error> {
    if depth > MAX_DEPTH {
        return Err(Error::damaged("its elements are nested too deeply"));
    }
    let name = match words.next() {
        None if depth == 0 => return Ok(None),
        Some(Word::Sign('}')) if depth > 0 => return Ok(None),
        Some(Word::Name(name)) => name,
        _ => return Err(Error::damaged("an element has no name")),
    };
    let mut element = Element::new(name, Vec::new());
    let mut is_list = false;
    loop {
        match words.peek() {
            Some(Word::Sign('*')) => {
                words.next();
                words.next();
                is_list = true;
            }
            Some(Word::Sign('{')) => {
                words.next();
                if is_list {
                    // The numbers of a list are in an element called `a`.
                    element.values = vec![read_list(words)?];
                } else {
                    while let Some(child) = read_text(words, depth + 1)? {
                        element.children.push(child);
                    }
                }
                return Ok(Some(element));
            }
            Some(Word::Sign(',')) => _ = words.next(),
            Some(Word::Plain(word)) => {
                words.next();
                element.values.push(plain_value(word));
            }
            Some(Word::Text(text)) => {
                words.next();
                // Text files put the class first: `Model::Cube`.
                let text = text.replace("&quot;", "\"");
                let text = match text.split_once("::") {
                    Some((class, name)) if element.values.len() == 1 => {
                        format!("{name}\0\x01{class}")
                    }
                    _ => text,
                };
                element.values.push(Value::Text(text));
            }
            _ => return Ok(Some(element)),
        }
    }
}

fn read_list(words: &mut Words<'_>) -> Result<Value, Error> {
    let (mut ints, mut floats) = (Vec::new(), Vec::new());
    loop {
        match words.next() {
            Some(Word::Name(_) | Word::Sign(',')) => {}
            Some(Word::Sign('}')) => break,
            Some(Word::Plain(word)) => {
                floats.push(word.parse().map_err(Error::damaged)?);
                ints.extend(word.parse::<i64>().ok());
            }
            _ => return Err(Error::damaged("a list does not end")),
        }
    }
    Ok(if ints.len() == floats.len() { Value::Ints(ints) } else { Value::Floats(floats) })
}

const VERSION: u32 = 7400;

/// Writes a binary file. These bytes, with a fixed time, are what readers check.
pub(super) fn write(elements: &[Element]) -> Result<Vec<u8>, Error> {
    let mut out = MAGIC.to_vec();
    out.extend(VERSION.to_le_bytes());
    for element in elements {
        write_element(element, &mut out)?;
    }
    out.extend([0; 13]);
    out.extend(b"\xfa\xbc\xab\x09\xd0\xc8\xd4\x66\xb1\x76\xfb\x83\x1c\xf7\x26\x7e\0\0\0\0");
    let padding = 16 - out.len() % 16;
    out.resize(out.len() + padding, 0);
    out.extend(VERSION.to_le_bytes());
    out.extend([0; 120]);
    out.extend(b"\xf8\x5a\x8c\x6a\xde\xf5\xd9\x7e\xec\xe9\x0c\xe3\x75\x8f\x29\x0b");
    Ok(out)
}

fn write_element(element: &Element, out: &mut Vec<u8>) -> Result<(), Error> {
    let size = |n: usize| {
        u32::try_from(n).map(u32::to_le_bytes).map_err(|_| Error::Limit("the file exceeds 4 GB"))
    };
    let start = out.len();
    out.extend([0; 12]);
    out.push(element.name.len() as u8);
    out.extend(element.name.as_bytes());
    let values = out.len();
    for value in &element.values {
        match value {
            Value::Bool(v) => out.extend([b'C', u8::from(*v)]),
            // Numbers of objects and times need all 64 bits; readers want the rest as 32.
            Value::Int(v) => match i32::try_from(*v) {
                Ok(v) if !LONG.contains(&element.name.as_str()) => {
                    out.push(b'I');
                    out.extend(v.to_le_bytes());
                }
                _ => {
                    out.push(b'L');
                    out.extend(v.to_le_bytes());
                }
            },
            Value::Float(v) => {
                out.push(b'D');
                out.extend(v.to_le_bytes());
            }
            Value::Text(v) => {
                out.push(b'S');
                out.extend(size(v.len())?);
                out.extend(v.as_bytes());
            }
            Value::Raw(v) => {
                out.push(b'R');
                out.extend(size(v.len())?);
                out.extend(v);
            }
            Value::Ints(v) => list(b'l', v.iter().map(|v| v.to_le_bytes()), out, size)?,
            Value::Floats(v) => list(b'd', v.iter().map(|v| v.to_le_bytes()), out, size)?,
            Value::Shorts(v) => list(b'i', v.iter().map(|v| v.to_le_bytes()), out, size)?,
            Value::Singles(v) => list(b'f', v.iter().map(|v| v.to_le_bytes()), out, size)?,
        }
    }
    let length = out.len() - values;
    for child in &element.children {
        write_element(child, out)?;
    }
    if !element.children.is_empty()
        || element.values.is_empty()
        || matches!(element.name.as_str(), "AnimationStack" | "AnimationLayer")
    {
        out.extend([0; 13]);
    }
    let end = out.len();
    out[start..start + 4].copy_from_slice(&size(end)?);
    out[start + 4..start + 8].copy_from_slice(&size(element.values.len())?);
    out[start + 8..start + 12].copy_from_slice(&size(length)?);
    Ok(())
}

/// Elements whose whole numbers have 64 bits.
const LONG: [&str; 16] = [
    "Node",
    "Pose",
    "C",
    "Model",
    "Geometry",
    "Material",
    "Texture",
    "Video",
    "Deformer",
    "NodeAttribute",
    "AnimationStack",
    "AnimationLayer",
    "AnimationCurveNode",
    "AnimationCurve",
    "Document",
    "RootNode",
];

fn list<const N: usize>(
    kind: u8,
    items: impl ExactSizeIterator<Item = [u8; N]>,
    out: &mut Vec<u8>,
    size: impl Fn(usize) -> Result<[u8; 4], Error>,
) -> Result<(), Error> {
    out.push(kind);
    out.extend(size(items.len())?);
    let bytes: Vec<u8> = items.flatten().collect();
    // Short lists do not get smaller.
    if bytes.len() <= 128 {
        out.extend([0; 4]);
        out.extend(size(bytes.len())?);
        out.extend(bytes);
        return Ok(());
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
    encoder.write_all(&bytes).map_err(Error::damaged)?;
    let packed = encoder.finish().map_err(Error::damaged)?;
    out.extend([1, 0, 0, 0]);
    out.extend(size(packed.len())?);
    out.extend(packed);
    Ok(())
}
