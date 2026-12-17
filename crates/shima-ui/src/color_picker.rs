//! A color picker: a swatch that opens a square for saturation and
//! brightness, a hue bar, a slider and a box for each channel (RGB or HSV,
//! and alpha, out of 255 or of 1), a hex box, and other colors to pick
//! from. It works with a mouse, a finger or the keys.

use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

/// A color as hue, saturation and value (brightness), and alpha
/// (opacity), each from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hsv {
    pub h: f64,
    pub s: f64,
    pub v: f64,
    pub a: f64,
}

impl Hsv {
    /// From red, green and blue, each from 0 to 1.
    // r, g, b, h, s, v: the names the formulas go by.
    #[allow(clippy::many_single_char_names)]
    pub fn from_rgb(rgb: [f64; 3]) -> Self {
        let [r, g, b] = rgb.map(|n| n.clamp(0.0, 1.0));
        let max = r.max(g).max(b);
        let d = max - r.min(g).min(b);
        let h = if d <= f64::EPSILON {
            0.0
        } else if r >= g && r >= b {
            ((g - b) / d).rem_euclid(6.0) / 6.0
        } else if g >= b {
            ((b - r) / d + 2.0) / 6.0
        } else {
            ((r - g) / d + 4.0) / 6.0
        };
        Self { h, s: if max <= f64::EPSILON { 0.0 } else { d / max }, v: max, a: 1.0 }
    }

    /// As red, green and blue, each from 0 to 1.
    // r, g, b, h, s, v: the names the formulas go by.
    #[allow(clippy::many_single_char_names)]
    pub fn to_rgb(self) -> [f64; 3] {
        let (h, s, v) = (self.h.rem_euclid(1.0) * 6.0, self.s.clamp(0.0, 1.0), self.v.clamp(0.0, 1.0));
        let c = v * s;
        let x = c * (1.0 - (h % 2.0 - 1.0).abs());
        let (r, g, b) = match h {
            h if h < 1.0 => (c, x, 0.0),
            h if h < 2.0 => (x, c, 0.0),
            h if h < 3.0 => (0.0, c, x),
            h if h < 4.0 => (0.0, x, c),
            h if h < 5.0 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = v - c;
        [r + m, g + m, b + m]
    }

    /// From `#rrggbb` or `#rrggbbaa`.
    pub fn from_hex(hex: &str) -> Option<Self> {
        let hex = hex.strip_prefix('#')?;
        if hex.len() != 6 && hex.len() != 8 {
            return None;
        }
        let part = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok().map(|n| f64::from(n) / 255.0);
        let a = if hex.len() == 8 { part(6)? } else { 1.0 };
        Some(Self { a, ..Self::from_rgb([part(0)?, part(2)?, part(4)?]) })
    }

    /// As `#rrggbb`, or `#rrggbbaa` if it's see-through.
    pub fn to_hex(self) -> String {
        let byte = |n: f64| {
            // In 0..=255 after clamping, so the cast loses nothing.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let byte = (n * 255.0).round().clamp(0.0, 255.0) as u8;
            byte
        };
        let [r, g, b] = self.to_rgb().map(byte);
        match byte(self.a) {
            255 => format!("#{r:02x}{g:02x}{b:02x}"),
            a => format!("#{r:02x}{g:02x}{b:02x}{a:02x}"),
        }
    }

    /// It without its opacity.
    fn opaque(self) -> Self {
        Self { a: 1.0, ..self }
    }

    /// This color with its hue kept from `before` if it has none (a gray),
    /// so the hue stays put while a color passes through gray.
    fn hue_from(mut self, before: Self) -> Self {
        if self.s <= f64::EPSILON || self.v <= f64::EPSILON {
            self.h = before.h;
        }
        self
    }
}

/// A color as typed: `#abc`, `#aabbcc`, or either with an alpha digit or
/// two after (`#abcd`, `#aabbccdd`), with or without the `#`, any case. As
/// `#rrggbb`, or `#rrggbbaa` if it's see-through.
pub fn parse_hex(text: &str) -> Option<String> {
    let hex = text.trim().trim_start_matches('#').to_ascii_lowercase();
    let mut hex: String = match hex.len() {
        3 | 4 => hex.chars().flat_map(|c| [c, c]).collect(),
        6 | 8 => hex,
        _ => return None,
    };
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    if hex.len() == 8 && hex.ends_with("ff") {
        hex.truncate(6);
    }
    Some(format!("#{hex}"))
}

/// Which channels the sliders show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Hsv,
    Rgb,
}

