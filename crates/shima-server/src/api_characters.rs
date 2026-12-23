//! `/api/characters`: the character library.

use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, Query, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Json, Router};
use serde::Deserialize;
use shima_core::lorebook::{Lorebook, parse_lorebook_file};
use shima_protocol::characters::{
    CharacterDefaults, CharacterDetail, CharacterFields, CharacterRenamed, CharacterSummary, ExportFormat,
    RenameCharacter, UseAvatar, card_lorebook_name,
};
use shima_protocol::regexes::RegexUse;
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::characters::{CharacterError, image_type};
use crate::error::{ApiErr, ApiResult};
use crate::state::AppState;
use crate::versions::{IfMatch, etag, tagged, versioned};

const MAX_CARD_BYTES: usize = 128 * 1024 * 1024;
const MAX_AVATAR_BYTES: usize = 32 * 1024 * 1024;

pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/", get(list).post(create))
        .route("/import", post(import).layer(DefaultBodyLimit::max(MAX_CARD_BYTES)))
        .route("/{id}", get(detail).put(update).delete(remove))
        .route("/{id}/avatar", get(avatar).put(set_avatar).layer(DefaultBodyLimit::max(MAX_AVATAR_BYTES)))
        .route("/{id}/avatar/use", put(use_avatar))
        .route("/{id}/export", get(export))
        .route(
            "/{id}/lorebook",
            get(lorebook)
                .put(set_lorebook)
                .layer(DefaultBodyLimit::max(crate::api_lorebooks::MAX_BOOK_BYTES)),
        )
        .route("/{id}/lorebook/export", get(export_lorebook))
        .route(
            "/{id}/lorebook/import",
            post(import_lorebook).layer(DefaultBodyLimit::max(crate::api_lorebooks::MAX_BOOK_BYTES)),
        )
        .route("/{id}/lorebooks", put(set_linked_lorebooks))
        .route("/{id}/regexes", put(set_regexes))
        .route("/{id}/defaults", put(set_defaults))
        .route("/{id}/rename", post(rename))
}

/// Rename the character, and with `in_chats` its messages in the user's
/// chats with it (they keep the name they were written with otherwise).
async fn rename(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(req): Json<RenameCharacter>,
) -> ApiResult<Json<CharacterRenamed>> {
    let name = {
        let _edit = state.edits.lock().await;
        state.characters.rename(id, &req.name).await?
    };
    state.notify(Resource::Characters);
    let chats = if req.in_chats { state.chats.rename_character(&state, &user, id, &name).await? } else { 0 };
    Ok(Json(CharacterRenamed { chats }))
}

/// The embedded lorebook (`null` if the card has none).
async fn lorebook(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    Ok(versioned(&state.characters.lorebook(id).await?))
}

/// The embedded lorebook as a lorebook file.
async fn export_lorebook(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let book = state.characters.lorebook(id).await?.ok_or(CharacterError::NotFound)?;
    let name = state.characters.name(id).await.unwrap_or_default();
    crate::api_lorebooks::download(&book, &card_lorebook_name(&name, book.name.as_deref()))
}

