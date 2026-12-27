//! Custom pickle protocol 2 parser for Ren'Py save files.
//!
//! serde-pickle can't handle Ren'Py saves because it replaces unknown globals
//! with empty dicts, but RevertableList/RevertableSet are list/set subclasses
//! that need APPENDS to work. This parser handles those types natively.

use crate::engines::utils::MAX_DEPTH;
use crate::error::{format_err, Result};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::rc::Rc;

// Pickle opcodes we need for protocol 2
const PROTO: u8 = 0x80;
const STOP: u8 = b'.';
const MARK: u8 = b'(';
const POP: u8 = b'0';
const POP_MARK: u8 = b'1';
const DUP: u8 = b'2';
const NONE: u8 = b'N';
const NEWTRUE: u8 = 0x88;
const NEWFALSE: u8 = 0x89;
const INT: u8 = b'I';
const BININT: u8 = b'J';
const BININT1: u8 = b'K';
const BININT2: u8 = b'M';
const LONG1: u8 = 0x8a;
const FLOAT: u8 = b'F';
const BINFLOAT: u8 = b'G';
const STRING: u8 = b'S';
const BINSTRING: u8 = b'T';
const SHORT_BINSTRING: u8 = b'U';
const BINUNICODE: u8 = b'X';
// SHORT_BINUNICODE handled via SHORT_BINUNICODE_ alias below
const BINBYTES: u8 = b'B';
// SHORT_BINBYTES handled via SHORT_BINBYTES_ alias below
const EMPTY_LIST: u8 = b']';
const EMPTY_TUPLE: u8 = b')';
const EMPTY_DICT: u8 = b'}';
const LIST: u8 = b'l';
const TUPLE: u8 = b't';
const DICT: u8 = b'd';
const TUPLE1: u8 = 0x85;
const TUPLE2: u8 = 0x86;
const TUPLE3: u8 = 0x87;
const APPEND: u8 = b'a';
const APPENDS: u8 = b'e';
const SETITEM: u8 = b's';
const SETITEMS: u8 = b'u';
const BINGET: u8 = b'h';
const LONG_BINGET: u8 = b'j';
const BINPUT: u8 = b'q';
const LONG_BINPUT: u8 = b'r';
const GLOBAL: u8 = b'c';
const NEWOBJ: u8 = 0x81;
const REDUCE: u8 = b'R';
const BUILD: u8 = b'b';
const INST: u8 = b'i';
const OBJ: u8 = b'o';
// SETITEM_ is same as SETITEM
const BINPERSID: u8 = b'Q';
const EMPTY_SET: u8 = 0x8f;
const ADDITEMS: u8 = 0x90;
const FROZENSET: u8 = 0x91;
const MEMOIZE: u8 = 0x94;
const FRAME: u8 = 0x95;
const SHORT_BINUNICODE_: u8 = 0x8c;
const STACK_GLOBAL: u8 = 0x93;
const SHORT_BINBYTES_: u8 = b'C';
const BINUNICODE8: u8 = 0x8d;
const LONG4: u8 = 0x8b;

/// A list, dictionary or object that the save refers to from several places is
/// shown in full at the first one, and again elsewhere only up to this many
/// values: they often refer to each other, and a small file could otherwise
/// grow without end.
const REPEATED_VALUES: usize = 256;

/// The most the whole tree may take, in bytes of text and [`VALUE_SIZE`] for
/// each value.
const MAX_SHOWN: usize = 512 * 1024 * 1024;
const VALUE_SIZE: usize = 64;

const SHOWN_ELSEWHERE: &str = "<shown elsewhere>";
const TOO_DEEP: &str = "<nested too deeply to show>";

/// Internal value type that preserves list vs dict vs object distinction
/// during parsing, then converts to serde_json::Value at the end. Cheap to
/// copy: containers live in the VM's `nodes`, so that every reference to one
/// sees what is added to it later.
#[derive(Debug, Clone)]
enum PVal {
    None,
    Bool(bool),
    Int(i64),
    /// An integer beyond 64 bits, in hexadecimal.
    BigInt(Rc<str>),
    Float(f64),
    Str(Rc<str>),
    Bytes(Rc<[u8]>),
    /// A callable reference (GLOBAL): module.name
    Global(Rc<str>),
    /// A container: its index in the VM's `nodes`
    Node(usize),
}

