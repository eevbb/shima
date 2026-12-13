//! shima browser UI.

mod api;
mod socket;

use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::UserInfo;
use shima_protocol::auth::Credentials;

use crate::socket::{ConnState, Socket};

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

#[component]
fn App() -> impl IntoView {
    let status = LocalResource::new(api::auth_status);
    let refresh = Callback::new(move |()| status.refetch());

    view! {
        <main class="app">
            <Suspense fallback=|| view! { <p class="muted">"Loading…"</p> }>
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
            </Suspense>
        </main>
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

#[component]
fn Home(user: UserInfo, on_logout: Callback<()>) -> impl IntoView {
    let socket = Socket::connect();
    on_cleanup(move || socket.close());

    let logout = move |_| {
        socket.close();
        spawn_local(async move {
            if let Err(e) = api::logout().await {
                leptos::logging::warn!("logout failed: {e}");
            }
            on_logout.run(());
        });
    };

    let status = move || {
        match socket.state.get() {
        ConnState::Connecting => view! { <span class="muted">"Connecting…"</span> }.into_any(),
        ConnState::Connected(id) => view! {
            <span class="ok">"Live"</span>
            <span class="muted">{format!(" · connection {}", &id[..8.min(id.len())])}</span>
        }.into_any(),
        ConnState::Disconnected { retry_in_ms } => view! {
            <span class="error">{format!("Disconnected, retrying in {:.1}s", f64::from(retry_in_ms) / 1000.0)}</span>
        }.into_any(),
    }
    };

    view! {
        <header class="topbar">
            <span class="brand">"shima"</span>
            <span class="muted">{user.username}</span>
            <button class="secondary" on:click=logout>"Log out"</button>
        </header>
        <section class="card">
            <h2>"Server connection"</h2>
            <p class="row">{status}</p>
            <div class="row">
                <button on:click=move |_| socket.ping() disabled=move || !socket.is_connected()>"Ping"</button>
                {move || socket.rtt_ms.get().map(|ms| view! { <span class="muted">{format!("round trip {ms:.0} ms")}</span> })}
            </div>
        </section>
    }
}
