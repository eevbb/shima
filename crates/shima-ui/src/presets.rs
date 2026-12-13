//! Completion presets: the list, and the block editor with a live prompt
//! preview. Blocks reorder by dragging their handle (mouse or touch) or
//! with the arrow buttons; both follow the rules in [`crate::block_order`].

use std::collections::HashSet;
use std::time::Duration;

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_navigate, use_params_map};
use shima_protocol::Role;
use shima_protocol::connections::{ProviderKind, SamplingParam};
use shima_protocol::presets::{BlockKind, Preset, PromptBlock};
use shima_protocol::settings::UserSettings;
use shima_protocol::ws::Resource;
use uuid::Uuid;
use wasm_bindgen::JsCast;

use crate::api;
use crate::block_order::{self, Layout, Row, Slot, is_history};
use crate::inspector::PromptInspector;
use crate::socket::Socket;
use crate::ui::{Actions, FieldLabel, Ic, Icon, NumberField, PageHeader, SaveStatus, num};
use crate::util::{chosen_file, confirm};

#[component]
pub fn PresetsPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let presets = LocalResource::new(move || {
        socket.version(Resource::Presets);
        api::list_presets()
    });
    let settings = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    let error = RwSignal::new(None::<String>);
    let navigate = StoredValue::new(use_navigate());
    let open = move |p: Preset| navigate.get_value()(&format!("/presets/{}", p.id), Default::default());

    let create = move |_| {
        spawn_local(async move {
            match api::create_preset(&Preset::default_named("New preset")).await {
                Ok(p) => open(p),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let import = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            match api::import_preset(&file).await {
                Ok(p) => open(p),
                Err(e) => error.set(Some(format!("Couldn't import {}: {e}", file.name()))),
            }
        });
    };
    let use_preset = move |id: Uuid| {
        let current = settings.get_untracked().and_then(Result::ok).unwrap_or_default();
        spawn_local(async move {
            if let Err(e) = api::save_settings(&UserSettings { preset_id: Some(id), ..current }).await {
                error.set(Some(e));
            }
        });
    };

    view! {
        <div class="stack narrow">
            <PageHeader>
                <h1>"Presets"</h1>
                <Actions slot>
                    <label class="button secondary">
                        "Import"
                        <input type="file" accept=".json,application/json" hidden on:change=import />
                    </label>
                    <button on:click=create>"New preset"</button>
                </Actions>
            </PageHeader>
            <p class="muted small">"A preset decides what goes into the prompt, in what order, and the sampling settings."</p>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || {
                    let active = settings.get().and_then(Result::ok).and_then(|s| s.preset_id);
                    presets.get().map(|r| match r {
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                        Ok(list) => {
                            // With no choice saved, the first preset is used.
                            let active = active.filter(|id| list.iter().any(|p| p.id == *id)).or(list.first().map(|p| p.id));
                            view! {
                                <ul class="list card flush">
                                    {list.into_iter().map(|p| {
                                        let id = p.id;
                                        let is_active = active == Some(id);
                                        let enabled = p.blocks.iter().filter(|b| b.enabled).count();
                                        let duplicate = {
                                            let p = p.clone();
                                            move |_| {
                                                let mut copy = p.clone();
                                                copy.name = format!("{} (copy)", p.name);
                                                spawn_local(async move {
                                                    match api::create_preset(&copy).await {
                                                        Ok(p) => open(p),
                                                        Err(e) => error.set(Some(e)),
                                                    }
                                                });
                                            }
                                        };
                                        let delete = move |_| {
                                            if confirm("Delete this preset?") {
                                                spawn_local(async move {
                                                    if let Err(e) = api::delete_preset(id).await {
                                                        error.set(Some(e));
                                                    }
                                                });
                                            }
                                        };
                                        view! {
                                            <li>
                                                <div class="list-item">
                                                    <a class="grow" href=format!("/presets/{id}")>
                                                        <strong class="clamp">
                                                            {p.name.clone()}
                                                            {is_active.then(|| view! { <span class="tag">"in use"</span> })}
                                                        </strong>
                                                        <span class="muted small">{format!("{enabled} of {} blocks on", p.blocks.len())}</span>
                                                    </a>
                                                    {(!is_active).then(|| view! {
                                                        <button class="secondary small" on:click=move |_| use_preset(id)>"Use"</button>
                                                    })}
                                                    <button class="icon" title="Duplicate" on:click=duplicate><Icon icon=Ic::Copy /></button>
                                                    <a class="icon" title="Export" href=api::preset_export_url(id) download><Icon icon=Ic::Download /></a>
                                                    <button class="icon" title="Delete" on:click=delete><Icon icon=Ic::Trash /></button>
                                                </div>
                                            </li>
                                        }
                                    }).collect_view()}
                                </ul>
                            }.into_any()
                        }
                    })
                }}
            </Transition>
        </div>
    }
}

