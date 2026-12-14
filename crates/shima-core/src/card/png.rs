//! Minimal PNG chunk reading/writing: enough to get and set the text chunks
//! that carry card data, without decoding or re-encoding the image.

const SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum PngError {
    #[error("not a PNG file")]
    NotPng,
    #[error("the PNG file is truncated or corrupt")]
    Corrupt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chunk<'a> {
    pub kind: [u8; 4],
    pub data: &'a [u8],
}

pub fn is_png(bytes: &[u8]) -> bool {
    bytes.starts_with(SIGNATURE)
}

/// All chunks, in order, up to and including `IEND`.
pub fn chunks(png: &[u8]) -> Result<Vec<Chunk<'_>>, PngError> {
    if !is_png(png) {
        return Err(PngError::NotPng);
    }
    let mut out = Vec::new();
    let mut pos = SIGNATURE.len();
    loop {
        let header = png.get(pos..pos + 8).ok_or(PngError::Corrupt)?;
        let len = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = [header[4], header[5], header[6], header[7]];
        let data_start = pos + 8;
        let data = png.get(data_start..data_start + len).ok_or(PngError::Corrupt)?;
        // CRC is not verified: some card tools write bad CRCs and the data is still fine.
        png.get(data_start + len..data_start + len + 4).ok_or(PngError::Corrupt)?;
        out.push(Chunk { kind, data });
        pos = data_start + len + 4;
        if &kind == b"IEND" {
            return Ok(out);
        }
    }
}

/// Uncompressed text chunks (`tEXt`, and `iTXt` without compression) as (keyword, text).
pub fn text_chunks(png: &[u8]) -> Result<Vec<(String, String)>, PngError> {
    Ok(chunks(png)?.into_iter().filter_map(|c| parse_text(&c)).collect())
}

fn parse_text(chunk: &Chunk<'_>) -> Option<(String, String)> {
    match &chunk.kind {
        b"tEXt" => {
            let nul = chunk.data.iter().position(|&b| b == 0)?;
            // tEXt is Latin-1; card payloads are base64 (ASCII) anyway.
            let latin1 = |b: &[u8]| b.iter().map(|&c| c as char).collect::<String>();
            Some((latin1(&chunk.data[..nul]), latin1(&chunk.data[nul + 1..])))
        }
        b"iTXt" => {
            let nul = chunk.data.iter().position(|&b| b == 0)?;
            let keyword = String::from_utf8_lossy(&chunk.data[..nul]).into_owned();
            let rest = chunk.data.get(nul + 1..)?;
            let (&compressed, rest) = rest.split_first()?;
            if compressed != 0 {
                return None;
            }
            let rest = rest.get(1..)?; // compression method
            let lang_end = rest.iter().position(|&b| b == 0)?;
            let rest = &rest[lang_end + 1..];
            let translated_end = rest.iter().position(|&b| b == 0)?;
            let text = String::from_utf8_lossy(&rest[translated_end + 1..]).into_owned();
            Some((keyword, text))
        }
        _ => None,
    }
}

fn write_chunk(out: &mut Vec<u8>, kind: [u8; 4], data: &[u8]) {
    // PNG chunks are limited to 2^31 bytes; a card is far smaller.
    let len = u32::try_from(data.len()).expect("PNG chunk under 4 GiB");
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(&kind);
    out.extend_from_slice(data);
    let mut crc = crc32fast::Hasher::new();
    crc.update(&kind);
    crc.update(data);
    out.extend_from_slice(&crc.finalize().to_be_bytes());
}

/// Copy `png`, dropping text chunks whose keyword matches `remove` and adding
/// `add` as `tEXt` chunks just before `IEND`. Text must be ASCII/Latin-1 safe
/// (callers pass base64).
pub fn rewrite_text_chunks(
    png: &[u8],
    remove: impl Fn(&str) -> bool,
    add: &[(&str, &str)],
) -> Result<Vec<u8>, PngError> {
    let chunks = chunks(png)?;
    let mut out =
        Vec::with_capacity(png.len() + add.iter().map(|(k, v)| k.len() + v.len() + 13).sum::<usize>());
    out.extend_from_slice(SIGNATURE);
    for chunk in chunks {
        if &chunk.kind == b"IEND" {
            for (keyword, text) in add {
                let mut data = Vec::with_capacity(keyword.len() + 1 + text.len());
                data.extend_from_slice(keyword.as_bytes());
                data.push(0);
                data.extend_from_slice(text.as_bytes());
                write_chunk(&mut out, *b"tEXt", &data);
            }
        } else if parse_text(&chunk).is_some_and(|(keyword, _)| remove(&keyword)) {
            continue;
        }
        write_chunk(&mut out, chunk.kind, chunk.data);
    }
    Ok(out)
}

/// A tiny valid-structure PNG (1x1 transparent) for tests and for cards with no image.
pub fn blank_png() -> Vec<u8> {
    let mut out = SIGNATURE.to_vec();
    // 1x1, 8-bit RGBA.
    write_chunk(&mut out, *b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]);
    // zlib stream of one scanline: filter 0 + 4 zero bytes (stored block).
    write_chunk(
        &mut out,
        *b"IDAT",
        &[0x78, 0x01, 0x01, 0x05, 0x00, 0xfa, 0xff, 0, 0, 0, 0, 0, 0x00, 0x05, 0x00, 0x01],
    );
    write_chunk(&mut out, *b"IEND", &[]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_and_replace_text_chunks() {
        let png = blank_png();
        assert!(text_chunks(&png).unwrap().is_empty());
        let with = rewrite_text_chunks(&png, |_| false, &[("chara", "AAAA"), ("Comment", "hi")]).unwrap();
        assert_eq!(
            text_chunks(&with).unwrap(),
            [("chara".into(), "AAAA".into()), ("Comment".into(), "hi".into())]
        );

        let replaced = rewrite_text_chunks(&with, |k| k == "chara", &[("chara", "BBBB")]).unwrap();
        assert_eq!(
            text_chunks(&replaced).unwrap(),
            [("Comment".into(), "hi".into()), ("chara".into(), "BBBB".into())]
        );
        // Image chunks untouched.
        let kinds = |p: &[u8]| chunks(p).unwrap().iter().map(|c| c.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&replaced), [*b"IHDR", *b"IDAT", *b"tEXt", *b"tEXt", *b"IEND"]);
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(chunks(b"hello").unwrap_err(), PngError::NotPng);
        let mut truncated = blank_png();
        truncated.truncate(30);
        assert_eq!(chunks(&truncated).unwrap_err(), PngError::Corrupt);
    }

    #[test]
    fn reads_uncompressed_itxt() {
        let mut png = SIGNATURE.to_vec();
        write_chunk(&mut png, *b"IHDR", &[0; 13]);
        write_chunk(&mut png, *b"iTXt", b"chara\0\0\0en\0\0eyJ9");
        write_chunk(&mut png, *b"IEND", &[]);
        assert_eq!(text_chunks(&png).unwrap(), [("chara".into(), "eyJ9".into())]);
    }
}
