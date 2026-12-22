//! Importing a SillyTavern user data folder: choose the folder, see what
//! will come over and what won't, then import it.

use std::collections::BTreeMap;

use futures::StreamExt;
use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::import::{FileKind, ImportPlan, ImportProgress, LeftOut, Place, Unreadable};
use uuid::Uuid;
use wasm_bindgen::JsCast;

use crate::api;
use crate::tokens::format_count;
use crate::ui::PageHeader;

/// How many files are sent at once.
const SENDING_AT_ONCE: usize = 4;

/// Where the import is.
#[derive(Debug, Clone, PartialEq)]
enum Stage {
    Choose,
    /// Finding SillyTavern's files in what was chosen.
    Reading,
    /// What was chosen holds several SillyTavern folders: which one, by
    /// its path and how many files it has to import.
    Pick(Vec<(String, usize)>),
    Sending {
        done: usize,
        total: usize,
    },
    Planning,
    Plan {
        id: Uuid,
        plan: ImportPlan,
    },
    Running {
        progress: ImportProgress,
    },
    Done {
        progress: ImportProgress,
    },
}

/// A user data folder found in what was chosen: its path, and the files
/// the import reads, by their path in it.
type Found = (String, Vec<(String, web_sys::File)>);

/// The folders in `paths` that look like SillyTavern's user data folder,
/// each with the files the import reads: their index in `paths` and their
/// path in the folder. Most files first.
fn user_folders(paths: &[String]) -> Vec<(String, Vec<(usize, String)>)> {
    let mut found: BTreeMap<String, Vec<(usize, String)>> = BTreeMap::new();
    for (i, path) in paths.iter().enumerate() {
        let parts: Vec<&str> = path.split('/').collect();
        for at in 0..parts.len() {
            let rest = parts[at..].join("/");
            if FileKind::of(&rest).is_some() {
                found.entry(parts[..at].join("/")).or_default().push((i, rest));
                break;
            }
        }
    }
    // One with characters or chats, or settings and more: a lone
    // `settings.json` or folder of lorebooks isn't one.
    let main =
        |p: &str| matches!(FileKind::of(p), Some(FileKind::Card | FileKind::Chat | FileKind::GroupChat));
    let settings =
        |files: &[(usize, String)]| files.iter().any(|(_, p)| p == "settings.json") && files.len() > 1;
    let mut list: Vec<_> = found
        .into_iter()
        .filter(|(_, files)| files.iter().any(|(_, p)| main(p)) || settings(files))
        .collect();
    // Most files read first; those that may be attached don't count.
    list.sort_by_key(|(_, files)| {
        std::cmp::Reverse(files.iter().filter(|(_, p)| FileKind::of(p) != Some(FileKind::Attachment)).count())
    });
    list
}

/// "1 chat", "3 chats".
fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{} {many}", format_count(n)) }
}

fn place_count(n: usize, place: Place) -> String {
    match place {
        Place::Chat => count(n, "chat", "chats"),
        Place::Character => count(n, "character", "characters"),
        Place::Persona => count(n, "persona", "personas"),
        Place::Lorebook => count(n, "lorebook", "lorebooks"),
        Place::Group => count(n, "group", "groups"),
    }
}

