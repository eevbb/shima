//! SillyTavern's stand-in pictures: a character or persona made without a
//! picture gets one of its default pictures, saved again as its own file.
//!
//! The copies aren't byte for byte the same as the originals: SillyTavern
//! encodes the picture anew when it saves a card, and older versions also
//! scaled it to their avatar size (the old 100×100 one to 400×600 or
//! 512×768). So pictures are compared by a coarse grid of average colors
//! instead, which survives scaling and re-encoding.

/// Grid columns and rows; 2:3, the shape SillyTavern's avatars are cut to.
const COLUMNS: usize = 8;
const ROWS: usize = 12;
/// Values in a grid: three colors a cell.
const CELLS: usize = COLUMNS * ROWS * 3;

type Grid = [u8; CELLS];

/// The grids of the default pictures: `public/img/ai4.png` before and since
/// August 2024 (characters, and personas before September 2024), and
/// `public/img/user-default.png` (personas since).
const DEFAULTS: [Grid; 3] = [OLD_AI4, AI4, USER_DEFAULT];

/// How far, on average over every value, a grid may be from a default's and
/// still count as that default, out of 255.
///
/// Measured: copies scaled up or down with any of the usual filters came
/// within 2.9 of their original; the three defaults are 16.5 to 30.5 apart
/// from one another; other pictures tried were 41 or more away. 8 sits well
/// clear of the first and well short of the others.
const TOLERANCE: usize = 8;

/// Whether `image` is one of SillyTavern's default pictures.
pub fn is_default_picture(image: &[u8]) -> bool {
    grid_of(image).is_some_and(|grid| {
        DEFAULTS.iter().any(|default| {
            let apart: usize = grid.iter().zip(default).map(|(a, b)| usize::from(a.abs_diff(*b))).sum();
            apart <= TOLERANCE * CELLS
        })
    })
}

/// The picture's middle 2:3, in [`COLUMNS`] by [`ROWS`] cells, each the
/// average (rounded down) of its pixels' red, green and blue. Transparency
/// is left out. `None` if it isn't a PNG that can be read.
fn grid_of(image: &[u8]) -> Option<Grid> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(image));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let frame = reader.next_frame(&mut buf).ok()?;
    let (width, height) = (frame.width as usize, frame.height as usize);
    let channels = match frame.color_type {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => return None,
    };
    let rgb = |x: usize, y: usize| {
        let at = (y * width + x) * channels;
        let p = &buf[at..at + channels];
        if channels < 3 { [p[0]; 3] } else { [p[0], p[1], p[2]] }
    };
    let (cut_w, cut_h) =
        if width * 3 > height * 2 { (height * 2 / 3, height) } else { (width, width * 3 / 2) };
    if cut_w < COLUMNS || cut_h < ROWS {
        return None;
    }
    let (left, top) = ((width - cut_w) / 2, (height - cut_h) / 2);
    let mut grid = [0; CELLS];
    for row in 0..ROWS {
        let (y0, y1) = (top + row * cut_h / ROWS, top + (row + 1) * cut_h / ROWS);
        for column in 0..COLUMNS {
            let (x0, x1) = (left + column * cut_w / COLUMNS, left + (column + 1) * cut_w / COLUMNS);
            let mut sum = [0u64; 3];
            for y in y0..y1 {
                for x in x0..x1 {
                    for (s, v) in sum.iter_mut().zip(rgb(x, y)) {
                        *s += u64::from(v);
                    }
                }
            }
            let count = ((x1 - x0) * (y1 - y0)) as u64;
            let cell = (row * COLUMNS + column) * 3;
            for (g, s) in grid[cell..cell + 3].iter_mut().zip(sum) {
                *g = u8::try_from(s / count).unwrap_or(u8::MAX);
            }
        }
    }
    Some(grid)
}

