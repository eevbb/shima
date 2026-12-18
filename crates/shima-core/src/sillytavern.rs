//! Importers for SillyTavern's own formats: World Info files, Chat
//! Completion presets, regex scripts and chats (JSONL).
//!
//! Each converts to shima's model as closely as it can. What has no
//! equivalent is kept where it does no harm (lorebook entries keep
//! SillyTavern's fields in their `extensions`, as SillyTavern's own card
//! export does) or dropped.

use serde_json::{Map, Value};
use shima_protocol::Role;
use shima_protocol::chat::Swipe;
use shima_protocol::presets::{BlockKind, NamesInPrompt, Preset, PromptBlock, Reasoning};
use shima_protocol::regexes::{Affects, RegexFlags, RegexKind, RegexMode, RegexScript};

use crate::lorebook::{Lorebook, LorebookEntry};
use crate::rewrite::{split_slashed, to_slashed};

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Format(String),
}

fn format(message: impl Into<String>) -> ImportError {
    ImportError::Format(message.into())
}

fn str_of<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

// `as` saturates, which is what a lenient reader wants for out-of-range floats.
#[allow(clippy::cast_possible_truncation)]
fn int_of(v: &Value, key: &str) -> Option<i64> {
    let v = v.get(key)?;
    v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)).or_else(|| v.as_str()?.trim().parse().ok())
}

/// A positive count, if there is one that fits.
fn count_of(v: &Value, key: &str) -> Option<u32> {
    int_of(v, key).and_then(|n| u32::try_from(n).ok()).filter(|n| *n > 0)
}

fn bool_of(v: &Value, key: &str) -> Option<bool> {
    match v.get(key)? {
        Value::Bool(b) => Some(*b),
        Value::Number(n) => n.as_f64().map(|f| f != 0.0),
        _ => None,
    }
}

fn strings_of(v: &Value, key: &str) -> Vec<String> {
    match v.get(key) {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| match i {
                Value::String(s) => Some(s.trim().to_owned()),
                Value::Number(n) => Some(n.to_string()),
                _ => None,
            })
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) => {
            s.split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect()
        }
        _ => Vec::new(),
    }
}

// ------------------------------------------------------------ World Info

/// Whether `value` is a SillyTavern World Info file: `entries` is an object
/// keyed by uid rather than a list.
pub fn is_world_info(value: &Value) -> bool {
    value.get("entries").is_some_and(Value::is_object)
}

/// Convert a World Info file. Positions map to before/after the character;
/// "at depth" entries get `@@depth` / `@@role` decorators. Selective logic
/// "not any" becomes `@@exclude_keys`; "not all" and "and all" have no
/// equivalent and act like "and any".
pub fn world_info(value: &Value, name: Option<&str>) -> Result<Lorebook, ImportError> {
    let Some(Value::Object(entries)) = value.get("entries") else {
        return Err(format("not a World Info file: expected an `entries` object"));
    };
    let mut list: Vec<&Value> = entries.values().collect();
    // Keep SillyTavern's own order.
    list.sort_by_key(|e| (int_of(e, "displayIndex").unwrap_or(i64::MAX), int_of(e, "uid").unwrap_or(0)));
    let book_name = str_of(value, "name").map(str::trim).filter(|n| !n.is_empty()).or(name);
    Ok(Lorebook {
        name: book_name.map(str::to_owned),
        description: str_of(value, "description").map(str::to_owned).filter(|d| !d.trim().is_empty()),
        entries: list.into_iter().map(world_info_entry).collect(),
        ..Lorebook::default()
    })
}

