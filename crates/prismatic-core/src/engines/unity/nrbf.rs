//! Saves made with .NET's `BinaryFormatter`, as Unity games often do: the
//! format of Microsoft's MS-NRBF specification.
//!
//! An edit replaces the bytes of the edited value and leaves the rest of the
//! file as it is; nothing in the format depends on where a value is.

use crate::engines::utils::{MAX_DEPTH, TOO_DEEP};
use crate::error::{format_err, Result};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

/// The most values a save may have. A few bytes can stand for millions of
/// empty ones.
const MAX_VALUES: usize = 8_000_000;

const SHOWN_ELSEWHERE: &str = "<shown elsewhere>";

/// Whether `bytes` start as every `BinaryFormatter` file does: record 0, the
/// ids of the root object and the header, and version 1.0.
pub fn is_nrbf(bytes: &[u8]) -> bool {
    bytes.len() > 17 && bytes[0] == 0 && bytes[9..17] == [1, 0, 0, 0, 0, 0, 0, 0]
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Primitive {
    Bool,
    U8,
    Char,
    Decimal,
    F64,
    I16,
    I32,
    I64,
    I8,
    F32,
    /// Ticks of a duration or a date.
    Ticks,
    U16,
    U32,
    U64,
}

impl Primitive {
    fn of(code: u8) -> Result<Self> {
        Ok(match code {
            1 => Self::Bool,
            2 => Self::U8,
            3 => Self::Char,
            5 => Self::Decimal,
            6 => Self::F64,
            7 => Self::I16,
            8 => Self::I32,
            9 => Self::I64,
            10 => Self::I8,
            11 => Self::F32,
            12 | 13 => Self::Ticks,
            14 => Self::U16,
            15 => Self::U32,
            16 => Self::U64,
            _ => return Err(format_err!("it has an unknown type of value ({code})")),
        })
    }

    /// The bytes for `value`, or why it doesn't fit.
    fn encode(self, value: &Value) -> Result<Vec<u8>> {
        fn whole<T: TryFrom<i128>>(value: &Value) -> Result<T> {
            let n = value.as_i64().map(i128::from);
            let n = n.or(value.as_u64().map(i128::from));
            // 5.0 is as good as 5.
            let n = n.or(value
                .as_f64()
                .filter(|f| f.fract() == 0.0 && f.abs() < 9.0e15)
                .map(|f| f as i128));
            n.ok_or("it has to be a whole number")?
                .try_into()
                .map_err(|_| "the number doesn't fit in the space the save has for it".into())
        }
        let decimal = || value.as_f64().ok_or("it has to be a number");
        Ok(match self {
            Self::Bool => vec![u8::from(
                value.as_bool().ok_or("it has to be true or false")?,
            )],
            Self::U8 => vec![whole::<u8>(value)?],
            Self::I8 => whole::<i8>(value)?.to_le_bytes().into(),
            Self::I16 => whole::<i16>(value)?.to_le_bytes().into(),
            Self::U16 => whole::<u16>(value)?.to_le_bytes().into(),
            Self::I32 => whole::<i32>(value)?.to_le_bytes().into(),
            Self::U32 => whole::<u32>(value)?.to_le_bytes().into(),
            Self::I64 | Self::Ticks => whole::<i64>(value)?.to_le_bytes().into(),
            Self::U64 => whole::<u64>(value)?.to_le_bytes().into(),
            Self::F64 => decimal()?.to_le_bytes().into(),
            Self::F32 => {
                let n = decimal()? as f32;
                if n.is_infinite() {
                    return Err("the number doesn't fit in the space the save has for it".into());
                }
                n.to_le_bytes().into()
            }
            Self::Char => {
                let text = value.as_str().unwrap_or_default();
                let mut chars = text.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) if u32::from(c) < 0x10000 => text.into(),
                    _ => return Err("it has to be one character".into()),
                }
            }
            Self::Decimal => {
                let text = value
                    .as_str()
                    .map_or_else(|| value.to_string(), str::to_string);
                let digits = text.strip_prefix('-').unwrap_or(&text);
                let (whole, rest) = digits.split_once('.').unwrap_or((digits, "0"));
                let all_digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
                if !all_digits(whole) || !all_digits(rest) || digits.len() > 28 {
                    return Err("it has to be a number of at most 28 digits".into());
                }
                string(&text)?
            }
        })
    }
}

