//! The byte strings here are what Ruby's `Marshal.dump` gives for the
//! expression in the comment, written out by hand: data made by our own
//! writer would only show that the reader and writer agree.

use super::*;

fn keeps(bytes: &[u8]) -> Value {
    let value = load(bytes).unwrap_or_else(|e| panic!("{}: {e}", bytes.escape_ascii()));
    let again = dump(&value).unwrap();
    assert_eq!(
        again.escape_ascii().to_string(),
        bytes.escape_ascii().to_string()
    );
    value
}

#[test]
fn integers_are_written_as_ruby_does() {
    let cases: &[(i64, &[u8])] = &[
        (0, b"i\x00"),
        (1, b"i\x06"),
        (122, b"i\x7f"),
        (123, b"i\x01\x7b"),
        (255, b"i\x01\xff"),
        (256, b"i\x02\x00\x01"),
        (65536, b"i\x03\x00\x00\x01"),
        ((1 << 30) - 1, b"i\x04\xff\xff\xff\x3f"),
        (1 << 30, b"l+\x07\x00\x00\x00\x40"),
        (1 << 32, b"l+\x08\x00\x00\x00\x00\x01\x00"),
        (-1, b"i\xfa"),
        (-123, b"i\x80"),
        (-124, b"i\xff\x84"),
        (-200, b"i\xff\x38"),
        (-256, b"i\xff\x00"),
        (-257, b"i\xfe\xff\xfe"),
        (-65536, b"i\xfe\x00\x00"),
        (-(1 << 30), b"i\xfc\x00\x00\x00\xc0"),
        (-(1 << 30) - 1, b"l-\x07\x01\x00\x00\x40"),
    ];
    for (n, bytes) in cases {
        let bytes = [&VERSION_BYTES, *bytes].concat();
        assert_eq!(keeps(&bytes).as_i64(), Some(*n));
        assert_eq!(dump(&Value::int(*n)).unwrap(), bytes, "{n}");
    }
    for n in -70_000..70_000 {
        let bytes = dump(&Value::int(n)).unwrap();
        assert_eq!(load(&bytes).unwrap().as_i64(), Some(n));
    }
}

const VERSION_BYTES: [u8; 2] = [4, 8];

#[test]
fn shared_and_cyclic_objects_keep_their_links() {
    // [{a: 1}, {a: 2}]
    keeps(b"\x04\x08[\x07{\x06:\x06ai\x06{\x06;\x00i\x07");
    // s = "x".b; [{1 => s}, s]
    let v = keeps(b"\x04\x08[\x07{\x06i\x06\"\x06x@\x07");
    let graph = Graph::new(&v);
    let last = &v.as_array().unwrap()[1];
    assert!(matches!(&graph.follow(last).val, ValueType::Bytes(b) if b == b"x"));
    // a = []; a << a
    keeps(b"\x04\x08[\x06@\x00");
    // A player whose follower points back to it.
    keeps(b"\x04\x08o:\x06P\x06:\x07@f[\x06@\x00");
    // m has marshal_dump: [m, m]
    keeps(b"\x04\x08[\x07U:\x06M[\x06i\x06@\x06");
}

#[test]
fn a_subclass_of_a_basic_type_counts_as_one_object() {
    // t = "b".b; [Name.new("a".b), t, t]
    let v = keeps(b"\x04\x08[\x08C:\x09Name\"\x06a\"\x06b@\x07");
    let items = v.as_array().unwrap();
    let target = Graph::new(&v).follow(&items[2]);
    assert!(matches!(&target.val, ValueType::Bytes(b) if b == b"b"));
    // Array and Hash subclasses, the first with an instance variable.
    keeps(b"\x04\x08[\x07IC:\x09List[\x06i\x06\x06:\x07@xi\x07C:\x08Bag{\x00");
}

#[test]
fn encodings_and_instance_variables_are_kept() {
    assert_eq!(
        keeps("\x04\x08I\"\x07\u{e9}\x06:\x06ET".as_bytes()).as_str(),
        Some("\u{e9}")
    );
    // US-ASCII, as Integer#to_s gives.
    assert_eq!(keeps(b"\x04\x08I\"\x065\x06:\x06EF").as_str(), Some("5"));
    // Two Shift_JIS strings; the second shares the encoding's name.
    keeps(
        b"\x04\x08[\x07I\"\x07\x82\xa0\x06:\x0dencoding\"\x0eShift_JISI\"\x07\x82\xa2\x06;\x00@\x07",
    );
    // A UTF-8 string holding bytes that aren't.
    assert!(keeps(b"\x04\x08I\"\x06\xff\x06:\x06ET").as_str().is_none());
    keeps(b"\x04\x08I\"\x06a\x07:\x06ET:\x07@xi\x07");
    keeps(b"\x04\x08I[\x06i\x06\x06:\x07@xi\x07");
    keeps(b"\x04\x08I/\x06a\x01\x06:\x06EF");
    // An object with _dump, such as Time, is numbered after what belongs to it.
    keeps(b"\x04\x08[\x08Iu:\x09Time\x06t\x06:\x09zone\"\x08UTC@\x07@\x06");
    // A symbol outside ASCII, used twice.
    keeps("\x04\x08[\x07I:\x07\u{e9}\x06:\x06ET;\x00".as_bytes());
}

