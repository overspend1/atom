//! Diff lines for the UI: from an edit-like tool call's input (what the server
//! sends with `tool`/`call` events) or from unified diff text (approval
//! previews, the edit tool's output, `git diff`).
//!
//! Tool inputs, as `slim_input` in the CLI's src/app.rs sends them:
//!   write: {path, content}
//!   edit:  {path, old_string?, new_string?, edits?: [{old_string, new_string}]}
//!   patch: {diff}

use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Line {
    /// "add", "del", "ctx", "hunk" (a gap or a header; `text` is its label,
    /// maybe empty) or "more" (`text` says how much was left out).
    pub kind: &'static str,
    pub text: String,
    /// The line number, when known.
    pub no: String,
}

/// Most lines drawn for one diff.
const MAX: usize = 400;
/// Unchanged lines kept around a change.
const CONTEXT: usize = 2;
/// Longest side the exact line diff runs on; past it, old is shown removed and new added.
const LCS_MAX: usize = 400;

fn line(kind: &'static str, text: &str, no: String) -> Line {
    Line { kind, text: text.to_string(), no }
}

/// Keeps a diff to `MAX` lines, saying how many more there were.
fn capped(mut v: Vec<Line>) -> Vec<Line> {
    if v.len() > MAX {
        let more = v.len() - (MAX - 1);
        v.truncate(MAX - 1);
        v.push(line("more", &format!("… {more} more lines"), String::new()));
    }
    v
}

/// Diff lines for an edit-like tool call. Empty when it isn't one.
pub fn from_tool(name: &str, input: &Value) -> Vec<Line> {
    let mut out = vec![];
    match name {
        "write" => {
            let content = input["content"].as_str().unwrap_or("");
            for (i, l) in content.lines().enumerate() {
                out.push(line("add", l, (i + 1).to_string()));
                if out.len() > MAX {
                    let total = content.lines().count();
                    out.truncate(MAX - 1);
                    out.push(line("more", &format!("… {} more lines", total - (MAX - 1)), String::new()));
                    return out;
                }
            }
        }
        "edit" => {
            let mut pairs = vec![];
            if let (Some(o), Some(n)) = (input["old_string"].as_str(), input["new_string"].as_str()) {
                pairs.push((o, n));
            }
            for e in input["edits"].as_array().into_iter().flatten() {
                if let (Some(o), Some(n)) = (e["old_string"].as_str(), e["new_string"].as_str()) {
                    pairs.push((o, n));
                }
            }
            for (k, (o, n)) in pairs.iter().enumerate() {
                if k > 0 {
                    out.push(line("hunk", &format!("edit {}", k + 1), String::new()));
                }
                line_diff(o, n, &mut out);
                if out.len() > MAX {
                    break;
                }
            }
        }
        "patch" => return from_unified(input["diff"].as_str().unwrap_or("")),
        _ => {}
    }
    capped(out)
}

