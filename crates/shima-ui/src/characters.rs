//! The character library: browse, import, create, edit and export.

use futures::FutureExt;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::NavigateOptions;
use leptos_router::hooks::{use_navigate, use_params_map};
use shima_protocol::characters::{CharacterDefaults, CharacterDetail, CharacterFields};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api::{self, Versioned};
use crate::autosave::{Autosave, AutosaveBar, Spec};
use crate::chats::{Avatar, by_activity, character_avatar, chat_list, start_chat};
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
    let chats = chat_list(socket);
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
                    <label class="button secondary" class:disabled=busy title="Import a character card: PNG, CHARX or JSON (V1, V2 and V3)">
                        {move || if busy.get() { "Importing…" } else { "Import" }}
                        <input type="file" accept=".png,.json,.charx,image/png,application/json" hidden on:change=import />
                    </label>
                    <a class="button" href="/characters/new">"New character"</a>
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || characters.get().map(|r| match r {
                    Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    Ok(list) if list.is_empty() => {
                        view! { <p class="muted center">"No characters yet."</p> }.into_any()
                    }
                    Ok(list) => {
                        let list = by_activity(list, &chats.get().and_then(Result::ok).unwrap_or_default());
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
                                        let url = character_avatar(&c);
                                        view! {
                                            <a class="tile" href=format!("/characters/{}", c.id) title=c.name.clone()>
                                                <Avatar name=c.name.clone() url />
                                                <span class="tile-name clamp">{c.name.clone()}</span>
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
    let form = FormState::new(&CharacterFields::default());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);
    let create = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let fields = form.read_untracked();
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            match api::create_character(&fields).await {
                Ok(c) => {
                    navigate.get_value()(
                        &format!("/characters/{}", c.summary.id),
                        NavigateOptions::default(),
                    );
                }
                Err(e) => {
                    let _ = busy.try_set(false);
                    let _ = error.try_set(Some(e));
                }
            }
        });
    };
    view! {
        <form class="stack narrow" on:submit=create>
            <PageHeader back="/characters">
                <h1>"New character"</h1>
                <Actions slot>
                    <button type="submit" disabled=busy>{move || if busy.get() { "Creating…" } else { "Create" }}</button>
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <CharacterForm form />
        </form>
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
    // Loaded once, for the editor (which saves as it goes, and takes in
    // changes made elsewhere); the rest of the page follows `live`.
    let initial = LocalResource::new(move || api::character_versioned(id));
    let live = LocalResource::new(move || {
        socket.version(Resource::Characters);
        api::character(id)
    });
    let live = Signal::derive(move || live.get().and_then(Result::ok));
    view! {
        <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
            {move || initial.get().map(|r| match r {
                Ok(v) => view! { <CharacterDetailView detail=v.value version=v.version live /> }.into_any(),
                Err(e) => view! { <p class="error">{e}</p> }.into_any(),
            })}
        </Transition>
    }
}

