//! Line diffs for the raw comparison: a port of 1.x's `diff-utils.ts`.
//!
//! [`patience_diff`] anchors on lines that occur exactly once on both
//! sides (which suits pretty-printed JSON), diffs the gaps between anchors
//! recursively, falls back to an LCS table for small gaps without anchors
//! and to [`simple_line_diff`] for huge ones, then [`collapse_context`]
//! folds long unchanged runs into "@@ N unchanged lines @@" rows.

use std::collections::HashMap;

/// LCS tables bigger than this (rows × columns) use the simple diff.
const FALLBACK_THRESHOLD: usize = 2_000_000;
/// Unchanged lines kept around each change.
pub const CONTEXT_LINES: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    Context,
    Added,
    Removed,
    /// A run of unchanged lines that was folded away, or the "no
    /// differences" note.
    Hunk,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub line: String,
}

impl DiffLine {
    fn new(kind: LineKind, line: &str) -> Self {
        Self {
            kind,
            line: line.to_string(),
        }
    }
}

/// Position by position: equal lines are context, others a removal then
/// an addition. Used for very large inputs.
pub fn simple_line_diff(a: &[&str], b: &[&str]) -> Vec<DiffLine> {
    let mut out = Vec::with_capacity(a.len().max(b.len()));
    for i in 0..a.len().max(b.len()) {
        match (a.get(i), b.get(i)) {
            (Some(x), Some(y)) if x == y => out.push(DiffLine::new(LineKind::Context, x)),
            (x, y) => {
                if let Some(x) = x {
                    out.push(DiffLine::new(LineKind::Removed, x));
                }
                if let Some(y) = y {
                    out.push(DiffLine::new(LineKind::Added, y));
                }
            }
        }
    }
    out
}

/// Longest common subsequence for a gap without unique anchors.
fn fallback_lcs(a: &[&str], b: &[&str]) -> Vec<DiffLine> {
    let (n, m) = (a.len(), b.len());
    if n.saturating_mul(m) > FALLBACK_THRESHOLD {
        return simple_line_diff(a, b);
    }
    let width = m + 1;
    let mut table = vec![0u32; (n + 1) * width];
    for i in 1..=n {
        for j in 1..=m {
            table[i * width + j] = if a[i - 1] == b[j - 1] {
                table[(i - 1) * width + j - 1] + 1
            } else {
                table[(i - 1) * width + j].max(table[i * width + j - 1])
            };
        }
    }
    let mut edits = Vec::with_capacity(n + m);
    let (mut i, mut j) = (n, m);
    while i > 0 || j > 0 {
        if i > 0 && j > 0 && a[i - 1] == b[j - 1] {
            edits.push(DiffLine::new(LineKind::Context, a[i - 1]));
            i -= 1;
            j -= 1;
        } else if j > 0 && (i == 0 || table[i * width + j - 1] >= table[(i - 1) * width + j]) {
            edits.push(DiffLine::new(LineKind::Added, b[j - 1]));
            j -= 1;
        } else {
            edits.push(DiffLine::new(LineKind::Removed, a[i - 1]));
            i -= 1;
        }
    }
    edits.reverse();
    edits
}

