//! Code → markdown for Slint's `StyledText::from_markdown` that draws the code
//! verbatim with syntax colours. The element's `default-font-family` makes it
//! monospace.
//!
//! How it stays verbatim: every ASCII punctuation character is backslash-escaped
//! (so nothing turns into markdown), indentation and runs of spaces become
//! U+00A0 (markdown would collapse or strip them), and an empty line holds one
//! U+00A0 (a blank line would just end the paragraph). StyledText starts a new
//! line at every line break, so lines need no hard-break markers. Colours are
//! `<font color="#rrggbb">…</font>` spans, opened and closed on each line.
//!
//! The lexer is a small hand-written one per language family: comments,
//! strings, numbers, keywords, types (capitalised names), calls, attributes.
//! It is linear in the input; past 60 KB or 1500 lines the code is only escaped.

const MAX_BYTES: usize = 60 * 1024;
const MAX_LINES: usize = 1500;
const NBSP: char = '\u{a0}';

#[derive(Clone, Copy, PartialEq, Debug)]
enum K {
    Kw,
    Str,
    Num,
    Com,
    Ty,
    Func,
    Attr,
    Add,
    Del,
    Hunk,
}

fn color(k: K) -> &'static str {
    match k {
        K::Kw | K::Hunk => "#c4a7ff",
        K::Str | K::Add => "#9fdcb4",
        K::Num => "#f2c58f",
        K::Com => "#6f7186",
        K::Ty => "#8fc9f2",
        K::Func => "#e6dcff",
        K::Attr => "#f0a6c1",
        K::Del => "#e7a5a5",
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Fam {
    Rust,
    C,
    Go,
    Js,
    Py,
    Sh,
    Java,
    Html,
    Css,
    Sql,
    Conf,
    Diff,
    Md,
    Generic,
    /// Text, logs, output: no colours.
    Plain,
}

fn family(lang: &str) -> Fam {
    match lang.trim().to_ascii_lowercase().as_str() {
        "rust" | "rs" => Fam::Rust,
        "c" | "h" | "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hxx" | "objc" | "objective-c" | "glsl" | "hlsl" | "cuda" | "zig" => Fam::C,
        "go" | "golang" => Fam::Go,
        "js" | "javascript" | "jsx" | "mjs" | "cjs" | "ts" | "typescript" | "tsx" | "json" | "jsonc" | "json5" => Fam::Js,
        "py" | "python" | "python3" | "pyi" | "py3" => Fam::Py,
        "sh" | "bash" | "zsh" | "shell" | "console" | "shellsession" | "fish" | "ksh" | "powershell" | "ps1" | "pwsh" => Fam::Sh,
        "java" | "kotlin" | "kt" | "kts" | "swift" | "cs" | "csharp" | "c#" | "scala" | "dart" | "groovy" => Fam::Java,
        "html" | "htm" | "xhtml" | "xml" | "svg" | "vue" | "svelte" | "plist" | "xaml" => Fam::Html,
        "css" | "scss" | "sass" | "less" => Fam::Css,
        "sql" | "mysql" | "postgres" | "postgresql" | "psql" | "sqlite" | "plsql" => Fam::Sql,
        "yaml" | "yml" | "toml" | "ini" | "cfg" | "conf" | "properties" | "env" | "dotenv" | "editorconfig" => Fam::Conf,
        "diff" | "patch" | "udiff" => Fam::Diff,
        "md" | "markdown" | "mdx" => Fam::Md,
        "text" | "txt" | "plain" | "plaintext" | "output" | "log" | "logs" | "table" => Fam::Plain,
        _ => Fam::Generic,
    }
}

const RUST: &[&str] = &[
    "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern", "false", "fn", "for", "if", "impl", "in",
    "let", "loop", "match", "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "type",
    "unsafe", "use", "where", "while", "yield",
];
const C: &[&str] = &[
    "auto", "bool", "break", "case", "catch", "char", "class", "const", "constexpr", "continue", "default", "delete", "do", "double", "else",
    "enum", "explicit", "extern", "false", "float", "for", "friend", "goto", "if", "inline", "int", "long", "namespace", "new", "noexcept",
    "nullptr", "operator", "override", "private", "protected", "public", "register", "return", "short", "signed", "sizeof", "static",
    "struct", "switch", "template", "this", "throw", "true", "try", "typedef", "typename", "union", "unsigned", "using", "virtual", "void",
    "volatile", "while", "NULL", "fn", "pub", "var", "defer", "comptime",
];
const GO: &[&str] = &[
    "break", "case", "chan", "const", "continue", "default", "defer", "else", "fallthrough", "false", "for", "func", "go", "goto", "if",
    "import", "interface", "iota", "map", "nil", "package", "range", "return", "select", "struct", "switch", "true", "type", "var",
];
const JS: &[&str] = &[
    "abstract", "as", "async", "await", "break", "case", "catch", "class", "const", "continue", "debugger", "declare", "default", "delete",
    "do", "else", "enum", "export", "extends", "false", "finally", "for", "from", "function", "get", "if", "implements", "import", "in",
    "instanceof", "interface", "keyof", "let", "new", "null", "of", "private", "protected", "public", "readonly", "return", "satisfies",
    "set", "static", "super", "switch", "this", "throw", "true", "try", "type", "typeof", "undefined", "var", "void", "while", "with", "yield",
];
const PY: &[&str] = &[
    "False", "None", "True", "and", "as", "assert", "async", "await", "break", "case", "class", "continue", "def", "del", "elif", "else",
    "except", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "match", "nonlocal", "not", "or", "pass", "raise",
    "return", "self", "try", "while", "with", "yield",
];
const SH: &[&str] = &[
    "alias", "case", "do", "done", "elif", "else", "esac", "exit", "export", "fi", "for", "function", "if", "in", "local", "readonly",
    "return", "select", "set", "shift", "source", "then", "time", "unset", "until", "while",
];
const JAVA: &[&str] = &[
    "abstract", "as", "async", "await", "boolean", "break", "byte", "case", "catch", "char", "class", "const", "continue", "data", "default",
    "do", "double", "else", "enum", "extends", "extension", "false", "final", "finally", "float", "for", "fun", "func", "guard", "if",
    "implements", "import", "in", "init", "instanceof", "int", "interface", "internal", "is", "let", "long", "namespace", "new", "nil",
    "null", "object", "open", "override", "package", "private", "protected", "protocol", "public", "readonly", "return", "sealed", "self",
    "short", "static", "string", "struct", "super", "switch", "synchronized", "this", "throw", "throws", "true", "try", "using", "val",
    "var", "void", "volatile", "when", "where", "while",
];
const SQL: &[&str] = &[
    "add", "all", "alter", "and", "as", "asc", "begin", "between", "by", "case", "check", "column", "commit", "constraint", "create",
    "cross", "default", "delete", "desc", "distinct", "drop", "else", "end", "exists", "false", "foreign", "from", "full", "group",
    "having", "if", "in", "index", "inner", "insert", "into", "is", "join", "key", "left", "like", "limit", "not", "null", "offset", "on",
    "or", "order", "outer", "primary", "references", "returning", "right", "rollback", "select", "set", "table", "then", "true", "union",
    "unique", "update", "values", "view", "when", "where", "with",
];
const CONF: &[&str] = &["true", "false", "null", "yes", "no", "on", "off", "True", "False", "None"];
const CSS: &[&str] = &["important", "inherit", "initial", "unset", "none", "auto"];

/// What a line left open for the next one.
#[derive(Clone, Debug)]
enum Open {
    /// A block comment, until this.
    Com(&'static str),
    /// A string, until this; `esc` when backslashes escape.
    Str { end: String, esc: bool },
    /// Inside an HTML tag.
    Tag,
}

struct Lexer {
    fam: Fam,
    kws: &'static [&'static str],
    nocase: bool,
    open: Option<Open>,
    /// CSS: inside braces.
    depth: usize,
}

type Spans = Vec<(K, usize, usize)>;

/// NBSP (C2 A0) at `i`: whitespace here, though its bytes are non-ASCII.
fn nbsp_at(b: &[u8], i: usize) -> bool {
    b[i] == 0xc2 && b.get(i + 1) == Some(&0xa0)
}

/// Names: ASCII letters, `_`, and any non-ASCII character but NBSP.
fn ident_start(b: &[u8], i: usize) -> bool {
    (b[i].is_ascii_alphabetic() || b[i] == b'_' || b[i] >= 0x80) && !nbsp_at(b, i)
}

fn ident_cont(b: &[u8], i: usize) -> bool {
    (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] >= 0x80) && !nbsp_at(b, i)
}