#[component]
pub fn PresetPage() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| params.read().get("id").and_then(|s| Uuid::parse_str(&s).ok()));
    move || match id.get() {
        Some(id) => {
            // Loaded once: the editor keeps its own working copy until saved.
            let preset = LocalResource::new(move || api::preset(id));
            view! {
                <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                    {move || preset.get().map(|r| match r {
                        Ok(p) => view! { <PresetEditor initial=p /> }.into_any(),
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    })}
                </Transition>
            }
            .into_any()
        }
        None => view! { <p class="muted center">"No such preset."</p> }.into_any(),
    }
}

/// An id for a new block, unique within the editor (the server keeps it).
fn local_id() -> Uuid {
    let random = || (js_sys::Math::random() * 9_007_199_254_740_992.0) as u64;
    uuid::Builder::from_random_bytes({
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&random().to_le_bytes());
        b[8..].copy_from_slice(&random().to_le_bytes());
        b
    })
    .into_uuid()
}

/// A row of the block list as rendered: blocks, the bars between depth
/// groups, and the gap where a dragged block would land.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Block(Uuid),
    Bar {
        index: usize,
        label: String,
    },
    Placeholder,
    /// The end of the chat (depth 0), as a drop target.
    End,
}

impl Item {
    fn key(&self) -> String {
        match self {
            Item::Block(id) => id.to_string(),
            Item::Bar { index, label } => format!("bar{index}:{label}"),
            Item::Placeholder => "placeholder".into(),
            Item::End => "end".into(),
        }
    }
}

/// The non-reactive half of a drag: the floating copy and where it's held.
struct DragCtx {
    ghost: Option<web_sys::HtmlElement>,
    /// Pointer y minus the block's top, at the start.
    grab_y: f64,
    last_y: f64,
    scroll: Option<IntervalHandle>,
}

/// Everything the block rows share. Rows edit the preset through it.
#[derive(Clone, Copy)]
struct Editor {
    preset: RwSignal<Preset>,
    dirty: RwSignal<bool>,
    status: RwSignal<Option<Result<&'static str, String>>>,
    expanded: RwSignal<HashSet<Uuid>>,
    layout: Memo<Layout>,
    chat_items: Memo<Vec<Item>>,
    /// The block being dragged, where it would land, and its height.
    dragging: RwSignal<Option<Uuid>>,
    slot: RwSignal<Option<Slot>>,
    height: RwSignal<f64>,
    ctx: StoredValue<Option<DragCtx>, LocalStorage>,
    list: NodeRef<leptos::html::Ul>,
}

impl Editor {
    fn edit(self, f: impl FnOnce(&mut Preset)) {
        self.preset.update(f);
        self.dirty.set(true);
        self.status.set(None);
    }

    fn edit_block(self, id: Uuid, f: impl FnOnce(&mut PromptBlock)) {
        self.edit(|p| {
            if let Some(b) = p.blocks.iter_mut().find(|b| b.id == id) {
                f(b);
            }
        });
    }

    fn set_blocks(self, blocks: Vec<PromptBlock>) {
        if self.preset.with_untracked(|p| block_order::canonical(&p.blocks) != blocks) {
            self.edit(|p| p.blocks = blocks);
        }
    }

    fn step(self, id: Uuid, dir: isize) {
        if let Some(blocks) = self.preset.with_untracked(|p| block_order::step(&p.blocks, id, dir)) {
            self.set_blocks(blocks);
        }
    }

    fn start_drag(self, id: Uuid, ev: &web_sys::PointerEvent, row: &web_sys::HtmlElement) {
        if ev.button() != 0 || self.dragging.get_untracked().is_some() {
            return;
        }
        ev.prevent_default();
        let rect = row.get_bounding_client_rect();
        let ghost =
            row.clone_node_with_deep(true).ok().and_then(|n| n.dyn_into::<web_sys::HtmlElement>().ok());
        let body = document().body();
        if let (Some(ghost), Some(body)) = (&ghost, &body) {
            let _ = ghost.class_list().add_1("drag-ghost");
            let style = web_sys::HtmlElement::style(ghost);
            let _ = style.set_property("left", &format!("{}px", rect.left()));
            let _ = style.set_property("top", &format!("{}px", rect.top()));
            let _ = style.set_property("width", &format!("{}px", rect.width()));
            let _ = body.append_child(ghost);
        }
        if let Some(body) = &body {
            let _ = body.class_list().add_1("dragging");
        }
        let y = f64::from(ev.client_y());
        // Scroll the page while the pointer is near its top or bottom edge.
        let scroll = set_interval_with_handle(move || self.auto_scroll(), Duration::from_millis(16)).ok();
        self.ctx.set_value(Some(DragCtx { ghost, grab_y: y - rect.top(), last_y: y, scroll }));
        // The placeholder takes the block's exact place, so nothing moves yet.
        self.height.set(rect.height());
        self.slot.set(block_order::current_slot(&self.layout.get_untracked(), id));
        self.dragging.set(Some(id));
    }

