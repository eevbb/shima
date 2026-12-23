//! REST calls to the shima server. Errors are user-facing strings.

use std::fmt::Write as _;

use gloo_net::http::{Request, Response};
use serde::Serialize;
use serde::de::DeserializeOwned;
use shima_core::lorebook::Lorebook;
use shima_protocol::UserInfo;
use shima_protocol::auth::{ApiError, AuthStatus, Credentials};
use shima_protocol::characters::{
    CharacterDefaults, CharacterDetail, CharacterFields, CharacterRenamed, CharacterSummary, RenameCharacter,
    UseAvatar,
};
use shima_protocol::chat::{Attachment, BranchChat, ChatSummary, NewChat, NextReply};
use shima_protocol::connections::{
    ConnectionInfo, ConnectionInput, KeyInfo, KeyInput, ModelInfo, ProbeModels, TestResult,
};
use shima_protocol::import::{ImportPlan, ImportProgress, ImportStarted};
use shima_protocol::layouts::Layout;
use shima_protocol::lorebooks::LorebookSummary;
use shima_protocol::presets::{AssembledPrompt, Preset, PromptPreview, TokenCounts, TokensRequest};
use shima_protocol::regexes::{ChatRegexes, RegexScript, RegexUse};
use shima_protocol::settings::{Persona, UserSettings};
use shima_protocol::themes::Theme;
use uuid::Uuid;

async fn decode<T: DeserializeOwned>(resp: Response) -> Result<T, String> {
    if resp.ok() {
        resp.json().await.map_err(|e| format!("unexpected response: {e}"))
    } else {
        let status = resp.status();
        Err(resp
            .json::<ApiError>()
            .await
            .map_or_else(|_| format!("server error (HTTP {status})"), |e| e.error))
    }
}

#[allow(clippy::needless_pass_by_value)] // shaped for `map_err`
fn network_error(e: gloo_net::Error) -> String {
    format!("couldn't reach the shima server: {e}")
}

async fn get_json<T: DeserializeOwned>(url: &str) -> Result<T, String> {
    decode(Request::get(url).send().await.map_err(network_error)?).await
}

async fn post_json<B: Serialize, T: DeserializeOwned>(url: &str, body: &B) -> Result<T, String> {
    let req = Request::post(url).json(body).map_err(|e| e.to_string())?;
    decode(req.send().await.map_err(network_error)?).await
}

async fn put_json<B: Serialize, T: DeserializeOwned>(url: &str, body: &B) -> Result<T, String> {
    let req = Request::put(url).json(body).map_err(|e| e.to_string())?;
    decode(req.send().await.map_err(network_error)?).await
}

/// A value and its version on the server (its `ETag`), for saving edits of
/// it (see `autosave`).
#[derive(Debug, Clone)]
pub struct Versioned<T> {
    pub value: T,
    pub version: Option<String>,
}

/// Why a versioned save didn't apply.
#[derive(Debug, Clone)]
pub enum SaveError<T> {
    /// It was edited from an older version; this is the current one.
    Conflict(Box<Versioned<T>>),
    Failed(String),
}

fn version_of(resp: &Response) -> Option<String> {
    resp.headers().get("etag")
}

async fn get_versioned<T: DeserializeOwned>(url: &str) -> Result<Versioned<T>, String> {
    let resp = Request::get(url).send().await.map_err(network_error)?;
    let version = version_of(&resp);
    Ok(Versioned { value: decode(resp).await?, version })
}

/// Save `body`, edited from `version`. The answer is `R`; a conflict sends
/// the current `B`.
async fn put_versioned<B: Serialize + DeserializeOwned, R: DeserializeOwned>(
    url: &str,
    body: &B,
    version: Option<&str>,
) -> Result<Versioned<R>, SaveError<B>> {
    let mut req = Request::put(url);
    if let Some(v) = version {
        req = req.header("if-match", v);
    }
    let req = req.json(body).map_err(|e| SaveError::Failed(e.to_string()))?;
    let resp = req.send().await.map_err(|e| SaveError::Failed(network_error(e)))?;
    let version = version_of(&resp);
    if resp.status() == 409 {
        let value = decode(resp).await.map_err(SaveError::Failed)?;
        return Err(SaveError::Conflict(Box::new(Versioned { value, version })));
    }
    Ok(Versioned { value: decode(resp).await.map_err(SaveError::Failed)?, version })
}

