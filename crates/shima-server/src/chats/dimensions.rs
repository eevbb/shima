//! A picture's width and height, from its file's headers, as a browser
//! shows it (a JPEG turned by its EXIF orientation comes out turned).
//!
//! Kept with an attachment, so a message has its full height before the
//! picture loads.

/// Width and height in pixels, for PNG, GIF, JPEG, WebP and AVIF.
pub fn of(bytes: &[u8]) -> Option<(u32, u32)> {
    let size = if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some((be32(bytes, 16)?, be32(bytes, 20)?))
    } else if bytes.starts_with(b"GIF8") {
        Some((u32::from(le16(bytes, 6)?), u32::from(le16(bytes, 8)?)))
    } else if bytes.starts_with(&[0xff, 0xd8]) {
        jpeg(bytes)
    } else if bytes.get(..4) == Some(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        webp(bytes)
    } else if bytes.get(4..8) == Some(b"ftyp") {
        avif(bytes)
    } else {
        None
    };
    size.filter(|&(w, h)| w > 0 && h > 0)
}

fn be16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_be_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn le16(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?))
}

fn be32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

fn le24(b: &[u8], at: usize) -> Option<u32> {
    let s = b.get(at..at + 3)?;
    Some(u32::from(s[0]) | u32::from(s[1]) << 8 | u32::from(s[2]) << 16)
}

/// The frame's size, from its SOF segment, turned if the EXIF says so.
fn jpeg(b: &[u8]) -> Option<(u32, u32)> {
    let mut at = 2;
    let mut turned = false;
    loop {
        // Markers may be padded with extra 0xff bytes.
        while *b.get(at)? == 0xff && *b.get(at + 1)? == 0xff {
            at += 1;
        }
        if *b.get(at)? != 0xff {
            return None;
        }
        let marker = *b.get(at + 1)?;
        match marker {
            // No length: start of image, restart markers.
            0xd8 | 0xd0..=0xd7 | 0x01 => {
                at += 2;
                continue;
            }
            0xd9 | 0xda => return None,
            _ => {}
        }
        let len = usize::from(be16(b, at + 2)?);
        let segment = b.get(at + 4..at + 2 + len)?;
        match marker {
            0xe1 if segment.starts_with(b"Exif\0\0") => {
                turned = exif_orientation(&segment[6..]).is_some_and(|o| (5..=8).contains(&o));
            }
            // Start of frame (not DHT 0xc4, JPG 0xc8, DAC 0xcc).
            0xc0..=0xcf if !matches!(marker, 0xc4 | 0xc8 | 0xcc) => {
                let (h, w) = (u32::from(be16(segment, 1)?), u32::from(be16(segment, 3)?));
                return Some(if turned { (h, w) } else { (w, h) });
            }
            _ => {}
        }
        at += 2 + len;
    }
}

/// The orientation tag (0x0112) of a TIFF block's first IFD.
fn exif_orientation(tiff: &[u8]) -> Option<u16> {
    let little = match tiff.get(..2)? {
        b"II" => true,
        b"MM" => false,
        _ => return None,
    };
    let u16_at = |at| if little { le16(tiff, at) } else { be16(tiff, at) };
    let u32_at = |at| if little { le32(tiff, at) } else { be32(tiff, at) };
    let ifd = usize::try_from(u32_at(4)?).ok()?;
    let count = usize::from(u16_at(ifd)?);
    (0..count).map(|i| ifd + 2 + i * 12).find(|&e| u16_at(e) == Some(0x0112)).and_then(|e| u16_at(e + 8))
}

fn webp(b: &[u8]) -> Option<(u32, u32)> {
    match b.get(12..16)? {
        b"VP8 " => Some((u32::from(le16(b, 26)? & 0x3fff), u32::from(le16(b, 28)? & 0x3fff))),
        b"VP8L" => {
            let bits = le32(b, 21)?;
            Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
        }
        b"VP8X" => Some((le24(b, 24)? + 1, le24(b, 27)? + 1)),
        _ => None,
    }
}

