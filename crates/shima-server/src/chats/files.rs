//! Files attached to a chat's messages: `data/chats/<id>/files/<sha256>`.
//!
//! Each file is kept once per chat, named by its content's SHA-256, so the
//! same picture on two swipes is one file. A file is deleted once no swipe
//! has it; one uploaded but never attached, when the chat next opens (see
//! [`sweep`]).

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use sha2::{Digest, Sha256};
use shima_protocol::chat::{Attachment, AttachmentKind, Chat, is_attachment_id};

use crate::characters::image_type;
use crate::storage;

/// The most an attached file can be.
pub const MAX_BYTES: usize = 64 * 1024 * 1024;

/// How long a file no message has is kept: long enough for one just
/// uploaded to be attached.
const UNUSED_FOR: Duration = Duration::from_hours(1);

/// How a file is shown, and the type it's served as: from its bytes. SVG,
/// HTML and anything not recognized are files to download, never shown.
pub fn sniff(bytes: &[u8]) -> (AttachmentKind, &'static str) {
    if let Some((mime, _)) = image_type(bytes) {
        return (AttachmentKind::Picture, mime);
    }
    let at = |i: usize, magic: &[u8]| bytes.get(i..i + magic.len()) == Some(magic);
    if at(4, b"ftyp") {
        // ISO media: the brand says what's in it.
        let brand = bytes.get(8..12).unwrap_or_default();
        return match brand {
            b"M4A " | b"M4B " | b"M4P " => (AttachmentKind::Audio, "audio/mp4"),
            b"avis" => (AttachmentKind::Picture, "image/avif"),
            b"qt  " => (AttachmentKind::Video, "video/quicktime"),
            b"heic" | b"heix" | b"mif1" | b"msf1" => (AttachmentKind::File, "application/octet-stream"),
            _ => (AttachmentKind::Video, "video/mp4"),
        };
    }
    if at(0, &[0x1a, 0x45, 0xdf, 0xa3]) {
        return (AttachmentKind::Video, "video/webm");
    }
    if at(0, b"OggS") {
        return (AttachmentKind::Audio, "audio/ogg");
    }
    if at(0, b"fLaC") {
        return (AttachmentKind::Audio, "audio/flac");
    }
    if at(0, b"RIFF") && at(8, b"WAVE") {
        return (AttachmentKind::Audio, "audio/wav");
    }
    // MP3: a tag, or a frame's sync bits (MPEG-1/2 layer III).
    if at(0, b"ID3")
        || (bytes.len() >= 2 && bytes[0] == 0xff && matches!(bytes[1], 0xfb | 0xf3 | 0xf2 | 0xfa))
    {
        return (AttachmentKind::Audio, "audio/mpeg");
    }
    (AttachmentKind::File, "application/octet-stream")
}

/// A file name fit to keep: its last path part, without control
/// characters, at most 200 characters.
pub fn clean_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let cleaned: String = last.chars().filter(|c| !c.is_control()).take(200).collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        "file".to_owned()
    } else {
        cleaned.to_owned()
    }
}

pub fn path_of(dir: &Path, id: &str) -> Option<PathBuf> {
    is_attachment_id(id).then(|| dir.join(id))
}

/// Keep `bytes` in the chat's files folder `dir`, as a file named `name`.
pub async fn store(dir: &Path, bytes: Vec<u8>, name: &str) -> anyhow::Result<Attachment> {
    let id = hex::encode(Sha256::digest(&bytes));
    let attachment = attachment(id.clone(), name, &bytes);
    let path = dir.join(&id);
    if tokio::fs::metadata(&path).await.is_ok() {
        // Already kept: mark it as new, so a sweep doesn't take it before
        // it's attached.
        let file = std::fs::File::options().append(true).open(&path)?;
        file.set_modified(SystemTime::now())?;
    } else {
        tokio::fs::create_dir_all(dir).await?;
        storage::write_atomic(&path, bytes).await?;
    }
    Ok(attachment)
}

/// What the file `bytes` is, named `name`.
fn attachment(id: String, name: &str, bytes: &[u8]) -> Attachment {
    let (kind, _) = sniff(bytes);
    let dimensions = if kind == AttachmentKind::Picture { super::dimensions::of(bytes) } else { None };
    Attachment { id, name: clean_name(name), size: bytes.len() as u64, kind, dimensions }
}

/// The attachment for the kept file `id`, named `name`: what it is comes
/// from the file, not from whoever names it.
pub async fn describe(dir: &Path, id: &str, name: &str) -> Option<Attachment> {
    let bytes = tokio::fs::read(path_of(dir, id)?).await.ok()?;
    Some(attachment(id.to_owned(), name, &bytes))
}

/// The files `chat`'s swipes have, and the pictures its cast has in it.
pub fn in_use(chat: &Chat) -> HashSet<String> {
    let attached = chat.messages.iter().flat_map(|m| &m.swipes).flat_map(|s| &s.attachments).map(|a| &a.id);
    attached.chain(cast_pictures(chat)).cloned().collect()
}

