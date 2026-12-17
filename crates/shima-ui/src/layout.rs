//! Layouts: how the chat is arranged and sized. What every look has (the
//! list, the editor, applying the one in use) is in `looks.rs`.

use leptos::prelude::*;
use shima_protocol::layouts::{
    self, AVATAR_SIZES, AvatarShape, BubbleWidth, CHAT_WIDTHS, DEFAULT_LAYOUT, Detail, Layout, MESSAGE_GAPS,
    MessageAction,
};
use shima_protocol::settings::UserSettings;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::looks::{Look, NumberSetting};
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

/// The details messages can show or hide (the avatar aside, which is with
/// the avatars), and a hint.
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
    layout: RwSignal<Layout>,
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
            <input type="checkbox" prop:checked=move || layout.with(|l| !l.hidden.contains(&detail))
                on:change=move |ev| {
                    let on = event_target_checked(&ev);
                    layout.update(|l| {
                        if on {
                            l.hidden.remove(&detail);
                        } else {
                            l.hidden.insert(detail);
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
fn ActionsList(layout: RwSignal<Layout>) -> impl IntoView {
    let reorder = Reorder::new();
    let rows = move || {
        layout.with(|l| {
            let mut rows: Vec<Option<MessageAction>> = l.buttons.iter().copied().map(Some).collect();
            rows.push(None);
            rows.extend(l.menu.iter().copied().map(Some));
            rows
        })
    };
    let dropped = move |order: Vec<Uuid>| {
        let actions: Vec<Option<MessageAction>> = order
            .iter()
            .map(|k| MessageAction::ALL.into_iter().find(|a| action_key(Some(*a)) == *k))
            .collect();
        let line = actions.iter().position(Option::is_none).unwrap_or(actions.len());
        layout.update(|l| {
            l.buttons = actions[..line].iter().flatten().copied().collect();
            l.menu = actions[line..].iter().flatten().copied().collect();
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

impl Look for Layout {
    const WHAT: &'static str = "layout";
    const TITLE: &'static str = "Layouts";
    const PAGE: &'static str = "/layouts";
    const RESOURCE: Resource = Resource::Layouts;
    const DEFAULT: Uuid = DEFAULT_LAYOUT;
    const KEY: &'static str = "layout";

    fn id(&self) -> Uuid {
        self.id
    }
    fn name(&self) -> &str {
        &self.name
    }
    fn set_name(&mut self, name: String) {
        self.name = name;
    }
    fn plain(name: &str) -> Self {
        Layout { name: name.into(), ..Layout::default() }
    }
    fn built_in() -> Vec<Self> {
        layouts::built_in().into()
    }
    fn looks_like(&self, other: &Self) -> bool {
        Layout::looks_like(self, other)
    }
    fn chosen(settings: &UserSettings) -> Option<Uuid> {
        settings.layout_id
    }
    fn choose(settings: &mut UserSettings, id: Option<Uuid>) {
        settings.layout_id = id;
    }
    fn css(&self) -> String {
        Layout::css(self)
    }
    const CLASSES: &'static [&'static str] = &[
        "bubbles",
        "wide-bubbles",
        "message-borders",
        "user-right",
        "hide-avatar",
        "hide-time",
        "hide-provider",
        "hide-stop-reason",
        "hide-number",
        "hide-tokens",
        "hide-timer",
        "hide-swipe-count",
    ];
    fn classes(&self) -> Vec<&'static str> {
        Layout::classes(self)
    }

    /// Two messages, drawn as this layout has them.
    fn preview(&self) -> AnyView {
        let mut classes = Layout::classes(self);
        if self.avatar_shape == AvatarShape::Portrait {
            classes.push("portrait");
        }
        let class = format!("layout-sketch {}", classes.join(" "));
        let round = format!("border-radius: {}%", self.avatar_corners);
        // The space between, at about the sketch's scale.
        let gap = format!("--message-gap: {}px", self.message_gap.div_ceil(4));
        view! {
            <span class=class style=gap aria-hidden="true">
                {["char", "user"].map(|who| view! {
                    <span class=format!("sketch-msg {who}")>
                        <span class="sketch-avatar" style=round.clone() />
                        <span class="sketch-text" />
                    </span>
                })}
            </span>
        }
        .into_any()
    }

    fn editor(layout: RwSignal<Self>) -> AnyView {
        let edit = move |f: &dyn Fn(&mut Layout)| layout.update(|l| f(l));
        let get = move |f: fn(&Layout) -> u32| Signal::derive(move || layout.with(f));
        let shape = move || layout.with(|l| l.avatar_shape);
        // Memos: what's shown by them is made again only when they change.
        let full = Memo::new(move |_| layout.with(|l| l.chat_width.is_none()));
        let bubbles = Memo::new(move |_| layout.with(|l| l.bubbles));
        let avatars = Memo::new(move |_| layout.with(|l| !l.hidden.contains(&Detail::Avatar)));
        view! {
            <section class="card stack">
                <h2>"Avatars"</h2>
                <p class="muted small">"Characters' and personas' avatars, beside messages and in lists."</p>
                {detail_setting(layout, Detail::Avatar, "In the chat", "Beside messages and the message box")}
                {move || avatars.get().then(|| view! {
                    <NumberSetting label="Size" hint="Beside messages" value=get(|l| l.avatar_size) unit="px"
                        min=AVATAR_SIZES.0 max=AVATAR_SIZES.1
                        on_change=move |n| edit(&|l| l.avatar_size = n) />
                })}
                <div class="look-setting">
                    <span class="grow">"Shape"</span>
                    <div class="segmented" role="group" aria-label="Shape">
                        {[(AvatarShape::Portrait, "Portrait"), (AvatarShape::Square, "Square")].map(|(s, text)| view! {
                            <button type="button" class="small" aria-pressed=move || (shape() == s).to_string()
                                on:click=move |_| edit(&|l| l.avatar_shape = s)>{text}</button>
                        })}
                    </div>
                </div>
                <NumberSetting label="Corners" hint="How round; at 50% a square is a circle"
                    value=get(|l| l.avatar_corners) unit="%" min=0 max=50
                    on_change=move |n| edit(&|l| l.avatar_corners = n) />
            </section>
            <section class="card stack">
                <h2>"Messages"</h2>
                <div class="look-setting">
                    <span class="grow">"Style"</span>
                    <div class="segmented" role="group" aria-label="Message style">
                        {[(false, "Rows"), (true, "Bubbles")].map(|(on, text)| view! {
                            <button type="button" class="small" aria-pressed=move || (bubbles.get() == on).to_string()
                                on:click=move |_| edit(&|l| l.bubbles = on)>{text}</button>
                        })}
                    </div>
                </div>
                {move || bubbles.get().then(|| {
                    view! {
                        <div class="look-setting">
                            <span class="grow">"Bubbles' width"</span>
                            <div class="segmented" role="group" aria-label="Bubbles' width">
                                {[(BubbleWidth::Text, "Fit text"), (BubbleWidth::Full, "Full")].map(|(w, text)| view! {
                                    <button type="button" class="small"
                                        aria-pressed=move || (layout.with(|l| l.bubble_width) == w).to_string()
                                        on:click=move |_| edit(&|l| l.bubble_width = w)>{text}</button>
                                })}
                            </div>
                        </div>
                    }
                })}
                <label class="look-setting">
                    <span class="grow option-text">
                        <span>"Borders"</span>
                        <span class="muted small">"Around each message and the creator's notes"</span>
                    </span>
                    <input type="checkbox" prop:checked=move || layout.with(|l| l.borders)
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            edit(&|l| l.borders = on);
                        } />
                </label>
                <NumberSetting label="Space between messages" value=get(|l| l.message_gap) unit="px"
                    min=MESSAGE_GAPS.0 max=MESSAGE_GAPS.1
                    on_change=move |n| edit(&|l| l.message_gap = n) />
                <label class="look-setting">
                    <span class="grow option-text">
                        <span>"Your messages on the right"</span>
                    </span>
                    <input type="checkbox" prop:checked=move || layout.with(|l| l.user_right)
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            edit(&|l| l.user_right = on);
                        } />
                </label>
                <label class="look-setting">
                    <span class="grow option-text">
                        <span>"Full-width chat"</span>
                    </span>
                    <input type="checkbox" prop:checked=full
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            edit(&|l| l.chat_width = if on { None } else { Layout::default().chat_width });
                        } />
                </label>
                {move || (!full.get()).then(|| view! {
                    <NumberSetting label="Chat width" hint="At most" unit="px" step=20
                        value=get(|l| l.chat_width.unwrap_or_default())
                        min=CHAT_WIDTHS.0 max=CHAT_WIDTHS.1
                        on_change=move |n| edit(&|l| l.chat_width = Some(n)) />
                })}
            </section>
            <section class="card stack">
                <h2>"Message details"</h2>
                {DETAILS.map(|(d, label, hint)| detail_setting(layout, d, label, hint))}
            </section>
            <section class="card stack">
                <h2>"Message actions"</h2>
                <p class="muted small">"Drag to order them. Those above the line are buttons on each message."</p>
                <ActionsList layout />
            </section>
        }
        .into_any()
    }
}
