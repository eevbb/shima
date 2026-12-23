//! The user's settings: what chats use by default (persona, connection,
//! preset, lorebooks), the personas page, and the server status.

use futures::FutureExt;
use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::UserInfo;
use shima_protocol::regexes::RegexUse;
use shima_protocol::settings::{Persona, SoundWhen, UserSettings};
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::Logout;
use crate::api;
use crate::autosave::{Autosave, AutosaveBar, Spec};
use crate::chats::Avatar;
use crate::chime::{self, Tone};
use crate::dialog::{Yes, confirm};
use crate::fold::Fold;
use crate::list::{BY_USE, ListBar, Listing, Pager, matches, no_match};
use crate::lorebooks::LorebookPicker;
use crate::message_settings::MessageSettingsCards;
use crate::panel::links;
use crate::recent::recent;
use crate::regexes::RegexPicker;
use crate::reply_with::ModelList;
use crate::socket::{ConnState, Socket};
use crate::ui::{Actions, Choose, Combobox, Field, Ic, Icon, Info, Lead, PageHeader, Pick};
use crate::util::{chosen_file, new_id};

/// The key of "Same as replies" among the connections summaries can use.
const SAME: &str = "same";

/// The settings, loaded once: the page keeps its own copy, saved as it
/// changes.
#[component]
fn WithSettings(
    title: &'static str,
    children: impl Fn(UserSettings, Option<String>) -> AnyView + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let settings = LocalResource::new(api::settings_versioned);
    view! {
        <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
            {move || settings.get().map(|r| match r {
                Ok(s) => children(s.value, s.version),
                Err(e) => view! {
                    <PageHeader><h1>{title}</h1></PageHeader>
                    <p class="error">{e}</p>
                }.into_any(),
            })}
        </Transition>
    }
}

/// The settings being edited here, saved as they change.
#[derive(Clone, Copy)]
struct Form {
    form: RwSignal<UserSettings>,
    auto: Autosave,
}

impl Form {
    fn new(settings: UserSettings, version: Option<String>) -> Self {
        let form = RwSignal::new(settings);
        let auto = Autosave::new(Spec {
            label: "your settings".into(),
            resource: Resource::Settings,
            version,
            read: Box::new(move || form.get()),
            write: Box::new(move |s| {
                let _ = form.try_set(s);
            }),
            save: Box::new(|s, version| {
                async move { api::save_settings(&s, version.as_deref()).await }.boxed_local()
            }),
            load: Box::new(|| api::settings_versioned().boxed_local()),
        });
        Self { form, auto }
    }

    fn edit(self, f: &dyn Fn(&mut UserSettings)) {
        self.form.update(|s| f(s));
    }
}

#[component]
pub fn SettingsPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let user = expect_context::<UserInfo>();
    let Logout(logout) = expect_context::<Logout>();
    let links = crate::panel::links();
    view! {
        <div class="stack narrow">
            <WithSettings title="Settings" children=|s, version| view! { <SettingsForm settings=s version /> }.into_any() />
            <ServerStatus socket />
            <section class="card stack">
                <h2>"Import from SillyTavern"</h2>
                <p class="muted">"Bring over SillyTavern's characters, chats, group chats, personas and lorebooks all at once."</p>
                <div class="row"><a class="button secondary" href=links.to("/import")>"Import"</a></div>
            </section>
            <section class="card stack">
                <h2>"Account"</h2>
                <div class="row">
                    <span class="grow">
                        "Logged in as " <strong>{user.username}</strong>
                        {user.is_admin.then(|| view! { " " <span class="tag">"admin"</span> })}
                    </span>
                    <button class="secondary" on:click=move |_| logout.run(())>"Log out"</button>
                </div>
            </section>
        </div>
    }
}

const INFO_PERSONAS: &str = "A persona is who you play as: the name characters call you (`{{user}}` in prompts) and \
a description of you, added to the prompt where the preset has a \"User persona\" block.\n\n\
New chats use the default persona.";