/// A lorebook file (as [`parse_lorebook_file`] reads) as the embedded
/// lorebook, replacing any. What [`export_lorebook`] writes comes back as
/// it was.
async fn import_lorebook(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> ApiResult<Response> {
    let book = parse_lorebook_file(&body).map_err(|e| ApiErr::bad_request(format!("not a lorebook: {e}")))?;
    let _edit = state.edits.lock().await;
    state.characters.set_lorebook(id, Some(book)).await?;
    state.notify(Resource::Characters);
    Ok(versioned(&state.characters.lorebook(id).await?))
}

/// Replace the embedded lorebook; `null` removes it.
async fn set_lorebook(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    if_match: IfMatch,
    Json(book): Json<Option<Lorebook>>,
) -> ApiResult<Response> {
    let _edit = state.edits.lock().await;
    if let Err(conflict) = if_match.check(&state.characters.lorebook(id).await?) {
        return Ok(conflict);
    }
    state.characters.set_lorebook(id, book).await?;
    state.notify(Resource::Characters);
    Ok(versioned(&state.characters.lorebook(id).await?))
}

/// Link standalone lorebooks to the character (replacing the list).
async fn set_linked_lorebooks(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(ids): Json<Vec<Uuid>>,
) -> ApiResult<Json<CharacterDetail>> {
    let old = state.characters.linked_lorebooks(id).await;
    let added: Vec<_> = ids.iter().filter(|b| !old.contains(b)).map(|b| (Used::Lorebook, *b)).collect();
    state.characters.set_linked_lorebooks(id, ids).await?;
    state.notify(Resource::Characters);
    state.used(user.id, added).await;
    Ok(Json(state.characters.detail(id).await?))
}

/// Set the regex scripts the character's chats use (replacing the list).
async fn set_regexes(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(mut scripts): Json<Vec<RegexUse>>,
) -> ApiResult<Json<CharacterDetail>> {
    let known: Vec<Uuid> = state.regexes.list().await.iter().map(|s| s.id).collect();
    crate::regexes::tidy_uses(&mut scripts, |id| known.contains(&id));
    let old = state.characters.regexes(id).await;
    let added = crate::usage::regexes_added(&old, &scripts);
    state.characters.set_regexes(id, scripts).await?;
    state.notify(Resource::Characters);
    state.used(user.id, added).await;
    Ok(Json(state.characters.detail(id).await?))
}

/// Set the persona and preset the character's chats use by default.
async fn set_defaults(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(defaults): Json<CharacterDefaults>,
) -> ApiResult<Json<CharacterDetail>> {
    let settings = state.settings.get(user.id).await;
    if defaults.persona_id.is_some_and(|p| !settings.personas.iter().any(|x| x.id == p)) {
        return Err(ApiErr::bad_request("that persona no longer exists"));
    }
    if let Some(p) = defaults.preset_id
        && state.presets.get(p).await.is_none()
    {
        return Err(ApiErr::bad_request("that preset no longer exists"));
    }
    let old = state.characters.defaults(id).await;
    let chosen = [
        defaults.persona_id.filter(|p| old.persona_id != Some(*p)).map(|p| (Used::Persona, p)),
        defaults.preset_id.filter(|p| old.preset_id != Some(*p)).map(|p| (Used::Preset, p)),
    ];
    state.characters.set_defaults(id, defaults).await?;
    state.notify(Resource::Characters);
    state.used(user.id, chosen.into_iter().flatten()).await;
    Ok(Json(state.characters.detail(id).await?))
}

impl From<CharacterError> for ApiErr {
    fn from(err: CharacterError) -> Self {
        match err {
            CharacterError::Invalid(message) => ApiErr::bad_request(message),
            CharacterError::NotFound => ApiErr::new(StatusCode::NOT_FOUND, "no such character"),
            CharacterError::Io(e) => e.into(),
        }
    }
}

async fn list(AuthUser(_): AuthUser, State(state): State<AppState>) -> Json<Vec<CharacterSummary>> {
    Json(state.characters.list().await)
}

async fn detail(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    let detail = state.characters.detail(id).await?;
    Ok(tagged(&detail, &etag(&detail.fields)))
}

async fn create(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Json(fields): Json<CharacterFields>,
) -> ApiResult<Json<CharacterDetail>> {
    let id = state.characters.create(fields).await?;
    state.notify(Resource::Characters);
    Ok(Json(state.characters.detail(id).await?))
}

#[derive(Deserialize)]
struct ImportQuery {
    filename: Option<String>,
}

/// The body is the card file itself (PNG, CHARX or JSON).
async fn import(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Query(query): Query<ImportQuery>,
    body: Bytes,
) -> ApiResult<Json<CharacterDetail>> {
    let id = state.characters.import(&body, query.filename).await?;
    state.notify(Resource::Characters);
    Ok(Json(state.characters.detail(id).await?))
}

async fn update(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    if_match: IfMatch,
    Json(fields): Json<CharacterFields>,
) -> ApiResult<Response> {
    let _edit = state.edits.lock().await;
    // The version is the editable fields', and a conflict sends those.
    if let Err(conflict) = if_match.check(&state.characters.detail(id).await?.fields) {
        return Ok(conflict);
    }
    state.characters.update(id, fields).await?;
    state.notify(Resource::Characters);
    let detail = state.characters.detail(id).await?;
    Ok(tagged(&detail, &etag(&detail.fields)))
}

async fn remove(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    state.characters.delete(id).await?;
    state.notify(Resource::Characters);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct AvatarQuery {
    /// A version stamp (the character's `updated_at`): with it the image
    /// can be cached for good, since a new avatar gets a new URL.
    v: Option<u64>,
}

async fn avatar(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(query): Query<AvatarQuery>,
) -> ApiResult<Response> {
    let bytes = state.characters.avatar(id).await.ok_or(ApiErr::new(StatusCode::NOT_FOUND, "no avatar"))?;
    let mime = image_type(&bytes).map_or("application/octet-stream", |(mime, _)| mime);
    let cache = if query.v.is_some() { "private, max-age=31536000, immutable" } else { "no-cache" };
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(mime)),
            (header::CACHE_CONTROL, HeaderValue::from_static(cache)),
            (header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff")),
        ],
        bytes,
    )
        .into_response())
}

async fn set_avatar(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    body: Bytes,
) -> ApiResult<Json<CharacterDetail>> {
    state.characters.set_avatar(id, body.to_vec()).await?;
    state.notify(Resource::Characters);
    Ok(Json(state.characters.detail(id).await?))
}

/// Go back to an avatar it had, or to none (an editor's Revert).
async fn use_avatar(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(choice): Json<UseAvatar>,
) -> ApiResult<Json<CharacterDetail>> {
    state.characters.use_avatar(id, choice.avatar_id.as_deref()).await?;
    state.notify(Resource::Characters);
    Ok(Json(state.characters.detail(id).await?))
}

#[derive(Deserialize)]
struct ExportQuery {
    format: ExportFormat,
}

async fn export(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Query(query): Query<ExportQuery>,
) -> ApiResult<Response> {
    let out = state.characters.export(id, query.format).await?;
    // File names are already restricted to safe characters, but may be non-ASCII.
    let ascii: String = out.file_name.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
    let encoded: String = out
        .file_name
        .bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-_.".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect();
    let disposition = format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}");
    Ok((
        [
            (header::CONTENT_TYPE, HeaderValue::from_static(out.content_type)),
            (header::CONTENT_DISPOSITION, HeaderValue::from_str(&disposition).map_err(anyhow::Error::from)?),
        ],
        out.bytes,
    )
        .into_response())
}
