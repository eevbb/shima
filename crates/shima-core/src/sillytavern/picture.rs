//! SillyTavern's stand-in pictures: a character or persona made without a
//! picture gets one of its default pictures, saved again as its own file.

/// The default pictures, by [`fingerprint`]: `public/img/ai4.png` before and
/// since August 2024 (characters, and personas before September 2024),
/// and `public/img/user-default.png` (personas since).
const DEFAULTS: [(u32, u32, u64); 3] =
    [(100, 100, 0xd9d4_cd0e_3f16_e1cf), (512, 768, 0x4e83_78f6_cbaf_d41f), (512, 768, 0xb84b_7b76_3bf6_0d56)];

/// Whether `image` is one of SillyTavern's default pictures. They're
/// compared by their pixels: SillyTavern encodes the picture anew when it
/// saves a card, so its bytes differ.
pub fn is_default_picture(image: &[u8]) -> bool {
    let decoder = png::Decoder::new(std::io::Cursor::new(image));
    let Ok(mut reader) = decoder.read_info() else { return false };
    let (width, height) = (reader.info().width, reader.info().height);
    if !DEFAULTS.iter().any(|(w, h, _)| (*w, *h) == (width, height)) {
        return false;
    }
    let Some(size) = reader.output_buffer_size() else { return false };
    let mut buf = vec![0; size];
    let Ok(frame) = reader.next_frame(&mut buf) else { return false };
    if frame.bit_depth != png::BitDepth::Eight {
        return false;
    }
    let pixels = &buf[..frame.buffer_size()];
    let rgba: Vec<u8> = match frame.color_type {
        png::ColorType::Rgba => pixels.to_vec(),
        png::ColorType::Rgb => {
            pixels.as_chunks::<3>().0.iter().flat_map(|&[r, g, b]| [r, g, b, 255]).collect()
        }
        _ => return false,
    };
    let print = fingerprint(width, height, &rgba);
    DEFAULTS.iter().any(|(w, h, f)| (*w, *h, *f) == (width, height, print))
}

/// FNV-1a (64 bits) of the width and height (little-endian) and the RGBA
/// pixels.
fn fingerprint(width: u32, height: u32, rgba: &[u8]) -> u64 {
    let bytes = width.to_le_bytes().into_iter().chain(height.to_le_bytes()).chain(rgba.iter().copied());
    bytes.fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A PNG of `width` by `height` pixels, all `rgb`.
    fn png_of(width: u32, height: u32, rgb: [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().unwrap();
        let data: Vec<u8> = (0..width * height).flat_map(|_| rgb).collect();
        writer.write_image_data(&data).unwrap();
        writer.finish().unwrap();
        out
    }

    #[test]
    fn other_pictures_arent_defaults() {
        assert!(!is_default_picture(&png_of(512, 768, [40, 40, 40])));
        assert!(!is_default_picture(&png_of(3, 3, [0, 0, 0])));
        assert!(!is_default_picture(b"not a picture"));
    }

    #[test]
    fn the_fingerprint_is_of_the_size_and_pixels() {
        // Worked out by hand: the empty input's FNV-1a offset, then one
        // more byte each time.
        assert_eq!(fingerprint(0, 0, &[]), 0xa8c7_f832_281a_39c5);
        assert_ne!(fingerprint(1, 1, &[0, 0, 0, 255]), fingerprint(1, 1, &[0, 0, 0, 254]));
    }
}