/// No name character right before `i` (a number or a string prefix can start here).
fn sep_before(b: &[u8], i: usize) -> bool {
    if i == 0 || (b[i - 1] == 0xa0 && i >= 2 && b[i - 2] == 0xc2) {
        return true;
    }
    let p = b[i - 1];
    !(p.is_ascii_alphanumeric() || p == b'_' || p >= 0x80)
}

/// Whitespace before `i`, or the line start: where a shell `#` starts a comment.
fn word_start(b: &[u8], i: usize) -> bool {
    i == 0 || matches!(b[i - 1], b' ' | b'\t' | 0xa0 | b';' | b'(' | b'{')
}

/// The last non-space byte before `i`, if any.
fn prev_sig(b: &[u8], i: usize) -> Option<u8> {
    b[..i].iter().rev().copied().find(|&x| x != b' ' && x != 0xa0 && x != 0xc2)
}

/// Length of the UTF-8 character starting with byte `x`.
fn char_len(x: u8) -> usize {
    match x {
        0..0x80 => 1,
        0xc0..0xe0 => 2,
        0xe0..0xf0 => 3,
        _ => 4,
    }
}

/// End of a string that starts at `i` with delimiter `end`, on this line.
fn string_end(b: &[u8], mut i: usize, end: &[u8], esc: bool) -> Option<usize> {
    while i < b.len() {
        if esc && b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i..].starts_with(end) {
            return Some(i + end.len());
        }
        i += 1;
    }
    None
}

