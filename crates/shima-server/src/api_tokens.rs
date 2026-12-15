//! `/api/tokens`: token counts for editors, with the tokenizer the user's
//! connection uses (the browser has only an estimate).

use axum::Json;
use axum::extract::State;
use shima_core::card::{CardData, CharacterCard};
use shima_core::macros::{RenderMode, render};
use shima_core::prompt::macro_env;
use shima_core::tokens;
use shima_protocol::presets::{TokenCounts, TokensRequest};

use crate::auth::AuthUser;
use crate::chats::actor::playing;
use crate::error::{ApiErr, ApiResult};
use crate::state::AppState;

/// At most this many texts, of at most this many bytes in all, per request.
const MAX_TEXTS: usize = 2000;
const MAX_BYTES: usize = 8 * 1024 * 1024;

pub async fn count(
    AuthUser(user): AuthUser,
    State(state): State<AppState>,
    Json(request): Json<TokensRequest>,
) -> ApiResult<Json<TokenCounts>> {
    if request.texts.len() > MAX_TEXTS || request.texts.iter().map(String::len).sum::<usize>() > MAX_BYTES {
        return Err(ApiErr::bad_request("too much text to count at once"));
    }
    let settings = state.settings.get(user.id).await;
    let tokenizer = crate::chats::choice::tokenizer(&state, &settings).await;
    let counts = match request.character {
        // As in a prompt: with the character's (and your persona's) macros.
        Some(fields) => {
            let mut data = CardData::default();
            let name =
                if fields.name.trim().is_empty() { "Character".to_owned() } else { fields.name.clone() };
            crate::characters::apply_fields(
                &mut data,
                shima_protocol::characters::CharacterFields { name, ..fields },
            )
            .map_err(|e| ApiErr::bad_request(e.to_string()))?;
            let card = CharacterCard { data, extra: serde_json::Map::default() };
            let me = playing(&user, &settings, None);
            let mut env = macro_env(&card, &me.name, &me.description, 0);
            request
                .texts
                .iter()
                .map(|t| tokens::count(tokenizer, render(t, &mut env, RenderMode::Prompt).trim()))
                .collect()
        }
        None => request.texts.iter().map(|t| tokens::count(tokenizer, t)).collect(),
    };
    Ok(Json(TokenCounts { tokenizer, counts }))
}