fn world_info_entry(e: &Value) -> LorebookEntry {
    let keys = strings_of(e, "key");
    let secondary = strings_of(e, "keysecondary");
    let logic = int_of(e, "selectiveLogic").unwrap_or(0);
    let selective = bool_of(e, "selective").unwrap_or(true) && !secondary.is_empty();
    let position = int_of(e, "position").unwrap_or(0);
    let role = match int_of(e, "role").unwrap_or(0) {
        1 => "user",
        2 => "assistant",
        _ => "system",
    };

    let mut decorators = Vec::new();
    // 0 before the character, 1 after; 2/3 the author's note's top/bottom
    // and 5/6 the examples' top/bottom have no place here: nearest fit.
    let placement = match position {
        1 | 3 | 6 => Some("after_char"),
        4 => {
            decorators.push(format!("@@depth {}", int_of(e, "depth").unwrap_or(4).max(0)));
            decorators.push(format!("@@role {role}"));
            None
        }
        _ => Some("before_char"),
    };
    let (secondary_keys, selective) = match logic {
        2 if selective => {
            decorators.push(format!("@@exclude_keys {}", secondary.join(",")));
            (None, false)
        }
        _ => ((!secondary.is_empty()).then_some(secondary), selective),
    };
    if let Some(n) = int_of(e, "scanDepth").filter(|n| *n >= 0) {
        decorators.push(format!("@@scan_depth {n}"));
    }
    let text = str_of(e, "content").unwrap_or_default();
    let content =
        if decorators.is_empty() { text.to_owned() } else { format!("{}\n{text}", decorators.join("\n")) };

    // SillyTavern's fields, under the names its card export uses.
    let mut extensions = Map::new();
    for (from, to) in [
        ("position", "position"),
        ("depth", "depth"),
        ("role", "role"),
        ("selectiveLogic", "selectiveLogic"),
        ("probability", "probability"),
        ("useProbability", "useProbability"),
        ("excludeRecursion", "exclude_recursion"),
        ("preventRecursion", "prevent_recursion"),
        ("delayUntilRecursion", "delay_until_recursion"),
        ("matchWholeWords", "match_whole_words"),
        ("group", "group"),
        ("groupOverride", "group_override"),
        ("groupWeight", "group_weight"),
        ("scanDepth", "scan_depth"),
        ("automationId", "automation_id"),
        ("vectorized", "vectorized"),
        ("displayIndex", "display_index"),
        ("sticky", "sticky"),
        ("cooldown", "cooldown"),
        ("delay", "delay"),
    ] {
        if let Some(v) = e.get(from).filter(|v| !v.is_null()) {
            extensions.insert(to.to_owned(), v.clone());
        }
    }
    let comment = str_of(e, "comment").map(str::trim).filter(|c| !c.is_empty()).map(str::to_owned);
    LorebookEntry {
        keys,
        content,
        extensions,
        enabled: !bool_of(e, "disable").unwrap_or(false),
        insertion_order: int_of(e, "order").unwrap_or(100),
        case_sensitive: bool_of(e, "caseSensitive"),
        use_regex: false,
        constant: Some(bool_of(e, "constant").unwrap_or(false)),
        name: comment.clone(),
        priority: None,
        id: e.get("uid").cloned(),
        comment,
        selective: Some(selective),
        secondary_keys,
        position: placement.map(str::to_owned),
        extra: Map::new(),
    }
}

// ------------------------------------------------------------ presets

/// Whether `value` is a SillyTavern Chat Completion preset.
pub fn is_preset(value: &Value) -> bool {
    value.get("prompts").is_some_and(Value::is_array)
}

