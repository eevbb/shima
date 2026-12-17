//! What messages show, and which of their actions are buttons: the
//! Messages card of the settings.

use leptos::prelude::*;
use shima_protocol::messages::{Detail, MessageAction};
use shima_protocol::settings::UserSettings;
use uuid::Uuid;

use crate::ui::{Ic, Icon, Reorder};

/// What an action is called, and its icon.
pub fn action_look(action: MessageAction) -> (&'static str, Ic) {
    match action {
        MessageAction::Edit => ("Edit", Ic::Edit),
        MessageAction::Swipes => ("Swipes", Ic::Swipes),
        MessageAction::AddAbove => ("Add a message above", Ic::InsertAbove),
        MessageAction::Branch => ("Branch from here", Ic::Branch),
        MessageAction::DeleteSwipe => ("Delete this swipe", Ic::DeleteSwipe),
        MessageAction::DeleteMessage => ("Delete message", Ic::Trash),
    }
}

/// The details messages can show or hide, and a hint.
const DETAILS: [(Detail, &str, &str); 7] = [
    (Detail::Time, "Time", ""),
    (Detail::Provider, "Provider", "What wrote a reply"),
    (Detail::StopReason, "Stop reason", "Why a reply ended"),
    (Detail::Number, "Number", "Its place in the chat"),
    (Detail::Tokens, "Tokens", ""),
    (Detail::Timer, "Writing time", ""),
    (Detail::SwipeCount, "Swipe count", "On messages without the swipe arrows"),
];

/// A checkbox showing `detail`.
fn detail_setting(
    form: RwSignal<UserSettings>,
    detail: Detail,
    label: &'static str,
    hint: &'static str,
) -> impl IntoView {
    view! {
        <label class="look-setting">
            <span class="grow option-text">
                <span>{label}</span>
                {(!hint.is_empty()).then(|| view! { <span class="muted small">{hint}</span> })}
            </span>
            <input type="checkbox" prop:checked=move || form.with(|s| s.messages.shows(detail))
                on:change=move |ev| {
                    let on = event_target_checked(&ev);
                    form.update(|s| {
                        if on {
                            s.messages.hidden.remove(&detail);
                        } else {
                            s.messages.hidden.insert(detail);
                        }
                    });
                } />
        </label>
    }
}

/// The key of a row of the actions list: an action, or the line between
/// the buttons and the menu.
fn action_key(action: Option<MessageAction>) -> Uuid {
    action.map_or(Uuid::from_u128(u128::MAX), |a| {
        Uuid::from_u128(MessageAction::ALL.iter().position(|b| *b == a).unwrap_or_default() as u128 + 1)
    })
}

/// The actions in order, buttons above the line and the menu's below:
/// rows are dragged across it.
#[component]
fn ActionsList(form: RwSignal<UserSettings>) -> impl IntoView {
    let reorder = Reorder::new();
    let rows = move || {
        form.with(|s| {
            let m = &s.messages;
            let mut rows: Vec<Option<MessageAction>> = m.buttons.iter().copied().map(Some).collect();
            rows.push(None);
            rows.extend(m.menu.iter().copied().map(Some));
            rows
        })
    };
    let dropped = move |order: Vec<Uuid>| {
        let actions: Vec<Option<MessageAction>> = order
            .iter()
            .map(|k| MessageAction::ALL.into_iter().find(|a| action_key(Some(*a)) == *k))
            .collect();
        let line = actions.iter().position(Option::is_none).unwrap_or(actions.len());
        form.update(|s| {
            s.messages.buttons = actions[..line].iter().flatten().copied().collect();
            s.messages.menu = actions[line..].iter().flatten().copied().collect();
        });
    };
    view! {
        <ul class="action-order" node_ref=reorder.list()>
            {move || reorder.arrange(rows(), |a| action_key(*a)).into_iter().map(|(place, action)| {
                let row = match action {
                    Some(a) => {
                        let (label, icon) = action_look(a);
                        view! { <Icon icon /><span class="grow">{label}</span> }.into_any()
                    }
                    None => view! {
                        <span class="grow action-line">"Below: in the "<Icon icon=Ic::More />" menu"</span>
                    }.into_any(),
                };
                view! {
                    <li class="action-row" class:line=action.is_none() class:moving=reorder.is_moving(place)
                        data-sort=place.to_string() data-action=action.map(|a| action_look(a).0)>
                        {reorder.grip(place, dropped)}
                        {row}
                    </li>
                }
            }).collect_view()}
        </ul>
    }
}

/// The settings' cards for messages: their details, and their actions.
#[component]
pub fn MessageSettingsCards(form: RwSignal<UserSettings>) -> impl IntoView {
    view! {
        <section class="card stack">
            <h2>"Message details"</h2>
            {DETAILS.map(|(d, label, hint)| detail_setting(form, d, label, hint))}
        </section>
        <section class="card stack">
            <h2>"Message actions"</h2>
            <p class="muted small">"Drag to order them. Those above the line are buttons on each message."</p>
            <ActionsList form />
        </section>
    }
}
