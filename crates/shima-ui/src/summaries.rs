//! A chat's summaries: what the ring beside the message box says about
//! the prompt (and a warning when its summaries need fixing), the line
//! shown while one is written, and the list in the chat's details, to
//! read, edit, rewrite and delete them.

use leptos::prelude::*;
use shima_protocol::chat::{Chat, ChatCommand, Summarizing, Summary, SummaryState};
use shima_protocol::presets::{AssembledPrompt, MessageTokens};
use uuid::Uuid;

use crate::chat_info::{ContextRing, prompt_parts, prompt_room};
use crate::dialog::{Yes, confirm};
use crate::socket::ChatView;
use crate::tokens::format_count;
use crate::ui::{Ic, Icon, Menu, MenuItem};

/// What's wrong with the next prompt's summaries: messages left out that
/// no summary covers, and summaries it sends that are out of date or were
/// cut short. Nothing, when the preset doesn't summarize automatically:
/// then leaving messages out is what it's set to do.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
struct Problems {
    left_out: usize,
    stale: usize,
    cut_short: usize,
}

impl Problems {
    fn of(p: &AssembledPrompt, chat: Option<&Chat>) -> Self {
        if !(p.summary_block && p.auto_summaries) {
            return Self::default();
        }
        let sent = || p.summaries_sent.iter().filter_map(|id| chat?.summary(*id));
        Self {
            left_out: p.uncovered_dropped,
            stale: sent().filter(|s| chat.is_some_and(|c| c.summary_state(s) == SummaryState::Stale)).count(),
            cut_short: sent().filter(|s| s.cut_off()).count(),
        }
    }

    fn any(self) -> bool {
        self != Self::default()
    }
}

/// "1 message", "3 summaries".
fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 { format!("1 {one}") } else { format!("{} {many}", format_count(n)) }
}

/// What the prompt says about summaries, one line each, and whether it's a
/// warning.
fn notes(p: &AssembledPrompt, chat: Option<&Chat>) -> Vec<(String, bool)> {
    let mut out = Vec::new();
    if !p.summary_block {
        out.push(("The preset has no Summaries block, so summaries aren't sent.".into(), false));
    } else if !p.auto_summaries {
        out.push(("The preset doesn't summarize automatically.".into(), false));
    }
    let problems = Problems::of(p, chat);
    if problems.left_out > 0 {
        out.push((
            format!("{} left out with no summary.", count(problems.left_out, "message", "messages")),
            true,
        ));
    }
    if problems.stale > 0 {
        let are = if problems.stale == 1 { "is" } else { "are" };
        out.push((
            format!("{} in the prompt {are} out of date.", count(problems.stale, "summary", "summaries")),
            true,
        ));
    }
    if problems.cut_short > 0 {
        let what = count(problems.cut_short, "summary", "summaries");
        let were = if problems.cut_short == 1 { "was" } else { "were" };
        out.push((
            format!(
                "{what} in the prompt {were} cut short: the preset's Summary max length may be too small."
            ),
            true,
        ));
    }
    if p.summary_block && p.auto_summaries && !problems.any() && p.history_total > 0 {
        out.push((format!("Next summary in about {} tokens.", format_count(p.headroom)), false));
    }
    out
}

/// Fix the summaries, once asked: it may take many requests.
fn fix(p: &AssembledPrompt, run: Callback<ChatCommand>) {
    let Some(fix) = &p.summary_fix else { return };
    let with = if fix.with.is_empty() { String::new() } else { format!(", with {}", fix.with) };
    let question =
        format!("Fixing the summaries takes about {}{with}.", count(fix.requests, "request", "requests"));
    confirm(question, Yes::Plain("Fix"), move || run.run(ChatCommand::FixSummaries));
}

