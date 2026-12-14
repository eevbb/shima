//! The user's settings (personas, connection, preset, lorebooks), links to
//! connections, and the server status.

use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::UserInfo;
use shima_protocol::settings::{Persona, UserSettings};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::Logout;
use crate::api;
use crate::chats::Avatar;
use crate::lorebooks::LorebookPicker;
use crate::socket::{ConnState, Socket};
use crate::ui::{Actions, Field, Ic, Icon, Info, PageHeader, SaveStatus};
use crate::util::{chosen_file, confirm, new_id};

#[component]
pub fn SettingsPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let user = expect_context::<UserInfo>();
    let Logout(logout) = expect_context::<Logout>();
    // Loaded once: the form keeps its own copy until saved.
    let settings = LocalResource::new(api::settings);
    view! {
        <div class="stack narrow">
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || settings.get().map(|r| match r {
                    Ok(s) => view! { <SettingsForm settings=s /> }.into_any(),
                    Err(e) => view! {
                        <PageHeader><h1>"Settings"</h1></PageHeader>
                        <p class="error">{e}</p>
                    }.into_any(),
                })}
            </Transition>
            <section class="card stack">
                <h2>"AI connections"</h2>
                <p class="muted">"API keys, reverse proxies and local servers."</p>
                <div class="row"><a class="button secondary" href="/connections">"Manage connections"</a></div>
            </section>
            <ServerStatus socket />
            <section class="card stack">
                <h2>"Account"</h2>
                <div class="row">
                    <span class="grow">
                        "Logged in as " <strong>{user.username}</strong>
                        {user.is_admin.then(|| view! { <span class="tag">"admin"</span> })}
                    </span>
                    <button class="secondary" on:click=move |_| logout.run(())>"Log out"</button>
                </div>
            </section>
        </div>
    }
}

const INFO_PERSONAS: &str = "A persona is who you play as: the name characters call you ({{user}} in prompts) and \
a description of you, added to the prompt where the preset has a \"User persona\" block.\n\n\
New chats use the default persona. Each chat can switch to another one next to the message box; the chat \
remembers it.";