#[component]
fn SettingsForm(settings: UserSettings, version: Option<String>) -> impl IntoView {
    let links = links();
    let socket = expect_context::<Socket>();
    let user = expect_context::<UserInfo>();
    let connections = LocalResource::new(move || {
        socket.version(Resource::Connections);
        api::list_connections()
    });
    let presets = LocalResource::new(move || {
        socket.version(Resource::Presets);
        api::list_presets()
    });
    let f = Form::new(settings, version);
    let (form, auto) = (f.form, f.auto);

    let choose = move |key: &str, set: fn(&mut UserSettings, Option<Uuid>)| {
        let id = Uuid::parse_str(key).ok();
        f.edit(&|s| set(s, id));
    };
    let username = StoredValue::new(user.username.clone());
    let recent = recent();
    let persona_items = Signal::derive(move || {
        form.with(|s| {
            let mut personas: Vec<_> = s.personas.iter().collect();
            recent.sort(&mut personas, Used::Persona, |p| p.id, s.persona(None).map(|p| p.id));
            personas
                .into_iter()
                .map(|p| {
                    let name = if p.name.trim().is_empty() { username.get_value() } else { p.name.clone() };
                    Pick {
                        key: p.id.to_string(),
                        title: name.clone(),
                        detail: None,
                        lead: Some(Lead::Avatar { name, url: api::persona_avatar_url(p) }),
                    }
                })
                .collect::<Vec<_>>()
        })
    });
    let connection_items = Signal::derive(move || {
        let mut list = connections.get().and_then(Result::ok).unwrap_or_default();
        recent.sort(&mut list, Used::Connection, |c| c.id, form.with(|s| s.connection_id));
        list.into_iter()
            .map(|c| Pick {
                key: c.id.to_string(),
                title: c.name,
                detail: Some(c.model).filter(|m| !m.is_empty()),
                lead: Some(Lead::Icon(Ic::Plug)),
            })
            .collect::<Vec<_>>()
    });
    // Summaries: the replies' connection unless another is chosen.
    let summary_items = Signal::derive(move || {
        let same =
            Pick { key: SAME.to_owned(), title: "Same as replies".to_owned(), detail: None, lead: None };
        let mut items = vec![same];
        items.extend(connection_items.get());
        items
    });
    // The connection summaries are written with, as the server picks it,
    // and its models.
    let summary_connection = Memo::new(move |_| {
        let list = connections.get().and_then(Result::ok).unwrap_or_default();
        let id = form.with(|s| s.summary_connection_id.or(s.connection_id));
        match id {
            Some(id) => list.into_iter().find(|c| c.id == id),
            None if list.len() == 1 => list.into_iter().next(),
            None => None,
        }
    });
    let summary_models =
        ModelList::new(Memo::new(move |_| summary_connection.with(|c| c.as_ref().map(|c| c.id))));
    // Left empty, the connection's own; the box follows the setting (which
    // is cleared when the connection changes).
    let summary_model = RwSignal::new(form.with_untracked(|s| s.summary_model.clone().unwrap_or_default()));
    Effect::new(move |_| {
        let model = summary_model.get();
        let model = Some(model).filter(|m| !m.trim().is_empty());
        if form.with_untracked(|s| s.summary_model != model) {
            f.edit(&|s| s.summary_model.clone_from(&model));
        }
    });
    Effect::new(move |_| {
        let model = form.with(|s| s.summary_model.clone()).unwrap_or_default();
        if summary_model.with_untracked(|m| m.trim() != model.trim()) {
            summary_model.set(model);
        }
    });
    let preset_list = Memo::new(move |_| presets.get().and_then(Result::ok).unwrap_or_default());
    // With none chosen (or it was deleted), replies use the first by name:
    // show that one.
    let current_preset = Signal::derive(move || {
        preset_list.with(|list| {
            let chosen = form.with(|s| s.preset_id).filter(|id| list.iter().any(|p| p.id == *id));
            chosen
                .or_else(|| list.iter().min_by_key(|p| p.name.to_lowercase()).map(|p| p.id))
                .map(|id| id.to_string())
        })
    });
    let preset_items = Signal::derive(move || {
        let mut list = preset_list.get();
        let first = current_preset.get().and_then(|k| Uuid::parse_str(&k).ok());
        recent.sort(&mut list, Used::Preset, |p| p.id, first);
        list.into_iter()
            .map(|p| Pick {
                key: p.id.to_string(),
                title: p.name,
                detail: None,
                lead: Some(Lead::Icon(Ic::Presets)),
            })
            .collect::<Vec<_>>()
    });

    view! {
        <PageHeader>
            <h1>"Settings"</h1>
            <Actions slot>
                <AutosaveBar auto />
            </Actions>
        </PageHeader>

        <section class="card stack">
            <h2>"Defaults"</h2>
            <div class="defaults">
            <Field label="Persona" group=true>
                <div class="row tight">
                    <Choose
                        label="Persona"
                        search="Search personas"
                        none=""
                        items=persona_items
                        current=Signal::derive(move || form.with(|s| s.persona(None).map(|p| p.id.to_string())))
                        on_pick=move |key| choose(&key, |s, id| s.persona_id = id)
                        class="grow"
                    />
                    <a class="button secondary" href=links.to("/personas")>"Edit personas"</a>
                </div>
            </Field>
            <Field label="Connection" group=true>
                <div class="row tight">
                    <Choose
                        label="Connection"
                        search="Search connections"
                        none="Choose a connection"
                        items=connection_items
                        current=Signal::derive(move || form.with(|s| s.connection_id).map(|id| id.to_string()))
                        on_pick=move |key| choose(&key, |s, id| {
                            // Summaries written with it: its models, not the last one's.
                            if s.summary_connection_id.is_none() && s.connection_id != id {
                                s.summary_model = None;
                            }
                            s.connection_id = id;
                        })
                        empty=Signal::derive(|| "No connections yet.".to_owned())
                        class="grow"
                    />
                    <a class="button secondary" href=links.to("/connections")>"Edit connections"</a>
                </div>
            </Field>
            <Field label="Summaries with" group=true>
                <div class="row tight">
                    <Choose
                        label="Summaries with"
                        search="Search connections"
                        items=summary_items
                        current=Signal::derive(move || Some(form.with(|s| s.summary_connection_id)
                            .map_or_else(|| SAME.to_owned(), |id| id.to_string())))
                        on_pick=move |key| choose(&key, |s, id| {
                            if s.summary_connection_id != id {
                                s.summary_model = None;
                            }
                            s.summary_connection_id = id;
                        })
                        class="grow"
                    />
                </div>
            </Field>
            <Field label="Summary model" group=true>
                <Combobox
                        value=summary_model
                        options=Signal::derive(move || summary_models.options())
                        on_open=summary_models.fetch
                        empty=Signal::derive(move || summary_models.empty())
                        placeholder=Signal::derive(move || summary_connection.with(|c| match c {
                            Some(c) if !c.model.is_empty() => format!("Its own: {}", c.model),
                            _ => "The connection's model".to_owned(),
                        }))
                        search="Search models"
                    />
            </Field>
            <Field label="Preset" hint="Prompt building and sampling settings." group=true>
                <div class="row tight">
                    <Choose
                        label="Preset"
                        search="Search presets"
                        items=preset_items
                        current=current_preset
                        on_pick=move |key| choose(&key, |s, id| s.preset_id = id)
                        class="grow"
                    />
                    <a class="button secondary" href=links.to("/presets")>"Edit presets"</a>
                </div>
            </Field>
            </div>
        </section>

        <section class="card stack">
            <h2>"Global lorebooks"</h2>
            <p class="hint">"Used in every chat."</p>
            <LorebookPicker
                selected=Signal::derive(move || form.with(|s| s.lorebook_ids.clone()))
                on_change={move |ids: Vec<Uuid>| f.edit(&|s| s.lorebook_ids.clone_from(&ids))}
            />
        </section>

        <section class="card stack">
            <h2>"Global regexes"</h2>
            <p class="hint">"Used in every chat, before a preset's and a character's."</p>
            <RegexPicker
                selected=Signal::derive(move || form.with(|s| s.regexes.clone()))
                on_change={move |uses: Vec<RegexUse>| f.edit(&|s| s.regexes.clone_from(&uses))}
            />
        </section>

        <MessageSettingsCards form />
        <ReplySoundCard f />
    }
}

