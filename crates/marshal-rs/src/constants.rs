//! Type tags of Ruby's Marshal format, version 4.8.

pub const VERSION: [u8; 2] = [4, 8];

pub const NIL: u8 = b'0';
pub const TRUE: u8 = b'T';
pub const FALSE: u8 = b'F';
pub const FIXNUM: u8 = b'i';
pub const BIGNUM: u8 = b'l';
pub const FLOAT: u8 = b'f';
pub const SYMBOL: u8 = b':';
pub const SYMBOL_LINK: u8 = b';';
pub const OBJECT_LINK: u8 = b'@';
pub const IVARS: u8 = b'I';
pub const EXTENDED: u8 = b'e';
pub const USER_CLASS: u8 = b'C';
pub const STRING: u8 = b'"';
pub const REGEXP: u8 = b'/';
pub const ARRAY: u8 = b'[';
pub const HASH: u8 = b'{';
pub const HASH_WITH_DEFAULT: u8 = b'}';
pub const OBJECT: u8 = b'o';
pub const STRUCT: u8 = b'S';
pub const CLASS: u8 = b'c';
pub const MODULE: u8 = b'm';
pub const OLD_MODULE: u8 = b'M';
pub const DATA: u8 = b'd';
pub const USER_DEFINED: u8 = b'u';
pub const USER_MARSHAL: u8 = b'U';

/// The instance variable that says a string is UTF-8 (true) or US-ASCII (false).
pub const UTF8_IVAR: &str = "E";
/// The instance variable that names any other encoding.
pub const ENCODING_IVAR: &str = "encoding";

/// Ruby writes integers outside `-2^30..2^30` as bignums.
pub const FIXNUM_RANGE: std::ops::Range<i64> = -(1 << 30)..(1 << 30);
