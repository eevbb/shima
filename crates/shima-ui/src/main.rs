//! shima browser UI.

#![cfg_attr(test, allow(clippy::unwrap_used))]

mod api;
mod autosave;
mod block_order;
mod characters;
mod chat;
mod chats;
mod connections;
mod highlight;
mod inspector;
mod lorebooks;
mod markdown;
mod panel;
mod presets;
mod reply_with;
mod settings;
mod socket;
mod tokens;
mod ui;
mod util;

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::components::{A, ParentRoute, Route, Router, Routes};
use leptos_router::hooks::use_location;
use leptos_router::{MatchNestedRoutes, path};
use shima_protocol::UserInfo;
use shima_protocol::auth::Credentials;

use crate::socket::{ConnState, Socket};
use crate::ui::{Ic, Icon};

fn main() {
    console_error_panic_hook::set_once();
    markdown::install_copy_buttons();
    track_visual_viewport();
    leptos::mount::mount_to_body(App);
}

/// Keep the app exactly as big as the visible part of the page. Mobile
/// browsers shrink that when the keyboard opens (and some scroll the page
/// instead of resizing it); pinning the app to it keeps the composer above
/// the keyboard and the message list scrollable on its own.
fn track_visual_viewport() {
    use wasm_bindgen::JsCast;
    use wasm_bindgen::closure::Closure;
    let Some(vv) = window().visual_viewport() else { return };
    let update = {
        let vv = vv.clone();
        move || {
            let Some(root) = document().document_element() else { return };
            let Ok(root) = root.dyn_into::<web_sys::HtmlElement>() else { return };
            let style = root.style();
            let _ = style.set_property("--app-h", &format!("{}px", vv.height()));
            let _ = style.set_property("--app-top", &format!("{}px", vv.offset_top()));
        }
    };
    update();
    let callback = Closure::<dyn FnMut()>::new(update);
    let _ = vv.add_event_listener_with_callback("resize", callback.as_ref().unchecked_ref());
    let _ = vv.add_event_listener_with_callback("scroll", callback.as_ref().unchecked_ref());
    callback.forget();
}

#[component]
fn App() -> impl IntoView {
    let status = LocalResource::new(api::auth_status);
    let refresh = Callback::new(move |()| status.refetch());

    view! {
        <div class="app">
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || status.get().map(|result| match result {
                    Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    Ok(s) => match (s.user, s.setup_required, s.setup_allowed) {
                        (Some(user), _, _) => view! { <Home user on_logout=refresh /> }.into_any(),
                        (None, true, true) => view! { <AuthForm setup=true on_done=refresh /> }.into_any(),
                        (None, true, false) => view! {
                            <section class="card">
                                <h1>"Welcome to shima"</h1>
                                <p class="muted">
                                    "No account exists yet. Open shima in a browser on the PC "
                                    "that runs it to create the first account, then log in here."
                                </p>
                                <button class="secondary" on:click=move |_| refresh.run(())>"Check again"</button>
                            </section>
                        }.into_any(),
                        (None, false, _) => view! { <AuthForm setup=false on_done=refresh /> }.into_any(),
                    },
                })}
            </Transition>
        </div>
    }
}

/// First-run account creation (`setup`) or the login form.
#[component]
fn AuthForm(setup: bool, on_done: Callback<()>) -> impl IntoView {
    let username = RwSignal::new(String::new());
    let password = RwSignal::new(String::new());
    let confirm = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    let busy = RwSignal::new(false);

    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        if setup && password.get_untracked() != confirm.get_untracked() {
            error.set(Some("The passwords don't match.".into()));
            return;
        }
        let creds = Credentials { username: username.get_untracked(), password: password.get_untracked() };
        busy.set(true);
        error.set(None);
        spawn_local(async move {
            let result = if setup { api::setup(creds).await } else { api::login(creds).await };
            busy.set(false);
            match result {
                Ok(_) => on_done.run(()),
                Err(e) => error.set(Some(e)),
            }
        });
    };

    view! {
        <form class="card" on:submit=submit>
            <h1>{if setup { "Create your account" } else { "Log in to shima" }}</h1>
            {setup.then(|| view! {
                <p class="muted">"This first account is the admin. You'll use it to log in from your other devices too."</p>
            })}
            <label>
                "Username"
                <input bind:value=username autocomplete="username" autocapitalize="none" spellcheck="false" required />
            </label>
            <label>
                "Password"
                <input
                    type="password"
                    bind:value=password
                    autocomplete=if setup { "new-password" } else { "current-password" }
                    required
                />
            </label>
            {setup.then(|| view! {
                <label>
                    "Repeat password"
                    <input type="password" bind:value=confirm autocomplete="new-password" required />
                </label>
            })}
            <button type="submit" disabled=busy>
                {move || match (busy.get(), setup) {
                    (true, _) => "Working…",
                    (false, true) => "Create account",
                    (false, false) => "Log in",
                }}
            </button>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
        </form>
    }
}

