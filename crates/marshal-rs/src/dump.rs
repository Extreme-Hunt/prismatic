use crate::constants::*;
use crate::types::{Fields, Value, ValueType};
use num_bigint::{BigInt, Sign};
use std::collections::HashMap;
use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum DumpError {
    #[error("the data refers to an object that is no longer in it")]
    BrokenLink,
    #[error("a value is too large for Ruby's Marshal format")]
    TooLarge,
}

type Result<T = ()> = std::result::Result<T, DumpError>;

/// Write `value` the way Ruby's `Marshal.dump` does.
pub fn dump(value: &Value) -> Result<Vec<u8>> {
    let mut dumper = Dumper {
        out: VERSION.to_vec(),
        symbols: HashMap::new(),
        objects: 0,
        numbers: HashMap::new(),
    };
    dumper.value(value)?;
    Ok(dumper.out)
}

pub(crate) fn write_int(n: i32, out: &mut Vec<u8>) {
    match n {
        0 => out.push(0),
        1..=122 => out.push(n as u8 + 5),
        -123..=-1 => out.push((n - 5) as u8),
        _ => {
            // As few bytes as give the number back when the rest is filled
            // up with its sign; their count is negative for a negative
            // number.
            let bytes = n.to_le_bytes();
            let fill = if n < 0 { 0xff } else { 0 };
            let len = 4 - bytes.iter().rev().take_while(|b| **b == fill).count();
            let count = if n < 0 { -(len as i8) } else { len as i8 };
            out.push(count as u8);
            out.extend(&bytes[..len]);
        }
    }
}

struct Dumper {
    out: Vec<u8>,
    symbols: HashMap<String, usize>,
    /// How many objects have been written; the next one's number.
    objects: usize,
    /// The number each [`Value::id`] was written under.
    numbers: HashMap<usize, usize>,
}

impl Dumper {
    fn len(&mut self, len: usize) -> Result {
        let len = i32::try_from(len).map_err(|_| DumpError::TooLarge)?;
        write_int(len, &mut self.out);
        Ok(())
    }

    fn chunk(&mut self, bytes: &[u8]) -> Result {
        self.len(bytes.len())?;
        self.out.extend(bytes);
        Ok(())
    }

    fn symbol(&mut self, name: &str) -> Result {
        if let Some(&number) = self.symbols.get(name) {
            self.out.push(SYMBOL_LINK);
            return self.len(number);
        }
        if !name.is_ascii() {
            self.out.push(IVARS);
        }
        self.out.push(SYMBOL);
        self.chunk(name.as_bytes())?;
        self.symbols.insert(name.to_string(), self.symbols.len());
        if !name.is_ascii() {
            self.len(1)?;
            self.symbol(UTF8_IVAR)?;
            self.out.push(TRUE);
        }
        Ok(())
    }

    fn fields(&mut self, fields: &Fields) -> Result {
        self.len(fields.len())?;
        for (name, value) in fields {
            self.symbol(name)?;
            self.value(value)?;
        }
        Ok(())
    }

    fn bignum(&mut self, n: &BigInt) -> Result {
        let (sign, mut bytes) = n.to_bytes_le();
        // Counted in 16-bit words.
        if bytes.len() % 2 == 1 {
            bytes.push(0);
        }
        self.out.push(BIGNUM);
        self.out.push(if sign == Sign::Minus { b'-' } else { b'+' });
        self.len(bytes.len() / 2)?;
        self.out.extend(bytes);
        Ok(())
    }

    /// Give `value` the next number, for links to it.
    fn number(&mut self, value: &Value) {
        if value.id != 0 {
            self.numbers.insert(value.id, self.objects);
        }
        self.objects += 1;
    }

    fn link(&mut self, id: usize) -> Result {
        let number = *self.numbers.get(&id).ok_or(DumpError::BrokenLink)?;
        self.out.push(OBJECT_LINK);
        self.len(number)
    }

