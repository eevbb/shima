//! A sound when a chat's replies are done, so you can look away while
//! they're written (Settings: "Message notifications").
//!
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

use std::cell::{Cell, RefCell};

use gloo_timers::callback::Timeout;
use leptos::prelude::*;
use shima_protocol::chat::GenerationOutcome;
use shima_protocol::settings::{ReplySound, SoundWhen};
use uuid::Uuid;
use wasm_bindgen::closure::Closure;
use wasm_bindgen::{JsCast, JsValue};
use web_sys::{AudioContext, AudioContextState, OscillatorType, VisibilityState};

use crate::util::{store, stored};

/// The last replies a tab of this browser played (or skipped) a sound for.
const CLAIM_KEY: &str = "shima.chime.claimed";

#[derive(Debug, Clone, Copy)]
pub enum Tone {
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
    static LISTENING: Cell<bool> = const { Cell::new(false) };
    /// The user's setting, as last loaded.
    static SOUND: Cell<Option<ReplySound>> = const { Cell::new(None) };
}

/// Keep the user's setting, to go by when replies end.
pub fn set(sound: ReplySound) {
    SOUND.set(Some(sound));
}

fn sound() -> ReplySound {
    SOUND.get().unwrap_or_default()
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
        if sound().when != SoundWhen::Off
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
    let s = sound();
    if s.when == SoundWhen::Off {
        return;
    }
    let claim = id.to_string();
    if shown && looking() {
        store(CLAIM_KEY, &claim);
        if s.when == SoundWhen::Always {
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

/// Play `tone` at `volume` (percent).
pub fn play(tone: Tone, volume: u8) {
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
