//! The text encoding of a save. Wolf RPG Editor 2 writes Shift_JIS, version 3
//! UTF-8, and the file doesn't say which.

use super::vardb::{VarField, VariableDatabase};
use crate::error::{format_err, Result};
use encoding_rs::SHIFT_JIS;

/// The newest file version seen in saves with Shift_JIS text.
const LAST_SHIFT_JIS_VERSION: u16 = 0x80;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TextEncoding {
    ShiftJis,
    Utf8,
    /// The save holds nothing but ASCII, which is the same in both.
    Unknown,
}

impl TextEncoding {
    pub fn of(file_version: u16, database: &VariableDatabase) -> Self {
        if file_version <= LAST_SHIFT_JIS_VERSION {
            return Self::ShiftJis;
        }
        let entries = database.types.iter().flat_map(|t| &t.entries);
        let texts = entries
            .flat_map(|e| &e.fields)
            .filter_map(|field| match field {
                VarField::Str(bytes) if !bytes.is_ascii() => Some(bytes),
                _ => None,
            });
        let mut encoding = Self::Unknown;
        for text in texts {
            if std::str::from_utf8(text).is_err() {
                return Self::ShiftJis;
            }
            encoding = Self::Utf8;
        }
        encoding
    }

    /// The text of a string field, without the NUL that ends it.
    pub fn decode(self, bytes: &[u8]) -> String {
        let bytes = bytes.strip_suffix(&[0]).unwrap_or(bytes);
        match self {
            Self::ShiftJis => SHIFT_JIS.decode_without_bom_handling(bytes).0.into_owned(),
            Self::Utf8 | Self::Unknown => String::from_utf8_lossy(bytes).into_owned(),
        }
    }

    pub fn encode(self, text: &str) -> Result<Vec<u8>> {
        if text.contains('\0') {
            return Err("text can't contain a NUL character".into());
        }
        let mut bytes = match self {
            _ if text.is_ascii() => text.as_bytes().to_vec(),
            Self::Utf8 => text.as_bytes().to_vec(),
            Self::ShiftJis => {
                let (bytes, _, unmappable) = SHIFT_JIS.encode(text);
                if unmappable {
                    return Err(format_err!(
                        "this game stores text as Shift_JIS, which can't hold every character in \
                         \"{text}\""
                    ));
                }
                bytes.into_owned()
            }
            Self::Unknown => {
                return Err(
                    "this save doesn't show how the game stores text outside plain English \
                     letters, so only those can be used"
                        .into(),
                )
            }
        };
        bytes.push(0);
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::super::vardb::{VarEntry, VarType};
    use super::*;

    fn with_texts(texts: &[&[u8]]) -> VariableDatabase {
        let field = |text: &&[u8]| VarField::Str(text.to_vec());
        VariableDatabase {
            unknown_flag: 0,
            types: vec![VarType {
                type_unknown: -1,
                dis: None,
                field_configs: vec![2000; texts.len()],
                entries: vec![VarEntry {
                    fields: texts.iter().map(field).collect(),
                }],
            }],
        }
    }

    #[test]
    fn the_encoding_is_told_from_the_text() {
        let newer = LAST_SHIFT_JIS_VERSION + 1;
        let utf8 = "\u{30c6}\0".as_bytes();
        let sjis = b"\x83\x65\0";
        assert_eq!(
            TextEncoding::of(LAST_SHIFT_JIS_VERSION, &with_texts(&[b"a\0"])),
            TextEncoding::ShiftJis
        );
        for (texts, expected) in [
            (&[&b"a\0"[..], utf8][..], TextEncoding::Utf8),
            (&[utf8, sjis], TextEncoding::ShiftJis),
            (&[b"a\0"], TextEncoding::Unknown),
        ] {
            assert_eq!(TextEncoding::of(newer, &with_texts(texts)), expected);
        }
        assert!(TextEncoding::Unknown.encode("\u{30c6}").is_err());
        assert_eq!(TextEncoding::Unknown.encode("a").unwrap(), b"a\0");
        assert_eq!(TextEncoding::Utf8.encode("\u{30c6}").unwrap(), utf8);
        assert!(TextEncoding::Utf8.encode("a\0b").is_err());
    }
}
