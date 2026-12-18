//! Character cards: Character Card V1, V2 and V3, as JSON, PNG or CHARX.
//!
//! Every card is normalized to the V3 data model ([`CharacterCard`]) on
//! import. Unknown fields are kept (`extra`) and written back on export, so
//! a spec-valid card survives import → export without losing anything.

pub mod charx;
pub mod png;

use std::borrow::Cow;

use base64::Engine as _;
use base64::engine::{DecodePaddingMode, GeneralPurpose, GeneralPurposeConfig};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::lenient;
use crate::lorebook::{Lorebook, parse_content};

pub const SPEC_V2: &str = "chara_card_v2";
pub const SPEC_V3: &str = "chara_card_v3";

/// PNG text chunk keywords.
pub const CHUNK_V2: &str = "chara";
pub const CHUNK_V3: &str = "ccv3";
/// PNG-embedded assets live in `chara-ext-asset_:{path}`, referenced as `__asset:{path}`.
pub const CHUNK_ASSET_PREFIX: &str = "chara-ext-asset_:";
pub const URI_PNG_ASSET: &str = "__asset:";
/// CHARX assets. (Sic: the spec spells it `embeded`.)
pub const URI_EMBEDDED: &str = "embeded://";
pub const URI_DEFAULT: &str = "ccdefault:";