/// Change something versioned with `change`, from its current version:
/// if it changes on the server meanwhile, `change` is made again to the new
/// version. For small changes (a switch, a choice) made outside an editor.
async fn update_versioned<T: Serialize + DeserializeOwned>(
    url: &str,
    change: impl Fn(&mut T),
) -> Result<T, String> {
    let Versioned { mut value, mut version } = get_versioned::<T>(url).await?;
    for _ in 0..5 {
        change(&mut value);
        match put_versioned::<T, T>(url, &value, version.as_deref()).await {
            Ok(saved) => return Ok(saved.value),
            Err(SaveError::Conflict(current)) => (value, version) = (current.value, current.version),
            Err(SaveError::Failed(e)) => return Err(e),
        }
    }
    Err("it keeps changing elsewhere; try again".into())
}

/// For calls whose success has no body (or one we don't need).
async fn expect_ok(resp: Response) -> Result<(), String> {
    if resp.ok() { Ok(()) } else { decode::<()>(resp).await }
}

async fn delete(url: &str) -> Result<(), String> {
    expect_ok(Request::delete(url).send().await.map_err(network_error)?).await
}

/// Upload a file (or other blob) as the raw request body.
async fn post_blob<T: DeserializeOwned>(
    url: &str,
    blob: &web_sys::Blob,
    content_type: &str,
) -> Result<T, String> {
    let req = Request::post(url)
        .header("content-type", content_type)
        .body(blob.clone())
        .map_err(|e| e.to_string())?;
    decode(req.send().await.map_err(network_error)?).await
}

async fn put_blob<T: DeserializeOwned>(url: &str, blob: &web_sys::Blob) -> Result<T, String> {
    let req = Request::put(url)
        .header("content-type", "application/octet-stream")
        .body(blob.clone())
        .map_err(|e| e.to_string())?;
    decode(req.send().await.map_err(network_error)?).await
}

/// Upload a file to attach to one of a chat's messages.
pub async fn upload_chat_file(chat: Uuid, file: &web_sys::File) -> Result<Attachment, String> {
    let url = format!("/api/chats/{chat}/files?name={}", encode_query(&file.name()));
    post_blob(&url, file, "application/octet-stream").await
}

/// Where an attached file is: shown, or downloaded under its name.
pub fn chat_file_url(chat: Uuid, file: &Attachment) -> String {
    format!("/api/chats/{chat}/files/{}?name={}", file.id, encode_query(&file.name))
}

/// A picture among a chat's files (one its cast has instead of their own).
pub fn chat_picture_url(chat: Uuid, file: &str) -> String {
    format!("/api/chats/{chat}/files/{file}")
}

/// A file's text, if it is text.
pub async fn get_text(url: &str) -> Result<String, String> {
    let resp = Request::get(url).send().await.map_err(network_error)?;
    if !resp.ok() {
        return Err(format!("server error (HTTP {})", resp.status()));
    }
    let bytes = resp.binary().await.map_err(network_error)?;
    String::from_utf8(bytes).map_err(|_| "This file isn't text.".to_owned())
}

fn encode_query(value: &str) -> String {
    js_sys::encode_uri_component(value).into()
}

pub async fn start_st_import() -> Result<ImportStarted, String> {
    post_json("/api/import/sillytavern", &()).await
}

/// Send one of the folder's files, by its path in the folder.
pub async fn send_st_import_file(id: Uuid, path: &str, file: &web_sys::File) -> Result<(), String> {
    let url = format!("/api/import/sillytavern/{id}/files?path={}", encode_query(path));
    let req = Request::put(&url)
        .header("content-type", "application/octet-stream")
        .body(web_sys::Blob::from(file.clone()))
        .map_err(|e| e.to_string())?;
    expect_ok(req.send().await.map_err(network_error)?).await
}

