//! Completion presets: the list, and the block editor with a live prompt
//! preview. Blocks reorder by dragging their handle (mouse or touch) or
//! with the arrow buttons; both follow the rules in [`crate::block_order`].

use std::collections::HashSet;
use std::time::Duration;

use futures::FutureExt;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;
use shima_protocol::Role;
use shima_protocol::connections::{ProviderKind, SamplingParam};
use shima_protocol::presets::{
    BlockKind, NamesInPrompt, Preset, PromptBlock, Reasoning, ReplySettings, TokensRequest,
};
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;
use wasm_bindgen::JsCast;

use crate::api;
use crate::autosave::{Autosave, AutosaveBar, Spec, download_saved};
use crate::block_order::{self, Layout, Row, Slot, is_history};
use crate::chats::{cast_avatar, chat_list};
use crate::dialog::{Yes, confirm};
use crate::fold::Fold;
use crate::inspector::PromptInspector;
use crate::list::{BY_USE, ListBar, Listing, Pager, no_match};
use crate::panel::links;
use crate::recent::recent;
use crate::regexes::RegexPicker;
use crate::socket::Socket;
use crate::tokens::token_counts;
use crate::ui::{
    Actions, Choose, Field, FieldLabel, Hint, Ic, Icon, Info, Lead, ListInput, NumberField, PageHeader, Pick,
    RangeField, Stepper, num, rich,
};
use crate::util::{chosen_file, new_id};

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
    let links = links();
    let open = move |p: Preset| links.go(&format!("/presets/{}", p.id));
    let recent = recent();
    let listing = Listing::new("presets", BY_USE, 100);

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
        spawn_local(async move {
            if let Err(e) = api::update_settings(|s| s.preset_id = Some(id)).await {
                error.set(Some(e));
            }
        });
    };

    view! {
        <div class="stack narrow">
            <PageHeader>
                <h1>"Presets"</h1>
                <Actions slot>
                    <label class="button secondary" title="Import a preset: one exported from shima, or a SillyTavern Chat Completion preset">
                        "Import"
                        <input type="file" accept=".json,application/json" hidden on:change=import />
                    </label>
                    <button on:click=create>"New preset"</button>
                </Actions>
            </PageHeader>
            <p class="muted small">"A preset decides what goes into the prompt, in what order, and the sampling settings."</p>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {move || presets.get().and_then(Result::ok).is_some_and(|l| !l.is_empty()).then(|| view! { <ListBar listing what="presets" /> })}
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || {
                    let active = settings.get().and_then(Result::ok).and_then(|s| s.preset_id);
                    presets.get().map(|r| match r {
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                        Ok(mut list) => {
                            // With no choice saved, the first preset is used.
                            let active = active.filter(|id| list.iter().any(|p| p.id == *id)).or(list.first().map(|p| p.id));
                            recent.sort(&mut list, Used::Preset, |p| p.id, active);
                            if listing.sort() == "name" {
                                list.sort_by_cached_key(|p| p.name.to_lowercase());
                            }
                            listing.search(&mut list, |p| vec![p.name.clone()]);
                            if list.is_empty() {
                                return no_match(listing).into_any();
                            }
                            let (list, total) = listing.page(list);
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
                                            confirm("Delete this preset?", Yes::Danger("Delete"), move || {
                                                spawn_local(async move {
                                                    if let Err(e) = api::delete_preset(id).await {
                                                        error.set(Some(e));
                                                    }
                                                });
                                            });
                                        };
                                        view! {
                                            <li>
                                                <div class="list-item">
                                                    <a class="grow" href=links.to(&format!("/presets/{id}"))>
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
                                                    <a class="icon" title="Export" href=api::preset_export_url(id) download on:click=download_saved()><Icon icon=Ic::Download /></a>
                                                    <button class="icon" title="Delete" on:click=delete><Icon icon=Ic::Trash /></button>
                                                </div>
                                            </li>
                                        }
                                    }).collect_view()}
                                </ul>
                                <Pager listing total />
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
            // Loaded once: the editor keeps its own copy, saved as it changes
            // (and changes made elsewhere are merged into it).
            let preset = LocalResource::new(move || api::preset(id));
            view! {
                <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                    {move || preset.get().map(|r| match r {
                        Ok(p) => view! { <PresetEditor initial=p.value version=p.version /> }.into_any(),
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    })}
                </Transition>
            }
            .into_any()
        }
        None => view! { <p class="muted center">"No such preset."</p> }.into_any(),
    }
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
    /// Blocks closed for the drag, to open again after it.
    reopen: Vec<Uuid>,
}

/// Everything the block rows share. Rows edit the preset through it.
#[derive(Clone, Copy)]
struct Editor {
    preset: RwSignal<Preset>,
    expanded: RwSignal<HashSet<Uuid>>,
    layout: Memo<Layout>,
    chat_items: Memo<Vec<Item>>,
    /// The block being dragged, where it would land, and its height.
    dragging: RwSignal<Option<Uuid>>,
    slot: RwSignal<Option<Slot>>,
    height: RwSignal<f64>,
    ctx: StoredValue<Option<DragCtx>, LocalStorage>,
    /// A press on a title bar that becomes a drag once the pointer moves.
    pressed: StoredValue<Option<Pressed>, LocalStorage>,
    /// A drag just ended: the click that follows isn't a click on the title.
    dragged: StoredValue<bool>,
    list: NodeRef<leptos::html::Ul>,
}