/// What the channels count up to: 255 (hue in degrees, saturation and
/// brightness in percent), or 1.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scale {
    Whole,
    Unit,
}

/// A channel: one of the mode's three, or alpha (index 3).
#[derive(Debug, Clone, Copy)]
struct Channel {
    mode: Mode,
    index: usize,
}

const ALPHA: usize = 3;

impl Channel {
    fn all(mode: Mode) -> [Channel; 4] {
        [0, 1, 2, ALPHA].map(|index| Channel { mode, index })
    }

    fn letter(self) -> &'static str {
        match self.mode {
            Mode::Hsv => ["H", "S", "V", "A"][self.index],
            Mode::Rgb => ["R", "G", "B", "A"][self.index],
        }
    }

    fn name(self) -> &'static str {
        match self.mode {
            Mode::Hsv => ["Hue", "Saturation", "Brightness", "Alpha"][self.index],
            Mode::Rgb => ["Red", "Green", "Blue", "Alpha"][self.index],
        }
    }

    /// Its value in `c`, from 0 to 1.
    fn get(self, c: Hsv) -> f64 {
        match (self.mode, self.index) {
            (_, ALPHA) => c.a,
            (Mode::Hsv, i) => [c.h, c.s, c.v][i],
            (Mode::Rgb, i) => c.to_rgb()[i],
        }
    }

    /// `c` with this channel set to `x` (from 0 to 1).
    fn set(self, c: Hsv, x: f64) -> Hsv {
        let x = x.clamp(0.0, 1.0);
        match (self.mode, self.index) {
            (_, ALPHA) => Hsv { a: x, ..c },
            (Mode::Hsv, i) => {
                let mut parts = [c.h, c.s, c.v];
                parts[i] = x;
                Hsv { h: parts[0], s: parts[1], v: parts[2], a: c.a }
            }
            (Mode::Rgb, i) => {
                let mut rgb = c.to_rgb();
                rgb[i] = x;
                Hsv { a: c.a, ..Hsv::from_rgb(rgb).hue_from(c) }
            }
        }
    }

    /// What 1 is shown as.
    fn top(self, scale: Scale) -> f64 {
        match (scale, self.mode) {
            (Scale::Unit, _) => 1.0,
            (Scale::Whole, Mode::Rgb) => 255.0,
            (Scale::Whole, Mode::Hsv) => [360.0, 100.0, 100.0, 100.0][self.index],
        }
    }

    fn unit(self, scale: Scale) -> &'static str {
        match (scale, self.mode) {
            (Scale::Whole, Mode::Hsv) => ["°", "%", "%", "%"][self.index],
            _ => "",
        }
    }

    fn show(self, c: Hsv, scale: Scale) -> String {
        let n = self.get(c) * self.top(scale);
        match scale {
            Scale::Whole => format!("{}", n.round()),
            Scale::Unit => {
                let text = format!("{n:.3}");
                text.trim_end_matches('0').trim_end_matches('.').to_owned()
            }
        }
    }

    /// A typed value, as from 0 to 1.
    fn parse(self, text: &str, scale: Scale) -> Option<f64> {
        let n: f64 = text.trim().trim_end_matches(['°', '%']).trim().parse().ok()?;
        n.is_finite().then(|| (n / self.top(scale)).clamp(0.0, 1.0))
    }

    /// The slider's background: the colors it goes through.
    fn track(self, c: Hsv) -> String {
        if self.mode == Mode::Hsv && self.index == 0 {
            return "linear-gradient(to right, #f00, #ff0, #0f0, #0ff, #00f, #f0f, #f00)".into();
        }
        // Alpha's goes from see-through, over a checkerboard; the others'
        // show the color without its opacity.
        if self.index == ALPHA {
            return format!(
                "linear-gradient(to right, {}, {}), {CHECKERS}",
                self.set(c, 0.0).to_hex(),
                self.set(c, 1.0).to_hex()
            );
        }
        let c = c.opaque();
        format!("linear-gradient(to right, {}, {})", self.set(c, 0.0).to_hex(), self.set(c, 1.0).to_hex())
    }
}

