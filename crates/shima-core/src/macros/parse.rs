//! Tokenizer for `{{...}}` with nesting.

#[derive(Debug, PartialEq)]
pub(super) enum Node<'a> {
    Text(&'a str),
    Macro {
        /// The macro exactly as written, for output when it's unknown.
        source: &'a str,
        /// Lowercased, trimmed name.
        name: String,
        /// Raw text after the first `:` (unparsed; may contain nested macros).
        args: Option<String>,
        /// Byte offset in the template (stable key for `{{pick}}`).
        offset: usize,
    },
}

/// Find the `}}` closing a macro whose body starts at `body_start`, honouring nesting.
fn find_close(s: &str, body_start: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut depth = 0usize;
    let mut i = body_start;
    while i + 1 < bytes.len() {
        match (bytes[i], bytes[i + 1]) {
            (b'{', b'{') => {
                depth += 1;
                i += 2;
            }
            (b'}', b'}') if depth == 0 => return Some(i),
            (b'}', b'}') => {
                depth -= 1;
                i += 2;
            }
            _ => i += 1,
        }
    }
    None
}

pub(super) fn parse(template: &str) -> Vec<Node<'_>> {
    let mut nodes = Vec::new();
    let mut pos = 0;
    let mut text_start = 0;
    while let Some(found) = template[pos..].find("{{") {
        let open = pos + found;
        let Some(close) = find_close(template, open + 2) else { break };
        let body = &template[open + 2..close];
        let (name, args) = match body.split_once(':') {
            Some((name, args)) => (name, Some(args.to_owned())),
            None => (body, None),
        };
        let name = name.trim().to_lowercase();
        if name.is_empty() {
            // `{{}}` or `{{:x}}`: not a macro; keep scanning after the braces.
            pos = open + 2;
            continue;
        }
        if open > text_start {
            nodes.push(Node::Text(&template[text_start..open]));
        }
        nodes.push(Node::Macro { source: &template[open..close + 2], name, args, offset: open });
        pos = close + 2;
        text_start = pos;
    }
    if text_start < template.len() {
        nodes.push(Node::Text(&template[text_start..]));
    }
    nodes
}

/// Split list arguments at top level: `a,b\,c` (commas, `\,` escapes).
/// With a double colon (`{{random::a::b}}`, SillyTavern style) items are split
/// on `::`; `{{pick::a,b}}` (the CCv3 spec's own example) still splits on commas.
pub(super) fn split_list(raw: &str) -> Vec<String> {
    if let Some(rest) = raw.strip_prefix(':') {
        let by_colons = split_top_level(rest, "::", false);
        if by_colons.len() > 1 {
            return by_colons;
        }
        return split_top_level(rest, ",", true);
    }
    split_top_level(raw, ",", true)
}

fn split_top_level(raw: &str, sep: &str, escapes: bool) -> Vec<String> {
    let mut items = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    let mut i = 0;
    while i < raw.len() {
        let rest = &raw[i..];
        if escapes && rest.starts_with("\\,") {
            current.push(',');
            i += 2;
        } else if rest.starts_with("{{") {
            depth += 1;
            current.push_str("{{");
            i += 2;
        } else if rest.starts_with("}}") && depth > 0 {
            depth -= 1;
            current.push_str("}}");
            i += 2;
        } else if depth == 0 && rest.starts_with(sep) {
            items.push(std::mem::take(&mut current));
            i += sep.len();
        } else {
            let ch = rest.chars().next().expect("non-empty");
            current.push(ch);
            i += ch.len_utf8();
        }
    }
    items.push(current);
    // Comma lists are usually written with spaces after commas.
    if sep == "," {
        for item in &mut items {
            *item = item.trim().to_owned();
        }
    }
    items
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_nested_and_escaped() {
        assert_eq!(split_list("a, {{x:1,2}} ,b\\,c"), ["a", "{{x:1,2}}", "b,c"]);
        assert_eq!(split_list(":a, b::c"), ["a, b", "c"]);
        assert_eq!(split_list(":Hello,Hi,Hey"), ["Hello", "Hi", "Hey"]);
    }

    #[test]
    fn parses_nested_macro_as_one_node() {
        let nodes = parse("x{{random:{{a}},b}}y");
        assert_eq!(nodes.len(), 3);
        assert!(
            matches!(&nodes[1], Node::Macro { name, args: Some(a), .. } if name == "random" && a == "{{a}},b")
        );
    }
}