impl Lexer {
    fn new(fam: Fam) -> Self {
        let kws = match fam {
            Fam::Rust => RUST,
            Fam::C => C,
            Fam::Go => GO,
            Fam::Js => JS,
            Fam::Py => PY,
            Fam::Sh => SH,
            Fam::Java => JAVA,
            Fam::Sql => SQL,
            Fam::Conf => CONF,
            Fam::Css => CSS,
            _ => &[],
        };
        Lexer { fam, kws, nocase: fam == Fam::Sql, open: None, depth: 0 }
    }

    fn is_kw(&self, w: &str) -> bool {
        if self.nocase { self.kws.iter().any(|k| k.eq_ignore_ascii_case(w)) } else { self.kws.contains(&w) }
    }

    fn line(&mut self, line: &str, out: &mut Spans) {
        match self.fam {
            Fam::Diff => diff_line(line, out),
            Fam::Md => md_line(line, out),
            Fam::Html => self.html_line(line, out),
            Fam::Plain => {}
            _ => self.code_line(line, out),
        }
    }

    /// Carries on a comment or string left open by the line before; returns where code resumes.
    fn resume(&mut self, b: &[u8], out: &mut Spans) -> usize {
        match self.open.take() {
            Some(Open::Com(end)) => match b.windows(end.len()).position(|w| w == end.as_bytes()) {
                Some(p) => {
                    out.push((K::Com, 0, p + end.len()));
                    p + end.len()
                }
                None => {
                    out.push((K::Com, 0, b.len()));
                    self.open = Some(Open::Com(end));
                    b.len()
                }
            },
            Some(Open::Str { end, esc }) => match string_end(b, 0, end.as_bytes(), esc) {
                Some(e) => {
                    out.push((K::Str, 0, e));
                    e
                }
                None => {
                    out.push((K::Str, 0, b.len()));
                    self.open = Some(Open::Str { end, esc });
                    b.len()
                }
            },
            Some(Open::Tag) => {
                self.open = Some(Open::Tag);
                0
            }
            None => 0,
        }
    }