/// The folder's files that its chats' messages have attached: those to send.
pub async fn st_import_wanted(id: Uuid) -> Result<Vec<String>, String> {
    get_json(&format!("/api/import/sillytavern/{id}/wanted")).await
}

pub async fn plan_st_import(id: Uuid) -> Result<ImportPlan, String> {
    post_json(&format!("/api/import/sillytavern/{id}/plan"), &()).await
}

pub async fn run_st_import(id: Uuid) -> Result<ImportProgress, String> {
    post_json(&format!("/api/import/sillytavern/{id}/run"), &()).await
}

pub async fn st_import_progress(id: Uuid) -> Result<ImportProgress, String> {
    get_json(&format!("/api/import/sillytavern/{id}")).await
}

pub async fn cancel_st_import(id: Uuid) -> Result<(), String> {
    delete(&format!("/api/import/sillytavern/{id}")).await
}

pub async fn auth_status() -> Result<AuthStatus, String> {
    get_json("/api/auth/status").await
}

pub async fn setup(creds: Credentials) -> Result<UserInfo, String> {
    post_json("/api/auth/setup", &creds).await
}

pub async fn login(creds: Credentials) -> Result<UserInfo, String> {
    post_json("/api/auth/login", &creds).await
}

pub async fn logout() -> Result<(), String> {
    expect_ok(Request::post("/api/auth/logout").send().await.map_err(network_error)?).await
}

pub async fn list_connections() -> Result<Vec<ConnectionInfo>, String> {
    get_json("/api/connections").await
}

pub async fn create_connection(input: &ConnectionInput) -> Result<ConnectionInfo, String> {
    post_json("/api/connections", input).await
}

pub async fn update_connection(id: Uuid, input: &ConnectionInput) -> Result<ConnectionInfo, String> {
    put_json(&format!("/api/connections/{id}"), input).await
}

pub async fn delete_connection(id: Uuid) -> Result<(), String> {
    delete(&format!("/api/connections/{id}")).await
}

pub async fn list_logs() -> Result<Vec<shima_protocol::logs::LogSummary>, String> {
    get_json("/api/logs").await
}

pub async fn log(id: Uuid) -> Result<shima_protocol::logs::LogEntry, String> {
    get_json(&format!("/api/logs/{id}")).await
}

/// A log's response so far.
pub async fn log_response(id: Uuid) -> Result<shima_protocol::logs::LogResponse, String> {
    get_json(&format!("/api/logs/{id}/response")).await
}

pub async fn clear_logs() -> Result<(), String> {
    delete("/api/logs").await
}

pub async fn list_keys() -> Result<Vec<KeyInfo>, String> {
    get_json("/api/keys").await
}

pub async fn add_key(input: &KeyInput) -> Result<KeyInfo, String> {
    post_json("/api/keys", input).await
}

pub async fn update_key(id: Uuid, input: &KeyInput) -> Result<KeyInfo, String> {
    put_json(&format!("/api/keys/{id}"), input).await
}

pub async fn delete_key(id: Uuid) -> Result<(), String> {
    delete(&format!("/api/keys/{id}")).await
}

/// The models a saved connection's provider lists (the server keeps the
/// list it fetched first).
pub async fn connection_models(id: Uuid) -> Result<Vec<ModelInfo>, String> {
    let req = Request::post(&format!("/api/connections/{id}/models"));
    decode(req.send().await.map_err(network_error)?).await
}

/// Switch a connection's model (nothing else about it changes).
pub async fn set_connection_model(id: Uuid, model: &str) -> Result<ConnectionInfo, String> {
    put_json(&format!("/api/connections/{id}/model"), &model).await
}

/// What a chat's next reply will be written with.
pub async fn next_reply(chat: Uuid) -> Result<NextReply, String> {
    get_json(&format!("/api/chats/{chat}/next-reply")).await
}

pub async fn probe_models(probe: &ProbeModels) -> Result<Vec<ModelInfo>, String> {
    post_json("/api/connections/probe-models", probe).await
}

pub async fn test_connection(id: Uuid) -> Result<TestResult, String> {
    post_json(&format!("/api/connections/{id}/test"), &()).await
}

