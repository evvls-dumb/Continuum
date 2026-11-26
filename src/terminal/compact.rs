use schemars::JsonSchema;
use serde::Serialize;

#[derive(Default, Debug, Serialize, JsonSchema)]
pub(super) struct Savings {
    repeated_lines: usize,
    progress_updates: usize,
    bytes_saved: usize,
}

/// Compact complete records within a page. Cursors and retained data are
/// computed before this transformation. Partial records remain byte-for-byte.
pub(super) fn compact(text: String, starts_line: bool) -> (String, Option<Savings>) {
    let mut lines = text.split_inclusive('\n').peekable();
    let mut result = None;
    let mut stats = Savings::default();
    let mut offset = if starts_line {
        0
    } else {
        lines.next().map_or(0, str::len)
    };
    let mut copied_through = 0;
    while let Some(line) = lines.next() {
        if !line.ends_with('\n') {
            break;
        }
        let start = offset;
        let mut count = 0;
        while lines.next_if_eq(&line).is_some() {
            count += 1;
        }
        offset += (count + 1) * line.len();
        if count > 1 && count * line.len() >= 48 {
            let output = result.get_or_insert_with(String::new);
            output.push_str(&text[copied_through..start]);
            output.push_str(line);
            use std::fmt::Write as _;
            let _ = writeln!(output, "[previous line repeated {count} times]");
            copied_through = offset;
            stats.repeated_lines += count;
        } else if count == 0
            && let Some((initial, last, omitted)) = progress(line)
        {
            let output = result.get_or_insert_with(String::new);
            output.push_str(&text[copied_through..start]);
            output.push_str(initial);
            output.push('\r');
            output.push_str(last);
            copied_through = offset;
            stats.progress_updates += omitted;
        }
    }
    if let Some(mut result) = result {
        result.push_str(&text[copied_through..]);
        stats.bytes_saved = text.len().saturating_sub(result.len());
        // Report fields cost tokens themselves. Leave marginal pages untouched.
        if stats.bytes_saved >= 96 {
            return (result, Some(stats));
        }
    }
    (text, None)
}

fn progress(line: &str) -> Option<(&str, &str, usize)> {
    let mut frames = line.split('\r');
    let first = frames.next()?;
    let (label, mut previous) = progress_frame(first)?;
    let mut count = 1;
    let mut last = first;
    for frame in frames {
        let (current_label, percent) = progress_frame(frame.trim_end_matches('\n'))?;
        if label != current_label || percent < previous {
            return None;
        }
        previous = percent;
        last = frame;
        count += 1;
    }
    (count >= 4 && line.len() >= first.len() + last.len() + 25).then(|| (first, last, count - 2))
}

fn progress_frame(frame: &str) -> Option<(&str, u8)> {
    let (bar, percent) = frame.strip_suffix('%')?.rsplit_once(' ')?;
    let (label, bar) = bar.strip_suffix(']')?.rsplit_once('[')?;
    if label.trim().is_empty()
        || bar.is_empty()
        || !bar
            .bytes()
            .all(|b| matches!(b, b'#' | b'=' | b'>' | b'-' | b' ' | b'.'))
        || percent.is_empty()
        || !percent.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let percent = percent.parse().ok().filter(|&percent| percent <= 100)?;
    Some((label, percent))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn compresses_repeats_and_monotonic_progress_preserving_diagnostics() {
        let warning = "warning: no Qt component found\n";
        let source = format!(
            "{}{}\nERROR: failed step\n  at naïve.rs:2\npartial",
            warning.repeat(20),
            "Build [#   ] 10%\rBuild [##  ] 30%\rBuild [### ] 80%\rBuild [####] 100%"
        );
        let (output, stats) = compact(source, true);
        let stats = stats.unwrap();
        assert_eq!(stats.repeated_lines, 19);
        assert_eq!(stats.progress_updates, 2);
        assert!(output.contains(warning));
        assert!(output.contains("Build [#   ] 10%\rBuild [####] 100%\n"));
        assert!(output.ends_with("ERROR: failed step\n  at naïve.rs:2\npartial"));
    }

    #[test]
    fn keeps_unique_and_ambiguous_updates() {
        for value in [
            "some text\nWARNING there\rBuild [####] 100%\n",
            "Build [####] 80%\rBuild [##  ] 20%\rBuild [### ] 30%\rBuild [####] 40%\n",
            "\n\n\nshort\nshort\nshort\npartial",
            "short repeat of a sales tag\nshort repeat of a sales tag\nshort repeat of a sales tag\n",
        ] {
            assert_eq!(compact(value.into(), true).0, value);
        }
    }

    proptest! {
        #[test]
        fn never_expands_and_preserves_partial_tail(prefix in "([a-z ]{0,50}\\n){0,30}", tail in "[a-z A-Z]{0,40}") {
            let source = format!("{prefix}{tail}");
            let (compacted, _) = compact(source.clone(), false);
            prop_assert!(compacted.len() <= source.len());
            prop_assert!(compacted.ends_with(&tail));
        }
    }
}
