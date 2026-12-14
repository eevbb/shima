//! Syntax highlighting for code blocks: a small lexer per language family
//! (keywords, strings, comments, numbers, types, calls), producing escaped
//! HTML with `hl-*` classes. Good enough to read code in a chat, and tiny.

use std::fmt::Write;

#[derive(Clone, Copy)]
#[allow(clippy::struct_excessive_bools)] // independent per-language switches
struct Lang {
    keywords: &'static [&'static str],
    /// Words that are always types (besides Capitalized ones, if `caps_are_types`).
    types: &'static [&'static str],
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    quotes: &'static str,
    /// Python-style `"""` strings.
    triple_quotes: bool,
    caps_are_types: bool,
    /// Shell variables (`$x`) and Rust/PHP-ish sigils highlighted as attributes.
    dollar_vars: bool,
    case_insensitive: bool,
    /// `key:` / `key =` at a line start is a key (data formats).
    colon_keys: bool,
}

const C_LIKE_TYPES: &[&str] = &[
    "int", "char", "bool", "float", "double", "void", "long", "short", "unsigned", "signed", "string",
    "byte", "u8", "u16", "u32", "u64", "u128", "usize", "i8", "i16", "i32", "i64", "i128", "isize", "f32",
    "f64", "str", "number", "boolean", "any", "unknown", "never", "object", "auto", "size_t",
];

const RUST: Lang = Lang {
    keywords: &[
        "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else", "enum", "extern",
        "false", "fn", "for", "if", "impl", "in", "let", "loop", "match", "mod", "move", "mut", "pub", "ref",
        "return", "self", "Self", "static", "struct", "super", "trait", "true", "type", "unsafe", "use",
        "where", "while", "yield",
    ],
    types: C_LIKE_TYPES,
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: "\"",
    triple_quotes: false,
    caps_are_types: true,
    dollar_vars: false,
    case_insensitive: false,
    colon_keys: false,
};

const C_FAMILY: Lang = Lang {
    keywords: &[
        "abstract",
        "async",
        "await",
        "break",
        "case",
        "catch",
        "class",
        "const",
        "continue",
        "default",
        "delete",
        "do",
        "else",
        "enum",
        "export",
        "extends",
        "false",
        "final",
        "finally",
        "for",
        "from",
        "func",
        "function",
        "go",
        "goto",
        "if",
        "implements",
        "import",
        "in",
        "instanceof",
        "interface",
        "let",
        "namespace",
        "new",
        "null",
        "nil",
        "of",
        "override",
        "package",
        "private",
        "protected",
        "public",
        "return",
        "static",
        "struct",
        "super",
        "switch",
        "this",
        "throw",
        "throws",
        "true",
        "try",
        "typeof",
        "using",
        "var",
        "virtual",
        "void",
        "while",
        "yield",
        "defer",
        "chan",
        "map",
        "range",
        "select",
        "fun",
        "val",
        "when",
        "is",
        "undefined",
        "type",
        "include",
        "define",
        "template",
        "typename",
        "operator",
        "sizeof",
        "echo",
        "readonly",
        "declare",
        "keyof",
    ],
    types: C_LIKE_TYPES,
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    quotes: "\"'`",
    triple_quotes: false,
    caps_are_types: true,
    dollar_vars: false,
    case_insensitive: false,
    colon_keys: false,
};

const PYTHON: Lang = Lang {
    keywords: &[
        "and", "as", "assert", "async", "await", "break", "class", "continue", "def", "del", "elif", "else",
        "except", "False", "finally", "for", "from", "global", "if", "import", "in", "is", "lambda", "None",
        "nonlocal", "not", "or", "pass", "raise", "return", "True", "try", "while", "with", "yield", "match",
        "case", "self",
    ],
    types: &["int", "str", "float", "bool", "list", "dict", "set", "tuple", "bytes", "object"],
    line_comments: &["#"],
    block_comment: None,
    quotes: "\"'",
    triple_quotes: true,
    caps_are_types: true,
    dollar_vars: false,
    case_insensitive: false,
    colon_keys: false,
};