const INFO_SOUND: &str = "Plays a sound when a reply is done, so you can do something else while it's written. \
When several characters reply in turn, it plays once, after the last one. If you stop a reply yourself, nothing plays.\n\n\
\"When away\" plays it only if the chat isn't focused, like when you're in another tab or app, or on another page of \
shima.\n\n\
Browsers only let a page play sound once you've clicked or typed in it, so after opening shima, click anywhere once \
first.\n\n\
Phones pause pages that aren't on screen, so on a phone the sound may not play while shima is in the background or \
the screen is off.";

/// The sound when replies are done.
#[component]
fn ReplySoundCard(f: Form) -> impl IntoView {
    let sound = move || f.form.with(|s| s.reply_sound);
    let modes = [
        (SoundWhen::Off, "Off", "No sound"),
        (SoundWhen::Away, "When away", "Unless you're looking at the chat"),
        (SoundWhen::Always, "Always", "Every time replies are done"),
    ];
    view! {
        <section class="card stack">
            <h2>"Message notifications" <Info title="Message notifications" text=INFO_SOUND /></h2>
            <div class="row wrap">
                <span class="grow">"Sound"</span>
                <div class="segmented" role="group" aria-label="Sound">
                    {modes.map(|(when, text, hint)| view! {
                        <button type="button" class="small" title=hint
                            aria-pressed=move || (sound().when == when).to_string()
                            on:click=move |_| f.edit(&|s| s.reply_sound.when = when)>{text}</button>
                    })}
                </div>
            </div>
            <div class="row">
                <span>"Volume"</span>
                <input type="range" min="0" max="100" step="5" class="grow" aria-label="Volume"
                    prop:value=move || sound().volume.to_string()
                    on:input=move |ev| {
                        if let Ok(n) = event_target_value(&ev).parse::<u8>() {
                            f.edit(&|s| s.reply_sound.volume = n.min(100));
                        }
                    } />
                <span class="sound-percent">{move || format!("{}%", sound().volume)}</span>
            </div>
            <div class="row">
                <button class="secondary" on:click=move |_| chime::play(Tone::Done, sound().volume)>"Preview"</button>
                <button class="secondary" on:click=move |_| chime::play(Tone::Failed, sound().volume)>
                    "Preview failure"
                </button>
            </div>
        </section>
    }
}