/// The edits between `a[a0..a1]` and `b[b0..b1]`.
fn diff_range(a: &[&str], b: &[&str], out: &mut Vec<DiffLine>) {
    let (mut a0, mut a1, mut b0, mut b1) = (0, a.len(), 0, b.len());
    // Common prefix and suffix.
    while a0 < a1 && b0 < b1 && a[a0] == b[b0] {
        out.push(DiffLine::new(LineKind::Context, a[a0]));
        a0 += 1;
        b0 += 1;
    }
    let mut suffix = Vec::new();
    while a0 < a1 && b0 < b1 && a[a1 - 1] == b[b1 - 1] {
        suffix.push(DiffLine::new(LineKind::Context, a[a1 - 1]));
        a1 -= 1;
        b1 -= 1;
    }
    suffix.reverse();

    if a0 == a1 {
        out.extend(b[b0..b1].iter().map(|l| DiffLine::new(LineKind::Added, l)));
    } else if b0 == b1 {
        out.extend(
            a[a0..a1]
                .iter()
                .map(|l| DiffLine::new(LineKind::Removed, l)),
        );
    } else {
        // Lines that occur exactly once on each side, in A's order.
        /// Each line's first position and how often it occurs.
        fn count<'a>(lines: &[&'a str], start: usize) -> HashMap<&'a str, (usize, usize)> {
            let mut seen: HashMap<&str, (usize, usize)> = HashMap::new();
            for (i, l) in lines.iter().enumerate() {
                seen.entry(l)
                    .and_modify(|e| e.1 += 1)
                    .or_insert((start + i, 1));
            }
            seen
        }
        let in_a = count(&a[a0..a1], a0);
        let in_b = count(&b[b0..b1], b0);
        let mut matches: Vec<(usize, usize)> = in_a
            .iter()
            .filter(|(_, v)| v.1 == 1)
            .filter_map(|(line, &(ai, _))| match in_b.get(line) {
                Some(&(bi, 1)) => Some((ai, bi)),
                _ => None,
            })
            .collect();
        matches.sort_unstable();

        // Longest increasing subsequence of B positions (patience sorting).
        struct Card {
            ai: usize,
            bi: usize,
            prev: Option<usize>,
        }
        let mut cards: Vec<Card> = Vec::with_capacity(matches.len());
        let mut tops: Vec<usize> = Vec::new();
        for &(ai, bi) in &matches {
            let pile = tops.partition_point(|&t| cards[t].bi < bi);
            let prev = pile.checked_sub(1).map(|p| tops[p]);
            cards.push(Card { ai, bi, prev });
            let idx = cards.len() - 1;
            if pile == tops.len() {
                tops.push(idx);
            } else {
                tops[pile] = idx;
            }
        }
        let mut anchors = Vec::new();
        let mut k = tops.last().copied();
        while let Some(i) = k {
            anchors.push((cards[i].ai, cards[i].bi));
            k = cards[i].prev;
        }
        anchors.reverse();

        if anchors.is_empty() {
            out.extend(fallback_lcs(&a[a0..a1], &b[b0..b1]));
        } else {
            let (mut pa, mut pb) = (a0, b0);
            for (ai, bi) in anchors {
                diff_range(&a[pa..ai], &b[pb..bi], out);
                out.push(DiffLine::new(LineKind::Context, a[ai]));
                pa = ai + 1;
                pb = bi + 1;
            }
            diff_range(&a[pa..a1], &b[pb..b1], out);
        }
    }
    out.extend(suffix);
}

/// Every line of `a` and `b` as context, removal or addition.
pub fn patience_edits(a: &[&str], b: &[&str]) -> Vec<DiffLine> {
    let mut out = Vec::with_capacity(a.len().max(b.len()));
    diff_range(a, b, &mut out);
    out
}

/// The patience diff of `a` and `b` with unchanged runs folded.
pub fn patience_diff(a: &[&str], b: &[&str]) -> Vec<DiffLine> {
    collapse_context(patience_edits(a, b), CONTEXT_LINES)
}

/// Keep `ctx` unchanged lines around each change and fold the rest into
/// hunk rows. With no change at all, one hunk row says so.
pub fn collapse_context(edits: Vec<DiffLine>, ctx: usize) -> Vec<DiffLine> {
    let n = edits.len();
    let mut keep = vec![false; n];
    let mut any = false;
    for (i, e) in edits.iter().enumerate() {
        if e.kind != LineKind::Context {
            any = true;
            let lo = i.saturating_sub(ctx);
            let hi = (i + ctx).min(n - 1);
            keep[lo..=hi].iter_mut().for_each(|k| *k = true);
        }
    }
    if !any {
        return vec![DiffLine::new(LineKind::Hunk, NO_DIFFERENCES)];
    }
    let mut out = Vec::new();
    let mut skipped = 0usize;
    let hunk = |skipped: usize| DiffLine {
        kind: LineKind::Hunk,
        line: format!("@@ {skipped} unchanged lines @@"),
    };
    for (e, k) in edits.into_iter().zip(keep) {
        if k {
            if skipped > 0 {
                out.push(hunk(skipped));
                skipped = 0;
            }
            out.push(e);
        } else {
            skipped += 1;
        }
    }
    if skipped > 0 {
        out.push(hunk(skipped));
    }
    out
}

