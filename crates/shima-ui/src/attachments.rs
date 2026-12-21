//! Files attached to a swipe, shown under its text: pictures and video as
//! wide as the message (a click opens a picture over the whole page),
//! sound with a player, other files as chips to download (text ones also
//! to read). None of it is sent to the model.

use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::chat::{Attachment, AttachmentKind};
use uuid::Uuid;
use wasm_bindgen::JsCast;
use wasm_bindgen::closure::Closure;

use crate::api;
use crate::dialog::{Yes, confirm};
use crate::ui::{Ic, Icon, Modal};

/// The largest file the server takes.
const MAX_BYTES: f64 = 64.0 * 1024.0 * 1024.0;

/// The most text "View" shows.
const MAX_VIEW_BYTES: u64 = 1024 * 1024;

/// Open the file picker, and call `chosen` with the files picked (if any).
/// Only works from a click or key press.
pub fn pick_files(chosen: impl Fn(Vec<web_sys::File>) + 'static) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else { return };
    let Ok(input) = doc.create_element("input") else { return };
    let Ok(input) = input.dyn_into::<web_sys::HtmlInputElement>() else { return };
    input.set_type("file");
    input.set_multiple(true);
    let picked = input.clone();
    let on_change = Closure::<dyn Fn()>::new(move || {
        let Some(list) = picked.files() else { return };
        let files: Vec<_> = (0..list.length()).filter_map(|i| list.get(i)).collect();
        if !files.is_empty() {
            chosen(files);
        }
    });
    input.set_onchange(Some(on_change.as_ref().unchecked_ref()));
    // It lives as long as the input: the page's, once picked.
    on_change.forget();
    input.click();
}

/// Upload `files` to `chat`, then hand over those that went up. One that
/// can't is said in `error`.
pub async fn upload(
    chat: Uuid,
    files: Vec<web_sys::File>,
    error: RwSignal<Option<String>>,
) -> Vec<Attachment> {
    let mut done = Vec::new();
    for file in files {
        if file.size() > MAX_BYTES {
            error.try_set(Some(format!("{} is too big to attach: files can be up to 64 MB.", file.name())));
            continue;
        }
        match api::upload_chat_file(chat, &file).await {
            Ok(a) => done.push(a),
            Err(e) => {
                error.try_set(Some(format!("Couldn't attach {}: {e}", file.name())));
            }
        }
    }
    done
}

/// "2.0 KB".
pub fn size(n: u64) -> String {
    #[allow(clippy::cast_precision_loss)] // shown to one decimal
    let n = n as f64;
    match n {
        n if n < 1024.0 => format!("{n} B"),
        n if n < 1024.0 * 1024.0 => format!("{:.1} KB", n / 1024.0),
        n => format!("{:.1} MB", n / 1024.0 / 1024.0),
    }
}

/// Whether a file is likely text worth reading in the page, by its name.
fn readable(file: &Attachment) -> bool {
    const TEXT: &[&str] = &[
        "txt", "md", "markdown", "json", "jsonl", "yaml", "yml", "toml", "csv", "tsv", "log", "xml", "html",
        "htm", "css", "js", "ts", "rs", "py", "c", "h", "cpp", "java", "go", "rb", "sh", "ini", "cfg",
        "conf", "srt", "vtt", "tex", "rst", "org", "svg",
    ];
    let ext = file.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    file.size <= MAX_VIEW_BYTES && TEXT.contains(&ext.as_str())
}

