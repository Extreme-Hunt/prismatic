//! Custom pickle parser for Ren'Py save files, and edits of single values in
//! them (see [`Pickle::edit`]).
//!
//! serde-pickle can't handle Ren'Py saves because it replaces unknown globals
//! with empty dicts, but RevertableList/RevertableSet are list/set subclasses
//! that need APPENDS to work. This parser handles those types natively.

use crate::engines::utils::MAX_DEPTH;
use crate::error::{format_err, CoreError, Result};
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
const BINBYTES8: u8 = 0x8e;
const NEWOBJ_EX: u8 = 0x92;
const BYTEARRAY8: u8 = 0x96;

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

/// Where the pickle pushes a simple value: the bytes `start..end`.
#[derive(Debug, Clone, Copy, PartialEq)]
struct At {
    start: usize,
    end: usize,
    /// The bytes also remember the value for use elsewhere in the pickle, so
    /// they have to stay.
    keep: bool,
}

/// A value and, for a simple one, where it is.
#[derive(Debug, Clone)]
struct Slot {
    val: PVal,
    at: Option<At>,
}

impl From<PVal> for Slot {
    fn from(val: PVal) -> Self {
        Self { val, at: None }
    }
}

#[derive(Debug)]
enum Node {
    List(Vec<Slot>),
    Tuple(Vec<Slot>),
    Dict(Vec<(PVal, Slot)>),
    /// Set of items
    Set(Vec<Slot>),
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
                items.iter().all(|v| self.fits(&v.val, left))
            }
            Node::Dict(pairs) => pairs
                .iter()
                .all(|(k, v)| self.fits(k, left) && self.fits(&v.val, left)),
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
                            .map(|v| self.json(&v.val, depth + 1))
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
        pairs: &[(PVal, Slot)],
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
            let value = self.json(&v.val, depth)?;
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

/// A stretch of the pickle that starts with its own length, which is at
/// `start - 8`.
#[derive(Debug)]
struct Frame {
    start: usize,
    end: usize,
}

struct PickleVM<'a> {
    data: &'a [u8],
    pos: usize,
    /// Where the opcode being executed starts.
    op: usize,
    stack: Vec<Slot>,
    nodes: Vec<Node>,
    memo: HashMap<u32, PVal>,
    /// Mark stack — positions in `stack` where MARK was placed
    marks: Vec<usize>,
    frames: Vec<Frame>,
}