#[component]
pub fn ImportPage() -> impl IntoView {
    let stage = RwSignal::new(Stage::Choose);
    let error = RwSignal::new(None::<String>);
    // Between a folder being chosen and its files coming in: the browser
    // can take a while to list a big one.
    let waiting = RwSignal::new(false);
    // The folders found in what was chosen; files can't go in signals.
    let found = StoredValue::new_local(Vec::<Found>::new());
    // Files that couldn't be sent, shown with the plan.
    let unsent = StoredValue::new(Vec::<Unreadable>::new());
    let alive = StoredValue::new(true);
    on_cleanup(move || alive.set_value(false));

    let follow = move |id: Uuid| {
        spawn_local(async move {
            loop {
                gloo_timers::future::TimeoutFuture::new(500).await;
                if !alive.try_get_value().unwrap_or(false) {
                    return;
                }
                match api::st_import_progress(id).await {
                    Ok(progress) if progress.finished => {
                        stage.set(Stage::Done { progress });
                        return;
                    }
                    Ok(progress) => stage.set(Stage::Running { progress }),
                    Err(e) => {
                        error.set(Some(e));
                        return;
                    }
                }
            }
        });
    };

    let send = move |index: usize| {
        let Some((_, files)) = found.with_value(|f| f.get(index).cloned()) else { return };
        error.set(None);
        // Files that may be attached to messages go once the chats say
        // which are: `user/images/` can hold whole galleries.
        let (attachable, files): (Vec<_>, Vec<_>) =
            files.into_iter().partition(|(path, _)| FileKind::of(path) == Some(FileKind::Attachment));
        let mut total = files.len();
        stage.set(Stage::Sending { done: 0, total });
        spawn_local(async move {
            let id = match api::start_st_import().await {
                Ok(started) => started.id,
                Err(e) => {
                    error.set(Some(e));
                    stage.set(Stage::Choose);
                    return;
                }
            };
            let mut failed = Vec::new();
            let mut done = 0;
            let mut send_all = async |files: Vec<(String, web_sys::File)>, total: usize| {
                let mut sending = futures::stream::iter(files.into_iter().map(|(path, file)| async move {
                    let result = api::send_st_import_file(id, &path, &file).await;
                    (path, result)
                }))
                .buffer_unordered(SENDING_AT_ONCE);
                while let Some((path, result)) = sending.next().await {
                    if let Err(e) = result {
                        failed.push(Unreadable::new(path, "Couldn't be sent", Some(e)));
                    }
                    done += 1;
                    stage.set(Stage::Sending { done, total });
                }
            };
            send_all(files, total).await;
            if !attachable.is_empty() {
                match api::st_import_wanted(id).await {
                    Ok(wanted) => {
                        let wanted: std::collections::HashSet<String> = wanted.into_iter().collect();
                        let attached: Vec<_> =
                            attachable.into_iter().filter(|(path, _)| wanted.contains(path)).collect();
                        total += attached.len();
                        send_all(attached, total).await;
                    }
                    // The plan says which files are missing.
                    Err(e) => error.set(Some(format!("Attached files won't come over: {e}"))),
                }
            }
            failed.sort_by(|a, b| a.path.cmp(&b.path));
            unsent.set_value(failed);
            stage.set(Stage::Planning);
            match api::plan_st_import(id).await {
                Ok(mut plan) => {
                    let mut all = unsent.get_value();
                    all.append(&mut plan.unreadable);
                    plan.unreadable = all;
                    stage.set(Stage::Plan { id, plan });
                }
                Err(e) => {
                    error.set(Some(e));
                    let _ = api::cancel_st_import(id).await;
                    stage.set(Stage::Choose);
                }
            }
        });
    };

    let read = move |files: &[web_sys::File]| {
        let paths: Vec<String> = files
            .iter()
            .map(|f| {
                js_sys::Reflect::get(f, &"webkitRelativePath".into())
                    .ok()
                    .and_then(|p| p.as_string())
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| f.name())
            })
            .collect();
        let folders: Vec<Found> = user_folders(&paths)
            .into_iter()
            .map(|(root, picked)| (root, picked.into_iter().map(|(i, p)| (p, files[i].clone())).collect()))
            .collect();
        match folders.len() {
            0 => {
                error.set(Some(
                    "There's no SillyTavern data in that folder. Choose data/default-user in SillyTavern's folder."
                        .into(),
                ));
                stage.set(Stage::Choose);
            }
            n => {
                let shown = folders
                    .iter()
                    .map(|(root, files)| {
                        let read =
                            files.iter().filter(|(p, _)| FileKind::of(p) != Some(FileKind::Attachment));
                        (root.clone(), read.count())
                    })
                    .collect();
                found.set_value(folders);
                if n == 1 {
                    send(0);
                } else {
                    stage.set(Stage::Pick(shown));
                }
            }
        }
    };

    let chosen = move |ev: leptos::ev::Event| {
        let Some(input) = ev.target().and_then(|t| t.dyn_into::<web_sys::HtmlInputElement>().ok()) else {
            return;
        };
        let Some(list) = input.files() else { return };
        let files: Vec<web_sys::File> = (0..list.length()).filter_map(|i| list.get(i)).collect();
        input.set_value("");
        waiting.set(false);
        error.set(None);
        stage.set(Stage::Reading);
        // Shown before the files are gone through, which takes a moment.
        request_animation_frame(move || request_animation_frame(move || read(&files)));
    };
    let run = move |id: Uuid| {
        error.set(None);
        spawn_local(async move {
            match api::run_st_import(id).await {
                Ok(progress) => {
                    stage.set(Stage::Running { progress });
                    follow(id);
                }
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let cancel = move |id: Uuid| {
        stage.set(Stage::Choose);
        spawn_local(async move {
            let _ = api::cancel_st_import(id).await;
        });
    };

    view! {
        <div class="stack narrow st-import">
            <PageHeader><h1>"Import from SillyTavern"</h1></PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {move || match stage.get() {
                Stage::Choose => view! { <Choose chosen waiting /> }.into_any(),
                Stage::Reading => view! {
                    <section class="card stack"><p>"Reading the folder…"</p><progress></progress></section>
                }.into_any(),
                Stage::Pick(folders) => view! { <Pick folders send /> }.into_any(),
                Stage::Sending { done, total } => view! {
                    <section class="card stack">
                        <p>{format!("Sending the files: {} of {}", format_count(done), format_count(total))}</p>
                        <progress max=total value=done></progress>
                    </section>
                }.into_any(),
                Stage::Planning => view! {
                    <section class="card stack"><p>"Reading the files…"</p><progress></progress></section>
                }.into_any(),
                Stage::Plan { id, plan } => view! { <PlanView plan run=move || run(id) cancel=move || cancel(id) /> }.into_any(),
                Stage::Running { progress } => view! {
                    <section class="card stack">
                        <p>{format!("Importing: {} of {}", format_count(progress.done), format_count(progress.total))}</p>
                        <progress max=progress.total value=progress.done></progress>
                    </section>
                }.into_any(),
                Stage::Done { progress } => view! { <DoneView progress again=move || stage.set(Stage::Choose) /> }.into_any(),
            }}
        </div>
    }
}

#[component]
fn Choose(chosen: impl Fn(leptos::ev::Event) + 'static, waiting: RwSignal<bool>) -> impl IntoView {
    // The page hears of the folder only once the browser has listed its
    // files, but it has the focus back as soon as the dialog closes:
    // chosen, unless the dialog says it was canceled.
    let asking = StoredValue::new(false);
    let back = window_event_listener(leptos::ev::focus, move |_| {
        if asking.get_value() {
            asking.set_value(false);
            waiting.set(true);
        }
    });
    on_cleanup(move || back.remove());
    let canceled = move |_: web_sys::Event| {
        asking.set_value(false);
        waiting.set(false);
    };
    view! {
        <section class="card stack">
            // Kept while waiting: the chosen folder comes to its input.
            <div class="stack" style:display=move || if waiting.get() { "none" } else { "" }>
            <p>
                "Choose SillyTavern's user data folder: " <code>"data/default-user"</code>
                " in SillyTavern's folder. Choosing SillyTavern's folder itself works too."
            </p>
            <p>
                "Its characters, chats, group chats, personas and lorebooks are imported. "
                "Before anything is imported, you'll see a comprehensive preview."
            </p>
            <div class="row">
                <label class="button">
                    "Choose the folder"
                    <input type="file" prop:webkitdirectory=true multiple=true hidden
                        on:click=move |_| asking.set_value(true)
                        on:cancel=canceled
                        on:change=chosen />
                </label>
                <span class="hint">"Choosing a folder needs a desktop browser."</span>
            </div>
            </div>
            {move || waiting.get().then(|| view! { <p>"Reading the folder…"</p><progress></progress> })}
        </section>
    }
}

#[component]
fn Pick(folders: Vec<(String, usize)>, send: impl Fn(usize) + Copy + 'static) -> impl IntoView {
    view! {
        <section class="card stack">
            <p>"That folder has several SillyTavern folders in it. Which one?"</p>
            <ul class="plain">
                {folders.into_iter().enumerate().map(|(i, (root, n))| view! {
                    <li class="row">
                        <button class="secondary" on:click=move |_| send(i)>"Import"</button>
                        <span><code>{if root.is_empty() { "(the folder itself)".to_owned() } else { root }}</code></span>
                        <span class="muted small">{count(n, "file", "files")}</span>
                    </li>
                }).collect_view()}
            </ul>
        </section>
    }
}

/// A line that opens to a list, one item per line.
#[component]
fn Foldout(summary: String, items: Vec<String>) -> impl IntoView {
    view! {
        <details>
            <summary class="muted small">{summary}</summary>
            <ul class="plain small">{items.into_iter().map(|i| view! { <li>{i}</li> }).collect_view()}</ul>
        </details>
    }
}

/// "2 characters skipped because they're already here", opening to them.
/// `why` is for one and for several.
fn skipped(names: Vec<String>, one: &str, many: &str, why: (&str, &str)) -> Option<impl IntoView + use<>> {
    (!names.is_empty()).then(|| {
        let n = names.len();
        let why = if n == 1 { why.0 } else { why.1 };
        let summary = format!("{} skipped because {why}", count(n, one, many));
        view! { <Foldout summary items=names /> }
    })
}

#[component]
fn PlanView(plan: ImportPlan, run: impl Fn() + 'static, cancel: impl Fn() + 'static) -> impl IntoView {
    let empty = plan.is_empty();
    let here = ("it's already here", "they're already here");
    let chats = match (plan.chats, plan.group_chats) {
        (n, 0) => count(n, "chat", "chats"),
        (0, g) => count(g, "group chat", "group chats"),
        (n, g) => format!("{} and {}", count(n, "chat", "chats"), count(g, "group chat", "group chats")),
    };
    let ImportPlan { left_out, unreadable, .. } = plan.clone();
    view! {
        <section class="card stack">
            <h2>"To import"</h2>
            <ul class="plain import-counts">
                <li>
                    <strong>{count(plan.characters, "character", "characters")}</strong>
                    {skipped(plan.reused_characters.clone(), "character", "characters", here)}
                </li>
                <li>
                    <strong>{chats}</strong>
                    {skipped(plan.already_imported.clone(), "chat", "chats", ("it was imported before", "they were imported before"))}
                    {skipped(plan.empty_chats.clone(), "chat", "chats", ("it has no messages", "they have no messages"))}
                </li>
                <li>
                    <strong>{count(plan.personas, "persona", "personas")}</strong>
                    {skipped(plan.reused_personas.clone(), "persona", "personas", here)}
                </li>
                <li>
                    <strong>{count(plan.lorebooks, "lorebook", "lorebooks")}</strong>
                    {skipped(plan.reused_lorebooks.clone(), "lorebook", "lorebooks", here)}
                    {(!plan.global_lorebooks.is_empty()).then(|| {
                        let summary = format!("{} used in every chat", count(plan.global_lorebooks.len(), "lorebook", "lorebooks"));
                        view! { <Foldout summary items=plan.global_lorebooks.clone() /> }
                    })}
                </li>
            </ul>
            <div class="row">
                <button on:click=move |_| run() disabled=empty>"Import"</button>
                <button class="secondary" on:click=move |_| cancel()>"Cancel"</button>
            </div>
        </section>
        {(!left_out.is_empty()).then(|| view! {
            <section class="card stack">
                <h2>"Lost or changed"</h2>
                <ul class="plain import-notes">{left_out.into_iter().map(|l| view! { <LeftOutItem l /> }).collect_view()}</ul>
            </section>
        })}
        {(!unreadable.is_empty()).then(|| view! {
            <section class="card stack">
                <h2>"Can't import"</h2>
                <Unreadables list=unreadable />
            </section>
        })}
    }
}

#[component]
fn LeftOutItem(l: LeftOut) -> impl IntoView {
    let LeftOut { what, instead, place, places } = l;
    view! {
        <li>
            <span><strong>{what}</strong>": "{instead}"."</span>
            <Foldout summary=format!("In {}", place_count(places.len(), place)) items=places />
        </li>
    }
}

/// Files that can't be imported, by why.
#[component]
fn Unreadables(list: Vec<Unreadable>) -> impl IntoView {
    let mut by_reason: Vec<(String, Vec<Unreadable>)> = Vec::new();
    for u in list {
        match by_reason.iter_mut().find(|(r, _)| *r == u.reason) {
            Some((_, files)) => files.push(u),
            None => by_reason.push((u.reason.clone(), vec![u])),
        }
    }
    view! {
        <ul class="plain import-notes">
            {by_reason.into_iter().map(|(reason, files)| view! {
                <li>
                    <strong>{reason}</strong>
                    <Foldout summary=count(files.len(), "file", "files")
                        items=files.into_iter().map(|u| match u.detail {
                            Some(d) => format!("{} – {d}", u.path),
                            None => u.path,
                        }).collect() />
                </li>
            }).collect_view()}
        </ul>
    }
}

#[component]
fn DoneView(progress: ImportProgress, again: impl Fn() + 'static) -> impl IntoView {
    let links = crate::panel::links();
    let failed = progress.failed;
    let said = if failed.is_empty() {
        "Everything was imported.".to_owned()
    } else {
        let done = progress.total - failed.len().min(progress.total);
        format!(
            "{} of {} were imported; the rest are listed below.",
            format_count(done),
            format_count(progress.total)
        )
    };
    view! {
        <section class="card stack">
            <h2>"Imported"</h2>
            <p>{said}</p>
            <div class="row">
                <a class="button" href=links.to("/")>"Chats"</a>
                <a class="button secondary" href=links.to("/characters")>"Characters"</a>
                <button class="secondary" on:click=move |_| again()>"Import another folder"</button>
            </div>
        </section>
        {(!failed.is_empty()).then(|| view! {
            <section class="card stack">
                <h2>"Couldn't import"</h2>
                <Unreadables list=failed />
            </section>
        })}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_folder_is_found_wherever_it_was_chosen_from() {
        let paths: Vec<String> = [
            "SillyTavern/data/default-user/characters/Aki.png",
            "SillyTavern/data/default-user/chats/Aki/Aki - tea.jsonl",
            "SillyTavern/data/default-user/settings.json",
            "SillyTavern/data/default-user/thumbnails/avatar/Aki.png",
            "SillyTavern/data/alice/characters/Bo.png",
            "SillyTavern/data/alice/worlds/x.json",
            "SillyTavern/node_modules/x/settings.json",
            "SillyTavern/extras/worlds/lonely.json",
        ]
        .map(str::to_owned)
        .to_vec();
        let found = user_folders(&paths);
        let shown: Vec<_> = found.iter().map(|(root, files)| (root.as_str(), files.len())).collect();
        assert_eq!(shown, [("SillyTavern/data/default-user", 3), ("SillyTavern/data/alice", 2)]);
        assert_eq!(found[0].1[1], (1, "chats/Aki/Aki - tea.jsonl".to_owned()));
        let chosen_itself = user_folders(&["default-user/characters/Aki.png".to_owned()]);
        assert_eq!(chosen_itself[0].0, "default-user");
    }
}