/// Try a connection's settings before they're saved.
pub async fn test_unsaved_connection(input: &ConnectionInput) -> Result<TestResult, String> {
    post_json("/api/connections/probe-test", input).await
}

pub async fn list_characters() -> Result<Vec<CharacterSummary>, String> {
    get_json("/api/characters").await
}

pub async fn character(id: Uuid) -> Result<CharacterDetail, String> {
    get_json(&format!("/api/characters/{id}")).await
}

/// The character, versioned by its editable fields.
pub async fn character_versioned(id: Uuid) -> Result<Versioned<CharacterDetail>, String> {
    get_versioned(&format!("/api/characters/{id}")).await
}

pub async fn create_character(fields: &CharacterFields) -> Result<CharacterDetail, String> {
    post_json("/api/characters", fields).await
}

pub async fn update_character(
    id: Uuid,
    fields: &CharacterFields,
    version: Option<&str>,
) -> Result<Versioned<CharacterDetail>, SaveError<CharacterFields>> {
    put_versioned(&format!("/api/characters/{id}"), fields, version).await
}

pub async fn rename_character(id: Uuid, req: &RenameCharacter) -> Result<CharacterRenamed, String> {
    post_json(&format!("/api/characters/{id}/rename"), req).await
}

pub async fn delete_character(id: Uuid) -> Result<(), String> {
    delete(&format!("/api/characters/{id}")).await
}

pub async fn import_character(file: &web_sys::File) -> Result<CharacterDetail, String> {
    let url = format!("/api/characters/import?filename={}", encode_query(&file.name()));
    post_blob(&url, file, "application/octet-stream").await
}

pub async fn set_avatar(id: Uuid, file: &web_sys::File) -> Result<CharacterDetail, String> {
    put_blob(&format!("/api/characters/{id}/avatar"), file).await
}

/// Go back to an avatar the character had (or to none).
pub async fn use_avatar(id: Uuid, avatar_id: Option<String>) -> Result<CharacterDetail, String> {
    put_json(&format!("/api/characters/{id}/avatar/use"), &UseAvatar { avatar_id }).await
}

pub fn avatar_url(id: Uuid, version: u64) -> String {
    format!("/api/characters/{id}/avatar?v={version}")
}

pub fn export_url(id: Uuid, format: &str) -> String {
    format!("/api/characters/{id}/export?format={format}")
}

pub async fn list_chats() -> Result<Vec<ChatSummary>, String> {
    get_json("/api/chats").await
}

/// Import a SillyTavern chat, for `character` or the character it names.
pub async fn import_chat(file: &web_sys::File, character: Option<Uuid>) -> Result<ChatSummary, String> {
    let mut url = format!("/api/chats/import?filename={}", encode_query(&file.name()));
    if let Some(id) = character {
        let _ = write!(url, "&character_id={id}");
    }
    post_blob(&url, file, "application/octet-stream").await
}

pub async fn set_character_defaults(
    id: Uuid,
    defaults: &CharacterDefaults,
) -> Result<CharacterDetail, String> {
    put_json(&format!("/api/characters/{id}/defaults"), defaults).await
}

pub async fn create_chat(new: &NewChat) -> Result<ChatSummary, String> {
    post_json("/api/chats", new).await
}

pub async fn branch_chat(id: Uuid, branch: &BranchChat) -> Result<ChatSummary, String> {
    post_json(&format!("/api/chats/{id}/branch"), branch).await
}

pub async fn delete_chat(id: Uuid) -> Result<(), String> {
    delete(&format!("/api/chats/{id}")).await
}

/// When the user's things were last used (recent.rs).
pub async fn usage() -> Result<shima_protocol::usage::LastUsed, String> {
    get_json("/api/usage").await
}

pub async fn settings() -> Result<UserSettings, String> {
    get_json("/api/settings").await
}

pub async fn settings_versioned() -> Result<Versioned<UserSettings>, String> {
    get_versioned("/api/settings").await
}

pub async fn save_settings(
    settings: &UserSettings,
    version: Option<&str>,
) -> Result<Versioned<UserSettings>, SaveError<UserSettings>> {
    put_versioned("/api/settings", settings, version).await
}

