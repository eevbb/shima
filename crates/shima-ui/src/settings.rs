//! The user's settings, links to connections, and the server status.

use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::UserInfo;
use shima_protocol::settings::UserSettings;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::Logout;
use crate::api;
use crate::lorebooks::LorebookPicker;
use crate::socket::{ConnState, Socket};
use crate::ui::PageHeader;

#[component]
pub fn SettingsPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let user = expect_context::<UserInfo>();
    let Logout(logout) = expect_context::<Logout>();
    let settings = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    view! {
        <div class="stack narrow">
            <PageHeader><h1>"Settings"</h1></PageHeader>
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || settings.get().map(|r| match r {
                    Ok(s) => view! { <SettingsForm settings=s /> }.into_any(),
                    Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                })}
            </Transition>
            <section class="card">
                <h2>"AI connections"</h2>
                <p class="muted">"API keys, reverse proxies and local servers."</p>
                <div class="row"><a class="button secondary" href="/connections">"Manage connections"</a></div>
            </section>
            <ServerStatus socket />
            <section class="card">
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

#[component]
fn SettingsForm(settings: UserSettings) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let connections = LocalResource::new(move || {
        socket.version(Resource::Connections);
        api::list_connections()
    });
    let display_name = RwSignal::new(settings.display_name.clone());
    let persona = RwSignal::new(settings.persona.clone());
    let connection = RwSignal::new(settings.connection_id.map(|id| id.to_string()).unwrap_or_default());
    let presets = LocalResource::new(move || {
        socket.version(Resource::Presets);
        api::list_presets()
    });
    let preset = RwSignal::new(settings.preset_id.map(|id| id.to_string()).unwrap_or_default());
    let lorebooks = RwSignal::new(settings.lorebook_ids.clone());
    let status = RwSignal::new(None::<Result<&'static str, String>>);

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let settings = UserSettings {
            display_name: display_name.get_untracked(),
            persona: persona.get_untracked(),
            connection_id: Uuid::parse_str(&connection.get_untracked()).ok(),
            preset_id: Uuid::parse_str(&preset.get_untracked()).ok(),
            lorebook_ids: lorebooks.get_untracked(),
        };
        status.set(None);
        spawn_local(async move {
            let result = api::save_settings(&settings).await;
            let _ = status.try_set(Some(result.map(|_| "Saved.")));
        });
    };

    view! {
        <form class="card stack" on:submit=submit>
            <h2>"You"</h2>
            <label>
                "Your name"
                <span class="hint">"What characters call you ({{user}}). Empty uses your username."</span>
                <input bind:value=display_name />
            </label>
            <label>
                "Persona"
                <span class="hint">"A description of you, added to the prompt."</span>
                <textarea bind:value=persona rows=3></textarea>
            </label>
            <h2>"Replies"</h2>
            <label>
                "Connection"
                <select bind:value=connection>
                    <option value="">"(choose one)"</option>
                    <Transition fallback=|| ()>
                        {move || connections.get().and_then(Result::ok).map(|list| {
                            list.into_iter().map(|c| {
                                let label = if c.model.is_empty() { c.name.clone() } else { format!("{} · {}", c.name, c.model) };
                                let id = c.id.to_string();
                                // Options arrive after the select's value was set, so mark the chosen one.
                                let selected = connection.get_untracked() == id;
                                view! { <option value=id selected=selected>{label}</option> }
                            }).collect_view()
                        })}
                    </Transition>
                </select>
            </label>
            <label>
                "Preset"
                <span class="hint">"How prompts are put together, and sampling settings."</span>
                <div class="row">
                    <select class="grow" bind:value=preset>
                        <option value="">"(the first one)"</option>
                        <Transition fallback=|| ()>
                            {move || presets.get().and_then(Result::ok).map(|list| {
                                list.into_iter().map(|p| {
                                    let id = p.id.to_string();
                                    let selected = preset.get_untracked() == id;
                                    view! { <option value=id selected=selected>{p.name}</option> }
                                }).collect_view()
                            })}
                        </Transition>
                    </select>
                    <a class="button secondary" href="/presets">"Edit presets"</a>
                </div>
            </label>
            <h2>"Lorebooks"</h2>
            <p class="hint">"Used in all your chats, along with the character's own and each chat's."</p>
            <LorebookPicker selected=lorebooks on_change=move |ids| lorebooks.set(ids) />
            <div class="row">
                <button type="submit">"Save"</button>
                {move || status.get().map(|s| match s {
                    Ok(msg) => view! { <span class="ok">{msg}</span> }.into_any(),
                    Err(e) => view! { <span class="error">{e}</span> }.into_any(),
                })}
            </div>
        </form>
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
        <section class="card">
            <h2>"Server connection"</h2>
            <p class="row">{status}</p>
            <div class="row">
                <button class="secondary" on:click=move |_| socket.ping() disabled=move || !socket.is_connected()>"Ping"</button>
                {move || socket.rtt_ms.get().map(|ms| view! { <span class="muted">{format!("round trip {ms:.0} ms")}</span> })}
            </div>
        </section>
    }
}