const RUBY_LUA: Lang = Lang {
    keywords: &[
        "and", "begin", "break", "case", "class", "def", "do", "else", "elsif", "elseif", "end", "ensure",
        "false", "for", "function", "if", "in", "local", "module", "next", "nil", "not", "or", "repeat",
        "require", "rescue", "return", "self", "then", "true", "unless", "until", "when", "while", "yield",
    ],
    types: &[],
    line_comments: &["#", "--"],
    block_comment: None,
    quotes: "\"'",
    triple_quotes: false,
    caps_are_types: true,
    dollar_vars: false,
    case_insensitive: false,
    colon_keys: false,
};

const SHELL: Lang = Lang {
    keywords: &[
        "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until", "case", "esac",
        "function", "return", "export", "local", "readonly", "echo", "exit", "cd", "set", "unset", "source",
        "alias", "param", "foreach", "try", "catch", "throw",
    ],
    types: &[],
    line_comments: &["#"],
    block_comment: None,
    quotes: "\"'",
    triple_quotes: false,
    caps_are_types: false,
    dollar_vars: true,
    case_insensitive: false,
    colon_keys: false,
};

const SQL: Lang = Lang {
    keywords: &[
        "select",
        "from",
        "where",
        "and",
        "or",
        "not",
        "insert",
        "into",
        "values",
        "update",
        "set",
        "delete",
        "create",
        "table",
        "drop",
        "alter",
        "add",
        "join",
        "left",
        "right",
        "inner",
        "outer",
        "on",
        "group",
        "by",
        "order",
        "having",
        "limit",
        "offset",
        "as",
        "distinct",
        "null",
        "is",
        "in",
        "like",
        "primary",
        "key",
        "foreign",
        "references",
        "index",
        "view",
        "union",
        "all",
        "case",
        "when",
        "then",
        "else",
        "end",
        "default",
        "exists",
        "asc",
        "desc",
        "true",
        "false",
        "with",
        "returning",
    ],
    types: &[
        "int",
        "integer",
        "text",
        "varchar",
        "char",
        "boolean",
        "real",
        "blob",
        "date",
        "timestamp",
        "numeric",
    ],
    line_comments: &["--"],
    block_comment: Some(("/*", "*/")),
    quotes: "'\"",
    triple_quotes: false,
    caps_are_types: false,
    dollar_vars: false,
    case_insensitive: true,
    colon_keys: false,
};

const DATA: Lang = Lang {
    keywords: &["true", "false", "null", "yes", "no", "on", "off", "none"],
    types: &[],
    line_comments: &["#", "//"],
    block_comment: None,
    quotes: "\"'",
    triple_quotes: false,
    caps_are_types: false,
    dollar_vars: false,
    case_insensitive: false,
    colon_keys: true,
};

const CSS: Lang = Lang {
    keywords: &["important", "media", "import", "keyframes", "from", "to", "supports", "root"],
    types: &[],
    line_comments: &[],
    block_comment: Some(("/*", "*/")),
    quotes: "\"'",
    triple_quotes: false,
    caps_are_types: false,
    dollar_vars: true,
    case_insensitive: false,
    colon_keys: false,
};

enum Family {
    Code(Lang),
    Markup,
}

fn family(lang: &str) -> Option<Family> {
    let lang = lang.trim().to_ascii_lowercase();
    let first = lang.split([' ', ',', '{']).next().unwrap_or_default();
    Some(match first {
        "rust" | "rs" => Family::Code(RUST),
        "python" | "py" | "python3" => Family::Code(PYTHON),
        "js" | "javascript" | "jsx" | "ts" | "typescript" | "tsx" | "mjs" | "c" | "h" | "cpp" | "c++"
        | "cc" | "hpp" | "java" | "cs" | "csharp" | "c#" | "go" | "golang" | "kotlin" | "kt" | "swift"
        | "php" | "dart" | "scala" | "zig" | "glsl" | "hlsl" | "wgsl" | "groovy" | "gdscript" => {
            Family::Code(C_FAMILY)
        }
        "ruby" | "rb" | "lua" | "elixir" | "ex" => Family::Code(RUBY_LUA),
        "bash" | "sh" | "shell" | "zsh" | "fish" | "console" | "powershell" | "ps1" | "ps" | "pwsh"
        | "bat" | "cmd" => Family::Code(SHELL),
        "sql" | "sqlite" | "postgres" | "postgresql" | "mysql" => Family::Code(SQL),
        "json" | "jsonc" | "json5" | "yaml" | "yml" | "toml" | "ini" | "env" | "conf" => Family::Code(DATA),
        "css" | "scss" | "sass" | "less" => Family::Code(CSS),
        "html" | "xml" | "svg" | "xhtml" | "vue" | "svelte" => Family::Markup,
        _ => return None,
    })
}

