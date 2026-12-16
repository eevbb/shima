//! What the chat's next reply will be written with (connection, model,
//! preset), shown above the message box and switched there. Switching
//! changes the setting that reply really uses: your connection, that
//! connection's model, and the preset in Settings, or the character's own
//! preset when it has one.

use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::UserInfo;
use shima_protocol::chat::{NextReply, PresetSource};
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::recent::recent;
use crate::socket::Socket;
use crate::ui::{Choose, Ic, Icon, Lead, Modal, Pick};

/// What `chat`'s next reply will be written with, kept up to date.
pub fn next_reply(chat_id: Uuid) -> Memo<Option<NextReply>> {
    let socket = expect_context::<Socket>();
    let next = LocalResource::new(move || {
        socket.version(Resource::Settings);
        socket.version(Resource::Characters);
        socket.version(Resource::Presets);
        socket.version(Resource::Connections);
        api::next_reply(chat_id)
    });
    Memo::new(move |_| next.get().and_then(Result::ok))
}

#[component]
pub fn ReplyWith(
    /// From [`next_reply`].
    next: Memo<Option<NextReply>>,
    #[prop(into)] character_id: Signal<Option<Uuid>>,
    error: RwSignal<Option<String>>,
    /// Before the connection, on its line.
    #[prop(optional)]
    children: Option<Children>,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let user = expect_context::<UserInfo>();
    let connections = LocalResource::new(move || {
        socket.version(Resource::Connections);
        api::list_connections()
    });
    let connections = Memo::new(move |_| connections.get().and_then(Result::ok).unwrap_or_default());
    let presets = LocalResource::new(move || {
        socket.version(Resource::Presets);
        api::list_presets()
    });
    let connection = Memo::new(move |_| {
        let id = next.get()?.connection_id?;
        connections.with(|list| list.iter().find(|c| c.id == id).cloned())
    });

    let fail = move |r: Result<(), String>| {
        if let Err(e) = r {
            error.set(Some(e));
        }
    };
    let recent = recent();
    // The one in use first, then the latest used.
    let connection_items = Signal::derive(move || {
        let mut list = connections.get();
        recent.sort(&mut list, Used::Connection, |c| c.id, next.get().and_then(|n| n.connection_id));
        list.into_iter()
            .map(|c| Pick {
                key: c.id.to_string(),
                title: c.name,
                detail: Some(c.model).filter(|m| !m.is_empty()),
                lead: Some(Lead::Icon(Ic::Plug)),
            })
            .collect::<Vec<_>>()
    });
    let pick_connection = move |key: String| {
        let Ok(id) = Uuid::parse_str(&key) else { return };
        spawn_local(
            async move { fail(api::update_settings(|s| s.connection_id = Some(id)).await.map(drop)) },
        );
    };

    // The provider's models, asked for as soon as the connection is known
    // (the server keeps them after the first time), so they're there when
    // the list opens; until then, the current one. They're kept here until
    // the connection is another one: picking a model changes the connection,
    // but not its list. Only admins can list models.
    let connection_id = Memo::new(move |_| connection.with(|c| c.as_ref().map(|c| c.id)));
    let models = RwSignal::new(None::<Result<Vec<String>, String>>);
    // The connection whose list is being fetched, so it's asked for once.
    let fetching = StoredValue::new(None::<Uuid>);
    let fetch_models = Callback::new(move |()| {
        let Some(id) = connection_id.get_untracked() else { return };
        if !user.is_admin || fetching.get_value() == Some(id) || matches!(models.get_untracked(), Some(Ok(_)))
        {
            return;
        }
        fetching.set_value(Some(id));
        spawn_local(async move {
            let list = api::connection_models(id).await.map(|l| l.into_iter().map(|m| m.id).collect());
            // The list is for the connection it was asked for, and the chat
            // may have closed meanwhile.
            if connection_id.try_get_untracked() == Some(Some(id)) {
                let _ = models.try_set(Some(list));
                fetching.try_set_value(None);
            }
        });
    });
    Effect::new(move |_| {
        connection_id.track();
        models.set(None);
        fetching.set_value(None);
        // Opening the list asks again if this failed.
        fetch_models.run(());
    });
    let model_items = Signal::derive(move || {
        let current = connection.get().map(|c| c.model).filter(|m| !m.is_empty());
        let mut ids = match models.get() {
            Some(Ok(list)) => list,
            _ => Vec::new(),
        };
        if let Some(m) = &current
            && !ids.contains(m)
        {
            ids.insert(0, m.clone());
        }
        ids.into_iter()
            .map(|id| Pick { key: id.clone(), title: id, detail: None, lead: None })
            .collect::<Vec<_>>()
    });
    let models_empty = Signal::derive(move || match models.get() {
        None => "Loading models…".to_owned(),
        Some(Err(e)) => format!("Couldn't list models: {e}"),
        Some(Ok(_)) => "This server lists no models: set one on the connection.".to_owned(),
    });
    let pick_model = move |model: String| {
        let Some(id) = connection.get_untracked().map(|c| c.id) else { return };
        spawn_local(async move { fail(api::set_connection_model(id, &model).await.map(drop)) });
    };

    let preset_items = Signal::derive(move || {
        let mut list = presets.get().and_then(Result::ok).unwrap_or_default();
        recent.sort(&mut list, Used::Preset, |p| p.id, next.get().map(|n| n.preset_id));
        list.into_iter()
            .map(|p| Pick {
                key: p.id.to_string(),
                title: p.name,
                detail: None,
                lead: Some(Lead::Icon(Ic::Presets)),
            })
            .collect::<Vec<_>>()
    });
    let from_character =
        move || next.with(|n| n.as_ref().is_some_and(|n| n.preset_from == PresetSource::Character));
    // The character's preset, while it has one; otherwise the one in Settings.
    let pick_preset = move |key: String| {
        let Ok(id) = Uuid::parse_str(&key) else { return };
        let character = character_id.get_untracked().filter(|_| from_character());
        spawn_local(async move {
            fail(match character {
                Some(c) => set_character_preset(c, Some(id)).await,
                None => api::update_settings(|s| s.preset_id = Some(id)).await.map(drop),
            });
        });
    };
    let remove_override = move || {
        let Some(c) = character_id.get_untracked() else { return };
        spawn_local(async move { fail(set_character_preset(c, None).await) });
    };
    let explaining = RwSignal::new(false);

    view! {
        <div class="reply-with" aria-label="The next reply is written with">
            {children.map(|c| c())}
            <Choose
                class="chip"
                label="Connection"
                search="Search connections"
                none="No connection"
                title="The connection replies are written with (your setting for every chat)"
                items=connection_items
                current=Signal::derive(move || connection.get().map(|c| c.id.to_string()))
                on_pick=pick_connection
                empty=Signal::derive(|| "No connections yet: add one in Settings.".to_owned())
            />
            {move || connection.get().map(|c| if user.is_admin {
                view! {
                    <Choose
                        class="chip"
                        label="Model"
                        search="Search models"
                        none="No model"
                        title=format!("The model {} uses", c.name)
                        items=model_items
                        current=Signal::derive(move || connection.get().map(|c| c.model))
                        on_pick=pick_model
                        empty=models_empty
                        on_open=fetch_models
                    />
                }.into_any()
            } else {
                view! { <span class="chip-text muted small">{c.model}</span> }.into_any()
            })}
            <span class="row tight">
                <Choose
                    class="chip"
                    label="Preset"
                    search="Search presets"
                    none="Preset"
                    title="The preset prompts are built with: the character's own if it has one, else the one in Settings"
                    items=preset_items
                    current=Signal::derive(move || next.get().map(|n| n.preset_id.to_string()))
                    on_pick=pick_preset
                />
                {move || from_character().then(|| view! {
                    <button
                        type="button"
                        class="info"
                        title="This character has a preset override"
                        aria-label="About the preset override"
                        on:click=move |_| explaining.set(true)
                    >
                        <Icon icon=Ic::Warning />
                    </button>
                })}
                {move || explaining.get().then(|| view! {
                    <Modal title="Preset override" on_close=move || explaining.set(false)>
                        <p>"This character has a preset override: its chats use that preset instead of the one in Settings."</p>
                        <p>"Changing the preset here changes the override, not the preset in Settings."</p>
                        <div class="row">
                            <button class="secondary" on:click=move |_| {
                                remove_override();
                                explaining.set(false);
                            }>"Remove the override"</button>
                        </div>
                    </Modal>
                })}
            </span>
        </div>
    }
}

async fn set_character_preset(character: Uuid, preset: Option<Uuid>) -> Result<(), String> {
    let mut defaults = api::character(character).await?.defaults;
    defaults.preset_id = preset;
    api::set_character_defaults(character, &defaults).await.map(drop)
}