/// A string as the format has it: its length, seven bits a byte, and UTF-8.
fn string(text: &str) -> Result<Vec<u8>> {
    let mut len = i32::try_from(text.len()).map_err(|_| "the text is too long")? as u32;
    let mut out = Vec::with_capacity(text.len() + 5);
    while len >= 0x80 {
        out.push(len as u8 | 0x80);
        len >>= 7;
    }
    out.push(len as u8);
    out.extend(text.as_bytes());
    Ok(out)
}

fn string_record(id: i32, text: &str) -> Result<Vec<u8>> {
    let mut out = vec![6];
    out.extend(id.to_le_bytes());
    out.extend(string(text)?);
    Ok(out)
}

#[derive(Debug, Clone)]
enum Item {
    Null,
    Primitive(Primitive, Value, Range<usize>),
    /// The object or string with this id, which is at `at` itself or is only
    /// pointed to from there.
    Object {
        id: i32,
        at: Range<usize>,
    },
}

#[derive(Debug)]
enum Object {
    Class {
        layout: Rc<Layout>,
        members: Vec<Item>,
    },
    Array(Vec<Item>),
    Text(Rc<str>),
}

/// The members of a class.
#[derive(Debug)]
struct Layout {
    class: String,
    names: Vec<String>,
    kinds: Vec<Kind>,
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Primitive(Primitive),
    /// A record says what it is.
    Record,
}

/// What a value in the shown tree is in the file.
#[derive(Debug, Clone)]
enum Leaf {
    Primitive(Primitive, Range<usize>),
    Text { id: i32, at: Range<usize> },
    ReadOnly,
}

pub struct Save<'a> {
    data: &'a [u8],
    root: i32,
    objects: HashMap<i32, Object>,
    /// The record that defines each string.
    texts: HashMap<i32, Range<usize>>,
    /// The records that point to an object.
    references: HashMap<i32, Vec<Range<usize>>>,
    max_id: i32,
}

struct Reader<'a> {
    save: Save<'a>,
    pos: usize,
    layouts: HashMap<i32, Rc<Layout>>,
    values: usize,
}

pub fn read(data: &[u8]) -> Result<Save<'_>> {
    if !is_nrbf(data) {
        return Err("it isn't a .NET binary save".into());
    }
    let mut reader = Reader {
        save: Save {
            data,
            root: 0,
            objects: HashMap::new(),
            texts: HashMap::new(),
            references: HashMap::new(),
            max_id: 0,
        },
        pos: 1,
        layouts: HashMap::new(),
        values: 0,
    };
    reader.save.root = reader.i32()?;
    reader.pos = 17;
    // Objects follow each other until the end record. What comes after that
    // isn't ours to judge, and stays as it is.
    while reader.record(0)?.is_some() {}
    Ok(reader.save)
}

/// One record: a value, or a number of nulls.
enum Record {
    Item(Item),
    Nulls(usize),
}

