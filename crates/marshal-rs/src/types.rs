use crate::constants::{ENCODING_IVAR, FIXNUM_RANGE, UTF8_IVAR};
use num_bigint::BigInt;
use serde_json::{json, Map, Value as Json};
use std::collections::{HashMap as StdHashMap, HashSet};

/// Instance variables or struct members, in file order.
pub type Fields = Vec<(String, Value)>;

/// A Ruby Hash, in file order.
#[derive(Debug, Clone, Default)]
pub struct HashMap {
    pub entries: Vec<(Value, Value)>,
    /// The value of missing keys (`Hash.new(0)`).
    pub default: Option<Box<Value>>,
}

#[derive(Debug, Clone, Default)]
pub enum ValueType {
    #[default]
    Null,
    Bool(bool),
    /// An integer in the fixnum range; see [`Value::int`].
    Integer(i32),
    Bigint(BigInt),
    /// The digits as Ruby wrote them, so that no precision is lost.
    Float(Vec<u8>),
    /// A string marked UTF-8 or US-ASCII, which is what games use.
    String(String),
    /// A string that is binary or in another encoding.
    Bytes(Vec<u8>),
    Symbol(String),
    Regexp {
        source: Vec<u8>,
        flags: u8,
    },
    Array(Vec<Value>),
    HashMap(HashMap),
    Object(Fields),
    Struct(Fields),
    Class(String),
    Module(String),
    OldModule(String),
    /// Written by the class's `_dump`.
    UserDefined(Vec<u8>),
    /// Written by the class's `marshal_dump`.
    UserMarshal(Box<Value>),
    /// Written by a C extension's `_dump_data`.
    Data(Box<Value>),
    /// The same object as the one with this [`Value::id`], earlier in the
    /// file. It may also be a parent of this value.
    Link(usize),
}

/// A Ruby value with what Ruby stores next to it. Equality compares the
/// whole graph: links must point to matching objects, whatever their ids.
#[derive(Debug, Clone, Default)]
pub struct Value {
    /// What links refer to. 0 for values without an identity in the file:
    /// nil, booleans, integers, symbols and values made by the program.
    pub(crate) id: usize,
    pub val: ValueType,
    /// The class name; for a string, regexp, array or hash only when it is
    /// a subclass.
    pub class: String,
    /// Modules added with `extend`.
    pub extensions: Vec<String>,
    /// Instance variables of a value that isn't an [`ValueType::Object`],
    /// including a string's encoding.
    pub ivars: Fields,
}

impl From<ValueType> for Value {
    fn from(val: ValueType) -> Self {
        Self {
            val,
            ..Self::default()
        }
    }
}

impl Value {
    /// An integer of any size, in the type Ruby uses for it.
    pub fn int(n: i64) -> Self {
        if FIXNUM_RANGE.contains(&n) {
            ValueType::Integer(n as i32).into()
        } else {
            ValueType::Bigint(n.into()).into()
        }
    }

    pub fn bool(b: bool) -> Self {
        ValueType::Bool(b).into()
    }

    /// A UTF-8 string.
    pub fn string(text: impl Into<String>) -> Self {
        Self {
            val: ValueType::String(text.into()),
            ivars: vec![(UTF8_IVAR.into(), Self::bool(true))],
            ..Self::default()
        }
    }

    pub fn symbol(name: impl Into<String>) -> Self {
        ValueType::Symbol(name.into()).into()
    }

    pub fn array(items: Vec<Value>) -> Self {
        ValueType::Array(items).into()
    }

    /// A finite float, or `None`: games have no use for the others.
    pub fn float(x: f64) -> Option<Self> {
        x.is_finite()
            .then(|| ValueType::Float(x.to_string().into_bytes()).into())
    }

    pub fn id(&self) -> usize {
        self.id
    }

    pub fn is_null(&self) -> bool {
        matches!(self.val, ValueType::Null)
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self.val {
            ValueType::Bool(b) => Some(b),
            _ => None,
        }
    }

    /// An integer that fits in 64 bits.
    pub fn as_i64(&self) -> Option<i64> {
        match &self.val {
            ValueType::Integer(n) => Some((*n).into()),
            ValueType::Bigint(n) => n.try_into().ok(),
            _ => None,
        }
    }

    pub fn as_float(&self) -> Option<f64> {
        let ValueType::Float(bytes) = &self.val else {
            return None;
        };
        match bytes.as_slice() {
            b"inf" => Some(f64::INFINITY),
            b"-inf" => Some(f64::NEG_INFINITY),
            b"nan" => Some(f64::NAN),
            // Old Rubies add mantissa bytes after a NUL.
            _ => {
                let digits = bytes.split(|b| *b == 0).next()?;
                std::str::from_utf8(digits).ok()?.parse().ok()
            }
        }
    }