    fn code_line(&mut self, line: &str, out: &mut Spans) {
        let b = line.as_bytes();
        let n = b.len();
        let fam = self.fam;
        let mut i = self.resume(b, out);
        // Shell: the first word of a command is the command.
        let mut cmd = true;
        if fam == Fam::Sh && i == 0 {
            // `$ ls` in a console transcript: the prompt is not code.
            let t = line.trim_start_matches(NBSP);
            if t.starts_with("$ ") || t == "$" {
                let p = n - t.len();
                out.push((K::Com, p, p + 1));
                i = p + 1;
            }
        }
        if fam == Fam::Conf && i == 0 {
            i = conf_key(line, out);
            if i == n {
                return;
            }
        }
        if fam == Fam::C && i == 0 && line.trim_start_matches(NBSP).starts_with('#') {
            // Preprocessor: the directive is an attribute, `<header>` a string.
            let p = n - line.trim_start_matches(NBSP).len();
            let mut e = p + 1;
            while e < n && ident_cont(b, e) {
                e += 1;
            }
            out.push((K::Attr, p, e));
            i = e;
            let rest = &line[e..];
            if let (Some(s), Some(t)) = (rest.find('<'), rest.find('>'))
                && s < t && rest[..s].trim_matches([' ', NBSP]).is_empty() {
                    out.push((K::Str, e + s, e + t + 1));
                    i = e + t + 1;
                }
        }
        while i < n {
            let c = b[i];
            let rest = &b[i..];
            // Comments.
            let line_com: &[&[u8]] = match fam {
                Fam::Rust | Fam::C | Fam::Go | Fam::Js | Fam::Java => &[b"//"],
                Fam::Css => &[b"//"],
                Fam::Py | Fam::Conf => &[b"#"],
                Fam::Sh => &[b"#"],
                Fam::Sql => &[b"--"],
                _ => &[b"//", b"#"],
            };
            let url = c == b'/' && i > 0 && b[i - 1] == b':';
            if !url && line_com.iter().any(|p| rest.starts_with(p)) && (c != b'#' || matches!(fam, Fam::Py) || word_start(b, i)) {
                out.push((K::Com, i, n));
                return;
            }
            let block = match fam {
                Fam::Py | Fam::Sh | Fam::Conf => None,
                _ => Some(("/*", "*/")),
            };
            if let Some((s, e)) = block
                && rest.starts_with(s.as_bytes()) {
                    match line[i + 2..].find(e) {
                        Some(p) => {
                            let end = i + 2 + p + e.len();
                            out.push((K::Com, i, end));
                            i = end;
                        }
                        None => {
                            out.push((K::Com, i, n));
                            self.open = Some(Open::Com(e));
                            return;
                        }
                    }
                    continue;
                }
            // Strings.
            if let Some(end) = self.string_at(b, i, out) {
                i = end;
                cmd = false;
                continue;
            }
            // Numbers.
            if c.is_ascii_digit() && sep_before(b, i) {
                let mut e = i + 1;
                while e < n && (ident_cont(b, e) || (b[e] == b'.' && e + 1 < n && b[e + 1].is_ascii_digit()) || (fam == Fam::Css && b[e] == b'%')) {
                    e += 1;
                }
                out.push((K::Num, i, e));
                i = e;
                cmd = false;
                continue;
            }
            // Attributes, decorators, variables.
            match (fam, c) {
                (Fam::Rust, b'#') if matches!(b.get(i + 1), Some(b'[' | b'!')) => {
                    let e = line[i..].find(']').map_or(n, |p| i + p + 1);
                    out.push((K::Attr, i, e));
                    i = e;
                    continue;
                }
                (Fam::Py | Fam::Java | Fam::Js, b'@') if i + 1 < n && ident_start(b, i + 1) => {
                    let mut e = i + 1;
                    while e < n && (ident_cont(b, e) || b[e] == b'.') {
                        e += 1;
                    }
                    out.push((K::Attr, i, e));
                    i = e;
                    continue;
                }
                (Fam::Sh, b'$') => {
                    let e = match b.get(i + 1) {
                        Some(b'{') => line[i..].find('}').map_or(n, |p| i + p + 1),
                        Some(_) if ident_start(b, i + 1) => {
                            let mut e = i + 1;
                            while e < n && ident_cont(b, e) {
                                e += 1;
                            }
                            e
                        }
                        Some(x) if x.is_ascii_digit() || b"@*#?$!-".contains(x) => i + 2,
                        _ => i + 1,
                    };
                    if e > i + 1 {
                        out.push((K::Attr, i, e));
                    }
                    i = e;
                    cmd = false;
                    continue;
                }
                (Fam::Css, b'@') => {
                    let mut e = i + 1;
                    while e < n && (ident_cont(b, e) || b[e] == b'-') {
                        e += 1;
                    }
                    out.push((K::Kw, i, e));
                    i = e;
                    continue;
                }
                (Fam::Css, b'#' | b'.') if b.get(i + 1).is_some_and(|&x| x.is_ascii_alphanumeric() || x == b'-' || x == b'_') => {
                    let mut e = i + 1;
                    while e < n && (ident_cont(b, e) || b[e] == b'-') {
                        e += 1;
                    }
                    // `#fff` inside a rule is a colour; outside, `#id` / `.class` select.
                    out.push((if self.depth > 0 && c == b'#' { K::Num } else { K::Func }, i, e));
                    i = e;
                    continue;
                }
                (Fam::Css, b'{') => self.depth += 1,
                (Fam::Css, b'}') => self.depth = self.depth.saturating_sub(1),
                (Fam::Rust, b'\'') => {
                    // Not a char literal (string_at took those): a lifetime.
                    let mut e = i + 1;
                    while e < n && ident_cont(b, e) {
                        e += 1;
                    }
                    if e > i + 1 {
                        out.push((K::Attr, i, e));
                    }
                    i = e.max(i + 1);
                    continue;
                }
                _ => {}
            }
            // Names.
            if ident_start(b, i) || (fam == Fam::Js && c == b'$') {
                let mut e = i + 1;
                while e < n && (ident_cont(b, e) || (fam == Fam::Js && b[e] == b'$') || (matches!(fam, Fam::Sh | Fam::Css) && b[e] == b'-')) {
                    e += 1;
                }
                let w = &line[i..e];
                let next = b.get(e).copied();
                let k = if self.is_kw(w) {
                    Some(K::Kw)
                } else if fam == Fam::Sh && cmd {
                    Some(K::Func)
                } else if fam == Fam::Css {
                    if self.depth > 0 && next == Some(b':') {
                        Some(K::Ty)
                    } else if self.depth == 0 {
                        Some(K::Attr)
                    } else {
                        None
                    }
                } else if next == Some(b'(') || (fam == Fam::Rust && next == Some(b'!') && b.get(e + 1) != Some(&b'=')) {
                    // Calls; Rust macros keep their `!`.
                    if fam == Fam::Rust && next == Some(b'!') {
                        e += 1;
                    }
                    Some(K::Func)
                } else if w.as_bytes()[0].is_ascii_uppercase() && !matches!(fam, Fam::Sql | Fam::Conf | Fam::Sh) {
                    Some(K::Ty)
                } else if fam == Fam::Js && next == Some(b':') && prev_sig(b, i).is_none_or(|p| p == b'{' || p == b',') {
                    // Object keys.
                    Some(K::Ty)
                } else {
                    None
                };
                if let Some(k) = k {
                    out.push((k, i, e));
                }
                i = e;
                // In a shell, a command follows `then`, `do`, `if`…
                cmd = fam == Fam::Sh && k == Some(K::Kw);
                continue;
            }
            if fam == Fam::Sh && c != b' ' && !nbsp_at(b, i) {
                cmd = matches!(c, b'|' | b';' | b'&' | b'(' | b'`');
            }
            i += char_len(c);
        }
    }

