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
    // The picture open over the page, by its place among the swipe's.
    let viewing = RwSignal::new(None::<usize>);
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

    let gallery: Vec<(String, String)> =
        pictures.iter().map(|f| (api::chat_file_url(chat, f), f.name.clone())).collect();
    let gallery = StoredValue::new(gallery);
    let pictures = (!pictures.is_empty()).then(|| {
        view! {
            <div class="attach-pictures">
                {pictures.into_iter().enumerate().map(|(i, f)| {
                    let url = api::chat_file_url(chat, &f);
                    view! {
                        <div class="attach-picture">
                            <button type="button" class="attach-open" title=f.name.clone()
                                on:click=move |_| viewing.set(Some(i))>
                                // Its size, when known, keeps its room (at its
                                // shape, shrunk to fit) before it loads.
                                <img src=url alt=f.name.clone() loading="lazy"
                                    width=f.dimensions.map(|(w, _)| w.to_string())
                                    height=f.dimensions.map(|(_, h)| h.to_string()) />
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

    let viewer = move || viewing.get().is_some().then(|| view! { <Viewer gallery viewing /> });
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

/// The swipe's pictures over the whole page, one at a time: Left and Right
/// (the buttons, the arrow keys, or a swipe of a finger) go through them.
/// Like a dialog, it takes the keys: the chat's swipe keys wait (see
/// `keys_taken` in chat.rs). A click outside the buttons, or Escape, closes
/// it.
#[component]
pub fn Viewer(
    gallery: StoredValue<Vec<(String, String)>>,
    viewing: RwSignal<Option<usize>>,
) -> impl IntoView {
    let count = gallery.with_value(Vec::len);
    let close = move || viewing.set(None);
    let step = move |forward: bool| {
        viewing.update(|v| {
            if let Some(i) = v {
                *i = if forward { (*i + 1).min(count - 1) } else { i.saturating_sub(1) };
            }
        });
    };
    let keys = window_event_listener(leptos::ev::keydown, move |ev| {
        let plain = !(ev.ctrl_key() || ev.shift_key() || ev.alt_key() || ev.meta_key());
        match ev.key().as_str() {
            "Escape" => close(),
            "ArrowLeft" if plain => step(false),
            "ArrowRight" if plain => step(true),
            _ => return,
        }
        ev.prevent_default();
    });
    on_cleanup(move || keys.remove());

    // A finger's swipe: where it went down, and whether it swiped (so the
    // click its lifting makes doesn't close the viewer).
    let start = StoredValue::new(None::<(i32, i32)>);
    let swiped = StoredValue::new(false);
    let zoomed = || web_sys::window().and_then(|w| w.visual_viewport()).is_some_and(|v| v.scale() > 1.01);
    let touch_start = move |ev: leptos::ev::TouchEvent| {
        swiped.set_value(false);
        let one = ev.touches().length() == 1 && !zoomed();
        start.set_value(ev.touches().get(0).filter(|_| one).map(|t| (t.client_x(), t.client_y())));
    };
    let touch_end = move |ev: leptos::ev::TouchEvent| {
        let Some((x, y)) = start.get_value() else { return };
        start.set_value(None);
        let Some(t) = ev.changed_touches().get(0) else { return };
        let (dx, dy) = (t.client_x() - x, t.client_y() - y);
        if dx.abs() > 40 && dx.abs() > 2 * dy.abs() {
            swiped.set_value(true);
            step(dx < 0);
        }
    };
    let click = move |_| {
        if !swiped.get_value() {
            close();
        }
        swiped.set_value(false);
    };
    let shown = move || {
        let i = viewing.get().unwrap_or_default();
        gallery.with_value(|g| g.get(i).cloned()).unwrap_or_default()
    };
    let at = move || viewing.get().unwrap_or_default();
    let back = move |ev: leptos::ev::MouseEvent| {
        ev.stop_propagation();
        step(false);
    };
    let forward = move |ev: leptos::ev::MouseEvent| {
        ev.stop_propagation();
        step(true);
    };
    let close_button = move |ev: leptos::ev::MouseEvent| {
        ev.stop_propagation();
        close();
    };
    view! {
        <leptos::portal::Portal>
            <div class="picture-viewer" role="dialog" aria-modal="true" aria-label=move || shown().1
                on:click=click on:touchstart=touch_start on:touchend=touch_end>
                <img src=move || shown().0 alt=move || shown().1 />
                {(count > 1).then(|| view! {
                    <button type="button" class="icon viewer-step viewer-back" title="Previous picture (Left)"
                        disabled=move || at() == 0
                        on:click=back>
                        <Icon icon=Ic::Back />
                    </button>
                    <button type="button" class="icon viewer-step viewer-next" title="Next picture (Right)"
                        disabled={move || at() + 1 >= count}
                        on:click=forward>
                        <Icon icon=Ic::Forward />
                    </button>
                    <span class="viewer-count">{move || format!("{} / {count}", at() + 1)}</span>
                })}
                <button type="button" class="icon viewer-close" title="Close (Esc)" on:click=close_button>
                    <Icon icon=Ic::Close />
                </button>
            </div>
        </leptos::portal::Portal>
    }
}
