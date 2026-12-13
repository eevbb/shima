//! `{{macro}}` substitution: the CCv3 "curly braced syntax" plus common extras.
//!
//! Built in here: `{{// comment}}`, `{{comment: shown in UI only}}`,
//! `{{hidden_key: scanned for lorebook keys only}}`, `{{reverse:text}}`,
//! `{{random:a,b,c}}`, `{{pick:a,b,c}}` (stable choice), `{{roll:d6}}`,
//! `{{newline}}`, `{{noop}}`. Everything else (`{{char}}`, `{{user}}`,
//! `{{time}}`...) is looked up through [`MacroEnv::value`]; unknown macros
//! are left as written. Legacy `<USER>` / `<BOT>` placeholders are replaced too.
//!
//! Lists accept `{{random:a,b}}` (with `\,` for a literal comma) or the
//! `{{random::a::b}}` form. Arguments are split *before* nested macros run, and
//! macro output is never re-parsed, so substituted text can't inject macros.

mod env;
mod parse;

pub use env::{MacroEnv, MapEnv};

use parse::{Node, parse};

/// What the rendered text is for; decides how comment-like macros behave.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderMode {
    /// Sent to the model: comments and hidden keys are removed.
    Prompt,
    /// Shown to the user: `{{comment:...}}` is shown, hidden keys removed.
    Display,
    /// Lorebook key scanning: `{{hidden_key:...}}` text is included.
    Scan,
}

pub fn render(template: &str, env: &mut dyn MacroEnv, mode: RenderMode) -> String {
    let mut out = String::with_capacity(template.len());
    render_nodes(&parse(template), env, mode, &mut out);
    out
}

