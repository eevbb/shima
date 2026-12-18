//! What a chat shows about itself: each message's place, size and writing
//! time, how replies were written and why they ended, and how full the
//! next prompt is.

use gloo_timers::callback::Interval;
use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::chat::{GenInfo, StopReason};
use shima_protocol::presets::{AssembledPrompt, TokenBreakdown, TokensRequest};

use crate::api;

use crate::logos::ProviderLogo;
use crate::tokens::{format_count, tokens_label};
use crate::ui::{Ic, Icon};

/// Under a message's picture: its place in the chat (from 0), its size,
/// and how long it took to write (counting up while it's written).
#[component]
pub fn MessageStats(
    #[prop(into)] place: Signal<Option<usize>>,
    /// Its tokens, and whether that's exact.
    #[prop(into)]
    tokens: Signal<Option<(usize, bool)>>,
    /// Seconds.
    #[prop(into)]
    took: Signal<Option<f64>>,
    /// How deep in summaries it is, if shown (and in any).
    #[prop(into)]
    level: Signal<Option<usize>>,
) -> impl IntoView {
    view! {
        <div class="msg-stats">
            {move || place.get().map(|i| view! { <span title="Its place in the chat">{format!("#{i}")}</span> })}
            {move || tokens.get().map(|(n, exact)| {
                let short = format!("{}{}t", if exact { "" } else { "≈" }, format_count(n));
                view! { <span title=tokens_label(n, exact)>{short}</span> }
            })}
            {move || took.get().map(|s| view! { <span title="How long it took to write">{format!("{s:.1}s")}</span> })}
            {move || level.get().map(|n| {
                let title = match n {
                    1 => "Summarized".to_owned(),
                    n => format!("Summary level {n}: its summary was combined into others {} times", n - 1),
                };
                view! { <span title=title>{format!("Σ{n}")}</span> }
            })}
        </div>
    }
}

/// The tokens of `text` while it's written (`None` when it isn't): counted
/// again twice a second while it changes, one count at a time.
pub fn live_tokens(text: Signal<Option<String>>) -> Signal<Option<(usize, bool)>> {
    let out = RwSignal::new(None);
    let counted = StoredValue::new(None::<String>);
    let busy = StoredValue::new(false);
    let ticker = StoredValue::new_local(None::<Interval>);
    let send = move || {
        if busy.try_get_value() != Some(false) {
            return;
        }
        let Some(text) = text.try_get_untracked().flatten() else { return };
        if counted.with_value(|c| c.as_ref() == Some(&text)) {
            return;
        }
        busy.set_value(true);
        counted.set_value(Some(text.clone()));
        spawn_local(async move {
            let request = TokensRequest { texts: vec![text], character: None };
            if let Ok(c) = api::count_tokens(&request).await {
                let _ = out.try_set(c.counts.first().map(|n| (*n, c.tokenizer.is_exact())));
            }
            busy.try_update_value(|b| *b = false);
        });
    };
    Effect::new(move |_| {
        if text.with(Option::is_some) {
            if ticker.with_value(Option::is_none) {
                send();
                ticker.set_value(Some(Interval::new(500, send)));
            }
        } else {
            ticker.set_value(None);
        }
    });
    out.into()
}

/// After a reply's time: what wrote it, and why it ended (each if shown).
pub fn reply_icons(info: &GenInfo, provider: bool, stop: bool) -> impl IntoView + use<> {
    let written = format!("{} · {}", info.connection, info.model);
    let ended = info.stop_reason().filter(|_| stop).map(|reason| {
        let (icon, text) = match reason {
            StopReason::Finished => (Ic::Check, "Finished"),
            StopReason::StopSequence => (Ic::Scissors, "Ended at a stop sequence"),
            StopReason::Length => (Ic::Ruler, "Cut off at the reply length"),
            StopReason::Filtered => (Ic::Shield, "Stopped by the provider's safety filter"),
            StopReason::Stopped => (Ic::Stop, "Stopped before it finished"),
            StopReason::Other => (Ic::Info, "Ended"),
        };
        let title = match &info.finish_reason {
            Some(raw) if reason != StopReason::Stopped => format!("{text} ({raw})"),
            _ => text.to_owned(),
        };
        view! { <span class="reply-icon" role="img" title=title.clone() aria-label=title><Icon icon /></span> }
    });
    let kind = info.provider;
    view! {
        {provider.then(|| view! {
            <span class="reply-icon" role="img" title=written.clone() aria-label=written><ProviderLogo kind /></span>
        })}
        {ended}
    }
}

/// What a prompt's tokens are, in the order the ring shows them: its
/// class, name and tokens.
pub fn prompt_parts(p: &AssembledPrompt) -> [(&'static str, &'static str, usize); 4] {
    let b = p.breakdown;
    // From before prompts were counted by kind: all one.
    let messages = if b == TokenBreakdown::default() { p.tokens } else { b.messages };
    [
        ("seg-prompt", "Prompt", b.prompt),
        ("seg-lore", "Lorebooks", b.lore),
        ("seg-summaries", "Summaries", b.summaries),
        ("seg-messages", "Messages", messages),
    ]
}

/// The tokens a prompt may take: the context, less the reply.
pub fn prompt_room(p: &AssembledPrompt) -> usize {
    p.context_tokens.saturating_sub(p.max_tokens).max(1) as usize
}

/// How full the next prompt is: a ring that fills up, in a part for each
/// kind of token. It's marked when messages no summary covers are left out.
#[component]
pub fn ContextRing(#[prop(into)] prompt: Signal<Option<AssembledPrompt>>) -> impl IntoView {
    // The circle's length, for drawing part of it.
    const R: f64 = 8.0;
    let around = 2.0 * std::f64::consts::PI * R;
    // Each part's class, where it starts and how long it is (of 1).
    let parts = move || {
        prompt.with(|p| {
            let Some(p) = p else { return Vec::new() };
            #[allow(clippy::cast_precision_loss)]
            let room = prompt_room(p) as f64;
            let mut at = 0.0;
            prompt_parts(p)
                .into_iter()
                .filter(|(_, _, n)| *n > 0)
                .map(|(class, _, n)| {
                    #[allow(clippy::cast_precision_loss)]
                    let len = (n as f64 / room).min(1.0 - at).max(0.0);
                    at += len;
                    (class, at - len, len)
                })
                .collect()
        })
    };
    let title = move || {
        prompt.with(|p| {
            let Some(p) = p else { return "Working out the prompt's size…".to_owned() };
            let about = if p.tokenizer.is_exact() { "" } else { "≈" };
            format!(
                "{about}{} out of {} tokens used\n{} out of {} messages will be sent",
                format_count(p.tokens),
                format_count(prompt_room(p)),
                format_count(p.history_used),
                format_count(p.history_total),
            )
        })
    };
    view! {
        <span class="context-ring" role="img" title=title aria-label=title
            class:full={move || prompt.with(|p| p.as_ref().is_some_and(|p| p.uncovered_dropped > 0))}>
            <svg viewBox="0 0 20 20" aria-hidden="true">
                <circle class="track" cx="10" cy="10" r=R />
                {move || parts().into_iter().map(|(class, start, len)| view! {
                    <circle class=class cx="10" cy="10" r=R
                        stroke-dasharray=format!("{} {around}", len * around)
                        stroke-dashoffset=format!("{}", -start * around) />
                }).collect_view()}
            </svg>
        </span>
    }
}
