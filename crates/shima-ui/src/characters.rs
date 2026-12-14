//! The character library: browse, import, create, edit and export.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_navigate, use_params_map};
use shima_protocol::characters::{CharacterDefaults, CharacterDetail, CharacterFields};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::chats::{Avatar, start_chat};
use crate::lorebooks::LorebookPicker;
use crate::socket::Socket;
use crate::ui::{Actions, Choose, Field, Hint, Ic, Icon, Lead, PageHeader, Pick};
use crate::util::{ago, chosen_file, confirm, plural};

#[component]
pub fn CharactersPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let characters = LocalResource::new(move || {
        socket.version(Resource::Characters);
        api::list_characters()
    });
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let filter = RwSignal::new(String::new());
    let navigate = StoredValue::new(use_navigate());

    let import = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let result = api::import_character(&file).await;
            busy.set(false);
            match result {
                Ok(c) => {
                    navigate.get_value()(
                        &format!("/characters/{}", c.summary.id),
                        NavigateOptions::default(),
                    );
                }
                Err(e) => error.set(Some(format!("Couldn't import {}: {e}", file.name()))),
            }
        });
    };

    view! {
        <div class="stack">
            <PageHeader>
                <h1>"Characters"</h1>
                <Actions slot>
                    <input class="search" type="search" placeholder="Search" bind:value=filter />
                    <label class="button secondary" class:disabled=busy>
                        {move || if busy.get() { "Importing…" } else { "Import" }}
                        <input type="file" accept=".png,.json,.charx,image/png,application/json" hidden on:change=import />
                    </label>
                    <a class="button" href="/characters/new">"New character"</a>
                </Actions>
            </PageHeader>
            <p class="muted small">"Import Character Card files: PNG, CHARX or JSON (V1, V2 and V3)."</p>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || characters.get().map(|r| match r {
                    Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    Ok(list) if list.is_empty() => {
                        view! { <p class="muted center">"No characters yet."</p> }.into_any()
                    }
                    Ok(list) => {
                        let needle = filter.get().to_lowercase();
                        view! {
                            <div class="grid">
                                {list
                                    .into_iter()
                                    .filter(|c| {
                                        needle.is_empty()
                                            || c.name.to_lowercase().contains(&needle)
                                            || c.tags.iter().any(|t| t.to_lowercase().contains(&needle))
                                    })
                                    .map(|c| {
                                        let url = c.has_avatar.then(|| api::avatar_url(c.id, c.updated_at));
                                        view! {
                                            <a class="tile" href=format!("/characters/{}", c.id)>
                                                <Avatar name=c.name.clone() url />
                                                <strong class="clamp">{c.name.clone()}</strong>
                                                <span class="muted small clamp3">{c.preview.clone()}</span>
                                            </a>
                                        }
                                    })
                                    .collect_view()}
                            </div>
                        }
                            .into_any()
                    }
                })}
            </Transition>
        </div>
    }
}

#[component]
pub fn NewCharacterPage() -> impl IntoView {
    let navigate = StoredValue::new(use_navigate());
    let on_save = Callback::new(move |fields: CharacterFields| {
        let navigate = navigate.get_value();
        async move {
            let c = api::create_character(&fields).await?;
            navigate(&format!("/characters/{}", c.summary.id), NavigateOptions::default());
            Ok(())
        }
    });
    view! {
        <div class="stack narrow">
            <PageHeader back="/characters"><h1>"New character"</h1></PageHeader>
            <CharacterForm fields=CharacterFields::default() on_save save_label="Create" />
        </div>
    }
}

#[component]
pub fn CharacterPage() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| params.read().get("id").and_then(|s| Uuid::parse_str(&s).ok()));
    move || match id.get() {
        Some(id) => view! { <CharacterScreen id /> }.into_any(),
        None => view! { <p class="muted center">"No such character."</p> }.into_any(),
    }
}

