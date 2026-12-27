use crate::constants::*;
use crate::dump::{dump, write_int};
use crate::types::{Fields, HashMap, Value, ValueType};
use num_bigint::{BigInt, Sign};
use thiserror::Error;

/// How deep values may nest. Real saves stay far below it; without a limit a
/// small crafted file could overflow the stack, here or while the value is
/// shown, copied or dropped.
pub const MAX_DEPTH: usize = 64;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum LoadError {
    #[error("the Ruby data ends too early; the file is probably cut off")]
    UnexpectedEof,
    #[error("not Ruby Marshal data (version 4.8)")]
    InvalidVersion,
    #[error("the Ruby data is damaged at byte {offset}: {what}")]
    Invalid { offset: usize, what: &'static str },
}

type Result<T> = std::result::Result<T, LoadError>;

/// Read the one value in `bytes`.
pub fn load(bytes: &[u8]) -> Result<Value> {
    load_prefix(bytes).map(|(value, _)| value)
}

/// Read the value at the start of `bytes`, and say how many bytes it takes:
/// several values can follow each other in one file.
pub fn load_prefix(bytes: &[u8]) -> Result<(Value, usize)> {
    let mut loader = Loader::new(bytes);
    let value = loader.start()?;
    Ok((value, loader.pos))
}

/// The one value in `bytes`, provided [`dump`] can give back everything in
/// it. `None` means that something would be lost or changed.
pub fn load_lossless(bytes: &[u8]) -> Result<Option<Value>> {
    let mut loader = Loader::new(bytes);
    let value = loader.start()?;
    // What Ruby itself would have written: some tools spell small integers
    // with more bytes than needed. Nothing else may differ.
    let mut expected = Vec::with_capacity(bytes.len());
    let mut copied = 0;
    for (start, end, n) in &loader.long_ints {
        expected.extend(&bytes[copied..*start]);
        write_int(*n, &mut expected);
        copied = *end;
    }
    expected.extend(&bytes[copied..]);
    let lossless = dump(&value).is_ok_and(|again| again == expected);
    Ok(lossless.then_some(value))
}

struct Loader<'a> {
    bytes: &'a [u8],
    pos: usize,
    symbols: Vec<String>,
    /// How many objects have been read. The file numbers them from 0, and an
    /// id is that number plus one.
    objects: usize,
    /// Start, end and value of integers that take more bytes than needed.
    long_ints: Vec<(usize, usize, i32)>,
}