fn escape_into(out: &mut String, s: &str) {
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            c => out.push(c),
        }
    }
}

pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    escape_into(&mut out, s);
    out
}

fn span(out: &mut String, class: &str, text: &str) {
    let _ = write!(out, "<span class=\"hl-{class}\">");
    escape_into(out, text);
    out.push_str("</span>");
}

/// The code as HTML, highlighted if the language is known.
pub fn highlight(code: &str, lang: &str) -> String {
    match family(lang) {
        Some(Family::Code(l)) => code_html(code, &l),
        Some(Family::Markup) => markup_html(code),
        None => escape(code),
    }
}

fn is_ident_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn code_html(code: &str, lang: &Lang) -> String {
    let mut out = String::with_capacity(code.len() * 2);
    let bytes = code.as_bytes();
    let mut i = 0;
    let rest = |i: usize| &code[i..];
    while i < code.len() {
        let tail = rest(i);
        let c = tail.chars().next().expect("not at the end");
        // Comments.
        if let Some(prefix) = lang.line_comments.iter().find(|p| tail.starts_with(**p)) {
            // `#` only starts a comment at a word boundary (not in `a#b` or `#{...}` in CSS).
            let boundary = i == 0 || !is_ident(code[..i].chars().next_back().unwrap_or(' '));
            if *prefix != "#" || boundary {
                let end = tail.find('\n').map_or(code.len(), |n| i + n);
                span(&mut out, "com", &code[i..end]);
                i = end;
                continue;
            }
        }
        if let Some((open, close)) = lang.block_comment
            && tail.starts_with(open)
        {
            let end = tail[open.len()..].find(close).map_or(code.len(), |n| i + open.len() + n + close.len());
            span(&mut out, "com", &code[i..end]);
            i = end;
            continue;
        }
        // Strings.
        if lang.quotes.contains(c) {
            let triple: String = std::iter::repeat_n(c, 3).collect();
            let end = if lang.triple_quotes && tail.starts_with(&triple) {
                tail[3..].find(&triple).map_or(code.len(), |n| i + 3 + n + 3)
            } else {
                let mut j = i + c.len_utf8();
                let mut escaped = false;
                loop {
                    let Some(d) = code[j..].chars().next() else { break code.len() };
                    j += d.len_utf8();
                    if escaped {
                        escaped = false;
                    } else if d == '\\' {
                        escaped = true;
                    } else if d == c || (d == '\n' && c != '`') {
                        break j;
                    }
                }
            };
            span(&mut out, "str", &code[i..end]);
            i = end;
            continue;
        }
        // Numbers.
        if c.is_ascii_digit() {
            let prev_ident = code[..i].chars().next_back().is_some_and(is_ident);
            if !prev_ident {
                let mut j = i;
                while j < code.len()
                    && (bytes[j].is_ascii_alphanumeric() || bytes[j] == b'.' || bytes[j] == b'_')
                {
                    // Stop before `..` (ranges).
                    if bytes[j] == b'.' && bytes.get(j + 1) == Some(&b'.') {
                        break;
                    }
                    j += 1;
                }
                span(&mut out, "num", &code[i..j]);
                i = j;
                continue;
            }
        }
        // Variables like $x and ${x} in shells, --custom in CSS.
        if lang.dollar_vars && c == '$' {
            let mut j = i + 1;
            while j < code.len()
                && (is_ident(code[j..].chars().next().unwrap_or(' ')) || bytes[j] == b'{' || bytes[j] == b'}')
            {
                j += code[j..].chars().next().map_or(1, char::len_utf8);
            }
            if j > i + 1 {
                span(&mut out, "attr", &code[i..j]);
                i = j;
                continue;
            }
        }
        // Words.
        if is_ident_start(c) {
            let len = tail.find(|ch: char| !is_ident(ch)).unwrap_or(tail.len());
            let word = &tail[..len];
            let after = tail[len..].trim_start_matches([' ', '\t']);
            let is_kw = if lang.case_insensitive {
                lang.keywords.iter().any(|k| k.eq_ignore_ascii_case(word))
            } else {
                lang.keywords.contains(&word)
            };
            let class = if is_kw {
                Some("kw")
            } else if lang.types.contains(&word)
                || (lang.caps_are_types && word.starts_with(char::is_uppercase) && word.len() > 1)
            {
                Some("ty")
            } else if after.starts_with('(') || after.starts_with('!') && lang.keywords.contains(&"fn") {
                Some("fn")
            } else if lang.colon_keys
                && (after.starts_with(':') || after.starts_with('='))
                && !after.starts_with("::")
            {
                Some("attr")
            } else {
                None
            };
            match class {
                Some(class) => span(&mut out, class, word),
                None => escape_into(&mut out, word),
            }
            i += len;
            continue;
        }
        let mut buf = [0u8; 4];
        escape_into(&mut out, c.encode_utf8(&mut buf));
        i += c.len_utf8();
    }
    out
}