#[component]
pub fn PersonasPage() -> impl IntoView {
    view! {
        <div class="stack narrow">
            <WithSettings title="Personas" children=|s, version| view! { <PersonasForm settings=s version /> }.into_any() />
        </div>
    }
}

#[component]
fn PersonasForm(settings: UserSettings, version: Option<String>) -> impl IntoView {
    let f = Form::new(settings, version);
    let (form, auto) = (f.form, f.auto);
    let edit = move |g: &dyn Fn(&mut UserSettings)| f.edit(g);
    // One persona is open for editing at a time; the rest are one line each.
    let open = RwSignal::new(None::<Uuid>);
    let listing = Listing::new("personas", BY_USE, 50);
    let recent = recent();
    let add_persona = move |_| {
        let persona = Persona { id: new_id(), ..Persona::default() };
        recent.touch(Used::Persona, persona.id);
        edit(&|s| {
            s.personas.push(persona.clone());
            if s.personas.len() == 1 {
                s.persona_id = Some(persona.id);
            }
        });
        listing.set_query("");
        open.set(Some(persona.id));
    };
    let default_id = move || form.with(|s| s.persona(None).map(|p| p.id));
    // Those found, in order, with how many there are; the one open is
    // always among them.
    let found = Memo::new(move |_| {
        let q = listing.query.get();
        let mut ids = form.with(|s| {
            s.personas
                .iter()
                .filter(|p| {
                    open.get() == Some(p.id) || matches(&q, [p.name.as_str(), p.description.as_str()])
                })
                .map(|p| p.id)
                .collect::<Vec<_>>()
        });
        recent.sort(&mut ids, Used::Persona, |id| *id, default_id());
        if listing.sort() == "name" {
            form.with(|s| {
                let name = |id: &Uuid| s.personas.iter().find(|p| p.id == *id).map(|p| p.name.to_lowercase());
                ids.sort_by_cached_key(name);
            });
        }
        listing.page(ids)
    });
    let ids = move || found.get().0;
    let any = move || form.with(|s| !s.personas.is_empty());

    view! {
        <PageHeader>
            <h1 class="row tight">"Personas" <Info title="Personas" text=INFO_PERSONAS /></h1>
            <Actions slot>
                <AutosaveBar auto />
                <button on:click=add_persona>"New persona"</button>
            </Actions>
        </PageHeader>
        {move || any().then(|| view! { <ListBar listing what="personas" /> })}
        <ul class="personas">
            <For
                each=ids
                key=|id| *id
                children=move |id| view! {
                    <PersonaEditor id form edit open is_default=Signal::derive(move || default_id() == Some(id)) />
                }
            />
        </ul>
        {move || (any() && ids().is_empty()).then(|| no_match(listing))}
        {move || view! { <Pager listing total=found.get().1 /> }}
    }
}