    fn drag_move(self, y: f64) {
        if self.dragging.get_untracked().is_none() {
            return;
        }
        self.ctx.update_value(|c| {
            if let Some(c) = c {
                c.last_y = y;
                if let Some(g) = &c.ghost {
                    let _ =
                        web_sys::HtmlElement::style(g).set_property("top", &format!("{}px", y - c.grab_y));
                }
            }
        });
        let slot = self.slot_at(y);
        if slot != self.slot.get_untracked() {
            self.slot.set(slot);
        }
    }

    fn auto_scroll(self) {
        let Some(y) = self.ctx.with_value(|c| c.as_ref().map(|c| c.last_y)) else { return };
        let Some(page) = document().query_selector(".page").ok().flatten() else { return };
        let rect = page.get_bounding_client_rect();
        const EDGE: f64 = 56.0;
        let speed = if y < rect.top() + EDGE {
            -(rect.top() + EDGE - y).min(EDGE) / 3.0
        } else if y > rect.bottom() - EDGE {
            (y - (rect.bottom() - EDGE)).min(EDGE) / 3.0
        } else {
            return;
        };
        page.scroll_by_with_x_and_y(0.0, speed);
        self.drag_move(y);
    }

    /// The slot under the pointer: before the first row whose middle is below it.
    fn slot_at(self, y: f64) -> Option<Slot> {
        let id = self.dragging.get_untracked()?;
        let list = self.list.get_untracked()?;
        let lay = self.layout.get_untracked();
        let moving_history =
            self.preset.with_untracked(|p| p.blocks.iter().any(|b| b.id == id && is_history(b)));
        let rows = list.query_selector_all("[data-row]").ok()?;
        for i in 0..rows.length() {
            let Some(el) = rows.item(i).and_then(|n| n.dyn_into::<web_sys::Element>().ok()) else { continue };
            let Some(row) = el.get_attribute("data-row") else { continue };
            let slot = if let Some(block) = row.strip_prefix("b:") {
                match Uuid::parse_str(block) {
                    Ok(b) if b != id => block_order::current_slot(&lay, b),
                    _ => None,
                }
            } else if let Some(j) = row.strip_prefix("bar:") {
                j.parse().ok().map(Slot::Chat)
            } else {
                Some(Slot::Chat(lay.chat.len()))
            };
            let Some(slot) = slot else { continue };
            if moving_history && matches!(slot, Slot::Chat(_)) {
                continue;
            }
            let rect = el.get_bounding_client_rect();
            if y < rect.top() + rect.height() / 2.0 {
                return Some(slot);
            }
        }
        Some(Slot::Top(lay.top.len()))
    }

    fn end_drag(self, commit: bool) {
        let Some(id) = self.dragging.get_untracked() else { return };
        if let Some(c) = self.ctx.try_update_value(Option::take).flatten() {
            if let Some(g) = c.ghost {
                g.remove();
            }
            if let Some(s) = c.scroll {
                s.clear();
            }
        }
        if let Some(body) = document().body() {
            let _ = body.class_list().remove_1("dragging");
        }
        let slot = self.slot.get_untracked();
        if commit
            && let Some(slot) = slot
            && let Some(blocks) = self.preset.with_untracked(|p| block_order::drop_at(&p.blocks, id, slot))
        {
            self.set_blocks(blocks);
        }
        self.slot.set(None);
        self.dragging.set(None);
    }
}

fn bar_label(row: Row, only: bool) -> String {
    match row {
        Row::Earlier if only => "the chat's messages".into(),
        Row::Earlier => "earlier messages".into(),
        Row::Messages(1) => "1 message".into(),
        Row::Messages(n) => format!("{n} messages"),
        Row::Block(_) => String::new(),
    }
}

const INFO_CARD_OVERRIDE: &str = "Character cards can come with their own system prompt and post-history \
instructions. When this is ticked, a card's version is sent instead of this block's text.\n\n\
In the card's text, {{original}} stands for this block's text, so a card can add to it rather than replace it.";
const INFO_DEPTH: &str = "Instead of its place in the list, the block is inserted between the chat's messages: \
depth 0 is after the last message, 1 before the last message, and so on.\n\n\
Text near the end of the prompt weighs more with most models, so this is good for reminders and author's notes. \
You can also drag blocks into the chat history block.";
const INFO_CONTEXT: &str = "The most tokens the prompt and the reply may use together. Older messages are left \
out to stay within it.\n\nSet it to the model's context window or less: smaller is cheaper and faster, \
larger lets the character remember more of the chat.";
const INFO_REPLY: &str = "The longest reply the model may write, in tokens (roughly ¾ of a word each). \
A reply that hits it is cut off; you can then continue it.";
const INFO_TEMPERATURE: &str = "How random the wording is. Low values pick the likeliest words (focused, \
repetitive); high values allow unlikely ones (varied, eventually incoherent).\n\nAround 0.7–1.0 suits \
roleplay. Empty uses the provider's default.";
const INFO_TOP_P: &str = "Only words among the likeliest, adding up to this probability, are considered: 0.9 \
drops the least likely tenth. Usually change temperature or this, not both. Empty uses the provider's default.";
const INFO_TOP_K: &str = "Only the K likeliest words are considered at each step. Lower is more focused. \
Not every provider accepts it; those that don't are sent nothing.";
const INFO_FREQUENCY: &str = "Positive values make the model less likely to repeat words in proportion to how \
often they already appeared. Helps with loops; too high makes the wording odd. −2 to 2, usually 0–0.5.";
const INFO_PRESENCE: &str = "Positive values make the model less likely to reuse any word that already appeared, \
nudging it towards new topics. −2 to 2, usually 0–0.5.";
const INFO_STOP: &str = "The reply ends as soon as the model writes one of these. Useful to stop a model from \
writing the user's lines, e.g. \"{{user}}:\". One per line.";
const INFO_SCAN_DEPTH: &str = "How many of the latest messages are searched for lorebook keywords. Higher finds \
more but activates entries for things mentioned long ago.";
const INFO_BUDGET: &str = "The most lorebook text added to one prompt, in tokens. When more entries activate, \
those with the highest priority (insertion order) are kept.";
const INFO_RECURSION: &str = "With recursive scanning, the text of activated entries is searched for keywords \
too, so one entry can bring in another. This limits how many rounds of that there are.";
const INFO_PROVIDER: &str = "Providers accept different settings. This shows the ones the chosen provider uses; \
settings marked \"shared\" are sent to every provider.\n\nIt starts on the provider of the connection you chat \
with. The settings are saved in the preset either way: switching connections later keeps them.";