    /// A string starting at `i`: pushes it and returns its end.
    fn string_at(&mut self, b: &[u8], i: usize, out: &mut Spans) -> Option<usize> {
        let fam = self.fam;
        let n = b.len();
        // Prefixes: r"…", r#"…"#, b"…" (Rust), f"…", rb'…' (Python).
        let mut q = i;
        let mut raw_hashes = 0;
        if fam == Fam::Rust || fam == Fam::Py {
            let mut p = i;
            while p < n && p - i < 2 && matches!(b[p], b'r' | b'b' | b'f' | b'u' | b'R' | b'B' | b'F' | b'U') {
                p += 1;
            }
            if p > i && sep_before(b, i) {
                let mut h = p;
                while fam == Fam::Rust && h < n && b[h] == b'#' {
                    h += 1;
                }
                if h < n && (b[h] == b'"' || (fam == Fam::Py && b[h] == b'\'')) {
                    raw_hashes = h - p;
                    q = h;
                }
            }
        }
        let c = *b.get(q)?;
        let quotes: &[u8] = match fam {
            Fam::Rust => b"\"'",
            Fam::Go | Fam::Js | Fam::Sh | Fam::Sql => b"\"'`",
            // Unknown text: apostrophes are more often prose than strings.
            Fam::Generic => b"\"`",
            Fam::Css | Fam::Conf | Fam::C | Fam::Py | Fam::Java => b"\"'",
            _ => b"\"",
        };
        if !quotes.contains(&c) {
            return None;
        }
        let prefix = &b[i..q];
        let raw = prefix.iter().any(|&x| x == b'r' || x == b'R') || (fam == Fam::Go && c == b'`') || (fam == Fam::Sh && c == b'\'');
        // Triple quotes (Python, Kotlin/Java/Swift text blocks, TOML).
        let triple = matches!(fam, Fam::Py | Fam::Java | Fam::Conf) && b[q..].starts_with(&[c, c, c]);
        if fam == Fam::Rust && c == b'\'' {
            // Char literal or lifetime.
            let e = if b.get(q + 1) == Some(&b'\\') {
                b[q + 2..].iter().take(10).position(|&x| x == b'\'').map(|p| q + 2 + p + 1)
            } else {
                let ch_len = b.get(q + 1).map_or(1, |&x| char_len(x));
                (b.get(q + 1 + ch_len) == Some(&b'\'')).then_some(q + 2 + ch_len)
            };
            let e = e?;
            out.push((K::Str, i, e));
            return Some(e);
        }
        let mut end = if triple { vec![c; 3] } else { vec![c] };
        end.extend(std::iter::repeat_n(b'#', raw_hashes));
        let start = q + end.len() - raw_hashes;
        match string_end(b, start, &end, !raw) {
            Some(e) => {
                // JSON keys: a string before a colon.
                let key = b[e..].iter().find(|&&x| x != b' ').is_some_and(|&x| x == b':');
                let k = if fam == Fam::Js && key && prev_sig(b, i).is_none_or(|p| p == b'{' || p == b',') {
                    K::Ty
                } else {
                    K::Str
                };
                out.push((k, i, e));
                Some(e)
            }
            None => {
                out.push((K::Str, i, n));
                // Strings that may span lines carry on; others end with the line.
                let multi = triple
                    || raw_hashes > 0
                    || match fam {
                        Fam::Rust | Fam::Sh => c == b'"' || (fam == Fam::Sh && c == b'\''),
                        Fam::Go | Fam::Js => c == b'`',
                        _ => false,
                    };
                if multi {
                    self.open = Some(Open::Str { end: String::from_utf8_lossy(&end).into_owned(), esc: !raw });
                }
                Some(n)
            }
        }
    }

