//! Penguji regex: daftar kecocokan dengan grup, dan ganti-semua.

use super::{ToolError, check_size};
use std::ops::Range;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RegexFlags {
    pub case_insensitive: bool,
    pub multi_line: bool,
    pub dot_all: bool,
    pub ignore_whitespace: bool,
}

/// Satu kecocokan. `groups` berisi grup tangkap 1.. (tanpa grup 0 = seluruh
/// kecocokan), masing-masing dengan nama (bila ada) dan rentang byte.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegexMatch {
    pub range: Range<usize>,
    pub groups: Vec<(Option<String>, Option<Range<usize>>)>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RegexReport {
    pub matches: Vec<RegexMatch>,
    pub truncated: bool,
}

/// Batas jumlah kecocokan yang dilaporkan.
pub const MAX_MATCHES: usize = 1000;

fn build(pattern: &str, flags: RegexFlags) -> Result<regex::Regex, ToolError> {
    check_size(pattern)?;
    regex::RegexBuilder::new(pattern)
        .case_insensitive(flags.case_insensitive)
        .multi_line(flags.multi_line)
        .dot_matches_new_line(flags.dot_all)
        .ignore_whitespace(flags.ignore_whitespace)
        .size_limit(1 << 20)
        .build()
        .map_err(|e| ToolError::Invalid(e.to_string()))
}

pub fn run_regex(pattern: &str, flags: RegexFlags, text: &str) -> Result<RegexReport, ToolError> {
    check_size(text)?;
    let re = build(pattern, flags)?;
    let names: Vec<Option<String>> = re.capture_names().map(|n| n.map(str::to_string)).collect();
    let mut report = RegexReport::default();
    for caps in re.captures_iter(text) {
        if report.matches.len() == MAX_MATCHES {
            report.truncated = true;
            break;
        }
        let Some(whole) = caps.get(0) else {
            continue;
        };
        let groups = (1..caps.len())
            .map(|i| {
                (
                    names.get(i).cloned().flatten(),
                    caps.get(i).map(|m| m.range()),
                )
            })
            .collect();
        report.matches.push(RegexMatch {
            range: whole.range(),
            groups,
        });
    }
    Ok(report)
}

/// Ganti semua kecocokan; `$1` / `${name}` merujuk grup tangkap.
pub fn replace_all(
    pattern: &str,
    flags: RegexFlags,
    text: &str,
    replacement: &str,
) -> Result<String, ToolError> {
    check_size(text)?;
    check_size(replacement)?;
    let re = build(pattern, flags)?;
    Ok(re.replace_all(text, replacement).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regex_groups_and_flags() {
        let r = run_regex(
            r"(?P<y>\d{4})-(\d{2})",
            RegexFlags::default(),
            "2024-05 and 1999-12",
        )
        .expect("valid");
        assert_eq!(r.matches.len(), 2);
        assert!(!r.truncated);
        let first = &r.matches[0];
        assert_eq!(first.range, 0..7);
        assert_eq!(first.groups[0], (Some("y".to_string()), Some(0..4)));
        assert_eq!(first.groups[1], (None, Some(5..7)));
        let ci = RegexFlags {
            case_insensitive: true,
            ..Default::default()
        };
        assert_eq!(run_regex("abc", ci, "ABC").expect("ci").matches.len(), 1);
        assert_eq!(
            run_regex("abc", RegexFlags::default(), "ABC")
                .expect("cs")
                .matches
                .len(),
            0
        );
        match run_regex("(", RegexFlags::default(), "x") {
            Err(ToolError::Invalid(msg)) => assert!(!msg.is_empty()),
            other => panic!("expected Invalid, got {other:?}"),
        }
        assert_eq!(
            replace_all(r"(\d+)", RegexFlags::default(), "a1b22", "<$1>").expect("replace"),
            "a<1>b<22>"
        );
    }

    #[test]
    fn regex_truncates_at_limit() {
        let text = "x".repeat(2000);
        let r = run_regex(".", RegexFlags::default(), &text).expect("valid");
        assert_eq!(r.matches.len(), MAX_MATCHES);
        assert!(r.truncated);
    }
}
