//! Assistant Markdown → blocks the UI can draw. Slint's `StyledText` takes a
//! CommonMark subset (paragraphs, emphasis, strikethrough, code spans, links,
//! lists, `<font color>`/`<u>`) and refuses the rest, so headings, quotes,
//! rules, code and tables become their own blocks and every text handed to
//! `StyledText::from_markdown` is cleaned of what it can't take.
//!
//! Slint draws every line break as a new line and puts no gap between
//! paragraphs, so the UI spaces blocks apart instead: each paragraph is its own
//! `Prose` block, except a list, which stays one block.

#[derive(Debug, Clone, PartialEq)]
pub enum Block {
    /// StyledText markdown: paragraphs, inline styles, lists.
    Prose(String),
    /// Text is StyledText markdown, without the leading `#`s.
    Heading { level: u8, text: String },
    /// Raw code, no markup.
    Code { lang: String, text: String },
    /// StyledText markdown of the quoted lines, `>` stripped.
    Quote(String),
    Rule,
    /// Cells are StyledText markdown; every row has the header's length.
    Table { header: Vec<String>, rows: Vec<Vec<String>> },
}

/// Tabs to spaces (4 columns), so indentation can be measured.
fn untab(line: &str) -> std::borrow::Cow<'_, str> {
    if !line.contains('\t') {
        return line.into();
    }
    let mut out = String::with_capacity(line.len() + 8);
    for c in line.chars() {
        if c == '\t' {
            let n = 4 - out.chars().count() % 4;
            out.extend(std::iter::repeat_n(' ', n));
        } else {
            out.push(c);
        }
    }
    out.into()
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// `---`, `***`, `___`, spaces allowed between.
fn is_rule(t: &str) -> bool {
    let mut kind = None;
    let mut n = 0;
    for c in t.trim().chars() {
        match c {
            ' ' | '\t' => {}
            '-' | '*' | '_' if kind.is_none_or(|k| k == c) => {
                kind = Some(c);
                n += 1;
            }
            _ => return false,
        }
    }
    n >= 3
}

/// A line of only `=` or only `-` (a setext underline when it follows text).
fn underline(t: &str) -> Option<char> {
    let t = t.trim();
    let c = t.chars().next()?;
    ((c == '=' || c == '-') && t.chars().all(|x| x == c)).then_some(c)
}

/// `# Title ##` → (1, "Title").
fn atx(t: &str) -> Option<(u8, &str)> {
    let t = t.trim_start();
    let n = t.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&n) {
        return None;
    }
    let rest = &t[n..];
    if !rest.is_empty() && !rest.starts_with([' ', '\t']) {
        return None;
    }
    let mut text = rest.trim();
    // A closing run of #s, after a space, isn't part of the title.
    let closing = text.trim_end_matches('#');
    if closing.is_empty() || closing.ends_with([' ', '\t']) {
        text = closing.trim_end();
    }
    Some((n as u8, text))
}

/// A fence opener: (fence, info). Backtick fences can't have backticks in the info string.
fn fence(t: &str) -> Option<(String, &str)> {
    let t = t.trim_start();
    let ch = t.chars().next().filter(|&c| c == '`' || c == '~')?;
    let n = t.chars().take_while(|&c| c == ch).count();
    if n < 3 {
        return None;
    }
    let info = t[n..].trim();
    if ch == '`' && info.contains('`') {
        return None;
    }
    Some((ch.to_string().repeat(n), info))
}

fn closes(t: &str, fence: &str) -> bool {
    let t = t.trim();
    let ch = fence.chars().next().unwrap_or('`');
    t.len() >= fence.len() && t.chars().all(|c| c == ch)
}

/// A list item: (marker as written, content).
fn list_item(t: &str) -> Option<(&str, &str)> {
    let t = t.trim_start();
    let b = t.as_bytes();
    let m = if matches!(b.first(), Some(b'-' | b'*' | b'+')) {
        1
    } else {
        let d = b.iter().take_while(|c| c.is_ascii_digit()).count();
        if !(1..=9).contains(&d) || !matches!(b.get(d), Some(b'.' | b')')) {
            return None;
        }
        d + 1
    };
    match b.get(m) {
        None => Some((&t[..m], "")),
        Some(b' ' | b'\t') => Some((&t[..m], t[m..].trim_start())),
        _ => None,
    }
}