    fn html_line(&mut self, line: &str, out: &mut Spans) {
        let b = line.as_bytes();
        let n = b.len();
        let was_tag = matches!(self.open, Some(Open::Tag));
        if was_tag {
            self.open = None;
        }
        let mut i = self.resume(b, out);
        if self.open.is_some() {
            // Still inside a comment.
            return;
        }
        let mut in_tag = was_tag;
        while i < n {
            if !in_tag {
                if b[i..].starts_with(b"<!--") {
                    match line[i + 4..].find("-->") {
                        Some(p) => {
                            out.push((K::Com, i, i + 4 + p + 3));
                            i += 4 + p + 3;
                        }
                        None => {
                            out.push((K::Com, i, n));
                            self.open = Some(Open::Com("-->"));
                            return;
                        }
                    }
                    continue;
                }
                if b[i] == b'<' && b.get(i + 1).is_some_and(|&x| x.is_ascii_alphabetic() || x == b'/' || x == b'!' || x == b'?') {
                    let mut e = i + 1;
                    while e < n && (ident_cont(b, e) || matches!(b[e], b'/' | b'!' | b'?' | b'-' | b':' | b'.')) {
                        e += 1;
                    }
                    out.push((K::Attr, i, e));
                    i = e;
                    in_tag = true;
                    continue;
                }
                if b[i] == b'&'
                    && let Some(p) = line[i..].find(';').filter(|&p| p <= 10 && line[i + 1..i + p].bytes().all(|x| x.is_ascii_alphanumeric() || x == b'#')) {
                        out.push((K::Num, i, i + p + 1));
                        i += p + 1;
                        continue;
                    }
                i += char_len(b[i]);
                continue;
            }
            match b[i] {
                b'>' => {
                    out.push((K::Attr, i, i + 1));
                    in_tag = false;
                    i += 1;
                }
                b'/' if b.get(i + 1) == Some(&b'>') => {
                    out.push((K::Attr, i, i + 2));
                    in_tag = false;
                    i += 2;
                }
                b'"' | b'\'' => {
                    let e = string_end(b, i + 1, &[b[i]], false).unwrap_or(n);
                    out.push((K::Str, i, e));
                    i = e;
                }
                x if ident_start(b, i) || x == b':' || x == b'@' => {
                    let mut e = i + 1;
                    while e < n && (ident_cont(b, e) || matches!(b[e], b'-' | b':' | b'.' | b'@')) {
                        e += 1;
                    }
                    out.push((K::Ty, i, e));
                    i = e;
                }
                _ => i += char_len(b[i]),
            }
        }
        if in_tag {
            self.open = Some(Open::Tag);
        }
    }
}

/// YAML/TOML/INI: a section header or a key at the line start. Returns where the value starts.
fn conf_key(line: &str, out: &mut Spans) -> usize {
    let b = line.as_bytes();
    let p = line.len() - line.trim_start_matches(NBSP).len();
    let t = &line[p..];
    if t.starts_with('#') || t.starts_with(';') {
        out.push((K::Com, p, line.len()));
        return line.len();
    }
    if t.starts_with('[') {
        let e = t.rfind(']').map_or(line.len(), |q| p + q + 1);
        out.push((K::Kw, p, e));
        return e;
    }
    let mut s = p;
    // A YAML list item: `- key: value`.
    if t.starts_with("- ") || t == "-" {
        out.push((K::Attr, p, p + 1));
        s = p + 1;
        while s < b.len() && b[s] == b' ' {
            s += 1;
        }
    }
    let mut e = s;
    while e < b.len() && (ident_cont(b, e) || matches!(b[e], b'-' | b'.' | b'"' | b'\'' | b'/')) {
        e += 1;
    }
    let mut sep = e;
    while sep < b.len() && b[sep] == b' ' {
        sep += 1;
    }
    let is_key = e > s
        && match b.get(sep) {
            Some(b':') => matches!(b.get(sep + 1), None | Some(b' ')) || line[sep + 1..].starts_with(NBSP),
            Some(b'=') => true,
            _ => false,
        };
    if is_key {
        out.push((K::Ty, s, e));
        return sep + 1;
    }
    s
}

fn diff_line(line: &str, out: &mut Spans) {
    let k = if line.starts_with("+++") || line.starts_with("---") {
        Some(K::Ty)
    } else if line.starts_with("@@") {
        Some(K::Hunk)
    } else if line.starts_with('+') {
        Some(K::Add)
    } else if line.starts_with('-') {
        Some(K::Del)
    } else if line.starts_with("diff ") || line.starts_with("index ") || line.starts_with('\\') {
        Some(K::Com)
    } else {
        None
    };
    if let Some(k) = k {
        out.push((k, 0, line.len()));
    }
}

fn md_line(line: &str, out: &mut Spans) {
    let p = line.len() - line.trim_start_matches(NBSP).len();
    let t = &line[p..];
    if t.starts_with('#') || t.starts_with("```") || t.starts_with("~~~") {
        out.push((if t.starts_with('#') { K::Kw } else { K::Com }, p, line.len()));
        return;
    }
    if t.starts_with('>') {
        out.push((K::Com, p, line.len()));
        return;
    }
    let marker = if t.starts_with("- ") || t.starts_with("* ") || t.starts_with("+ ") {
        1
    } else {
        let d = t.bytes().take_while(u8::is_ascii_digit).count();
        if d > 0 && t[d..].starts_with(". ") { d + 1 } else { 0 }
    };
    if marker > 0 {
        out.push((K::Attr, p, p + marker));
    }
    // Inline code.
    let b = line.as_bytes();
    let mut i = p + marker;
    while let Some(s) = line[i..].find('`') {
        let s = i + s;
        match line[s + 1..].find('`') {
            Some(e) => {
                out.push((K::Str, s, s + 1 + e + 1));
                i = s + e + 2;
            }
            None => break,
        }
        if i >= b.len() {
            break;
        }
    }
}

