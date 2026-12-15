//! Assistant Markdown → blocks the UI can draw: prose (Slint's StyledText
//! takes a CommonMark subset) and code (monospace, selectable).

#[derive(Debug, PartialEq)]
pub enum Block {
    Prose(String),
    Code { lang: String, text: String },
}

/// Escape `<` outside code spans: StyledText reads it as inline HTML.
fn escape_html(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut in_code = false;
    for c in line.chars() {
        match c {
            '`' => {
                in_code = !in_code;
                out.push(c);
            }
            '<' if !in_code => out.push_str("&lt;"),
            '>' if !in_code => out.push_str("&gt;"),
            _ => out.push(c),
        }
    }
    out
}

/// Turn constructs StyledText doesn't draw into ones it does.
fn prose_line(line: &str) -> String {
    let t = line.trim_start();
    let hashes = t.chars().take_while(|&c| c == '#').count();
    if (1..=6).contains(&hashes) && t[hashes..].starts_with(' ') {
        return format!("**{}**", escape_html(t[hashes..].trim()));
    }
    if let Some(q) = t.strip_prefix("> ").or_else(|| (t == ">").then_some("")) {
        return format!("*{}*", escape_html(q)).replace("**", "");
    }
    if t.len() >= 3 && (t.chars().all(|c| c == '-') || t.chars().all(|c| c == '*') || t.chars().all(|c| c == '_')) {
        return String::new();
    }
    escape_html(line)
}

pub fn blocks(md: &str) -> Vec<Block> {
    let mut out = vec![];
    let mut prose: Vec<String> = vec![];
    let mut table: Vec<&str> = vec![];
    let mut code: Option<(String, Vec<&str>, String)> = None; // lang, lines, fence
    let flush_prose = |prose: &mut Vec<String>, out: &mut Vec<Block>| {
        let s = prose.join("\n");
        if !s.trim().is_empty() {
            out.push(Block::Prose(s.trim_matches('\n').to_string()));
        }
        prose.clear();
    };
    let flush_table = |table: &mut Vec<&str>, out: &mut Vec<Block>| {
        if !table.is_empty() {
            out.push(Block::Code { lang: "table".into(), text: table.join("\n") });
            table.clear();
        }
    };
    for line in md.lines() {
        let t = line.trim_start();
        if let Some((lang, lines, fence)) = &mut code {
            if t.starts_with(fence.as_str()) && t.trim_start_matches(fence.chars().next().unwrap_or('`')).trim().is_empty() {
                out.push(Block::Code { lang: std::mem::take(lang), text: lines.join("\n") });
                code = None;
            } else {
                lines.push(line);
            }
            continue;
        }
        if t.starts_with("```") || t.starts_with("~~~") {
            flush_prose(&mut prose, &mut out);
            flush_table(&mut table, &mut out);
            let ch = t.chars().next().unwrap_or('`');
            let n = t.chars().take_while(|&c| c == ch).count();
            code = Some((t[n..].trim().to_string(), vec![], ch.to_string().repeat(n)));
            continue;
        }
        if t.starts_with('|') {
            flush_prose(&mut prose, &mut out);
            table.push(line);
            continue;
        }
        flush_table(&mut table, &mut out);
        // Paragraphs become their own blocks: the UI spaces blocks apart.
        if t.is_empty() {
            flush_prose(&mut prose, &mut out);
            continue;
        }
        prose.push(prose_line(line));
    }
    // A message still streaming may end inside a fence.
    if let Some((lang, lines, _)) = code {
        flush_prose(&mut prose, &mut out);
        out.push(Block::Code { lang, text: lines.join("\n") });
    }
    flush_table(&mut table, &mut out);
    flush_prose(&mut prose, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn splits_code_and_prose() {
        let b = blocks("# Title\nSome `Vec<u8>` and a<b\n\n```rust\nfn main() {}\n```\nafter\n| a | b |\n|---|---|");
        assert_eq!(b[0], Block::Prose("**Title**\nSome `Vec<u8>` and a&lt;b".into()));
        assert_eq!(b[1], Block::Code { lang: "rust".into(), text: "fn main() {}".into() });
        assert_eq!(b[2], Block::Prose("after".into()));
        assert!(matches!(&b[3], Block::Code { lang, .. } if lang == "table"));
        assert_eq!(blocks("```\nopen").len(), 1);
    }
}
