//! A color picker: a swatch that opens a square for saturation and
//! brightness, a hue bar, and other colors to pick from. It works with a
//! mouse, a finger or the arrow keys.

use leptos::html;
use leptos::prelude::*;
use wasm_bindgen::JsCast;

/// A color as hue, saturation and value (brightness), each from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hsv {
    pub h: f64,
    pub s: f64,
    pub v: f64,
}

impl Hsv {
    /// From `#rrggbb`.
    // r, g, b, h, s, v: the names the formulas go by.
    #[allow(clippy::many_single_char_names)]
    pub fn from_hex(hex: &str) -> Option<Self> {
        let hex = hex.strip_prefix('#')?;
        if hex.len() != 6 {
            return None;
        }
        let part = |i: usize| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok();
        let bytes = [part(0)?, part(2)?, part(4)?];
        let (top, low) = (bytes.iter().max().copied().unwrap_or(0), bytes.iter().min().copied().unwrap_or(0));
        let [r, g, b] = bytes.map(|n| f64::from(n) / 255.0);
        let (max, d) = (f64::from(top) / 255.0, f64::from(top - low) / 255.0);
        let h = if top == low {
            0.0
        } else if top == bytes[0] {
            ((g - b) / d).rem_euclid(6.0) / 6.0
        } else if top == bytes[1] {
            ((b - r) / d + 2.0) / 6.0
        } else {
            ((r - g) / d + 4.0) / 6.0
        };
        Some(Self { h, s: if top == 0 { 0.0 } else { d / max }, v: max })
    }

    /// As `#rrggbb`.
    // r, g, b, h, s, v: the names the formulas go by.
    #[allow(clippy::many_single_char_names)]
    pub fn to_hex(self) -> String {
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
        let byte = |n: f64| {
            // In 0..=255 after clamping, so the cast loses nothing.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
            let b = ((n + m) * 255.0).round().clamp(0.0, 255.0) as u8;
            b
        };
        format!("#{:02x}{:02x}{:02x}", byte(r), byte(g), byte(b))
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

#[component]
pub fn ColorPicker(
    /// `#rrggbb`.
    #[prop(into)]
    value: Signal<String>,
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
    // Kept apart from the value: a gray has no hue, but the hue bar keeps
    // its place while the color goes through gray.
    let hsv = RwSignal::new(Hsv::from_hex(&value.get_untracked()).unwrap_or(Hsv { h: 0.0, s: 0.0, v: 0.0 }));
    Effect::new(move |_| {
        let hex = value.get();
        if hsv.with_untracked(|c| c.to_hex()) != hex
            && let Some(mut c) = Hsv::from_hex(&hex)
        {
            if c.s == 0.0 || c.v == 0.0 {
                c.h = hsv.get_untracked().h;
            }
            hsv.set(c);
        }
    });
    let set = move |c: Hsv| {
        let c = Hsv { h: c.h.clamp(0.0, 1.0), s: c.s.clamp(0.0, 1.0), v: c.v.clamp(0.0, 1.0) };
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
                aria-expanded=move || open.get().to_string()
                style:background=move || value.get()
                on:click=move |_| open.update(|o| *o = !*o)></button>
            {move || open.get().then(|| view! {
                <div class="color-pop" role="dialog" aria-label=label>
                    <div class="color-square" tabindex="0" role="slider" aria-label="Saturation and brightness"
                        aria-valuetext=move || hsv.with(|c| format!("saturation {:.0}%, brightness {:.0}%", c.s * 100.0, c.v * 100.0))
                        style:background-color=move || Hsv { s: 1.0, v: 1.0, ..hsv.get() }.to_hex()
                        on:pointerdown=move |ev| press(ev, true)
                        on:pointermove=move |ev| follow(ev, true)
                        on:keydown=square_keys>
                        <span class="color-handle"
                            style:left=move || percent(hsv.get().s)
                            style:top=move || percent(1.0 - hsv.get().v)
                            style:background=move || value.get()></span>
                    </div>
                    <div class="color-hue" tabindex="0" role="slider" aria-label="Hue"
                        aria-valuemin="0" aria-valuemax="360"
                        aria-valuenow=move || format!("{:.0}", hsv.get().h * 360.0)
                        on:pointerdown=move |ev| press(ev, false)
                        on:pointermove=move |ev| follow(ev, false)
                        on:keydown=hue_keys>
                        <span class="color-handle"
                            style:left=move || percent(hsv.get().h)
                            style:background=move || Hsv { s: 1.0, v: 1.0, ..hsv.get() }.to_hex()></span>
                    </div>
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
                                            style:background=c.clone()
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
        assert_eq!(Hsv { h: 1.0 / 3.0, s: 1.0, v: 1.0 }.to_hex(), "#00ff00");
        assert_eq!(Hsv::from_hex("red"), None);
    }
}
