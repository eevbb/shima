//! shima: a self-hosted AI roleplay frontend.

#![cfg_attr(test, allow(clippy::unwrap_used))]

mod api_characters;
mod api_chats;
mod api_connections;
mod api_library;
mod api_logs;
mod api_lorebooks;
mod api_presets;
mod api_regexes;
mod api_settings;
mod api_tokens;
mod assets;
mod auth;
mod characters;
mod chats;
mod config;
mod connections;
mod error;
mod host_guard;
mod library;
mod logs;
mod lorebooks;
mod model_cache;
mod pictures;
mod presets;
mod regexes;
mod sessions;
mod settings;
mod st_import;
mod state;
mod storage;
mod usage;
mod users;
mod versions;
mod ws;

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};
use std::path::PathBuf;

use anyhow::Context;
use axum::Router;
use axum::http::StatusCode;
use axum::routing::get;
use clap::{Parser, Subcommand};
use tokio::sync::{broadcast, watch};
use tracing_subscriber::EnvFilter;

use crate::characters::CharacterStore;
use crate::chats::ChatHub;
use crate::config::Config;
use crate::connections::ConnectionStore;
use crate::error::ApiErr;
use crate::library::Library;
use crate::lorebooks::LorebookStore;
use crate::presets::PresetStore;
use crate::regexes::RegexStore;
use crate::sessions::SessionStore;
use crate::settings::SettingsStore;
use crate::state::{AppState, Inner};
use crate::storage::DataDir;
use crate::users::UserStore;

#[derive(Parser)]
#[command(version, about = "Self-hosted AI roleplay frontend")]
struct Cli {
    /// Where characters, chats, settings and accounts are stored.
    #[arg(long, env = "SHIMA_DATA_DIR", default_value = "data", global = true)]
    data_dir: PathBuf,
    /// Override `server.host` from config.toml (e.g. 0.0.0.0 for LAN access).
    #[arg(long)]
    host: Option<IpAddr>,
    /// Override `server.port` from config.toml.
    #[arg(long)]
    port: Option<u16>,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Set a new password for an account and log it out everywhere.
    Passwd { username: String },
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info,shima=debug")),
        )
        .init();

    let cli = Cli::parse();
    let data = DataDir::open(cli.data_dir.clone())?;
    let mut config = Config::load_or_create(&data.config_file())?;
    if let Some(host) = cli.host {
        config.server.host = host;
    }
    if let Some(port) = cli.port {
        config.server.port = port;
    }
    let users = UserStore::load(data.users_file())?;
    let sessions = SessionStore::load(data.sessions_file(), config.server.session_days)?;

    match cli.command {
        Some(Command::Passwd { username }) => passwd(&users, &sessions, &username).await,
        None => serve(config, data, users, sessions).await,
    }
}

async fn passwd(users: &UserStore, sessions: &SessionStore, username: &str) -> anyhow::Result<()> {
    let password = rpassword::prompt_password(format!("New password for {username}: "))?;
    let confirm = rpassword::prompt_password("Repeat it: ")?;
    anyhow::ensure!(password == confirm, "passwords don't match");
    let user = users.set_password(username, &password).await?;
    sessions.revoke_user(user.id).await?;
    println!("Password changed for {}; existing logins were signed out.", user.username);
    Ok(())
}

