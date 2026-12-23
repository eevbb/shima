//! A sound when a chat's replies are done, so you can look away while
//! they're written.
//!
//! It's set per device (kept in this browser): a phone and a desktop each
//! have their own speakers and their own idea of when a sound is welcome.
//! The server tells every tab of the chat's owner when replies end
//! (`RepliesEnded`), once for a whole round of replies, whether the tab
//! shows that chat or not. Then:
//! - stopped with Stop: no sound (you were there);
//! - a tab that shows the chat, in front and focused, plays it only when
//!   set to "Always", and claims it so this browser's other tabs stay
//!   quiet;
//! - any other tab waits a moment for such a claim, then claims it and
//!   plays it itself (one sound per browser, however many tabs).
//!
//! The sound is made here (Web Audio), not read from a file: a soft rising
//! chime when done, a lower falling one when a reply failed. Web Audio and
//! not an `<audio>` element, since iPhones ignore an element's volume.

use std::cell::RefCell;

use gloo_timers::callback::Timeout;
use leptos::prelude::*;
use serde::{Deserialize, Serialize};
use shima_protocol::chat::GenerationOutcome;
use uuid::Uuid;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{AudioContext, AudioContextState, OscillatorType, VisibilityState};

use crate::ui::{Field, Info};
use crate::util::{store, stored};

/// Where this browser keeps the settings.
const KEY: &str = "shima.chime";
/// The last replies a tab of this browser played (or skipped) a sound for.
const CLAIM_KEY: &str = "shima.chime.claimed";

/// When to play it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum When {
    #[default]
    Off,
    /// Unless a tab in front shows the chat.
    Away,
    Always,
}

impl When {
    const ALL: [When; 3] = [When::Off, When::Away, When::Always];

    fn key(self) -> &'static str {
        match self {
            When::Off => "off",
            When::Away => "away",
            When::Always => "always",
        }
    }

    fn label(self) -> &'static str {
        match self {
            When::Off => "Never",
            When::Away => "When you're not looking at the chat",
            When::Always => "Always",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub when: When,
    /// In percent.
    pub volume: u8,
}

impl Default for Settings {
    fn default() -> Self {
        Self { when: When::Off, volume: 60 }
    }
}

