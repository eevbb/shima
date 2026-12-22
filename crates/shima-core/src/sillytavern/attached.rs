//! Files attached to SillyTavern messages, from a message's `extra`.
//!
//! SillyTavern has kept them several ways over time: `media` (pictures,
//! video, sound) and `files` lists now, and before them `image`,
//! `image_swipes`, `video` and `file`. Their URLs point into the user data
//! folder (`user/images/<character>/...`, `user/files/...`), or are `data:`
//! URLs or links to other sites.

use base64::Engine;
use serde_json::Value;

use super::{percent_decoded, str_of};

/// A file a message had.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attached {
    pub from: AttachedFrom,
    /// Its name, as shown: `cat.png`.
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachedFrom {
    /// A file in the user data folder, by its path there: `user/images/Aki/a.png`.
    Folder(String),
    /// The file itself, from a `data:` URL.
    Data(Vec<u8>),
    /// Elsewhere: a link to another site, or a path outside the user data
    /// folder.
    Link(String),
}

/// What a message's `extra` has attached, added to `out` (once each), and
/// whether a picture had a caption SillyTavern added to the prompt.
pub fn read(extra: &Value, out: &mut Vec<Attached>) -> bool {
    let mut captioned = extra.get("append_title").and_then(Value::as_bool).unwrap_or(false);
    let mut add = |url: &str, name: Option<&str>| {
        let url = url.trim();
        if url.is_empty() {
            return;
        }
        let from = source(url);
        let name =
            name.map(str::trim).filter(|n| !n.is_empty() && !n.contains('\n') && n.chars().count() <= 200);
        let name = name.map_or_else(|| name_of(url, &from), str::to_owned);
        if !out.iter().any(|a| a.from == from) {
            out.push(Attached { from, name });
        }
    };
    // Each is a URL, or an object with one.
    let url_of = |v: &Value| v.as_str().or_else(|| str_of(v, "url")).map(str::to_owned);
    if let Some(media) = extra.get("media").and_then(Value::as_array) {
        for m in media {
            let Some(url) = url_of(m) else { continue };
            // An upload's title is its file name; others' (pictures made by
            // a model) are what they were made from, or captions.
            let upload = str_of(m, "source").is_none_or(|s| s == "upload");
            let title = str_of(m, "title").filter(|_| upload && !m.get("captioned").is_some_and(truthy));
            captioned |= m.get("append_title").is_some_and(truthy) || m.get("captioned").is_some_and(truthy);
            add(&url, title);
        }
    }
    for key in ["image", "video"] {
        if let Some(url) = extra.get(key).and_then(url_of) {
            add(&url, None);
        }
    }
    if let Some(list) = extra.get("image_swipes").and_then(Value::as_array) {
        for url in list.iter().filter_map(url_of) {
            add(&url, None);
        }
    }
    let file = extra.get("file").filter(|f| f.is_object()).into_iter();
    let files = extra.get("files").and_then(Value::as_array).into_iter().flatten();
    for f in file.chain(files) {
        if let Some(url) = url_of(f) {
            add(&url, str_of(f, "name"));
        }
    }
    captioned
}

fn truthy(v: &Value) -> bool {
    v.as_bool().unwrap_or(false)
}

/// Where a URL's file is.
fn source(url: &str) -> AttachedFrom {
    if let Some(data) = url.strip_prefix("data:") {
        return data_url(data).map_or_else(|| AttachedFrom::Link(url.to_owned()), AttachedFrom::Data);
    }
    // A link to SillyTavern itself (`http://localhost:8000/user/...`) is
    // to the folder too.
    let path = if url.starts_with("http://") || url.starts_with("https://") {
        url.splitn(4, '/').nth(3).unwrap_or_default()
    } else {
        url
    };
    let path = path.split(['?', '#']).next().unwrap_or_default().trim_start_matches(['/', '.']);
    let path = percent_decoded(&path.replace('\\', "/"));
    // The URL's path is the file's path in the user data folder.
    let in_folder = (path.starts_with("user/images/") || path.starts_with("user/files/")).then_some(path);
    match in_folder {
        Some(p) if p.split('/').all(|part| !part.is_empty() && part != "." && part != "..") => {
            AttachedFrom::Folder(p)
        }
        _ => AttachedFrom::Link(url.to_owned()),
    }
}

/// The bytes of a `data:` URL, after the `data:`.
fn data_url(data: &str) -> Option<Vec<u8>> {
    let (meta, body) = data.split_once(',')?;
    if meta.ends_with(";base64") {
        let body: String = body.chars().filter(|c| !c.is_whitespace()).collect();
        let engine = &base64::engine::general_purpose::STANDARD_NO_PAD;
        engine.decode(body.trim_end_matches('=')).ok()
    } else {
        Some(percent_decoded(body).into_bytes())
    }
}