fn is_table_row(t: &str) -> bool {
    t.trim_start().starts_with('|')
}

/// `|:--|--:|` and friends.
fn is_align_row(t: &str) -> bool {
    let cells = split_row(t);
    !cells.is_empty()
        && cells.iter().all(|c| {
            let c = c.trim().trim_start_matches(':').trim_end_matches(':');
            !c.is_empty() && c.chars().all(|x| x == '-')
        })
}

/// Cells of a table row, split on unescaped pipes.
fn split_row(t: &str) -> Vec<String> {
    let t = t.trim();
    let t = t.strip_prefix('|').unwrap_or(t);
    let t = if t.ends_with('|') && !t.ends_with("\\|") { &t[..t.len() - 1] } else { t };
    let mut cells = vec![String::new()];
    let mut chars = t.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\\' if chars.peek() == Some(&'|') => {
                chars.next();
                cells.last_mut().unwrap().push('|');
            }
            '|' => cells.push(String::new()),
            _ => cells.last_mut().unwrap().push(c),
        }
    }
    cells.into_iter().map(|c| c.trim().to_string()).collect()
}

/// One line of content where StyledText can't take a block construct:
/// headings turn bold, quote markers go, fences and underlines are escaped,
/// rules vanish.
fn safe_content(t: &str) -> String {
    let t = t.trim();
    if let Some((_, text)) = atx(t) {
        return if text.is_empty() { String::new() } else { format!("**{text}**") };
    }
    if t.starts_with('>') {
        return safe_content(t.trim_start_matches(['>', ' ']));
    }
    if is_rule(t) {
        return String::new();
    }
    if underline(t).is_some() || fence(t).is_some() || t.starts_with("```") {
        return format!("\\{t}");
    }
    t.to_string()
}

/// `[ ] task` → `☐ task`, `[x] done` → `☑ done`.
fn task(content: &str) -> std::borrow::Cow<'_, str> {
    for (box_, mark) in [("[ ]", "☐"), ("[x]", "☑"), ("[X]", "☑")] {
        if let Some(rest) = content.strip_prefix(box_)
            && (rest.is_empty() || rest.starts_with(' ')) {
                return format!("{mark}{rest}").into();
            }
    }
    content.into()
}

/// Inline cleanup of a whole block: `<`/`>` become entities outside code
/// spans (StyledText reads them as HTML), autolinks become links, images
/// become links to the image.
fn inline(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len() + 16);
    let mut i = 0;
    while i < s.len() {
        let c = b[i];
        match c {
            b'\\' if i + 1 < s.len() && b[i + 1].is_ascii_punctuation() => {
                out.push_str(&s[i..i + 2]);
                i += 2;
            }
            b'`' => {
                let n = b[i..].iter().take_while(|&&x| x == b'`').count();
                // A code span closes at the next run of exactly n backticks.
                let mut j = i + n;
                let mut end = None;
                while j < s.len() {
                    if b[j] == b'`' {
                        let m = b[j..].iter().take_while(|&&x| x == b'`').count();
                        if m == n {
                            end = Some(j + m);
                            break;
                        }
                        j += m;
                    } else {
                        j += 1;
                    }
                }
                match end {
                    Some(e) => {
                        out.push_str(&s[i..e]);
                        i = e;
                    }
                    None => {
                        out.push_str(&s[i..i + n]);
                        i += n;
                    }
                }
            }
            b'<' => {
                let rest = &s[i + 1..];
                let auto = rest.find('>').map(|e| &rest[..e]).filter(|u| {
                    (u.starts_with("http://") || u.starts_with("https://") || u.starts_with("mailto:")) && !u.contains([' ', '<'])
                });
                match auto {
                    Some(u) => {
                        out.push_str(&format!("[{u}]({u})"));
                        i += u.len() + 2;
                    }
                    None => {
                        out.push_str("&lt;");
                        i += 1;
                    }
                }
            }
            b'>' => {
                out.push_str("&gt;");
                i += 1;
            }
            b'!' if b.get(i + 1) == Some(&b'[') && s[i..].find("](").is_some_and(|p| !s[i..i + p].contains('\n')) => {
                // `![alt](url)` → `[alt](url)`
                i += 1;
            }
            _ => {
                let ch = s[i..].chars().next().unwrap_or(' ');
                out.push(ch);
                i += ch.len_utf8();
            }
        }
    }
    out
}

