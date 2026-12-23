//! Layouts: how the chat is arranged and sized. What every look has (the
//! list, the editor, applying the one in use) is in `looks.rs`.

use leptos::prelude::*;
use shima_protocol::layouts::{
    self, AVATAR_SIZES, AvatarShape, BubbleHeight, BubbleWidth, CHAT_WIDTHS, DEFAULT_LAYOUT, Layout,
    MESSAGE_GAPS,
};
use shima_protocol::settings::UserSettings;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::looks::{Look, Looks, NumberSetting};

/// Whether the layout shown has square avatars, so they're asked for in
/// that shape.
#[derive(Clone, Copy)]
pub struct SquareAvatars(pub Memo<bool>);

impl SquareAvatars {
    pub fn provide() {
        let looks = expect_context::<Looks<Layout>>();
        provide_context(Self(Memo::new(move |_| {
            looks.shown().is_some_and(|l| l.avatar_shape == AvatarShape::Square)
        })));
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
    fn built_in_id(&self) -> Option<Uuid> {
        self.built_in
    }
    fn updated_at(&self) -> u64 {
        self.updated_at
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
        layouts::built_in()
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
    const CLASSES: &'static [&'static str] =
        &["bubbles", "wide-bubbles", "short-bubbles", "message-borders", "user-right", "hide-avatar"];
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
        let avatars = Memo::new(move |_| layout.with(|l| l.chat_avatars));
        view! {
            <section class="card stack">
                <h2>"Avatars"</h2>
                <p class="muted small">"Characters' and personas' avatars, beside messages and in lists."</p>
                <label class="look-setting">
                    <span class="grow option-text"><span>"Show chat avatars"</span></span>
                    <input type="checkbox" prop:checked=avatars
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            edit(&|l| l.chat_avatars = on);
                        } />
                </label>
                {move || avatars.get().then(|| view! {
                    <NumberSetting label="Size" hint="Beside messages" value=get(|l| l.avatar_size) unit="px"
                        min=AVATAR_SIZES.0 max=AVATAR_SIZES.1
                        on_change=move |n| edit(&|l| l.avatar_size = n) />
                    <label class="look-setting">
                        <span class="grow option-text">
                            <span>"Details under avatars"</span>
                            <span class="muted small">"Message number, tokens and time; else under the message"</span>
                        </span>
                        <input type="checkbox" prop:checked=move || layout.with(|l| l.details_under_avatar)
                            on:change=move |ev| {
                                let on = event_target_checked(&ev);
                                edit(&|l| l.details_under_avatar = on);
                            } />
                    </label>
                })}
                <div class="look-setting">
                    <span class="grow option-text">"Shape"</span>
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
                    <span class="grow option-text">"Style"</span>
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
                            <span class="grow option-text">"Bubbles' width"</span>
                            <div class="segmented" role="group" aria-label="Bubbles' width">
                                {[(BubbleWidth::Text, "Fit text"), (BubbleWidth::Full, "Full")].map(|(w, text)| view! {
                                    <button type="button" class="small"
                                        aria-pressed=move || (layout.with(|l| l.bubble_width) == w).to_string()
                                        on:click=move |_| edit(&|l| l.bubble_width = w)>{text}</button>
                                })}
                            </div>
                        </div>
                        <div class="look-setting">
                            <span class="grow option-text">"Bubbles' height"</span>
                            <div class="segmented" role="group" aria-label="Bubbles' height">
                                {[(BubbleHeight::Text, "Fit text"), (BubbleHeight::Avatar, "Avatar")].map(|(h, text)| view! {
                                    <button type="button" class="small"
                                        aria-pressed=move || (layout.with(|l| l.bubble_height) == h).to_string()
                                        on:click=move |_| edit(&|l| l.bubble_height = h)>{text}</button>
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

        }
        .into_any()
    }
}