#[component]
fn SettingsForm(settings: UserSettings) -> impl IntoView {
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
    // Ids the server knows: only those can have a picture uploaded.
    let saved_ids = RwSignal::new(settings.personas.iter().map(|p| p.id).collect::<Vec<_>>());
    let form = RwSignal::new(settings);
    let dirty = RwSignal::new(false);
    let status = RwSignal::new(None::<Result<&'static str, String>>);
    let edit = move |f: &dyn Fn(&mut UserSettings)| {
        form.update(|s| f(s));
        dirty.set(true);
        status.set(None);
    };

    let save = move |_| {
        let current = form.get_untracked();
        spawn_local(async move {
            match api::save_settings(&current).await {
                Ok(saved) => {
                    saved_ids.set(saved.personas.iter().map(|p| p.id).collect());
                    form.set(saved);
                    dirty.set(false);
                    status.set(Some(Ok("Saved.")));
                }
                Err(e) => status.set(Some(Err(e))),
            }
        });
    };
    let add_persona = move |_| {
        let persona = Persona { id: new_id(), ..Persona::default() };
        edit(&|s| {
            s.personas.push(persona.clone());
            if s.personas.len() == 1 {
                s.persona_id = Some(persona.id);
            }
        });
    };
    let default_id = move || form.with(|s| s.persona(None).map(|p| p.id));
    let ids = move || form.with(|s| s.personas.iter().map(|p| p.id).collect::<Vec<_>>());

    let choose = move |set: fn(&mut UserSettings, Option<Uuid>)| {
        move |ev: leptos::ev::Event| {
            let id = Uuid::parse_str(&event_target_value(&ev)).ok();
            edit(&|s| set(s, id));
        }
    };

    view! {
        <PageHeader>
            <h1>"Settings"</h1>
            <Actions slot>
                <SaveStatus status dirty />
                <button on:click=save disabled=move || !dirty.get()>"Save"</button>
            </Actions>
        </PageHeader>

        <section class="card stack">
            <div class="row">
                <h2 class="grow row tight">"Personas" <Info title="Personas" text=INFO_PERSONAS /></h2>
                <button class="secondary" on:click=add_persona>"New persona"</button>
            </div>
            {move || form.with(|s| s.personas.is_empty()).then(|| view! {
                <p class="muted">{format!("No personas yet: characters call you {}.", user.username)}</p>
            })}
            <ul class="personas">
                <For
                    each=ids
                    key=|id| *id
                    children=move |id| view! { <PersonaEditor id form edit saved_ids is_default=Signal::derive(move || default_id() == Some(id)) /> }
                />
            </ul>
        </section>

        <section class="card stack">
            <h2>"Replies"</h2>
            <div class="fields two">
                <Field label="Connection">
                    <select on:change=choose(|s, id| s.connection_id = id)>
                        <option value="">"(choose one)"</option>
                        <Transition fallback=|| ()>
                            {move || connections.get().and_then(Result::ok).map(|list| {
                                list.into_iter().map(|c| {
                                    let label = if c.model.is_empty() { c.name.clone() } else { format!("{} · {}", c.name, c.model) };
                                    let id = c.id;
                                    view! {
                                        <option value=id.to_string() selected=move || form.with(|s| s.connection_id == Some(id))>{label}</option>
                                    }
                                }).collect_view()
                            })}
                        </Transition>
                    </select>
                </Field>
                <Field label="Preset" hint="How prompts are put together, and sampling settings.">
                    <select on:change=choose(|s, id| s.preset_id = id)>
                        <option value="">"(the first one)"</option>
                        <Transition fallback=|| ()>
                            {move || presets.get().and_then(Result::ok).map(|list| {
                                list.into_iter().map(|p| {
                                    let id = p.id;
                                    view! {
                                        <option value=id.to_string() selected=move || form.with(|s| s.preset_id == Some(id))>{p.name}</option>
                                    }
                                }).collect_view()
                            })}
                        </Transition>
                    </select>
                </Field>
            </div>
            <div class="row"><a class="button secondary" href="/presets">"Edit presets"</a></div>
        </section>

        <section class="card stack">
            <h2>"Lorebooks"</h2>
            <p class="hint">"Used in all your chats, along with the character's own and each chat's."</p>
            <LorebookPicker
                selected=Signal::derive(move || form.with(|s| s.lorebook_ids.clone()))
                on_change={move |ids: Vec<Uuid>| edit(&|s| s.lorebook_ids = ids.clone())}
            />
        </section>
    }
}

#[component]
fn PersonaEditor(
    id: Uuid,
    form: RwSignal<UserSettings>,
    edit: impl Fn(&dyn Fn(&mut UserSettings)) + Copy + Send + Sync + 'static,
    saved_ids: RwSignal<Vec<Uuid>>,
    is_default: Signal<bool>,
) -> impl IntoView {
    let persona = Memo::new(move |_| form.with(|s| s.personas.iter().find(|p| p.id == id).cloned()));
    let get =
        move |f: fn(&Persona) -> String| move || persona.with(|p| p.as_ref().map(f).unwrap_or_default());
    let update = move |f: &dyn Fn(&mut Persona)| {
        edit(&|s| {
            if let Some(p) = s.personas.iter_mut().find(|p| p.id == id) {
                f(p);
            }
        })
    };
    let user = expect_context::<UserInfo>();
    let error = RwSignal::new(None::<String>);
    let saved = move || saved_ids.with(|ids| ids.contains(&id));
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
    let upload = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move { take_avatar(api::set_persona_avatar(id, &file).await) });
    };
    let remove_avatar =
        move |_| spawn_local(async move { take_avatar(api::delete_persona_avatar(id).await) });
    let remove = move |_| {
        if confirm("Delete this persona?") {
            edit(&|s| s.personas.retain(|p| p.id != id));
        }
    };
    let has_avatar = move || persona.with(|p| p.as_ref().is_some_and(|p| p.avatar != 0));
    let username = user.username.clone();

    view! {
        <li class="persona card compact" class:active=is_default>
            <div class="persona-side stack tight">
                {move || {
                    let p = persona.get().unwrap_or_default();
                    let name = if p.name.trim().is_empty() { username.clone() } else { p.name.clone() };
                    view! { <Avatar name url=api::persona_avatar_url(&p) /> }
                }}
                {move || if saved() {
                    view! {
                        <label class="button secondary small">
                            "Picture"
                            <input type="file" accept="image/*" hidden on:change=upload />
                        </label>
                        {move || has_avatar().then(|| view! {
                            <button class="secondary small" on:click=remove_avatar>"Remove"</button>
                        })}
                    }.into_any()
                } else {
                    view! { <span class="hint">"Save to add a picture"</span> }.into_any()
                }}
            </div>
            <div class="stack grow">
                <div class="row">
                    <Field label="Name" class="grow">
                        <input
                            placeholder=user.username.clone()
                            prop:value=get(|p| p.name.clone())
                            on:input=move |ev| {
                                let v = event_target_value(&ev);
                                update(&|p| p.name = v.clone());
                            }
                        />
                    </Field>
                </div>
                <Field label="Description" hint="Who you are, as the character should know it ({{persona}}).">
                    <textarea
                        rows=3
                        prop:value=get(|p| p.description.clone())
                        on:input=move |ev| {
                            let v = event_target_value(&ev);
                            update(&|p| p.description = v.clone());
                        }
                    ></textarea>
                </Field>
                <div class="row">
                    {move || if is_default.get() {
                        view! { <span class="tag accent">"default"</span> }.into_any()
                    } else {
                        view! {
                            <button class="secondary small" on:click=move |_| edit(&|s| s.persona_id = Some(id))>"Make default"</button>
                        }.into_any()
                    }}
                    <span class="grow"></span>
                    <button class="icon" title="Delete this persona" on:click=remove><Icon icon=Ic::Trash /></button>
                </div>
                {move || error.get().map(|e| view! { <p class="error small">{e}</p> })}
            </div>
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