#[derive(Debug)]
enum Node {
    List(Vec<PVal>),
    Tuple(Vec<PVal>),
    Dict(Vec<(PVal, PVal)>),
    /// Set of items
    Set(Vec<PVal>),
    /// A class instance: (class_name, attributes_dict or state)
    Object(Rc<str>, PVal),
}

/// Turns the parsed values into JSON.
struct Shower<'a> {
    nodes: &'a [Node],
    seen: Vec<bool>,
    /// How much [`MAX_SHOWN`] still allows.
    left: usize,
}

impl Shower<'_> {
    fn take(&mut self, amount: usize) -> Result<()> {
        self.left = self
            .left
            .checked_sub(amount)
            .ok_or("the save holds too much data to show")?;
        Ok(())
    }

    fn text(&mut self, text: String) -> Result<Value> {
        self.take(text.len())?;
        Ok(Value::String(text))
    }

    /// Count the values in `val` down from `left`; false if there are more.
    fn fits(&self, val: &PVal, left: &mut usize) -> bool {
        if *left == 0 {
            return false;
        }
        *left -= 1;
        let PVal::Node(index) = val else {
            return true;
        };
        match &self.nodes[*index] {
            Node::List(items) | Node::Tuple(items) | Node::Set(items) => {
                items.iter().all(|v| self.fits(v, left))
            }
            Node::Dict(pairs) => pairs
                .iter()
                .all(|(k, v)| self.fits(k, left) && self.fits(v, left)),
            Node::Object(_, state) => self.fits(state, left),
        }
    }

    fn json(&mut self, val: &PVal, depth: usize) -> Result<Value> {
        self.take(VALUE_SIZE)?;
        Ok(match val {
            PVal::None => Value::Null,
            PVal::Bool(b) => Value::Bool(*b),
            PVal::Int(n) => json!(n),
            PVal::Float(f) => json!(f),
            PVal::BigInt(s) | PVal::Str(s) => self.text(s.to_string())?,
            PVal::Bytes(b) => {
                // Try UTF-8 first, fall back to base64
                let text = match std::str::from_utf8(b) {
                    Ok(s) => s.to_string(),
                    Err(_) => format!(
                        "b64:{}",
                        base64::Engine::encode(&base64::engine::general_purpose::STANDARD, b)
                    ),
                };
                self.text(text)?
            }
            PVal::Global(name) => self.text(format!("<global:{name}>"))?,
            PVal::Node(index) => {
                if depth == MAX_DEPTH {
                    return self.text(TOO_DEEP.into());
                }
                let seen = std::mem::replace(&mut self.seen[*index], true);
                if seen && !self.fits(val, &mut { REPEATED_VALUES }) {
                    return self.text(SHOWN_ELSEWHERE.into());
                }
                let nodes = self.nodes;
                match &nodes[*index] {
                    Node::List(items) | Node::Tuple(items) | Node::Set(items) => Value::Array(
                        items
                            .iter()
                            .map(|v| self.json(v, depth + 1))
                            .collect::<Result<_>>()?,
                    ),
                    Node::Dict(pairs) => {
                        let mut map = Map::new();
                        self.pairs(pairs, &mut map, depth + 1)?;
                        Value::Object(map)
                    }
                    Node::Object(class_name, state) => {
                        // Convert state to JSON, merge class name in
                        let mut map = Map::new();
                        map.insert("__class__".into(), self.text(class_name.to_string())?);
                        match state {
                            PVal::None => {}
                            PVal::Node(i) if matches!(nodes[*i], Node::Dict(_)) => {
                                self.seen[*i] = true;
                                if let Node::Dict(pairs) = &nodes[*i] {
                                    self.pairs(pairs, &mut map, depth + 1)?;
                                }
                            }
                            other => {
                                map.insert("__state__".into(), self.json(other, depth + 1)?);
                            }
                        }
                        Value::Object(map)
                    }
                }
            }
        })
    }

    fn pairs(
        &mut self,
        pairs: &[(PVal, PVal)],
        map: &mut Map<String, Value>,
        depth: usize,
    ) -> Result<()> {
        for (k, v) in pairs {
            let key = match k {
                PVal::Str(s) => s.to_string(),
                PVal::Bytes(b) => String::from_utf8_lossy(b).to_string(),
                PVal::None => "None".to_string(),
                other => self.json(other, depth)?.to_string(),
            };
            self.take(key.len())?;
            let value = self.json(v, depth)?;
            map.insert(key, value);
        }
        Ok(())
    }
}