/// Headings and table cells: one line, no block constructs, inline cleanup.
fn inline_line(t: &str) -> String {
    let t = t.trim();
    let t = if t.starts_with(['>', '#']) || is_rule(t) || underline(t).is_some() || t.starts_with("```") || t.starts_with("~~~") {
        format!("\\{t}")
    } else {
        t.to_string()
    };
    inline(&t)
}

#[derive(Default)]
struct Builder {
    out: Vec<Block>,
    /// Lines of the prose block being gathered (already made safe).
    prose: Vec<String>,
    /// Inside a list: (original marker indent, output content column) per level.
    list: Vec<(usize, usize)>,
    /// The current prose paragraph has text (a setext underline would apply to it).
    para: bool,
}

impl Builder {
    fn flush(&mut self) {
        let s = self.prose.join("\n");
        if !s.trim().is_empty() {
            self.out.push(Block::Prose(inline(s.trim_matches('\n'))));
        }
        self.prose.clear();
        self.list.clear();
        self.para = false;
    }

    fn list_line(&mut self, indent: usize, marker: &str, content: &str) {
        while self.list.last().is_some_and(|&(ind, _)| indent <= ind) {
            self.list.pop();
        }
        // Too deep a nesting is shown at the deepest level kept.
        if self.list.len() >= 6 {
            self.list.pop();
        }
        let col = self.list.last().map_or(0, |&(_, c)| c);
        let marker = if marker.len() > 1 && !marker.ends_with('.') { format!("{}.", &marker[..marker.len() - 1]) } else { marker.to_string() };
        let content = safe_content(&task(content));
        self.prose.push(format!("{}{marker} {content}", " ".repeat(col)));
        self.list.push((indent, col + marker.len() + 1));
        self.para = false;
    }
}

