//! Completion presets: the list, and the block editor with a live prompt
//! preview. Blocks reorder by drag and drop (desktop) or ↑/↓ buttons.

use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::{use_navigate, use_params_map};
use shima_protocol::Role;
use shima_protocol::presets::{BlockKind, Preset, PromptBlock};
use shima_protocol::settings::UserSettings;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::inspector::PromptInspector;
use crate::socket::Socket;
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
            <div class="row wrap">
                <h1 class="grow">"Presets"</h1>
                <label class="button secondary">
                    "Import"
                    <input type="file" accept=".json,application/json" hidden on:change=import />
                </label>
                <button on:click=create>"New preset"</button>
            </div>
            <p class="muted small">"A preset decides what goes into the prompt, in what order, and the sampling settings."</p>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <Suspense fallback=|| view! { <p class="muted">"Loading…"</p> }>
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
                                                    <button class="icon" title="Duplicate" on:click=duplicate>"⧉"</button>
                                                    <a class="icon small-icon" title="Export" href=api::preset_export_url(id) download>"⤓"</a>
                                                    <button class="icon" title="Delete" on:click=delete>"✕"</button>
                                                </div>
                                            </li>
                                        }
                                    }).collect_view()}
                                </ul>
                            }.into_any()
                        }
                    })
                }}
            </Suspense>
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
                <Suspense fallback=|| view! { <p class="muted">"Loading…"</p> }>
                    {move || preset.get().map(|r| match r {
                        Ok(p) => view! { <PresetEditor initial=p /> }.into_any(),
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    })}
                </Suspense>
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

/// Move the block `from` to where `to` is.
fn move_block(p: &mut Preset, from: Uuid, to: Uuid) {
    let (Some(i), Some(j)) =
        (p.blocks.iter().position(|b| b.id == from), p.blocks.iter().position(|b| b.id == to))
    else {
        return;
    };
    let block = p.blocks.remove(i);
    p.blocks.insert(j, block);
}

fn parse_opt<T: std::str::FromStr>(s: &str) -> Result<Option<T>, ()> {
    match s.trim() {
        "" => Ok(None),
        s => s.parse().map(Some).map_err(|_| ()),
    }
}