impl<'a> PickleVM<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            op: 0,
            stack: Vec::new(),
            nodes: Vec::new(),
            memo: HashMap::new(),
            marks: Vec::new(),
            frames: Vec::new(),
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

    fn pop_slot(&mut self) -> Result<Slot> {
        self.stack.pop().ok_or_else(|| "stack underflow".into())
    }

    fn pop(&mut self) -> Result<PVal> {
        self.pop_slot().map(|slot| slot.val)
    }

    fn push(&mut self, val: PVal) {
        self.stack.push(val.into());
    }

    fn push_node(&mut self, node: Node) {
        self.push(PVal::Node(self.nodes.len()));
        self.nodes.push(node);
    }

    fn push_str(&mut self, s: &str) {
        self.push(PVal::Str(s.into()));
    }

    /// The value on top of the stack, for the memo.
    fn remember(&mut self) -> Result<PVal> {
        let start = self.op;
        let end = self.pos;
        let top = self.stack.last_mut().ok_or("nothing to remember")?;
        // Something in between, such as the start of a frame: not editable.
        top.at = top.at.filter(|at| at.end == start).map(|at| At {
            end,
            keep: true,
            ..at
        });
        Ok(top.val.clone())
    }

    /// The container on top of the stack; for an instance of a container
    /// class, the container inside it, which starts as `empty`. `None` for
    /// any other value.
    fn top_container(&mut self, empty: Node) -> Result<Option<&mut Node>> {
        let Some(top) = self.stack.last() else {
            return Err("stack empty".into());
        };
        let PVal::Node(mut index) = top.val else {
            return Ok(None);
        };
        if let Node::Object(_, state) = &self.nodes[index] {
            let inner = match *state {
                PVal::Node(inner) => Some(inner),
                _ => None,
            };
            // What it was called with; it only gets contents now.
            let unfilled = inner.is_none_or(|i| matches!(self.nodes[i], Node::Tuple(_)));
            let inner = match inner {
                Some(inner) if !unfilled => inner,
                _ => {
                    self.nodes.push(empty);
                    let inner = self.nodes.len() - 1;
                    if let Node::Object(_, state) = &mut self.nodes[index] {
                        *state = PVal::Node(inner);
                    }
                    inner
                }
            };
            index = inner;
        }
        Ok(Some(&mut self.nodes[index]))
    }

    /// Pop items from stack back to the last MARK
    fn pop_mark(&mut self) -> Result<Vec<Slot>> {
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
            ("renpy.revertable" | "renpy.python", "RevertableList")
            | ("builtins" | "__builtin__", "list") => Some(Node::List(Vec::new())),
            ("renpy.revertable" | "renpy.python", "RevertableDict")
            | ("builtins" | "__builtin__", "dict") => Some(Node::Dict(Vec::new())),
            ("renpy.revertable" | "renpy.python", "RevertableSet")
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
            self.push(PVal::Bytes([].into()));
        } else {
            self.push_node(Node::Object(Rc::clone(name), args));
        }
    }

    /// The contents of the list, tuple or set that is the first of `args`.
    fn first_items(&self, args: &PVal) -> Option<Vec<Slot>> {
        let node = |val: &PVal| match val {
            PVal::Node(i) => Some(&self.nodes[*i]),
            _ => None,
        };
        let Node::Tuple(args) = node(args)? else {
            return None;
        };
        match node(&args.first()?.val)? {
            Node::List(items) | Node::Tuple(items) | Node::Set(items) => Some(items.clone()),
            _ => None,
        }
    }

    /// Execute the pickle VM and return the result
    fn execute(mut self) -> Result<Pickle<'a>> {
        loop {
            if self.pos >= self.data.len() {
                return Err("unexpected end of pickle stream".into());
            }
            self.op = self.pos;
            let opcode = self.read_u8()?;

            match opcode {
                PROTO => {
                    let _version = self.read_u8()?;
                }

                STOP => {
                    return Ok(Pickle {
                        root: self.pop()?,
                        data: self.data,
                        nodes: self.nodes,
                        frames: self.frames,
                    });
                }

                FRAME => {
                    let len = self.read_u64_le()?;
                    let start = self.pos;
                    let end = usize::try_from(len)
                        .ok()
                        .and_then(|len| start.checked_add(len))
                        .filter(|&end| end <= self.data.len())
                        .ok_or("a frame is longer than the save")?;
                    self.frames.push(Frame { start, end });
                }

                // === Constants ===
                NONE => self.push(PVal::None),
                NEWTRUE => self.push(PVal::Bool(true)),
                NEWFALSE => self.push(PVal::Bool(false)),

                // === Integers ===
                INT => {
                    let line = self.read_line()?;
                    let s = std::str::from_utf8(line)
                        .map_err(|_| "invalid utf8 in INT")?
                        .trim_end_matches('\r');
                    if s == "00" {
                        self.push(PVal::Bool(false));
                    } else if s == "01" {
                        self.push(PVal::Bool(true));
                    } else {
                        self.push(match s.parse() {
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
                    self.push(PVal::Int(n as i64));
                }
                BININT1 => {
                    let n = self.read_u8()?;
                    self.push(PVal::Int(n as i64));
                }
                BININT2 => {
                    let n = self.read_u16_le()?;
                    self.push(PVal::Int(n as i64));
                }
                LONG1 => {
                    let nbytes = self.read_u8()? as usize;
                    let bytes = self.read_bytes(nbytes)?;
                    self.push(long(bytes));
                }
                LONG4 => {
                    let nbytes = self.read_u32_le()? as usize;
                    let bytes = self.read_bytes(nbytes)?;
                    self.push(long(bytes));
                }

                // === Floats ===
                FLOAT => {
                    let line = self.read_line()?;
                    let s = std::str::from_utf8(line)
                        .map_err(|_| "invalid utf8 in FLOAT")?
                        .trim_end_matches('\r');
                    let f: f64 = s.parse().map_err(|_| format!("invalid FLOAT: {s}"))?;
                    self.push(PVal::Float(f));
                }
                BINFLOAT => {
                    let bits = self.read_u64_le()?;
                    // BINFLOAT is big-endian in pickle!
                    let be_bytes = bits.to_le_bytes();
                    let f = f64::from_be_bytes(be_bytes);
                    self.push(PVal::Float(f));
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
                        Err(_) => self.push(PVal::Bytes(bytes.into())),
                    }
                }
                BINSTRING => {
                    let len = usize::try_from(self.read_i32_le()?)
                        .map_err(|_| "negative string length")?;
                    let bytes = self.read_bytes(len)?;
                    match std::str::from_utf8(bytes) {
                        Ok(s) => self.push_str(s),
                        Err(_) => self.push(PVal::Bytes(bytes.into())),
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
                    self.push(PVal::Bytes(bytes.into()));
                }
                BINBYTES8 | BYTEARRAY8 => {
                    let len = usize::try_from(self.read_u64_le()?).unwrap_or(usize::MAX);
                    let bytes = self.read_bytes(len)?;
                    self.push(PVal::Bytes(bytes.into()));
                }
                BINBYTES => {
                    let len = self.read_u32_le()? as usize;
                    let bytes = self.read_bytes(len)?;
                    self.push(PVal::Bytes(bytes.into()));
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
                        pairs.push((key.val.clone(), value.clone()));
                    }
                    self.push_node(Node::Dict(pairs));
                }

                TUPLE1 => {
                    let a = self.pop_slot()?;
                    self.push_node(Node::Tuple(vec![a]));
                }
                TUPLE2 => {
                    let b = self.pop_slot()?;
                    let a = self.pop_slot()?;
                    self.push_node(Node::Tuple(vec![a, b]));
                }
                TUPLE3 => {
                    let c = self.pop_slot()?;
                    let b = self.pop_slot()?;
                    let a = self.pop_slot()?;
                    self.push_node(Node::Tuple(vec![a, b, c]));
                }

                FROZENSET => {
                    let items = self.pop_mark()?;
                    self.push_node(Node::Set(items));
                }

                APPEND => {
                    let item = self.pop_slot()?;
                    if let Some(Node::List(items)) = self.top_container(Node::List(Vec::new()))? {
                        items.push(item);
                    }
                }
                APPENDS => {
                    let items = self.pop_mark()?;
                    if let Some(Node::List(existing)) =
                        self.top_container(Node::List(Vec::new()))?
                    {
                        existing.extend(items);
                    }
                }

                SETITEM => {
                    let val = self.pop_slot()?;
                    let key = self.pop()?;
                    if let Some(Node::Dict(pairs)) = self.top_container(Node::Dict(Vec::new()))? {
                        pairs.push((key, val));
                    }
                }
                SETITEMS => {
                    let items = self.pop_mark()?;
                    if let Some(Node::Dict(pairs)) = self.top_container(Node::Dict(Vec::new()))? {
                        for [key, value] in items.as_chunks::<2>().0 {
                            pairs.push((key.val.clone(), value.clone()));
                        }
                    }
                }

                ADDITEMS => {
                    let items = self.pop_mark()?;
                    if let Some(Node::Set(existing)) = self.top_container(Node::Set(Vec::new()))? {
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
                    let top = self.stack.last().ok_or("stack empty for DUP")?.val.clone();
                    self.push(top);
                }

                // === Memo ===
                BINPUT => {
                    let idx = self.read_u8()? as u32;
                    let val = self.remember()?;
                    self.memo.insert(idx, val);
                }
                LONG_BINPUT => {
                    let idx = self.read_u32_le()?;
                    let val = self.remember()?;
                    self.memo.insert(idx, val);
                }
                MEMOIZE => {
                    let idx = self.memo.len() as u32;
                    let val = self.remember()?;
                    self.memo.insert(idx, val);
                }
                BINGET => {
                    let idx = self.read_u8()? as u32;
                    let val = self
                        .memo
                        .get(&idx)
                        .ok_or_else(|| format!("memo key {idx} not found"))?
                        .clone();
                    self.push(val);
                }
                LONG_BINGET => {
                    let idx = self.read_u32_le()?;
                    let val = self
                        .memo
                        .get(&idx)
                        .ok_or_else(|| format!("memo key {idx} not found"))?
                        .clone();
                    self.push(val);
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
                    self.push(PVal::Global(format!("{module}.{name}").into()));
                }

                STACK_GLOBAL => {
                    let name = self.pop()?;
                    let module = self.pop()?;
                    let (m, n) = match (&module, &name) {
                        (PVal::Str(m), PVal::Str(n)) => (&**m, &**n),
                        _ => ("?", "?"),
                    };
                    self.push(PVal::Global(format!("{m}.{n}").into()));
                }

                NEWOBJ => {
                    let args = self.pop()?;
                    let cls = self.pop()?;
                    self.call(&cls, args);
                }

                NEWOBJ_EX => {
                    let _named = self.pop()?;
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
                    let [Slot { val: cls, .. }, Slot { val: base, .. }, ..] = items else {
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
                    let PVal::Node(object) = top.val else {
                        *top = state.into();
                        continue;
                    };
                    // __setstate__ takes a dict, or (dict, slots_dict)
                    let new_pairs = match state {
                        PVal::Node(i) => match &self.nodes[i] {
                            Node::Dict(pairs) => Some(pairs.clone()),
                            Node::Tuple(items) => match items.first().map(|slot| &slot.val) {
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
                    let contents = if new_pairs.is_some() {
                        self.top_container(Node::Dict(Vec::new()))?
                    } else {
                        None
                    };
                    match (contents, new_pairs) {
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
                        args.remove(0).val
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
                        self.op
                    ));
                }
            }

            if matches!(
                opcode,
                NONE | NEWTRUE
                    | NEWFALSE
                    | INT
                    | BININT
                    | BININT1
                    | BININT2
                    | LONG1
                    | LONG4
                    | FLOAT
                    | BINFLOAT
                    | STRING
                    | SHORT_BINSTRING
                    | BINSTRING
                    | BINUNICODE
                    | SHORT_BINUNICODE_
                    | BINUNICODE8
                    | BINGET
                    | LONG_BINGET
            ) {
                let at = At {
                    start: self.op,
                    end: self.pos,
                    keep: false,
                };
                if let Some(top) = self.stack.last_mut() {
                    top.at = Some(at);
                }
            }
        }
    }
}

/// A pickle that was read, and can be written with other values in it.
pub struct Pickle<'a> {
    data: &'a [u8],
    root: PVal,
    nodes: Vec<Node>,
    frames: Vec<Frame>,
}

/// A number, a text or a yes/no that the save keeps by name.
#[derive(Debug, Clone)]
pub struct Named {
    /// "gold" for a variable of the script, "hero.hp" for one inside another,
    /// "ui.volume" for one in a named store.
    pub name: String,
    /// The name of what it is inside of.
    pub group: Option<String>,
    pub value: Value,
    at: At,
    owner: Owner,
}

#[derive(Debug, Clone)]
enum Owner {
    /// A variable: the name of its store, and its own.
    Store(String, String),
    /// The dictionary or object at an index in `nodes`, and the key.
    Node(usize, String),
}

/// Read a pickle.
pub fn read(data: &[u8]) -> Result<Pickle<'_>> {
    PickleVM::new(data).execute()
}

impl Pickle<'_> {
    pub fn to_json(&self) -> Result<Value> {
        Shower {
            seen: vec![false; self.nodes.len()],
            nodes: &self.nodes,
            left: MAX_SHOWN,
        }
        .json(&self.root, 0)
    }

    /// The variables and the log to roll them back with: the save is a pair
    /// of them.
    fn parts(&self) -> (&PVal, Option<&PVal>) {
        match self.node(&self.root) {
            Some(Node::Tuple(parts) | Node::List(parts)) if !parts.is_empty() => {
                (&parts[0].val, parts.get(1).map(|slot| &slot.val))
            }
            _ => (&self.root, None),
        }
    }

    fn node(&self, val: &PVal) -> Option<&Node> {
        match val {
            PVal::Node(index) => Some(&self.nodes[*index]),
            _ => None,
        }
    }

    /// The index and the contents of a dictionary, or of an object's
    /// attributes.
    fn dict(&self, val: &PVal) -> Option<(usize, &[(PVal, Slot)])> {
        let PVal::Node(mut index) = *val else {
            return None;
        };
        if let Node::Object(_, PVal::Node(state)) = self.nodes[index] {
            index = state;
        }
        match &self.nodes[index] {
            Node::Dict(pairs) => Some((index, pairs)),
            _ => None,
        }
    }

    fn get(&self, val: &PVal, name: &str) -> Option<&Slot> {
        let (_, pairs) = self.dict(val)?;
        // As in Python, the last one counts.
        let mut pairs = pairs.iter().rev();
        pairs.find(|(k, _)| is_text(k, name)).map(|(_, v)| v)
    }

    fn is_true(&self, val: &PVal, name: &str) -> bool {
        matches!(self.get(val, name).map(|s| &s.val), Some(PVal::Bool(true)))
    }

    /// The simple values the save keeps by name, those inside objects and
    /// dictionaries included. One that several names lead to is there once.
    pub fn named(&self) -> Vec<Named> {
        let mut found = Vec::new();
        let mut seen = vec![false; self.nodes.len()];
        let (roots, _) = self.parts();
        self.find_named(roots, None, &mut seen, &mut found, 0);
        found
    }

    fn find_named(
        &self,
        val: &PVal,
        prefix: Option<&str>,
        seen: &mut [bool],
        found: &mut Vec<Named>,
        depth: usize,
    ) {
        let Some((index, pairs)) = self.dict(val) else {
            return;
        };
        if depth == MAX_DEPTH || std::mem::replace(&mut seen[index], true) {
            return;
        }
        // A dictionary that gets a key twice keeps the last value.
        let mut last = HashMap::new();
        for (i, (key, _)) in pairs.iter().enumerate() {
            if let PVal::Str(key) = key {
                last.insert(&**key, i);
            }
        }
        for (i, (key, slot)) in pairs.iter().enumerate() {
            let PVal::Str(key) = key else {
                continue;
            };
            if last[&**key] != i {
                continue;
            }
            let (owner, short) = match prefix {
                Some(_) => (Owner::Node(index, key.to_string()), &**key),
                None => {
                    let (store, name) = key.rsplit_once('.').unwrap_or(("store", key));
                    let owner = Owner::Store(store.to_string(), name.to_string());
                    let short = key.strip_prefix("store.").unwrap_or(key);
                    (owner, short)
                }
            };
            // Ren'Py's own.
            if short.starts_with('_') || short.contains("._") {
                continue;
            }
            let name = match prefix {
                Some(prefix) => format!("{prefix}.{short}"),
                None => short.to_string(),
            };
            let value = match &slot.val {
                PVal::Bool(b) => json!(b),
                PVal::Int(n) => json!(n),
                PVal::Float(f) if f.is_finite() => json!(f),
                PVal::Str(s) => json!(&**s),
                PVal::Node(_) => {
                    self.find_named(&slot.val, Some(&name), seen, found, depth + 1);
                    continue;
                }
                _ => continue,
            };
            let Some(at) = slot.at else {
                continue;
            };
            found.push(Named {
                name,
                group: prefix.map(str::to_string),
                value,
                at,
                owner,
            });
        }
    }

    /// The pickle with other values for some of [`Pickle::named`]. No other
    /// byte changes, apart from the lengths that count them.
    pub fn edit(&self, edits: &[(&Named, &Value)]) -> Result<Vec<u8>> {
        let mut patches: Vec<(At, Vec<u8>)> = Vec::new();
        for (named, value) in edits {
            patches.push((named.at, self.push_of(named, named.at, value)?));
            for at in self.undone_values(named)? {
                patches.push((at, self.push_of(named, at, value)?));
            }
        }
        patches.sort_by_key(|(at, _)| at.start);
        // An object can be listed twice.
        patches.dedup_by_key(|(at, _)| at.start);

        let mut out = Vec::with_capacity(self.data.len() + 64);
        let mut copied = 0;
        // How much longer the pickle gets, and where.
        let mut grown: Vec<(usize, i64)> = Vec::new();
        for (at, new) in &patches {
            if at.start < copied {
                return Err("two edited values are in the same place".into());
            }
            let from = if at.keep { at.end } else { at.start };
            out.extend(&self.data[copied..from]);
            out.extend(new);
            grown.push((at.start, new.len() as i64 - (at.end - from) as i64));
            copied = at.end;
        }
        out.extend(&self.data[copied..]);

        for frame in &self.frames {
            let inside = |&&(start, _): &&(usize, i64)| start >= frame.start && start < frame.end;
            let growth: i64 = grown.iter().filter(inside).map(|(_, n)| n).sum();
            if growth == 0 {
                continue;
            }
            let before = grown.iter().filter(|(start, _)| *start < frame.start);
            let moved: i64 = before.map(|(_, n)| n).sum();
            let place = (frame.start as i64 + moved) as usize;
            let len = (frame.end - frame.start) as i64 + growth;
            out[place - 8..place].copy_from_slice(&len.to_le_bytes());
        }
        Ok(out)
    }

    /// The bytes that push `value` in place of the one at `at`.
    fn push_of(&self, named: &Named, at: At, value: &Value) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        if at.keep {
            // The old value stays for the others that use it, but not here.
            out.push(POP);
        }
        let was_text = named.value.is_string();
        match value {
            Value::String(text) if was_text => {
                let len = u32::try_from(text.len()).map_err(|_| "the text is too long")?;
                // Python 2 has two kinds of text, and the old one may matter.
                let old_kind = matches!(self.data[at.start], SHORT_BINSTRING | BINSTRING);
                if old_kind && text.is_ascii() && len <= 0xFF {
                    out.extend([SHORT_BINSTRING, len as u8]);
                } else {
                    out.push(BINUNICODE);
                    out.extend(len.to_le_bytes());
                }
                out.extend(text.as_bytes());
            }
            Value::Bool(b) if !was_text => out.push(if *b { NEWTRUE } else { NEWFALSE }),
            Value::Number(n) if !was_text => match n.as_i64() {
                Some(n) if !named.value.is_f64() => match i32::try_from(n) {
                    Ok(n) => {
                        out.push(BININT);
                        out.extend(n.to_le_bytes());
                    }
                    Err(_) => {
                        out.extend([LONG1, 8]);
                        out.extend(n.to_le_bytes());
                    }
                },
                _ => {
                    let n = n.as_f64().filter(|n| n.is_finite());
                    out.push(BINFLOAT);
                    out.extend(n.ok_or("the number is too large")?.to_be_bytes());
                }
            },
            _ => {
                let kind = if was_text { "text" } else { "a number" };
                return Err(format_err!("{} has to stay {kind}", named.name));
            }
        }
        Ok(out)
    }

    /// Where the save has older values of `named` that the game goes back to
    /// when it loads the save: it starts again at the last checkpoint, and
    /// undoes what happened since. Without a change there too, an edit would
    /// be undone as well.
    fn undone_values(&self, named: &Named) -> Result<Vec<At>> {
        let mut found = Vec::new();
        for entry in self.undone_entries() {
            match &named.owner {
                Owner::Store(store, name) => {
                    let old = match self.get(entry, "stores") {
                        Some(stores) => self
                            .get(&stores.val, store)
                            .and_then(|changes| self.get(&changes.val, name)),
                        // Before Ren'Py 6.14 there was one store.
                        None => self
                            .get(entry, "store")
                            .and_then(|changes| self.old_item(&changes.val, name)),
                    };
                    if let Some(old) = old {
                        found.push(self.old_value(named, old)?);
                    }
                }
                Owner::Node(index, key) => {
                    let objects = self.get(entry, "objects").and_then(|o| self.node(&o.val));
                    let Some(Node::List(objects)) = objects else {
                        continue;
                    };
                    for object in objects {
                        let Some(Node::Tuple(pair)) = self.node(&object.val) else {
                            continue;
                        };
                        let [object, old] = pair.as_slice() else {
                            continue;
                        };
                        let this = self.dict(&object.val).is_some_and(|(i, _)| i == *index);
                        if !this || matches!(old.val, PVal::None) {
                            continue;
                        }
                        let old = self.old_item(&old.val, key).ok_or_else(|| resets(named))?;
                        found.push(self.old_value(named, old)?);
                    }
                }
            }
        }
        Ok(found)
    }

    fn old_value(&self, named: &Named, slot: &Slot) -> Result<At> {
        let simple = !matches!(slot.val, PVal::Node(_) | PVal::Global(_) | PVal::None);
        slot.at.filter(|_| simple).ok_or_else(|| resets(named))
    }

    /// The value of `key` in the contents an object had: a dictionary of
    /// attributes, or a list of pairs.
    fn old_item(&self, contents: &PVal, key: &str) -> Option<&Slot> {
        if let Some(slot) = self.get(contents, key) {
            return Some(slot);
        }
        let Some(Node::List(items)) = self.node(contents) else {
            return None;
        };
        items.iter().rev().find_map(|item| {
            let Some(Node::Tuple(pair)) = self.node(&item.val) else {
                return None;
            };
            match pair.as_slice() {
                [k, v] if is_text(&k.val, key) => Some(v),
                _ => None,
            }
        })
    }

    /// The entries of the rollback log that the game undoes when it loads the
    /// save, as Ren'Py's `RollbackLog.rollback_core` picks them.
    fn undone_entries(&self) -> Vec<&PVal> {
        let log = self.parts().1.and_then(|log| self.get(log, "log"));
        let Some(Node::List(log)) = log.and_then(|log| self.node(&log.val)) else {
            return Vec::new();
        };
        let mut undone: Vec<&PVal> = Vec::new();
        let mut at_checkpoint = false;
        for entry in log.iter().rev().map(|slot| &slot.val) {
            let checkpoint = self.is_true(entry, "checkpoint");
            // Before Ren'Py 6.99 every checkpoint was a hard one.
            let hard = match self.get(entry, "hard_checkpoint") {
                Some(_) => self.is_true(entry, "hard_checkpoint"),
                None => checkpoint,
            };
            if at_checkpoint {
                let stays = undone
                    .last()
                    .is_some_and(|last| self.is_true(last, "retain_after_load"));
                if hard || stays || self.is_true(entry, "not_greedy") {
                    break;
                }
            }
            undone.push(entry);
            at_checkpoint |= hard || checkpoint;
        }
        undone.retain(|entry| !self.is_true(entry, "retain_after_load"));
        undone
    }
}

/// Whether two readings of a save have the same values under the same names.
pub fn same_values(a: &[Named], b: &[Named]) -> bool {
    let same = |(a, b): (&Named, &Named)| {
        // 5 is written as 5.0 where the save has a decimal number.
        let same_number = a.value.is_f64() != b.value.is_f64()
            && a.value.as_f64().is_some()
            && a.value.as_f64() == b.value.as_f64();
        a.name == b.name && (a.value == b.value || same_number)
    };
    a.len() == b.len() && a.iter().zip(b).all(same)
}

fn is_text(val: &PVal, text: &str) -> bool {
    match val {
        PVal::Str(s) => &**s == text,
        PVal::Bytes(b) => **b == *text.as_bytes(),
        _ => false,
    }
}

fn resets(named: &Named) -> CoreError {
    format_err!(
        "the game sets {} again when it loads this save, so the edit would be lost. \
         Play a step further, save again and edit that save",
        named.name
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_pickle(data: &[u8]) -> Result<Value> {
        read(data)?.to_json()
    }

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