#[component]
fn PersonaEditor(
    id: Uuid,
    form: RwSignal<UserSettings>,
    edit: impl Fn(&dyn Fn(&mut UserSettings)) + Copy + Send + Sync + 'static,
    open: RwSignal<Option<Uuid>>,
    is_default: Signal<bool>,
) -> impl IntoView {
    let is_open = move || open.get() == Some(id);
    let persona = Memo::new(move |_| form.with(|s| s.personas.iter().find(|p| p.id == id).cloned()));
    let get =
        move |f: fn(&Persona) -> String| move || persona.with(|p| p.as_ref().map(f).unwrap_or_default());
    let update = move |f: &dyn Fn(&mut Persona)| {
        edit(&|s| {
            if let Some(p) = s.personas.iter_mut().find(|p| p.id == id) {
                f(p);
            }
        });
    };
    let user = expect_context::<UserInfo>();
    let error = RwSignal::new(None::<String>);
    // Picture changes are saved right away; only the version is taken into the form.
    let take_avatar = move |result: Result<UserSettings, String>| match result {
        Ok(s) => {
            let version = s.personas.iter().find(|p| p.id == id).map_or(0, |p| p.avatar);
            form.update(|f| {
                if let Some(p) = f.personas.iter_mut().find(|p| p.id == id) {
                    p.avatar = version;
                }
            });
            error.set(None);
        }
        Err(e) => error.set(Some(e)),
    };
    // A new persona is saved first, so the server knows it.
    let saves = expect_context::<Socket>().saves;
    let upload = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            match saves.flush_all().await {
                Ok(()) => take_avatar(api::set_persona_avatar(id, &file).await),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let remove_avatar =
        move |_| spawn_local(async move { take_avatar(api::delete_persona_avatar(id).await) });
    // There's always one left to play as.
    let is_last = move || form.with(|s| s.personas.len() <= 1);
    let remove = move |_| {
        confirm("Delete this persona?", Yes::Danger("Delete"), move || {
            edit(&|s| {
                if s.personas.len() > 1 {
                    s.personas.retain(|p| p.id != id);
                }
            });
        });
    };
    let has_avatar = move || persona.with(|p| p.as_ref().is_some_and(|p| p.avatar != 0));
    let username = user.username.clone();

    let placeholder = StoredValue::new(user.username.clone());
    let username = StoredValue::new(username);
    let display_name = move || {
        let name = get(|p| p.name.clone())();
        if name.trim().is_empty() { username.get_value() } else { name }
    };
    let avatar = move || {
        let p = persona.get().unwrap_or_default();
        view! { <Avatar name=display_name() url=api::persona_avatar_url(&p) /> }
    };

    view! {
        <li class="persona" class:active=is_default class:open=is_open>
            <button
                class="persona-row"
                aria-expanded=move || is_open().to_string()
                on:click=move |_| open.update(|o| *o = if *o == Some(id) { None } else { Some(id) })
            >
                {avatar}
                <span class="grow stack tight">
                    <strong class="clamp">{display_name}</strong>
                    <span class="muted small clamp">{move || {
                        let d = get(|p| p.description.clone())();
                        if d.trim().is_empty() { "No description".to_owned() } else { d }
                    }}</span>
                </span>
                {move || is_default.get().then(|| view! { <span class="tag accent">"default"</span> })}
                <span class="chevron"><Icon icon=Ic::Chevron /></span>
            </button>
            <Fold open=Signal::derive(is_open)>
                <div class="persona-body stack">
                    <div class="row wrap">
                        <label class="button secondary small">
                            {move || if has_avatar() { "Change avatar" } else { "Add an avatar" }}
                            <input type="file" accept="image/*" hidden on:change=upload />
                        </label>
                        {move || has_avatar().then(|| view! {
                            <button class="secondary small" on:click=remove_avatar>"Remove avatar"</button>
                        })}
                    </div>
                    <Field label="Name">
                        <input
                            placeholder=placeholder.get_value()
                            prop:value=get(|p| p.name.clone())
                            on:input=move |ev| {
                                let v = event_target_value(&ev);
                                update(&|p| p.name.clone_from(&v));
                            }
                        />
                    </Field>
                    <Field label="Description" hint="Who you are, as the character should know it (`{{persona}}`).">
                        <textarea
                            class="fold-empty"
                            placeholder=" "
                            rows=3
                            prop:value=get(|p| p.description.clone())
                            on:input=move |ev| {
                                let v = event_target_value(&ev);
                                update(&|p| p.description.clone_from(&v));
                            }
                        ></textarea>
                    </Field>
                    <div class="row">
                        {move || (!is_default.get()).then(|| view! {
                            <button class="secondary small" on:click=move |_| edit(&|s| s.persona_id = Some(id))>"Make default"</button>
                        })}
                        <span class="grow"></span>
                        {move || (!is_last()).then(|| view! {
                            <button class="icon" title="Delete this persona" on:click=remove><Icon icon=Ic::Trash /></button>
                        })}
                    </div>
                    {move || error.get().map(|e| view! { <p class="error small">{e}</p> })}
                </div>
            </Fold>
        </li>
    }
}

#[component]
fn ServerStatus(socket: Socket) -> impl IntoView {
    let status = move || {
        match socket.state.get() {
        ConnState::Connecting => view! { <span class="muted">"Connecting…"</span> }.into_any(),
        ConnState::Connected(id) => view! {
            <span class="ok">"Live"</span>
            <span class="muted">{format!(" · connection {}", &id[..8.min(id.len())])}</span>
        }
        .into_any(),
        ConnState::Disconnected { retry_in_ms } => view! {
            <span class="error">{format!("Disconnected, retrying in {:.1}s", f64::from(retry_in_ms) / 1000.0)}</span>
        }
        .into_any(),
    }
    };
    view! {
        <section class="card stack">
            <h2>"Server connection"</h2>
            <p class="row">{status}</p>
            <div class="row">
                <button class="secondary" on:click=move |_| socket.ping() disabled=move || !socket.is_connected()>"Ping"</button>
                {move || socket.rtt_ms.get().map(|ms| view! { <span class="muted">{format!("round trip {ms:.0} ms")}</span> })}
            </div>
        </section>
    }
}