/// A character, in the V3 data model.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CharacterCard {
    pub data: CardData,
    /// Unknown top-level fields (besides `spec`, `spec_version`, `data`).
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CardData {
    #[serde(default, deserialize_with = "lenient::string")]
    pub name: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub description: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub personality: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub scenario: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub first_mes: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub mes_example: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub creator_notes: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub system_prompt: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub post_history_instructions: String,
    #[serde(default, deserialize_with = "lenient::string_list")]
    pub alternate_greetings: Vec<String>,
    #[serde(default, deserialize_with = "opt_book", skip_serializing_if = "Option::is_none")]
    pub character_book: Option<Lorebook>,
    #[serde(default, deserialize_with = "lenient::string_list")]
    pub tags: Vec<String>,
    #[serde(default, deserialize_with = "lenient::string")]
    pub creator: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub character_version: String,
    #[serde(default, deserialize_with = "lenient::map")]
    pub extensions: Map<String, Value>,

    // ---- V3 additions ----
    /// `None` means the spec default: the card image as the main icon.
    #[serde(default, deserialize_with = "lenient::opt_vec_of", skip_serializing_if = "Option::is_none")]
    pub assets: Option<Vec<Asset>>,
    #[serde(default, deserialize_with = "lenient::opt_string", skip_serializing_if = "Option::is_none")]
    pub nickname: Option<String>,
    /// ISO 639-1 language code → notes.
    #[serde(default, deserialize_with = "lenient::opt_map", skip_serializing_if = "Option::is_none")]
    pub creator_notes_multilingual: Option<Map<String, Value>>,
    #[serde(default, deserialize_with = "lenient::opt_string_list", skip_serializing_if = "Option::is_none")]
    pub source: Option<Vec<String>>,
    #[serde(default, deserialize_with = "lenient::string_list")]
    pub group_only_greetings: Vec<String>,
    /// Unix seconds (UTC); 0 means unknown.
    #[serde(default, deserialize_with = "lenient::opt_int", skip_serializing_if = "Option::is_none")]
    pub creation_date: Option<i64>,
    #[serde(default, deserialize_with = "lenient::opt_int", skip_serializing_if = "Option::is_none")]
    pub modification_date: Option<i64>,

    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// Fields that exist only in V3 `data`; dropped when writing V2.
const V3_ONLY_FIELDS: &[&str] = &[
    "assets",
    "nickname",
    "creator_notes_multilingual",
    "source",
    "group_only_greetings",
    "creation_date",
    "modification_date",
];

/// Top-level V1 duplicates that SillyTavern writes next to `data`. They're
/// stale copies once the card is edited, so they're dropped on import.
const V1_TOP_LEVEL_FIELDS: &[&str] = &[
    "name",
    "description",
    "personality",
    "scenario",
    "first_mes",
    "mes_example",
    "creatorcomment",
    "avatar",
    "chat",
    "talkativeness",
    "fav",
    "tags",
    "create_date",
];

fn opt_book<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Lorebook>, D::Error> {
    match Value::deserialize(d)? {
        v @ Value::Object(_) => serde_json::from_value(v).map(Some).map_err(serde::de::Error::custom),
        _ => Ok(None),
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Asset {
    /// `icon`, `background`, `user_icon`, `emotion`, `other`, or custom `x_...`.
    #[serde(rename = "type", default, deserialize_with = "lenient::string")]
    pub kind: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub uri: String,
    #[serde(default, deserialize_with = "lenient::string")]
    pub name: String,
    /// Lowercase extension without the dot, or `unknown`.
    #[serde(default, deserialize_with = "lenient::string")]
    pub ext: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Asset {
    pub fn default_icon() -> Self {
        Self {
            kind: "icon".into(),
            uri: URI_DEFAULT.into(),
            name: "main".into(),
            ext: "png".into(),
            extra: Map::new(),
        }
    }
}

impl CharacterCard {
    /// The name `{{char}}` resolves to: the nickname if set, else the name.
    pub fn display_name(&self) -> &str {
        match self.data.nickname.as_deref() {
            Some(nick) if !nick.trim().is_empty() => nick,
            _ => &self.data.name,
        }
    }

    /// The card's assets, applying the spec default when none are listed.
    pub fn assets(&self) -> Cow<'_, [Asset]> {
        match &self.data.assets {
            Some(assets) => Cow::Borrowed(assets),
            None => Cow::Owned(vec![Asset::default_icon()]),
        }
    }

    /// The main icon: the `icon` named `main`, else the first icon.
    pub fn main_icon(&self) -> Option<Asset> {
        let assets = self.assets();
        let icons = || assets.iter().filter(|a| a.kind == "icon");
        icons().find(|a| a.name == "main").or_else(|| icons().next()).cloned()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SpecVersion {
    V1,
    V2,
    V3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Container {
    Json,
    Png,
    Charx,
}

/// The result of importing a card file.
#[derive(Debug, Clone)]
pub struct ImportedCard {
    pub card: CharacterCard,
    /// The spec version the file was written in.
    pub spec: SpecVersion,
    pub container: Container,
    /// For PNG cards: the PNG itself (what `ccdefault:` icons point to).
    pub image: Option<Vec<u8>>,
    /// Embedded files keyed by the URI that references them:
    /// `embeded://path` (CHARX) or `__asset:path` (PNG). CHARX files that no
    /// asset references (e.g. app-specific data) are included too, so they
    /// can be written back on export.
    pub files: Vec<(String, Vec<u8>)>,
}

impl ImportedCard {
    /// Bytes for an asset, if they're inside the imported file.
    /// `http(s)` assets aren't fetched here; `data:` URIs are decoded.
    pub fn asset_bytes(&self, asset: &Asset) -> Option<Cow<'_, [u8]>> {
        if asset.uri == URI_DEFAULT {
            return (asset.kind == "icon").then(|| self.image.as_deref().map(Cow::Borrowed)).flatten();
        }
        if let Some(data) = asset.uri.strip_prefix("data:") {
            let (_, payload) = data.split_once(";base64,")?;
            return decode_base64(payload).map(Cow::Owned);
        }
        self.files.iter().find(|(uri, _)| *uri == asset.uri).map(|(_, b)| Cow::Borrowed(b.as_slice()))
    }

    /// The character's avatar image: the main icon, or the PNG itself.
    pub fn avatar(&self) -> Option<Cow<'_, [u8]>> {
        self.card
            .main_icon()
            .and_then(|icon| self.asset_bytes(&icon))
            .or_else(|| self.image.as_deref().map(Cow::Borrowed))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CardError {
    #[error(transparent)]
    Png(#[from] png::PngError),
    #[error(transparent)]
    Charx(#[from] charx::CharxError),
    #[error("this PNG has no character data in it")]
    NoCardInPng,
    #[error("the character data isn't valid base64")]
    Base64,
    #[error("the character data isn't valid JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("this doesn't look like a character card")]
    NotACard,
}

const LENIENT_BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

fn decode_base64(text: &str) -> Option<Vec<u8>> {
    let cleaned: String = text.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    LENIENT_BASE64.decode(cleaned.as_bytes()).ok()
}

fn encode_base64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// Decode a PNG text payload: base64 JSON (normal) or raw JSON (some old tools).
fn decode_payload(text: &str) -> Result<Value, CardError> {
    let trimmed = text.trim();
    if trimmed.starts_with('{') {
        return Ok(serde_json::from_str(trimmed)?);
    }
    let bytes = decode_base64(trimmed).ok_or(CardError::Base64)?;
    Ok(serde_json::from_slice(&bytes)?)
}

/// Import a card from file bytes, detecting the format.
pub fn import(bytes: &[u8]) -> Result<ImportedCard, CardError> {
    if png::is_png(bytes) {
        import_png(bytes)
    } else if charx::is_zip(bytes) {
        import_charx(bytes)
    } else {
        let value: Value = serde_json::from_slice(strip_bom(bytes))?;
        let (card, spec) = from_value(value)?;
        Ok(ImportedCard { card, spec, container: Container::Json, image: None, files: Vec::new() })
    }
}

fn strip_bom(bytes: &[u8]) -> &[u8] {
    bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes)
}

/// The JSON in a PNG card's chunk, before it's read as a card: what an
/// app wrote besides the card's fields. Older specs' chunk first, where
/// SillyTavern keeps its own fields.
pub fn png_payload(bytes: &[u8]) -> Option<Value> {
    let texts = png::text_chunks(bytes).ok()?;
    let find = |key: &str| texts.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str());
    decode_payload(find(CHUNK_V2).or_else(|| find(CHUNK_V3))?).ok()
}

fn import_png(bytes: &[u8]) -> Result<ImportedCard, CardError> {
    let texts = png::text_chunks(bytes)?;
    let find = |key: &str| texts.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str());
    // Prefer V3; fall back to V2/V1 in `chara`.
    let payload = find(CHUNK_V3).or_else(|| find(CHUNK_V2)).ok_or(CardError::NoCardInPng)?;
    let (card, spec) = from_value(decode_payload(payload)?)?;
    let files = texts
        .iter()
        .filter_map(|(k, v)| {
            let path = k.strip_prefix(CHUNK_ASSET_PREFIX).or_else(|| k.strip_prefix("chara-ext-asset_"))?;
            Some((format!("{URI_PNG_ASSET}{path}"), decode_base64(v)?))
        })
        .collect();
    Ok(ImportedCard { card, spec, container: Container::Png, image: Some(bytes.to_vec()), files })
}

fn import_charx(bytes: &[u8]) -> Result<ImportedCard, CardError> {
    let contents = charx::read(bytes)?;
    let value: Value = serde_json::from_slice(strip_bom(&contents.card_json))?;
    let (card, spec) = from_value(value)?;
    let files =
        contents.files.into_iter().map(|(path, data)| (format!("{URI_EMBEDDED}{path}"), data)).collect();
    Ok(ImportedCard { card, spec, container: Container::Charx, image: None, files })
}

/// Parse card JSON of any spec version into the V3 model.
pub fn from_value(value: Value) -> Result<(CharacterCard, SpecVersion), CardError> {
    let Value::Object(mut obj) = value else { return Err(CardError::NotACard) };
    let spec = match obj.get("spec").and_then(Value::as_str) {
        Some(SPEC_V3) => Some(SpecVersion::V3),
        Some(SPEC_V2) => Some(SpecVersion::V2),
        // No spec string but a `data` object: a V2 card from a sloppy tool.
        _ if obj.get("data").is_some_and(|d| d.get("name").is_some()) => Some(SpecVersion::V2),
        _ => None,
    };
    if let Some(spec) = spec {
        let data = obj.remove("data").ok_or(CardError::NotACard)?;
        obj.remove("spec");
        obj.remove("spec_version");
        for key in V1_TOP_LEVEL_FIELDS {
            obj.remove(*key);
        }
        let data: CardData = serde_json::from_value(data)?;
        return Ok((CharacterCard { data, extra: obj }, spec));
    }
    from_v1(&obj).map(|card| (card, SpecVersion::V1))
}

/// V1 (`TavernAI`) cards, plus the older Pygmalion/Gradio field names.
fn from_v1(obj: &Map<String, Value>) -> Result<CharacterCard, CardError> {
    let text = |keys: &[&str]| {
        keys.iter().find_map(|k| obj.get(*k).and_then(Value::as_str)).map(str::to_owned).unwrap_or_default()
    };
    let name = text(&["name", "char_name"]);
    if name.is_empty() && !obj.contains_key("description") && !obj.contains_key("char_persona") {
        return Err(CardError::NotACard);
    }
    let data = CardData {
        name,
        description: text(&["description", "char_persona"]),
        personality: text(&["personality"]),
        scenario: text(&["scenario", "world_scenario"]),
        first_mes: text(&["first_mes", "char_greeting"]),
        mes_example: text(&["mes_example", "example_dialogue"]),
        creator_notes: text(&["creatorcomment", "creator_notes"]),
        ..CardData::default()
    };
    Ok(CharacterCard { data, extra: Map::new() })
}

/// The card as a CCv3 JSON value.
pub fn to_v3_value(card: &CharacterCard) -> Value {
    let mut obj = card.extra.clone();
    obj.insert("spec".into(), SPEC_V3.into());
    obj.insert("spec_version".into(), "3.0".into());
    obj.insert("data".into(), serde_json::to_value(&card.data).expect("card serializes"));
    Value::Object(obj)
}

/// The card as a CCv2 JSON value. V3-only fields are dropped, and lorebook
/// entries lose `use_regex` and their `@@decorators` (as the V3 spec asks).
pub fn to_v2_value(card: &CharacterCard) -> Value {
    let mut data = serde_json::to_value(&card.data).expect("card serializes");
    let data_obj = data.as_object_mut().expect("card data is an object");
    for key in V3_ONLY_FIELDS {
        data_obj.remove(*key);
    }
    if let Some(entries) =
        data_obj.get_mut("character_book").and_then(|b| b.get_mut("entries")).and_then(Value::as_array_mut)
    {
        for entry in entries.iter_mut().filter_map(Value::as_object_mut) {
            entry.remove("use_regex");
            if let Some(Value::String(content)) = entry.get_mut("content") {
                let text = parse_content(content).text.to_owned();
                *content = text;
            }
        }
    }
    let mut obj = card.extra.clone();
    obj.insert("spec".into(), SPEC_V2.into());
    obj.insert("spec_version".into(), "2.0".into());
    obj.insert("data".into(), data);
    Value::Object(obj)
}

pub fn to_json_v3(card: &CharacterCard) -> Vec<u8> {
    serde_json::to_vec_pretty(&to_v3_value(card)).expect("card serializes")
}

pub fn to_json_v2(card: &CharacterCard) -> Vec<u8> {
    serde_json::to_vec_pretty(&to_v2_value(card)).expect("card serializes")
}

/// Write the card into a PNG image: a `ccv3` chunk, plus a `chara` V2 chunk
/// for apps that only read V2. Existing card chunks are replaced.
/// `png_assets` are written as `chara-ext-asset_:{path}` chunks, keyed by
/// `path` (referenced from the card as `__asset:{path}`).
pub fn to_png(
    card: &CharacterCard,
    image: &[u8],
    png_assets: &[(&str, &[u8])],
) -> Result<Vec<u8>, CardError> {
    let v3 = encode_base64(&serde_json::to_vec(&to_v3_value(card))?);
    let v2 = encode_base64(&serde_json::to_vec(&to_v2_value(card))?);
    let assets: Vec<(String, String)> = png_assets
        .iter()
        .map(|(path, data)| (format!("{CHUNK_ASSET_PREFIX}{path}"), encode_base64(data)))
        .collect();
    let mut add: Vec<(&str, &str)> = vec![(CHUNK_V2, &v2), (CHUNK_V3, &v3)];
    add.extend(assets.iter().map(|(k, v)| (k.as_str(), v.as_str())));
    let is_card_chunk = |key: &str| {
        key.eq_ignore_ascii_case(CHUNK_V2)
            || key.eq_ignore_ascii_case(CHUNK_V3)
            || key.starts_with("chara-ext-asset_")
    };
    Ok(png::rewrite_text_chunks(image, is_card_chunk, &add)?)
}

/// Write a CHARX archive. `files` are (path in zip, bytes), referenced from
/// the card as `embeded://{path}`.
pub fn to_charx(card: &CharacterCard, files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, CardError> {
    Ok(charx::write(&to_json_v3(card), files)?)
}

#[cfg(test)]
mod tests;
