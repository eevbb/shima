//! A chat's summaries: what the ring beside the message box says about
//! the prompt, the line shown while one is written, and the list in the
//! chat's details, to read, edit, rewrite and delete them.

use leptos::prelude::*;
use shima_protocol::chat::{Chat, ChatCommand, Summarizing, Summary, SummaryScope, SummaryState};
use shima_protocol::presets::AssembledPrompt;
use uuid::Uuid;

use crate::chat_info::{ContextRing, prompt_parts, prompt_room};
use crate::dialog::{Yes, confirm};
use crate::socket::ChatView;
use crate::tokens::format_count;
use crate::ui::{Ic, Icon, Menu, MenuItem};

/// What the prompt says about summaries, one line each, and whether it's a
/// warning.
fn notes(p: &AssembledPrompt) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    if p.uncovered_dropped > 0 {
        let n = p.uncovered_dropped;
        let messages = if n == 1 { "1 message".to_owned() } else { format!("{} messages", format_count(n)) };
        out.push((format!("{messages} left out with no summary."), true));
    }
    if !p.summary_block {
        out.push(("The preset has no Summaries block, so summaries aren't sent.".into(), false));
    } else if p.auto_summaries && p.uncovered_dropped == 0 && p.history_total > 0 {
        out.push((format!("Next summary in about {} tokens.", format_count(p.headroom)), false));
    }
    out
}

/// "#3–#9": the messages a summary covers, by their place in the chat.
fn places(chat: &Chat, s: &Summary) -> String {
    match chat.summary_range(s) {
        Some(r) if r.len() == 1 => format!("#{}", r.start),
        Some(r) => format!("#{}–#{}", r.start, r.end - 1),
        None => "No messages".into(),
    }
}

/// What's being written, in words.
fn summarizing_text(chat: Option<&Chat>, s: &Summarizing) -> String {
    let what = if s.condensing {
        "Condensing summaries".to_owned()
    } else {
        let range = chat.and_then(|c| Some((c.index_of(s.from)?, c.index_of(s.to)?)));
        let doing = if s.refresh.is_some() { "Rewriting the summary of" } else { "Summarizing" };
        match range {
            Some((a, b)) if a == b => format!("{doing} message #{a}"),
            Some((a, b)) => format!("{doing} messages #{a}–#{b}"),
            None => format!("{doing} messages"),
        }
    };
    match s.left {
        0 => format!("{what}…"),
        n => format!("{what}… ({n} more after it)"),
    }
}

/// The ring showing how full the next prompt is; it opens what's in it,
/// and a way to summarize now.
#[component]
pub fn PromptMenu(
    view: ChatView,
    prompt: Memo<Option<AssembledPrompt>>,
    run: Callback<ChatCommand>,
    /// Opens the chat's details.
    details: Callback<()>,
) -> impl IntoView {
    let head = move || {
        prompt.with(|p| {
            let Some(p) = p else { return view! { <p class="muted small">"Working out the prompt…"</p> }.into_any() };
            let about = if p.tokenizer.is_exact() { "" } else { "≈" };
            let rows = prompt_parts(p)
                .into_iter()
                .map(|(class, name, n)| {
                    view! {
                        <li><span class=format!("swatch {class}")></span><span class="grow">{name}</span>
                        <span class="note">{format!("{about}{}", format_count(n))}</span></li>
                    }
                })
                .collect_view();
            let messages = format!("{} of {} messages sent", format_count(p.history_used), format_count(p.history_total));
            view! {
                <div class="prompt-breakdown stack tight">
                    <strong>{format!("{about}{} of {} tokens", format_count(p.tokens), format_count(prompt_room(p)))}</strong>
                    <ul>{rows}</ul>
                    <p class="muted small">{messages}</p>
                    {notes(p).into_iter().map(|(text, warn)| view! {
                        <p class="small" class:warn-text=warn class:muted=!warn>{text}</p>
                    }).collect_view()}
                </div>
            }
            .into_any()
        })
    };
    let items = move || {
        let busy = view.summarizing.with_untracked(Option::is_some);
        let (block, left_out) = prompt
            .with_untracked(|p| p.as_ref().map_or((false, 0), |p| (p.summary_block, p.uncovered_dropped)));
        let now = MenuItem::new("Summarize now", Ic::Summary, move || {
            run.run(ChatCommand::Summarize { scope: SummaryScope::Next });
        })
        .disabled(busy || !block || left_out == 0);
        let now = if busy {
            now.note("writing one", None)
        } else if left_out == 0 {
            now.note("nothing left out", None)
        } else {
            now
        };
        vec![now, MenuItem::new("Summaries", Ic::Document, move || details.run(()))]
    };
    view! {
        <Menu
            items
            title="The next prompt"
            class="icon ring-button"
            face=move || view! { <ContextRing prompt /> }
            head
        />
    }
}