impl<'a> Reader<'a> {
    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let rest = &self.save.data[self.pos..];
        let taken = rest.get(..len).ok_or("it is cut off")?;
        self.pos += len;
        Ok(taken)
    }

    fn bytes<const N: usize>(&mut self) -> Result<[u8; N]> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        Ok(out)
    }

    fn u8(&mut self) -> Result<u8> {
        self.bytes::<1>().map(|b| b[0])
    }

    fn i32(&mut self) -> Result<i32> {
        self.bytes().map(i32::from_le_bytes)
    }

    fn count(&mut self) -> Result<usize> {
        usize::try_from(self.i32()?).map_err(|_| "it has a negative length".into())
    }

    fn id(&mut self) -> Result<i32> {
        let id = self.i32()?;
        self.save.max_id = self.save.max_id.max(id);
        Ok(id)
    }

    fn string(&mut self) -> Result<&'a str> {
        let mut len = 0usize;
        for shift in (0..35).step_by(7) {
            let byte = self.u8()?;
            len |= usize::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                let text = self.take(len)?;
                return std::str::from_utf8(text)
                    .map_err(|_| "it has text that isn't UTF-8".into());
            }
        }
        Err("it has a damaged text length".into())
    }

    fn count_values(&mut self, n: usize) -> Result<()> {
        self.values = self.values.saturating_add(n);
        if self.values > MAX_VALUES {
            return Err("it has too many values to show".into());
        }
        Ok(())
    }

    fn primitive(&mut self, kind: Primitive) -> Result<Item> {
        self.count_values(1)?;
        let start = self.pos;
        let real = |f: f64, shown: Value| match f.is_finite() {
            true => shown,
            false => json!(f.to_string()),
        };
        let value = match kind {
            Primitive::Bool => json!(self.u8()? != 0),
            Primitive::U8 => json!(self.u8()?),
            Primitive::I8 => json!(i8::from_le_bytes(self.bytes()?)),
            Primitive::I16 => json!(i16::from_le_bytes(self.bytes()?)),
            Primitive::U16 => json!(u16::from_le_bytes(self.bytes()?)),
            Primitive::I32 => json!(self.i32()?),
            Primitive::U32 => json!(u32::from_le_bytes(self.bytes()?)),
            Primitive::I64 | Primitive::Ticks => json!(i64::from_le_bytes(self.bytes()?)),
            Primitive::U64 => json!(u64::from_le_bytes(self.bytes()?)),
            Primitive::F64 => {
                let f = f64::from_le_bytes(self.bytes()?);
                real(f, json!(f))
            }
            Primitive::F32 => {
                let f = f32::from_le_bytes(self.bytes()?);
                // 0.1, not 0.10000000149011612.
                let short: f64 = f.to_string().parse().unwrap_or(f.into());
                real(f.into(), json!(short))
            }
            Primitive::Char => {
                let first = self.save.data.get(self.pos).copied().unwrap_or(0);
                let len = match first {
                    0..=0x7F => 1,
                    0xC0..=0xDF => 2,
                    0xE0..=0xEF => 3,
                    _ => 4,
                };
                let text = std::str::from_utf8(self.take(len)?);
                json!(text.map_err(|_| "it has text that isn't UTF-8")?)
            }
            Primitive::Decimal => json!(self.string()?),
        };
        Ok(Item::Primitive(kind, value, start..self.pos))
    }

    /// The next record; `None` for the end of the save.
    fn record(&mut self, depth: usize) -> Result<Option<Record>> {
        if depth > MAX_DEPTH {
            return Err(TOO_DEEP.into());
        }
        let mut start = self.pos;
        let mut kind = self.u8()?;
        // Names the file that a class comes from, before its first use.
        while kind == 12 {
            self.id()?;
            self.string()?;
            start = self.pos;
            kind = self.u8()?;
        }
        self.count_values(1)?;
        let id = match kind {
            1 => {
                let id = self.id()?;
                let like = self.i32()?;
                let layout = self.layouts.get(&like).cloned();
                let layout = layout.ok_or("it refers to a class it doesn't have")?;
                self.class(id, layout, depth)?;
                id
            }
            4 | 5 => {
                let (id, layout) = self.layout(kind == 5)?;
                let layout = Rc::new(layout);
                self.layouts.insert(id, Rc::clone(&layout));
                self.class(id, layout, depth)?;
                id
            }
            6 => {
                let id = self.id()?;
                let text = Object::Text(self.string()?.into());
                self.define(id, text)?;
                self.save.texts.insert(id, start..self.pos);
                id
            }
            7 => {
                let id = self.id()?;
                let shape = self.u8()?;
                let rank = self.count()?;
                if shape > 5 || rank == 0 || rank > 32 {
                    return Err("it has a damaged list".into());
                }
                let mut len = 1usize;
                for _ in 0..rank {
                    len = len.saturating_mul(self.count()?);
                }
                if shape >= 3 {
                    self.take(4 * rank)?;
                }
                let kind = self.u8()?;
                let kind = self.kind_of(kind)?;
                self.array(id, len, kind, depth)?;
                id
            }
            8 => {
                let kind = Primitive::of(self.u8()?)?;
                return self.primitive(kind).map(|i| Some(Record::Item(i)));
            }
            9 => {
                let id = self.i32()?;
                let at = start..self.pos;
                let references = self.save.references.entry(id).or_default();
                references.push(at.clone());
                return Ok(Some(Record::Item(Item::Object { id, at })));
            }
            10 => return Ok(Some(Record::Nulls(1))),
            11 => return Ok(None),
            13 => return Ok(Some(Record::Nulls(self.u8()?.into()))),
            14 => return Ok(Some(Record::Nulls(self.count()?))),
            15 => {
                let id = self.id()?;
                let len = self.count()?;
                let kind = Kind::Primitive(Primitive::of(self.u8()?)?);
                self.array(id, len, kind, depth)?;
                id
            }
            16 | 17 => {
                let id = self.id()?;
                let len = self.count()?;
                self.array(id, len, Kind::Record, depth)?;
                id
            }
            2 | 3 => return Err("it doesn't say what type its values are".into()),
            _ => return Err(format_err!("it has an unknown record ({kind}) at {start}")),
        };
        let at = start..self.pos;
        Ok(Some(Record::Item(Item::Object { id, at })))
    }

    fn define(&mut self, id: i32, object: Object) -> Result<()> {
        if self.save.objects.insert(id, object).is_some() {
            return Err("it has two objects with one number".into());
        }
        Ok(())
    }

    fn kind_of(&mut self, code: u8) -> Result<Kind> {
        Ok(match code {
            0 => Kind::Primitive(Primitive::of(self.u8()?)?),
            1 | 2 | 5 | 6 => Kind::Record,
            3 => {
                self.string()?;
                Kind::Record
            }
            4 => {
                self.string()?;
                self.i32()?;
                Kind::Record
            }
            7 => {
                self.u8()?;
                Kind::Record
            }
            _ => return Err(format_err!("it has an unknown type of member ({code})")),
        })
    }

    fn layout(&mut self, has_library: bool) -> Result<(i32, Layout)> {
        let id = self.id()?;
        let class = self.string()?.to_string();
        let count = self.count()?;
        // Not `with_capacity`: the count comes from the file.
        let mut names = Vec::new();
        for _ in 0..count {
            names.push(self.string()?.to_string());
        }
        let codes = self.take(count)?;
        let mut kinds = Vec::new();
        for &code in codes {
            kinds.push(self.kind_of(code)?);
        }
        if has_library {
            self.id()?;
        }
        let names = readable(names);
        Ok((
            id,
            Layout {
                class,
                names,
                kinds,
            },
        ))
    }

    fn class(&mut self, id: i32, layout: Rc<Layout>, depth: usize) -> Result<()> {
        let mut members = Vec::new();
        for &kind in &layout.kinds {
            members.push(match kind {
                Kind::Primitive(kind) => self.primitive(kind)?,
                Kind::Record => match self.record(depth + 1)? {
                    Some(Record::Item(item)) => item,
                    Some(Record::Nulls(1)) => Item::Null,
                    _ => return Err("it is missing a value".into()),
                },
            });
        }
        self.define(id, Object::Class { layout, members })
    }

    fn array(&mut self, id: i32, len: usize, kind: Kind, depth: usize) -> Result<()> {
        let mut items = Vec::new();
        while items.len() < len {
            match kind {
                Kind::Primitive(kind) => items.push(self.primitive(kind)?),
                Kind::Record => match self.record(depth + 1)? {
                    Some(Record::Item(item)) => items.push(item),
                    Some(Record::Nulls(n)) if n > 0 && n <= len - items.len() => {
                        self.count_values(n)?;
                        items.resize(items.len() + n, Item::Null);
                    }
                    _ => return Err("it is missing a value".into()),
                },
            }
        }
        self.define(id, Object::Array(items))
    }
}