/// "≈8,000 → ≈500 tokens": what a summary stands in for, and its own
/// size. Nothing until they're counted.
fn sizes(chat: &Chat, tokens: Option<&MessageTokens>, s: &Summary) -> Option<String> {
    let tokens = tokens?;
    let own = *tokens.summaries.get(&s.id)?;
    let range = chat.summary_range(s)?;
    let covered: usize = chat.messages[range].iter().filter_map(|m| tokens.counts.get(&m.id)).sum();
    let about = if tokens.tokenizer.is_exact() { "" } else { "≈" };
    Some(format!("{about}{} → {about}{} tokens", format_count(covered), format_count(own)))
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
        "Combining summaries".to_owned()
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

/// The ring showing how full the next prompt is, marked when its
/// summaries need fixing; it opens what's in the prompt, and the fix.
#[component]
pub fn PromptMenu(
    view: ChatView,
    prompt: Memo<Option<AssembledPrompt>>,
    run: Callback<ChatCommand>,
    /// Opens the chat's details.
    details: Callback<()>,
) -> impl IntoView {
    let problems = Memo::new(move |_| {
        prompt
            .with(|p| view.chat.with(|c| p.as_ref().map(|p| Problems::of(p, c.as_ref())).unwrap_or_default()))
    });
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
            let notes = view.chat.with_untracked(|c| notes(p, c.as_ref()));
            view! {
                <div class="prompt-breakdown stack tight">
                    <strong>{format!("{about}{} of {} tokens", format_count(p.tokens), format_count(prompt_room(p)))}</strong>
                    <ul>{rows}</ul>
                    <p class="muted small">{messages}</p>
                    {notes.into_iter().map(|(text, warn)| view! {
                        <p class="small" class:warn-text=warn class:muted=!warn>{text}</p>
                    }).collect_view()}
                </div>
            }
            .into_any()
        })
    };
    let items = move || {
        let busy = view.summarizing.with_untracked(Option::is_some);
        let fixable = prompt.with_untracked(|p| p.as_ref().and_then(|p| p.summary_fix.clone()));
        let mut item = MenuItem::new("Fix summaries", Ic::Summary, move || {
            prompt.with_untracked(|p| {
                if let Some(p) = p {
                    fix(p, run);
                }
            });
        })
        .disabled(busy || fixable.is_none());
        item = match (&fixable, busy) {
            (_, true) => item.note("writing one", None),
            (None, _) => item.note("nothing to fix", None),
            (Some(f), _) => item.note(count(f.requests, "request", "requests"), None),
        };
        vec![item, MenuItem::new("Summaries", Ic::Document, move || details.run(()))]
    };
    view! {
        <Menu
            items
            title="The next prompt"
            class="icon ring-button"
            face=move || view! {
                <ContextRing prompt />
                {move || problems.get().any().then(|| view! {
                    <span class="ring-warn" title="The summaries need fixing">"!"</span>
                })}
            }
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

/// The chat's summaries, in its details: those in use, in the order of
/// their messages (those that cover nothing any more last).
#[component]
pub fn SummariesSection(
    view: ChatView,
    prompt: Memo<Option<AssembledPrompt>>,
    /// The messages' and summaries' sizes.
    tokens: Memo<Option<MessageTokens>>,
    run: Callback<ChatCommand>,
) -> impl IntoView {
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
    let fixable = move || prompt.with(|p| p.as_ref().is_some_and(|p| p.summary_fix.is_some()));
    view! {
        <div class="stack summaries">
            <div class="stack tight">
                <p class="small">{coverage}</p>
                {move || prompt.with(|p| p.as_ref().map(|p| view.chat.with(|c| notes(p, c.as_ref())).into_iter().map(|(text, warn)| view! {
                    <p class="small" class:warn-text=warn class:muted=!warn>{text}</p>
                }).collect_view()))}
            </div>
            <SummaryStatus view run />
            <div class="row wrap">
                <button type="button" class="secondary" disabled=move || busy() || !fixable()
                    title=move || prompt.with(|p| match p.as_ref().and_then(|p| p.summary_fix.as_ref()) {
                        Some(f) => count(f.requests, "request", "requests"),
                        None => "The summaries need nothing".to_owned(),
                    })
                    on:click=move |_| prompt.with_untracked(|p| {
                        if let Some(p) = p {
                            fix(p, run);
                        }
                    })>
                    "Fix summaries"
                </button>
            </div>
            <For each=move || listed.get() key=|id| *id children=move |id| view! { <SummaryItem view id tokens run /> } />
        </div>
    }
}

/// One summary, folded to its messages and size: its text, the ones it was
/// made from (if it's a summary of summaries), and what can be done with
/// it.
#[component]
fn SummaryItem(
    view: ChatView,
    id: Uuid,
    tokens: Memo<Option<MessageTokens>>,
    run: Callback<ChatCommand>,
) -> impl IntoView {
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
    let size =
        move || view.chat.with(|c| tokens.with(|t| sizes(c.as_ref()?, t.as_ref(), c.as_ref()?.summary(id)?)));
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
                        let size = tokens.with(|t| sizes(c, t.as_ref(), p));
                        view! {
                            <li>
                                <details>
                                    <summary class="small">
                                        {places(c, p)}
                                        {size.map(|n| format!(" · {n}"))}
                                        {stale.then_some(" · out of date")}
                                    </summary>
                                    <p class="summary-text">{p.text().to_owned()}</p>
                                </details>
                            </li>
                        }
                    })
                    .collect_view();
                view! {
                    <div class="summary-parts stack tight">
                        <span class="muted small">{format!("A summary of {} summaries", s.parts.len())}</span>
                        <ul class="stack tight">{parts}</ul>
                    </div>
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
        <details class="summary-item">
            <summary class="row tight">
                <Icon icon=Ic::Summary />
                <strong>{head}</strong>
                <span class="muted small grow">{size}</span>
                {move || match state.get() {
                    Some(SummaryState::Stale) => Some(view! { <span class="tag warn">"out of date"</span> }),
                    Some(SummaryState::Lost) => Some(view! { <span class="tag">"covers nothing"</span> }),
                    _ => None,
                }}
                {move || summary.with(|s| s.as_ref().is_some_and(Summary::cut_off)).then(|| view! {
                    <span class="tag warn">"cut short"</span>
                })}
            </summary>
            <div class="stack tight summary-body">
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
            </div>
        </details>
    }
}
