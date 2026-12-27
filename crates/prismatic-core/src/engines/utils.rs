use crate::error::Result;
use std::path::Path;
use std::time::SystemTime;

/// How deeply values in a save may be nested, the same as serde_json's limit.
/// Deeper files are made to crash: real saves stay far below it.
pub const MAX_DEPTH: usize = 128;
pub const TOO_DEEP: &str = "the values are nested too deeply to open";

/// Without the byte order mark that Windows programs put before UTF-8 text.
pub fn strip_bom(text: &str) -> &str {
    text.strip_prefix('\u{feff}').unwrap_or(text)
}

/// An error if `json` has a whole number that doesn't fit in 64 bits. Such a
/// number loses digits when it is read, so the text can't be written back.
pub fn check_whole_numbers(json: &str) -> Result<()> {
    let bytes = json.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() && bytes[i] != b'"' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'-' | b'0'..=b'9' => {
                let start = i;
                while i < bytes.len()
                    && matches!(bytes[i], b'-' | b'+' | b'.' | b'e' | b'E' | b'0'..=b'9')
                {
                    i += 1;
                }
                let number = &json[start..i];
                if !number.contains(['.', 'e', 'E'])
                    && number.parse::<i64>().is_err()
                    && number.parse::<u64>().is_err()
                {
                    return Err("this save has a number too large to keep exactly \
                                (more than 64 bits), so it can't be written back"
                        .into());
                }
            }
            _ => i += 1,
        }
    }
    Ok(())
}

pub fn format_modified_time(time: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(time).to_rfc3339()
}

pub fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(ext))
}

/// True if the path's extension is any of `extensions` (case-insensitive).
pub fn has_any_extension(path: &Path, extensions: &[String]) -> bool {
    extensions.iter().any(|ext| has_extension(path, ext))
}

/// True if `dir` directly contains a file with any of `extensions`.
pub fn dir_has_extension(dir: &Path, extensions: &[String]) -> bool {
    std::fs::read_dir(dir)
        .map(|entries| {
            entries
                .flatten()
                .any(|e| e.path().is_file() && has_any_extension(&e.path(), extensions))
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use std::time::SystemTime;

    // --- format_modified_time ---

    #[test]
    fn format_modified_time_rfc3339_format() {
        // RFC3339 strings contain a "T" separator between date and time
        // and a timezone offset (e.g. "+00:00" or "-05:00" or "Z").
        let result = format_modified_time(SystemTime::UNIX_EPOCH);
        assert!(
            result.contains('T'),
            "expected RFC3339 'T' separator, got: {result}"
        );
        // A timezone offset contains ':' (e.g. "+00:00") or ends with 'Z'
        let has_tz = result.ends_with('Z') || result.contains('+') || {
            // negative offsets appear as "-HH:MM" at the tail
            let tail = &result[result.len().saturating_sub(6)..];
            tail.starts_with('-') && tail.contains(':')
        };
        assert!(
            has_tz,
            "expected timezone offset in RFC3339 output, got: {result}"
        );
    }

    #[test]
    fn format_modified_time_current_time_non_empty() {
        let result = format_modified_time(SystemTime::now());
        assert!(!result.is_empty(), "formatted time should not be empty");
    }

    #[test]
    fn format_modified_time_unix_epoch_valid_date() {
        let result = format_modified_time(SystemTime::UNIX_EPOCH);
        // The epoch is 1970-01-01; the date portion must start with "1970-01-01"
        // (local time may shift the clock, but the string must be a valid date)
        assert!(
            !result.is_empty(),
            "epoch should produce a non-empty string"
        );
        // Ensure it parses back as a valid RFC3339 timestamp
        chrono::DateTime::parse_from_rfc3339(&result)
            .expect("epoch string should be valid RFC3339");
    }

    // --- has_extension ---

    #[test]
    fn has_extension_matching() {
        assert!(has_extension(Path::new("file.save"), "save"));
    }

    #[test]
    fn has_extension_non_matching() {
        assert!(!has_extension(Path::new("file.save"), "txt"));
    }

    #[test]
    fn has_extension_case_insensitive() {
        assert!(has_extension(Path::new("file.SAVE"), "save"));
        assert!(has_extension(Path::new("file.save"), "SAVE"));
    }

    #[test]
    fn has_extension_no_extension() {
        assert!(!has_extension(Path::new("file"), "save"));
    }

    #[test]
    fn has_extension_empty_extension_arg() {
        // A file with no extension should not match an empty string query
        assert!(!has_extension(Path::new("file"), ""));
    }

    #[test]
    fn has_extension_multiple_dots() {
        assert!(has_extension(Path::new("file.backup.save"), "save"));
    }

    #[test]
    fn has_extension_hidden_file() {
        // Rust's Path::extension() treats dotfiles like ".gitignore" as having
        // no extension (the entire name is considered the stem). Verify that
        // has_extension correctly returns false in this case.
        assert!(!has_extension(Path::new(".gitignore"), "gitignore"));
    }

    #[test]
    fn whole_numbers_beyond_64_bits_are_found() {
        for fine in [
            r#"{"a": -9223372036854775808, "b": 18446744073709551615}"#,
            r#"{"99999999999999999999": "\"99999999999999999999"}"#,
            "[1.5e300, 0.12345678901234567890, 1e30]",
            "\"unfinished\\",
            "",
        ] {
            assert!(check_whole_numbers(fine).is_ok(), "{fine}");
        }
        for large in ["[18446744073709551616]", "-9223372036854775809"] {
            assert!(check_whole_numbers(large).is_err(), "{large}");
        }
    }
}