/// Tabs to spaces (4 columns); leading, trailing and repeated spaces to NBSP.
fn prepare(raw: &str) -> String {
    let raw = raw.strip_suffix('\r').unwrap_or(raw);
    let mut chars: Vec<char> = Vec::with_capacity(raw.len());
    for c in raw.chars() {
        if c == '\t' {
            let n = 4 - chars.len() % 4;
            chars.extend(std::iter::repeat_n(' ', n));
        } else if c != '\r' {
            chars.push(c);
        }
    }
    let len = chars.len();
    let mut i = 0;
    while i < len {
        if chars[i] != ' ' {
            i += 1;
            continue;
        }
        let s = i;
        while i < len && chars[i] == ' ' {
            i += 1;
        }
        if s == 0 || i == len || i - s >= 2 {
            chars[s..i].fill(NBSP);
        }
    }
    chars.into_iter().collect()
}

fn escape_into(out: &mut String, s: &str) {
    for c in s.chars() {
        if c.is_ascii_punctuation() {
            out.push('\\');
        }
        out.push(c);
    }
}

fn emit(line: &str, spans: &Spans, out: &mut String) {
    let mut at = 0;
    let mut k = 0;
    while k < spans.len() {
        let (kind, s, mut e) = spans[k];
        k += 1;
        // Spans may overlap when a construct was re-scanned; keep order and skip the overlap.
        let s = s.max(at);
        if s >= e.min(line.len()) {
            continue;
        }
        // Merge neighbours of the same colour into one tag.
        while k < spans.len() && spans[k].0 == kind && spans[k].1 <= e {
            e = e.max(spans[k].2);
            k += 1;
        }
        let e = e.min(line.len());
        escape_into(out, &line[at..s]);
        out.push_str("<font color=\"");
        out.push_str(color(kind));
        out.push_str("\">");
        escape_into(out, &line[s..e]);
        out.push_str("</font>");
        at = e;
    }
    escape_into(out, &line[at..]);
}