#[component]
fn PresetEditor(initial: Preset) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let id = initial.id;
    let preset = RwSignal::new(initial);
    let layout = Memo::new(move |_| preset.with(|p| block_order::layout(&p.blocks)));
    let dragging = RwSignal::new(None::<Uuid>);
    let slot = RwSignal::new(None::<Slot>);
    let normalized = move || slot.get().map(|s| block_order::normalize(&layout.get(), s));
    let chat_items = Memo::new(move |_| {
        let lay = layout.get();
        let slot = normalized();
        let only = lay.chat.len() == 1;
        let mut items = Vec::new();
        for (j, row) in lay.chat.iter().enumerate() {
            if slot == Some(Slot::Chat(j)) {
                items.push(Item::Placeholder);
            }
            items.push(match row {
                Row::Block(id) => Item::Block(*id),
                row => Item::Bar { index: j, label: bar_label(*row, only) },
            });
        }
        if slot == Some(Slot::Chat(lay.chat.len())) {
            items.push(Item::Placeholder);
        }
        items.push(Item::End);
        items
    });
    let top_items = Memo::new(move |_| {
        let lay = layout.get();
        let slot = normalized();
        let mut items = Vec::new();
        for (i, id) in lay.top.iter().enumerate() {
            if slot == Some(Slot::Top(i)) {
                items.push(Item::Placeholder);
            }
            items.push(Item::Block(*id));
        }
        if slot == Some(Slot::Top(lay.top.len())) {
            items.push(Item::Placeholder);
        }
        items
    });
    let ed = Editor {
        preset,
        dirty: RwSignal::new(false),
        status: RwSignal::new(None),
        expanded: RwSignal::new(HashSet::new()),
        layout,
        chat_items,
        dragging,
        slot,
        height: RwSignal::new(0.0),
        ctx: StoredValue::new_local(None),
        list: NodeRef::new(),
    };
    provide_context(ed);

    let handles = [
        window_event_listener(leptos::ev::pointermove, move |ev| ed.drag_move(f64::from(ev.client_y()))),
        window_event_listener(leptos::ev::pointerup, move |_| ed.end_drag(true)),
        window_event_listener(leptos::ev::pointercancel, move |_| ed.end_drag(false)),
        window_event_listener(leptos::ev::keydown, move |ev| {
            if ev.key() == "Escape" {
                ed.end_drag(false);
            }
        }),
    ];
    on_cleanup(move || {
        ed.end_drag(false);
        for h in handles {
            h.remove();
        }
    });

    let save = move |_| {
        let current = preset.get_untracked();
        spawn_local(async move {
            match api::update_preset(id, &current).await {
                Ok(saved) => {
                    preset.set(saved);
                    ed.dirty.set(false);
                    ed.status.set(Some(Ok("Saved.")));
                }
                Err(e) => ed.status.set(Some(Err(e))),
            }
        });
    };

    let missing_markers = move || {
        preset.with(|p| {
            BlockKind::MARKERS
                .iter()
                .copied()
                .filter(|k| !p.blocks.iter().any(|b| b.kind == *k))
                .collect::<Vec<_>>()
        })
    };
    let add_kind = RwSignal::new(String::new());
    let add = move |_| {
        let kind = BlockKind::MARKERS
            .iter()
            .copied()
            .find(|k| format!("{k:?}") == add_kind.get_untracked())
            .unwrap_or(BlockKind::Custom);
        let block = PromptBlock { id: local_id(), ..PromptBlock::new(kind) };
        let new_id = block.id;
        ed.edit(|p| p.blocks.push(block));
        ed.expanded.update(|s| {
            s.insert(new_id);
        });
        add_kind.set(String::new());
    };

    // The chat to preview with: the most recent one.
    let chats = LocalResource::new(move || {
        socket.version(Resource::Chats);
        api::list_chats()
    });
    let preview_chat = RwSignal::new(None::<Uuid>);
    Effect::new(move |_| {
        if preview_chat.get_untracked().is_none()
            && let Some(Ok(list)) = chats.get()
        {
            preview_chat.set(list.first().map(|c| c.id));
        }
    });

    let lore_number = move |get: fn(&Preset) -> u32, set: fn(&mut Preset, u32)| {
        view! {
            <NumberField
                value=Signal::derive(move || preset.with(get))
                format=num::show
                parse=num::req
                on_change=move |v| ed.edit(|p| set(p, v))
            />
        }
    };

    view! {
        <div class="preset-layout">
            <div class="stack preset-main">
                <PageHeader back="/presets">
                    <input
                        class="grow title-input"
                        aria-label="Preset name"
                        prop:value=move || preset.with(|p| p.name.clone())
                        on:input=move |ev| {
                            let name = event_target_value(&ev);
                            ed.edit(|p| p.name = name);
                        }
                    />
                    <Actions slot>
                        <SaveStatus status=ed.status dirty=ed.dirty />
                        <button on:click=save disabled=move || !ed.dirty.get()>"Save"</button>
                    </Actions>
                </PageHeader>

                <section class="card">
                    <h2>"Prompt blocks"</h2>
                    <p class="hint">
                        "Blocks are sent top to bottom. Drag them by the handle to reorder (or use the arrows), and "
                        "untick to leave one out. Blocks inside the chat history are inserted between messages. "
                        "Templates can use {{char}}, {{user}}, {{description}}, {{personality}}, {{scenario}}, {{persona}}…"
                    </p>
                    <ul class="blocks" node_ref=ed.list>
                        <For each=move || top_items.get() key=Item::key children=item_view />
                    </ul>
                    <div class="row wrap">
                        <select bind:value=add_kind aria-label="Block to add">
                            <option value="">"Custom block"</option>
                            {move || missing_markers().into_iter().map(|k| view! {
                                <option value=format!("{k:?}")>{k.label()}</option>
                            }).collect_view()}
                        </select>
                        <button class="secondary" on:click=add>"Add"</button>
                    </div>
                </section>

                <SamplingSection />

                <section class="card">
                    <h2>"Lorebooks"</h2>
                    <p class="hint">"Defaults; a lorebook's own settings win."</p>
                    <div class="fields">
                        <label>
                            <FieldLabel text="Scan depth" info=INFO_SCAN_DEPTH />
                            {lore_number(|p| p.lore.scan_depth, |p, v| p.lore.scan_depth = v)}
                        </label>
                        <label>
                            <FieldLabel text="Token budget" info=INFO_BUDGET />
                            {lore_number(|p| p.lore.token_budget, |p, v| p.lore.token_budget = v)}
                        </label>
                        <label>
                            <FieldLabel text="Recursion steps" info=INFO_RECURSION />
                            {lore_number(|p| p.lore.max_recursion, |p, v| p.lore.max_recursion = v)}
                        </label>
                    </div>
                    <label class="inline">
                        <input
                            type="checkbox"
                            prop:checked=move || preset.with(|p| p.lore.recursive)
                            on:change=move |ev| {
                                let on = event_target_checked(&ev);
                                ed.edit(|p| p.lore.recursive = on);
                            }
                        />
                        "Recursive scanning: activated entries' text can activate more entries"
                    </label>
                </section>
            </div>

            <aside class="card preset-preview">
                <label>
                    "Preview with"
                    <select on:change=move |ev| preview_chat.set(Uuid::parse_str(&event_target_value(&ev)).ok())>
                        <Transition fallback=|| ()>
                            {move || chats.get().and_then(Result::ok).map(|list| {
                                if list.is_empty() {
                                    return view! { <option value="">"(no chats yet)"</option> }.into_any();
                                }
                                list.into_iter().map(|c| {
                                    let selected = preview_chat.get_untracked() == Some(c.id);
                                    view! {
                                        <option value=c.id.to_string() selected=selected>
                                            {format!("{} · {}", c.title, c.character_name)}
                                        </option>
                                    }
                                }).collect_view().into_any()
                            })}
                        </Transition>
                    </select>
                </label>
                <PromptInspector chat=preview_chat preset=Signal::derive(move || preset.get()) />
            </aside>
        </div>
    }
}