/// Change one thing in the settings (see `update_versioned`).
pub async fn update_settings(change: impl Fn(&mut UserSettings)) -> Result<UserSettings, String> {
    update_versioned("/api/settings", change).await
}

pub async fn set_persona_avatar(id: Uuid, file: &web_sys::File) -> Result<UserSettings, String> {
    put_blob(&format!("/api/personas/{id}/avatar"), file).await
}

pub async fn delete_persona_avatar(id: Uuid) -> Result<UserSettings, String> {
    decode(Request::delete(&format!("/api/personas/{id}/avatar")).send().await.map_err(network_error)?).await
}

/// `None` if the persona has no picture.
pub fn persona_avatar_url(p: &Persona) -> Option<String> {
    (p.avatar != 0).then(|| format!("/api/personas/{}/avatar?v={}", p.id, p.avatar))
}

pub async fn list_presets() -> Result<Vec<Preset>, String> {
    get_json("/api/presets").await
}

pub async fn preset(id: Uuid) -> Result<Versioned<Preset>, String> {
    get_versioned(&format!("/api/presets/{id}")).await
}

pub async fn create_preset(preset: &Preset) -> Result<Preset, String> {
    post_json("/api/presets", preset).await
}

/// Import a preset file: one exported from shima, or a SillyTavern Chat
/// Completion preset.
pub async fn import_preset(file: &web_sys::File) -> Result<Preset, String> {
    let url = format!("/api/presets/import?filename={}", encode_query(&file.name()));
    post_blob(&url, file, "application/json").await
}

pub async fn update_preset(
    id: Uuid,
    preset: &Preset,
    version: Option<&str>,
) -> Result<Versioned<Preset>, SaveError<Preset>> {
    put_versioned(&format!("/api/presets/{id}"), preset, version).await
}

pub async fn delete_preset(id: Uuid) -> Result<(), String> {
    delete(&format!("/api/presets/{id}")).await
}

pub fn preset_export_url(id: Uuid) -> String {
    format!("/api/presets/{id}/export")
}

pub async fn list_regexes() -> Result<Vec<RegexScript>, String> {
    get_json("/api/regexes").await
}

pub async fn regex(id: Uuid) -> Result<Versioned<RegexScript>, String> {
    get_versioned(&format!("/api/regexes/{id}")).await
}

pub async fn create_regex(script: &RegexScript) -> Result<RegexScript, String> {
    post_json("/api/regexes", script).await
}

/// Import regex scripts: SillyTavern's (one, or a list) or shima's own.
pub async fn import_regexes(file: &web_sys::File) -> Result<Vec<RegexScript>, String> {
    post_blob("/api/regexes/import", file, "application/json").await
}

pub async fn update_regex(
    id: Uuid,
    script: &RegexScript,
    version: Option<&str>,
) -> Result<Versioned<RegexScript>, SaveError<RegexScript>> {
    put_versioned(&format!("/api/regexes/{id}"), script, version).await
}

pub async fn delete_regex(id: Uuid) -> Result<(), String> {
    delete(&format!("/api/regexes/{id}")).await
}

pub fn regex_export_url(id: Uuid) -> String {
    format!("/api/regexes/{id}/export")
}

pub const REGEXES_EXPORT_URL: &str = "/api/regexes/export";

/// What `/api/themes` and `/api/layouts` keep: the same calls work for
/// both.
pub trait Library: Clone + Serialize + DeserializeOwned + 'static {
    const API: &'static str;
}

impl Library for Theme {
    const API: &'static str = "/api/themes";
}

impl Library for Layout {
    const API: &'static str = "/api/layouts";
}

pub async fn list_of<T: Library>() -> Result<Vec<T>, String> {
    get_json(T::API).await
}

pub async fn one_of<T: Library>(id: Uuid) -> Result<Versioned<T>, String> {
    get_versioned(&format!("{}/{id}", T::API)).await
}

pub async fn create_in<T: Library>(item: &T) -> Result<T, String> {
    post_json(T::API, item).await
}

pub async fn update_in<T: Library>(
    id: Uuid,
    item: &T,
    version: Option<&str>,
) -> Result<Versioned<T>, SaveError<T>> {
    put_versioned(&format!("{}/{id}", T::API), item, version).await
}