#[rustfmt::skip]
const OLD_AI4: Grid = [
        149, 127, 143, 149, 127, 143, 144, 123, 138, 89, 76, 85, 86, 74, 83, 139, 119, 133, 149, 127, 143, 149, 127, 143,
        149, 127, 143, 149, 127, 143, 55, 48, 53, 28, 23, 27, 28, 24, 27, 35, 30, 34, 149, 127, 143, 149, 127, 143,
        149, 127, 143, 149, 127, 143, 23, 20, 22, 55, 47, 53, 71, 60, 68, 2, 2, 2, 149, 127, 143, 149, 127, 143,
        149, 127, 143, 137, 117, 132, 2, 1, 2, 5, 5, 5, 68, 57, 65, 0, 0, 0, 119, 102, 114, 149, 127, 143,
        149, 127, 143, 149, 127, 143, 48, 42, 46, 24, 20, 23, 19, 16, 19, 30, 26, 29, 146, 125, 140, 149, 127, 143,
        149, 127, 143, 149, 127, 143, 125, 108, 121, 15, 12, 14, 12, 10, 11, 106, 91, 102, 149, 127, 143, 149, 127, 143,
        149, 127, 143, 148, 126, 142, 84, 72, 81, 0, 0, 0, 0, 0, 0, 66, 57, 64, 145, 124, 139, 149, 127, 143,
        101, 87, 97, 25, 22, 24, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 17, 15, 17, 95, 82, 91,
        0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        13, 11, 12, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 11, 10, 11,
        148, 127, 142, 138, 118, 133, 123, 106, 118, 114, 98, 110, 114, 97, 109, 122, 104, 117, 136, 116, 131, 148, 126, 142,
        149, 127, 143, 149, 127, 143, 149, 127, 143, 149, 127, 143, 149, 127, 143, 149, 127, 143, 149, 127, 143, 149, 127, 143,
    ];

#[rustfmt::skip]
const AI4: Grid = [
        149, 127, 143, 149, 127, 143, 139, 118, 133, 89, 76, 85, 90, 76, 86, 139, 119, 134, 149, 127, 143, 149, 127, 143,
        149, 127, 143, 148, 126, 142, 32, 27, 31, 28, 24, 27, 24, 20, 23, 30, 26, 29, 148, 126, 142, 149, 127, 143,
        149, 127, 143, 143, 122, 137, 10, 8, 9, 74, 63, 71, 81, 69, 78, 2, 2, 2, 141, 120, 135, 149, 127, 143,
        149, 127, 143, 116, 99, 111, 2, 2, 2, 7, 6, 6, 79, 67, 76, 1, 1, 1, 115, 98, 111, 149, 127, 143,
        149, 127, 143, 132, 113, 127, 10, 8, 9, 30, 25, 29, 32, 27, 31, 9, 8, 9, 132, 113, 127, 149, 127, 143,
        149, 127, 143, 149, 127, 143, 75, 63, 71, 32, 27, 31, 22, 19, 21, 74, 63, 71, 149, 127, 143, 149, 127, 143,
        149, 127, 143, 149, 127, 143, 111, 95, 107, 1, 0, 1, 1, 0, 1, 111, 94, 106, 149, 127, 143, 149, 127, 143,
        144, 123, 139, 87, 74, 84, 12, 10, 11, 1, 1, 1, 1, 1, 1, 12, 10, 11, 88, 75, 84, 144, 123, 139,
        18, 15, 17, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1, 18, 15, 17,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        40, 34, 38, 18, 15, 17, 4, 4, 4, 1, 1, 1, 1, 1, 1, 4, 3, 4, 18, 15, 17, 40, 34, 38,
        149, 127, 143, 149, 127, 143, 148, 126, 142, 144, 123, 139, 144, 123, 138, 148, 126, 142, 149, 127, 143, 149, 127, 143,
    ];

