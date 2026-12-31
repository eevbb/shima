//! The prompt inspector: exactly what the next reply's prompt contains.

use gloo_timers::callback::Timeout;
use leptos::prelude::*;
use shima_protocol::Role;
use shima_protocol::presets::{AssembledPrompt, PartSource, Preset, PromptPart};
use uuid::Uuid;

use crate::api;
use crate::tokens::format_count;

fn role_label(role: Role) -> &'static str {
    match role {
        Role::System => "system",
        Role::User => "user",
        Role::Assistant => "assistant",
    }
}

/// Shows the assembled prompt for `chat`, using `preset` if given (an
/// unsaved preset being edited) or the user's chosen one. Refreshes when
/// either changes (debounced) or `refresh` changes.
#[component]
pub fn PromptInspector(
    #[prop(into)] chat: Signal<Option<Uuid>>,
    #[prop(optional, into)] preset: Option<Signal<Preset>>,
    #[prop(optional, into)] refresh: Option<Signal<u64>>,
    /// Leave out the "Prompt" heading (the page around it has one).
    #[prop(optional)]
    untitled: bool,
) -> impl IntoView {
    // Wait for a pause in typing before asking the server.
    let debounced = RwSignal::new(preset.map(|p| p.get_untracked()));
    let timer = StoredValue::new_local(None::<Timeout>);
    if let Some(preset) = preset {
        Effect::new(move |first: Option<()>| {
            let value = preset.get();
            if first.is_some() {
                timer.set_value(Some(Timeout::new(400, move || debounced.set(Some(value)))));
            }
        });
    }
    let manual = RwSignal::new(0u32);
    let prompt = LocalResource::new(move || {
        manual.track();
        if let Some(r) = refresh {
            r.track();
        }
        let (chat, preset) = (chat.get(), debounced.get());
        async move {
            match chat {
                Some(chat) => api::preview_prompt(chat, preset).await.map(Some),
                None => Ok(None),
            }
        }
    });

    view! {
        <div class="inspector stack">
            <div class="row">
                {(!untitled).then(|| view! { <h2>"Prompt"</h2> })}
                <span class="grow"></span>
                <button class="secondary small" on:click=move |_| manual.update(|n| *n += 1)>"Refresh"</button>
            </div>
            <Transition fallback=|| view! { <p class="muted">"Building…"</p> }>
                {move || prompt.get().map(|r| match r {
                    Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    Ok(None) => view! { <p class="muted">"Pick a chat to preview with."</p> }.into_any(),
                    Ok(Some(p)) => view! { <Assembled prompt=p /> }.into_any(),
                })}
            </Transition>
        </div>
    }
}

#[component]
fn Assembled(prompt: AssembledPrompt) -> impl IntoView {
    let budget = prompt.context_tokens.saturating_sub(prompt.max_tokens) as usize;
    let over = prompt.tokens > budget;
    // "≈" marks an estimate.
    let approx = if prompt.tokenizer.is_exact() { "" } else { "≈" };
    let examples = if prompt.examples_total > 0 {
        format!(" · {} of {} example dialogues", prompt.examples_used, prompt.examples_total)
    } else {
        String::new()
    };
    let summary = format!(
        "{approx}{} tokens of {} available ({} context − {} reply)",
        format_count(prompt.tokens),
        format_count(budget),
        format_count(prompt.context_tokens as usize),
        format_count(prompt.max_tokens as usize),
    );
    let counts = format!("{} of {} messages{examples}", prompt.history_used, prompt.history_total);
    let counted_with = format!("Counted with {}.", prompt.tokenizer.label());

    // The messages as they're sent: system parts that follow each other go
    // as one when the preset merges them.
    let mut sent: Vec<Vec<PromptPart>> = Vec::new();
    for part in prompt.parts {
        match sent.last_mut() {
            Some(m) if prompt.squash_system && part.role == Role::System && m[0].role == Role::System => {
                m.push(part);
            }
            _ => sent.push(vec![part]),
        }
    }
    let is_history = |m: &[PromptPart]| m.iter().all(|p| matches!(p.source, PartSource::History { .. }));
    // Consecutive history messages are shown as one collapsible group.
    let mut groups: Vec<Vec<Vec<PromptPart>>> = Vec::new();
    for message in sent {
        match groups.last_mut() {
            Some(g) if is_history(&message) && is_history(&g[0]) => g.push(message),
            _ => groups.push(vec![message]),
        }
    }
    let rows = groups
        .into_iter()
        .map(|group| {
            if is_history(&group[0]) {
                let tokens: usize = group.iter().flatten().map(|p| p.tokens).sum();
                let title = format!("Chat history · {} messages · {approx}{tokens} tokens", group.len());
                view! {
                    <details class="part history">
                        <summary>{title}</summary>
                        {group.into_iter().map(|m| message_view(m, approx)).collect_view()}
                    </details>
                }
                .into_any()
            } else {
                group.into_iter().map(|m| message_view(m, approx)).collect_view().into_any()
            }
        })
        .collect_view();

    let lore = (!prompt.lore.is_empty() || !prompt.lore_warnings.is_empty()).then(|| {
        let included = prompt.lore.iter().filter(|h| h.included).count();
        let title = format!("Lorebook entries · {included} active of {} triggered", prompt.lore.len());
        view! {
            <details class="lore-report">
                <summary>{title}</summary>
                <ul class="plain small">
                    {prompt.lore.into_iter().map(|h| view! {
                        <li class:muted=!h.included>
                            <strong>{h.entry}</strong>
                            <span class="muted">{format!(" · {} · {} · {approx}{}", h.book, h.reason, h.tokens)}</span>
                        </li>
                    }).collect_view()}
                </ul>
                {prompt.lore_warnings.into_iter().map(|w| view! { <p class="error small">{w}</p> }).collect_view()}
            </details>
        }
    });
    view! {
        <p class="small" class:error=over class:muted=!over title=counted_with>{summary}<br />{counts}</p>
        {lore}
        <div class="parts">{rows}</div>
    }
}

/// One message as it's sent, made of one part or of several merged ones.
fn message_view(parts: Vec<PromptPart>, approx: &'static str) -> impl IntoView {
    let role = parts[0].role;
    let source = parts
        .iter()
        .map(|p| match &p.source {
            PartSource::Block { name, .. } => name.clone(),
            PartSource::History { index } => format!("message {}", index + 1),
            PartSource::Lore { book, entry } => format!("{book} › {entry}"),
            PartSource::AuthorsNote => "Author's note".to_owned(),
        })
        .collect::<Vec<_>>()
        .join(" + ");
    let tokens: usize = parts.iter().map(|p| p.tokens).sum();
    // Joined as the server joins them.
    let content = parts.into_iter().map(|p| p.content).collect::<Vec<_>>().join("\n");
    view! {
        <div class="part">
            <div class="row small">
                <span class=format!("tag role-{}", role_label(role))>{role_label(role)}</span>
                <span class="grow clamp muted" title=source.clone()>{source.clone()}</span>
                <span class="muted nowrap">{format!("{approx}{tokens}")}</span>
            </div>
            <pre class="part-text">{content}</pre>
        </div>
    }
}