#[test]
fn other_types_are_kept() {
    keeps(b"\x04\x080");
    keeps(b"\x04\x08[\x07TF");
    assert_eq!(keeps(b"\x04\x08f\x081.5").as_float(), Some(1.5));
    keeps(b"\x04\x08f\x08inf");
    // Hash.new(0) with one entry
    let v = keeps(b"\x04\x08}\x06i\x06i\x07i\x00");
    assert!(v.as_hash().unwrap().default.is_some());
    // Struct, class, module, an extended object, C data
    keeps(b"\x04\x08S:\x06P\x07:\x06xi\x06:\x06yi\x07");
    keeps(b"\x04\x08[\x08c\x10RPG::Weaponm\x0fComparable@\x06");
    keeps(b"\x04\x08e:\x09Kindo:\x06P\x00");
    keeps(b"\x04\x08d:\x06D[\x00");
}

#[test]
fn damaged_data_is_an_error() {
    let whole = b"\x04\x08o:\x06P\x07:\x07@a[\x07i\x02\x00\x01I\"\x06a\x06:\x06ET:\x07@bl+\x07\x00\x00\x00\x40";
    keeps(whole);
    for len in 0..whole.len() {
        assert!(load(&whole[..len]).is_err(), "cut to {len}");
    }
    for i in 2..whole.len() {
        for byte in 0..=255 {
            let mut bytes = whole.to_vec();
            bytes[i] = byte;
            // Any answer will do, as long as there is one.
            if let Ok(value) = load(&bytes) {
                dump(&value).unwrap();
            }
        }
    }
    for bad in [
        &b"\x04\x09i\x00"[..],
        b"\x04\x081",
        b"\x04\x08@\x0a",
        b"\x04\x08[\x06@\x06",
        b"\x04\x08;\x00",
        b"\x04\x08[\xfa",
        b"\x04\x08\"\xfa",
        b"\x04\x08I0\x00",
        b"\x04\x08C:\x06Ai\x06",
        // About a thousand million elements, in eight bytes.
        b"\x04\x08[\x04\xff\xff\xff\x3f",
        b"\x04\x08l+\x04\xff\xff\xff\x3f",
    ] {
        assert!(load(bad).is_err(), "{}", bad.escape_ascii());
    }
}

#[test]
fn lossless_loading_accounts_for_every_byte() {
    // Ruby writes 1 as `i\x06`, but reads the longer form as well.
    let v = load_lossless(b"\x04\x08[\x07i\x01\x01i\x06").unwrap();
    assert_eq!(dump(&v.unwrap()).unwrap(), b"\x04\x08[\x07i\x06i\x06");
    // A needless word in a bignum, and bytes after the value.
    for odd in [&b"\x04\x08l+\x07\x01\x00\x00\x00"[..], b"\x04\x0800"] {
        assert_eq!(load_lossless(odd), Ok(None), "{}", odd.escape_ascii());
    }
}

/// `count` arrays inside each other.
fn nested(count: usize) -> Vec<u8> {
    let mut bytes = VERSION_BYTES.to_vec();
    bytes.extend(b"[\x06".repeat(count));
    bytes.push(b'0');
    bytes
}

#[test]
fn deep_nesting_is_refused_before_the_stack_runs_out() {
    assert!(load(&nested(100_000)).is_err());
    // The deepest data that loads can be used on the smallest main thread
    // there is (1 MiB, on Windows).
    let small = std::thread::Builder::new().stack_size(1 << 20);
    let job = small.spawn(|| {
        let value = load(&nested(MAX_DEPTH)).unwrap();
        assert_eq!(value.clone(), value);
        dump(&value).unwrap();
        value.to_json().to_string()
    });
    job.unwrap().join().unwrap();
}

#[test]
fn equality_looks_at_links() {
    // [a, b, a] and [a, b, b], with a == b
    let first = load(b"\x04\x08[\x08[\x00[\x00@\x06").unwrap();
    let second = load(b"\x04\x08[\x08[\x00[\x00@\x07").unwrap();
    assert!(first == first.clone());
    assert!(first != second);
}

#[test]
fn a_replaced_value_lives_on_where_it_is_still_used() {
    // s = "x".b; [s, s, s]
    let mut v = load(b"\x04\x08[\x08\"\x06x@\x06@\x06").unwrap();
    let ValueType::Array(items) = &mut v.val else {
        unreachable!()
    };
    let old = std::mem::replace(&mut items[0], Value::int(1));
    assert_eq!(dump(&v), Err(DumpError::BrokenLink));
    v.restore_links(&[old]);
    assert_eq!(dump(&v).unwrap(), b"\x04\x08[\x08i\x06\"\x06x@\x06");
}

#[test]
fn several_values_in_one_file() {
    let file = b"\x04\x08i\x06\x04\x080";
    let (first, len) = load_prefix(file).unwrap();
    assert_eq!((first.as_i64(), len), (Some(1), 4));
    assert!(load_prefix(&file[len..]).unwrap().0.is_null());
}