    /// The text of a string (not of a symbol).
    pub fn as_str(&self) -> Option<&str> {
        match &self.val {
            ValueType::String(s) => Some(s),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match &self.val {
            ValueType::Array(items) => Some(items),
            _ => None,
        }
    }

    pub fn as_hash(&self) -> Option<&HashMap> {
        match &self.val {
            ValueType::HashMap(map) => Some(map),
            _ => None,
        }
    }

    /// The instance variable `name` of an object, with its "@".
    pub fn field(&self, name: &str) -> Option<&Value> {
        match &self.val {
            ValueType::Object(fields) => fields.iter().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn field_mut(&mut self, name: &str) -> Option<&mut Value> {
        match &mut self.val {
            ValueType::Object(fields) => fields.iter_mut().find(|(k, _)| k == name).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The values directly inside this one, in file order.
    fn children(&self) -> Vec<&Value> {
        let mut all: Vec<&Value> = match &self.val {
            ValueType::Array(items) => items.iter().collect(),
            ValueType::HashMap(map) => map
                .entries
                .iter()
                .flat_map(|(k, v)| [k, v])
                .chain(map.default.as_deref())
                .collect(),
            ValueType::Object(fields) | ValueType::Struct(fields) => {
                fields.iter().map(|(_, v)| v).collect()
            }
            ValueType::UserMarshal(inner) | ValueType::Data(inner) => vec![inner],
            _ => Vec::new(),
        };
        all.extend(self.ivars.iter().map(|(_, v)| v));
        all
    }

    fn children_mut(&mut self) -> Vec<&mut Value> {
        let mut all: Vec<&mut Value> = match &mut self.val {
            ValueType::Array(items) => items.iter_mut().collect(),
            ValueType::HashMap(map) => map
                .entries
                .iter_mut()
                .flat_map(|(k, v)| [k, v])
                .chain(map.default.as_deref_mut())
                .collect(),
            ValueType::Object(fields) | ValueType::Struct(fields) => {
                fields.iter_mut().map(|(_, v)| v).collect()
            }
            ValueType::UserMarshal(inner) | ValueType::Data(inner) => vec![inner],
            _ => Vec::new(),
        };
        all.extend(self.ivars.iter_mut().map(|(_, v)| v));
        all
    }

    /// Call `f` on this value and every value inside it.
    pub fn for_each_mut(&mut self, f: &mut impl FnMut(&mut Value)) {
        f(self);
        for child in self.children_mut() {
            child.for_each_mut(f);
        }
    }

    /// After values were replaced: a link to something inside `removed`
    /// becomes the value itself, so an object that is still used elsewhere
    /// isn't lost with the place that held it.
    pub fn restore_links(&mut self, removed: &[Value]) {
        fn collect<'a>(v: &'a Value, by_id: &mut StdHashMap<usize, &'a Value>) {
            by_id.insert(v.id, v);
            for child in v.children() {
                collect(child, by_id);
            }
        }
        fn restore(v: &mut Value, by_id: &StdHashMap<usize, &Value>, seen: &mut HashSet<usize>) {
            if let ValueType::Link(id) = v.val {
                match by_id.get(&id) {
                    Some(target) if !seen.contains(&id) => *v = (*target).clone(),
                    _ => return,
                }
            }
            if v.id != 0 && !seen.insert(v.id) {
                *v = ValueType::Link(v.id).into();
                return;
            }
            for child in v.children_mut() {
                restore(child, by_id, seen);
            }
        }
        let mut by_id = StdHashMap::new();
        for v in removed {
            collect(v, &mut by_id);
        }
        by_id.remove(&0);
        if !by_id.is_empty() {
            restore(self, &by_id, &mut HashSet::new());
        }
    }

    /// The value for showing: `{"__id", "__value", "__class", "__type"}`
    /// objects, except for nil, booleans and integers.
    pub fn to_json(&self) -> Json {
        fn text(bytes: &[u8]) -> Json {
            String::from_utf8_lossy(bytes).into()
        }
        fn fields(fields: &Fields) -> Json {
            let entries = fields.iter().map(|(k, v)| (k.clone(), v.to_json()));
            Json::Object(entries.collect())
        }
        let (kind, value) = match &self.val {
            ValueType::Null => return Json::Null,
            ValueType::Bool(b) => return (*b).into(),
            ValueType::Integer(n) => return (*n).into(),
            ValueType::Float(digits) => (3, text(digits)),
            ValueType::Bigint(n) => (4, n.to_string().into()),
            ValueType::String(s) => (5, s.as_str().into()),
            ValueType::Bytes(bytes) => (6, bytes.as_slice().into()),
            ValueType::Symbol(s) => (7, s.as_str().into()),
            ValueType::Regexp { source, .. } => (8, text(source)),
            ValueType::Array(items) => (9, items.iter().map(Value::to_json).collect()),
            ValueType::Object(f) => (10, fields(f)),
            ValueType::Class(name) => (11, name.as_str().into()),
            ValueType::Module(name) | ValueType::OldModule(name) => (12, name.as_str().into()),
            ValueType::HashMap(map) => {
                let mut out: Map<String, Json> = map
                    .entries
                    .iter()
                    .map(|(k, v)| (k.to_json().to_string(), v.to_json()))
                    .collect();
                if let Some(default) = &map.default {
                    let key = Value::symbol("__ruby_default__").to_json().to_string();
                    out.insert(key, default.to_json());
                }
                (13, Json::Object(out))
            }
            ValueType::Struct(f) => (14, fields(f)),
            ValueType::Link(id) => {
                return json!({"__id": id, "__value": format!("same object as {id}"), "__type": 15})
            }
            ValueType::UserMarshal(inner) | ValueType::Data(inner) => (16, inner.to_json()),
            ValueType::UserDefined(bytes) => (17, bytes.as_slice().into()),
        };
        let mut out = Map::new();
        out.insert("__id".into(), self.id.into());
        out.insert("__value".into(), value);
        if !self.class.is_empty() {
            out.insert("__class".into(), self.class.as_str().into());
        }
        if !self.extensions.is_empty() {
            out.insert("__extensions".into(), self.extensions.clone().into());
        }
        let ivars: Map<String, Json> = self
            .ivars
            .iter()
            .filter(|(k, _)| k != UTF8_IVAR && k != ENCODING_IVAR)
            .map(|(k, v)| (k.clone(), v.to_json()))
            .collect();
        if !ivars.is_empty() {
            out.insert("__ivars".into(), ivars.into());
        }
        out.insert("__type".into(), kind.into());
        Json::Object(out)
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        same(self, other, &mut StdHashMap::new())
    }
}

/// `ids` maps the ids seen in `a` to those in `b`.
fn same(a: &Value, b: &Value, ids: &mut StdHashMap<usize, usize>) -> bool {
    use ValueType::*;
    if a.id != 0 && b.id != 0 {
        ids.insert(a.id, b.id);
    }
    fn names_match(a: &Fields, b: &Fields) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a.0 == b.0)
    }
    let content = match (&a.val, &b.val) {
        (Null, Null) => true,
        (Bool(a), Bool(b)) => a == b,
        (Integer(a), Integer(b)) => a == b,
        (Bigint(a), Bigint(b)) => a == b,
        (Float(a), Float(b)) | (Bytes(a), Bytes(b)) | (UserDefined(a), UserDefined(b)) => a == b,
        (String(a), String(b))
        | (Symbol(a), Symbol(b))
        | (Class(a), Class(b))
        | (Module(a), Module(b))
        | (OldModule(a), OldModule(b)) => a == b,
        (
            Regexp { source, flags },
            Regexp {
                source: other,
                flags: other_flags,
            },
        ) => source == other && flags == other_flags,
        (HashMap(a), HashMap(b)) => {
            a.entries.len() == b.entries.len() && a.default.is_some() == b.default.is_some()
        }
        (Object(a), Object(b)) | (Struct(a), Struct(b)) => names_match(a, b),
        (Array(_), Array(_)) | (UserMarshal(_), UserMarshal(_)) | (Data(_), Data(_)) => true,
        (Link(a), Link(b)) => ids.get(a) == Some(b),
        _ => false,
    };
    if !content
        || a.class != b.class
        || a.extensions != b.extensions
        || !names_match(&a.ivars, &b.ivars)
    {
        return false;
    }
    let (a, b) = (a.children(), b.children());
    a.len() == b.len() && a.into_iter().zip(b).all(|(a, b)| same(a, b, ids))
}

/// Read access that follows links.
pub struct Graph<'a> {
    by_id: StdHashMap<usize, &'a Value>,
}

impl<'a> Graph<'a> {
    pub fn new(root: &'a Value) -> Self {
        let mut by_id = StdHashMap::new();
        let mut todo = vec![root];
        while let Some(v) = todo.pop() {
            if v.id != 0 {
                by_id.insert(v.id, v);
            }
            todo.extend(v.children());
        }
        Self { by_id }
    }

    /// `v`, or the object it links to.
    pub fn follow(&self, v: &'a Value) -> &'a Value {
        match v.val {
            ValueType::Link(id) => self.by_id.get(&id).copied().unwrap_or(v),
            _ => v,
        }
    }

    /// The instance variable `name` of an object.
    pub fn field(&self, v: &'a Value, name: &str) -> Option<&'a Value> {
        v.field(name).map(|v| self.follow(v))
    }

    /// The value a hash has for a symbol.
    pub fn symbol_key(&self, v: &'a Value, name: &str) -> Option<&'a Value> {
        let entries = &v.as_hash()?.entries;
        entries
            .iter()
            .find(|(k, _)| matches!(&k.val, ValueType::Symbol(s) if s == name))
            .map(|(_, v)| self.follow(v))
    }
}