/// While a summary is written: what, and Stop. Then why it failed, if it
/// did.
#[component]
pub fn SummaryStatus(view: ChatView, run: Callback<ChatCommand>) -> impl IntoView {
    view! {
        {move || view.summarizing.get().map(|s| view! {
            <p class="muted small summary-status">
                <span class="grow">{move || view.chat.with(|c| summarizing_text(c.as_ref(), &s))}</span>
                <button type="button" class="secondary small" on:click=move |_| run.run(ChatCommand::StopSummarizing)>"Stop"</button>
            </p>
        })}
        {move || view.summary_failure.get().map(|e| view! { <p class="error small">{e}</p> })}
    }
}

/// The chat's summaries, in its details.
#[component]
pub fn SummariesSection(
    view: ChatView,
    prompt: Memo<Option<AssembledPrompt>>,
    run: Callback<ChatCommand>,
) -> impl IntoView {
    // Those standing on their own, in the order of their messages; those
    // that cover nothing any more last.
    let listed = Memo::new(move |_| {
        view.chat.with(|c| {
            let Some(c) = c else { return Vec::new() };
            let mut shown: Vec<(usize, Uuid)> = c
                .header
                .summaries
                .iter()
                .filter(|s| !c.is_part(s.id))
                .map(|s| (c.summary_range(s).map_or(usize::MAX, |r| r.start), s.id))
                .collect();
            shown.sort_unstable();
            shown.into_iter().map(|(_, id)| id).collect::<Vec<_>>()
        })
    });
    let stale = Memo::new(move |_| {
        view.chat.with(|c| {
            c.as_ref().map_or(0, |c| {
                c.header.summaries.iter().filter(|s| c.summary_state(s) == SummaryState::Stale).count()
            })
        })
    });
    let coverage = move || {
        view.chat.with(|c| {
            let c = c.as_ref()?;
            let covered: usize = c.summary_spans().iter().map(|s| s.range().len()).sum();
            Some(format!(
                "{} of {} messages summarized.",
                format_count(covered),
                format_count(c.messages.len())
            ))
        })
    };
    let busy = move || view.summarizing.with(Option::is_some);
    let unsummarized = move || prompt.with(|p| p.as_ref().map_or(0, |p| p.unsummarized));
    view! {
        <div class="stack summaries">
            <div class="stack tight">
                <p class="small">{coverage}</p>
                {move || prompt.with(|p| p.as_ref().map(|p| notes(p).into_iter().map(|(text, warn)| view! {
                    <p class="small" class:warn-text=warn class:muted=!warn>{text}</p>
                }).collect_view()))}
                {move || (stale.get() > 0).then(|| view! {
                    <p class="small warn-text">{match stale.get() {
                        1 => "1 summary is out of date: its messages changed.".to_owned(),
                        n => format!("{n} summaries are out of date: their messages changed."),
                    }}</p>
                })}
            </div>
            <SummaryStatus view run />
            <div class="row wrap">
                <button type="button" class="secondary" disabled=move || busy() || unsummarized() == 0
                    title=move || match unsummarized() {
                        0 => "Everything but the recent messages is summarized".to_owned(),
                        1 => "1 message isn't summarized".to_owned(),
                        n => format!("{} messages aren't summarized", format_count(n)),
                    }
                    on:click=move |_| run.run(ChatCommand::Summarize { scope: SummaryScope::Everything })>
                    "Summarize everything"
                </button>
                {move || (stale.get() > 0).then(|| view! {
                    <button type="button" class="secondary" disabled=busy on:click=move |_| run.run(ChatCommand::RefreshStale)>
                        "Rewrite those out of date"
                    </button>
                })}
            </div>
            <For each=move || listed.get() key=|id| *id children=move |id| view! { <SummaryItem view id run /> } />
        </div>
    }
}