/// A name for a file that wasn't given one: the URL's last part, or for a
/// `data:` URL, `picture.png` and the like.
fn name_of(url: &str, from: &AttachedFrom) -> String {
    if let AttachedFrom::Data(_) = from {
        let mime = url.strip_prefix("data:").and_then(|d| d.split([';', ',']).next()).unwrap_or_default();
        let (stem, ext) = mime.split_once('/').unwrap_or(("file", "bin"));
        let stem = match stem {
            "image" => "picture",
            "video" | "audio" => stem,
            _ => "file",
        };
        let ext = match ext {
            "jpeg" => "jpg",
            "svg+xml" => "svg",
            "mpeg" => "mp3",
            "plain" => "txt",
            e if !e.is_empty() && e.chars().all(|c| c.is_ascii_alphanumeric()) => e,
            _ => "bin",
        };
        return format!("{stem}.{ext}");
    }
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let last = path.rsplit(['/', '\\']).next().unwrap_or_default();
    let name = percent_decoded(last);
    if name.trim().is_empty() { "file".to_owned() } else { name.trim().to_owned() }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn all(extra: &Value) -> (Vec<Attached>, bool) {
        let mut out = Vec::new();
        let captioned = read(extra, &mut out);
        (out, captioned)
    }

    fn folder(path: &str, name: &str) -> Attached {
        Attached { from: AttachedFrom::Folder(path.into()), name: name.into() }
    }

    #[test]
    fn reads_media_and_files() {
        let (got, captioned) = all(&json!({
            "media": [
                {"url": "user/images/Aki/1734_-123.png", "type": "image", "title": "cat.png", "source": "upload"},
                {"url": "/user/images/Aki/sd.png", "type": "image", "title": "a cat, masterpiece", "source": "generated"},
                {"url": "user/images/Aki/clip.mp4", "type": "video"},
            ],
            "files": [{"url": "user/files/1734_987.txt", "size": 20480, "name": "notes.pdf", "created": 1}],
        }));
        assert_eq!(
            got,
            [
                folder("user/images/Aki/1734_-123.png", "cat.png"),
                folder("user/images/Aki/sd.png", "sd.png"),
                folder("user/images/Aki/clip.mp4", "clip.mp4"),
                folder("user/files/1734_987.txt", "notes.pdf"),
            ]
        );
        assert!(!captioned);
    }

    #[test]
    fn reads_older_forms() {
        let (got, _) = all(&json!({
            "image": "user/images/My%20Char/a.png",
            "image_swipes": ["user/images/My%20Char/a.png", "user/images/My%20Char/b.png"],
            "video": "/user/images/My%20Char/v.webm",
            "file": {"url": "user/files/f.txt", "name": "f.md", "size": 3},
            "inline_image": true,
        }));
        assert_eq!(
            got,
            [
                folder("user/images/My Char/a.png", "a.png"),
                folder("user/images/My Char/v.webm", "v.webm"),
                folder("user/images/My Char/b.png", "b.png"),
                folder("user/files/f.txt", "f.md"),
            ]
        );
    }

    #[test]
    fn reads_data_urls_and_links() {
        let (got, _) = all(&json!({
            "media": [
                {"url": "data:image/png;base64,iVBORw0KGgo=", "type": "image"},
                {"url": "https://example.com/pics/x.jpg?size=2", "type": "image"},
                {"url": "http://127.0.0.1:8000/user/images/Aki/local.png", "type": "image"},
                {"url": "img/default.png", "type": "image"},
                {"url": "user/images/../secrets.json", "type": "image"},
            ],
        }));
        assert_eq!(
            got[0],
            Attached { from: AttachedFrom::Data(b"\x89PNG\r\n\x1a\n".to_vec()), name: "picture.png".into() }
        );
        assert_eq!(
            got[1],
            Attached {
                from: AttachedFrom::Link("https://example.com/pics/x.jpg?size=2".into()),
                name: "x.jpg".into()
            }
        );
        assert_eq!(got[2], folder("user/images/Aki/local.png", "local.png"));
        assert!(matches!(got[3].from, AttachedFrom::Link(_)));
        assert!(matches!(got[4].from, AttachedFrom::Link(_)));
    }

    #[test]
    fn notes_captions() {
        let (got, captioned) = all(&json!({
            "media": [{"url": "user/images/Aki/a.png", "title": "A cat on a mat", "captioned": true, "source": "upload"}],
        }));
        assert!(captioned);
        // A caption isn't a file name.
        assert_eq!(got, [folder("user/images/Aki/a.png", "a.png")]);
        assert!(all(&json!({"image": "user/images/A/a.png", "title": "x", "append_title": true})).1);
        assert!(all(&json!({"media": []})).0.is_empty());
        assert!(all(&Value::Null).0.is_empty());
    }
}