/// A copy named `name` (with a theme's picture).
pub async fn copy_in<T: Library>(id: Uuid, name: &str) -> Result<T, String> {
    post_json(&format!("{}/{id}/copy", T::API), &serde_json::json!({ "name": name })).await
}

/// The built-in one `id` again: with its id if that's free, else as a copy.
pub async fn restore_in<T: Library>(id: Uuid) -> Result<T, String> {
    post_json(&format!("{}/built-in/{id}", T::API), &serde_json::json!({})).await
}

pub async fn delete_in<T: Library>(id: Uuid) -> Result<(), String> {
    delete(&format!("{}/{id}", T::API)).await
}

pub async fn set_character_regexes(id: Uuid, uses: &[RegexUse]) -> Result<CharacterDetail, String> {
    put_json(&format!("/api/characters/{id}/regexes"), &uses).await
}

/// The scripts that change how a chat's messages are shown.
pub async fn chat_regexes(id: Uuid) -> Result<ChatRegexes, String> {
    get_json(&format!("/api/chats/{id}/regexes")).await
}

pub async fn chat_tokens(id: Uuid) -> Result<shima_protocol::presets::MessageTokens, String> {
    get_json(&format!("/api/chats/{id}/tokens")).await
}

pub async fn list_lorebooks() -> Result<Vec<LorebookSummary>, String> {
    get_json("/api/lorebooks").await
}

pub async fn lorebook(id: Uuid) -> Result<Versioned<Lorebook>, String> {
    get_versioned(&format!("/api/lorebooks/{id}")).await
}

pub async fn create_lorebook(book: &Lorebook) -> Result<LorebookSummary, String> {
    post_json("/api/lorebooks", book).await
}

pub async fn import_lorebook(file: &web_sys::File) -> Result<LorebookSummary, String> {
    let url = format!("/api/lorebooks/import?filename={}", encode_query(&file.name()));
    post_blob(&url, file, "application/json").await
}

/// A lorebook file as a character's embedded lorebook.
pub async fn import_character_lorebook(id: Uuid, file: &web_sys::File) -> Result<Option<Lorebook>, String> {
    post_blob(&format!("/api/characters/{id}/lorebook/import"), file, "application/json").await
}

pub async fn update_lorebook(
    id: Uuid,
    book: &Lorebook,
    version: Option<&str>,
) -> Result<Versioned<Lorebook>, SaveError<Lorebook>> {
    put_versioned(&format!("/api/lorebooks/{id}"), book, version).await
}

pub async fn delete_lorebook(id: Uuid) -> Result<(), String> {
    delete(&format!("/api/lorebooks/{id}")).await
}

pub fn lorebook_export_url(id: Uuid) -> String {
    format!("/api/lorebooks/{id}/export")
}

pub fn character_lorebook_export_url(id: Uuid) -> String {
    format!("/api/characters/{id}/lorebook/export")
}

/// A character's embedded lorebook (`None` if the card has none).
pub async fn character_lorebook(id: Uuid) -> Result<Versioned<Option<Lorebook>>, String> {
    get_versioned(&format!("/api/characters/{id}/lorebook")).await
}

pub async fn set_character_lorebook(
    id: Uuid,
    book: Option<&Lorebook>,
    version: Option<&str>,
) -> Result<Versioned<Option<Lorebook>>, SaveError<Option<Lorebook>>> {
    put_versioned(&format!("/api/characters/{id}/lorebook"), &book.cloned(), version).await
}

pub async fn set_character_lorebooks(id: Uuid, ids: &[Uuid]) -> Result<CharacterDetail, String> {
    put_json(&format!("/api/characters/{id}/lorebooks"), &ids).await
}

/// Token counts with the user's tokenizer.
pub async fn count_tokens(request: &TokensRequest) -> Result<TokenCounts, String> {
    post_json("/api/tokens", request).await
}

pub async fn preview_prompt(chat_id: Uuid, preset: Option<Preset>) -> Result<AssembledPrompt, String> {
    post_json(&format!("/api/chats/{chat_id}/prompt"), &PromptPreview { preset }).await
}