struct Pressed {
    id: Uuid,
    x: f64,
    y: f64,
    row: web_sys::HtmlElement,
}

/// How far a pressed title bar moves before it's a drag rather than a click.
const DRAG_THRESHOLD: f64 = 5.0;

impl Editor {
    fn edit(self, f: impl FnOnce(&mut Preset)) {
        self.preset.update(f);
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

    /// A press on the grip: the drag starts at once (and on touch too).
    fn grab(self, id: Uuid, ev: &web_sys::PointerEvent, row: &web_sys::HtmlElement) {
        if ev.button() != 0 || self.ctx.with_value(Option::is_some) {
            return;
        }
        ev.prevent_default();
        self.start_drag(id, f64::from(ev.client_y()), row);
    }

    /// A press on the title bar: a drag once the pointer moves, else a click.
    /// Not on touch, where moving a finger there scrolls the page.
    fn press(self, id: Uuid, ev: &web_sys::PointerEvent, row: &web_sys::HtmlElement) {
        self.dragged.set_value(false);
        if ev.button() != 0 || ev.pointer_type() == "touch" || self.ctx.with_value(Option::is_some) {
            return;
        }
        // Checkboxes, inputs and the icon buttons keep their own behavior.
        let on_control = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|t| t.closest("input, select, textarea, button.icon, .handle").ok().flatten())
            .is_some();
        if on_control {
            return;
        }
        let (x, y) = (f64::from(ev.client_x()), f64::from(ev.client_y()));
        self.pressed.set_value(Some(Pressed { id, x, y, row: row.clone() }));
    }

    /// Open blocks close for the drag (the chat history closes the blocks
    /// in it), so what's dragged is the title; they reopen when dropped.
    fn start_drag(self, id: Uuid, y: f64, row: &web_sys::HtmlElement) {
        let history = self.preset.with_untracked(|p| p.blocks.iter().any(|b| b.id == id && is_history(b)));
        let lay = self.layout.get_untracked();
        let closing: Vec<Uuid> = self.expanded.with_untracked(|open| {
            let inside = lay.chat.iter().filter(|_| history).filter_map(|r| match r {
                Row::Block(b) => Some(*b),
                _ => None,
            });
            std::iter::once(id).chain(inside).filter(|b| open.contains(b)).collect()
        });
        self.ctx.set_value(Some(DragCtx {
            ghost: None,
            grab_y: 0.0,
            last_y: y,
            scroll: None,
            reopen: closing.clone(),
        }));
        if closing.is_empty() {
            self.begin_drag(id, y, row);
            return;
        }
        // Dragging from now: they close at once, not folding.
        if let Some(body) = document().body() {
            let _ = body.class_list().add_1("dragging");
        }
        self.expanded.update(|open| {
            for b in &closing {
                open.remove(b);
            }
        });
        // Measure once the page shows them closed (unless let go by then).
        let row = row.clone();
        request_animation_frame(move || {
            let Some(last_y) = self.ctx.with_value(|c| c.as_ref().map(|c| c.last_y)) else { return };
            self.begin_drag(id, y, &row);
            self.drag_move(last_y);
        });
    }

    /// `y` is where the block was pressed.
    fn begin_drag(self, id: Uuid, y: f64, row: &web_sys::HtmlElement) {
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
        // Scroll the page while the pointer is near its top or bottom edge.
        let scroll = set_interval_with_handle(move || self.auto_scroll(), Duration::from_millis(16)).ok();
        let grab_y = (y - rect.top()).clamp(0.0, rect.height());
        self.ctx.update_value(|c| {
            if let Some(c) = c {
                c.ghost = ghost;
                c.grab_y = grab_y;
                c.scroll = scroll;
            }
        });
        // The placeholder takes the block's exact place, so nothing moves yet.
        self.height.set(rect.height());
        self.slot.set(block_order::current_slot(&self.layout.get_untracked(), id));
        self.dragging.set(Some(id));
    }

    fn pointer_move(self, x: f64, y: f64) {
        let start = self.pressed.with_value(|p| {
            p.as_ref()
                .filter(|p| (p.x - x).hypot(p.y - y) > DRAG_THRESHOLD)
                .map(|p| (p.id, p.y, p.row.clone()))
        });
        if let Some((id, press_y, row)) = start {
            self.pressed.set_value(None);
            self.start_drag(id, press_y, &row);
        }
        self.drag_move(y);
    }

    fn drag_move(self, y: f64) {
        self.ctx.update_value(|c| {
            if let Some(c) = c {
                c.last_y = y;
                if let Some(g) = &c.ghost {
                    let _ =
                        web_sys::HtmlElement::style(g).set_property("top", &format!("{}px", y - c.grab_y));
                }
            }
        });
        if self.dragging.get_untracked().is_none() {
            return;
        }
        let slot = self.slot_at(y);
        if slot != self.slot.get_untracked() {
            self.slot.set(slot);
        }
    }

