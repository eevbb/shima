//! The routes every [`Library`](crate::library::Library) has: `/api/themes`
//! and `/api/layouts`.

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use uuid::Uuid;

use crate::auth::AuthUser;
use crate::error::{ApiErr, ApiResult};
use crate::library::{Item, LibraryError};
use crate::state::AppState;
use crate::versions::{IfMatch, versioned};

pub fn routes<T: Item>() -> Router<AppState> {
    Router::new()
        .route("/", get(list::<T>).post(create::<T>))
        .route("/{id}", get(get_one::<T>).put(update::<T>).delete(remove::<T>))
        .route("/{id}/copy", post(copy::<T>))
        .route("/built-in/{id}", post(restore::<T>))
}

impl From<LibraryError> for ApiErr {
    fn from(err: LibraryError) -> Self {
        match err {
            LibraryError::Invalid(message) => ApiErr::bad_request(message),
            LibraryError::NotFound(what) => ApiErr::new(StatusCode::NOT_FOUND, format!("no such {what}")),
            LibraryError::Io(e) => e.into(),
        }
    }
}

async fn list<T: Item>(AuthUser(_): AuthUser, State(state): State<AppState>) -> Json<Vec<T>> {
    Json(T::library(&state).list().await)
}

async fn get_one<T: Item>(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Response> {
    Ok(versioned(&*T::library(&state).get(id).await.ok_or(LibraryError::NotFound(T::WHAT))?))
}

async fn create<T: Item>(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Json(item): Json<T>,
) -> ApiResult<Json<T>> {
    let item = T::library(&state).create(item).await?;
    state.notify(T::RESOURCE);
    Ok(Json(item))
}

async fn update<T: Item>(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    if_match: IfMatch,
    Json(item): Json<T>,
) -> ApiResult<Response> {
    let _edit = state.edits.lock().await;
    let library = T::library(&state);
    let current = library.get(id).await.ok_or(LibraryError::NotFound(T::WHAT))?;
    if let Err(conflict) = if_match.check(&*current) {
        return Ok(conflict);
    }
    let item = library.update(id, item).await?;
    state.notify(T::RESOURCE);
    Ok(versioned(&item))
}

#[derive(Deserialize)]
struct CopyBody {
    name: String,
}

/// `POST /{id}/copy`: a copy, with its own files (a theme's picture).
async fn copy<T: Item>(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
    Json(body): Json<CopyBody>,
) -> ApiResult<Json<T>> {
    let item = T::library(&state).copy(id, body.name).await?;
    state.notify(T::RESOURCE);
    Ok(Json(item))
}

/// `POST /built-in/{id}`: the built-in one `id` again (`Library::restore`).
async fn restore<T: Item>(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<Json<T>> {
    let item = T::library(&state).restore(id).await?;
    state.notify(T::RESOURCE);
    Ok(Json(item))
}

async fn remove<T: Item>(
    AuthUser(_): AuthUser,
    State(state): State<AppState>,
    Path(id): Path<Uuid>,
) -> ApiResult<StatusCode> {
    T::library(&state).delete(id).await?;
    state.notify(T::RESOURCE);
    Ok(StatusCode::NO_CONTENT)
}