impl<'a> Loader<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            pos: 0,
            symbols: Vec::new(),
            objects: 0,
            long_ints: Vec::new(),
        }
    }

    fn start(&mut self) -> Result<Value> {
        if self.take(2)? != VERSION {
            return Err(LoadError::InvalidVersion);
        }
        self.value(0)
    }

    fn invalid(&self, what: &'static str) -> LoadError {
        LoadError::Invalid {
            offset: self.pos,
            what,
        }
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8]> {
        let rest = &self.bytes[self.pos..];
        let taken = rest.get(..len).ok_or(LoadError::UnexpectedEof)?;
        self.pos += len;
        Ok(taken)
    }

    fn byte(&mut self) -> Result<u8> {
        self.take(1).map(|b| b[0])
    }

    fn int(&mut self) -> Result<i32> {
        let start = self.pos;
        let first = self.byte()? as i8;
        let n = match first {
            0 => 0,
            5..=127 => i32::from(first) - 5,
            -128..=-5 => i32::from(first) + 5,
            // The number of bytes that follow, negative for a negative value.
            _ => {
                let len = usize::from(first.unsigned_abs());
                let mut bytes = if first < 0 { [0xff; 4] } else { [0; 4] };
                bytes[..len].copy_from_slice(self.take(len)?);
                i32::from_le_bytes(bytes)
            }
        };
        let mut shortest = Vec::new();
        write_int(n, &mut shortest);
        if shortest.len() < self.pos - start {
            self.long_ints.push((start, self.pos, n));
        }
        Ok(n)
    }

    fn len(&mut self) -> Result<usize> {
        let len = self.int()?;
        usize::try_from(len).map_err(|_| self.invalid("a negative length"))
    }

    fn chunk(&mut self) -> Result<&'a [u8]> {
        let len = self.len()?;
        self.take(len)
    }

    fn name(&mut self) -> Result<String> {
        let bytes = self.chunk()?;
        match std::str::from_utf8(bytes) {
            Ok(name) => Ok(name.to_string()),
            Err(_) => Err(self.invalid("a name that isn't UTF-8")),
        }
    }

    fn new_id(&mut self) -> usize {
        self.objects += 1;
        self.objects
    }

    fn symbol(&mut self) -> Result<String> {
        let tag = self.byte()?;
        self.symbol_after(tag)
    }

    fn symbol_after(&mut self, tag: u8) -> Result<String> {
        match tag {
            SYMBOL => {
                let name = self.name()?;
                self.symbols.push(name.clone());
                Ok(name)
            }
            SYMBOL_LINK => {
                let index = self.len()?;
                let name = self.symbols.get(index).cloned();
                name.ok_or_else(|| self.invalid("a link to a symbol that isn't there"))
            }
            // A symbol with letters outside ASCII: only the encoding follows.
            IVARS => {
                if self.byte()? != SYMBOL {
                    return Err(self.invalid("a symbol was expected"));
                }
                let name = self.symbol_after(SYMBOL)?;
                let is_utf8 =
                    self.len()? == 1 && self.symbol()? == UTF8_IVAR && self.byte()? == TRUE;
                if !is_utf8 {
                    return Err(self.invalid("a symbol that isn't UTF-8"));
                }
                Ok(name)
            }
            _ => Err(self.invalid("a symbol was expected")),
        }
    }

    fn fields(&mut self, depth: usize) -> Result<Fields> {
        // Not `with_capacity`: the count comes from the file.
        let mut fields = Vec::new();
        for _ in 0..self.len()? {
            let name = self.symbol()?;
            fields.push((name, self.value(depth + 1)?));
        }
        Ok(fields)
    }

    fn value(&mut self, depth: usize) -> Result<Value> {
        if depth > MAX_DEPTH {
            return Err(self.invalid("values are nested too deeply"));
        }
        let start = self.pos;
        let tag = self.byte()?;
        let mut value = Value::default();
        // An object gets its number before its contents, as in Ruby.
        value.val = match tag {
            NIL => ValueType::Null,
            TRUE => ValueType::Bool(true),
            FALSE => ValueType::Bool(false),
            FIXNUM => return Ok(Value::int(self.int()?.into())),
            SYMBOL | SYMBOL_LINK => ValueType::Symbol(self.symbol_after(tag)?),
            OBJECT_LINK => {
                let index = self.len()?;
                if index >= self.objects {
                    return Err(self.invalid("a link to an object that isn't there"));
                }
                ValueType::Link(index + 1)
            }
            IVARS => return self.with_ivars(depth),
            EXTENDED | USER_CLASS => return self.with_class(tag, depth),
            BIGNUM => {
                value.id = self.new_id();
                let sign = match self.byte()? {
                    b'+' => Sign::Plus,
                    b'-' => Sign::Minus,
                    _ => return Err(self.invalid("a number without a sign")),
                };
                let words = self.len()?;
                let digits = self.take(words.saturating_mul(2))?;
                ValueType::Bigint(BigInt::from_bytes_le(sign, digits))
            }
            FLOAT => {
                value.id = self.new_id();
                ValueType::Float(self.chunk()?.to_vec())
            }
            STRING => {
                value.id = self.new_id();
                ValueType::Bytes(self.chunk()?.to_vec())
            }
            REGEXP => {
                value.id = self.new_id();
                ValueType::Regexp {
                    source: self.chunk()?.to_vec(),
                    flags: self.byte()?,
                }
            }
            ARRAY => {
                value.id = self.new_id();
                self.array(depth)?
            }
            HASH | HASH_WITH_DEFAULT => {
                value.id = self.new_id();
                self.hash(tag == HASH_WITH_DEFAULT, depth)?
            }
            OBJECT | STRUCT => {
                value.class = self.symbol()?;
                value.id = self.new_id();
                let fields = self.fields(depth)?;
                if tag == OBJECT {
                    ValueType::Object(fields)
                } else {
                    ValueType::Struct(fields)
                }
            }
            CLASS | MODULE | OLD_MODULE => {
                value.id = self.new_id();
                let name = self.name()?;
                match tag {
                    CLASS => ValueType::Class(name),
                    MODULE => ValueType::Module(name),
                    _ => ValueType::OldModule(name),
                }
            }
            USER_DEFINED => {
                value.class = self.symbol()?;
                value.id = self.new_id();
                ValueType::UserDefined(self.chunk()?.to_vec())
            }
            USER_MARSHAL | DATA => {
                value.class = self.symbol()?;
                value.id = self.new_id();
                let inner = Box::new(self.value(depth + 1)?);
                if tag == DATA {
                    ValueType::Data(inner)
                } else {
                    ValueType::UserMarshal(inner)
                }
            }
            _ => {
                self.pos = start;
                return Err(self.invalid("an unknown type of value"));
            }
        };
        Ok(value)
    }

    fn array(&mut self, depth: usize) -> Result<ValueType> {
        let mut items = Vec::new();
        for _ in 0..self.len()? {
            items.push(self.value(depth + 1)?);
        }
        Ok(ValueType::Array(items))
    }

    fn hash(&mut self, has_default: bool, depth: usize) -> Result<ValueType> {
        let mut map = HashMap::default();
        for _ in 0..self.len()? {
            let key = self.value(depth + 1)?;
            map.entries.push((key, self.value(depth + 1)?));
        }
        if has_default {
            map.default = Some(Box::new(self.value(depth + 1)?));
        }
        Ok(ValueType::HashMap(map))
    }

    /// A value followed by its instance variables.
    fn with_ivars(&mut self, depth: usize) -> Result<Value> {
        match self.bytes.get(self.pos) {
            Some(&SYMBOL) => return Ok(Value::symbol(self.symbol_after(IVARS)?)),
            // This one is numbered after its instance variables.
            Some(&USER_DEFINED) => {
                self.pos += 1;
                let mut value = Value {
                    class: self.symbol()?,
                    val: ValueType::UserDefined(self.chunk()?.to_vec()),
                    ..Value::default()
                };
                value.ivars = self.fields(depth)?;
                value.id = self.new_id();
                return Ok(value);
            }
            _ => {}
        }
        let mut inner = self.value(depth + 1)?;
        if inner.id == 0 || !inner.ivars.is_empty() {
            return Err(self.invalid("instance variables on a value without them"));
        }
        inner.ivars = self.fields(depth)?;
        let mut ivars = inner.ivars.iter();
        let is_text = ivars.any(|(k, v)| k == UTF8_IVAR && v.as_bool().is_some());
        if let (true, ValueType::Bytes(bytes)) = (is_text, &mut inner.val) {
            match String::from_utf8(std::mem::take(bytes)) {
                Ok(text) => inner.val = ValueType::String(text),
                Err(e) => *bytes = e.into_bytes(),
            }
        }
        Ok(inner)
    }

    /// A value that was extended with a module, or whose class is a subclass
    /// of a basic type.
    fn with_class(&mut self, tag: u8, depth: usize) -> Result<Value> {
        let name = self.symbol()?;
        let mut inner = self.value(depth + 1)?;
        let is_basic = matches!(
            inner.val,
            ValueType::Bytes(_)
                | ValueType::Regexp { .. }
                | ValueType::Array(_)
                | ValueType::HashMap(_)
        );
        let fits = if tag == EXTENDED {
            inner.id != 0
        } else {
            is_basic && inner.class.is_empty() && inner.extensions.is_empty()
        };
        if !fits || !inner.ivars.is_empty() {
            return Err(self.invalid("a class on a value that can't have one"));
        }
        if tag == EXTENDED {
            inner.extensions.insert(0, name);
        } else {
            inner.class = name;
        }
        Ok(inner)
    }
}