fn item_view(item: Item) -> AnyView {
    let ed = expect_context::<Editor>();
    match item {
        Item::Block(id) => view! { <BlockRow id /> }.into_any(),
        Item::Bar { index, label } => {
            view! { <li class="depth-bar" data-row=format!("bar:{index}")>{label}</li> }.into_any()
        }
        Item::Placeholder => view! {
            <li class="block-placeholder" style:height=move || format!("{}px", ed.height.get())></li>
        }
        .into_any(),
        Item::End => view! { <li class="slot-end" data-row="end"></li> }.into_any(),
    }
}

/// The blocks inserted into the chat, inside the history block.
#[component]
fn ChatRows() -> AnyView {
    let ed = expect_context::<Editor>();
    view! {
        <ul class="blocks nested">
            <For each=move || ed.chat_items.get() key=Item::key children=item_view />
        </ul>
    }
    .into_any()
}

#[component]
fn BlockRow(id: Uuid) -> impl IntoView {
    let ed = expect_context::<Editor>();
    let block = Memo::new(move |_| ed.preset.with(|p| p.blocks.iter().find(|b| b.id == id).cloned()));
    let kind = block.with_untracked(|b| b.as_ref().map(|b| b.kind)).unwrap_or(BlockKind::Custom);
    let history = kind == BlockKind::ChatHistory;
    let row = NodeRef::<leptos::html::Li>::new();
    let expanded = move || ed.expanded.with(|s| s.contains(&id));
    let toggle = move |_| {
        ed.expanded.update(|s| {
            if !s.remove(&id) {
                s.insert(id);
            }
        })
    };
    let enabled = move || block.with(|b| b.as_ref().is_some_and(|b| b.enabled));
    let name = move || {
        block.with(|b| {
            b.as_ref()
                .map(|b| if b.kind == BlockKind::Custom { b.name.clone() } else { b.kind.label().to_owned() })
                .unwrap_or_default()
        })
    };
    let badges = move || {
        block.with(|b| {
            let b = b.as_ref()?;
            let role = (!history).then(|| format!("{:?}", b.role).to_lowercase());
            let depth = b.depth.filter(|_| !history).map(|d| format!("depth {d}"));
            Some(role.into_iter().chain(depth).map(|t| view! { <span class="tag">{t}</span> }).collect_view())
        })
    };
    let remove = move |_| {
        if confirm("Remove this block?") {
            ed.edit(|p| p.blocks.retain(|b| b.id != id));
        }
    };
    let grab = move |ev: web_sys::PointerEvent| {
        if let Some(el) = row.get_untracked() {
            ed.start_drag(id, &ev, &el);
        }
    };
    // Where the drop logic finds this row: the history block by its head,
    // since its body holds the chat's rows.
    let data_row = format!("b:{id}");
    let (li_row, head_row) = if history { (None, Some(data_row)) } else { (Some(data_row), None) };

    view! {
        <li
            class="block"
            node_ref=row
            data-row=li_row
            class:disabled=move || !enabled()
            class:drag-source=move || ed.dragging.get() == Some(id)
        >
            <div class="block-head" data-row=head_row>
                <span class="handle" title="Drag to reorder" on:pointerdown=grab><Icon icon=Ic::Grip /></span>
                <input
                    type="checkbox"
                    title="Include this block"
                    prop:checked=enabled
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        ed.edit_block(id, |b| b.enabled = on);
                    }
                />
                <button class="block-name" on:click=toggle aria-expanded=move || expanded().to_string()>
                    <span class="clamp">{name}</span>
                    {badges}
                </button>
                <button class="icon" title="Move up" on:click=move |_| ed.step(id, -1)><Icon icon=Ic::Up /></button>
                <button class="icon" title="Move down" on:click=move |_| ed.step(id, 1)><Icon icon=Ic::Down /></button>
                {if history {
                    view! {
                        <button class="icon" title="The chat history can't be removed" disabled><Icon icon=Ic::Close /></button>
                    }.into_any()
                } else {
                    view! { <button class="icon" title="Remove" on:click=remove><Icon icon=Ic::Close /></button> }.into_any()
                }}
            </div>
            {move || expanded().then(|| view! { <BlockDetails id block /> })}
            {history.then(|| view! { <ChatRows /> })}
        </li>
    }
}

