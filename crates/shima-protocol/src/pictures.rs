//! The smaller sizes avatars are served in. Browsers shrink pictures
//! quickly rather than well, so one shrunk many times over looks jagged: the
//! server shrinks it properly instead, to the size closest to the one shown
//! (like a texture's mipmaps, with smaller steps between them).

use serde::{Deserialize, Serialize};

/// The widths avatars are served in, in device pixels: each at most a
/// quarter more than the one before, so the browser has little left to
/// scale. Shown bigger than the last, they're the last.
pub const WIDTHS: [u32; 20] =
    [24, 28, 32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 640];

/// The box an avatar is shown in, which it's served just big enough to
/// fill: `?w=80`, or `?w=80&square=true`. Without `w`, it's served as it is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct PictureBox {
    #[serde(default)]
    pub w: Option<u32>,
    /// As high as wide, instead of 2:3 (a layout's avatar shape).
    #[serde(default)]
    pub square: bool,
}

impl PictureBox {
    /// The width and height to fill: a width from [`WIDTHS`], so nobody can
    /// ask for a picture in every size there is. `None` for the picture as
    /// it is.
    pub fn size(self) -> Option<(u32, u32)> {
        let asked = self.w?;
        let w = WIDTHS.into_iter().find(|w| *w >= asked)?;
        Some((w, if self.square { w } else { w * 3 / 2 }))
    }
}

/// An `<img>`'s `srcset` for the avatar at `url`.
pub fn srcset(url: &str, square: bool) -> String {
    let join = if url.contains('?') { '&' } else { '?' };
    let square = if square { "&square=true" } else { "" };
    WIDTHS.map(|w| format!("{url}{join}w={w}{square} {w}w")).join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_come_from_the_list() {
        let size = |w, square| PictureBox { w, square }.size();
        assert_eq!(size(Some(80), false), Some((80, 120)));
        assert_eq!(size(Some(81), true), Some((96, 96)));
        assert_eq!(size(Some(0), false), Some((24, 36)));
        assert_eq!(size(Some(5000), false), None);
        assert_eq!(size(None, true), None);
    }

    #[test]
    fn srcsets_keep_the_urls_query() {
        assert!(srcset("/a?v=1", false).starts_with("/a?v=1&w=24 24w, /a?v=1&w=28 28w, "));
        assert!(srcset("/a", true).ends_with(", /a?w=640&square=true 640w"));
    }
}