pub const NO_DIFFERENCES: &str = "No differences in raw data";

/// Lines above which the raw comparison uses the simple diff (1.x used
/// 5,000; the Rust port is fast enough for much larger saves).
pub const MAX_PATIENCE_LINES: usize = 200_000;

/// The raw comparison: both values pretty-printed, diffed and folded.
pub fn json_diff(a: &serde_json::Value, b: &serde_json::Value) -> Vec<DiffLine> {
    let ta = serde_json::to_string_pretty(a).unwrap_or_default();
    let tb = serde_json::to_string_pretty(b).unwrap_or_default();
    let la: Vec<&str> = ta.lines().collect();
    let lb: Vec<&str> = tb.lines().collect();
    if la.len() > MAX_PATIENCE_LINES || lb.len() > MAX_PATIENCE_LINES {
        collapse_context(simple_line_diff(&la, &lb), CONTEXT_LINES)
    } else {
        patience_diff(&la, &lb)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use LineKind::*;

    fn l(kind: LineKind, line: &str) -> DiffLine {
        DiffLine::new(kind, line)
    }

    fn kinds(lines: &[DiffLine], kind: LineKind) -> Vec<&str> {
        lines
            .iter()
            .filter(|x| x.kind == kind)
            .map(|x| x.line.as_str())
            .collect()
    }

    // simpleLineDiff (ported from diff-utils.test.ts)

    #[test]
    fn simple_identical_is_all_context() {
        let lines = ["a", "b", "c"];
        assert_eq!(
            simple_line_diff(&lines, &lines),
            [l(Context, "a"), l(Context, "b"), l(Context, "c")]
        );
    }

    #[test]
    fn simple_single_line_changed() {
        assert_eq!(
            simple_line_diff(&["a", "b", "c"], &["a", "X", "c"]),
            [
                l(Context, "a"),
                l(Removed, "b"),
                l(Added, "X"),
                l(Context, "c")
            ]
        );
    }

    #[test]
    fn simple_empty_and_one_sided() {
        assert!(simple_line_diff(&[], &[]).is_empty());
        assert_eq!(
            simple_line_diff(&[], &["x", "y"]),
            [l(Added, "x"), l(Added, "y")]
        );
        assert_eq!(
            simple_line_diff(&["x", "y"], &[]),
            [l(Removed, "x"), l(Removed, "y")]
        );
    }

    // patienceDiff

    #[test]
    fn patience_identical_says_no_differences() {
        let lines = ["a", "b", "c", "d", "e"];
        let result = patience_diff(&lines, &lines);
        assert_eq!(result.len(), 1);
        assert_eq!(result[0].kind, Hunk);
        assert!(result[0].line.contains("No differences"));
    }

    #[test]
    fn patience_single_line_added() {
        let result = patience_diff(&["a", "b", "c"], &["a", "b", "NEW", "c"]);
        assert_eq!(kinds(&result, Added), ["NEW"]);
    }

    #[test]
    fn patience_single_line_removed() {
        let result = patience_diff(&["a", "b", "c"], &["a", "c"]);
        assert_eq!(kinds(&result, Removed), ["b"]);
    }

    #[test]
    fn patience_collapses_large_identical_sections() {
        let shared: Vec<String> = (0..20).map(|i| format!("line{i}")).collect();
        let s: Vec<&str> = shared.iter().map(String::as_str).collect();
        let a: Vec<&str> = s
            .iter()
            .copied()
            .chain(["OLD"])
            .chain(s.iter().copied())
            .collect();
        let b: Vec<&str> = s
            .iter()
            .copied()
            .chain(["NEW"])
            .chain(s.iter().copied())
            .collect();
        let result = patience_diff(&a, &b);
        assert!(!kinds(&result, Hunk).is_empty());
        assert_eq!(kinds(&result, Removed), ["OLD"]);
        assert_eq!(kinds(&result, Added), ["NEW"]);
        // 20 shared lines on each side, 3 kept next to the change.
        assert_eq!(kinds(&result, Hunk), ["@@ 17 unchanged lines @@"; 2]);
    }

    #[test]
    fn patience_moved_block_uses_unique_anchors() {
        let result = patience_diff(
            &["UNIQUE_A", "common1", "common2"],
            &["common1", "common2", "UNIQUE_B"],
        );
        assert_eq!(kinds(&result, Removed), ["UNIQUE_A"]);
        assert_eq!(kinds(&result, Added), ["UNIQUE_B"]);
        assert_eq!(kinds(&result, Context), ["common1", "common2"]);
    }

    #[test]
    fn patience_without_anchors_falls_back_to_lcs() {
        // Every line repeats, so there is no unique anchor.
        let a = ["x", "y", "x", "y"];
        let b = ["x", "x", "y", "y"];
        let edits = patience_edits(&a, &b);
        let context = edits.iter().filter(|e| e.kind == Context).count();
        assert_eq!(context, 3, "LCS keeps three of the four lines: {edits:?}");
    }

    // collapseContext

    #[test]
    fn collapse_no_changes() {
        let result = collapse_context(vec![l(Context, "a"), l(Context, "b")], 3);
        assert_eq!(result, [l(Hunk, NO_DIFFERENCES)]);
    }

    #[test]
    fn collapse_change_at_start_keeps_context_after() {
        let mut edits = vec![
            l(Removed, "OLD"),
            l(Added, "NEW"),
            l(Context, "c1"),
            l(Context, "c2"),
        ];
        edits.extend((0..10).map(|i| l(Context, &format!("x{i}"))));
        let result = collapse_context(edits, 2);
        assert_eq!(
            result,
            [
                l(Removed, "OLD"),
                l(Added, "NEW"),
                l(Context, "c1"),
                l(Context, "c2"),
                l(Hunk, "@@ 10 unchanged lines @@"),
            ]
        );
    }

    #[test]
    fn collapse_change_at_end_keeps_context_before() {
        let mut edits: Vec<DiffLine> = (0..10).map(|i| l(Context, &format!("x{i}"))).collect();
        edits.push(l(Removed, "OLD"));
        edits.push(l(Added, "NEW"));
        let result = collapse_context(edits, 2);
        assert_eq!(result[0], l(Hunk, "@@ 8 unchanged lines @@"));
        assert!(result.iter().any(|x| x.kind == Removed));
        assert!(result.iter().any(|x| x.kind == Added));
    }

    #[test]
    fn collapse_changes_far_apart() {
        let mut edits = vec![l(Removed, "FIRST_OLD"), l(Added, "FIRST_NEW")];
        edits.extend((0..20).map(|i| l(Context, &format!("mid{i}"))));
        edits.push(l(Removed, "SECOND_OLD"));
        edits.push(l(Added, "SECOND_NEW"));
        let result = collapse_context(edits, 3);
        assert_eq!(kinds(&result, Hunk), ["@@ 14 unchanged lines @@"]);
    }

    #[test]
    fn json_diff_finds_a_changed_value() {
        let a = serde_json::json!({"gold": 10, "name": "Hero", "list": [1, 2, 3]});
        let b = serde_json::json!({"gold": 99, "name": "Hero", "list": [1, 2, 3]});
        let result = json_diff(&a, &b);
        assert_eq!(kinds(&result, Removed), ["  \"gold\": 10,"]);
        assert_eq!(kinds(&result, Added), ["  \"gold\": 99,"]);
    }
}