    fn value(&mut self, value: &Value) -> Result {
        match &value.val {
            ValueType::Null => self.out.push(NIL),
            ValueType::Bool(true) => self.out.push(TRUE),
            ValueType::Bool(false) => self.out.push(FALSE),
            ValueType::Integer(n) if FIXNUM_RANGE.contains(&i64::from(*n)) => {
                self.out.push(FIXNUM);
                write_int(*n, &mut self.out);
            }
            ValueType::Symbol(name) => self.symbol(name)?,
            ValueType::Link(id) => self.link(*id)?,
            _ if self.numbers.contains_key(&value.id) => self.link(value.id)?,
            _ => self.object(value)?,
        }
        Ok(())
    }

    fn object(&mut self, value: &Value) -> Result {
        // Ruby numbers a `_dump` object after its instance variables.
        let numbered_last = matches!(value.val, ValueType::UserDefined(_));
        if !numbered_last {
            self.number(value);
        }
        let has_ivars = !value.ivars.is_empty();
        if has_ivars {
            self.out.push(IVARS);
        }
        for module in &value.extensions {
            self.out.push(EXTENDED);
            self.symbol(module)?;
        }
        let is_base_type = matches!(
            value.val,
            ValueType::String(_)
                | ValueType::Bytes(_)
                | ValueType::Regexp { .. }
                | ValueType::Array(_)
                | ValueType::HashMap(_)
        );
        if is_base_type && !value.class.is_empty() {
            self.out.push(USER_CLASS);
            self.symbol(&value.class)?;
        }
        match &value.val {
            ValueType::Null | ValueType::Bool(_) | ValueType::Symbol(_) | ValueType::Link(_) => {
                unreachable!("written by `value`")
            }
            ValueType::Integer(n) => self.bignum(&(*n).into())?,
            ValueType::Bigint(n) => self.bignum(n)?,
            ValueType::Float(digits) => {
                self.out.push(FLOAT);
                self.chunk(digits)?;
            }
            ValueType::String(text) => {
                self.out.push(STRING);
                self.chunk(text.as_bytes())?;
            }
            ValueType::Bytes(bytes) => {
                self.out.push(STRING);
                self.chunk(bytes)?;
            }
            ValueType::Regexp { source, flags } => {
                self.out.push(REGEXP);
                self.chunk(source)?;
                self.out.push(*flags);
            }
            ValueType::Array(items) => {
                self.out.push(ARRAY);
                self.len(items.len())?;
                for item in items {
                    self.value(item)?;
                }
            }
            ValueType::HashMap(map) => {
                self.out.push(if map.default.is_some() {
                    HASH_WITH_DEFAULT
                } else {
                    HASH
                });
                self.len(map.entries.len())?;
                for (key, item) in &map.entries {
                    self.value(key)?;
                    self.value(item)?;
                }
                if let Some(default) = &map.default {
                    self.value(default)?;
                }
            }
            ValueType::Object(fields) => {
                self.out.push(OBJECT);
                self.symbol(&value.class)?;
                self.fields(fields)?;
            }
            ValueType::Struct(fields) => {
                self.out.push(STRUCT);
                self.symbol(&value.class)?;
                self.fields(fields)?;
            }
            ValueType::Class(name) => {
                self.out.push(CLASS);
                self.chunk(name.as_bytes())?;
            }
            ValueType::Module(name) => {
                self.out.push(MODULE);
                self.chunk(name.as_bytes())?;
            }
            ValueType::OldModule(name) => {
                self.out.push(OLD_MODULE);
                self.chunk(name.as_bytes())?;
            }
            ValueType::UserDefined(bytes) => {
                self.out.push(USER_DEFINED);
                self.symbol(&value.class)?;
                self.chunk(bytes)?;
            }
            ValueType::UserMarshal(inner) => {
                self.out.push(USER_MARSHAL);
                self.symbol(&value.class)?;
                self.value(inner)?;
            }
            ValueType::Data(inner) => {
                self.out.push(DATA);
                self.symbol(&value.class)?;
                self.value(inner)?;
            }
        }
        if has_ivars {
            self.fields(&value.ivars)?;
        }
        if numbered_last {
            self.number(value);
        }
        Ok(())
    }
}