/// The first `ispe` (image spatial extent) property, turned by an `irot`
/// of 90° or 270°.
fn avif(b: &[u8]) -> Option<(u32, u32)> {
    let find = |tag: &[u8]| b.windows(4).position(|w| w == tag);
    let at = find(b"ispe")?;
    let (w, h) = (be32(b, at + 8)?, be32(b, at + 12)?);
    let turned = find(b"irot").and_then(|i| b.get(i + 4)).is_some_and(|r| r & 1 == 1);
    Some(if turned { (h, w) } else { (w, h) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_and_gif() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend(640u32.to_be_bytes());
        png.extend(480u32.to_be_bytes());
        assert_eq!(of(&png), Some((640, 480)));
        assert_eq!(of(&shima_core::card::png::blank_png()), Some((1, 1)));
        assert_eq!(of(b"GIF89a\x20\x03\x58\x02"), Some((800, 600)));
        assert_eq!(of(b"\x89PNG\r\n\x1a\n"), None, "cut short");
        assert_eq!(of(b"plain text"), None);
    }

    /// A JPEG with an EXIF orientation (or none), then a frame of 300×200.
    fn jpeg_file(orientation: Option<u16>) -> Vec<u8> {
        let mut out = vec![0xff, 0xd8];
        if let Some(o) = orientation {
            let mut tiff = b"MM\0\x2a\0\0\0\x08".to_vec();
            tiff.extend(1u16.to_be_bytes()); // one entry
            tiff.extend([0x01, 0x12, 0, 3, 0, 0, 0, 1]);
            tiff.extend(o.to_be_bytes());
            tiff.extend([0, 0]);
            tiff.extend([0, 0, 0, 0]);
            let mut seg = b"Exif\0\0".to_vec();
            seg.extend(tiff);
            out.extend([0xff, 0xe1]);
            out.extend(u16::try_from(seg.len() + 2).unwrap().to_be_bytes());
            out.extend(seg);
        }
        // A quantization table first, then the frame.
        out.extend([0xff, 0xdb, 0, 4, 0, 0]);
        out.extend([0xff, 0xc0, 0, 11, 8, 0, 200, 1, 44, 3, 0, 0, 0]);
        out
    }

    #[test]
    fn jpeg_turned_by_exif() {
        assert_eq!(of(&jpeg_file(None)), Some((300, 200)));
        assert_eq!(of(&jpeg_file(Some(1))), Some((300, 200)));
        assert_eq!(of(&jpeg_file(Some(6))), Some((200, 300)));
        assert_eq!(of(&[0xff, 0xd8, 0xff, 0xda, 0, 2]), None);
    }

    #[test]
    fn webp_and_avif() {
        let mut lossy = b"RIFF\0\0\0\0WEBPVP8 \0\0\0\0\x9d\x01\x2a".to_vec();
        lossy.extend([0, 0, 0]);
        lossy.truncate(26);
        lossy.extend(400u16.to_le_bytes());
        lossy.extend(300u16.to_le_bytes());
        assert_eq!(of(&lossy), Some((400, 300)));
        let mut extended = b"RIFF\0\0\0\0WEBPVP8X\0\0\0\0\0\0\0\0".to_vec();
        extended.extend([0x1f, 0x03, 0x00, 0x57, 0x02, 0x00]); // 800-1, 600-1
        assert_eq!(of(&extended), Some((800, 600)));
        let lossless =
            [&b"RIFF\0\0\0\0WEBPVP8L\0\0\0\0\x2f"[..], &(99u32 + (49 << 14)).to_le_bytes()].concat();
        assert_eq!(of(&lossless), Some((100, 50)));
        let mut avif = b"\0\0\0\x18ftypavif\0\0\0\0".to_vec();
        avif.extend(b"\0\0\0\x14ispe\0\0\0\0");
        avif.extend(1920u32.to_be_bytes());
        avif.extend(1080u32.to_be_bytes());
        assert_eq!(of(&avif), Some((1920, 1080)));
        avif.extend(b"\0\0\0\x09irot\x01");
        assert_eq!(of(&avif), Some((1080, 1920)));
    }
}