#[component]
fn CharacterDetailView(
    detail: CharacterDetail,
    version: Option<String>,
    live: Signal<Option<CharacterDetail>>,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let id = detail.summary.id;
    let form = FormState::new(&detail.fields);
    let auto = Autosave::new(Spec {
        label: "the character".into(),
        resource: Resource::Characters,
        version,
        read: Box::new(move || form.read()),
        write: Box::new(move |f| form.write(&f)),
        save: Box::new(move |f, version| {
            async move {
                api::update_character(id, &f, version.as_deref())
                    .await
                    .map(|d| Versioned { value: d.value.fields, version: d.version })
            }
            .boxed_local()
        }),
        load: Box::new(move || {
            async move {
                api::character_versioned(id)
                    .await
                    .map(|d| Versioned { value: d.value.fields, version: d.version })
            }
            .boxed_local()
        }),
    });
    // The character as it is now (the page's copy until it's loaded again).
    let first = StoredValue::new(detail);
    let current = Memo::new(move |_| live.get().unwrap_or_else(|| first.get_value()));
    let linked = Signal::derive(move || current.with(|d| d.lorebooks.clone()));
    let defaults = Signal::derive(move || current.with(|d| d.defaults));
    let error = RwSignal::new(None::<String>);
    let navigate = StoredValue::new(use_navigate());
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
    let entries = move || current.with(|d| d.lorebook_entries);
    let embedded = move || match entries() {
        0 => "This card has no lorebook of its own.".to_owned(),
        1 => "The card's own lorebook has 1 entry.".to_owned(),
        n => format!("The card's own lorebook has {n} entries."),
    };
    let name = move || current.with(|d| d.summary.name.clone());
    let avatar = move || current.with(|d| character_avatar(&d.summary));
    let extras = move || {
        current.with(|d| {
            let f = &d.fields;
            [
                (d.lorebook_entries > 0)
                    .then(|| format!("lorebook with {}", plural(d.lorebook_entries, "entry"))),
                (d.asset_count > 0).then(|| format!("{} assets", d.asset_count)),
                (!f.creator.is_empty()).then(|| format!("by {}", f.creator)),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" · ")
        })
    };
    let greetings = move || current.with(|d| 1 + d.fields.alternate_greetings.len());
    let updated = move || current.with(|d| d.summary.updated_at);

    view! {
        <div class="stack narrow">
            <PageHeader back="/characters">
                <h1>{name}</h1>
                <Actions slot><AutosaveBar auto /></Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <section class="card character-head">
                <label class="avatar-upload" title="Change picture">
                    {move || view! { <Avatar name=name() url=avatar() /> }}
                    <input type="file" accept="image/*" hidden on:change=upload_avatar />
                </label>
                <div class="stack grow">
                    <span class="muted small">{extras}</span>
                    <span class="muted small">{move || format!("{} · updated {}", plural(greetings(), "greeting"), ago(updated()))}</span>
                    <div class="row wrap">
                        <button on:click=move |_| start_chat(navigate.get_value(), id, &name(), error)>"Start chat"</button>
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
            <CharacterForm form />
            <section class="card stack">
                <h2>"Lorebooks"</h2>
                <div class="row wrap">
                    <span class="grow">{embedded}</span>
                    <a class="button secondary" href=format!("/characters/{id}/lorebook")>
                        {move || if entries() > 0 { "Edit" } else { "Create one" }}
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

/// The card's text fields as the form edits them.
#[derive(Clone, Copy)]
struct FormState {
    name: RwSignal<String>,
    nickname: RwSignal<String>,
    description: RwSignal<String>,
    personality: RwSignal<String>,
    scenario: RwSignal<String>,
    /// The first message and the alternate greetings, as one list: the
    /// first is what new chats open with.
    greetings: RwSignal<Vec<String>>,
    mes_example: RwSignal<String>,
    system_prompt: RwSignal<String>,
    post_history: RwSignal<String>,
    creator_notes: RwSignal<String>,
    creator: RwSignal<String>,
    version: RwSignal<String>,
    /// As typed: comma-separated.
    tags: RwSignal<String>,
}

fn greeting_list(f: &CharacterFields) -> Vec<String> {
    (!f.first_mes.is_empty() || !f.alternate_greetings.is_empty())
        .then(|| f.first_mes.clone())
        .into_iter()
        .chain(f.alternate_greetings.iter().cloned())
        .collect()
}

fn parse_tags(text: &str) -> Vec<String> {
    text.split(',').map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect()
}

impl FormState {
    fn new(f: &CharacterFields) -> Self {
        Self {
            name: RwSignal::new(f.name.clone()),
            nickname: RwSignal::new(f.nickname.clone()),
            description: RwSignal::new(f.description.clone()),
            personality: RwSignal::new(f.personality.clone()),
            scenario: RwSignal::new(f.scenario.clone()),
            greetings: RwSignal::new(greeting_list(f)),
            mes_example: RwSignal::new(f.mes_example.clone()),
            system_prompt: RwSignal::new(f.system_prompt.clone()),
            post_history: RwSignal::new(f.post_history_instructions.clone()),
            creator_notes: RwSignal::new(f.creator_notes.clone()),
            creator: RwSignal::new(f.creator.clone()),
            version: RwSignal::new(f.character_version.clone()),
            tags: RwSignal::new(f.tags.join(", ")),
        }
    }

    /// The fields as typed (a tracked read). Empty greetings are kept: the
    /// server leaves them out, and the form keeps showing them.
    fn read(self) -> CharacterFields {
        let mut greetings = self.greetings.get().into_iter();
        CharacterFields {
            name: self.name.get(),
            nickname: self.nickname.get(),
            description: self.description.get(),
            personality: self.personality.get(),
            scenario: self.scenario.get(),
            first_mes: greetings.next().unwrap_or_default(),
            alternate_greetings: greetings.collect(),
            mes_example: self.mes_example.get(),
            system_prompt: self.system_prompt.get(),
            post_history_instructions: self.post_history.get(),
            creator_notes: self.creator_notes.get(),
            creator: self.creator.get(),
            character_version: self.version.get(),
            tags: parse_tags(&self.tags.get()),
        }
    }

    fn read_untracked(self) -> CharacterFields {
        untrack(|| self.read())
    }

    /// Show `f`, changing only what differs (so a field being typed in
    /// isn't touched by a change elsewhere).
    fn write(self, f: &CharacterFields) {
        let set = |signal: RwSignal<String>, value: &String| {
            if signal.try_with_untracked(|v| v != value).unwrap_or(false) {
                let _ = signal.try_set(value.clone());
            }
        };
        set(self.name, &f.name);
        set(self.nickname, &f.nickname);
        set(self.description, &f.description);
        set(self.personality, &f.personality);
        set(self.scenario, &f.scenario);
        let list = greeting_list(f);
        if self.greetings.try_with_untracked(|g| *g != list).unwrap_or(false) {
            let _ = self.greetings.try_set(list);
        }
        set(self.mes_example, &f.mes_example);
        set(self.system_prompt, &f.system_prompt);
        set(self.post_history, &f.post_history_instructions);
        set(self.creator_notes, &f.creator_notes);
        set(self.creator, &f.creator);
        set(self.version, &f.character_version);
        if self.tags.try_with_untracked(|t| parse_tags(t) != f.tags).unwrap_or(false) {
            let _ = self.tags.try_set(f.tags.join(", "));
        }
    }
}

/// The card's text fields.
#[component]
fn CharacterForm(form: FormState) -> impl IntoView {
    let FormState {
        name,
        nickname,
        description,
        personality,
        scenario,
        greetings: greeting_list,
        mes_example,
        system_prompt,
        post_history,
        creator_notes,
        creator,
        version,
        tags,
    } = form;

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
        <div class="card stack">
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
        </div>
    }
}