/// A little-endian signed integer of any length, as pickle's LONG1 and LONG4
/// store it.
fn long(bytes: &[u8]) -> PVal {
    let negative = bytes.last().is_some_and(|b| b & 0x80 != 0);
    let fill = if negative { 0xFF } else { 0 };
    if bytes.iter().skip(8).all(|&b| b == fill)
        && (bytes.len() <= 8 || (bytes[7] & 0x80 != 0) == negative)
    {
        let mut n = [fill; 8];
        for (to, from) in n.iter_mut().zip(bytes) {
            *to = *from;
        }
        return PVal::Int(i64::from_le_bytes(n));
    }
    let mut digits = bytes.to_vec();
    if negative {
        // Two's complement: invert and add one.
        let mut carry = true;
        for b in &mut digits {
            (*b, carry) = (!*b).overflowing_add(u8::from(carry));
        }
    }
    let hex: String = digits.iter().rev().map(|b| format!("{b:02x}")).collect();
    let sign = if negative { "-" } else { "" };
    PVal::BigInt(format!("{sign}0x{}", hex.trim_start_matches('0')).into())
}

struct PickleVM<'a> {
    data: &'a [u8],
    pos: usize,
    stack: Vec<PVal>,
    nodes: Vec<Node>,
    memo: HashMap<u32, PVal>,
    /// Mark stack — positions in `stack` where MARK was placed
    marks: Vec<usize>,
}

