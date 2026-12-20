//! Unified diff helper for `--diff`.

use std::fmt::Write;

const NO_NEWLINE_MARKER: &str = "\\ No newline at end of file";

#[derive(Clone, Copy, PartialEq, Eq)]
struct Line<'a> {
    text: &'a str,
    terminated: bool,
}

fn split_lines(s: &str) -> Vec<Line<'_>> {
    if s.is_empty() {
        return Vec::new();
    }
    s.split_inclusive('\n')
        .map(|chunk| match chunk.strip_suffix('\n') {
            Some(text) => Line {
                text,
                terminated: true,
            },
            None => Line {
                text: chunk,
                terminated: false,
            },
        })
        .collect()
}

/// Produce a unified diff between `old` and `new` with the given file label.
///
/// Trims any shared prefix and suffix before running LCS on the changed middle,
/// so surgical edits on large files stay fast and low-memory. Differences in
/// final newline presence are surfaced with `\ No newline at end of file`.
pub fn unified_diff(old: &str, new: &str, label: &str) -> String {
    if old == new {
        return String::new();
    }
    let old_lines = split_lines(old);
    let new_lines = split_lines(new);

    // Trim common prefix.
    let mut prefix = 0;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }

    // Trim common suffix (without overlapping the prefix).
    let mut suffix = 0;
    while suffix < (old_lines.len() - prefix)
        && suffix < (new_lines.len() - prefix)
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old_lines[prefix..old_lines.len() - suffix];
    let new_mid = &new_lines[prefix..new_lines.len() - suffix];

    // Emit leading prefix, LCS of the differing middle, and trailing suffix.
    let mut ops: Vec<(char, Line<'_>)> = Vec::with_capacity(old_lines.len().max(new_lines.len()));
    for &l in &old_lines[..prefix] {
        ops.push((' ', l));
    }

    let lcs = lcs_table(old_mid, new_mid);
    let mut mid_ops = Vec::with_capacity(old_mid.len() + new_mid.len());
    let mut ii = old_mid.len();
    let mut jj = new_mid.len();
    while ii > 0 || jj > 0 {
        if ii > 0 && jj > 0 && old_mid[ii - 1] == new_mid[jj - 1] {
            mid_ops.push((' ', old_mid[ii - 1]));
            ii -= 1;
            jj -= 1;
        } else if jj > 0 && (ii == 0 || lcs[ii][jj - 1] >= lcs[ii - 1][jj]) {
            mid_ops.push(('+', new_mid[jj - 1]));
            jj -= 1;
        } else {
            mid_ops.push(('-', old_mid[ii - 1]));
            ii -= 1;
        }
    }
    mid_ops.reverse();
    ops.extend(mid_ops);

    for &l in &old_lines[old_lines.len() - suffix..] {
        ops.push((' ', l));
    }

    // Group changes into hunks with 3 lines of context.
    let context = 3;
    let mut i = 0;
    let mut hunks_out: Vec<String> = Vec::new();
    while i < ops.len() {
        while i < ops.len() && ops[i].0 == ' ' {
            i += 1;
        }
        if i >= ops.len() {
            break;
        }
        let start = i.saturating_sub(context);
        let mut end = i;
        while end < ops.len() {
            if ops[end].0 != ' ' {
                end += 1;
            } else {
                let mut j = end;
                let mut found_change = false;
                while j < ops.len() && j < end + 2 * context + 1 {
                    if ops[j].0 != ' ' {
                        found_change = true;
                        break;
                    }
                    j += 1;
                }
                if found_change {
                    end = j;
                } else {
                    break;
                }
            }
        }
        let end = (end + context).min(ops.len());

        let old_before = ops[..start].iter().filter(|(op, _)| *op != '+').count();
        let new_before = ops[..start].iter().filter(|(op, _)| *op != '-').count();
        let old_count = ops[start..end].iter().filter(|(op, _)| *op != '+').count();
        let new_count = ops[start..end].iter().filter(|(op, _)| *op != '-').count();

        let mut hunk = String::new();
        let _ = writeln!(
            hunk,
            "@@ -{},{} +{},{} @@",
            old_before + 1,
            old_count,
            new_before + 1,
            new_count
        );
        for &(op, line) in &ops[start..end] {
            let _ = writeln!(hunk, "{op}{}", line.text);
            if !line.terminated {
                let _ = writeln!(hunk, "{NO_NEWLINE_MARKER}");
            }
        }
        hunks_out.push(hunk);
        i = end;
    }

    if hunks_out.is_empty() {
        return String::new();
    }

    let mut result = format!("--- a/{label}\n+++ b/{label}\n");
    for h in hunks_out {
        result.push_str(&h);
    }
    result
}

fn lcs_table(a: &[Line<'_>], b: &[Line<'_>]) -> Vec<Vec<usize>> {
    let m = a.len();
    let n = b.len();
    let mut table = vec![vec![0usize; n + 1]; m + 1];
    for i in 1..=m {
        for j in 1..=n {
            if a[i - 1] == b[j - 1] {
                table[i][j] = table[i - 1][j - 1] + 1;
            } else {
                table[i][j] = table[i - 1][j].max(table[i][j - 1]);
            }
        }
    }
    table
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identical_and_empty_produce_empty_diff() {
        assert_eq!(unified_diff("", "", "f"), "");
        assert_eq!(unified_diff("a\nb\n", "a\nb\n", "f"), "");
    }

    #[test]
    fn single_line_change_has_context_hunk() {
        let old = "1\n2\n3\n4\n5\n";
        let new = "1\n2\nTHREE\n4\n5\n";
        let d = unified_diff(old, new, "num.txt");
        assert!(d.starts_with("--- a/num.txt\n+++ b/num.txt\n"));
        assert!(d.contains("@@ -1,5 +1,5 @@\n"));
        assert!(d.contains("-3\n+THREE\n"));
    }

    #[test]
    fn trailing_newline_change_is_reported() {
        let d = unified_diff("a\n", "a", "f");
        assert!(d.contains("-a\n+a\n\\ No newline at end of file\n"), "{d}");
        let d2 = unified_diff("a", "a\n", "f");
        assert!(
            d2.contains("-a\n\\ No newline at end of file\n+a\n"),
            "{d2}"
        );
    }

    #[test]
    fn distant_changes_split_into_separate_hunks() {
        let mut old: Vec<String> = (1..=30).map(|i| format!("line {i}")).collect();
        let mut new = old.clone();
        old[1] = "old top".into();
        new[1] = "new top".into();
        old[28] = "old bot".into();
        new[28] = "new bot".into();
        let d = unified_diff(&(old.join("\n") + "\n"), &(new.join("\n") + "\n"), "big");
        assert_eq!(d.matches("@@ ").count(), 2, "{d}");
    }

    #[test]
    fn large_common_prefix_and_suffix_stay_fast() {
        let mut lines: Vec<String> = (0..5000).map(|i| format!("item_{i} = {i}")).collect();
        let old = lines.join("\n") + "\n";
        lines[2500] = "item_2500 = 999999".into();
        let new = lines.join("\n") + "\n";
        let d = unified_diff(&old, &new, "large.toml");
        assert!(
            d.contains("-item_2500 = 2500\n+item_2500 = 999999\n"),
            "{d}"
        );
    }
}