/// Logs out and returns to the login form.
#[derive(Clone, Copy)]
pub struct Logout(pub Callback<()>);

#[component]
fn Home(user: UserInfo, on_logout: Callback<()>) -> impl IntoView {
    let socket = Socket::connect();
    on_cleanup(move || socket.close());
    provide_context(socket);
    provide_context(user);
    provide_context(OpenChatCharacter(RwSignal::new(None)));
    provide_context(Logout(Callback::new(move |()| {
        socket.close();
        spawn_local(async move {
            if let Err(e) = api::logout().await {
                leptos::logging::warn!("logout failed: {e}");
            }
            on_logout.run(());
        });
    })));

    let live_dot = move || match socket.state.get() {
        ConnState::Connected(_) => {
            view! { <span class="dot ok" title="Live connection to the server"></span> }
        }
        ConnState::Connecting => view! { <span class="dot" title="Connecting…"></span> },
        ConnState::Disconnected { .. } => {
            view! { <span class="dot bad" title="Disconnected, reconnecting…"></span> }
        }
    };

    view! {
        <Router>
            <TopBar live_dot />
            <div class="page">
                <Routes fallback=|| view! { <p class="muted center">"Nothing here."</p> }>
                    <Route path=path!("/") view=chats::ChatsPage />
                    // A chat, and beside it a page (panel.rs).
                    <ParentRoute path=path!("/chat/:chat") view=chat::ChatPage>
                        <Route path=path!("") view=|| () />
                        <Route path=path!("lore") view=chat::LorePanel />
                        <Route path=path!("prompt") view=chat::PromptPanel />
                        <Route path=path!("chats") view=chats::ChatsPage />
                        <PageRoutes />
                    </ParentRoute>
                    <PageRoutes />
                </Routes>
            </div>
        </Router>
    }
}

/// The pages, at the top level and in a chat's panel (panel.rs).
#[component(transparent)]
fn PageRoutes() -> impl MatchNestedRoutes + Clone {
    view! {
        <Route path=path!("/characters") view=characters::CharactersPage />
        <Route path=path!("/characters/new") view=characters::NewCharacterPage />
        <Route path=path!("/characters/:id") view=characters::CharacterPage />
        <Route path=path!("/characters/:id/lorebook") view=lorebooks::CharacterLorebookPage />
        <Route path=path!("/presets") view=presets::PresetsPage />
        <Route path=path!("/presets/:id") view=presets::PresetPage />
        <Route path=path!("/lorebooks") view=lorebooks::LorebooksPage />
        <Route path=path!("/lorebooks/:id") view=lorebooks::LorebookPage />
        <Route path=path!("/settings") view=settings::SettingsPage />
        <Route path=path!("/personas") view=settings::PersonasPage />
        <Route path=path!("/connections") view=connections::ConnectionsPage />
        <Route path=path!("/connections/new") view=connections::ConnectionPage />
        <Route path=path!("/connections/:id") view=connections::ConnectionPage />
        <Route path=path!("/keys") view=connections::KeysPage />
    }
    .into_inner()
}

/// The character of the chat open, if any: the top bar's Chats shows its
/// chats.
#[derive(Clone, Copy)]
pub struct OpenChatCharacter(pub RwSignal<Option<uuid::Uuid>>);

/// The app's tabs. While a chat is open they all open in its panel.
#[component]
fn TopBar(live_dot: impl IntoView + 'static) -> impl IntoView {
    let location = use_location();
    let base = Memo::new(move |_| location.pathname.with(|p| panel::chat_base(p).map(str::to_owned)));
    let character = expect_context::<OpenChatCharacter>().0;
    let beside = move |page: &'static str| move || format!("{}{page}", base.get().unwrap_or_default());
    let chats = move || match base.get() {
        Some(base) => match character.get() {
            Some(c) => format!("{base}/chats?character={c}"),
            None => format!("{base}/chats"),
        },
        None => "/".to_owned(),
    };
    view! {
        <header class="topbar">
            <a class="brand" href="/">"shima"</a>
            <nav class="nav">
                <A href=chats exact=true><Icon icon=Ic::Chats /><span>"Chats"</span></A>
                <A href=beside("/characters")><Icon icon=Ic::Characters /><span>"Characters"</span></A>
                <A href=beside("/presets")><Icon icon=Ic::Presets /><span>"Presets"</span></A>
                <A href=beside("/lorebooks")><Icon icon=Ic::Lorebooks /><span>"Lorebooks"</span></A>
                <A href=beside("/settings")><Icon icon=Ic::Settings /><span>"Settings"</span></A>
            </nav>
            {live_dot}
        </header>
    }
}