/// Code → markdown for `StyledText::from_markdown`: verbatim, coloured by `lang`
/// (a fence info word: "rust", "py", "sh", …; unknown ones still get strings,
/// numbers and comments).
pub fn code_markup(lang: &str, code: &str) -> String {
    let colour = code.len() <= MAX_BYTES && code.bytes().filter(|&b| b == b'\n').count() < MAX_LINES;
    let mut lx = Lexer::new(family(lang));
    let mut out = String::with_capacity(code.len() * 2 + 64);
    let mut spans = Spans::new();
    for (n, raw) in code.split('\n').enumerate() {
        if n > 0 {
            out.push('\n');
        }
        let line = prepare(raw);
        if line.is_empty() {
            out.push(NBSP);
            continue;
        }
        spans.clear();
        if colour {
            lx.line(&line, &mut spans);
        }
        emit(&line, &spans, &mut out);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text StyledText holds: its paragraphs, one per line (read from its Debug output,
    /// the only view of them the public API gives).
    fn raw_text(md: &str) -> String {
        let st = slint::StyledText::from_markdown(md).unwrap_or_else(|e| panic!("refused {md:?}: {e}"));
        let dbg = format!("{st:?}");
        let mut lines = vec![];
        let mut rest = dbg.as_str();
        while let Some(p) = rest.find("text: \"") {
            rest = &rest[p + 7..];
            let mut s = String::new();
            let mut it = rest.char_indices();
            while let Some((i, c)) = it.next() {
                match c {
                    '"' => {
                        rest = &rest[i + 1..];
                        break;
                    }
                    '\\' => match it.next().map(|x| x.1) {
                        Some('n') => s.push('\n'),
                        Some('t') => s.push('\t'),
                        Some('r') => s.push('\r'),
                        Some('0') => s.push('\0'),
                        Some('u') => {
                            let hex: String = it.by_ref().map(|x| x.1).skip(1).take_while(|&c| c != '}').collect();
                            s.push(char::from_u32(u32::from_str_radix(&hex, 16).unwrap()).unwrap());
                        }
                        Some(o) => s.push(o),
                        None => {}
                    },
                    _ => s.push(c),
                }
            }
            lines.push(s);
        }
        lines.join("\n")
    }

    fn expected(code: &str) -> String {
        code.split('\n').map(|l| prepare(l).replace(NBSP, " ").trim_end().to_string()).collect::<Vec<_>>().join("\n")
    }

    fn check(lang: &str, code: &str) -> String {
        let m = code_markup(lang, code);
        let got: Vec<String> = raw_text(&m).split('\n').map(|l| l.replace(NBSP, " ").trim_end().to_string()).collect();
        assert_eq!(got.join("\n"), expected(code), "lang {lang}, markup {m:?}");
        m
    }

    const SAMPLES: &[(&str, &str)] = &[
        ("rust", "#[derive(Debug)]\npub fn main<'a>(x: &'a str) -> Vec<u8> {\n    let s = r#\"raw \"str\"\"#;\n    println!(\"{} {}\", 'c', '\\n');\n    /* block\n       comment */ let n = 0x1f_u8 + 1.5e3;\n\t// tab\n}"),
        ("py", "@decorator\ndef f(a, b=None):\n    \"\"\"Doc\n    string\"\"\"\n    return f\"{a}\" + rb'x' # comment\n\n\nclass A(B): pass"),
        ("sh", "$ ls -la | grep foo # list\nexport PATH=\"$HOME/bin:${PATH}\"\nif [ -f x ]; then echo 'a  b'; fi\napt-get install -y \\\n  curl"),
        ("js", "const x = { key: 1, \"q\": `tpl ${a}\nline2` };\nfunction f($a) { return $a?.b ?? null; } // c\n/* multi\n * line */"),
        ("json", "{\n  \"name\": \"atom\",\n  \"n\": [1, 2.5, -3],\n  \"ok\": true\n}"),
        ("c", "#include <stdio.h>\n#define X 1\nint main(void) { printf(\"%d\\n\", X); return 0; }"),
        ("go", "package main\nimport \"fmt\"\nfunc main() { s := `raw\nstring`; fmt.Println(s) }"),
        ("java", "@Override\npublic String toString() { return \"\"\"\n  text\n  \"\"\"; }"),
        ("html", "<!DOCTYPE html>\n<div class=\"a\" data-x='1'>Hi &amp; <b>bye</b><!-- c\nomment --></div>\n<img\n  src=\"x.png\"/>"),
        ("css", "@media (max-width: 600px) {\n  .card > #id { color: #fff; margin: 0 4px 10%; }\n}\n/* c */"),
        ("sql", "SELECT a, COUNT(*) FROM t -- c\nWHERE b = 'x''s' AND c IS NOT NULL;"),
        ("yaml", "# conf\nname: atom\nlist:\n  - key: \"v\"\n  - 3\nflag: true"),
        ("toml", "[package]\nname = \"atom\" # c\nversion = '0.3'\n[[bin]]"),
        ("diff", "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@ fn\n-old\n+new\n context\n\\ No newline"),
        ("md", "# Title\n- item `code`\n1. one\n> quote\n```\nfence"),
        ("", "plain <html> & *stars* _under_ [link](x) `tick` # not heading\n1. not a list\n---\n===\n    indented\n\n\n  two  spaces   inner"),
        ("weird", "\u{a0}nbsp\tand\ttabs\r\ncrlf\n\u{1F600} emoji \"str\" 'x' // c # d"),
    ];

    #[test]
    fn verbatim_and_parses() {
        for (lang, code) in SAMPLES {
            check(lang, code);
            // Every streaming prefix too.
            for (k, _) in code.char_indices() {
                check(lang, &code[..k]);
            }
        }
        check("rust", "");
        check("rust", "\n\n");
    }

    #[test]
    fn colours_tokens() {
        let m = code_markup("rust", "fn main() { let s = \"x\"; } // c");
        assert!(m.starts_with("<font color=\"#c4a7ff\">fn</font> <font color=\"#e6dcff\">main</font>"), "{m}");
        assert!(m.contains("<font color=\"#9fdcb4\">\\\"x\\\"</font>"), "{m}");
        assert!(m.ends_with("<font color=\"#6f7186\">\\/\\/ c</font>"), "{m}");
        let m = code_markup("py", "    x = 1");
        assert_eq!(m, "\u{a0}\u{a0}\u{a0}\u{a0}x \\= <font color=\"#f2c58f\">1</font>");
        // A string left open goes on to the next line.
        let m = code_markup("py", "\"\"\"a\nb\"\"\" c");
        assert!(m.contains("\n<font color=\"#9fdcb4\">b\\\"\\\"\\\"</font> c"), "{m}");
        let m = code_markup("diff", "+a\n-b\n@@ x @@");
        assert_eq!(m, "<font color=\"#9fdcb4\">\\+a</font>\n<font color=\"#e7a5a5\">\\-b</font>\n<font color=\"#c4a7ff\">\\@\\@ x \\@\\@</font>");
    }

    #[test]
    fn big_code_is_only_escaped_and_fast() {
        let code = "let x = \"a\"; // c\n".repeat(4000);
        let t = std::time::Instant::now();
        let m = code_markup("rust", &code);
        assert!(!m.contains("<font"));
        let small = "fn f() { let x = \"a\"; } // c\n".repeat(1400);
        let m2 = code_markup("rust", &small);
        assert!(m2.contains("<font"));
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "{:?}", t.elapsed());
        assert!(slint::StyledText::from_markdown(&m).is_ok() && slint::StyledText::from_markdown(&m2).is_ok());
    }
}