impl<'a> PickleVM<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            stack: Vec::new(),
            nodes: Vec::new(),
            memo: HashMap::new(),
            marks: Vec::new(),
        }
    }

    fn read_u8(&mut self) -> Result<u8> {
        if self.pos >= self.data.len() {
            return Err("unexpected EOF".into());
        }
        let b = self.data[self.pos];
        self.pos += 1;
        Ok(b)
    }

    fn read_u16_le(&mut self) -> Result<u16> {
        if self.pos + 2 > self.data.len() {
            return Err("unexpected EOF reading u16".into());
        }
        let v = u16::from_le_bytes([self.data[self.pos], self.data[self.pos + 1]]);
        self.pos += 2;
        Ok(v)
    }

    fn read_i32_le(&mut self) -> Result<i32> {
        if self.pos + 4 > self.data.len() {
            return Err("unexpected EOF reading i32".into());
        }
        let v = i32::from_le_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
        ]);
        self.pos += 4;
        Ok(v)
    }

    fn read_u32_le(&mut self) -> Result<u32> {
        if self.pos + 4 > self.data.len() {
            return Err("unexpected EOF reading u32".into());
        }
        let v = u32::from_le_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
        ]);
        self.pos += 4;
        Ok(v)
    }

    fn read_u64_le(&mut self) -> Result<u64> {
        if self.pos + 8 > self.data.len() {
            return Err("unexpected EOF reading u64".into());
        }
        let v = u64::from_le_bytes([
            self.data[self.pos],
            self.data[self.pos + 1],
            self.data[self.pos + 2],
            self.data[self.pos + 3],
            self.data[self.pos + 4],
            self.data[self.pos + 5],
            self.data[self.pos + 6],
            self.data[self.pos + 7],
        ]);
        self.pos += 8;
        Ok(v)
    }

    fn read_bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        if n > self.data.len() - self.pos {
            return Err(format_err!(
                "unexpected EOF reading {n} bytes at 0x{:X}",
                self.pos
            ));
        }
        let slice = &self.data[self.pos..self.pos + n];
        self.pos += n;
        Ok(slice)
    }

    fn read_line(&mut self) -> Result<&'a [u8]> {
        let start = self.pos;
        while self.pos < self.data.len() {
            if self.data[self.pos] == b'\n' {
                let line = &self.data[start..self.pos];
                self.pos += 1; // skip newline
                return Ok(line);
            }
            self.pos += 1;
        }
        Err("unexpected EOF reading line".into())
    }

    fn pop(&mut self) -> Result<PVal> {
        self.stack.pop().ok_or_else(|| "stack underflow".into())
    }

    fn push_node(&mut self, node: Node) {
        self.stack.push(PVal::Node(self.nodes.len()));
        self.nodes.push(node);
    }

    fn push_str(&mut self, s: &str) {
        self.stack.push(PVal::Str(s.into()));
    }

    /// The container on top of the stack; for an instance of a container
    /// class, the container inside it. `None` for any other value.
    fn top_container(&mut self) -> Result<Option<&mut Node>> {
        let Some(top) = self.stack.last() else {
            return Err("stack empty".into());
        };
        let PVal::Node(mut index) = *top else {
            return Ok(None);
        };
        if let Node::Object(_, PVal::Node(inner)) = self.nodes[index] {
            index = inner;
        }
        Ok(Some(&mut self.nodes[index]))
    }

    /// Pop items from stack back to the last MARK
    fn pop_mark(&mut self) -> Result<Vec<PVal>> {
        let mark_pos = self.marks.pop().ok_or("no mark on stack")?;
        if mark_pos > self.stack.len() {
            return Err("stack underflow below a mark".into());
        }
        let items = self.stack.split_off(mark_pos);
        Ok(items)
    }

    /// An empty container for the classes that are, or extend, a Python
    /// container.
    fn container(module: &str, name: &str) -> Option<Node> {
        match (module, name) {
            // Ren'Py revertable types → map to their Python base types
            ("renpy.revertable", "RevertableList") | ("builtins" | "__builtin__", "list") => {
                Some(Node::List(Vec::new()))
            }
            ("renpy.revertable", "RevertableDict") | ("builtins" | "__builtin__", "dict") => {
                Some(Node::Dict(Vec::new()))
            }
            ("renpy.revertable", "RevertableSet")
            | ("builtins" | "__builtin__", "set" | "frozenset") => Some(Node::Set(Vec::new())),
            _ => None,
        }
    }

    /// Push the result of calling `callable` with `args`.
    fn call(&mut self, callable: &PVal, args: PVal) {
        let PVal::Global(name) = callable else {
            return self.push_node(Node::Dict(Vec::new()));
        };
        let (module, class) = name.rsplit_once('.').unwrap_or(("", name));
        if let Some(mut node) = Self::container(module, class) {
            // set([1, 2]) and list((1, 2)) carry their contents.
            if let Some(items) = self.first_items(&args) {
                match &mut node {
                    Node::List(to) | Node::Set(to) => *to = items,
                    _ => {}
                }
            }
            self.push_node(node);
        } else if (module, class) == ("builtins", "bytearray")
            || (module, class) == ("__builtin__", "bytearray")
        {
            self.stack.push(PVal::Bytes([].into()));
        } else {
            self.push_node(Node::Object(Rc::clone(name), args));
        }
    }

    /// The contents of the list, tuple or set that is the first of `args`.
    fn first_items(&self, args: &PVal) -> Option<Vec<PVal>> {
        let node = |val: &PVal| match val {
            PVal::Node(i) => Some(&self.nodes[*i]),
            _ => None,
        };
        let Node::Tuple(args) = node(args)? else {
            return None;
        };
        match node(args.first()?)? {
            Node::List(items) | Node::Tuple(items) | Node::Set(items) => Some(items.clone()),
            _ => None,
        }
    }

    /// Execute the pickle VM and return the result
    fn execute(mut self) -> Result<Value> {
        loop {
            if self.pos >= self.data.len() {
                return Err("unexpected end of pickle stream".into());
            }
            let opcode = self.read_u8()?;

            match opcode {
                PROTO => {
                    let _version = self.read_u8()?;
                }

                STOP => {
                    let result = self.pop()?;
                    return Shower {
                        seen: vec![false; self.nodes.len()],
                        nodes: &self.nodes,
                        left: MAX_SHOWN,
                    }
                    .json(&result, 0);
                }

                FRAME => {
                    // Protocol 4 frame — just skip the 8-byte frame length
                    let _len = self.read_u64_le()?;
                }

                // === Constants ===
                NONE => self.stack.push(PVal::None),
                NEWTRUE => self.stack.push(PVal::Bool(true)),
                NEWFALSE => self.stack.push(PVal::Bool(false)),

                // === Integers ===
                INT => {
                    let line = self.read_line()?;
                    let s = std::str::from_utf8(line)
                        .map_err(|_| "invalid utf8 in INT")?
                        .trim_end_matches('\r');
                    if s == "00" {
                        self.stack.push(PVal::Bool(false));
                    } else if s == "01" {
                        self.stack.push(PVal::Bool(true));
                    } else {
                        self.stack.push(match s.parse() {
                            Ok(n) => PVal::Int(n),
                            Err(e)
                                if *e.kind() == std::num::IntErrorKind::PosOverflow
                                    || *e.kind() == std::num::IntErrorKind::NegOverflow =>
                            {
                                PVal::BigInt(s.into())
                            }
                            Err(_) => return Err(format_err!("invalid INT: {s}")),
                        });
                    }
                }
                BININT => {
                    let n = self.read_i32_le()?;
                    self.stack.push(PVal::Int(n as i64));
                }
                BININT1 => {
                    let n = self.read_u8()?;
                    self.stack.push(PVal::Int(n as i64));
                }
                BININT2 => {
                    let n = self.read_u16_le()?;
                    self.stack.push(PVal::Int(n as i64));
                }
                LONG1 => {
                    let nbytes = self.read_u8()? as usize;
                    let bytes = self.read_bytes(nbytes)?;
                    self.stack.push(long(bytes));
                }
                LONG4 => {
                    let nbytes = self.read_u32_le()? as usize;
                    let bytes = self.read_bytes(nbytes)?;
                    self.stack.push(long(bytes));
                }

                // === Floats ===
                FLOAT => {
                    let line = self.read_line()?;
                    let s = std::str::from_utf8(line)
                        .map_err(|_| "invalid utf8 in FLOAT")?
                        .trim_end_matches('\r');
                    let f: f64 = s.parse().map_err(|_| format!("invalid FLOAT: {s}"))?;
                    self.stack.push(PVal::Float(f));
                }
                BINFLOAT => {
                    let bits = self.read_u64_le()?;
                    // BINFLOAT is big-endian in pickle!
                    let be_bytes = bits.to_le_bytes();
                    let f = f64::from_be_bytes(be_bytes);
                    self.stack.push(PVal::Float(f));
                }

                // === Strings / Unicode / Bytes ===
                STRING => {
                    let line = self.read_line()?;
                    let s = std::str::from_utf8(line).map_err(|_| "invalid utf8 in STRING")?;
                    // Strip quotes
                    let s = s.trim_end_matches('\r');
                    let s = if s.len() >= 2
                        && ((s.starts_with('\'') && s.ends_with('\''))
                            || (s.starts_with('"') && s.ends_with('"')))
                    {
                        &s[1..s.len() - 1]
                    } else {
                        s
                    };
                    self.push_str(s);
                }
                SHORT_BINSTRING => {
                    let len = self.read_u8()? as usize;
                    let bytes = self.read_bytes(len)?;
                    // In protocol 2, SHORT_BINSTRING is bytes (Python 2 str)
                    // Try as UTF-8 for compatibility
                    match std::str::from_utf8(bytes) {
                        Ok(s) => self.push_str(s),
                        Err(_) => self.stack.push(PVal::Bytes(bytes.into())),
                    }
                }
                BINSTRING => {
                    let len = usize::try_from(self.read_i32_le()?)
                        .map_err(|_| "negative string length")?;
                    let bytes = self.read_bytes(len)?;
                    match std::str::from_utf8(bytes) {
                        Ok(s) => self.push_str(s),
                        Err(_) => self.stack.push(PVal::Bytes(bytes.into())),
                    }
                }
                BINUNICODE => {
                    let len = self.read_u32_le()? as usize;
                    let bytes = self.read_bytes(len)?;
                    let s = String::from_utf8_lossy(bytes);
                    self.push_str(&s);
                }
                SHORT_BINUNICODE_ => {
                    let len = self.read_u8()? as usize;
                    let bytes = self.read_bytes(len)?;
                    let s = String::from_utf8_lossy(bytes);
                    self.push_str(&s);
                }
                BINUNICODE8 => {
                    let len = self.read_u64_le()? as usize;
                    let bytes = self.read_bytes(len)?;
                    let s = String::from_utf8_lossy(bytes);
                    self.push_str(&s);
                }
                SHORT_BINBYTES_ => {
                    let len = self.read_u8()? as usize;
                    let bytes = self.read_bytes(len)?;
                    self.stack.push(PVal::Bytes(bytes.into()));
                }
                BINBYTES => {
                    let len = self.read_u32_le()? as usize;
                    let bytes = self.read_bytes(len)?;
                    self.stack.push(PVal::Bytes(bytes.into()));
                }

                // === Collections ===
                EMPTY_LIST => self.push_node(Node::List(Vec::new())),
                EMPTY_TUPLE => self.push_node(Node::Tuple(Vec::new())),
                EMPTY_DICT => self.push_node(Node::Dict(Vec::new())),
                EMPTY_SET => self.push_node(Node::Set(Vec::new())),

                LIST => {
                    let items = self.pop_mark()?;
                    self.push_node(Node::List(items));
                }
                TUPLE => {
                    let items = self.pop_mark()?;
                    self.push_node(Node::Tuple(items));
                }
                DICT => {
                    let items = self.pop_mark()?;
                    let mut pairs = Vec::new();
                    for [key, value] in items.as_chunks::<2>().0 {
                        pairs.push((key.clone(), value.clone()));
                    }
                    self.push_node(Node::Dict(pairs));
                }

                TUPLE1 => {
                    let a = self.pop()?;
                    self.push_node(Node::Tuple(vec![a]));
                }
                TUPLE2 => {
                    let b = self.pop()?;
                    let a = self.pop()?;
                    self.push_node(Node::Tuple(vec![a, b]));
                }
                TUPLE3 => {
                    let c = self.pop()?;
                    let b = self.pop()?;
                    let a = self.pop()?;
                    self.push_node(Node::Tuple(vec![a, b, c]));
                }

                FROZENSET => {
                    let items = self.pop_mark()?;
                    self.push_node(Node::Set(items));
                }

                APPEND => {
                    let item = self.pop()?;
                    if let Some(Node::List(items)) = self.top_container()? {
                        items.push(item);
                    }
                }
                APPENDS => {
                    let items = self.pop_mark()?;
                    if let Some(Node::List(existing)) = self.top_container()? {
                        existing.extend(items);
                    }
                }

                SETITEM => {
                    let val = self.pop()?;
                    let key = self.pop()?;
                    if let Some(Node::Dict(pairs)) = self.top_container()? {
                        pairs.push((key, val));
                    }
                }
                SETITEMS => {
                    let items = self.pop_mark()?;
                    if let Some(Node::Dict(pairs)) = self.top_container()? {
                        for [key, value] in items.as_chunks::<2>().0 {
                            pairs.push((key.clone(), value.clone()));
                        }
                    }
                }

                ADDITEMS => {
                    let items = self.pop_mark()?;
                    if let Some(Node::Set(existing)) = self.top_container()? {
                        existing.extend(items);
                    }
                }

                // === Mark ===
                MARK => {
                    self.marks.push(self.stack.len());
                }

                POP => {
                    self.pop()?;
                }
                POP_MARK => {
                    let _items = self.pop_mark()?;
                }
                DUP => {
                    let top = self.stack.last().ok_or("stack empty for DUP")?.clone();
                    self.stack.push(top);
                }

                // === Memo ===
                BINPUT => {
                    let idx = self.read_u8()? as u32;
                    let val = self.stack.last().ok_or("stack empty for BINPUT")?.clone();
                    self.memo.insert(idx, val);
                }
                LONG_BINPUT => {
                    let idx = self.read_u32_le()?;
                    let val = self
                        .stack
                        .last()
                        .ok_or("stack empty for LONG_BINPUT")?
                        .clone();
                    self.memo.insert(idx, val);
                }
                MEMOIZE => {
                    let idx = self.memo.len() as u32;
                    let val = self.stack.last().ok_or("stack empty for MEMOIZE")?.clone();
                    self.memo.insert(idx, val);
                }
                BINGET => {
                    let idx = self.read_u8()? as u32;
                    let val = self
                        .memo
                        .get(&idx)
                        .ok_or_else(|| format!("memo key {idx} not found"))?
                        .clone();
                    self.stack.push(val);
                }
                LONG_BINGET => {
                    let idx = self.read_u32_le()?;
                    let val = self
                        .memo
                        .get(&idx)
                        .ok_or_else(|| format!("memo key {idx} not found"))?
                        .clone();
                    self.stack.push(val);
                }

                // === Class / Object ===
                GLOBAL => {
                    let module_line = self.read_line()?;
                    let name_line = self.read_line()?;
                    let module = std::str::from_utf8(module_line)
                        .map_err(|_| "invalid utf8 in GLOBAL module")?
                        .trim_end_matches('\r');
                    let name = std::str::from_utf8(name_line)
                        .map_err(|_| "invalid utf8 in GLOBAL name")?
                        .trim_end_matches('\r');
                    self.stack
                        .push(PVal::Global(format!("{module}.{name}").into()));
                }

                STACK_GLOBAL => {
                    let name = self.pop()?;
                    let module = self.pop()?;
                    let (m, n) = match (&module, &name) {
                        (PVal::Str(m), PVal::Str(n)) => (&**m, &**n),
                        _ => ("?", "?"),
                    };
                    self.stack.push(PVal::Global(format!("{m}.{n}").into()));
                }

                NEWOBJ => {
                    let args = self.pop()?;
                    let cls = self.pop()?;
                    self.call(&cls, args);
                }

                REDUCE => {
                    let args = self.pop()?;
                    let callable = self.pop()?;
                    let reconstructor = matches!(&callable, PVal::Global(name)
                        if matches!(&**name, "copyreg._reconstructor" | "copy_reg._reconstructor"));
                    if !reconstructor {
                        self.call(&callable, args);
                        continue;
                    }
                    // _reconstructor(cls, base, state)
                    // The result should be base-type instance
                    let items = match args {
                        PVal::Node(i) => match &self.nodes[i] {
                            Node::Tuple(items) => items.as_slice(),
                            _ => &[],
                        },
                        _ => &[],
                    };
                    let [cls, base, ..] = items else {
                        self.push_node(Node::Dict(Vec::new()));
                        continue;
                    };
                    let class_name = match cls {
                        PVal::Global(n) => Rc::clone(n),
                        _ => "unknown".into(),
                    };
                    let instance = match base {
                        PVal::Global(n) if n.contains("list") => Node::List(Vec::new()),
                        PVal::Global(n) if n.contains("set") => Node::Set(Vec::new()),
                        _ => Node::Dict(Vec::new()),
                    };
                    let state = PVal::Node(self.nodes.len());
                    self.nodes.push(instance);
                    self.push_node(Node::Object(class_name, state));
                }

                BUILD => {
                    let state = self.pop()?;
                    let Some(top) = self.stack.last_mut() else {
                        return Err("stack empty".into());
                    };
                    let PVal::Node(object) = *top else {
                        *top = state;
                        continue;
                    };
                    // __setstate__ takes a dict, or (dict, slots_dict)
                    let new_pairs = match state {
                        PVal::Node(i) => match &self.nodes[i] {
                            Node::Dict(pairs) => Some(pairs.clone()),
                            Node::Tuple(items) => match items.first() {
                                Some(PVal::Node(i)) => match &self.nodes[*i] {
                                    Node::Dict(pairs) => Some(pairs.clone()),
                                    _ => None,
                                },
                                _ => None,
                            },
                            _ => None,
                        },
                        _ => None,
                    };
                    let is_object = matches!(self.nodes[object], Node::Object(..));
                    match (self.top_container()?, new_pairs) {
                        (Some(Node::Dict(pairs)), Some(new_pairs)) => pairs.extend(new_pairs),
                        _ if is_object => {
                            if let Node::Object(_, inner) = &mut self.nodes[object] {
                                *inner = state;
                            }
                        }
                        // A list's own attributes matter less than its items.
                        _ => {}
                    }
                }

                INST => {
                    let module_line = self.read_line()?;
                    let name_line = self.read_line()?;
                    let module = std::str::from_utf8(module_line)
                        .unwrap_or("?")
                        .trim_end_matches('\r');
                    let name = std::str::from_utf8(name_line)
                        .unwrap_or("?")
                        .trim_end_matches('\r');
                    let args = self.pop_mark()?;
                    let class_name = format!("{module}.{name}").into();
                    let state = PVal::Node(self.nodes.len());
                    self.nodes.push(Node::Tuple(args));
                    self.push_node(Node::Object(class_name, state));
                }

                OBJ => {
                    let mut args = self.pop_mark()?;
                    let cls = if !args.is_empty() {
                        args.remove(0)
                    } else {
                        PVal::None
                    };
                    let class_name = match cls {
                        PVal::Global(n) => n,
                        _ => "unknown".into(),
                    };
                    let state = PVal::Node(self.nodes.len());
                    self.nodes.push(Node::Tuple(args));
                    self.push_node(Node::Object(class_name, state));
                }

                BINPERSID => {
                    let _pid = self.pop()?;
                    // Persistent references — we can't resolve these without the
                    // Ren'Py runtime, so just push a placeholder
                    self.push_str("<persistent_ref>");
                }

                _ => {
                    return Err(format_err!(
                        "unsupported pickle opcode 0x{:02X} at offset 0x{:X}",
                        opcode,
                        self.pos - 1
                    ));
                }
            }
        }
    }
}