fn render_nodes(nodes: &[Node<'_>], env: &mut dyn MacroEnv, mode: RenderMode, out: &mut String) {
    for node in nodes {
        match node {
            Node::Text(text) => replace_legacy_placeholders(text, env, out),
            Node::Macro { source, name, args, offset } => {
                match eval(name, args.as_deref(), *offset, env, mode) {
                    Some(value) => out.push_str(&value),
                    None => out.push_str(source),
                }
            }
        }
    }
}

fn render_str(text: &str, env: &mut dyn MacroEnv, mode: RenderMode) -> String {
    render(text, env, mode)
}

/// Evaluate one macro; `None` means "unknown, leave it as written".
fn eval(
    name: &str,
    args: Option<&str>,
    offset: usize,
    env: &mut dyn MacroEnv,
    mode: RenderMode,
) -> Option<String> {
    if name.starts_with("//") {
        return Some(String::new());
    }
    let arg = |env: &mut dyn MacroEnv| render_str(args.unwrap_or(""), env, mode);
    Some(match (name, args) {
        ("comment", Some(_)) => match mode {
            RenderMode::Display => arg(env),
            RenderMode::Prompt | RenderMode::Scan => String::new(),
        },
        ("hidden_key", Some(_)) => match mode {
            RenderMode::Scan => arg(env),
            RenderMode::Prompt | RenderMode::Display => String::new(),
        },
        ("reverse", Some(_)) => arg(env).chars().rev().collect(),
        ("random" | "pick", Some(raw)) => {
            let options = parse::split_list(raw);
            if options.is_empty() {
                return Some(String::new());
            }
            let index = if name == "random" {
                env.random_index(options.len())
            } else {
                env.pick_index(options.len(), pick_key(offset, raw))
            };
            render_str(&options[index.min(options.len() - 1)], env, mode)
        }
        ("roll", Some(_)) => roll(&arg(env), env)?.to_string(),
        ("newline", None) => "\n".to_owned(),
        ("noop", None) => String::new(),
        (_, None) => env.value(name)?,
        _ => return None,
    })
}

/// Stable per-occurrence key: the same template position always picks the same way.
fn pick_key(offset: usize, raw: &str) -> u64 {
    // FNV-1a over the offset and arguments.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in offset.to_le_bytes().iter().chain(raw.as_bytes()) {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash
}

/// `6`, `d6`, `2d6`, `2d6+3`, `1d20-1`. Dice and sides are capped to keep it sane.
fn roll(spec: &str, env: &mut dyn MacroEnv) -> Option<i64> {
    let spec: String = spec.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    let (dice, rest) = match spec.split_once('d') {
        Some((n, rest)) => (if n.is_empty() { 1 } else { n.parse::<u32>().ok()? }, rest),
        None => (1, spec.as_str()),
    };
    let (sides, modifier) = match rest.find(['+', '-']) {
        Some(i) => (&rest[..i], rest[i..].parse::<i64>().ok()?),
        None => (rest, 0),
    };
    let sides: u32 = sides.parse().ok()?;
    if sides == 0 || dice == 0 || dice > 100 || sides > 1_000_000 {
        return None;
    }
    let total: i64 = (0..dice).map(|_| env.random_index(sides as usize) as i64 + 1).sum();
    Some(total + modifier)
}

/// Replace `<USER>`, `<BOT>` and `<CHAR>` (any case), as used by old V1 cards.
fn replace_legacy_placeholders(text: &str, env: &mut dyn MacroEnv, out: &mut String) {
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        let tail = &rest[start..];
        let lookup = [("<user>", "user"), ("<bot>", "char"), ("<char>", "char")]
            .into_iter()
            .find(|(tag, _)| tail.get(..tag.len()).is_some_and(|t| t.eq_ignore_ascii_case(tag)));
        match lookup.and_then(|(tag, name)| env.value(name).map(|v| (tag.len(), v))) {
            Some((len, value)) => {
                out.push_str(&value);
                rest = &tail[len..];
            }
            None => {
                out.push('<');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env() -> MapEnv {
        MapEnv::new(7).with("char", "Shima").with("user", "Alex")
    }

    fn prompt(t: &str) -> String {
        render(t, &mut env(), RenderMode::Prompt)
    }

    #[test]
    fn basic_substitution_is_case_insensitive() {
        assert_eq!(prompt("{{char}} greets {{User}}. {{ CHAR }}!"), "Shima greets Alex. Shima!");
    }

    #[test]
    fn unknown_and_malformed_macros_stay_verbatim() {
        assert_eq!(prompt("{{mystery}} and {{unclosed"), "{{mystery}} and {{unclosed");
        assert_eq!(prompt("}} {{}} {"), "}} {{}} {");
        assert_eq!(prompt("{{mystery:{{char}}}}"), "{{mystery:{{char}}}}");
    }

    #[test]
    fn substituted_values_are_not_reparsed() {
        let mut env = MapEnv::new(1).with("user", "{{char}}").with("char", "X");
        assert_eq!(render("{{user}}", &mut env, RenderMode::Prompt), "{{char}}");
    }

    #[test]
    fn comments_and_hidden_keys_depend_on_mode() {
        let t = "a{{// gone}}b{{comment: note}}c{{hidden_key: secret}}d";
        assert_eq!(render(t, &mut env(), RenderMode::Prompt), "abcd");
        assert_eq!(render(t, &mut env(), RenderMode::Display), "ab notecd");
        assert_eq!(render(t, &mut env(), RenderMode::Scan), "abc secretd");
    }

    #[test]
    fn reverse_renders_its_argument_first() {
        assert_eq!(prompt("{{reverse:{{char}}}}"), "amihS");
    }

    #[test]
    fn random_picks_from_list_and_renders_choice() {
        for seed in 0..20 {
            let out = render(
                "{{random:{{user}},b\\,c,d}}",
                &mut MapEnv::new(seed).with("user", "Alex"),
                RenderMode::Prompt,
            );
            assert!(["Alex", "b,c", "d"].contains(&out.as_str()), "{out}");
        }
        let out = prompt("{{random::x, y::z}}");
        assert!(["x, y", "z"].contains(&out.as_str()), "{out}");
    }

    #[test]
    fn random_is_not_split_inside_nested_macros() {
        for seed in 0..20 {
            let out = render("{{random:{{random:a,b}},c}}", &mut MapEnv::new(seed), RenderMode::Prompt);
            assert!(["a", "b", "c"].contains(&out.as_str()), "{out}");
        }
    }

    #[test]
    fn pick_is_stable_for_the_same_template_and_seed() {
        let t = "{{pick:a,b,c,d,e,f,g,h}} {{pick:a,b,c,d,e,f,g,h}}";
        let first = render(t, &mut MapEnv::new(3), RenderMode::Prompt);
        for _ in 0..5 {
            assert_eq!(render(t, &mut MapEnv::new(3), RenderMode::Prompt), first);
        }
    }

    #[test]
    fn roll_ranges() {
        for seed in 0..50 {
            let mut env = MapEnv::new(seed);
            let d6: i64 = render("{{roll:d6}}", &mut env, RenderMode::Prompt).parse().unwrap();
            assert!((1..=6).contains(&d6));
            let n: i64 = render("{{roll:20}}", &mut env, RenderMode::Prompt).parse().unwrap();
            assert!((1..=20).contains(&n));
            let sum: i64 = render("{{roll:2d6+3}}", &mut env, RenderMode::Prompt).parse().unwrap();
            assert!((5..=15).contains(&sum));
        }
        assert_eq!(prompt("{{roll:banana}}"), "{{roll:banana}}");
        assert_eq!(prompt("{{roll:0}}"), "{{roll:0}}");
    }

    #[test]
    fn legacy_placeholders() {
        assert_eq!(prompt("<USER> meets <bot> and <Char>; a<b>c <"), "Alex meets Shima and Shima; a<b>c <");
    }

    #[test]
    fn builtin_no_arg_macros() {
        assert_eq!(prompt("a{{newline}}b{{noop}}c"), "a\nbc");
    }

    #[test]
    fn multibyte_text_is_safe() {
        assert_eq!(prompt("日本{{char}}語 <ユーザー> {{絵}}"), "日本Shima語 <ユーザー> {{絵}}");
    }
}