#[component]
fn PresetEditor(initial: Preset) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let id = initial.id;
    let preset = RwSignal::new(initial);
    let dirty = RwSignal::new(false);
    let status = RwSignal::new(None::<Result<&'static str, String>>);
    let edit = move |f: &dyn Fn(&mut Preset)| {
        preset.update(|p| f(p));
        dirty.set(true);
        status.set(None);
    };

    let save = move |_| {
        let current = preset.get_untracked();
        spawn_local(async move {
            match api::update_preset(id, &current).await {
                Ok(saved) => {
                    preset.set(saved);
                    dirty.set(false);
                    status.set(Some(Ok("Saved.")));
                }
                Err(e) => status.set(Some(Err(e))),
            }
        });
    };

    // Drag and drop: the block being dragged, and the one it's over.
    let dragging = RwSignal::new(None::<Uuid>);
    let over = RwSignal::new(None::<Uuid>);
    let dnd = Dnd { dragging, over };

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
        let kind = match add_kind.get_untracked().as_str() {
            "" | "custom" => BlockKind::Custom,
            other => BlockKind::MARKERS
                .iter()
                .copied()
                .find(|k| format!("{k:?}") == other)
                .unwrap_or(BlockKind::Custom),
        };
        edit(&|p| {
            let block = PromptBlock { id: local_id(), ..PromptBlock::new(kind) };
            p.blocks.push(block);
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

    let initial = preset.get_untracked();
    let number_field =
        move |label: &'static str, hint: &'static str, value: String, set: fn(&mut Preset, &str) -> bool| {
            let invalid = RwSignal::new(false);
            view! {
                <label class="grow">
                    {label}
                    <span class="hint">{hint}</span>
                    <input
                        inputmode="decimal"
                        prop:value=value
                        class:invalid=invalid
                        on:input=move |ev| {
                            let text = event_target_value(&ev);
                            let ok = std::cell::Cell::new(false);
                            edit(&|p| ok.set(set(p, &text)));
                            invalid.set(!ok.get());
                        }
                    />
                </label>
            }
        };
    let s = &initial.sampling;
    let fmt_opt = |v: Option<f64>| v.map(|v| v.to_string()).unwrap_or_default();

    view! {
        <div class="preset-layout">
            <div class="stack preset-main">
                <div class="row">
                    <a class="icon" href="/presets">"‹"</a>
                    <input
                        class="grow title-input"
                        prop:value=initial.name.clone()
                        on:input=move |ev| {
                            let name = event_target_value(&ev);
                            edit(&|p| p.name = name.clone());
                        }
                    />
                    <button on:click=save disabled=move || !dirty.get()>"Save"</button>
                </div>
                <div class="row small">
                    {move || match status.get() {
                        Some(Ok(m)) => view! { <span class="ok">{m}</span> }.into_any(),
                        Some(Err(e)) => view! { <span class="error">{e}</span> }.into_any(),
                        None if dirty.get() => view! { <span class="muted">"Unsaved changes"</span> }.into_any(),
                        None => ().into_any(),
                    }}
                </div>

                <section class="card">
                    <h2>"Prompt blocks"</h2>
                    <p class="hint">
                        "Blocks are sent top to bottom. Drag them to reorder (or use ↑ ↓), and untick to leave one out. "
                        "Templates can use {{char}}, {{user}}, {{description}}, {{personality}}, {{scenario}}, {{persona}}…"
                    </p>
                    <ul class="blocks">
                        <For
                            each=move || preset.with(|p| p.blocks.iter().map(|b| b.id).collect::<Vec<_>>())
                            key=|id| *id
                            children=move |block_id| view! { <BlockRow block_id preset edit dnd /> }
                        />
                    </ul>
                    <div class="row wrap">
                        <select bind:value=add_kind>
                            <option value="custom">"Custom block"</option>
                            {move || missing_markers().into_iter().map(|k| view! {
                                <option value=format!("{k:?}")>{k.label()}</option>
                            }).collect_view()}
                        </select>
                        <button class="secondary" on:click=add>"Add"</button>
                    </div>
                    <label class="inline">
                        <input
                            type="checkbox"
                            prop:checked=initial.use_card_prompts
                            on:change=move |ev| {
                                let on = event_target_checked(&ev);
                                edit(&|p| p.use_card_prompts = on);
                            }
                        />
                        "Let a card's own system prompt and post-history instructions replace mine"
                    </label>
                </section>

                <section class="card">
                    <h2>"Sampling"</h2>
                    <p class="hint">"Empty fields leave the provider's default."</p>
                    <div class="row wrap">
                        {number_field("Context size", "Tokens, prompt + reply", s.context_tokens.to_string(), |p, t| {
                            t.trim().parse().map(|v| p.sampling.context_tokens = v).is_ok()
                        })}
                        {number_field("Reply length", "Max tokens", s.max_tokens.to_string(), |p, t| {
                            t.trim().parse().map(|v| p.sampling.max_tokens = v).is_ok()
                        })}
                    </div>
                    <div class="row wrap">
                        {number_field("Temperature", "0–2", fmt_opt(s.temperature), |p, t| {
                            parse_opt(t).map(|v| p.sampling.temperature = v).is_ok()
                        })}
                        {number_field("Top P", "0–1", fmt_opt(s.top_p), |p, t| {
                            parse_opt(t).map(|v| p.sampling.top_p = v).is_ok()
                        })}
                        {number_field("Top K", "", s.top_k.map(|v| v.to_string()).unwrap_or_default(), |p, t| {
                            parse_opt(t).map(|v| p.sampling.top_k = v).is_ok()
                        })}
                    </div>
                    <div class="row wrap">
                        {number_field("Frequency penalty", "−2–2", fmt_opt(s.frequency_penalty), |p, t| {
                            parse_opt(t).map(|v| p.sampling.frequency_penalty = v).is_ok()
                        })}
                        {number_field("Presence penalty", "−2–2", fmt_opt(s.presence_penalty), |p, t| {
                            parse_opt(t).map(|v| p.sampling.presence_penalty = v).is_ok()
                        })}
                    </div>
                    <label>
                        "Stop sequences"
                        <span class="hint">"One per line."</span>
                        <textarea
                            rows=2
                            prop:value=s.stop.join("\n")
                            on:input=move |ev| {
                                let text = event_target_value(&ev);
                                edit(&|p| p.sampling.stop = text.lines().filter(|l| !l.is_empty()).map(str::to_owned).collect());
                            }
                        ></textarea>
                    </label>
                    <p class="hint">
                        "Anthropic's newest API version doesn't accept temperature, top P or top K; shima leaves them out there."
                    </p>
                </section>

                <section class="card">
                    <h2>"Lorebooks"</h2>
                    <p class="hint">"Defaults; a lorebook's own settings win."</p>
                    <div class="row wrap">
                        {number_field("Scan depth", "Recent messages searched for keywords", initial.lore.scan_depth.to_string(), |p, t| {
                            t.trim().parse().map(|v| p.lore.scan_depth = v).is_ok()
                        })}
                        {number_field("Token budget", "Most lorebook text per prompt", initial.lore.token_budget.to_string(), |p, t| {
                            t.trim().parse().map(|v| p.lore.token_budget = v).is_ok()
                        })}
                        {number_field("Recursion steps", "If recursive", initial.lore.max_recursion.to_string(), |p, t| {
                            t.trim().parse().map(|v| p.lore.max_recursion = v).is_ok()
                        })}
                    </div>
                    <label class="inline">
                        <input
                            type="checkbox"
                            prop:checked=initial.lore.recursive
                            on:change=move |ev| {
                                let on = event_target_checked(&ev);
                                edit(&|p| p.lore.recursive = on);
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
                        <Suspense fallback=|| ()>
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
                        </Suspense>
                    </select>
                </label>
                <PromptInspector chat=preview_chat preset=Signal::derive(move || preset.get()) />
            </aside>
        </div>
    }
}

#[derive(Clone, Copy)]
struct Dnd {
    dragging: RwSignal<Option<Uuid>>,
    over: RwSignal<Option<Uuid>>,
}

#[component]
fn BlockRow(
    block_id: Uuid,
    preset: RwSignal<Preset>,
    edit: impl Fn(&dyn Fn(&mut Preset)) + Copy + Send + Sync + 'static,
    dnd: Dnd,
) -> impl IntoView {
    let block = move || preset.with(|p| p.blocks.iter().find(|b| b.id == block_id).cloned());
    let Some(initial) = block() else { return ().into_any() };
    let expanded = RwSignal::new(false);
    let update = move |f: &dyn Fn(&mut PromptBlock)| {
        edit(&|p| {
            if let Some(b) = p.blocks.iter_mut().find(|b| b.id == block_id) {
                f(b);
            }
        });
    };
    let shift = move |delta: isize| {
        edit(&|p| {
            if let Some(i) = p.blocks.iter().position(|b| b.id == block_id) {
                let j = i as isize + delta;
                if j >= 0 && (j as usize) < p.blocks.len() {
                    p.blocks.swap(i, j as usize);
                }
            }
        });
    };
    let remove = move |_| {
        if confirm("Remove this block?") {
            edit(&|p| p.blocks.retain(|b| b.id != block_id));
        }
    };

    let on_dragstart = move |ev: leptos::ev::DragEvent| {
        if let Some(dt) = ev.data_transfer() {
            let _ = dt.set_data("text/plain", &block_id.to_string());
            dt.set_effect_allowed("move");
        }
        dnd.dragging.set(Some(block_id));
    };
    let on_dragover = move |ev: leptos::ev::DragEvent| {
        if dnd.dragging.get_untracked().is_some() {
            ev.prevent_default();
            if dnd.over.get_untracked() != Some(block_id) {
                dnd.over.set(Some(block_id));
            }
        }
    };
    let on_drop = move |ev: leptos::ev::DragEvent| {
        ev.prevent_default();
        if let Some(from) = dnd.dragging.get_untracked()
            && from != block_id
        {
            edit(&|p| move_block(p, from, block_id));
        }
        dnd.dragging.set(None);
        dnd.over.set(None);
    };
    let on_dragend = move |_| {
        dnd.dragging.set(None);
        dnd.over.set(None);
    };

    let kind = initial.kind;
    let is_history = kind == BlockKind::ChatHistory;
    let enabled = move || block().is_some_and(|b| b.enabled);
    let name = move || block().map(|b| b.name).unwrap_or_default();
    let badges = move || {
        block().map(|b| {
            let role = (!is_history).then(|| format!("{:?}", b.role).to_lowercase());
            let depth = b.depth.map(|d| format!("depth {d}"));
            role.into_iter().chain(depth).map(|t| view! { <span class="tag">{t}</span> }).collect_view()
        })
    };

    view! {
        <li
            class="block"
            class:disabled=move || !enabled()
            class:dragging=move || dnd.dragging.get() == Some(block_id)
            class:drop-target=move || dnd.over.get() == Some(block_id) && dnd.dragging.get() != Some(block_id)
            on:dragover=on_dragover
            on:drop=on_drop
        >
            <div class="block-head" draggable="true" on:dragstart=on_dragstart on:dragend=on_dragend>
                <span class="handle" title="Drag to reorder">"⠿"</span>
                <input
                    type="checkbox"
                    title="Include this block"
                    prop:checked=initial.enabled
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        update(&|b| b.enabled = on);
                    }
                />
                <button class="block-name grow" on:click=move |_| expanded.update(|e| *e = !*e)>
                    <span class="clamp">{name}</span>
                    {(kind != BlockKind::Custom).then(|| view! { <span class="tag marker">{kind.label()}</span> })}
                    {badges}
                </button>
                <button class="icon" title="Move up" on:click=move |_| shift(-1)>"↑"</button>
                <button class="icon" title="Move down" on:click=move |_| shift(1)>"↓"</button>
                {(!is_history).then(|| view! { <button class="icon" title="Remove" on:click=remove>"✕"</button> })}
            </div>
            {move || expanded.get().then(|| view! { <BlockDetails initial=initial.clone() update /> })}
        </li>
    }
    .into_any()
}

#[component]
fn BlockDetails(
    initial: PromptBlock,
    update: impl Fn(&dyn Fn(&mut PromptBlock)) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    if initial.kind == BlockKind::ChatHistory {
        return view! {
            <div class="block-body"><p class="hint">"The chat's messages go here: as many recent ones as fit the context size."</p></div>
        }
        .into_any();
    }
    let in_chat = RwSignal::new(initial.depth.is_some());
    let depth = RwSignal::new(initial.depth.unwrap_or(4).to_string());
    let set_depth = move || {
        let d = in_chat.get_untracked().then(|| depth.get_untracked().trim().parse::<u32>().unwrap_or(0));
        update(&|b| b.depth = d);
    };
    let hint = match initial.kind {
        BlockKind::MainPrompt | BlockKind::PostHistory => {
            "A card's own prompt replaces this, if allowed; {{original}} in it stands for this text."
        }
        BlockKind::ExampleDialogue => "Sent once per example dialogue, as {{example}}.",
        BlockKind::LoreBefore | BlockKind::LoreAfter => "Activated lorebook entries, as {{lore}}.",
        BlockKind::Custom => "",
        _ => "Left out when the character (or persona) has nothing for it.",
    };
    let role = format!("{:?}", initial.role).to_lowercase();
    view! {
        <div class="block-body stack">
            <div class="row wrap">
                <label class="grow">
                    "Name"
                    <input prop:value=initial.name.clone() on:input=move |ev| {
                        let v = event_target_value(&ev);
                        update(&|b| b.name = v.clone());
                    } />
                </label>
                <label>
                    "Role"
                    <select on:change=move |ev| {
                        let r = Role::parse(&event_target_value(&ev)).unwrap_or_default();
                        update(&|b| b.role = r);
                    }>
                        {["system", "user", "assistant"].map(|r| view! {
                            <option value=r selected=role == r>{r}</option>
                        })}
                    </select>
                </label>
            </div>
            <div class="row wrap">
                <label class="inline">
                    <input type="checkbox" prop:checked=in_chat on:change=move |ev| {
                        in_chat.set(event_target_checked(&ev));
                        set_depth();
                    } />
                    "Insert inside the chat, at depth"
                </label>
                <input
                    class="depth"
                    inputmode="numeric"
                    prop:value=depth
                    disabled=move || !in_chat.get()
                    on:input=move |ev| {
                        depth.set(event_target_value(&ev));
                        set_depth();
                    }
                />
                <span class="hint">"0 = after the last message"</span>
            </div>
            <label>
                "Content"
                {(!hint.is_empty()).then(|| view! { <span class="hint">{hint}</span> })}
                <textarea rows=5 prop:value=initial.content.clone() on:input=move |ev| {
                    let v = event_target_value(&ev);
                    update(&|b| b.content = v.clone());
                }></textarea>
            </label>
        </div>
    }
    .into_any()
}
