//! What a chat shows about itself: each message's place, size and writing
//! time, how replies were written and why they ended, and how full the
//! next prompt is.

use leptos::prelude::*;
use shima_protocol::chat::{GenInfo, StopReason};
use shima_protocol::presets::AssembledPrompt;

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
) -> impl IntoView {
    view! {
        <div class="msg-stats">
            {move || place.get().map(|i| view! { <span title="Its place in the chat">{format!("#{i}")}</span> })}
            {move || tokens.get().map(|(n, exact)| {
                let short = format!("{}{}t", if exact { "" } else { "≈" }, format_count(n));
                view! { <span title=tokens_label(n, exact)>{short}</span> }
            })}
            {move || took.get().map(|s| view! { <span title="How long it took to write">{format!("{s:.1}s")}</span> })}
        </div>
    }
}

/// After a reply's time: what wrote it, and why it ended.
pub fn reply_icons(info: &GenInfo) -> impl IntoView + use<> {
    let written = format!("{} · {}", info.connection, info.model);
    let ended = info.stop_reason().map(|reason| {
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
    view! {
        <span class="reply-icon" role="img" title=written.clone() aria-label=written><ProviderLogo kind=info.provider /></span>
        {ended}
    }
}

/// How full the next prompt is: a ring that fills up.
#[component]
pub fn ContextRing(#[prop(into)] prompt: Signal<Option<AssembledPrompt>>) -> impl IntoView {
    // The circle's length, for drawing part of it.
    const R: f64 = 8.0;
    let around = 2.0 * std::f64::consts::PI * R;
    let fill = move || {
        prompt.with(|p| {
            p.as_ref().map(|p| {
                let room = f64::from(p.context_tokens.saturating_sub(p.max_tokens).max(1));
                #[allow(clippy::cast_precision_loss)]
                let used = p.tokens as f64;
                (used / room).clamp(0.0, 1.0)
            })
        })
    };
    let title = move || {
        prompt.with(|p| {
            let Some(p) = p else { return "Working out the prompt's size…".to_owned() };
            let room = p.context_tokens.saturating_sub(p.max_tokens) as usize;
            let used = tokens_label(p.tokens, p.tokenizer.is_exact());
            let messages = if p.history_used == p.history_total {
                match p.history_total {
                    0 => "No messages yet.".to_owned(),
                    1 => "Its one message is sent.".to_owned(),
                    n => format!("All {n} messages are sent."),
                }
            } else {
                format!(
                    "The last {} of {} messages are sent; earlier ones don't fit.",
                    p.history_used, p.history_total
                )
            };
            format!("The next prompt: {used} of {} that fit.\n{messages}", format_count(room))
        })
    };
    view! {
        <span class="context-ring" role="img" title=title aria-label=title
            class:full=move || prompt.with(|p| p.as_ref().is_some_and(|p| p.history_used < p.history_total))>
            <svg viewBox="0 0 20 20" aria-hidden="true">
                <circle class="track" cx="10" cy="10" r=R />
                <circle class="used" cx="10" cy="10" r=R
                    stroke-dasharray=move || format!("{} {around}", fill().unwrap_or(0.0) * around) />
            </svg>
        </span>
    }
}