#[derive(Clone, Copy)]
enum Op<'a> {
    Eq(&'a str),
    Del(&'a str),
    Add(&'a str),
}

/// Line diff of two snippets, with `CONTEXT` lines around each change.
fn line_diff(old: &str, new: &str, out: &mut Vec<Line>) {
    let a: Vec<&str> = old.lines().collect();
    let b: Vec<&str> = new.lines().collect();
    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf] {
        suf += 1;
    }
    let (ma, mb) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut ops: Vec<Op<'_>> = a[..pre].iter().map(|l| Op::Eq(l)).collect();
    if ma.len() <= LCS_MAX && mb.len() <= LCS_MAX {
        // Longest common subsequence, then walk it.
        let (m, n) = (ma.len(), mb.len());
        let w = n + 1;
        let mut dp = vec![0u16; (m + 1) * w];
        for i in (0..m).rev() {
            for j in (0..n).rev() {
                dp[i * w + j] = if ma[i] == mb[j] { dp[(i + 1) * w + j + 1] + 1 } else { dp[(i + 1) * w + j].max(dp[i * w + j + 1]) };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < m && j < n {
            if ma[i] == mb[j] {
                ops.push(Op::Eq(ma[i]));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * w + j] >= dp[i * w + j + 1] {
                ops.push(Op::Del(ma[i]));
                i += 1;
            } else {
                ops.push(Op::Add(mb[j]));
                j += 1;
            }
        }
        ops.extend(ma[i..].iter().map(|l| Op::Del(l)));
        ops.extend(mb[j..].iter().map(|l| Op::Add(l)));
    } else {
        ops.extend(ma.iter().map(|l| Op::Del(l)));
        ops.extend(mb.iter().map(|l| Op::Add(l)));
    }
    ops.extend(a[a.len() - suf..].iter().map(|l| Op::Eq(l)));

    // Keep changes and the context around them; a gap between kept runs is a hunk line.
    let changed: Vec<bool> = ops.iter().map(|o| !matches!(o, Op::Eq(_))).collect();
    let near = |k: usize| (k.saturating_sub(CONTEXT)..=(k + CONTEXT).min(ops.len().saturating_sub(1))).any(|x| changed[x]);
    let mut last_kept: Option<usize> = None;
    for (k, op) in ops.iter().enumerate() {
        if !near(k) {
            continue;
        }
        if last_kept.is_some_and(|p| p + 1 != k) {
            out.push(line("hunk", "", String::new()));
        }
        last_kept = Some(k);
        out.push(match *op {
            Op::Eq(l) => line("ctx", l, String::new()),
            Op::Del(l) => line("del", l, String::new()),
            Op::Add(l) => line("add", l, String::new()),
        });
    }
}

/// A line number and a line count.
type Range = (usize, usize);

/// `@@ -12,5 +12,6 @@ fn x` → ((12, 5), (12, 6), "fn x"); counts default to 1.
/// Headers without numbers (`@@ edit 2 @@`) give only the label.
fn hunk_header(l: &str) -> (Option<(Range, Range)>, String) {
    let inner = l.trim_start_matches('@').trim_start();
    let (spec, label) = match inner.find("@@") {
        Some(p) => (inner[..p].trim(), inner[p..].trim_start_matches('@').trim()),
        None => (inner.trim(), ""),
    };
    let range = |s: &str| -> Option<Range> {
        let (a, b) = s.split_once(',').unwrap_or((s, "1"));
        Some((a.parse().ok()?, b.parse().ok()?))
    };
    let mut parts = spec.split_whitespace();
    let nums = match (parts.next(), parts.next()) {
        (Some(o), Some(n)) if o.starts_with('-') && n.starts_with('+') => range(&o[1..]).zip(range(&n[1..])),
        _ => None,
    };
    let label = if nums.is_none() && label.is_empty() { spec } else { label };
    (nums, label.to_string())
}

/// Lines of unified diff text. Text with no `@@` hunk gives nothing.
pub fn from_unified(text: &str) -> Vec<Line> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out: Vec<Line> = vec![];
    // Indexes of file header lines in `out`: dropped again when there is just one file.
    let mut file_heads = vec![];
    let mut hunks = 0;
    let mut first_in_file = true;
    // In a hunk: next old/new line numbers and, when the header gave counts, old/new lines left.
    let mut hunk: Option<(usize, usize, Option<Range>)> = None;
    let mut i = 0;
    while i < lines.len() {
        let l = lines[i];
        i += 1;
        if let Some((o, n, left)) = &mut hunk {
            let done = left.is_some_and(|(a, b)| a == 0 && b == 0);
            let kind = match l.as_bytes().first() {
                _ if done => None,
                Some(b' ') => Some("ctx"),
                Some(b'+') => Some("add"),
                Some(b'-') => Some("del"),
                // An empty context line whose space got trimmed.
                None if left.is_some() => Some("ctx"),
                Some(b'\\') => {
                    continue;
                }
                _ => None,
            };
            if let Some(kind) = kind {
                let body = l.get(1..).unwrap_or("");
                let numbered = left.is_some() || *o > 0 || *n > 0;
                let no = match kind {
                    "del" => *o,
                    _ => *n,
                };
                out.push(line(kind, body, if numbered && no > 0 { no.to_string() } else { String::new() }));
                if kind != "add" {
                    *o += 1;
                }
                if kind != "del" {
                    *n += 1;
                }
                if let Some((a, b)) = left {
                    if kind != "add" {
                        *a = a.saturating_sub(1);
                    }
                    if kind != "del" {
                        *b = b.saturating_sub(1);
                    }
                }
                continue;
            }
            hunk = None;
        }
        if l.starts_with("@@") {
            let (nums, label) = hunk_header(l);
            // A gap between hunks of one file.
            if !first_in_file {
                out.push(line("hunk", &label, String::new()));
            }
            first_in_file = false;
            hunks += 1;
            hunk = Some(match nums {
                Some(((o, oc), (n, nc))) => (o, n, Some((oc, nc))),
                None => (0, 0, None),
            });
            continue;
        }
        let header = l.strip_prefix("+++ ").or_else(|| {
            // `--- path` alone names the file (atom's previews); before `+++` it's the old name.
            l.strip_prefix("--- ").filter(|_| !lines.get(i).is_some_and(|n| n.starts_with("+++ ")))
        });
        if let Some(path) = header {
            let path = path.split('\t').next().unwrap_or(path).trim();
            let path = path.strip_prefix("b/").or_else(|| path.strip_prefix("a/")).unwrap_or(path);
            let path = path.strip_suffix(" (overwrite)").unwrap_or(path);
            file_heads.push(out.len());
            out.push(line("hunk", path, String::new()));
            first_in_file = true;
            continue;
        }
        let t = l.trim();
        if let Some(more) = t.strip_prefix("[…").and_then(|m| m.strip_suffix("…]")) {
            out.push(line("more", &format!("…{}", more.trim_end()), String::new()));
        }
    }
    if hunks == 0 {
        return vec![];
    }
    if file_heads.len() == 1 {
        out.remove(file_heads[0]);
    }
    capped(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn kinds(v: &[Line]) -> String {
        v.iter()
            .map(|l| match l.kind {
                "add" => format!("+{}", l.text),
                "del" => format!("-{}", l.text),
                "ctx" => format!(" {}", l.text),
                "hunk" => format!("@{}", l.text),
                _ => format!("~{}", l.text),
            })
            .collect::<Vec<_>>()
            .join("|")
    }

    #[test]
    fn edit_snippets() {
        let v = from_tool("edit", &json!({"path": "a.rs", "old_string": "a\nb\nc\nd\ne\nf\ng\nh", "new_string": "a\nB\nc\nd\ne\nf\ng\nH"}));
        assert_eq!(kinds(&v), " a|-b|+B| c| d|@| f| g|-h|+H");
        let v = from_tool("edit", &json!({"edits": [{"old_string": "x", "new_string": "y"}, {"old_string": "p\nq", "new_string": "p"}]}));
        assert_eq!(kinds(&v), "-x|+y|@edit 2| p|-q");
        assert!(from_tool("bash", &json!({"command": "ls"})).is_empty());
    }

    #[test]
    fn writes_and_caps() {
        let v = from_tool("write", &json!({"path": "n", "content": "one\ntwo"}));
        assert_eq!(v, vec![line("add", "one", "1".into()), line("add", "two", "2".into())]);
        let big: String = (0..1000).map(|i| format!("{i}\n")).collect();
        let v = from_tool("write", &json!({"content": big}));
        assert_eq!(v.len(), MAX);
        assert_eq!(v.last().unwrap().text, "… 601 more lines");
        let old: String = (0..900).map(|i| format!("o{i}\n")).collect();
        let v = from_tool("edit", &json!({"old_string": old, "new_string": "n"}));
        assert_eq!(v.len(), MAX);
        assert_eq!(v[0].kind, "del");
    }

    #[test]
    fn unified() {
        // atom's own preview: `--- path`, numbered hunks, a cut marker.
        let v = from_unified("--- src/a.rs\n@@ -10,3 +10,3 @@ fn x\n a\n-b\n+B\n c\n@@ -40,2 +40,1 @@\n-gone\n z\n[… 3 more lines …]");
        assert_eq!(kinds(&v), " a|-b|+B| c|@|-gone| z|~… 3 more lines");
        assert_eq!((v[0].no.as_str(), v[1].no.as_str(), v[2].no.as_str(), v[3].no.as_str()), ("10", "11", "11", "12"));
        assert_eq!(v[5].no, "40");
        // git diff of two files; text after a hunk isn't part of it.
        let g = "diff --git a/x b/x\nindex 1..2\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-1\n+2\nnotice: done\ndiff --git a/y b/y\n--- a/y\n+++ b/y\n@@ -0,0 +1,2 @@\n+n\n+m\n\\ No newline at end of file";
        assert_eq!(kinds(&from_unified(g)), "@x|-1|+2|@y|+n|+m");
        // The edit tool's output: a header line, the diff, then notices.
        let e = "edited a.py\n@@ -2,2 +2,2 @@\n-x = 1\n+x = 2\n y\n\nLSP: 1 warning\n- not a diff line";
        assert_eq!(kinds(&from_unified(e)), "-x = 1|+x = 2| y");
        // Not a diff.
        assert!(from_unified("- a list\n- of things\n+ plus").is_empty());
        assert!(from_unified("").is_empty());
        // A patch tool call.
        assert_eq!(kinds(&from_tool("patch", &json!({"diff": "--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b"}))), "-a|+b");
    }
}
