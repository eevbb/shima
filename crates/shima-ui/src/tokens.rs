//! Token counts for editors, from the server: it has the tokenizer the
//! user's connection uses, where the browser only has an estimate.

use gloo_timers::callback::Timeout;
use leptos::prelude::*;
use leptos::task::spawn_local;
use shima_protocol::presets::{TokenCounts, TokensRequest};
use shima_protocol::ws::Resource;

use crate::api;
use crate::socket::Socket;

/// Counted texts: the texts, and their counts in the same order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Counted {
    pub texts: Vec<String>,
    pub counts: TokenCounts,
}

impl Counted {
    /// "123 tokens", or "≈123 tokens" for an estimate.
    pub fn label(&self, n: usize) -> String {
        tokens_label(n, self.counts.tokenizer.is_exact())
    }
}

/// "123 tokens", or "≈123 tokens" if `exact` is false.
pub fn tokens_label(n: usize, exact: bool) -> String {
    let n = format_count(n);
    let word = if n == "1" { "token" } else { "tokens" };
    if exact { format!("{n} {word}") } else { format!("≈{n} {word}") }
}

/// The counts of what `request` gives, asked again a moment after it
/// changes (and when the connection, so the tokenizer, may have). `None`
/// until the first answer; after that the last one stays while the next
/// is on its way.
pub fn token_counts(request: impl Fn() -> TokensRequest + Send + Sync + 'static) -> Signal<Option<Counted>> {
    let socket = expect_context::<Socket>();
    let asked = Memo::new(move |_| {
        let versions = (socket.version(Resource::Settings), socket.version(Resource::Connections));
        (request(), versions)
    });
    let out = RwSignal::new(None::<Counted>);
    let timer = StoredValue::new_local(None::<Timeout>);
    let latest = StoredValue::new(0_u64);
    Effect::new(move |_| {
        let (request, _) = asked.get();
        let n = latest.get_value() + 1;
        latest.set_value(n);
        let send = move || {
            spawn_local(async move {
                if let Ok(counts) = api::count_tokens(&request).await
                    && latest.try_get_value() == Some(n)
                {
                    let _ = out.try_set(Some(Counted { texts: request.texts, counts }));
                }
            });
        };
        if out.with_untracked(Option::is_none) {
            timer.set_value(None);
            send();
        } else {
            timer.set_value(Some(Timeout::new(400, send)));
        }
    });
    out.into()
}

/// "1,234": a count, with thousands separated.
pub fn format_count(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}