const SETUP_KEY: &str = "shima.color-picker";

/// A checkerboard, to show see-through colors over.
pub const CHECKERS: &str = "repeating-conic-gradient(#c8c8c8 0 25%, #fff 0 50%) 0 0 / 10px 10px";

/// A CSS background of `color`: on the left as it is without its opacity,
/// on the right as it is, over a checkerboard. So a color that's nearly
/// see-through still shows what it is.
pub fn over_checkers(color: &str) -> String {
    let solid = if color.len() == 9 && color.starts_with('#') { &color[..7] } else { color };
    format!("linear-gradient(to right, {solid} 50%, {color} 50%), {CHECKERS}")
}

/// The mode and scale last chosen.
fn load_setup() -> (Mode, Scale) {
    let stored = window().local_storage().ok().flatten().and_then(|s| s.get_item(SETUP_KEY).ok().flatten());
    let stored = stored.unwrap_or_default();
    (
        if stored.contains("rgb") { Mode::Rgb } else { Mode::Hsv },
        if stored.contains("unit") { Scale::Unit } else { Scale::Whole },
    )
}

fn save_setup(mode: Mode, scale: Scale) {
    let text = format!(
        "{} {}",
        if mode == Mode::Rgb { "rgb" } else { "hsv" },
        if scale == Scale::Unit { "unit" } else { "whole" }
    );
    if let Ok(Some(s)) = window().local_storage() {
        let _ = s.set_item(SETUP_KEY, &text);
    }
}

/// Where a pointer is within `el`, from 0 to 1 across and down.
fn fraction(el: &web_sys::Element, ev: &web_sys::PointerEvent) -> (f64, f64) {
    let r = el.get_bounding_client_rect();
    let x = (f64::from(ev.client_x()) - r.left()) / r.width().max(1.0);
    let y = (f64::from(ev.client_y()) - r.top()) / r.height().max(1.0);
    (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))
}

/// How far an arrow key moves: further with Shift.
fn step(ev: &web_sys::KeyboardEvent) -> f64 {
    if ev.shift_key() { 0.1 } else { 0.01 }
}

/// What a picker's swatch shows.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Swatch {
    /// Its color.
    #[default]
    Set,
    /// It's unset, and is this other color: a dot of it.
    Follows(String),
    /// It's unset, and no color: struck out.
    Unset,
}

