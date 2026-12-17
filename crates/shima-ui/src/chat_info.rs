//! What a chat shows about itself: each message's place, size and writing
//! time, how replies were written and why they ended, and how full the
//! next prompt is.

use gloo_timers::callback::Interval;
use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::chat::{GenInfo, StopReason};
use shima_protocol::presets::{AssembledPrompt, TokensRequest};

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
    /// In a line, in the message's header (for when avatars are hidden).
    #[prop(optional)]
    inline: bool,
) -> impl IntoView {
    view! {
        <div class="msg-stats" class:inline=inline>
            {move || place.get().map(|i| view! { <span class="stat-number" title="Its place in the chat">{format!("#{i}")}</span> })}
            {move || tokens.get().map(|(n, exact)| {
                let short = format!("{}{}t", if exact { "" } else { "≈" }, format_count(n));
                view! { <span class="stat-tokens" title=tokens_label(n, exact)>{short}</span> }
            })}
            {move || took.get().map(|s| view! { <span class="stat-timer" title="How long it took to write">{format!("{s:.1}s")}</span> })}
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
        view! { <span class="reply-icon reply-stop" role="img" title=title.clone() aria-label=title><Icon icon /></span> }
    });
    view! {
        <span class="reply-icon reply-provider" role="img" title=written.clone() aria-label=written><ProviderLogo kind=info.provider /></span>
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
            let about = if p.tokenizer.is_exact() { "" } else { "≈" };
            format!(
                "{about}{} out of {} tokens used\n{} out of {} messages will be sent",
                format_count(p.tokens),
                format_count(room),
                format_count(p.history_used),
                format_count(p.history_total),
            )
        })
    };
    view! {
        <span class="context-ring" role="img" title=title aria-label=title
            class:full={move || prompt.with(|p| p.as_ref().is_some_and(|p| p.history_used < p.history_total))}>
            <svg viewBox="0 0 20 20" aria-hidden="true">
                <circle class="track" cx="10" cy="10" r=R />
                <circle class="used" cx="10" cy="10" r=R
                    stroke-dasharray=move || format!("{} {around}", fill().unwrap_or(0.0) * around) />
            </svg>
        </span>
    }
}