fn settings() -> Settings {
    stored(KEY).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

fn save(s: Settings) {
    if let Ok(json) = serde_json::to_string(&s) {
        store(KEY, &json);
    }
}

#[derive(Debug, Clone, Copy)]
enum Tone {
    Done,
    Failed,
}

impl Tone {
    /// The notes (Hz), one after another.
    fn notes(self) -> [f32; 2] {
        match self {
            Tone::Done => [659.25, 987.77],   // E5, B5
            Tone::Failed => [392.00, 293.66], // G4, D4
        }
    }
}

thread_local! {
    static CONTEXT: RefCell<Option<AudioContext>> = const { RefCell::new(None) };
    static LISTENING: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

fn context() -> Option<AudioContext> {
    CONTEXT.with(|c| {
        let mut c = c.borrow_mut();
        if c.is_none() {
            *c = AudioContext::new().ok();
        }
        c.clone()
    })
}

/// Browsers keep a page quiet until it's been clicked or typed in. Start
/// the sound then, so it can play later, with the tab in the background.
/// Once is enough (it's called again after logging back in).
pub fn listen() {
    if LISTENING.replace(true) {
        return;
    }
    let wake = Closure::<dyn Fn()>::new(|| {
        if settings().when != When::Off
            && let Some(ctx) = context()
            && ctx.state() != AudioContextState::Running
        {
            let _ = ctx.resume();
        }
    });
    let window = window();
    for event in ["pointerdown", "keydown"] {
        let _ = window.add_event_listener_with_callback_and_bool(event, wake.as_ref().unchecked_ref(), true);
    }
    wake.forget();
}

/// Whether you're looking at this tab: it's in front and focused.
fn looking() -> bool {
    let document = document();
    document.visibility_state() == VisibilityState::Visible && document.has_focus().unwrap_or(true)
}

/// A chat's replies ended (`id`: the last one's generation). `shown`: this
/// tab shows the chat.
pub fn replies_ended(id: Uuid, outcome: &GenerationOutcome, shown: bool) {
    let tone = match outcome {
        GenerationOutcome::Done => Tone::Done,
        GenerationOutcome::Failed { .. } => Tone::Failed,
        GenerationOutcome::Aborted => return,
    };
    let s = settings();
    if s.when == When::Off {
        return;
    }
    let claim = id.to_string();
    if shown && looking() {
        store(CLAIM_KEY, &claim);
        if s.when == When::Always {
            play(tone, s.volume);
        }
        return;
    }
    // Let a tab that shows it go first; a random wait keeps two hidden
    // tabs from both playing it.
    let wait = 250 + u32::try_from(crate::util::new_id().as_u64_pair().0 % 250).unwrap_or(0);
    Timeout::new(wait, move || {
        if stored(CLAIM_KEY).as_deref() == Some(claim.as_str()) {
            return;
        }
        store(CLAIM_KEY, &claim);
        play(tone, s.volume);
    })
    .forget();
}

fn play(tone: Tone, volume: u8) {
    // Loudness follows the square, so the slider's middle sounds halfway.
    let volume = f32::from(volume.min(100)) / 100.0;
    let peak = volume * volume * 0.3;
    if peak <= 0.0 {
        return;
    }
    let Some(ctx) = context() else { return };
    if ctx.state() != AudioContextState::Running {
        let _ = ctx.resume();
    }
    let start = ctx.current_time() + 0.02;
    for (freq, after) in tone.notes().into_iter().zip([0.0, 0.13]) {
        if let Err(e) = note(&ctx, freq, start + after, peak) {
            leptos::logging::warn!("couldn't play the sound: {e:?}");
            return;
        }
    }
}

/// One soft bell-like note: a quick rise, then a long fade.
fn note(ctx: &AudioContext, freq: f32, at: f64, peak: f32) -> Result<(), JsValue> {
    const LENGTH: f64 = 1.0;
    let fade = ctx.create_gain()?;
    let gain = fade.gain();
    gain.set_value_at_time(0.0, at)?;
    gain.linear_ramp_to_value_at_time(peak, at + 0.008)?;
    gain.exponential_ramp_to_value_at_time(0.0001, at + LENGTH)?;
    fade.connect_with_audio_node(&ctx.destination())?;
    // The note and two quieter overtones.
    for (times, loudness) in [(1.0, 1.0), (2.0, 0.18), (3.0, 0.06)] {
        let osc = ctx.create_oscillator()?;
        osc.set_type(OscillatorType::Sine);
        osc.frequency().set_value(freq * times);
        let level = ctx.create_gain()?;
        level.gain().set_value(loudness);
        osc.connect_with_audio_node(&level)?;
        level.connect_with_audio_node(&fade)?;
        osc.start_with_when(at)?;
        osc.stop_with_when(at + LENGTH + 0.05)?;
    }
    Ok(())
}

const INFO_SOUND: &str = "Plays when a chat's replies are all written: a rising chime, or a lower, falling one \
if a reply failed. Nothing plays when you press Stop. When several characters reply in turn, it plays once, \
after the last.\n\n\
\"When you're not looking at the chat\" plays it unless the chat is open in a tab that's in front and focused. \
Only one tab of this browser plays it.\n\n\
These are kept in this browser, so each device has its own: you might want sound on your computer but not your \
phone. Browsers only allow sound once you've clicked or typed in the page since it was opened.\n\n\
Phones pause pages that aren't on screen, so on a phone it's only dependable while shima is open.";

/// The sound settings, for the settings page.
#[component]
pub fn SoundSettings() -> impl IntoView {
    let s = RwSignal::new(settings());
    let edit = move |f: &dyn Fn(&mut Settings)| {
        s.update(|s| f(s));
        save(s.get_untracked());
    };
    let percent = move || s.with(|s| s.volume);
    view! {
        <section class="card stack">
            <h2>"Sounds" <Info title="Sounds" text=INFO_SOUND /></h2>
            <p class="hint">"Kept in this browser: each device has its own."</p>
            <Field label="Sound when replies are done">
                <select on:change=move |ev| {
                    let key = event_target_value(&ev);
                    if let Some(when) = When::ALL.into_iter().find(|w| w.key() == key) {
                        edit(&|s| s.when = when);
                    }
                }>
                    {When::ALL.into_iter().map(|w| view! {
                        <option value=w.key() selected=move || s.with(|s| s.when) == w>{w.label()}</option>
                    }).collect_view()}
                </select>
            </Field>
            <Field label="Volume" group=true>
                <div class="row tight">
                    <input type="range" min="0" max="100" step="5" class="grow" aria-label="Volume"
                        prop:value=move || percent().to_string()
                        on:input=move |ev| {
                            if let Ok(n) = event_target_value(&ev).parse::<u8>() {
                                edit(&|s| s.volume = n.min(100));
                            }
                        } />
                    <span class="muted">{move || format!("{}%", percent())}</span>
                </div>
            </Field>
            <div class="row">
                <button class="secondary" on:click=move |_| play(Tone::Done, s.with_untracked(|s| s.volume))>
                    "Preview"
                </button>
                <button class="secondary" on:click=move |_| play(Tone::Failed, s.with_untracked(|s| s.volume))>
                    "Preview failure"
                </button>
            </div>
        </section>
    }
}