#[component]
pub fn ColorPicker(
    /// `#rrggbb` or `#rrggbbaa`: the color, or where an unset one starts.
    #[prop(into)]
    value: Signal<String>,
    /// What its swatch shows, if not its color.
    #[prop(optional, into)]
    swatch: Signal<Swatch>,
    on_change: impl Fn(String) + Copy + Send + Sync + 'static,
    /// What the color is for.
    label: &'static str,
    /// Other colors to pick from, like the rest of a theme's.
    #[prop(into)]
    swatches: Signal<Vec<String>>,
) -> impl IntoView {
    let open = RwSignal::new(false);
    let root = NodeRef::<html::Div>::new();
    let button = NodeRef::<html::Button>::new();
    // Opened, all of it is brought into sight, as little as that takes (on
    // a phone, one low on the page would open partly below it).
    let pop = NodeRef::<html::Div>::new();
    Effect::new(move |_| {
        if let Some(pop) = pop.get() {
            let options = web_sys::ScrollIntoViewOptions::new();
            options.set_block(web_sys::ScrollLogicalPosition::Nearest);
            pop.scroll_into_view_with_scroll_into_view_options(&options);
        }
    });
    // Kept apart from the value: a gray has no hue, but the hue bar keeps
    // its place while the color goes through gray.
    let hsv = RwSignal::new(Hsv::from_hex(&value.get_untracked()).unwrap_or(Hsv {
        h: 0.0,
        s: 0.0,
        v: 0.0,
        a: 1.0,
    }));
    Effect::new(move |_| {
        let hex = value.get();
        if hsv.with_untracked(|c| c.to_hex()) != hex
            && let Some(c) = Hsv::from_hex(&hex)
        {
            hsv.set(c.hue_from(hsv.get_untracked()));
        }
    });
    let (mode, scale) = load_setup();
    let (mode, scale) = (RwSignal::new(mode), RwSignal::new(scale));
    Effect::new(move |_| save_setup(mode.get(), scale.get()));
    let set = move |c: Hsv| {
        let c = Hsv {
            h: c.h.clamp(0.0, 1.0),
            s: c.s.clamp(0.0, 1.0),
            v: c.v.clamp(0.0, 1.0),
            a: c.a.clamp(0.0, 1.0),
        };
        hsv.set(c);
        on_change(c.to_hex());
    };
    let close = move || {
        open.set(false);
        if let Some(b) = button.get_untracked() {
            let _ = b.focus();
        }
    };
    // A press outside closes it.
    let outside = window_event_listener(leptos::ev::pointerdown, move |ev| {
        if !open.get_untracked() {
            return;
        }
        let inside = ev
            .target()
            .and_then(|t| t.dyn_into::<web_sys::Node>().ok())
            .zip(root.get_untracked())
            .is_some_and(|(t, root)| root.contains(Some(&t)));
        if !inside {
            open.set(false);
        }
    });
    on_cleanup(move || outside.remove());

    // Dragging: the square sets saturation (across) and brightness (up),
    // the bar the hue.
    let drag = move |ev: &web_sys::PointerEvent, square: bool| {
        let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::Element>().ok()) else {
            return;
        };
        let (x, y) = fraction(&el, ev);
        let c = hsv.get_untracked();
        set(if square { Hsv { s: x, v: 1.0 - y, ..c } } else { Hsv { h: x, ..c } });
    };
    let press = move |ev: web_sys::PointerEvent, square: bool| {
        ev.prevent_default();
        if let Some(el) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::HtmlElement>().ok()) {
            let _ = el.set_pointer_capture(ev.pointer_id());
            let _ = el.focus();
        }
        drag(&ev, square);
    };
    let follow = move |ev: web_sys::PointerEvent, square: bool| {
        let held = ev
            .current_target()
            .and_then(|t| t.dyn_into::<web_sys::Element>().ok())
            .is_some_and(|el| el.has_pointer_capture(ev.pointer_id()));
        if held {
            drag(&ev, square);
        }
    };
    let square_keys = move |ev: web_sys::KeyboardEvent| {
        let (d, c) = (step(&ev), hsv.get_untracked());
        let moved = match ev.key().as_str() {
            "ArrowLeft" => Hsv { s: c.s - d, ..c },
            "ArrowRight" => Hsv { s: c.s + d, ..c },
            "ArrowUp" => Hsv { v: c.v + d, ..c },
            "ArrowDown" => Hsv { v: c.v - d, ..c },
            _ => return,
        };
        ev.prevent_default();
        set(moved);
    };
    let hue_keys = move |ev: web_sys::KeyboardEvent| {
        let (d, c) = (step(&ev), hsv.get_untracked());
        let moved = match ev.key().as_str() {
            "ArrowLeft" | "ArrowDown" => Hsv { h: c.h - d, ..c },
            "ArrowRight" | "ArrowUp" => Hsv { h: c.h + d, ..c },
            _ => return,
        };
        ev.prevent_default();
        set(moved);
    };
    let percent = |n: f64| format!("{:.1}%", n * 100.0);

    view! {
        <div class="color-picker" node_ref=root
            on:keydown=move |ev| if ev.key() == "Escape" && open.get_untracked() {
                ev.stop_propagation();
                close();
            }>
            <button type="button" class="color-swatch" node_ref=button aria-label=label aria-haspopup="dialog"
                class:follows=move || matches!(swatch.get(), Swatch::Follows(_))
                class:unset=move || swatch.get() == Swatch::Unset
                aria-expanded=move || open.get().to_string()
                style:background=move || (swatch.get() == Swatch::Set).then(|| over_checkers(&value.get()))
                on:click=move |_| open.update(|o| *o = !*o)>
                {move || match swatch.get() {
                    Swatch::Follows(c) => Some(view! { <span class="color-dot" style:background=over_checkers(&c) /> }),
                    _ => None,
                }}
            </button>
            {move || open.get().then(|| view! {
                <div class="color-pop" role="dialog" aria-label=label node_ref=pop>
                    <div class="color-square" tabindex="0" role="slider" aria-label="Saturation and brightness"
                        aria-valuetext=move || hsv.with(|c| format!("saturation {:.0}%, brightness {:.0}%", c.s * 100.0, c.v * 100.0))
                        style:background-color=move || Hsv { s: 1.0, v: 1.0, ..hsv.get() }.opaque().to_hex()
                        on:pointerdown=move |ev| press(ev, true)
                        on:pointermove=move |ev| follow(ev, true)
                        on:keydown=square_keys>
                        <span class="color-handle"
                            style:left=move || percent(hsv.get().s)
                            style:top=move || percent(1.0 - hsv.get().v)
                            style:background=move || hsv.get().opaque().to_hex()></span>
                    </div>
                    <div class="color-hue" tabindex="0" role="slider" aria-label="Hue"
                        aria-valuemin="0" aria-valuemax="360"
                        aria-valuenow=move || format!("{:.0}", hsv.get().h * 360.0)
                        on:pointerdown=move |ev| press(ev, false)
                        on:pointermove=move |ev| follow(ev, false)
                        on:keydown=hue_keys>
                        <span class="color-handle"
                            style:left=move || percent(hsv.get().h)
                            style:background=move || Hsv { s: 1.0, v: 1.0, ..hsv.get() }.opaque().to_hex()></span>
                    </div>
                    <div class="color-setup">
                        <div class="segmented" role="group" aria-label="Channels">
                            {[(Mode::Hsv, "HSV"), (Mode::Rgb, "RGB")].map(|(m, text)| view! {
                                <button type="button" class="small" aria-pressed=move || (mode.get() == m).to_string()
                                    on:click=move |_| mode.set(m)>{text}</button>
                            })}
                        </div>
                        <div class="segmented" role="group" aria-label="Out of">
                            {[(Scale::Whole, "0–255"), (Scale::Unit, "0–1")].map(|(sc, text)| view! {
                                <button type="button" class="small" aria-pressed=move || (scale.get() == sc).to_string()
                                    title=if sc == Scale::Whole { "Red, green and blue out of 255; hue in degrees, saturation and brightness in percent" } else { "Every channel from 0 to 1" }
                                    on:click=move |_| scale.set(sc)>{text}</button>
                            })}
                        </div>
                    </div>
                    <div class="color-channels">
                        {move || Channel::all(mode.get()).map(|ch| {
                            let top = move || ch.top(scale.get());
                            view! {
                                <label class="color-channel">
                                    <span class="color-letter" title=ch.name()>{ch.letter()}</span>
                                    <input type="range" min="0" aria-label=ch.name()
                                        max=move || top().to_string()
                                        step=move || if scale.get() == Scale::Whole { "1" } else { "0.001" }
                                        prop:value=move || (ch.get(hsv.get()) * top()).to_string()
                                        style:background=move || ch.track(hsv.get())
                                        on:input=move |ev| {
                                            if let Ok(n) = event_target_value(&ev).parse::<f64>() {
                                                set(ch.set(hsv.get_untracked(), n / top()));
                                            }
                                        } />
                                    <input class="mono color-num" inputmode="decimal" spellcheck="false"
                                        aria-label=format!("{} as a number", ch.name())
                                        prop:value=move || ch.show(hsv.get(), scale.get())
                                        on:change=move |ev| {
                                            let input = event_target::<web_sys::HtmlInputElement>(&ev);
                                            match ch.parse(&input.value(), scale.get_untracked()) {
                                                Some(x) => set(ch.set(hsv.get_untracked(), x)),
                                                None => input.set_value(&ch.show(hsv.get_untracked(), scale.get_untracked())),
                                            }
                                        } />
                                    <span class="color-unit muted small">{move || ch.unit(scale.get())}</span>
                                </label>
                            }
                        }).collect_view()}
                    </div>
                    <label class="color-channel">
                        <span class="color-letter">"#"</span>
                        <input class="mono color-hex" spellcheck="false" aria-label="Hex"
                            prop:value=move || value.get().trim_start_matches('#').to_owned()
                            on:change=move |ev| {
                                let input = event_target::<web_sys::HtmlInputElement>(&ev);
                                match parse_hex(&input.value()).and_then(|h| Hsv::from_hex(&h)) {
                                    Some(c) => set(c.hue_from(hsv.get_untracked())),
                                    None => input.set_value(value.get_untracked().trim_start_matches('#')),
                                }
                            } />
                    </label>
                    {move || {
                        let mut list = swatches.get();
                        list.sort();
                        list.dedup();
                        (!list.is_empty()).then(|| view! {
                            <div class="color-swatches">
                                {list.into_iter().map(|c| {
                                    let pick = c.clone();
                                    view! {
                                        <button type="button" class="color-chip" title=c.clone() aria-label=format!("Use {c}")
                                            style:background=over_checkers(&c)
                                            on:click=move |_| on_change(pick.clone())></button>
                                    }
                                }).collect_view()}
                            </div>
                        })
                    }}
                </div>
            })}
        </div>
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_back() {
        for hex in ["#000000", "#ffffff", "#ff0000", "#15161a", "#8fa8ff", "#7ad69a", "#e0b45c", "#3d5bd1"] {
            assert_eq!(Hsv::from_hex(hex).unwrap().to_hex(), hex);
        }
        let red = Hsv::from_hex("#ff0000").unwrap();
        assert_eq!((red.h, red.s, red.v), (0.0, 1.0, 1.0));
        assert_eq!(Hsv { h: 1.0 / 3.0, s: 1.0, v: 1.0, a: 1.0 }.to_hex(), "#00ff00");
        assert_eq!(Hsv::from_hex("red"), None);
        let half = Hsv::from_hex("#ff000080").unwrap();
        assert!((half.a - 128.0 / 255.0).abs() < 1e-9);
        assert_eq!(half.to_hex(), "#ff000080");
    }

    #[test]
    fn colors_as_typed() {
        assert_eq!(parse_hex("#ABC").as_deref(), Some("#aabbcc"));
        assert_eq!(parse_hex(" 12ab9F ").as_deref(), Some("#12ab9f"));
        assert_eq!(parse_hex("#12ab9"), None);
        assert_eq!(parse_hex("#abc8").as_deref(), Some("#aabbcc88"));
        assert_eq!(parse_hex("AABBCCFF").as_deref(), Some("#aabbcc"));
        assert_eq!(parse_hex("red"), None);
    }

    #[test]
    fn channels() {
        let c = Hsv::from_hex("#3d5bd1").unwrap();
        let green = Channel { mode: Mode::Rgb, index: 1 };
        assert_eq!(green.show(c, Scale::Whole), "91");
        assert_eq!(green.set(c, 1.0).to_hex(), "#3dffd1");
        let hue = Channel { mode: Mode::Hsv, index: 0 };
        assert_eq!(hue.parse("120°", Scale::Whole), Some(1.0 / 3.0));
        assert_eq!(hue.show(Hsv { h: 0.5, s: 1.0, v: 1.0, a: 1.0 }, Scale::Unit), "0.5");
        let alpha = Channel { mode: Mode::Rgb, index: ALPHA };
        assert_eq!(alpha.set(c, 0.0).to_hex(), "#3d5bd100");
        assert_eq!(alpha.show(alpha.set(c, 0.5), Scale::Whole), "128");
        assert!(green.set(alpha.set(c, 0.0), 1.0).a.abs() < 1e-9);
        assert_eq!(green.parse("300", Scale::Whole), Some(1.0));
        // Through gray and back, the hue stays.
        let gray = Channel { mode: Mode::Hsv, index: 1 }.set(c, 0.0);
        assert!((gray.h - c.h).abs() < 1e-9);
        let red = Channel { mode: Mode::Rgb, index: 0 };
        let grayed = Hsv::from_rgb([0.5, 0.5, 0.5]).hue_from(c);
        assert!((red.set(grayed, 0.5).h - c.h).abs() < 1e-9);
    }
}