/// Names as the game's code has them: C# stores the property `Gold` as
/// `<Gold>k__BackingField`.
fn readable(names: Vec<String>) -> Vec<String> {
    let all: HashSet<String> = names.iter().cloned().collect();
    let mut used = HashSet::new();
    let name = |full: String| {
        let short = full
            .strip_prefix('<')
            .and_then(|n| n.strip_suffix(">k__BackingField"))
            .filter(|n| !all.contains(*n))
            .map_or_else(|| full.clone(), str::to_string);
        let mut unique = short.clone();
        let mut n = 2;
        while !used.insert(unique.clone()) {
            unique = format!("{short} ({n})");
            n += 1;
        }
        unique
    };
    names.into_iter().map(name).collect()
}

impl Save<'_> {
    pub fn to_json(&self) -> Result<Value> {
        self.show().map(|(value, _)| value)
    }

    /// The save as a tree, and what each value in it that isn't a list or an
    /// object is in the file, in the order of the tree.
    fn show(&self) -> Result<(Value, Vec<Leaf>)> {
        let mut leaves = Vec::new();
        let root = Item::Object {
            id: self.root,
            at: 0..0,
        };
        let value = self.show_item(&root, &mut HashSet::new(), &mut leaves, 0)?;
        Ok((value, leaves))
    }

    fn show_item(
        &self,
        item: &Item,
        seen: &mut HashSet<i32>,
        leaves: &mut Vec<Leaf>,
        depth: usize,
    ) -> Result<Value> {
        if depth > MAX_DEPTH {
            return Err(TOO_DEEP.into());
        }
        let mut leaf = |value: Value, leaf: Leaf| {
            leaves.push(leaf);
            Ok(value)
        };
        let (id, at) = match item {
            Item::Null => return leaf(Value::Null, Leaf::ReadOnly),
            Item::Primitive(kind, value, at) => {
                let infinite = matches!(kind, Primitive::F32 | Primitive::F64) && value.is_string();
                let what = match infinite {
                    true => Leaf::ReadOnly,
                    false => Leaf::Primitive(*kind, at.clone()),
                };
                return leaf(value.clone(), what);
            }
            Item::Object { id, at } => (*id, at),
        };
        let object = self.objects.get(&id);
        match object.ok_or("it refers to an object it doesn't have")? {
            Object::Text(text) => {
                let at = at.clone();
                leaf(json!(&**text), Leaf::Text { id, at })
            }
            // In full once: an edit then has one place to be.
            _ if !seen.insert(id) => leaf(json!(SHOWN_ELSEWHERE), Leaf::ReadOnly),
            Object::Array(items) => self.show_items(items, seen, leaves, depth),
            Object::Class { layout, members } => {
                if let Some(items) = self.list_items(layout, members) {
                    return self.show_items(items, seen, leaves, depth);
                }
                // An enum is a number.
                if let ([name], [item]) = (layout.names.as_slice(), members.as_slice()) {
                    if name == "value__" {
                        return self.show_item(item, seen, leaves, depth + 1);
                    }
                }
                let mut map = Map::new();
                for (name, item) in layout.names.iter().zip(members) {
                    let value = self.show_item(item, seen, leaves, depth + 1)?;
                    map.insert(name.clone(), value);
                }
                Ok(Value::Object(map))
            }
        }
    }

    fn show_items(
        &self,
        items: &[Item],
        seen: &mut HashSet<i32>,
        leaves: &mut Vec<Leaf>,
        depth: usize,
    ) -> Result<Value> {
        let items = items
            .iter()
            .map(|item| self.show_item(item, seen, leaves, depth + 1));
        Ok(Value::Array(items.collect::<Result<_>>()?))
    }

    /// What is in a `List<T>`: it holds an array with room to spare.
    fn list_items(&self, layout: &Layout, members: &[Item]) -> Option<&[Item]> {
        if !layout
            .class
            .starts_with("System.Collections.Generic.List`1[")
        {
            return None;
        }
        let member = |name: &str| members.get(layout.names.iter().position(|n| n == name)?);
        let (Item::Object { id, .. }, Item::Primitive(_, size, _)) =
            (member("_items")?, member("_size")?)
        else {
            return None;
        };
        let Object::Array(items) = self.objects.get(id)? else {
            return None;
        };
        items.get(..usize::try_from(size.as_u64()?).ok()?)
    }

    /// The file with the values of `tree`, which is [`Save::to_json`] with
    /// other values in it; `None` if they are the same.
    pub fn edit(&self, tree: &Value) -> Result<Option<Vec<u8>>> {
        let (old, leaves) = self.show()?;
        let mut edits = Edits::default();
        let mut next = leaves.iter();
        compare(&old, tree, "", &mut next, &mut edits)?;
        if edits.places.is_empty() && edits.texts.is_empty() {
            return Ok(None);
        }

        let mut places = edits.places;
        let mut next_id = self.max_id;
        for (id, edited) in edits.texts {
            let defined = self.texts.get(&id).ok_or("a text is missing")?.clone();
            for (start, (end, text)) in &edited {
                next_id = next_id.checked_add(1).ok_or("the save has no room left")?;
                places.insert(*start, (*end, string_record(next_id, text)?));
            }
            // The same text can be used in several places, which refer to
            // the first. If that one is edited, the next takes its role.
            if edited.contains_key(&defined.start) {
                let references = self.references.get(&id).into_iter().flatten();
                let heir = references
                    .filter(|at| !edited.contains_key(&at.start))
                    .min_by_key(|at| at.start);
                if let Some(at) = heir {
                    places.insert(at.start, (at.end, self.data[defined].to_vec()));
                }
            }
        }

        let mut out = Vec::with_capacity(self.data.len() + 64);
        let mut copied = 0;
        for (start, (end, new)) in places {
            out.extend(&self.data[copied..start]);
            out.extend(new);
            copied = end;
        }
        out.extend(&self.data[copied..]);
        Ok(Some(out))
    }
}

