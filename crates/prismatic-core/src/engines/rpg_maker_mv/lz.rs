//! LZString's Base64 format, unpacked with a limit. A short text can unpack
//! to a huge one, and the `lz_str` crate has no way to stop it.

use crate::error::{format_err, Result};

const TOO_SHORT: &str = "the compressed data is cut off";

/// The bits of a Base64 text, six per character, highest first.
struct Bits<'a> {
    text: &'a [u8],
    pos: usize,
    value: u8,
    left: u32,
}

impl Bits<'_> {
    /// A number of `count` bits, lowest first.
    fn read(&mut self, count: u32) -> Result<usize> {
        let mut number = 0;
        for i in 0..count {
            if self.left == 0 {
                let byte = *self.text.get(self.pos).ok_or(TOO_SHORT)?;
                self.value = match byte {
                    b'A'..=b'Z' => byte - b'A',
                    b'a'..=b'z' => byte - b'a' + 26,
                    b'0'..=b'9' => byte - b'0' + 52,
                    b'+' => 62,
                    b'/' => 63,
                    b'=' => 0,
                    _ => return Err("the compressed data isn't Base64 text".into()),
                };
                self.pos += 1;
                self.left = 6;
            }
            self.left -= 1;
            number |= usize::from(self.value >> self.left & 1) << i;
        }
        Ok(number)
    }
}

/// The UTF-16 text that `LZString.compressToBase64` packed into `text`; an
/// error if it is longer than `limit`.
pub fn decompress_from_base64(text: &str, limit: usize) -> Result<Vec<u16>> {
    let mut bits = Bits {
        text: text.as_bytes(),
        pos: 0,
        value: 0,
        left: 0,
    };
    let mut out: Vec<u16> = Vec::new();
    // Start and length in `out` of each phrase. Codes 0 to 2 have a meaning
    // of their own, so the first phrase has code 3.
    let mut phrases: Vec<(usize, usize)> = Vec::new();
    let mut width = 2;
    let mut last: Option<(usize, usize)> = None;
    loop {
        let code = bits.read(width)?;
        let start = out.len();
        let len = match code {
            0 | 1 => {
                out.push(bits.read(if code == 0 { 8 } else { 16 })? as u16);
                phrases.push((start, 1));
                1
            }
            2 => return Ok(out),
            _ => {
                // The newest phrase is the previous one plus the character
                // after it, which can be the first one of this very copy.
                let (from, len) = match (phrases.get(code - 3), last) {
                    (Some(phrase), _) => *phrase,
                    (None, Some((from, len))) if code - 3 == phrases.len() => (from, len + 1),
                    _ => return Err("the compressed data is damaged".into()),
                };
                if len > limit.saturating_sub(start) {
                    return Err(format_err!(
                        "it unpacks to more than {limit} characters, which no real save does"
                    ));
                }
                for i in from..from + len {
                    out.push(out[i]);
                }
                len
            }
        };
        if let Some((from, len)) = last {
            phrases.push((from, len + 1));
        }
        last = Some((start, len));
        // Codes get wider when the next one might not fit.
        while phrases.len() + 4 > 1 << width {
            width += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 1 << 20;

    #[test]
    fn unpacks_what_lz_string_packs() {
        let mut texts = vec![
            String::new(),
            "a".into(),
            "aaaaaaaaaa".into(),
            "{\"text\":\"\u{e9}\u{4e16}\u{1f600}\"}".into(),
            "ab".repeat(5000),
        ];
        // Enough different phrases to pass through many code widths.
        texts.push((0..20_000).map(|n| format!("{},", n * 7919)).collect());
        for len in 0..200 {
            texts.push((0..len).map(|n| char::from(b'a' + n % 23)).collect());
        }
        for text in texts {
            let utf16: Vec<u16> = text.encode_utf16().collect();
            let packed = lz_str::compress_to_base64(&utf16);
            let unpacked = decompress_from_base64(&packed, LIMIT);
            assert!(unpacked.unwrap() == utf16, "{} characters", utf16.len());
        }
    }

    #[test]
    fn stops_at_the_limit() {
        let packed = lz_str::compress_to_base64(vec![b'a' as u16; 10_000]);
        assert!(packed.len() < 500);
        assert_eq!(
            decompress_from_base64(&packed, 10_000).unwrap().len(),
            10_000
        );
        let error = decompress_from_base64(&packed, 9_999).unwrap_err();
        assert!(error.to_string().contains("more than 9999"), "{error}");
    }

    #[test]
    fn damaged_data_is_an_error() {
        let packed =
            lz_str::compress_to_base64("some text, some text".encode_utf16().collect::<Vec<_>>());
        for len in 0..packed.len() - 4 {
            assert!(decompress_from_base64(&packed[..len], LIMIT).is_err());
        }
        for bad in ["", "////", "not base64!", "{}"] {
            assert!(decompress_from_base64(bad, LIMIT).is_err(), "{bad}");
        }
    }
}