/// The pictures the cast has in `chat` instead of their own.
pub fn cast_pictures(chat: &Chat) -> impl Iterator<Item = &String> {
    chat.header.cast.iter().filter_map(|m| m.avatar.as_ref())
}

/// Delete the files `ids` from `dir`.
pub async fn delete(dir: &Path, ids: impl Iterator<Item = String>) {
    for id in ids {
        let Some(path) = path_of(dir, &id) else { continue };
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => tracing::warn!("deleting {}: {e}", path.display()),
        }
    }
}

/// Remove files from `dir` that aren't in `keep` and haven't been touched
/// for a while.
pub fn sweep(dir: &Path, keep: &HashSet<String>) {
    let Ok(items) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for item in items.flatten() {
        let name = item.file_name();
        let Some(name) = name.to_str() else { continue };
        if keep.contains(name) {
            continue;
        }
        let old = item
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| now.duration_since(t).unwrap_or_default() > UNUSED_FOR);
        // Temporary files from writes cut short go too.
        if old && let Err(e) = std::fs::remove_file(item.path()) {
            tracing::warn!("removing unused file {}: {e}", item.path().display());
        }
    }
}

/// Copy the files `ids` from one chat's files folder to another's.
pub async fn copy(from: &Path, to: &Path, ids: &HashSet<String>) -> anyhow::Result<()> {
    if ids.is_empty() {
        return Ok(());
    }
    tokio::fs::create_dir_all(to).await?;
    for id in ids {
        let (Some(src), Some(dst)) = (path_of(from, id), path_of(to, id)) else { continue };
        match tokio::fs::copy(&src, &dst).await {
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::warn!("branching: {} is missing", src.display());
            }
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sniffs_kinds() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n....").0, AttachmentKind::Picture);
        assert_eq!(sniff(b"<svg xmlns=\"http://www.w3.org/2000/svg\"></svg>").0, AttachmentKind::File);
        assert_eq!(sniff(b"<!DOCTYPE html><html>").0, AttachmentKind::File);
        assert_eq!(sniff(b"\0\0\0\x18ftypisom\0\0\x02\0").0, AttachmentKind::Video);
        assert_eq!(sniff(b"\0\0\0\x18ftypM4A \0\0\x02\0"), (AttachmentKind::Audio, "audio/mp4"));
        assert_eq!(sniff(b"\0\0\0\x18ftypavif\0\0\x02\0").0, AttachmentKind::Picture);
        assert_eq!(sniff(b"PK\x03\x04zip").0, AttachmentKind::File);
        assert_eq!(sniff(b"ID3\x04\0").0, AttachmentKind::Audio);
        assert_eq!(sniff(b"OggS\0").0, AttachmentKind::Audio);
        assert_eq!(sniff(b"RIFF\0\0\0\0WAVEfmt ").0, AttachmentKind::Audio);
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 ").0, AttachmentKind::Picture);
        assert_eq!(sniff(b"").0, AttachmentKind::File);
        assert_eq!(sniff(b"plain text").0, AttachmentKind::File);
    }

    #[test]
    fn cleans_names() {
        assert_eq!(clean_name("C:\\pics\\cat.png"), "cat.png");
        assert_eq!(clean_name("../../etc/passwd"), "passwd");
        assert_eq!(clean_name("a\nb.txt"), "ab.txt");
        assert_eq!(clean_name(".."), "file");
        assert_eq!(clean_name("  "), "file");
    }

    #[tokio::test]
    async fn stores_once_and_sweeps_unused() {
        let dir = std::env::temp_dir().join(format!("shima-files-{}", uuid::Uuid::new_v4()));
        let a = store(&dir, b"hello".to_vec(), "a.txt").await.unwrap();
        let b = store(&dir, b"hello".to_vec(), "b.txt").await.unwrap();
        assert_eq!(a.id, b.id);
        assert_eq!(b.name, "b.txt");
        assert_eq!(a.size, 5);
        assert_eq!(a.kind, AttachmentKind::File);
        let other = store(&dir, b"other".to_vec(), "c.txt").await.unwrap();
        assert_eq!(describe(&dir, &a.id, "x.txt").await.unwrap().size, 5);
        assert!(describe(&dir, "../x", "x").await.is_none());
        // Both are new: nothing goes yet.
        sweep(&dir, &HashSet::new());
        assert!(dir.join(&a.id).exists());
        // Make both old; only the one in use stays.
        for id in [&a.id, &other.id] {
            let f = std::fs::File::options().append(true).open(dir.join(id)).unwrap();
            f.set_modified(SystemTime::now() - Duration::from_hours(2)).unwrap();
        }
        sweep(&dir, &HashSet::from([a.id.clone()]));
        assert!(dir.join(&a.id).exists());
        assert!(!dir.join(&other.id).exists());
        let to = dir.with_extension("copy");
        copy(&dir, &to, &HashSet::from([a.id.clone()])).await.unwrap();
        assert!(to.join(&a.id).exists());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&to);
    }
}