#[component]
fn CharacterScreen(id: Uuid) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let detail = LocalResource::new(move || {
        socket.version(Resource::Characters);
        api::character(id)
    });
    // The page is rebuilt when the character changes, but not for its linked
    // lorebooks or defaults: those update in place (rebuilding flickers, and
    // loses state).
    let shown = Memo::new(move |_| {
        detail.get().map(|r| {
            r.map(|d| CharacterDetail { lorebooks: Vec::new(), defaults: CharacterDefaults::default(), ..d })
        })
    });
    let linked =
        Signal::derive(move || detail.get().and_then(Result::ok).map(|d| d.lorebooks).unwrap_or_default());
    let defaults =
        Signal::derive(move || detail.get().and_then(Result::ok).map(|d| d.defaults).unwrap_or_default());
    view! {
        <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
            {move || shown.get().map(|r| match r {
                Ok(detail) => view! { <CharacterDetailView detail linked defaults /> }.into_any(),
                Err(e) => view! { <p class="error">{e}</p> }.into_any(),
            })}
        </Transition>
    }
}

#[component]
fn CharacterDetailView(
    detail: CharacterDetail,
    linked: Signal<Vec<Uuid>>,
    defaults: Signal<CharacterDefaults>,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let s = detail.summary.clone();
    let id = s.id;
    let error = RwSignal::new(None::<String>);
    let navigate = StoredValue::new(use_navigate());
    let editing = RwSignal::new(false);
    let chats = LocalResource::new(move || {
        socket.version(Resource::Chats);
        api::list_chats()
    });

    let upload_avatar = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            if let Err(e) = api::set_avatar(id, &file).await {
                error.set(Some(e));
            }
        });
    };
    let delete = move |_| {
        if !confirm("Delete this character? Chats with it are kept, but can't continue.") {
            return;
        }
        spawn_local(async move {
            match api::delete_character(id).await {
                Ok(()) => navigate.get_value()("/characters", NavigateOptions::default()),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let on_save = Callback::new(move |fields: CharacterFields| async move {
        api::update_character(id, &fields).await?;
        editing.set(false);
        Ok(())
    });
    let title = s.name.clone();
    let set_linked = move |ids: Vec<Uuid>| {
        spawn_local(async move {
            if let Err(e) = api::set_character_lorebooks(id, &ids).await {
                error.set(Some(e));
            }
        });
    };
    let import_chat = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            match api::import_chat(&file, Some(id)).await {
                Ok(chat) => navigate.get_value()(&format!("/chat/{}", chat.id), NavigateOptions::default()),
                Err(e) => error.set(Some(format!("Couldn't import {}: {e}", file.name()))),
            }
        });
    };
    let embedded = match detail.lorebook_entries {
        0 => "This card has no lorebook of its own.".to_owned(),
        1 => "The card's own lorebook has 1 entry.".to_owned(),
        n => format!("The card's own lorebook has {n} entries."),
    };
    let avatar = s.has_avatar.then(|| api::avatar_url(id, s.updated_at));
    let f = detail.fields.clone();
    let greetings = 1 + f.alternate_greetings.len();
    let extras = [
        (detail.lorebook_entries > 0)
            .then(|| format!("lorebook with {}", plural(detail.lorebook_entries, "entry"))),
        (detail.asset_count > 0).then(|| format!("{} assets", detail.asset_count)),
        (!f.creator.is_empty()).then(|| format!("by {}", f.creator)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>()
    .join(" · ");

    view! {
        <div class="stack narrow">
            <PageHeader back="/characters"><h1>{title}</h1></PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <section class="card character-head">
                <label class="avatar-upload" title="Change picture">
                    <Avatar name=s.name.clone() url=avatar />
                    <input type="file" accept="image/*" hidden on:change=upload_avatar />
                </label>
                <div class="stack grow">
                    <span class="muted small">{extras}</span>
                    <span class="muted small">{move || format!("{} · updated {}", plural(greetings, "greeting"), ago(s.updated_at))}</span>
                    <div class="row wrap">
                        <button on:click={
                            let name = s.name.clone();
                            move |_| start_chat(navigate.get_value(), id, &name, error)
                        }>"Start chat"</button>
                        <button class="secondary" on:click=move |_| editing.update(|e| *e = !*e)>
                            {move || if editing.get() { "Close editor" } else { "Edit" }}
                        </button>
                        <details class="menu">
                            <summary class="button secondary">"Export"</summary>
                            <div class="menu-items">
                                <a href=api::export_url(id, "png") download>"PNG card (V3 + V2)"</a>
                                <a href=api::export_url(id, "charx") download>"CHARX"</a>
                                <a href=api::export_url(id, "json_v3") download>"JSON (V3)"</a>
                                <a href=api::export_url(id, "json_v2") download>"JSON (V2)"</a>
                            </div>
                        </details>
                        <button class="danger" on:click=delete>"Delete"</button>
                    </div>
                </div>
            </section>
            {move || if editing.get() {
                view! { <CharacterForm fields=detail.fields.clone() on_save save_label="Save" /> }.into_any()
            } else {
                view! {
                    {(!f.creator_notes.trim().is_empty()).then(|| view! {
                        <section class="card"><h2>"Creator's notes"</h2><div class="text" inner_html=crate::markdown::to_html(&f.creator_notes)></div></section>
                    })}
                    {(!f.description.trim().is_empty()).then(|| view! {
                        <section class="card"><h2>"Description"</h2><p class="prewrap">{f.description.clone()}</p></section>
                    })}
                }
                .into_any()
            }}
            <section class="card stack">
                <h2>"Lorebooks"</h2>
                <div class="row wrap">
                    <span class="grow">{embedded}</span>
                    <a class="button secondary" href=format!("/characters/{id}/lorebook")>
                        {if detail.lorebook_entries > 0 { "Edit" } else { "Create one" }}
                    </a>
                </div>
                <p class="hint">"Standalone lorebooks used in every chat with this character:"</p>
                <LorebookPicker selected=linked on_change=set_linked />
            </section>
            <ChatDefaults id defaults error />
            <section class="card stack">
                <div class="row">
                    <h2 class="grow">"Chats"</h2>
                    <label class="button secondary small" title="Import a SillyTavern chat (.jsonl) with this character">
                        "Import chat"
                        <input type="file" accept=".jsonl,application/jsonl,text/plain" hidden on:change=import_chat />
                    </label>
                </div>
                <Transition fallback=|| ()>
                    {move || chats.get().and_then(Result::ok).map(|list| {
                        let list: Vec<_> = list.into_iter().filter(|c| c.character_id == Some(id)).collect();
                        if list.is_empty() {
                            view! { <p class="muted">"No chats with this character yet."</p> }.into_any()
                        } else {
                            view! {
                                <ul class="list">
                                    {list.into_iter().map(|c| view! {
                                        <li>
                                            <a class="list-item" href=format!("/chat/{}", c.id)>
                                                <span class="grow clamp">{c.title}</span>
                                                <span class="muted small nowrap">{let (n, at) = (c.message_count, c.updated_at); move || format!("{} · {}", plural(n, "message"), ago(at))}</span>
                                            </a>
                                        </li>
                                    }).collect_view()}
                                </ul>
                            }.into_any()
                        }
                    })}
                </Transition>
            </section>
        </div>
    }
}

/// The persona and preset chats with a character use, unless the chat
/// picks its own persona.
#[component]
fn ChatDefaults(
    id: Uuid,
    defaults: Signal<CharacterDefaults>,
    error: RwSignal<Option<String>>,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let settings = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    let presets = LocalResource::new(move || {
        socket.version(Resource::Presets);
        api::list_presets()
    });
    let personas = Signal::derive(move || {
        settings
            .get()
            .and_then(Result::ok)
            .map(|s| s.personas)
            .unwrap_or_default()
            .into_iter()
            .map(|p| Pick {
                key: p.id.to_string(),
                title: p.name.clone(),
                detail: Some(p.description.clone()).filter(|d| !d.trim().is_empty()),
                lead: Some(Lead::Avatar { name: p.name.clone(), url: api::persona_avatar_url(&p) }),
            })
            .collect::<Vec<_>>()
    });
    let preset_items = Signal::derive(move || {
        presets
            .get()
            .and_then(Result::ok)
            .unwrap_or_default()
            .into_iter()
            .map(|p| Pick {
                key: p.id.to_string(),
                title: p.name,
                detail: None,
                lead: Some(Lead::Icon(Ic::Presets)),
            })
            .collect::<Vec<_>>()
    });
    let set = move |change: fn(&mut CharacterDefaults, Option<Uuid>), value: Option<Uuid>| {
        let mut d = defaults.get_untracked();
        change(&mut d, value);
        spawn_local(async move {
            if let Err(e) = api::set_character_defaults(id, &d).await {
                error.set(Some(e));
            }
        });
    };
    let clear =
        move |title: &'static str, change: fn(&mut CharacterDefaults, Option<Uuid>), is_set: Signal<bool>| {
            move || {
                is_set.get().then(|| {
                    view! {
                        <button type="button" class="icon" title=title on:click=move |_| set(change, None)>
                            <Icon icon=Ic::Close />
                        </button>
                    }
                })
            }
        };
    let persona_set = Signal::derive(move || defaults.get().persona_id.is_some());
    let preset_set = Signal::derive(move || defaults.get().preset_id.is_some());
    view! {
        <section class="card stack">
            <h2>"In chats with this character"</h2>
            <div class="fields two">
                <Field label="Persona" hint="Who you play as, unless a chat picks someone else." group=true>
                    <div class="row tight">
                        <Choose
                            class="grow"
                            label="Persona"
                            search="Search personas"
                            none="Your default persona"
                            items=personas
                            current=Signal::derive(move || defaults.get().persona_id.map(|p| p.to_string()))
                            on_pick=move |k: String| set(|d, v| d.persona_id = v, Uuid::parse_str(&k).ok())
                            empty=Signal::derive(|| "No personas yet: add them in Settings.".to_owned())
                        />
                        {clear("Use your default persona", |d, v| d.persona_id = v, persona_set)}
                    </div>
                </Field>
                <Field label="Preset" hint="How prompts are built, instead of the one in Settings." group=true>
                    <div class="row tight">
                        <Choose
                            class="grow"
                            label="Preset"
                            search="Search presets"
                            none="The one in Settings"
                            items=preset_items
                            current=Signal::derive(move || defaults.get().preset_id.map(|p| p.to_string()))
                            on_pick=move |k: String| set(|d, v| d.preset_id = v, Uuid::parse_str(&k).ok())
                        />
                        {clear("Use the preset in Settings", |d, v| d.preset_id = v, preset_set)}
                    </div>
                </Field>
            </div>
        </section>
    }
}

/// The card's text fields. `on_save` returns an error to show, if any.
#[component]
fn CharacterForm<F>(
    fields: CharacterFields,
    on_save: Callback<CharacterFields, F>,
    save_label: &'static str,
) -> impl IntoView
where
    F: Future<Output = Result<(), String>> + 'static,
{
    let name = RwSignal::new(fields.name.clone());
    let nickname = RwSignal::new(fields.nickname.clone());
    let description = RwSignal::new(fields.description.clone());
    let personality = RwSignal::new(fields.personality.clone());
    let scenario = RwSignal::new(fields.scenario.clone());
    // The first message and the alternate greetings, as one list: the first
    // is what new chats open with.
    let greeting_list = RwSignal::new(
        (!fields.first_mes.is_empty() || !fields.alternate_greetings.is_empty())
            .then(|| fields.first_mes.clone())
            .into_iter()
            .chain(fields.alternate_greetings.iter().cloned())
            .collect::<Vec<_>>(),
    );
    let mes_example = RwSignal::new(fields.mes_example.clone());
    let system_prompt = RwSignal::new(fields.system_prompt.clone());
    let post_history = RwSignal::new(fields.post_history_instructions.clone());
    let creator_notes = RwSignal::new(fields.creator_notes.clone());
    let creator = RwSignal::new(fields.creator.clone());
    let version = RwSignal::new(fields.character_version.clone());
    let tags = RwSignal::new(fields.tags.join(", "));
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let mut greetings = greeting_list
            .get_untracked()
            .into_iter()
            .filter(|g| !g.trim().is_empty())
            .collect::<Vec<_>>()
            .into_iter();
        let fields = CharacterFields {
            name: name.get_untracked(),
            nickname: nickname.get_untracked(),
            description: description.get_untracked(),
            personality: personality.get_untracked(),
            scenario: scenario.get_untracked(),
            first_mes: greetings.next().unwrap_or_default(),
            alternate_greetings: greetings.collect(),
            mes_example: mes_example.get_untracked(),
            system_prompt: system_prompt.get_untracked(),
            post_history_instructions: post_history.get_untracked(),
            creator_notes: creator_notes.get_untracked(),
            creator: creator.get_untracked(),
            character_version: version.get_untracked(),
            tags: tags
                .get_untracked()
                .split(',')
                .map(|t| t.trim().to_owned())
                .filter(|t| !t.is_empty())
                .collect(),
        };
        busy.set(true);
        error.set(None);
        let saving = on_save.run(fields);
        spawn_local(async move {
            let result = saving.await;
            let _ = busy.try_set(false);
            if let Err(e) = result {
                let _ = error.try_set(Some(e));
            }
        });
    };

    let area = |label: &'static str, hint: &'static str, value: RwSignal<String>, rows: u32| {
        view! {
            <Field label hint>
                <textarea bind:value=value rows=rows></textarea>
            </Field>
        }
    };

    let greeting_indices = move || (0..greeting_list.with(Vec::len)).collect::<Vec<usize>>();
    let greeting_row = move |i: usize| {
        let value = move || greeting_list.with(|a| a.get(i).cloned().unwrap_or_default());
        let on_input = move |ev: leptos::ev::Event| {
            let v = event_target_value(&ev);
            greeting_list.update(|a| {
                if let Some(s) = a.get_mut(i) {
                    *s = v;
                }
            });
        };
        let remove = move |_| {
            greeting_list.update(|a| {
                if i < a.len() {
                    a.remove(i);
                }
            });
        };
        // Rows are keyed by position: moving one swaps the texts.
        let swap = move |with: usize| {
            greeting_list.update(|a| {
                if i < a.len() && with < a.len() {
                    a.swap(i, with);
                }
            });
        };
        let last = move || greeting_list.with(Vec::len).saturating_sub(1);
        view! {
            <div class="row top">
                <textarea class="grow" rows=4 aria-label=format!("Greeting {}", i + 1) prop:value=value on:input=on_input></textarea>
                <div class="icon-column">
                    <button type="button" class="icon" title="Remove" on:click=remove><Icon icon=Ic::Close /></button>
                    <button type="button" class="icon" title="Move up" disabled=i == 0 on:click=move |_| swap(i.wrapping_sub(1))>
                        <Icon icon=Ic::Up />
                    </button>
                    <button type="button" class="icon" title="Move down" disabled={move || i >= last()} on:click=move |_| swap(i + 1)>
                        <Icon icon=Ic::Down />
                    </button>
                </div>
            </div>
        }
    };

    view! {
        <form class="card stack" on:submit=submit>
            <div class="fields two">
                <Field label="Name"><input bind:value=name required /></Field>
                <Field label="Nickname" hint="Used for {{char}} instead of the name, if set.">
                    <input bind:value=nickname />
                </Field>
            </div>
            {area("Description", "", description, 8)}
            {area("Personality", "", personality, 3)}
            {area("Scenario", "", scenario, 3)}
            <div class="field" role="group" aria-label="Greetings">
                <span class="field-head"><span class="field-label">"Greetings"</span></span>
                <For each=greeting_indices key=|i| *i children=greeting_row />
                <button type="button" class="secondary small" on:click=move |_| greeting_list.update(|a| a.push(String::new()))>
                    "Add a greeting"
                </button>
                <Hint text="New chats open with the first; the others are there to swipe to. Empty ones are dropped." />
            </div>
            {area("Example dialogue", "Start each example with <START>.", mes_example, 6)}
            {area("System prompt", "Replaces the default main prompt; {{original}} inserts it.", system_prompt, 3)}
            {area("Post-history instructions", "Sent after the chat history.", post_history, 3)}
            {area("Creator's notes", "Shown to users, never sent to the model.", creator_notes, 3)}
            <div class="fields">
                <Field label="Creator"><input bind:value=creator /></Field>
                <Field label="Version"><input bind:value=version /></Field>
                <Field label="Tags" hint="Separated by commas."><input bind:value=tags /></Field>
            </div>
            <div class="row">
                <button type="submit" disabled=busy>{move || if busy.get() { "Saving…" } else { save_label }}</button>
            </div>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
        </form>
    }
}
