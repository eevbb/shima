//! A chat's author's note, in its details: text of its own that goes into
//! every prompt, where in it, and as whom.

use futures::channel::oneshot;
use futures::future::FutureExt;
use leptos::prelude::*;
use shima_protocol::Role;
use shima_protocol::chat::{AuthorsNote, ChatCommand, NotePlace};
use shima_protocol::presets::TokensRequest;

use crate::api::{SaveError, Versioned};
use crate::autosave::{Autosave, AutosaveBar, Spec};
use crate::socket::{ChatView, Socket};
use crate::tokens::token_counts;
use crate::ui::{Field, Stepper};

const INFO_PLACE: &str = "Before main prompt puts the note at the very beginning, ahead of everything in the \
preset. After main prompt puts it right before the chat's messages.\n\n\
In the chat puts it between the messages. Depth 0 is after the last message, 1 is before the last message, and so \
on. The closer it is to the end, the more it usually weighs on the next reply.";

const PLACES: [(NotePlace, &str, &str); 3] = [
    (NotePlace::BeforePrompt, "before_prompt", "Before main prompt"),
    (NotePlace::AfterPrompt, "after_prompt", "After main prompt"),
    (NotePlace::InChat, "in_chat", "In the chat"),
];

/// The note with its version, which is the note itself: what it was edited
/// from is known by what it says.
fn versioned(note: AuthorsNote) -> Versioned<AuthorsNote> {
    let version = serde_json::to_string(&note).ok();
    Versioned { value: note, version }
}

/// The chat's note as it is now, if the chat is still there.
fn current(view: ChatView) -> Option<AuthorsNote> {
    view.chat.try_with_untracked(|c| c.as_ref().map(|c| c.header.authors_note.clone())).flatten()
}

/// The note's editor, once the chat has loaded.
#[component]
pub fn AuthorsNoteSection(view: ChatView) -> impl IntoView {
    let loaded = Memo::new(move |_| view.chat.with(Option::is_some));
    move || {
        if loaded.get() {
            view! { <NoteEditor view /> }.into_any()
        } else {
            view! { <p class="muted small">"Loading…"</p> }.into_any()
        }
    }
}

#[component]
fn NoteEditor(view: ChatView) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let start = versioned(current(view).unwrap_or_default());
    let note = RwSignal::new(start.value);
    let auto = Autosave::new(Spec {
        label: "the author's note".into(),
        resource: None,
        version: start.version,
        read: Box::new(move || note.get()),
        write: Box::new(move |n| note.set(n)),
        save: Box::new(move |mine: AuthorsNote, from| {
            async move {
                if let Some(now) = current(view).map(versioned)
                    && now.version != from
                {
                    return Err(SaveError::Conflict(Box::new(now)));
                }
                let (tx, rx) = oneshot::channel();
                socket.command(view.id, ChatCommand::SetAuthorsNote { note: mine.clone() }, move |r| {
                    let _ = tx.send(r);
                });
                match rx.await {
                    Ok(Ok(())) => Ok(versioned(mine)),
                    Ok(Err(e)) => Err(SaveError::Failed(e)),
                    Err(_) => Err(SaveError::Failed("The connection was lost.".into())),
                }
            }
            .boxed_local()
        }),
        load: Box::new(move || {
            std::future::ready(current(view).map(versioned).ok_or_else(|| "The chat is closed.".to_owned()))
                .boxed_local()
        }),
    });
    let theirs = Memo::new(move |_| view.chat.with(|c| c.as_ref().map(|c| c.header.authors_note.clone())));
    // Read, not only tracked: a memo nothing has read doesn't follow the chat.
    auto.follow(move || theirs.with(|_| ()));

    let counted =
        token_counts(move || TokensRequest { texts: vec![note.with(|n| n.text.clone())], character: None });
    let place = Memo::new(move |_| note.with(|n| n.place));
    let role = Memo::new(move |_| note.with(|n| n.role));
    view! {
        <div class="stack authors-note">
            <AutosaveBar auto />
            <label class="field">
                <textarea
                    class="fold-empty open-on-focus"
                    aria-label="Author's note"
                    rows=4
                    placeholder="Sent with every reply in this chat"
                    prop:value=move || note.with(|n| n.text.clone())
                    on:input=move |ev| {
                        let text = event_target_value(&ev);
                        note.update(|n| n.text = text);
                    }
                ></textarea>
                <span class="field-foot">
                    <span class="grow"></span>
                    <span class="hint nowrap" title="Before macros are filled in">
                        {move || counted.with(|c| c.as_ref().map(|c| c.label(c.counts.counts.first().copied().unwrap_or(0))))}
                    </span>
                </span>
            </label>
            <div class="fields">
                <Field label="Where it goes" info=INFO_PLACE>
                    <select on:change=move |ev| {
                        let picked = event_target_value(&ev);
                        if let Some((p, ..)) = PLACES.iter().find(|(_, key, _)| *key == picked) {
                            note.update(|n| n.place = *p);
                        }
                    }>
                        {PLACES.map(|(p, key, label)| view! {
                            <option value=key selected=move || place.get() == p>{label}</option>
                        })}
                    </select>
                </Field>
                {move || (place.get() == NotePlace::InChat).then(|| view! {
                    <Field label="Depth" group=true>
                        <Stepper
                            label=Some("Depth".to_owned())
                            value=Signal::derive(move || note.with(|n| n.depth))
                            max=AuthorsNote::MAX_DEPTH
                            on_change=move |v| note.update(|n| n.depth = v)
                        />
                    </Field>
                })}
                <Field label="Role">
                    <select on:change=move |ev| {
                        let r = Role::parse(&event_target_value(&ev)).unwrap_or_default();
                        note.update(|n| n.role = r);
                    }>
                        {[(Role::System, "system"), (Role::User, "user"), (Role::Assistant, "assistant")].map(|(r, name)| view! {
                            <option value=name selected=move || role.get() == r>{name}</option>
                        })}
                    </select>
                </Field>
            </div>
        </div>
    }
}
