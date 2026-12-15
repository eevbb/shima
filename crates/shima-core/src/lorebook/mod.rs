//! Lorebooks (a.k.a. World Info / character books), per Character Card V2/V3.
//!
//! The same model serves both a card's embedded `character_book` and
//! standalone lorebook files. Activation logic lives elsewhere (later phase);
//! this module is the data model, file format and decorator parsing.

pub mod activate;
pub mod decorators;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::lenient;

pub use decorators::{Decorator, DecoratorKind, ParsedContent, parse_content};

/// Spec string of a standalone CCv3 lorebook export.
pub const LOREBOOK_SPEC_V3: &str = "lorebook_v3";

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Lorebook {
    #[serde(default, deserialize_with = "lenient::opt_string", skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt_string", skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt_int", skip_serializing_if = "Option::is_none")]
    pub scan_depth: Option<i64>,
    #[serde(default, deserialize_with = "lenient::opt_int", skip_serializing_if = "Option::is_none")]
    pub token_budget: Option<i64>,
    #[serde(default, deserialize_with = "lenient::opt_bool", skip_serializing_if = "Option::is_none")]
    pub recursive_scanning: Option<bool>,
    #[serde(default, deserialize_with = "lenient::map")]
    pub extensions: Map<String, Value>,
    #[serde(default, deserialize_with = "lenient::vec_of")]
    pub entries: Vec<LorebookEntry>,
    /// Fields we don't know, kept so exports never lose data.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LorebookEntry {
    #[serde(default, deserialize_with = "lenient::string_list")]
    pub keys: Vec<String>,
    #[serde(default, deserialize_with = "lenient::string")]
    pub content: String,
    #[serde(default, deserialize_with = "lenient::map")]
    pub extensions: Map<String, Value>,
    #[serde(default = "default_true", deserialize_with = "lenient::bool_or_true")]
    pub enabled: bool,
    #[serde(default, deserialize_with = "lenient::int")]
    pub insertion_order: i64,
    #[serde(default, deserialize_with = "lenient::opt_bool", skip_serializing_if = "Option::is_none")]
    pub case_sensitive: Option<bool>,
    /// V3: keys are regular expressions (usually written JS-style, `/pattern/flags`).
    #[serde(default, deserialize_with = "lenient::bool_or_false")]
    pub use_regex: bool,
    #[serde(default, deserialize_with = "lenient::opt_bool", skip_serializing_if = "Option::is_none")]
    pub constant: Option<bool>,
    #[serde(default, deserialize_with = "lenient::opt_string", skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt_int", skip_serializing_if = "Option::is_none")]
    pub priority: Option<i64>,
    /// Number or string, depending on the tool that wrote the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<Value>,
    #[serde(default, deserialize_with = "lenient::opt_string", skip_serializing_if = "Option::is_none")]
    pub comment: Option<String>,
    #[serde(default, deserialize_with = "lenient::opt_bool", skip_serializing_if = "Option::is_none")]
    pub selective: Option<bool>,
    #[serde(default, deserialize_with = "lenient::opt_string_list", skip_serializing_if = "Option::is_none")]
    pub secondary_keys: Option<Vec<String>>,
    /// `"before_char"`, `"after_char"` or empty. Decorators can override it.
    #[serde(default, deserialize_with = "lenient::opt_string", skip_serializing_if = "Option::is_none")]
    pub position: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

fn default_true() -> bool {
    true
}

impl Default for LorebookEntry {
    fn default() -> Self {
        Self {
            keys: Vec::new(),
            content: String::new(),
            extensions: Map::new(),
            enabled: true,
            insertion_order: 0,
            case_sensitive: None,
            use_regex: false,
            constant: None,
            name: None,
            priority: None,
            id: None,
            comment: None,
            selective: None,
            secondary_keys: None,
            position: None,
            extra: Map::new(),
        }
    }
}

impl Lorebook {
    /// Give every entry an id no other entry has (a number after the
    /// largest numeric id), so edits of one entry can be told apart from
    /// another's. Entries that have a unique id keep it.
    pub fn give_entries_ids(&mut self) {
        let mut seen = std::collections::HashSet::new();
        let mut next =
            self.entries.iter().filter_map(|e| e.id.as_ref()?.as_i64()).max().unwrap_or(0).max(0) + 1;
        for entry in &mut self.entries {
            let unique = entry.id.as_ref().is_some_and(|id| !id.is_null() && seen.insert(id.to_string()));
            if !unique {
                entry.id = Some(Value::from(next));
                seen.insert(next.to_string());
                next += 1;
            }
        }
    }
}

impl LorebookEntry {
    /// Split the content into its leading `@@decorators` and the text itself.
    pub fn parsed_content(&self) -> ParsedContent<'_> {
        parse_content(&self.content)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum LorebookFileError {
    #[error("not valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    SillyTavern(#[from] crate::sillytavern::ImportError),
    #[error("not a lorebook: expected a `lorebook_v3` file or an object with an `entries` list")]
    NotALorebook,
}

/// Read a standalone lorebook: a CCv3 `{"spec": "lorebook_v3", "data": {...}}`
/// export, a bare character book object (`{"entries": [...] , ...}`), or a
/// SillyTavern World Info file (`{"entries": {"0": {...}}}`).
pub fn parse_lorebook_file(bytes: &[u8]) -> Result<Lorebook, LorebookFileError> {
    let value: Value = serde_json::from_slice(bytes)?;
    let book = match value.get("spec").and_then(Value::as_str) {
        Some(LOREBOOK_SPEC_V3) => value.get("data").cloned().ok_or(LorebookFileError::NotALorebook)?,
        _ => value,
    };
    match book.get("entries") {
        Some(Value::Array(_)) => Ok(serde_json::from_value(book)?),
        Some(Value::Object(_)) => Ok(crate::sillytavern::world_info(&book, None)?),
        _ => Err(LorebookFileError::NotALorebook),
    }
}

/// Write a standalone CCv3 lorebook file.
pub fn to_lorebook_file(book: &Lorebook) -> Vec<u8> {
    #[derive(Serialize)]
    struct File<'a> {
        spec: &'static str,
        data: &'a Lorebook,
    }
    serde_json::to_vec_pretty(&File { spec: LOREBOOK_SPEC_V3, data: book }).expect("lorebook serializes")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_written_file_reads_back_the_same() {
        for file in ["willowmere", "old-magic"] {
            let path =
                format!("{}/../../examples/lorebooks/{file}.lorebook.json", env!("CARGO_MANIFEST_DIR"));
            let mut book = parse_lorebook_file(&std::fs::read(path).unwrap()).unwrap();
            book.give_entries_ids();
            let again = parse_lorebook_file(&to_lorebook_file(&book)).unwrap();
            assert_eq!(again, book, "{file}");
        }
    }

    #[test]
    fn entries_get_unique_ids() {
        let entry = |id: Option<Value>| LorebookEntry { id, ..LorebookEntry::default() };
        let mut book = Lorebook {
            entries: vec![entry(Some(json!(4))), entry(None), entry(Some(json!(4))), entry(Some(json!("x")))],
            ..Lorebook::default()
        };
        book.give_entries_ids();
        let ids: Vec<_> = book.entries.iter().map(|e| e.id.clone().unwrap()).collect();
        assert_eq!(ids, vec![json!(4), json!(5), json!(6), json!("x")]);
    }

    #[test]
    fn spec_entry_round_trips_exactly() {
        let entry = json!({
            "keys": ["dragon", "wyrm"], "content": "Dragons are rare.", "extensions": {"x": {"y": 1}},
            "enabled": true, "insertion_order": 100, "case_sensitive": false, "use_regex": false,
            "constant": false, "name": "Dragons", "priority": 10, "id": 3, "comment": "lore",
            "selective": true, "secondary_keys": ["fire"], "position": "before_char",
            "some_tool_field": [1, 2]
        });
        let parsed: LorebookEntry = serde_json::from_value(entry.clone()).unwrap();
        assert_eq!(parsed.extra["some_tool_field"], json!([1, 2]));
        assert_eq!(serde_json::to_value(&parsed).unwrap(), entry);
    }

    #[test]
    fn messy_entry_is_normalized() {
        let parsed: LorebookEntry = serde_json::from_value(json!({
            "keys": "dragon", "content": null, "extensions": null, "enabled": "false",
            "insertion_order": 99.6, "priority": "5", "secondary_keys": null
        }))
        .unwrap();
        assert_eq!(parsed.keys, ["dragon"]);
        assert_eq!(parsed.content, "");
        assert!(!parsed.enabled);
        assert_eq!(parsed.insertion_order, 100);
        assert_eq!(parsed.priority, Some(5));
        assert_eq!(parsed.secondary_keys, None);
    }

    #[test]
    fn missing_enabled_defaults_to_true() {
        let parsed: LorebookEntry = serde_json::from_value(json!({"keys": ["a"], "content": "b"})).unwrap();
        assert!(parsed.enabled);
    }

    #[test]
    fn standalone_files() {
        let wrapped =
            br#"{"spec":"lorebook_v3","data":{"name":"World","entries":[{"keys":["a"],"content":"b"}]}}"#;
        let book = parse_lorebook_file(wrapped).unwrap();
        assert_eq!(book.name.as_deref(), Some("World"));
        assert_eq!(parse_lorebook_file(&to_lorebook_file(&book)).unwrap(), book);

        let bare = br#"{"entries":[{"keys":["a"],"content":"b"}]}"#;
        assert_eq!(parse_lorebook_file(bare).unwrap().entries.len(), 1);

        let st = br#"{"entries":{"0":{"uid":0,"key":["a"],"content":"b"}}}"#;
        assert_eq!(parse_lorebook_file(st).unwrap().entries[0].keys, ["a"]);
        assert!(matches!(parse_lorebook_file(b"{}"), Err(LorebookFileError::NotALorebook)));
    }
}