/// The editable fields of a block. Every input shows the block as it is
/// now (not as it was when opened), so closing and reopening, saving, or a
/// move between zones never shows stale text.
#[component]
fn BlockDetails(id: Uuid, block: Memo<Option<PromptBlock>>) -> impl IntoView {
    let ed = expect_context::<Editor>();
    let kind = block.with_untracked(|b| b.as_ref().map(|b| b.kind)).unwrap_or(BlockKind::Custom);
    if kind == BlockKind::ChatHistory {
        return view! {
            <div class="block-body">
                <p class="hint">
                    "The chat's messages go here: as many recent ones as fit the context size. Blocks inside it "
                    "are inserted between the messages, at their depth."
                </p>
            </div>
        }
        .into_any();
    }
    let get =
        move |f: fn(&PromptBlock) -> String| move || block.with(|b| b.as_ref().map(f).unwrap_or_default());
    let depth = move || block.with(|b| b.as_ref().and_then(|b| b.depth));
    // The depth to use when the block goes into the chat.
    let last_depth = RwSignal::new(depth().unwrap_or(4));
    let hint = match kind {
        BlockKind::MainPrompt | BlockKind::PostHistory => "",
        BlockKind::ExampleDialogue => "Sent once per example dialogue, as {{example}}.",
        BlockKind::LoreBefore | BlockKind::LoreAfter => "Activated lorebook entries, as {{lore}}.",
        BlockKind::Custom => "",
        _ => "Left out when the character (or persona) has nothing for it.",
    };
    let role_now = move || block.with(|b| b.as_ref().map(|b| b.role).unwrap_or_default());
    view! {
        <div class="block-body stack">
            <div class="row wrap end">
                {(kind == BlockKind::Custom).then(|| view! {
                    <label class="grow">
                        "Name"
                        <input prop:value=get(|b| b.name.clone()) on:input=move |ev| {
                            let v = event_target_value(&ev);
                            ed.edit_block(id, |b| b.name = v);
                        } />
                    </label>
                })}
                <label>
                    "Role"
                    <select on:change=move |ev| {
                        let r = Role::parse(&event_target_value(&ev)).unwrap_or_default();
                        ed.edit_block(id, |b| b.role = r);
                    }>
                        {[Role::System, Role::User, Role::Assistant].map(|r| {
                            let name = format!("{r:?}").to_lowercase();
                            view! { <option value=name.clone() selected=move || role_now() == r>{name.clone()}</option> }
                        })}
                    </select>
                </label>
            </div>
            <div class="row wrap">
                <label class="inline">
                    <input type="checkbox" prop:checked=move || depth().is_some() on:change=move |ev| {
                        let d = event_target_checked(&ev).then(|| last_depth.get_untracked());
                        ed.edit_block(id, |b| b.depth = d);
                    } />
                    <FieldLabel text="Insert inside the chat, at depth" info=INFO_DEPTH />
                </label>
                <NumberField
                    class="depth"
                    value=Signal::derive(move || depth().unwrap_or_else(|| last_depth.get()))
                    format=num::show
                    parse=num::req
                    disabled=Signal::derive(move || depth().is_none())
                    on_change=move |v| {
                        last_depth.set(v);
                        ed.edit_block(id, |b| if b.depth.is_some() { b.depth = Some(v) });
                    }
                />
            </div>
            {matches!(kind, BlockKind::MainPrompt | BlockKind::PostHistory).then(|| view! {
                <label class="inline">
                    <input
                        type="checkbox"
                        prop:checked=move || block.with(|b| b.as_ref().is_some_and(|b| b.allow_card_override))
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            ed.edit_block(id, |b| b.allow_card_override = on);
                        }
                    />
                    <FieldLabel text="Let a character card replace this" info=INFO_CARD_OVERRIDE />
                </label>
            })}
            <label>
                "Content"
                {(!hint.is_empty()).then(|| view! { <span class="hint">{hint}</span> })}
                <textarea rows=5 prop:value=get(|b| b.content.clone()) on:input=move |ev| {
                    let v = event_target_value(&ev);
                    ed.edit_block(id, |b| b.content = v);
                }></textarea>
            </label>
        </div>
    }
    .into_any()
}