async fn serve(
    config: Config,
    data: DataDir,
    users: UserStore,
    sessions: SessionStore,
) -> anyhow::Result<()> {
    let addr = SocketAddr::new(config.server.host, config.server.port);
    let (shutdown_tx, shutdown_rx) = watch::channel(false);
    let needs_setup = users.is_empty().await;
    tracing::info!("data directory: {}", data.root().display());

    let connections = ConnectionStore::load(data.connections_file(), data.secrets_file())?;
    let characters = CharacterStore::load(data.characters_dir())?;
    let settings = SettingsStore::load(data.settings_file(), data.personas_dir())?;
    // Accounts from before every account had a persona.
    for user in users.all().await {
        settings.ensure_persona(user.id, &user.username).await?;
    }
    let presets = PresetStore::load(data.presets_dir())?;
    let lorebooks = LorebookStore::load(data.lorebooks_dir())?;
    let regexes = RegexStore::load(data.regexes_dir())?;
    let themes = Library::load(data.themes_dir())?;
    let layouts = Library::load(data.layouts_dir())?;
    let usage = usage::UsageStore::load(data.usage_file())?;
    let chats = ChatHub::load(data.chats_dir())?;
    let http = shima_providers::http_client();
    let (changes, _) = broadcast::channel(64);
    let logs = logs::LogStore::new(changes.clone());
    let state = AppState::new(Inner {
        config,
        users,
        sessions,
        connections,
        characters,
        settings,
        presets,
        lorebooks,
        regexes,
        themes,
        layouts,
        usage,
        chats,
        imports: st_import::Imports::new(data.root().join("imports")),
        logs,
        edits: versions::EditLock::default(),
        models: model_cache::ModelCache::default(),
        pictures: pictures::Pictures::default(),
        http,
        changes,
        to_user: broadcast::channel(64).0,
        shutdown: shutdown_rx,
    });

    let api = Router::new()
        .nest("/auth", auth::routes())
        .nest("/connections", api_connections::routes())
        .nest("/keys", api_connections::key_routes())
        .nest("/characters", api_characters::routes())
        .nest("/chats", api_chats::routes())
        .nest("/import/sillytavern", st_import::routes())
        .nest("/settings", api_settings::routes())
        .nest("/personas", api_settings::persona_routes())
        .nest("/presets", api_presets::routes())
        .nest("/lorebooks", api_lorebooks::routes())
        .nest("/regexes", api_regexes::routes())
        .nest("/themes", api_library::routes::<shima_protocol::themes::Theme>())
        .nest("/layouts", api_library::routes::<shima_protocol::layouts::Layout>())
        .route("/tokens", axum::routing::post(api_tokens::count))
        .route("/usage", get(api_settings::usage))
        .nest("/logs", api_logs::routes())
        .route("/ws", get(ws::upgrade))
        .fallback(|| async { ApiErr::new(StatusCode::NOT_FOUND, "no such API endpoint") });

    let app = Router::new()
        .nest("/api", api)
        .fallback(assets::serve)
        .layer(axum::middleware::from_fn_with_state(state.clone(), host_guard::check_host))
        .with_state(state);

    let listener = tokio::net::TcpListener::bind(addr)
        .await
        .with_context(|| format!("could not listen on {addr} (is shima already running?)"))?;
    print_urls(addr, needs_setup);

    axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(async move {
            let _ = tokio::signal::ctrl_c().await;
            tracing::info!("shutting down");
            let _ = shutdown_tx.send(true);
        })
        .await?;
    Ok(())
}

fn print_urls(addr: SocketAddr, needs_setup: bool) {
    let port = addr.port();
    let local = format!("http://127.0.0.1:{port}");
    if addr.ip().is_loopback() {
        tracing::info!("shima is running at {local} (this PC only; use --host 0.0.0.0 for LAN access)");
    } else if addr.ip().is_unspecified() {
        if let Some(ip) = lan_ip() {
            tracing::info!("shima is running at {local}, and on your LAN at http://{ip}:{port}");
        } else {
            tracing::info!("shima is running at {local}, and on your LAN on port {port}");
        }
    } else {
        tracing::info!("shima is running at http://{addr}");
    }
    if needs_setup {
        tracing::info!("first run: open {local} on this PC to create your account");
    }
}

/// The address this machine uses for outbound traffic, a good guess at its LAN IP.
/// (Connecting a UDP socket sends nothing; it just picks a route.)
fn lan_ip() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 168, 0, 1), 9)).ok()?;
    socket.local_addr().ok().map(|a| a.ip())
}