#[derive(Default)]
struct Edits {
    /// The bytes to replace, by their start: their end, and the new ones.
    places: BTreeMap<usize, (usize, Vec<u8>)>,
    /// The texts to replace: by their id, then by where they are used.
    texts: BTreeMap<i32, BTreeMap<usize, (usize, String)>>,
}

/// Find the values that differ between `old` and `new`; `leaves` are those of
/// `old`.
fn compare<'a>(
    old: &Value,
    new: &Value,
    name: &str,
    leaves: &mut impl Iterator<Item = &'a Leaf>,
    edits: &mut Edits,
) -> Result<()> {
    let reshaped = || {
        let place = if name.is_empty() { "the save" } else { name };
        format_err!("values in this kind of save can be changed, not added or removed ({place})")
    };
    match (old, new) {
        (Value::Object(old), Value::Object(new)) => {
            if old.len() != new.len() {
                return Err(reshaped());
            }
            for (key, old) in old {
                let new = new.get(key).ok_or_else(reshaped)?;
                compare(old, new, key, leaves, edits)?;
            }
        }
        (Value::Array(old), Value::Array(new)) => {
            if old.len() != new.len() {
                return Err(reshaped());
            }
            for (old, new) in old.iter().zip(new) {
                compare(old, new, name, leaves, edits)?;
            }
        }
        (Value::Object(_) | Value::Array(_), _) => return Err(reshaped()),
        _ => {
            let leaf = leaves.next().ok_or("the save changed while it was read")?;
            if old == new {
                return Ok(());
            }
            let cant = |why| format_err!("{name} can't be changed to {new}: {why}");
            match (leaf, new) {
                (Leaf::Primitive(kind, at), _) => {
                    let bytes = kind.encode(new).map_err(|e| cant(e.to_string()))?;
                    edits.places.insert(at.start, (at.end, bytes));
                }
                (Leaf::Text { id, at }, Value::String(text)) => {
                    let texts = edits.texts.entry(*id).or_default();
                    texts.insert(at.start, (at.end, text.clone()));
                }
                (Leaf::Text { .. }, _) => return Err(cant("it has to stay text".into())),
                (Leaf::ReadOnly, _) => {
                    return Err(cant("the save has no value there to replace".into()))
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Written by .NET's own `BinaryFormatter` from a class with made-up
    /// values: `hero`, `rival`, `note` and the last of `tags` share one text,
    /// `best` is the first of `items`, and `self` is the save itself.
    const SAVE: &[u8] = include_bytes!("test_save.bin");

    fn tree(bytes: &[u8]) -> Value {
        read(bytes).unwrap().to_json().unwrap()
    }

    fn edited(change: impl FnOnce(&mut Value)) -> Result<Option<Vec<u8>>> {
        let mut new = tree(SAVE);
        change(&mut new);
        read(SAVE)?.edit(&new)
    }

    #[test]
    fn every_kind_of_value_is_shown() {
        let shown = tree(SAVE);
        for (name, value) in [
            ("gold", json!(120)),
            ("hero", json!("Arden")),
            ("health", json!(0.1)),
            ("easy", json!(true)),
            ("score", json!(5_000_000_000_i64)),
            ("rank", json!("B")),
            ("price", json!("12.50")),
            ("mood", json!(1)),
            ("missing", Value::Null),
            ("stats", json!([3, 5, 8])),
            ("tags", json!(["north", null, null, null, "Arden"])),
            (
                "items",
                json!([{"name": "Potion", "count": 3}, {"name": "Key", "count": 1}]),
            ),
            ("spot", json!({"x": 1.5, "y": -2.0})),
            ("map", json!([1, 2, 3, 4])),
            ("any", json!(42)),
            ("self", json!(SHOWN_ELSEWHERE)),
            ("Keys", json!(2)),
            ("words", json!("\u{6771} \u{e9}")),
            ("mixed", json!([1, "two", 3.5, null])),
        ] {
            assert_eq!(shown[name], value, "{name}");
        }
        let flags = &shown["flags"]["KeyValuePairs"];
        assert_eq!(flags[0], json!({"key": "door", "value": 1}));
        assert!(edited(|_| ()).unwrap().is_none());
    }

    #[test]
    fn edits_change_nothing_else() {
        let new = |save: &mut Value| {
            save["gold"] = json!(-7);
            save["hero"] = json!("Zo\u{eb} of the north");
            save["health"] = json!(0.75);
            save["ratio"] = json!(3);
            save["easy"] = json!(false);
            save["score"] = json!(6_000_000_000_i64);
            save["rank"] = json!("\u{e9}");
            save["price"] = json!("1234.5");
            save["mood"] = json!(0);
            save["stats"][1] = json!(50);
            save["tags"][0] = json!("");
            save["items"][1]["count"] = json!(9);
            save["flags"]["KeyValuePairs"][1]["value"] = json!(1);
            save["spot"]["y"] = json!(8.25);
            save["any"] = json!(43);
            save["Keys"] = json!(5);
        };
        let bytes = edited(new).unwrap().unwrap();
        let mut expected = tree(SAVE);
        new(&mut expected);
        expected["ratio"] = json!(3.0);
        assert_eq!(tree(&bytes), expected);
        // Those that shared a text with `hero` still have it.
        assert_eq!(expected["rival"], "Arden");

        // And back again.
        let mut again = read(&bytes).unwrap().edit(&tree(SAVE)).unwrap().unwrap();
        assert_eq!(tree(&again), tree(SAVE));
        again.truncate(100);
        assert!(read(&again).is_err());
    }

    #[test]
    fn every_use_of_a_shared_text_can_be_edited() {
        let names = ["hero", "rival", "note"];
        for edits in 1..8 {
            let mut new = tree(SAVE);
            for (i, name) in names
                .iter()
                .enumerate()
                .filter(|(i, _)| edits >> i & 1 == 1)
            {
                new[*name] = json!(format!("new {i}"));
            }
            let bytes = read(SAVE).unwrap().edit(&new).unwrap().unwrap();
            assert_eq!(tree(&bytes), new, "{edits}");
        }
    }

    #[test]
    fn what_does_not_fit_is_refused() {
        for (name, value) in [
            ("gold", json!(3_000_000_000_i64)),
            ("gold", json!(1.5)),
            ("gold", json!("many")),
            ("level", json!(256)),
            ("health", json!(1e300)),
            ("easy", json!(1)),
            ("hero", json!(5)),
            ("rank", json!("AB")),
            ("price", json!("a lot")),
            ("missing", json!("here")),
            ("self", json!("me")),
            ("stats", json!([1])),
            ("spot", json!(0)),
        ] {
            assert!(edited(|save| save[name] = value.clone()).is_err(), "{name}");
        }
        let added = |save: &mut Value| save["new"] = json!(1);
        assert!(edited(added).is_err());
    }

    #[test]
    fn damaged_saves_are_errors() {
        for len in 0..SAVE.len() - 1 {
            assert!(read(&SAVE[..len]).is_err(), "{len}");
        }
        // Whatever a byte turns into, nothing may crash.
        for i in 0..SAVE.len() {
            for bit in 0..8 {
                let mut bytes = SAVE.to_vec();
                bytes[i] ^= 1 << bit;
                if let Ok(save) = read(&bytes) {
                    let _ = save.to_json();
                }
            }
        }
        // Two billion empty values in a few bytes.
        let mut huge = SAVE[..17].to_vec();
        huge.push(16);
        huge.extend(1i32.to_le_bytes());
        huge.extend(i32::MAX.to_le_bytes());
        huge.push(14);
        huge.extend(i32::MAX.to_le_bytes());
        huge.push(11);
        assert!(read(&huge).is_err());
    }
}