/// Convert a Chat Completion preset: its prompts in the order SillyTavern
/// uses them, and the sampling settings shima has. Prompts that aren't in
/// that order are kept, switched off, at the end.
pub fn preset(value: &Value, name: &str) -> Result<Preset, ImportError> {
    let Some(Value::Array(prompts)) = value.get("prompts") else {
        return Err(format("not a SillyTavern preset: expected a `prompts` list"));
    };
    let by_id = |id: &str| prompts.iter().find(|p| str_of(p, "identifier") == Some(id));
    // The order for "all characters" (100_001), else the first one.
    let orders = value.get("prompt_order").and_then(Value::as_array).cloned().unwrap_or_default();
    let order = orders
        .iter()
        .find(|o| int_of(o, "character_id") == Some(100_001))
        .or(orders.first())
        .and_then(|o| o.get("order"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let mut blocks = Vec::new();
    let mut used = Vec::new();
    for item in &order {
        let Some(id) = str_of(item, "identifier") else { continue };
        let Some(prompt) = by_id(id) else { continue };
        used.push(id.to_owned());
        if let Some(block) = preset_block(prompt, bool_of(item, "enabled").unwrap_or(true), &blocks) {
            blocks.push(block);
        }
    }
    for prompt in prompts {
        let id = str_of(prompt, "identifier").unwrap_or_default();
        if used.iter().any(|u| u == id) {
            continue;
        }
        if let Some(block) = preset_block(prompt, false, &blocks) {
            blocks.push(block);
        }
    }
    if !blocks.iter().any(|b: &PromptBlock| b.kind == BlockKind::ChatHistory) {
        blocks.push(PromptBlock::new(BlockKind::ChatHistory));
    }
    // Summaries go right before the history (SillyTavern keeps its own
    // apart from the preset).
    if let Some(at) = blocks.iter().position(|b| b.kind == BlockKind::ChatHistory) {
        blocks.insert(at, PromptBlock::new(BlockKind::Summary));
    }
    // A setting there, sent last; left empty, it's off.
    if let Some(text) = str_of(value, "group_nudge_prompt") {
        let mut nudge = PromptBlock::new(BlockKind::GroupNudge);
        nudge.enabled = !text.trim().is_empty();
        if nudge.enabled {
            text.clone_into(&mut nudge.content);
        }
        blocks.push(nudge);
    }

    let mut preset = Preset::default_named(name);
    preset.blocks = blocks;
    let s = &mut preset.sampling;
    let float = |key: &str| value.get(key).and_then(Value::as_f64);
    s.temperature = float("temperature");
    s.top_p = float("top_p");
    s.top_k = count_of(value, "top_k");
    s.frequency_penalty = float("frequency_penalty");
    s.presence_penalty = float("presence_penalty");
    if let Some(n) = count_of(value, "openai_max_context") {
        s.context_tokens = n;
    }
    if let Some(n) = count_of(value, "openai_max_tokens") {
        s.max_tokens = n;
    }
    let (context, reply) = (s.context_tokens, s.max_tokens);
    preset.summaries = preset.summaries.fitted(context, reply);
    let r = &mut preset.reply;
    if let Some(on) = bool_of(value, "stream_openai") {
        r.stream = on;
    }
    if let Some(on) = bool_of(value, "squash_system_messages") {
        r.squash_system = on;
    }
    if let Some(on) = bool_of(value, "show_thoughts") {
        r.show_reasoning = on;
    }
    // 2 is "message content": `Name: ` before each message.
    if let Some(names) = int_of(value, "names_behavior") {
        r.names_in_prompt = if names == 2 { NamesInPrompt::Always } else { NamesInPrompt::Never };
    }
    r.reasoning = match str_of(value, "reasoning_effort") {
        Some("min" | "low") => Reasoning::Low,
        Some("medium") => Reasoning::Medium,
        Some("high") => Reasoning::High,
        Some("max") => Reasoning::Max,
        _ => Reasoning::Default,
    };
    Ok(preset)
}

fn preset_block(p: &Value, enabled: bool, so_far: &[PromptBlock]) -> Option<PromptBlock> {
    let id = str_of(p, "identifier").unwrap_or_default();
    let kind = match id {
        "main" => BlockKind::MainPrompt,
        "jailbreak" => BlockKind::PostHistory,
        "chatHistory" => BlockKind::ChatHistory,
        "dialogueExamples" => BlockKind::ExampleDialogue,
        "charDescription" => BlockKind::Description,
        "charPersonality" => BlockKind::Personality,
        "scenario" => BlockKind::Scenario,
        "personaDescription" => BlockKind::Persona,
        "worldInfoBefore" => BlockKind::LoreBefore,
        "worldInfoAfter" => BlockKind::LoreAfter,
        _ => BlockKind::Custom,
    };
    if kind.is_unique() && so_far.iter().any(|b| b.kind == kind) {
        return None;
    }
    // Ids are given when the preset is saved.
    let mut block = PromptBlock::new(kind);
    block.enabled = enabled;
    if let Some(name) = str_of(p, "name").map(str::trim).filter(|n| !n.is_empty()) {
        name.clone_into(&mut block.name);
    }
    // Markers have no text in SillyTavern: keep shima's template for them.
    let content = str_of(p, "content").unwrap_or_default();
    if !bool_of(p, "marker").unwrap_or(false) || kind == BlockKind::Custom {
        content.clone_into(&mut block.content);
    }
    block.role = match str_of(p, "role") {
        Some("user") => Role::User,
        Some("assistant") => Role::Assistant,
        _ => Role::System,
    };
    if kind != BlockKind::ChatHistory && int_of(p, "injection_position") == Some(1) {
        block.depth =
            Some(int_of(p, "injection_depth").map_or(4, |d| u32::try_from(d.max(0)).unwrap_or(u32::MAX)));
    }
    block.allow_card_override = !bool_of(p, "forbid_overrides").unwrap_or(false);
    Some(block)
}

// ------------------------------------------------------------ regex scripts

/// Whether `value` is a SillyTavern regex script, or a list of them.
pub fn is_regex(value: &Value) -> bool {
    let one = |v: &Value| v.get("findRegex").is_some_and(Value::is_string);
    match value {
        Value::Array(items) => !items.is_empty() && items.iter().all(one),
        other => one(other),
    }
}

/// SillyTavern regex scripts (one, or a list), as shima's. Whether each is
/// switched on belongs to where it's used, so `disabled` is not kept.
pub fn regexes(value: &Value) -> Result<Vec<RegexScript>, ImportError> {
    let items = match value {
        Value::Array(items) => items.iter().collect(),
        other => vec![other],
    };
    items.into_iter().map(regex_script).collect()
}

fn regex_script(v: &Value) -> Result<RegexScript, ImportError> {
    let find = str_of(v, "findRegex").ok_or_else(|| format("not a SillyTavern regex: no `findRegex`"))?;
    // A pattern without slashes is used as it is, with no flags.
    let (pattern, flags) = split_slashed(find).unwrap_or_else(|| (find.to_owned(), String::new()));
    let flag = |c| flags.contains(c);
    let placement: Vec<i64> = v
        .get("placement")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_i64)
        .collect();
    let affects = match (placement.contains(&1), placement.contains(&2)) {
        (true, false) => Affects::User,
        (false, true) => Affects::Character,
        _ => Affects::Both,
    };
    let (display, prompt) =
        (bool_of(v, "markdownOnly").unwrap_or(false), bool_of(v, "promptOnly").unwrap_or(false));
    let mode = if display || prompt {
        RegexMode::ephemeral(display, prompt)
    } else {
        RegexMode::overwrite(bool_of(v, "runOnEdit").unwrap_or(false))
    };
    let depth = |key| int_of(v, key).and_then(|n| u32::try_from(n).ok());
    let trim = match v.get("trimStrings") {
        Some(Value::Array(items)) => {
            items.iter().filter_map(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned).collect()
        }
        _ => Vec::new(),
    };
    Ok(RegexScript {
        name: str_of(v, "scriptName")
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .unwrap_or("Imported")
            .to_owned(),
        pattern,
        flags: RegexFlags {
            all: flag('g'),
            ignore_case: flag('i'),
            multiline: flag('m'),
            dot_all: flag('s'),
        },
        replacement: str_of(v, "replaceString").unwrap_or_default().to_owned(),
        trim,
        affects,
        mode,
        min_depth: depth("minDepth"),
        max_depth: depth("maxDepth"),
        macros_in_pattern: int_of(v, "substituteRegex").is_some_and(|n| n > 0),
        ..RegexScript::new("")
    })
}

/// A script as SillyTavern writes one.
pub fn regex_export(script: &RegexScript) -> Value {
    let placement: &[u8] = match script.affects {
        Affects::Both => &[1, 2],
        Affects::User => &[1],
        Affects::Character => &[2],
    };
    let m = script.mode;
    let (markdown_only, prompt_only, run_on_edit) = match m.kind {
        RegexKind::Ephemeral => (m.display, m.prompt, false),
        RegexKind::Overwrite => (false, false, m.on_edit),
    };
    serde_json::json!({
        "id": script.id.to_string(),
        "scriptName": script.name,
        "findRegex": to_slashed(script),
        "replaceString": script.replacement,
        "trimStrings": script.trim,
        "placement": placement,
        "disabled": false,
        "markdownOnly": markdown_only,
        "promptOnly": prompt_only,
        "runOnEdit": run_on_edit,
        // 2: macros in the pattern match their values literally.
        "substituteRegex": if script.macros_in_pattern { 2 } else { 0 },
        "minDepth": script.min_depth,
        "maxDepth": script.max_depth,
    })
}

// ------------------------------------------------------------ chats

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Speaker {
    User,
    Character,
    System,
}

#[derive(Debug, Clone, PartialEq)]
pub struct ChatMessage {
    pub speaker: Speaker,
    pub name: String,
    /// Never empty.
    pub swipes: Vec<Swipe>,
    pub active: usize,
    pub created_at: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chat {
    pub user_name: String,
    pub character_name: String,
    pub created_at: Option<u64>,
    pub messages: Vec<ChatMessage>,
}

/// Read a SillyTavern chat file: a header line, then one message per line.
/// Times that can't be read count up from `now`, keeping the order.
pub fn chat(text: &str, now: u64) -> Result<Chat, ImportError> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    let header: Value = serde_json::from_str(lines.next().ok_or_else(|| format("the file is empty"))?)?;
    if header.get("mes").is_some()
        || (header.get("user_name").is_none() && header.get("character_name").is_none())
    {
        return Err(format("not a SillyTavern chat: the first line should name the user and character"));
    }
    let mut chat = Chat {
        user_name: str_of(&header, "user_name").unwrap_or("You").to_owned(),
        character_name: str_of(&header, "character_name").unwrap_or_default().to_owned(),
        created_at: header.get("create_date").and_then(parse_time),
        messages: Vec::new(),
    };
    let mut last = chat.created_at.unwrap_or(now);
    for (i, line) in lines.enumerate() {
        let m: Value = serde_json::from_str(line)
            .map_err(|e| format(format!("message {} isn't valid JSON: {e}", i + 1)))?;
        let at = m.get("send_date").and_then(parse_time).unwrap_or(last).max(last);
        last = at;
        let speaker = if bool_of(&m, "is_user").unwrap_or(false) {
            Speaker::User
        } else if bool_of(&m, "is_system").unwrap_or(false)
            && m.get("extra").and_then(|x| x.get("type")).is_some()
        {
            // SillyTavern's own notices (narrator / slash command output).
            Speaker::System
        } else {
            Speaker::Character
        };
        let text = str_of(&m, "mes").unwrap_or_default();
        let reasoning = m.get("extra").and_then(|x| str_of(x, "reasoning")).unwrap_or_default();
        let infos = m.get("swipe_info").and_then(Value::as_array);
        let mut swipes: Vec<Swipe> = match m.get("swipes").and_then(Value::as_array) {
            Some(found) if !found.is_empty() => found
                .iter()
                .enumerate()
                .map(|(j, s)| {
                    let info = infos.and_then(|i| i.get(j));
                    let at = info.and_then(|i| i.get("send_date")).and_then(parse_time).unwrap_or(at);
                    let reasoning = info
                        .and_then(|i| i.get("extra"))
                        .and_then(|x| str_of(x, "reasoning"))
                        .unwrap_or_default();
                    Swipe {
                        text: s.as_str().unwrap_or_default().to_owned(),
                        reasoning: reasoning.to_owned(),
                        created_at: at,
                        gen_info: None,
                    }
                })
                .collect(),
            _ => vec![Swipe {
                text: text.to_owned(),
                reasoning: reasoning.to_owned(),
                created_at: at,
                gen_info: None,
            }],
        };
        let active =
            int_of(&m, "swipe_id").and_then(|i| usize::try_from(i).ok()).unwrap_or(0).min(swipes.len() - 1);
        // The message text is what was shown: trust it over a stale swipe.
        if swipes[active].text != text {
            text.clone_into(&mut swipes[active].text);
        }
        chat.messages.push(ChatMessage {
            speaker,
            name: str_of(&m, "name").unwrap_or_default().to_owned(),
            swipes,
            active,
            created_at: at,
        });
    }
    Ok(chat)
}

/// SillyTavern has written dates as milliseconds, ISO 8601, and
/// `"January 2, 2024 3:04pm"` (local time; read as UTC here).
// Positive milliseconds; dropping the fraction is intended.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
fn parse_time(v: &Value) -> Option<u64> {
    match v {
        Value::Number(n) => n.as_f64().filter(|f| *f > 0.0).map(|f| f as u64),
        Value::String(s) => {
            let s = s.trim();
            if let Ok(n) = s.parse::<u64>() {
                return Some(n);
            }
            // `2024-01-02@15h00m00s`, in file names and chat headers.
            let st = s.contains('@').then(|| {
                s.replacen('@', "T", 1).replacen('h', ":", 1).replacen('m', ":", 1).replace('s', "")
            });
            parse_iso(st.as_deref().unwrap_or(s)).or_else(|| parse_human(s))
        }
        _ => None,
    }
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (i64::from(m) + 9) % 12;
    let doy = (153 * mp + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

fn to_ms(y: i64, mo: u32, d: u32, h: u32, mi: u32, s: u32, ms: u32) -> Option<u64> {
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || s > 60 {
        return None;
    }
    let days = days_from_civil(y, mo, d);
    let secs = days * 86_400 + i64::from(h) * 3600 + i64::from(mi) * 60 + i64::from(s);
    u64::try_from(secs * 1000 + i64::from(ms)).ok()
}

/// `2024-01-02T15:04:05.123Z` (the time and fraction optional; an offset
/// is ignored).
fn parse_iso(s: &str) -> Option<u64> {
    let num = |t: &str| t.parse::<u32>().ok();
    let (date, time) = s.split_once(['T', ' ']).unwrap_or((s, ""));
    let mut ymd = date.split('-');
    let (year, mo, day) = (ymd.next()?.parse::<i64>().ok()?, num(ymd.next()?)?, num(ymd.next()?)?);
    let time = time.trim_end_matches('Z');
    let time = time.split(['+', 'Z']).next().unwrap_or_default();
    let (mut h, mut mi, mut sec, mut ms) = (0, 0, 0, 0);
    if !time.is_empty() {
        let mut hms = time.split(':');
        h = num(hms.next()?)?;
        mi = num(hms.next()?)?;
        if let Some(rest) = hms.next() {
            let (whole, frac) = rest.split_once('.').unwrap_or((rest, ""));
            sec = num(whole)?;
            ms = frac.get(..3.min(frac.len())).and_then(|f| format!("{f:0<3}").parse().ok()).unwrap_or(0);
        }
    }
    to_ms(year, mo, day, h, mi, sec, ms)
}

/// `January 2, 2024 3:04pm` or `January 2, 2024 15:04`.
fn parse_human(s: &str) -> Option<u64> {
    const MONTHS: [&str; 12] =
        ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"];
    let mut parts = s.split_whitespace();
    let month = parts.next()?.to_ascii_lowercase();
    let mo: u32 = (1..).zip(MONTHS).find(|(_, m)| month.starts_with(m))?.0;
    let day = parts.next()?.trim_end_matches(',').parse().ok()?;
    let year = parts.next()?.parse().ok()?;
    let (mut h, mut mi) = (0, 0);
    if let Some(time) = parts.next() {
        let lower = time.to_ascii_lowercase();
        let (clock, pm) = match lower.strip_suffix("pm") {
            Some(c) => (c, Some(true)),
            None => (lower.strip_suffix("am").unwrap_or(&lower), lower.ends_with("am").then_some(false)),
        };
        let (hh, mm) = clock.split_once(':')?;
        h = hh.parse().ok()?;
        mi = mm.parse().ok()?;
        match pm {
            Some(true) if h < 12 => h += 12,
            Some(false) if h == 12 => h = 0,
            _ => {}
        }
    }
    to_ms(year, mo, day, h, mi, 0, 0)
}

/// A preset or World Info file's name from its file name: no folders, no
/// extension.
pub fn name_from_file(file_name: Option<&str>) -> Option<String> {
    let base = file_name?.rsplit(['/', '\\']).next()?;
    let stem = base.split('.').next().unwrap_or(base).trim();
    (!stem.is_empty()).then(|| stem.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn world_info_entries() {
        let file = json!({
            "name": "Realm",
            "entries": {
                "1": {"uid": 1, "key": ["castle"], "keysecondary": [], "comment": "Castle", "content": "A keep.",
                      "constant": false, "selective": true, "selectiveLogic": 0, "order": 50, "position": 1,
                      "disable": false, "displayIndex": 1, "probability": 80, "useProbability": true},
                "0": {"uid": 0, "key": ["dragon", "wyrm"], "keysecondary": ["fire"], "comment": "", "content": "Dragons.",
                      "constant": true, "selective": true, "selectiveLogic": 2, "order": 100, "position": 4,
                      "depth": 2, "role": 1, "disable": true, "displayIndex": 0, "caseSensitive": null, "scanDepth": 3}
            }
        });
        assert!(is_world_info(&file));
        let book = world_info(&file, Some("ignored")).unwrap();
        assert_eq!(book.name.as_deref(), Some("Realm"));
        let [dragon, castle] = &book.entries[..] else { panic!("two entries") };
        assert_eq!(dragon.keys, ["dragon", "wyrm"]);
        assert_eq!(dragon.content, "@@depth 2\n@@role user\n@@exclude_keys fire\n@@scan_depth 3\nDragons.");
        assert!(!dragon.enabled);
        assert_eq!(dragon.constant, Some(true));
        assert_eq!(dragon.selective, Some(false));
        assert_eq!(dragon.case_sensitive, None);
        assert_eq!(dragon.position, None);
        assert_eq!(castle.position.as_deref(), Some("after_char"));
        assert_eq!(castle.insertion_order, 50);
        assert_eq!(castle.name.as_deref(), Some("Castle"));
        assert_eq!(castle.extensions["probability"], json!(80));
        assert_eq!(castle.content, "A keep.");

        // It activates as written.
        let p = dragon.parsed_content();
        assert_eq!(p.text, "Dragons.");
    }

    #[test]
    fn presets_follow_prompt_order() {
        let file = json!({
            "temperature": 0.9, "top_p": 1, "top_k": 0, "openai_max_context": 16000, "openai_max_tokens": 300,
            "stream_openai": false, "names_behavior": 2, "reasoning_effort": "high",
            "group_nudge_prompt": "[Only {{char}} now.]",
            "prompts": [
                {"identifier": "main", "name": "Main Prompt", "role": "system", "content": "Be {{char}}.", "system_prompt": true},
                {"identifier": "chatHistory", "name": "Chat History", "marker": true, "system_prompt": true},
                {"identifier": "charDescription", "name": "Char Description", "marker": true, "system_prompt": true},
                {"identifier": "jailbreak", "name": "Post-History Instructions", "role": "system", "content": "Stay in character."},
                {"identifier": "abc-123", "name": "Note", "role": "user", "content": "Short replies.",
                 "injection_position": 1, "injection_depth": 2},
                {"identifier": "unused", "name": "Spare", "role": "system", "content": "Spare text."}
            ],
            "prompt_order": [
                {"character_id": 100_000, "order": [{"identifier": "main", "enabled": true}]},
                {"character_id": 100_001, "order": [
                    {"identifier": "main", "enabled": true},
                    {"identifier": "charDescription", "enabled": true},
                    {"identifier": "abc-123", "enabled": true},
                    {"identifier": "chatHistory", "enabled": true},
                    {"identifier": "jailbreak", "enabled": false}
                ]}
            ]
        });
        assert!(is_preset(&file));
        let p = preset(&file, "Imported").unwrap();
        let kinds: Vec<_> = p.blocks.iter().map(|b| (b.kind, b.enabled)).collect();
        assert_eq!(
            kinds,
            [
                (BlockKind::MainPrompt, true),
                (BlockKind::Description, true),
                (BlockKind::Custom, true),
                (BlockKind::Summary, true),
                (BlockKind::ChatHistory, true),
                (BlockKind::PostHistory, false),
                (BlockKind::Custom, false),
                (BlockKind::GroupNudge, true),
            ]
        );
        assert_eq!(p.blocks[7].content, "[Only {{char}} now.]");
        assert_eq!(p.blocks[0].content, "Be {{char}}.");
        assert_eq!(p.blocks[1].content, BlockKind::Description.default_content());
        assert_eq!((p.blocks[2].role, p.blocks[2].depth), (Role::User, Some(2)));
        assert_eq!(p.blocks[6].name, "Spare");
        assert_eq!(p.sampling.temperature, Some(0.9));
        assert_eq!(p.sampling.top_k, None);
        assert_eq!((p.sampling.context_tokens, p.sampling.max_tokens), (16000, 300));
        assert!(
            !p.reply.stream && p.reply.names_in_prompt == NamesInPrompt::Always && p.reply.strip_char_name
        );
        assert_eq!(p.reply.reasoning, Reasoning::High);
    }

    #[test]
    fn regex_scripts_both_ways() {
        let file = json!([{
            "scriptName": "Italics", "findRegex": "/\\*(.+?)\\*/gi", "replaceString": "<i>$1</i>",
            "trimStrings": ["!"], "placement": [2], "disabled": true, "markdownOnly": true, "promptOnly": false,
            "substituteRegex": 0, "minDepth": null, "maxDepth": 3
        }, {"scriptName": "Fix", "findRegex": "teh", "replaceString": "the", "placement": [1, 2], "runOnEdit": true}]);
        assert!(is_regex(&file) && is_regex(&file[0]) && !is_regex(&json!({"entries": {}})));
        let [italics, fix] = &regexes(&file).unwrap()[..] else { panic!("two scripts") };
        assert_eq!(
            (italics.pattern.as_str(), italics.flags.all, italics.flags.ignore_case),
            (r"\*(.+?)\*", true, true)
        );
        assert_eq!(italics.affects, Affects::Character);
        assert_eq!(italics.mode, RegexMode::ephemeral(true, false));
        assert_eq!((italics.min_depth, italics.max_depth), (None, Some(3)));
        assert_eq!(fix.mode, RegexMode::overwrite(true));
        assert!(!fix.flags.all, "no slashes, no flags");

        let back = regex_export(italics);
        assert_eq!(back["findRegex"], r"/\*(.+?)\*/gi");
        assert_eq!(back["placement"], json!([2]));
        assert_eq!(regexes(&back).unwrap()[0], *italics);
    }

    #[test]
    fn chats_with_swipes_and_dates() {
        let file = [
            r#"{"user_name":"Mo","character_name":"Aki","create_date":"2024-01-02@15h00m00s","chat_metadata":{}}"#,
            r#"{"name":"Aki","is_user":false,"send_date":"January 2, 2024 3:04pm","mes":"Hi.","swipes":["Hello.","Hi."],"swipe_id":1}"#,
            r#"{"name":"Mo","is_user":true,"send_date":"2024-01-02T15:05:00.000Z","mes":"Hey."}"#,
            r#"{"name":"Aki","is_user":false,"send_date":1704208000000,"mes":"So.","extra":{"reasoning":"hm"}}"#,
        ]
        .join("\n");
        let c = chat(&file, 5).unwrap();
        assert_eq!((c.user_name.as_str(), c.character_name.as_str()), ("Mo", "Aki"));
        assert_eq!(c.created_at, Some(1_704_207_600_000));
        assert_eq!(c.messages.len(), 3);
        let first = &c.messages[0];
        assert_eq!((first.speaker, first.active, first.swipes.len()), (Speaker::Character, 1, 2));
        assert_eq!(first.swipes[0].text, "Hello.");
        assert_eq!(first.created_at, 1_704_207_840_000);
        assert_eq!(c.messages[1].speaker, Speaker::User);
        assert_eq!(c.messages[1].created_at, 1_704_207_900_000);
        assert_eq!(c.messages[2].swipes[0].reasoning, "hm");
        assert!(chat(r#"{"name":"Aki","mes":"x"}"#, 0).is_err());
    }

    #[test]
    fn names_from_files() {
        assert_eq!(name_from_file(Some("C:\\st\\My Preset.json")).as_deref(), Some("My Preset"));
        assert_eq!(name_from_file(Some(".json")), None);
    }
}