/// One summary: its messages and text, the ones it was made from (if
/// it's a summary of summaries), and what can be done with it.
#[component]
fn SummaryItem(view: ChatView, id: Uuid, run: Callback<ChatCommand>) -> impl IntoView {
    let summary = Memo::new(move |_| view.chat.with(|c| c.as_ref().and_then(|c| c.summary(id).cloned())));
    let state = Memo::new(move |_| {
        view.chat.with(|c| {
            let c = c.as_ref()?;
            Some(c.summary_state(c.summary(id)?))
        })
    });
    let editing = RwSignal::new(None::<String>);
    let busy = move || view.summarizing.with(Option::is_some);
    let head = move || {
        view.chat.with(|c| {
            let c = c.as_ref()?;
            let s = c.summary(id)?;
            Some(places(c, s))
        })
    };
    let written = move || {
        summary.with(|s| {
            let v = s.as_ref()?.current();
            if v.edited {
                Some("Edited".to_owned())
            } else {
                v.gen_info.as_ref().map(|g| format!("{} · {}", g.connection, g.model))
            }
        })
    };
    let made_of = move || {
        view.chat.with(|c| {
            let c = c.as_ref()?;
            let s = c.summary(id)?;
            (!s.parts.is_empty()).then(|| {
                let parts = s
                    .parts
                    .iter()
                    .filter_map(|p| c.summary(*p))
                    .map(|p| {
                        let stale = c.summary_state(p) != SummaryState::Current;
                        view! {
                            <li class="stack tight">
                                <span class="muted small">{places(c, p)}{stale.then_some(" · out of date")}</span>
                                <p class="summary-text">{p.text().to_owned()}</p>
                            </li>
                        }
                    })
                    .collect_view();
                view! {
                    <details class="summary-parts">
                        <summary class="small">{format!("A summary of {} summaries", s.parts.len())}</summary>
                        <ul class="stack">{parts}</ul>
                    </details>
                }
            })
        })
    };
    let text = move || summary.with(|s| s.as_ref().map(|s| s.text().to_owned()).unwrap_or_default());
    // A summary of summaries goes back to those; deleting it does that.
    let parts = move || summary.with(|s| s.as_ref().map_or(0, |s| s.parts.len()));
    let delete = move || {
        confirm("Delete this summary?", Yes::Danger("Delete"), move || {
            run.run(ChatCommand::DeleteSummary { id });
        });
    };
    let split = move || {
        let question = format!("Go back to the {} summaries this one was made from?", parts());
        confirm(question, Yes::Plain("Go back"), move || run.run(ChatCommand::DeleteSummary { id }));
    };
    view! {
        <article class="summary-item stack tight">
            <header class="row tight">
                <Icon icon=Ic::Summary />
                <strong class="grow">{head}</strong>
                {move || match state.get() {
                    Some(SummaryState::Stale) => Some(view! { <span class="tag warn">"out of date"</span> }),
                    Some(SummaryState::Lost) => Some(view! { <span class="tag">"covers nothing"</span> }),
                    _ => None,
                }}
            </header>
            {move || match editing.get() {
                Some(draft) => view! {
                    <form class="stack tight" on:submit=move |ev| {
                        ev.prevent_default();
                        let text = editing.get_untracked().unwrap_or_default();
                        run.run(ChatCommand::EditSummary { id, text });
                        editing.set(None);
                    }>
                        <textarea aria-label="Summary" rows=6 prop:value=draft
                            on:input=move |ev| editing.set(Some(event_target_value(&ev)))></textarea>
                        <div class="row tight">
                            <button type="submit">"Save"</button>
                            <button type="button" class="secondary" on:click=move |_| editing.set(None)>"Cancel"</button>
                        </div>
                    </form>
                }.into_any(),
                None => view! { <p class="summary-text">{text}</p> }.into_any(),
            }}
            {made_of}
            <footer class="row tight">
                <span class="muted small grow">{written}</span>
                <button type="button" class="icon" title="Edit" aria-label="Edit"
                    on:click=move |_| editing.set(Some(text()))>
                    <Icon icon=Ic::Edit />
                </button>
                <button type="button" class="icon" title="Write again" aria-label="Write again" disabled=busy
                    on:click=move |_| run.run(ChatCommand::RefreshSummary { id })>
                    <Icon icon=Ic::Refresh />
                </button>
                {move || if parts() > 0 {
                    view! {
                        <button type="button" class="icon" title="Go back to the summaries it was made from"
                            aria-label="Go back to the summaries it was made from" on:click=move |_| split()>
                            <Icon icon=Ic::Undo />
                        </button>
                    }.into_any()
                } else {
                    view! {
                        <button type="button" class="icon danger" title="Delete" aria-label="Delete" on:click=move |_| delete()>
                            <Icon icon=Ic::Trash />
                        </button>
                    }.into_any()
                }}
            </footer>
        </article>
    }
}