/// Sampling settings, shown for one provider at a time.
#[component]
fn SamplingSection() -> impl IntoView {
    let ed = expect_context::<Editor>();
    let socket = expect_context::<Socket>();
    let preset = ed.preset;
    let connections = LocalResource::new(move || {
        socket.version(Resource::Connections);
        api::list_connections()
    });
    let settings = LocalResource::new(move || {
        socket.version(Resource::Settings);
        api::settings()
    });
    // The provider of the connection replies come from.
    let current = Memo::new(move |_| {
        let list = connections.get().and_then(Result::ok)?;
        let chosen = settings.get().and_then(Result::ok).and_then(|s| s.connection_id);
        chosen.and_then(|id| list.iter().find(|c| c.id == id)).or(list.first()).map(|c| c.provider)
    });
    let picked = RwSignal::new(None::<ProviderKind>);
    let provider = Memo::new(move |_| picked.get().or(current.get()).unwrap_or(ProviderKind::OpenAi));
    let show_all = RwSignal::new(false);

    let visible = move |param: SamplingParam| move || show_all.get() || provider.get().supports(param);
    let tag = move |param: SamplingParam| {
        move || {
            if !provider.get().supports(param) {
                Some(view! { <span class="tag warn">"not sent"</span> }.into_any())
            } else if param.shared() {
                Some(view! { <span class="tag">"shared"</span> }.into_any())
            } else {
                None
            }
        }
    };
    let opt_f64 = move |get: fn(&Preset) -> Option<f64>, set: fn(&mut Preset, Option<f64>)| {
        view! {
            <NumberField
                value=Signal::derive(move || preset.with(get))
                format=num::show_opt
                parse=num::opt
                placeholder="default"
                on_change=move |v| ed.edit(|p| set(p, v))
            />
        }
    };
    let param_field = move |param: SamplingParam,
                            label: &'static str,
                            hint: &'static str,
                            info: &'static str| {
        let input = move || match param {
            SamplingParam::Temperature => {
                opt_f64(|p| p.sampling.temperature, |p, v| p.sampling.temperature = v).into_any()
            }
            SamplingParam::TopP => opt_f64(|p| p.sampling.top_p, |p, v| p.sampling.top_p = v).into_any(),
            SamplingParam::FrequencyPenalty => {
                opt_f64(|p| p.sampling.frequency_penalty, |p, v| p.sampling.frequency_penalty = v).into_any()
            }
            SamplingParam::PresencePenalty => {
                opt_f64(|p| p.sampling.presence_penalty, |p, v| p.sampling.presence_penalty = v).into_any()
            }
            SamplingParam::TopK => view! {
                <NumberField
                    value=Signal::derive(move || preset.with(|p| p.sampling.top_k))
                    format=num::show_opt
                    parse=num::opt
                    placeholder="default"
                    on_change=move |v| ed.edit(|p| p.sampling.top_k = v)
                />
            }
            .into_any(),
            SamplingParam::Stop => ().into_any(),
        };
        view! {
            <Show when=visible(param)>
                <label>
                    <span class="row tight">
                        <FieldLabel text=label info=info />
                        {tag(param)}
                    </span>
                    {(!hint.is_empty()).then(|| view! { <span class="hint">{hint}</span> })}
                    {input()}
                </label>
            </Show>
        }
    };

    // Stop sequences, one per line: the typed text is kept (with its blank
    // lines) as long as it means the same list.
    let parse_stop = |t: &str| {
        t.lines().map(str::trim_end).filter(|l| !l.is_empty()).map(str::to_owned).collect::<Vec<_>>()
    };
    let stop_text = RwSignal::new(preset.with_untracked(|p| p.sampling.stop.join("\n")));
    Effect::new(move |_| {
        let stop = preset.with(|p| p.sampling.stop.clone());
        if stop_text.with_untracked(|t| parse_stop(t)) != stop {
            stop_text.set(stop.join("\n"));
        }
    });

    view! {
        <section class="card">
            <div class="row wrap">
                <h2 class="grow">"Sampling"</h2>
                <label class="inline">
                    <FieldLabel text="Showing for" info=INFO_PROVIDER />
                    <select aria-label="Provider" on:change=move |ev| {
                        let i: usize = event_target_value(&ev).parse().unwrap_or(0);
                        picked.set(ProviderKind::ALL.get(i).copied());
                    }>
                        {ProviderKind::ALL.iter().enumerate().map(|(i, k)| {
                            let k = *k;
                            let label = move || if current.get() == Some(k) {
                                format!("{} (current)", k.label())
                            } else {
                                k.label().to_owned()
                            };
                            view! { <option value=i.to_string() selected=move || provider.get() == k>{label}</option> }
                        }).collect_view()}
                    </select>
                </label>
            </div>
            <div class="fields">
                <label>
                    <span class="row tight"><FieldLabel text="Context size" info=INFO_CONTEXT /><span class="tag">"shared"</span></span>
                    <NumberField
                        value=Signal::derive(move || preset.with(|p| p.sampling.context_tokens))
                        format=num::show
                        parse=num::req
                        on_change=move |v| ed.edit(|p| p.sampling.context_tokens = v)
                    />
                </label>
                <label>
                    <span class="row tight"><FieldLabel text="Reply length" info=INFO_REPLY /><span class="tag">"shared"</span></span>
                    <NumberField
                        value=Signal::derive(move || preset.with(|p| p.sampling.max_tokens))
                        format=num::show
                        parse=num::req
                        on_change=move |v| ed.edit(|p| p.sampling.max_tokens = v)
                    />
                </label>
                {param_field(SamplingParam::Temperature, "Temperature", "0–2", INFO_TEMPERATURE)}
                {param_field(SamplingParam::TopP, "Top P", "0–1", INFO_TOP_P)}
                {param_field(SamplingParam::TopK, "Top K", "", INFO_TOP_K)}
                {param_field(SamplingParam::FrequencyPenalty, "Frequency penalty", "−2–2", INFO_FREQUENCY)}
                {param_field(SamplingParam::PresencePenalty, "Presence penalty", "−2–2", INFO_PRESENCE)}
            </div>
            <Show when=visible(SamplingParam::Stop)>
                <label>
                    <span class="row tight">
                        <FieldLabel text="Stop sequences" info=INFO_STOP />
                        {tag(SamplingParam::Stop)}
                    </span>
                    <textarea
                        rows=2
                        prop:value=stop_text
                        on:input=move |ev| {
                            let text = event_target_value(&ev);
                            let stop = parse_stop(&text);
                            stop_text.set(text);
                            ed.edit(|p| p.sampling.stop = stop);
                        }
                    ></textarea>
                </label>
            </Show>
            <div class="row wrap">
                <label class="inline">
                    <input type="checkbox" prop:checked=show_all on:change=move |ev| show_all.set(event_target_checked(&ev)) />
                    "Show settings this provider doesn't use"
                </label>
                <span class="hint grow">"Empty fields leave the provider's default."</span>
            </div>
        </section>
    }
}