pub fn blocks(md: &str) -> Vec<Block> {
    let mut b = Builder::default();
    let lines: Vec<std::borrow::Cow<'_, str>> = md.lines().map(untab).collect();
    // A message still streaming may end halfway into a construct: a lone `-`
    // or `#` there is the start of something, not a heading underline.
    let last_partial = !md.ends_with('\n')
        && lines.last().is_some_and(|l| {
            let t = l.trim();
            !t.is_empty() && t.len() < 3 && t.chars().all(|c| "-=*#>`~_+".contains(c))
        });
    let end = lines.len() - usize::from(last_partial);
    let mut i = 0;
    while i < end {
        let line = &*lines[i];
        let t = line.trim();
        let indent = indent_of(line);
        i += 1;

        // Fenced code, at any indent and right after a list marker too (models
        // indent fences inside list items). The list goes on after it.
        let fenced = fence(line).map(|f| (f, indent)).or_else(|| {
            let (m, c) = list_item(line)?;
            fence(c).map(|f| (f, indent + m.len() + 1))
        });
        if let Some(((fence_str, info), indent)) = fenced {
            b.flush();
            let lang = info.split_whitespace().next().unwrap_or("").to_string();
            let mut code = vec![];
            while i < lines.len() {
                let l = &*lines[i];
                i += 1;
                if closes(l, &fence_str) && indent_of(l) <= indent + 3 {
                    break;
                }
                let strip = indent_of(l).min(indent);
                code.push(&l[strip..]);
            }
            b.out.push(Block::Code { lang, text: code.join("\n") });
            continue;
        }
        if t.is_empty() {
            if b.list.is_empty() {
                b.flush();
            } else {
                // A list stays one block while it goes on after the gap.
                let next = lines[i..end].iter().find(|l| !l.trim().is_empty());
                if !next.is_some_and(|n| list_item(n).is_some() || indent_of(n) >= 2) {
                    b.flush();
                }
            }
            b.para = false;
            continue;
        }
        if is_table_row(line) || (t.contains('|') && lines.get(i).is_some_and(|n| is_align_row(n))) {
            b.flush();
            let mut rows = vec![split_row(line)];
            while i < end && lines[i].contains('|') && !lines[i].trim().is_empty() {
                rows.push(split_row(&lines[i]));
                i += 1;
            }
            let header = rows.remove(0);
            if rows.first().is_some_and(|r| r.iter().all(|c| is_align_row(c))) {
                rows.remove(0);
            }
            let n = header.len();
            let cell = |c: &String| inline_line(c);
            b.out.push(Block::Table {
                header: header.iter().map(cell).collect(),
                rows: rows
                    .iter()
                    .map(|r| {
                        let mut r: Vec<String> = r.iter().take(n).map(cell).collect();
                        r.resize(n, String::new());
                        r
                    })
                    .collect(),
            });
            continue;
        }
        let in_list = !b.list.is_empty();
        // An indented line inside a list continues it, whatever it holds.
        let continuation = in_list && indent >= 2;
        if !continuation {
            if let Some((level, text)) = atx(line) {
                b.flush();
                if !text.is_empty() {
                    b.out.push(Block::Heading { level, text: inline_line(text) });
                }
                continue;
            }
            if t.starts_with('>') {
                b.flush();
                let mut q = vec![safe_content(t)];
                while i < end && lines[i].trim_start().starts_with('>') {
                    q.push(safe_content(&lines[i]));
                    i += 1;
                }
                let q: Vec<String> = q.into_iter().filter(|l| !l.is_empty()).collect();
                if !q.is_empty() {
                    b.out.push(Block::Quote(inline(&q.join("\n"))));
                }
                continue;
            }
            if let Some(u) = underline(t).filter(|_| b.para && !in_list) {
                if u == '-' && t.len() >= 3 {
                    b.flush();
                    b.out.push(Block::Rule);
                } else {
                    // Setext heading: the paragraph above is its text.
                    let text = b.prose.pop().unwrap_or_default();
                    b.flush();
                    b.out.push(Block::Heading { level: if u == '=' { 1 } else { 2 }, text: inline_line(&text) });
                }
                continue;
            }
            if is_rule(t) {
                b.flush();
                b.out.push(Block::Rule);
                continue;
            }
        }
        if let Some((marker, content)) = list_item(line) {
            if !in_list && b.para {
                // The paragraph that introduces a list stays with it.
                b.para = false;
            }
            b.list_line(if in_list { indent } else { 0 }, marker, content);
            continue;
        }
        if in_list {
            // Continuation text sits at the content column of its item.
            let col = b.list.last().map_or(0, |&(_, c)| c);
            let text = safe_content(t);
            if !text.is_empty() {
                b.prose.push(format!("{}{text}", " ".repeat(col)));
            }
            continue;
        }
        let text = safe_content(t);
        if !text.is_empty() {
            b.prose.push(text);
            b.para = true;
        }
    }
    b.flush();
    b.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(b: &[Block]) -> Vec<&str> {
        let mut v = vec![];
        for x in b {
            match x {
                Block::Prose(s) | Block::Quote(s) | Block::Heading { text: s, .. } => v.push(s.as_str()),
                Block::Table { header, rows } => {
                    v.extend(header.iter().map(|s| s.as_str()));
                    for r in rows {
                        v.extend(r.iter().map(|s| s.as_str()));
                    }
                }
                Block::Code { .. } | Block::Rule => {}
            }
        }
        v
    }

    fn all_parse(md: &str) -> Vec<Block> {
        let b = blocks(md);
        for t in texts(&b) {
            if let Err(e) = slint::StyledText::from_markdown(t) {
                panic!("StyledText refused {t:?} (from {md:?}): {e}");
            }
        }
        b
    }

    #[test]
    fn splits_code_and_prose() {
        let b = all_parse("# Title\nSome `Vec<u8>` and a<b\n\n```rust\nfn main() {}\n```\nafter\n| a | b |\n|---|---|\n| 1 | 2 |");
        assert_eq!(b[0], Block::Heading { level: 1, text: "Title".into() });
        assert_eq!(b[1], Block::Prose("Some `Vec<u8>` and a&lt;b".into()));
        assert_eq!(b[2], Block::Code { lang: "rust".into(), text: "fn main() {}".into() });
        assert_eq!(b[3], Block::Prose("after".into()));
        assert_eq!(b[4], Block::Table { header: vec!["a".into(), "b".into()], rows: vec![vec!["1".into(), "2".into()]] });
        assert_eq!(blocks("```\nopen"), vec![Block::Code { lang: "".into(), text: "open".into() }]);
    }

    #[test]
    fn lists_stay_together_and_tasks_get_boxes() {
        let b = all_parse("Steps:\n- [ ] one\n\n- [x] two\n    - nested\n\n          deep text\n1) first\n\nAfter");
        assert_eq!(b.len(), 2, "{b:?}");
        let Block::Prose(p) = &b[0] else { panic!() };
        assert!(p.contains("- ☐ one") && p.contains("- ☑ two") && p.contains("  - nested"), "{p}");
        assert!(p.contains("1. first"), "{p}");
        assert!(!p.contains("\n\n"), "a loose list draws bullets on their own lines: {p}");
        assert_eq!(b[1], Block::Prose("After".into()));
    }

    #[test]
    fn headings_rules_quotes_and_setext() {
        let b = all_parse("Intro\n===\ntext\n---\n> quoted *a*\n> > nested\n#hashtag\n####### seven\n* * *\n## Closing ##");
        assert_eq!(b[0], Block::Heading { level: 1, text: "Intro".into() });
        assert_eq!(b[1], Block::Prose("text".into()));
        assert_eq!(b[2], Block::Rule);
        assert_eq!(b[3], Block::Quote("quoted *a*\nnested".into()));
        assert_eq!(b[4], Block::Prose("#hashtag\n####### seven".into()));
        assert_eq!(b[5], Block::Rule);
        assert_eq!(b[6], Block::Heading { level: 2, text: "Closing".into() });
    }

    #[test]
    fn streaming_cuts() {
        assert_eq!(blocks("Some text\n-"), vec![Block::Prose("Some text".into())]);
        assert_eq!(blocks("| a | b"), vec![Block::Table { header: vec!["a".into(), "b".into()], rows: vec![] }]);
        assert_eq!(blocks("x\n```py\nprint(1)"), vec![Block::Prose("x".into()), Block::Code { lang: "py".into(), text: "print(1)".into() }]);
    }

    #[test]
    fn nothing_styledtext_refuses() {
        let nasty = [
            "- # heading in a list\n- > quote in a list\n- ---\n- ```\n  code\n  ```\n- after",
            "#hashtag and # real\n#\n##\n# \n######",
            "1) item\n2) item\n10. ten",
            "<div>html</div>\n<script>alert(1)</script>\n<!-- comment -->\n<br/>",
            "inline <b>bold</b> and <https://example.com> and <mailto:a@b.c>",
            "* * *\n- - -\n___\n***",
            "Title\n===\nSub\n---\nx\n-\ny\n--",
            "![img](https://x/y.png) and ![](z)",
            "    indented code?\n\n\tTabbed",
            "> # Quote heading\n> ```\n> code\n> ```\n> - list\n>\n> ---",
            "- a\n        way too deep\n            - deeper item",
            "| h1 | h2 |\n|:--|--:|\n| `a|b` | x \\| y |\n| --- | # not heading |\n| > q |",
            "a | b\n--|--\n1 | 2",
            "**unclosed bold\n*em* `code` ~~strike~~ [link](http://x) [ref][1]\n\n[1]: http://y",
            "Some text  \nhard break\\\nanother",
            "1. one\n\n   para in item\n\n   ```sh\n   ls\n   ```\n2. two",
            "- [ ] task\n- [x] done\n- [X] Done\n- [ ]",
            "&lt; entity &amp; <",
            "<details><summary>x</summary>\n\nbody\n</details>",
            "Term\n: definition",
            "Footnote[^1]\n\n[^1]: note",
            "$$\nmath\n$$ and $x$",
            "+ plus\n+ list\n\n10) ten\n11) eleven",
            "````\n```\nnested fence\n```\n````",
            "\t- tab list\n\t\t- tab nested",
            ">",
            "#",
            "",
            "\n\n\n",
            "`` code with ` tick `` and `unclosed <b>",
            "line with trailing backslash\\",
            "1. \n2.",
            "- \n-",
        ];
        for n in nasty {
            all_parse(n);
            // Every streaming prefix too.
            for (k, _) in n.char_indices() {
                all_parse(&n[..k]);
            }
        }
    }
}