    fn auto_scroll(self) {
        const EDGE: f64 = 56.0;
        let Some(y) = self.ctx.with_value(|c| c.as_ref().map(|c| c.last_y)) else { return };
        let Some(page) = document().query_selector(".page").ok().flatten() else { return };
        let rect = page.get_bounding_client_rect();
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
        self.pressed.set_value(None);
        let Some(c) = self.ctx.try_update_value(Option::take).flatten() else { return };
        if let Some(g) = c.ghost {
            g.remove();
        }
        if let Some(s) = c.scroll {
            s.clear();
        }
        if let Some(body) = document().body() {
            let _ = body.class_list().remove_1("dragging");
        }
        // What closed for the drag opens again.
        if !c.reopen.is_empty() {
            self.expanded.update(|open| open.extend(c.reopen));
        }
        let Some(id) = self.dragging.get_untracked() else { return };
        self.dragged.set_value(true);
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

/// The icon of a standard block: where its text comes from.
fn kind_icon(kind: BlockKind) -> Ic {
    match kind {
        // The preset's own instructions (a card can replace the first two).
        BlockKind::MainPrompt | BlockKind::PostHistory | BlockKind::GroupNudge => Ic::Document,
        // The character's fields.
        BlockKind::Description
        | BlockKind::Personality
        | BlockKind::Scenario
        | BlockKind::ExampleDialogue => Ic::Characters,
        BlockKind::Persona => Ic::UserCircle,
        BlockKind::ChatHistory | BlockKind::Summary => Ic::Chats,
        BlockKind::LoreBefore | BlockKind::LoreAfter => Ic::Lorebooks,
        BlockKind::Custom => Ic::Edit,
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
In the card's text, `{{original}}` stands for this block's text, so a card can add to it rather than replace it.";
const INFO_DEPTH: &str = "Instead of its place in the list, the block is inserted between the chat's messages: \
depth 0 is after the last message, 1 before the last message, and so on.\n\n\
Text near the end of the prompt weighs more with most models, so this is good for reminders and author's notes. \
You can also drag blocks into the chat history block.";
const INFO_CONTEXT: &str = "The most tokens the prompt and the reply may use together. Older messages are left \
out to stay within it.\n\nSet it to the model's context window or less: smaller is cheaper and faster, \
larger lets the character remember more of the chat.";
const INFO_REPLY: &str = "The longest reply the model may write, in tokens. \
A reply that hits it is cut off.";
const INFO_TEMPERATURE: &str = "How random the wording is. Low values pick the likeliest words (focused, \
repetitive); high values allow unlikely ones (varied, eventually incoherent).\n\nAround 0.7–1.0 suits \
roleplay. Empty uses the provider's default.";
const INFO_TOP_P: &str = "Only words among the likeliest, adding up to this probability, are considered: 0.9 \
drops the least likely tenth. Usually change temperature or this, not both. Empty uses the provider's default.";
const INFO_TOP_K: &str = "Only the K likeliest words are considered at each step. Lower is more focused.";
const INFO_FREQUENCY: &str = "Positive values make the model less likely to repeat words in proportion to how \
often they already appeared. Helps with loops; too high makes the wording odd. −2 to 2, usually 0–0.5.";
const INFO_PRESENCE: &str = "Positive values make the model less likely to reuse any word that already appeared, \
nudging it toward new topics. −2 to 2, usually 0–0.5.";
const INFO_STOP: &str = "The reply ends as soon as the model writes one of these. Useful to stop a model from \
writing the user's lines, e.g. `{{user}}:`.";
const INFO_SCAN_DEPTH: &str = "How many of the latest messages are searched for lorebook keywords. Higher finds \
more but activates entries for things mentioned long ago.";
const INFO_BUDGET: &str = "The most lorebook text added to one prompt, in tokens. When more entries activate, \
those with the highest priority (insertion order) are kept.";
const INFO_RECURSION: &str = "With recursive scanning, the text of activated entries is searched for keywords \
too, so one entry can bring in another. This limits how many rounds of that there are.";
const INFO_REASONING: &str = "How much reasoning the model does before it replies. More can mean better replies, \
but they take longer and cost more.\n\n\
Off gives the lowest level for models where reasoning can't be turned off. Models without reasoning ignore \
this setting.";
const INFO_SHOW_REASONING: &str = "Ask for the model's thoughts and keep them with each reply, folded above it. \
Some models only give a summary, and some none at all.";
const INFO_SUMMARY_PROMPT: &str = "What the model that writes summaries is asked. It gets only the messages \
to summarize, as “Name: text”, or the summaries to combine.\n\n`{{char}}` and `{{user}}` work here.";
const INFO_SUMMARY_AUTO: &str = "Summarize older messages just before the prompt runs out of room for them, \
and send the summary in their place. Until then, messages are sent in full. Summaries are written \
after a reply.";
const INFO_MAX_CONTENT: &str = "How many tokens of messages each summary is written from. The summary is then \
sent in place of all those messages.\n\nBigger means fewer summaries, but each one \
replaces more messages at once.";
const INFO_MAX_LENGTH: &str = "The reply length limit for writing a summary. A summary that doesn't fit is cut \
short and marked as such.";
const INFO_MAX_TOTAL: &str = "Once all the summaries take more than this, the oldest summaries are themselves \
summarized into one.";
const INFO_STREAM: &str = "Show the reply as it's written. Off, it appears all at once when it's done.";
const INFO_NAMES: &str = "Each chat message is sent as \"Name: message\". This helps some models tell who said what, \
but makes others write names too. \"With several characters\" sends names only in chats with more than one.";
const INFO_STRIP_NAME: &str = "Some models start their reply with the character's name, like \"Aki: Hello!\". \
This removes it.";
const INFO_SQUASH: &str = "Blocks sent one after another as system messages are joined into one. Some models \
handle one system message better than several.";
const INFO_PROVIDER: &str = "Providers accept different settings. This shows the ones the chosen provider uses; \
settings marked \"all providers\" are sent to every one.";

#[component]
fn PresetEditor(mut initial: Preset, version: Option<String>) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let id = initial.id;
    // The chat history has no switch: it's always sent.
    for b in initial.blocks.iter_mut().filter(|b| is_history(b)) {
        b.enabled = true;
    }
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
        expanded: RwSignal::new(HashSet::new()),
        layout,
        chat_items,
        dragging,
        slot,
        height: RwSignal::new(0.0),
        ctx: StoredValue::new_local(None),
        pressed: StoredValue::new_local(None),
        dragged: StoredValue::new(false),
        list: NodeRef::new(),
    };
    provide_context(ed);

    let handles = [
        window_event_listener(leptos::ev::pointermove, move |ev| {
            ed.pointer_move(f64::from(ev.client_x()), f64::from(ev.client_y()));
        }),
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

    let auto = Autosave::new(Spec {
        label: "the preset".into(),
        resource: Some(Resource::Presets),
        version,
        read: Box::new(move || preset.get()),
        write: Box::new(move |p| {
            let _ = preset.try_set(p);
        }),
        save: Box::new(move |p, version| {
            async move { api::update_preset(id, &p, version.as_deref()).await }.boxed_local()
        }),
        load: Box::new(move || api::preset(id).boxed_local()),
    });

    let missing_markers = move || {
        preset.with(|p| {
            BlockKind::MARKERS
                .iter()
                .copied()
                .filter(|k| !p.blocks.iter().any(|b| b.kind == *k))
                .collect::<Vec<_>>()
        })
    };
    let adding = RwSignal::new(false);
    let add = move |kind: BlockKind| {
        let block = PromptBlock { id: new_id(), ..PromptBlock::new(kind) };
        let new_id = block.id;
        ed.edit(|p| p.blocks.push(block));
        ed.expanded.update(|s| {
            s.insert(new_id);
        });
        adding.set(false);
    };
    // The standard block menu closes on a click anywhere else.
    let outside = window_event_listener(leptos::ev::pointerdown, move |ev| {
        let inside = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .and_then(|t| t.closest(".add-standard").ok().flatten())
            .is_some();
        if !inside {
            adding.set(false);
        }
    });
    on_cleanup(move || outside.remove());

    // The chat to preview with: the most recent one.
    let chats = chat_list(socket);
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
                        <AutosaveBar auto />
                    </Actions>
                </PageHeader>

                <section class="card stack">
                    <h2>"Prompt blocks"</h2>
                    <Hint text="Blocks are sent top to bottom. Drag one by its title bar or grip to reorder it (or use \
                        the arrows), and untick it to leave it out. Blocks inside the chat history are inserted between \
                        messages. Templates can use `{{char}}`, `{{user}}`, `{{description}}`, `{{personality}}`, \
                        `{{scenario}}`, `{{persona}}`…" />
                    <ul class="blocks" node_ref=ed.list>
                        <For each=move || top_items.get() key=Item::key children=item_view />
                    </ul>
                    <div class="row wrap">
                        <button class="secondary" on:click=move |_| add(BlockKind::Custom)>
                            <Icon icon=Ic::Plus />
                            "Custom block"
                        </button>
                        <div class="menu add-standard">
                            <button
                                class="secondary"
                                class:active=adding
                                aria-expanded=move || adding.get().to_string()
                                on:click=move |_| adding.update(|v| *v = !*v)
                            >
                                <Icon icon=Ic::Plus />
                                "Standard block"
                                <Icon icon=Ic::Chevron />
                            </button>
                            {move || adding.get().then(|| {
                                let missing = missing_markers();
                                view! {
                                    <div class="menu-items left" role="menu">
                                        {if missing.is_empty() {
                                            view! {
                                                <p class="hint menu-note">
                                                    "Every standard block is in this preset already. Each can be used once."
                                                </p>
                                            }.into_any()
                                        } else {
                                            missing.into_iter().map(|k| view! {
                                                <button class="menu-item" role="menuitem" on:click=move |_| add(k)>
                                                    <Icon icon=kind_icon(k) />
                                                    {k.label()}
                                                </button>
                                            }).collect_view().into_any()
                                        }}
                                    </div>
                                }
                            })}
                        </div>
                    </div>
                </section>

                <SamplingSection />

                <SummarySection />

                <section class="card stack">
                    <h2>"Regexes"</h2>
                    <p class="hint">"Used in chats with this preset, after the global ones."</p>
                    <RegexPicker
                        selected=Signal::derive(move || preset.with(|p| p.regexes.clone()))
                        on_change=move |uses| ed.edit(|p| p.regexes = uses)
                    />
                </section>

                <section class="card stack">
                    <h2>"Lorebooks"</h2>
                    <p class="hint">"Defaults; a lorebook's own settings win."</p>
                    <div class="fields">
                        <Field label="Scan depth" info=INFO_SCAN_DEPTH hint="Messages">
                            {lore_number(|p| p.lore.scan_depth, |p, v| p.lore.scan_depth = v)}
                        </Field>
                        <Field label="Token budget" info=INFO_BUDGET>
                            {lore_number(|p| p.lore.token_budget, |p, v| p.lore.token_budget = v)}
                        </Field>
                        <Field label="Recursion steps" info=INFO_RECURSION hint="If recursive">
                            {lore_number(|p| p.lore.max_recursion, |p, v| p.lore.max_recursion = v)}
                        </Field>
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

            <aside class="card stack preset-preview">
                <Field label="Preview with" group=true>
                    <Choose
                        label="Preview with"
                        search="Search chats"
                        none="Choose a chat"
                        items=Signal::derive(move || {
                            chats.get().and_then(Result::ok).unwrap_or_default().into_iter().map(|c| Pick {
                                key: c.id.to_string(),
                                detail: Some(c.names()),
                                lead: Some(Lead::Avatar {
                                    url: c.lead().and_then(|l| cast_avatar(c.id, l)),
                                    name: c.lead().map(|l| l.name.clone()).unwrap_or_default(),
                                }),
                                title: c.title,
                            }).collect::<Vec<_>>()
                        })
                        current=Signal::derive(move || preview_chat.get().map(|id| id.to_string()))
                        on_pick=move |key: String| preview_chat.set(Uuid::parse_str(&key).ok())
                        empty=Signal::derive(|| "No chats yet.".to_owned())
                    />
                </Field>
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
        // The click that ends a drag from the title isn't a click on it.
        if ed.dragged.get_value() {
            ed.dragged.set_value(false);
            return;
        }
        ed.expanded.update(|s| {
            if !s.remove(&id) {
                s.insert(id);
            }
        });
    };
    let enabled = move || block.with(|b| b.as_ref().is_some_and(|b| b.enabled));
    // Standard blocks show what they are (an icon and their kind, in a
    // pill); custom ones their own name.
    let name = move || {
        if kind == BlockKind::Custom {
            let name = block.with(|b| b.as_ref().map(|b| b.name.clone()).unwrap_or_default());
            let name = if name.trim().is_empty() { "(unnamed)".to_owned() } else { name };
            view! { <span class="clamp">{name}</span> }.into_any()
        } else {
            view! {
                <span class="kind-pill">
                    <Icon icon=kind_icon(kind) />
                    <span class="clamp">{kind.label()}</span>
                </span>
            }
            .into_any()
        }
    };
    let badges = move || {
        block.with(|b| {
            let b = b.as_ref().filter(|_| !history)?;
            let role = format!("{:?}", b.role).to_lowercase();
            let depth = b.depth.map(|d| view! { <span class="tag">{format!("depth {d}")}</span> });
            Some(view! {
                <span class=format!("tag role-{role}")>{role.clone()}</span>
                {depth}
            })
        })
    };
    let remove = move |_| {
        confirm("Remove this block?", Yes::Danger("Remove"), move || {
            ed.edit(|p| p.blocks.retain(|b| b.id != id));
        });
    };
    let grab = move |ev: web_sys::PointerEvent| {
        if let Some(el) = row.get_untracked() {
            ed.grab(id, &ev, &el);
        }
    };
    let press = move |ev: web_sys::PointerEvent| {
        if let Some(el) = row.get_untracked() {
            ed.press(id, &ev, &el);
        }
    };
    // Where the drop logic finds this row: the history block by its head,
    // since its body holds the chat's rows.
    let data_row = format!("b:{id}");
    let (li_row, head_row) = if history { (None, Some(data_row)) } else { (Some(data_row), None) };

    view! {
        <li
            class=if kind == BlockKind::Custom { "block custom" } else { "block standard" }
            node_ref=row
            data-row=li_row
            class:disabled=move || !enabled()
            class:drag-source=move || ed.dragging.get() == Some(id)
        >
            <div class="block-head" data-row=head_row on:pointerdown=press>
                <span class="handle" title="Drag to reorder" on:pointerdown=grab><Icon icon=Ic::Grip /></span>
                // The chat history is always sent, and always open: it holds blocks.
                {if history {
                    view! {
                        <span class="check-spacer" aria-hidden="true"></span>
                        <span class="block-name static">{name}</span>
                    }.into_any()
                } else {
                    view! {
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
                            {name}
                            {badges}
                        </button>
                    }.into_any()
                }}
                <button class="icon" title="Move up" on:click=move |_| ed.step(id, -1)><Icon icon=Ic::Up /></button>
                <button class="icon" title="Move down" on:click=move |_| ed.step(id, 1)><Icon icon=Ic::Down /></button>
                {if history {
                    view! { <span class="icon-spacer" aria-hidden="true"></span> }.into_any()
                } else {
                    view! { <button class="icon" title="Remove" on:click=remove><Icon icon=Ic::Close /></button> }.into_any()
                }}
            </div>
            <Fold open=Signal::derive(move || !history && expanded())><BlockDetails id block /></Fold>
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
    let get =
        move |f: fn(&PromptBlock) -> String| move || block.with(|b| b.as_ref().map(f).unwrap_or_default());
    let depth = move || block.with(|b| b.as_ref().and_then(|b| b.depth));
    // The depth to use when the block goes into the chat.
    let last_depth = RwSignal::new(depth().unwrap_or(4));
    let hint = match kind {
        BlockKind::MainPrompt | BlockKind::PostHistory | BlockKind::Custom => "",
        BlockKind::ExampleDialogue => "Sent once per example dialogue, as `{{example}}`.",
        BlockKind::LoreBefore | BlockKind::LoreAfter => "Activated lorebook entries, as `{{lore}}`.",
        BlockKind::GroupNudge => "Sent only in chats with several characters.",
        BlockKind::Summary => "Summaries of the messages left out, as `{{summary}}`.",
        _ => "Left out when the character (or persona) has nothing for it.",
    };
    let role_now = move || block.with(|b| b.as_ref().map(|b| b.role).unwrap_or_default());
    let counted = token_counts(move || TokensRequest {
        texts: vec![block.with(|b| b.as_ref().map(|b| b.content.clone()).unwrap_or_default())],
        character: None,
    });
    view! {
        <div class="block-body stack">
            <div class="fields">
                {(kind == BlockKind::Custom).then(|| view! {
                    <Field label="Name">
                        <input prop:value=get(|b| b.name.clone()) on:input=move |ev| {
                            let v = event_target_value(&ev);
                            ed.edit_block(id, |b| b.name = v);
                        } />
                    </Field>
                })}
                <Field label="Role">
                    <select on:change=move |ev| {
                        let r = Role::parse(&event_target_value(&ev)).unwrap_or_default();
                        ed.edit_block(id, |b| b.role = r);
                    }>
                        {[Role::System, Role::User, Role::Assistant].map(|r| {
                            let name = format!("{r:?}").to_lowercase();
                            view! { <option value=name.clone() selected=move || role_now() == r>{name.clone()}</option> }
                        })}
                    </select>
                </Field>
            </div>
            <div class="row wrap">
                <label class="inline">
                    <input type="checkbox" prop:checked=move || depth().is_some() on:change=move |ev| {
                        let d = event_target_checked(&ev).then(|| last_depth.get_untracked());
                        ed.edit_block(id, |b| b.depth = d);
                    } />
                    <FieldLabel text="Insert inside the chat, at depth" info=INFO_DEPTH />
                </label>
                <Stepper
                    label=Some("Depth".to_owned())
                    value=Signal::derive(move || depth().unwrap_or_else(|| last_depth.get()))
                    disabled=Signal::derive(move || depth().is_none())
                    max=999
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
            <Field label="Content">
                <textarea class="fold-empty" placeholder=" " rows=5 prop:value=get(|b| b.content.clone()) on:input=move |ev| {
                    let v = event_target_value(&ev);
                    ed.edit_block(id, |b| b.content = v);
                }></textarea>
                <span class="field-foot">
                    <span class="hint grow">{rich(hint)}</span>
                    <span class="hint nowrap" title="Before macros are filled in">
                        {move || counted.with(|c| c.as_ref().map(|c| c.label(c.counts.counts.first().copied().unwrap_or(0))))}
                    </span>
                </span>
            </Field>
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
                Some(view! { <span class="tag">"all providers"</span> }.into_any())
            } else {
                None
            }
        }
    };
    // The range the provider shown takes; the widest for one it doesn't use.
    let range_of = move |param: SamplingParam| {
        let p = provider.get();
        let range = if p.supports(param) { param.range(p) } else { param.widest_range() };
        range.unwrap_or((0.0, 1.0))
    };
    let ranged = move |param: SamplingParam,
                       label: &'static str,
                       get: fn(&Preset) -> Option<f64>,
                       set: fn(&mut Preset, Option<f64>)| {
        view! {
            <RangeField
                value=Signal::derive(move || preset.with(get))
                range=Signal::derive(move || range_of(param))
                label=Some(label.to_owned())
                on_change=move |v| ed.edit(|p| set(p, v))
            />
        }
        .into_any()
    };
    let param_field = move |param: SamplingParam, label: &'static str, info: &'static str| {
        let input = move || match param {
            SamplingParam::Temperature => {
                ranged(param, label, |p| p.sampling.temperature, |p, v| p.sampling.temperature = v)
            }
            SamplingParam::TopP => ranged(param, label, |p| p.sampling.top_p, |p, v| p.sampling.top_p = v),
            SamplingParam::FrequencyPenalty => ranged(
                param,
                label,
                |p| p.sampling.frequency_penalty,
                |p, v| p.sampling.frequency_penalty = v,
            ),
            SamplingParam::PresencePenalty => {
                ranged(param, label, |p| p.sampling.presence_penalty, |p, v| p.sampling.presence_penalty = v)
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
        let hint = Signal::derive(move || {
            param
                .range(provider.get())
                .map(|(lo, hi)| format!("{} to {}", num_text(lo), num_text(hi)))
                .unwrap_or_default()
        });
        let class = if param == SamplingParam::TopK { "" } else { "wide" };
        view! {
            <Show when=visible(param)>
                <Field label info hint badge=tag(param) class group=true>
                    {input()}
                </Field>
            </Show>
        }
    };

    view! {
        <section class="card stack">
            <h2>"Sampling"</h2>
            <p class="hint">"Empty fields leave the provider's default."</p>
            <div class="fields two">
                <Field label="Showing settings for" info=INFO_PROVIDER>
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
                </Field>
            </div>
            <label class="inline">
                <input type="checkbox" prop:checked=show_all on:change=move |ev| show_all.set(event_target_checked(&ev)) />
                "Show settings this provider doesn't use"
            </label>
            <div class="fields">
                <Field label="Context size" info=INFO_CONTEXT hint="Tokens" badge=|| view! { <span class="tag">"all providers"</span> }>
                    <NumberField
                        value=Signal::derive(move || preset.with(|p| p.sampling.context_tokens))
                        format=num::show
                        parse=num::req
                        on_change=move |v| ed.edit(|p| p.sampling.context_tokens = v)
                    />
                </Field>
                <Field label="Reply length" info=INFO_REPLY hint="Tokens" badge=|| view! { <span class="tag">"all providers"</span> }>
                    <NumberField
                        value=Signal::derive(move || preset.with(|p| p.sampling.max_tokens))
                        format=num::show
                        parse=num::req
                        on_change=move |v| ed.edit(|p| p.sampling.max_tokens = v)
                    />
                </Field>
                {param_field(SamplingParam::Temperature, "Temperature", INFO_TEMPERATURE)}
                {param_field(SamplingParam::TopP, "Top P", INFO_TOP_P)}
                {param_field(SamplingParam::TopK, "Top K", INFO_TOP_K)}
                {param_field(SamplingParam::FrequencyPenalty, "Frequency penalty", INFO_FREQUENCY)}
                {param_field(SamplingParam::PresencePenalty, "Presence penalty", INFO_PRESENCE)}
            </div>
            <Show when=visible(SamplingParam::Stop)>
                <Field label="Stop sequences" info=INFO_STOP badge=tag(SamplingParam::Stop) group=true>
                    <ListInput
                        items=Signal::derive(move || preset.with(|p| p.sampling.stop.clone()))
                        on_change=move |stop| ed.edit(|p| p.sampling.stop = stop)
                        noun="stop sequence"
                        split=split_lines
                    />
                </Field>
            </Show>
        </section>
        <RepliesSection provider />
    }
}

/// How replies are asked for, and how the chat is sent.
#[component]
fn RepliesSection(provider: Memo<ProviderKind>) -> impl IntoView {
    let ed = expect_context::<Editor>();
    let preset = ed.preset;
    let check = move |get: fn(&ReplySettings) -> bool,
                      set: fn(&mut ReplySettings, bool),
                      text: &'static str,
                      info: &'static str| {
        view! {
            <label class="inline">
                <input
                    type="checkbox"
                    prop:checked=move || preset.with(|p| get(&p.reply))
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        ed.edit(|p| set(&mut p.reply, on));
                    }
                />
                <FieldLabel text info />
            </label>
        }
    };
    let reasoning = move || preset.with(|p| p.reply.reasoning);
    let names = move || preset.with(|p| p.reply.names_in_prompt);
    let not_sent = move || {
        (!provider.get().supports_reasoning()).then(|| view! { <span class="tag warn">"not sent"</span> })
    };
    view! {
        <section class="card stack">
            <h2>"Replies"</h2>
            <div class="fields">
                <Field label="Reasoning" info=INFO_REASONING badge=not_sent>
                    <select on:change=move |ev| {
                        let i: usize = event_target_value(&ev).parse().unwrap_or(0);
                        let r = Reasoning::ALL.get(i).copied().unwrap_or_default();
                        ed.edit(|p| p.reply.reasoning = r);
                    }>
                        {Reasoning::ALL.iter().enumerate().map(|(i, r)| {
                            let r = *r;
                            view! { <option value=i.to_string() selected=move || reasoning() == r>{r.label()}</option> }
                        }).collect_view()}
                    </select>
                </Field>
                <Field label="Names before messages" info=INFO_NAMES>
                    <select on:change=move |ev| {
                        let i: usize = event_target_value(&ev).parse().unwrap_or(0);
                        let n = NamesInPrompt::ALL.get(i).copied().unwrap_or_default();
                        ed.edit(|p| p.reply.names_in_prompt = n);
                    }>
                        {NamesInPrompt::ALL.iter().enumerate().map(|(i, n)| {
                            let n = *n;
                            view! { <option value=i.to_string() selected=move || names() == n>{n.label()}</option> }
                        }).collect_view()}
                    </select>
                </Field>
            </div>
            <Show when=move || reasoning() != Reasoning::Off>
                {check(|r| r.show_reasoning, |r, on| r.show_reasoning = on, "Show reasoning", INFO_SHOW_REASONING)}
            </Show>
            {check(|r| r.stream, |r, on| r.stream = on, "Stream replies as they're written", INFO_STREAM)}
            {check(|r| r.strip_char_name, |r, on| r.strip_char_name = on, "Remove the character's name from the start of replies", INFO_STRIP_NAME)}
            {check(|r| r.squash_system, |r, on| r.squash_system = on, "Merge system messages that follow each other", INFO_SQUASH)}
        </section>
    }
}

/// How the chat's earlier messages are summarized. The sizes must fit
/// the context (see `SummarySettings::problem`); what's wrong shows here
/// as you type, as saving would refuse it.
#[component]
fn SummarySection() -> impl IntoView {
    let ed = expect_context::<Editor>();
    let preset = ed.preset;
    let block =
        move || preset.with(|p| p.blocks.iter().find(|b| b.kind == BlockKind::Summary).map(|b| b.enabled));
    let add_block = move |_| ed.edit(|p| p.add_summary_block(new_id()));
    let problem =
        move || preset.with(|p| p.summaries.problem(p.sampling.context_tokens, p.sampling.max_tokens));
    // Tokens, and what that comes to of the context.
    let size = move |get: fn(&Preset) -> u32, set: fn(&mut Preset, u32)| {
        let hint = Signal::derive(move || {
            preset.with(|p| {
                let share = f64::from(get(p)) * 100.0 / f64::from(p.sampling.context_tokens.max(1));
                format!("Tokens, ≈ {share:.0}% of the context")
            })
        });
        let input = view! {
            <NumberField
                value=Signal::derive(move || preset.with(get))
                format=num::show
                parse=num::req
                on_change=move |v| ed.edit(|p| set(p, v))
            />
        };
        (hint, input)
    };
    let (content_hint, content) = size(|p| p.summaries.max_content, |p, v| p.summaries.max_content = v);
    let (length_hint, length) = size(|p| p.summaries.max_length, |p, v| p.summaries.max_length = v);
    let (total_hint, total) = size(|p| p.summaries.max_total, |p, v| p.summaries.max_total = v);
    view! {
        <section class="card stack">
            <h2>"Summaries"</h2>
            {move || match block() {
                None => view! {
                    <p class="hint warn-text row tight wrap">
                        <span class="grow">"This preset has no Summaries block, so summaries aren't sent."</span>
                        <button type="button" class="secondary small" on:click=add_block>"Add the block"</button>
                    </p>
                }.into_any(),
                Some(false) => view! {
                    <p class="hint warn-text">"The Summaries block is off, so summaries aren't sent."</p>
                }.into_any(),
                Some(true) => ().into_any(),
            }}
            <label class="inline">
                <input
                    type="checkbox"
                    prop:checked=move || preset.with(|p| p.summaries.auto)
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        ed.edit(|p| p.summaries.auto = on);
                    }
                />
                "Summarize automatically"
                <Info title="Summarize automatically" text=INFO_SUMMARY_AUTO />
            </label>
            <div class="fields">
                <Field label="Tokens summarized at once" hint=content_hint info=INFO_MAX_CONTENT>{content}</Field>
                <Field label="Summary max length" hint=length_hint info=INFO_MAX_LENGTH>{length}</Field>
                <Field label="Room for summaries" hint=total_hint info=INFO_MAX_TOTAL>{total}</Field>
            </div>
            {move || problem().map(|p| view! { <p class="error small summary-problem">{p}</p> })}
            <Field label="Instructions" info=INFO_SUMMARY_PROMPT>
                <textarea
                    rows=5
                    prop:value=move || preset.with(|p| p.summaries.prompt.clone())
                    on:input=move |ev| {
                        let text = event_target_value(&ev);
                        ed.edit(|p| p.summaries.prompt = text);
                    }
                ></textarea>
            </Field>
        </section>
    }
}

/// A range end for people: `−2`, not `-2`.
fn num_text(v: f64) -> String {
    if v < 0.0 { format!("−{}", -v) } else { v.to_string() }
}

/// Stop sequences pasted at once: one per line.
fn split_lines(text: &str) -> Vec<String> {
    text.lines().map(str::trim_end).filter(|l| !l.is_empty()).map(str::to_owned).collect()
}