/// HTML/XML: tags, attribute names, attribute values and comments.
fn markup_html(code: &str) -> String {
    let mut out = String::with_capacity(code.len() * 2);
    let mut i = 0;
    while i < code.len() {
        let r = &code[i..];
        if r.starts_with("<!--") {
            let end = r.find("-->").map_or(code.len(), |n| i + n + 3);
            span(&mut out, "com", &code[i..end]);
            i = end;
        } else if r.starts_with('<') {
            let end = r.find('>').map_or(code.len(), |n| i + n + 1);
            tag_html(&mut out, &code[i..end]);
            i = end;
        } else {
            let end = r.find('<').map_or(code.len(), |n| i + n);
            escape_into(&mut out, &code[i..end]);
            i = end;
        }
    }
    out
}

fn tag_html(out: &mut String, tag: &str) {
    let punct: usize =
        tag.chars().take_while(|c| matches!(c, '<' | '/' | '!' | '?')).map(char::len_utf8).sum();
    let name_len = tag[punct..]
        .find(|c: char| !(is_ident(c) || c == '-' || c == ':' || c == '.'))
        .unwrap_or(tag.len() - punct);
    escape_into(out, &tag[..punct]);
    if name_len > 0 {
        span(out, "kw", &tag[punct..punct + name_len]);
    }
    let rest = &tag[punct + name_len..];
    let mut i = 0;
    while i < rest.len() {
        let r = &rest[i..];
        let c = r.chars().next().expect("not at the end");
        if c == '"' || c == '\'' {
            let end = r[1..].find(c).map_or(rest.len(), |n| i + n + 2);
            span(out, "str", &rest[i..end]);
            i = end;
        } else if is_ident_start(c) {
            let len = r.find(|ch: char| !(is_ident(ch) || ch == '-' || ch == ':')).unwrap_or(r.len());
            span(out, "attr", &r[..len]);
            i += len;
        } else {
            let mut buf = [0u8; 4];
            escape_into(out, c.encode_utf8(&mut buf));
            i += c.len_utf8();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_rust() {
        let html = highlight("fn main() { let x = \"a<b\"; // hi\n}", "rust");
        assert!(html.contains(r#"<span class="hl-kw">fn</span> <span class="hl-fn">main</span>"#), "{html}");
        assert!(html.contains(r#"<span class="hl-str">&quot;a&lt;b&quot;</span>"#), "{html}");
        assert!(html.contains(r#"<span class="hl-com">// hi</span>"#), "{html}");
    }

    #[test]
    fn python_triple_quotes_and_comments() {
        let html = highlight("def f():\n    \"\"\"doc\n\"\"\"  # c\n    return 1.5", "py");
        assert!(html.contains(r#"<span class="hl-str">&quot;&quot;&quot;doc"#), "{html}");
        assert!(html.contains(r#"<span class="hl-com"># c</span>"#));
        assert!(html.contains(r#"<span class="hl-num">1.5</span>"#));
    }

    #[test]
    fn markup_and_unknown_languages_are_escaped() {
        let html = highlight("<a href=\"x\">&</a>", "html");
        assert!(html.contains(r#"<span class="hl-attr">href</span>"#), "{html}");
        assert!(html.contains("&amp;"));
        assert_eq!(highlight("<b>", "brainfuck"), "&lt;b&gt;");
    }

    #[test]
    fn sql_is_case_insensitive_and_shell_vars() {
        assert!(highlight("SELECT * FROM t", "sql").contains(r#"<span class="hl-kw">SELECT</span>"#));
        assert!(highlight("echo $HOME", "bash").contains(r#"<span class="hl-attr">$HOME</span>"#));
    }
}
