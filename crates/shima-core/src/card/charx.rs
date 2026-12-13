//! CHARX: a zip with `card.json` (CCv3) at the root plus asset files
//! referenced as `embeded://path/in/zip`.

use std::io::{Cursor, Read, Write};

use zip::write::SimpleFileOptions;

/// Refuse archives that would expand past this (zip-bomb guard).
pub const MAX_TOTAL_UNCOMPRESSED: u64 = 512 * 1024 * 1024;

#[derive(Debug, thiserror::Error)]
pub enum CharxError {
    #[error("not a valid CHARX/zip file: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("the CHARX file has no card.json")]
    MissingCard,
    #[error("the CHARX file is too large once unpacked")]
    TooLarge,
    #[error("reading the CHARX file failed: {0}")]
    Io(#[from] std::io::Error),
}

pub fn is_zip(bytes: &[u8]) -> bool {
    bytes.starts_with(b"PK\x03\x04")
}

pub struct CharxContents {
    pub card_json: Vec<u8>,
    /// Every other file, as (path inside the zip, bytes).
    pub files: Vec<(String, Vec<u8>)>,
}

pub fn read(bytes: &[u8]) -> Result<CharxContents, CharxError> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes))?;
    let mut total = 0u64;
    let mut card_json = None;
    let mut files = Vec::new();
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        if file.is_dir() {
            continue;
        }
        let name = file.name()?.replace('\\', "/");
        // Don't trust the declared size alone: cap what we actually read.
        let budget = MAX_TOTAL_UNCOMPRESSED - total;
        let mut data = Vec::new();
        (&mut file).take(budget + 1).read_to_end(&mut data)?;
        total += data.len() as u64;
        if total > MAX_TOTAL_UNCOMPRESSED {
            return Err(CharxError::TooLarge);
        }
        if name == "card.json" {
            card_json = Some(data);
        } else {
            files.push((name, data));
        }
    }
    Ok(CharxContents { card_json: card_json.ok_or(CharxError::MissingCard)?, files })
}

pub fn write(card_json: &[u8], files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, CharxError> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    let deflate = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    zip.start_file("card.json", deflate)?;
    zip.write_all(card_json)?;
    for (path, data) in files {
        // Images are already compressed.
        let stored = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file(path.as_str(), stored)?;
        zip.write_all(data)?;
    }
    Ok(zip.finish()?.into_inner())
}