/// A swipe's files. `remove` takes one off it, which deletes the file if
/// no other swipe has it.
#[allow(clippy::needless_pass_by_value)] // component props are owned
#[component]
pub fn Attachments(
    chat: Uuid,
    files: Vec<Attachment>,
    remove: impl Fn(String) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let viewing = RwSignal::new(None::<(String, String)>);
    // A text file being read: its name, and its text once it's here.
    let reading = RwSignal::new(None::<(String, Option<Result<String, String>>)>);
    let ask_remove = move |file: &Attachment| {
        let (id, name) = (file.id.clone(), file.name.clone());
        move |ev: leptos::ev::MouseEvent| {
            ev.stop_propagation();
            let id = id.clone();
            confirm(format!("Delete {name}?"), Yes::Danger("Delete"), move || remove(id));
        }
    };
    let remove_button = move |file: &Attachment| {
        let title = format!("Delete {}", file.name);
        view! {
            <button type="button" class="icon danger attach-remove" title=title.clone() aria-label=title
                on:click=ask_remove(file)>
                <Icon icon=Ic::Trash />
            </button>
        }
    };
    let of = |kind: AttachmentKind| files.iter().filter(move |f| f.kind == kind).cloned().collect::<Vec<_>>();
    let (pictures, videos, sounds, others) = (
        of(AttachmentKind::Picture),
        of(AttachmentKind::Video),
        of(AttachmentKind::Audio),
        of(AttachmentKind::File),
    );

    let pictures = (!pictures.is_empty()).then(|| {
        view! {
            <div class="attach-pictures">
                {pictures.into_iter().map(|f| {
                    let url = api::chat_file_url(chat, &f);
                    let (open, name) = (url.clone(), f.name.clone());
                    view! {
                        <div class="attach-picture">
                            <button type="button" class="attach-open" title=f.name.clone()
                                on:click=move |_| viewing.set(Some((open.clone(), name.clone())))>
                                <img src=url alt=f.name.clone() loading="lazy" />
                            </button>
                            {remove_button(&f)}
                        </div>
                    }
                }).collect_view()}
            </div>
        }
    });
    let players = videos
        .into_iter()
        .map(|f| {
            let url = api::chat_file_url(chat, &f);
            view! {
                <div class="attach-media">
                    <video controls preload="metadata" src=url title=f.name.clone()></video>
                    {remove_button(&f)}
                </div>
            }
            .into_any()
        })
        .chain(sounds.into_iter().map(|f| {
            let url = api::chat_file_url(chat, &f);
            view! {
                <div class="attach-media attach-sound">
                    <span class="small muted attach-name">{f.name.clone()}</span>
                    <audio controls preload="metadata" src=url></audio>
                    {remove_button(&f)}
                </div>
            }
            .into_any()
        }))
        .collect_view();
    let chips = (!others.is_empty()).then(|| {
        view! {
            <div class="attach-files">
                {others.into_iter().map(|f| {
                    let url = api::chat_file_url(chat, &f);
                    let view_text = readable(&f).then(|| {
                        let (url, name) = (url.clone(), f.name.clone());
                        let read = move |_| {
                            let (url, name) = (url.clone(), name.clone());
                            reading.set(Some((name.clone(), None)));
                            spawn_local(async move {
                                let text = api::get_text(&url).await;
                                reading.try_update(|r| {
                                    if r.as_ref().is_some_and(|(n, _)| *n == name) {
                                        *r = Some((name, Some(text)));
                                    }
                                });
                            });
                        };
                        view! { <button type="button" class="attach-view small" on:click=read>"View"</button> }
                    });
                    view! {
                        <span class="attach-file">
                            <a href=url download=f.name.clone() title=format!("Download {}", f.name)>
                                <Icon icon=Ic::File />
                                <span class="attach-name">{f.name.clone()}</span>
                                <span class="muted small nowrap">{size(f.size)}</span>
                            </a>
                            {view_text}
                            {remove_button(&f)}
                        </span>
                    }
                }).collect_view()}
            </div>
        }
    });

    let viewer = move || {
        viewing.get().map(|(url, name)| {
            let close = move || viewing.set(None);
            let handle = window_event_listener(leptos::ev::keydown, move |ev| {
                if ev.key() == "Escape" {
                    close();
                }
            });
            on_cleanup(move || handle.remove());
            view! {
                <leptos::portal::Portal>
                    <div class="picture-viewer" role="dialog" aria-modal="true" aria-label=name.clone()
                        on:click=move |_| close()>
                        <img src=url.clone() alt=name.clone() />
                        <button type="button" class="icon" title="Close" on:click=move |_| close()>
                            <Icon icon=Ic::Close />
                        </button>
                    </div>
                </leptos::portal::Portal>
            }
        })
    };
    let reader = move || {
        reading.get().map(|(name, text)| {
            view! {
                <Modal title=name on_close=move || reading.set(None) class="wide">
                    {match text.clone() {
                        None => view! { <p class="muted">"Loading…"</p> }.into_any(),
                        Some(Ok(t)) => view! { <pre class="attach-text">{t}</pre> }.into_any(),
                        Some(Err(e)) => view! { <p class="error">{e}</p> }.into_any(),
                    }}
                </Modal>
            }
        })
    };

    view! {
        <div class="attachments">
            {pictures}
            {players}
            {chips}
        </div>
        {viewer}
        {reader}
    }
}
