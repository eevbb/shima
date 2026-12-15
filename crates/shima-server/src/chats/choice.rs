//! Which connection and preset a chat's next reply uses: one place, for
//! writing replies and for showing (and switching) them in the chat.

use std::sync::Arc;

use shima_protocol::chat::{NextReply, PresetSource};
use shima_protocol::connections::ConnectionInfo;
use shima_protocol::presets::{Preset, Tokenizer};
use shima_protocol::settings::UserSettings;
use uuid::Uuid;

use crate::state::AppState;

/// The connection in the settings; with none chosen, the only one there is.
pub fn connection<'a>(
    settings: &UserSettings,
    connections: &'a [ConnectionInfo],
) -> Option<&'a ConnectionInfo> {
    match settings.connection_id {
        Some(id) => connections.iter().find(|c| c.id == id),
        None if connections.len() == 1 => connections.first(),
        None => None,
    }
}

/// How the user's connection's model counts tokens (an estimate with no
/// connection).
pub async fn tokenizer(state: &AppState, settings: &UserSettings) -> Tokenizer {
    let connections = state.connections.list().await;
    connection(settings, &connections)
        .map_or(Tokenizer::Estimate, |c| shima_core::tokens::best_match(&c.model))
}

/// The character's preset if it has one, else the one in the settings, else
/// the first by name.
pub async fn preset(
    state: &AppState,
    settings: &UserSettings,
    character: Option<Uuid>,
) -> (Arc<Preset>, PresetSource) {
    if let Some(character) = character
        && let Some(id) = state.characters.defaults(character).await.preset_id
        && let Some(p) = state.presets.get(id).await
    {
        return (p, PresetSource::Character);
    }
    if let Some(id) = settings.preset_id
        && let Some(p) = state.presets.get(id).await
    {
        return (p, PresetSource::Settings);
    }
    (state.presets.resolve(None).await, PresetSource::First)
}

/// What a reply in a chat with `character` would use.
pub async fn next_reply(state: &AppState, settings: &UserSettings, character: Option<Uuid>) -> NextReply {
    let connections = state.connections.list().await;
    let connection_id = connection(settings, &connections).map(|c| c.id);
    let (preset, preset_from) = preset(state, settings, character).await;
    NextReply { connection_id, preset_id: preset.id, preset_from }
}