/// Parse pickle bytes into a serde_json::Value.
pub fn parse_pickle(data: &[u8]) -> Result<Value> {
    PickleVM::new(data).execute()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_pickles_are_errors() {
        let mut huge = vec![BINUNICODE8];
        huge.extend(u64::MAX.to_le_bytes());
        for bytes in [
            &b""[..],
            b"0.",                 // nothing to pop
            b"N(0t.",              // popped below the mark
            b"T\xff\xff\xff\xff.", // a negative length
            b"X\x09\0\0\0abc.",    // cut off
            b"e.",                 // no mark
            &huge,
        ] {
            assert!(parse_pickle(bytes).is_err(), "{bytes:?}");
        }
        assert_eq!(parse_pickle(b"S'\n.").unwrap(), json!("'"));
        assert_eq!(parse_pickle(b"S'a'\n.").unwrap(), json!("a"));
    }

    #[test]
    fn shared_values_show_everywhere() {
        // {"a": L, "b": L} with L = [7], remembered before it was filled.
        let shared = b"}(U\x01a]q\x01K\x07aU\x01bh\x01u.";
        assert_eq!(parse_pickle(shared).unwrap(), json!({"a": [7], "b": [7]}));
        // A list that holds itself.
        let endless = parse_pickle(b"]q\x01h\x01a.").unwrap();
        assert_eq!(endless, json!([SHOWN_ELSEWHERE]));
    }

    #[test]
    fn values_that_repeat_each_other_stay_small() {
        // (x, x) of (x, x) of ...: 2^60 values in 300 bytes.
        let mut bytes = b"N".to_vec();
        for _ in 0..60 {
            bytes.extend([BINPUT, 0, BINGET, 0, TUPLE2]);
        }
        bytes.push(STOP);
        assert!(parse_pickle(&bytes).unwrap().to_string().len() < 100_000);
    }

    #[test]
    fn deep_nesting_is_cut_off() {
        let mut bytes = b"N".to_vec();
        bytes.extend([TUPLE1; 100_000]);
        bytes.push(STOP);
        let shown = parse_pickle(&bytes).unwrap().to_string();
        assert!(shown.contains(TOO_DEEP) && shown.len() < 1000);
    }

    #[test]
    fn integers_of_any_size_are_shown() {
        let show = |bytes: &[u8]| {
            let mut pickle = vec![LONG1, bytes.len() as u8];
            pickle.extend(bytes);
            pickle.push(STOP);
            parse_pickle(&pickle).unwrap()
        };
        assert_eq!(show(&[]), json!(0));
        assert_eq!(show(&[0xFF]), json!(-1));
        assert_eq!(show(&[0, 1]), json!(256));
        assert_eq!(show(&i64::MIN.to_le_bytes()), json!(i64::MIN));
        assert_eq!(show(&[1, 0, 0, 0, 0, 0, 0, 0, 0]), json!(1));
        assert_eq!(
            show(&[0, 0, 0, 0, 0, 0, 0, 0x80, 0]),
            json!("0x8000000000000000")
        );
        assert_eq!(
            show(&[0, 0, 0, 0, 0, 0, 0, 0, 0xFF]),
            json!("-0x10000000000000000")
        );
        assert_eq!(
            parse_pickle(b"I99999999999999999999\n.").unwrap(),
            json!("99999999999999999999")
        );
    }

    #[test]
    fn instances_keep_their_class_and_state() {
        let object = b"ccopy_reg\n_reconstructor\n(cstore\nHero\nc__builtin__\nobject\nNtR\
            }U\x02hpK\x05sb.";
        assert_eq!(
            parse_pickle(object).unwrap(),
            json!({"__class__": "store.Hero", "hp": 5})
        );
        let list = b"crenpy.revertable\nRevertableList\n)\x81(K\x01K\x02e.";
        assert_eq!(parse_pickle(list).unwrap(), json!([1, 2]));
        let set = b"crenpy.revertable\nRevertableSet\n(]K\x01atR.";
        assert_eq!(parse_pickle(set).unwrap(), json!([1]));
    }
}