#[rustfmt::skip]
const USER_DEFAULT: Grid = [
        101, 101, 101, 101, 101, 101, 94, 94, 94, 60, 60, 60, 61, 61, 61, 94, 94, 94, 101, 101, 101, 101, 101, 101,
        101, 101, 101, 100, 100, 100, 22, 22, 22, 19, 19, 19, 16, 16, 16, 21, 21, 21, 100, 100, 100, 101, 101, 101,
        101, 101, 101, 97, 97, 97, 7, 7, 7, 50, 50, 50, 55, 55, 55, 2, 1, 2, 95, 95, 95, 101, 101, 101,
        101, 101, 101, 79, 79, 79, 1, 1, 1, 5, 5, 5, 54, 54, 54, 1, 1, 1, 78, 78, 78, 101, 101, 101,
        101, 101, 101, 90, 90, 90, 7, 7, 7, 21, 20, 21, 22, 22, 22, 6, 6, 6, 90, 89, 90, 101, 101, 101,
        101, 101, 101, 101, 101, 101, 51, 51, 51, 22, 22, 22, 15, 15, 15, 50, 50, 50, 101, 101, 101, 101, 101, 101,
        101, 101, 101, 101, 101, 101, 75, 75, 75, 1, 0, 1, 1, 0, 1, 75, 75, 75, 101, 101, 101, 101, 101, 101,
        98, 98, 98, 59, 59, 59, 8, 8, 8, 1, 1, 1, 1, 1, 1, 8, 8, 8, 60, 60, 60, 98, 98, 98,
        12, 12, 12, 0, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 0, 1, 12, 12, 12,
        1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
        27, 27, 27, 12, 12, 12, 3, 3, 3, 1, 1, 1, 1, 1, 1, 3, 3, 3, 13, 12, 13, 27, 27, 27,
        101, 101, 101, 101, 101, 101, 100, 100, 100, 98, 98, 98, 98, 97, 98, 100, 100, 100, 101, 101, 101, 101, 101, 101,
    ];

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG of `width` by `height` pixels, each `pixel(x, y)`.
    fn png_of(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let data: Vec<u8> = (0..height)
            .flat_map(|y| (0..width).map(move |x| (x, y)))
            .flat_map(|(x, y)| pixel(x, y))
            .collect();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        out
    }

    /// A picture drawn from a grid ([`COLUMNS`] by [`ROWS`]), `scale` pixels
    /// a cell.
    fn drawn(grid: &Grid, scale: u32) -> Vec<u8> {
        png_of(8 * scale, 12 * scale, |x, y| {
            let cell = ((y / scale) as usize * COLUMNS + (x / scale) as usize) * 3;
            [grid[cell], grid[cell + 1], grid[cell + 2]]
        })
    }

    #[test]
    fn the_defaults_are_found_at_any_size() {
        for default in &DEFAULTS {
            assert!(is_default_picture(&drawn(default, 10)));
            assert!(is_default_picture(&drawn(default, 64)));
        }
    }

    #[test]
    fn other_pictures_arent_defaults() {
        assert!(!is_default_picture(&png_of(512, 768, |_, _| [40, 40, 40])));
        assert!(!is_default_picture(&png_of(512, 768, |x, y| [
            u8::try_from(x % 256).unwrap(),
            u8::try_from(y % 256).unwrap(),
            90
        ])));
        assert!(!is_default_picture(&png_of(3, 3, |_, _| [0, 0, 0])));
        assert!(!is_default_picture(b"not a picture"));
    }

    #[test]
    fn the_middle_is_what_counts() {
        // Wider than 2:3: the sides are cut off.
        let mut grid = AI4;
        grid[0] = 0;
        let wide = png_of(16, 12, |x, y| {
            if (4..12).contains(&x) {
                let cell = ((y as usize) * COLUMNS + x as usize - 4) * 3;
                [grid[cell], grid[cell + 1], grid[cell + 2]]
            } else {
                [255, 0, 0]
            }
        });
        assert_eq!(grid_of(&wide), Some(grid));
    }
}
