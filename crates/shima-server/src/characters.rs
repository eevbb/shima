//! The character library: `data/characters/<id>/`.
//!
//! Each character folder holds `card.json` (the card as V3 JSON), `meta.json`,
//! the avatar image (`avatar`), and the file it was imported from
//! (`original`), which is where embedded assets are read from on export.
//! Avatars it had lately are kept in `avatars/<sha256>`, so an editor's
//! Revert can go back to one.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Context;
use serde::{Deserialize, Serialize};
use shima_core::card::{self, Asset, CardData, CharacterCard, URI_EMBEDDED};
use shima_core::lorebook::Lorebook;
use shima_protocol::characters::{
    CardLorebook, CharacterDefaults, CharacterDetail, CharacterFields, CharacterSummary, ExportFormat,
    card_lorebook_name,
};
use shima_protocol::chat::CharacterId;
use shima_protocol::regexes::RegexUse;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::storage;
use crate::users::now_ms;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Meta {
    created_at: u64,
    updated_at: u64,
    /// The name of the file this was imported from, if any.
    #[serde(default)]
    source_file: Option<String>,
    /// Standalone lorebooks linked to the character.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    lorebooks: Vec<Uuid>,
    /// Regex scripts used in the character's chats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    regexes: Vec<RegexUse>,
    #[serde(default, flatten)]
    defaults: CharacterDefaults,
}

/// How many of a character's avatars are kept, the latest.
pub const KEPT_AVATARS: usize = 20;

/// An avatar's id: the SHA-256 of its bytes, in lowercase hex.
pub fn avatar_id(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

/// Keep `image` in `kept`, named by its id (touched if it's there).
async fn keep_avatar(kept: &Path, image: Vec<u8>) -> anyhow::Result<()> {
    let path = kept.join(avatar_id(&image));
    // Written again, so it counts as the latest when pruning.
    storage::write_atomic(&path, image).await
}

/// Leave only the latest [`KEPT_AVATARS`] in `kept`.
fn prune_avatars(kept: &Path) {
    let Ok(items) = std::fs::read_dir(kept) else { return };
    let mut files: Vec<_> =
        items.flatten().filter_map(|i| Some((i.metadata().ok()?.modified().ok()?, i.path()))).collect();
    files.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    for (_, path) in files.into_iter().skip(KEPT_AVATARS) {
        if let Err(e) = std::fs::remove_file(&path) {
            tracing::warn!("removing an old avatar {}: {e}", path.display());
        }
    }
}

#[derive(Clone)]
struct Entry {
    meta: Meta,
    card: Arc<CharacterCard>,
    has_avatar: bool,
}

pub struct CharacterStore {
    dir: PathBuf,
    entries: RwLock<HashMap<CharacterId, Entry>>,
}

#[derive(Debug, thiserror::Error)]
pub enum CharacterError {
    #[error("{0}")]
    Invalid(String),
    #[error("no such character")]
    NotFound,
    #[error(transparent)]
    Io(#[from] anyhow::Error),
}

/// What an export produced.
pub struct Exported {
    pub bytes: Vec<u8>,
    pub file_name: String,
    pub content_type: &'static str,
}

/// The image type of `bytes`, from its magic number.
pub fn image_type(bytes: &[u8]) -> Option<(&'static str, &'static str)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some(("image/png", "png"))
    } else if bytes.starts_with(&[0xff, 0xd8, 0xff]) {
        Some(("image/jpeg", "jpg"))
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        Some(("image/webp", "webp"))
    } else if bytes.starts_with(b"GIF8") {
        Some(("image/gif", "gif"))
    } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && &bytes[8..12] == b"avif" {
        Some(("image/avif", "avif"))
    } else {
        None
    }
}

fn preview(card: &CardData) -> String {
    let text = if card.creator_notes.trim().is_empty() { &card.description } else { &card.creator_notes };
    let text = text.trim();
    match text.char_indices().nth(200) {
        Some((i, _)) => format!("{}…", &text[..i]),
        None => text.to_owned(),
    }
}

fn summary(id: CharacterId, entry: &Entry) -> CharacterSummary {
    let d = &entry.card.data;
    CharacterSummary {
        id,
        name: d.name.clone(),
        creator: d.creator.clone(),
        tags: d.tags.clone(),
        has_avatar: entry.has_avatar,
        created_at: entry.meta.created_at,
        updated_at: entry.meta.updated_at,
        preview: preview(d),
    }
}

pub fn fields_of(card: &CardData) -> CharacterFields {
    CharacterFields {
        name: card.name.clone(),
        nickname: card.nickname.clone().unwrap_or_default(),
        description: card.description.clone(),
        personality: card.personality.clone(),
        scenario: card.scenario.clone(),
        first_mes: card.first_mes.clone(),
        alternate_greetings: card.alternate_greetings.clone(),
        mes_example: card.mes_example.clone(),
        system_prompt: card.system_prompt.clone(),
        post_history_instructions: card.post_history_instructions.clone(),
        creator_notes: card.creator_notes.clone(),
        creator: card.creator.clone(),
        character_version: card.character_version.clone(),
        tags: card.tags.clone(),
    }
}

pub fn apply_fields(card: &mut CardData, f: CharacterFields) -> Result<(), CharacterError> {
    let name = f.name.trim();
    if name.is_empty() {
        return Err(CharacterError::Invalid("the character needs a name".into()));
    }
    name.clone_into(&mut card.name);
    card.nickname = Some(f.nickname.trim().to_owned()).filter(|n| !n.is_empty());
    card.description = f.description;
    card.personality = f.personality;
    card.scenario = f.scenario;
    card.first_mes = f.first_mes;
    card.alternate_greetings = f.alternate_greetings.into_iter().filter(|g| !g.trim().is_empty()).collect();
    card.mes_example = f.mes_example;
    card.system_prompt = f.system_prompt;
    card.post_history_instructions = f.post_history_instructions;
    card.creator_notes = f.creator_notes;
    f.creator.trim().clone_into(&mut card.creator);
    f.character_version.trim().clone_into(&mut card.character_version);
    card.tags = f.tags.into_iter().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()).collect();
    Ok(())
}

/// A file name made from a character name: no path or reserved characters.
fn file_stem(name: &str) -> String {
    let stem: String = name
        .chars()
        .map(|c| if c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.') { c } else { '_' })
        .collect();
    let stem = stem.trim().trim_matches('.').to_owned();
    if stem.is_empty() { "character".into() } else { stem.chars().take(80).collect() }
}

impl CharacterStore {
    pub fn load(dir: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut entries = HashMap::new();
        for item in std::fs::read_dir(&dir)? {
            let item = item?;
            let Some(id) = item.file_name().to_str().and_then(|n| Uuid::parse_str(n).ok()) else { continue };
            match load_entry(&item.path()) {
                Ok(entry) => {
                    entries.insert(id, entry);
                }
                Err(e) => tracing::warn!("skipping character {id}: {e:#}"),
            }
        }
        tracing::debug!("loaded {} characters", entries.len());
        Ok(Self { dir, entries: RwLock::new(entries) })
    }

    fn path(&self, id: CharacterId) -> PathBuf {
        self.dir.join(id.to_string())
    }

    pub async fn list(&self) -> Vec<CharacterSummary> {
        let entries = self.entries.read().await;
        let mut list: Vec<_> = entries.iter().map(|(id, e)| summary(*id, e)).collect();
        list.sort_by_key(|s| s.name.to_lowercase());
        list
    }

    /// Every character's name and the file it was imported from, if any.
    pub async fn sources(&self) -> Vec<(CharacterId, String, Option<String>)> {
        let entries = self.entries.read().await;
        entries.iter().map(|(id, e)| (*id, e.card.data.name.clone(), e.meta.source_file.clone())).collect()
    }

    pub async fn card(&self, id: CharacterId) -> Option<Arc<CharacterCard>> {
        self.entries.read().await.get(&id).map(|e| e.card.clone())
    }

    pub async fn summary(&self, id: CharacterId) -> Option<CharacterSummary> {
        self.entries.read().await.get(&id).map(|e| summary(id, e))
    }

    pub async fn name(&self, id: CharacterId) -> Option<String> {
        self.entries.read().await.get(&id).map(|e| e.card.data.name.clone())
    }

    pub async fn detail(&self, id: CharacterId) -> Result<CharacterDetail, CharacterError> {
        let mut detail = self.detail_of(id).await?;
        if detail.summary.has_avatar {
            detail.avatar_id = self.avatar(id).await.map(|b| avatar_id(&b));
        }
        Ok(detail)
    }

    async fn detail_of(&self, id: CharacterId) -> Result<CharacterDetail, CharacterError> {
        let entries = self.entries.read().await;
        let entry = entries.get(&id).ok_or(CharacterError::NotFound)?;
        let d = &entry.card.data;
        Ok(CharacterDetail {
            summary: summary(id, entry),
            fields: fields_of(d),
            card_lorebook: d.character_book.as_ref().map(|b| CardLorebook {
                name: card_lorebook_name(&d.name, b.name.as_deref()),
                description: b.description.clone().unwrap_or_default(),
                entries: b.entries.len(),
            }),
            asset_count: d.assets.as_ref().map_or(0, Vec::len),
            lorebooks: entry.meta.lorebooks.clone(),
            regexes: entry.meta.regexes.clone(),
            defaults: entry.meta.defaults,
            avatar_id: None,
        })
    }

    /// The persona and preset a character's chats use by default.
    pub async fn defaults(&self, id: CharacterId) -> CharacterDefaults {
        self.entries.read().await.get(&id).map(|e| e.meta.defaults).unwrap_or_default()
    }

    pub async fn set_defaults(
        &self,
        id: CharacterId,
        defaults: CharacterDefaults,
    ) -> Result<(), CharacterError> {
        self.modify(id, |_, meta| {
            meta.defaults = defaults;
            Ok(())
        })
        .await
    }

    /// The standalone lorebooks linked to a character.
    pub async fn linked_lorebooks(&self, id: CharacterId) -> Vec<Uuid> {
        self.entries.read().await.get(&id).map(|e| e.meta.lorebooks.clone()).unwrap_or_default()
    }

    /// The card's embedded lorebook.
    pub async fn lorebook(&self, id: CharacterId) -> Result<Option<Lorebook>, CharacterError> {
        let entries = self.entries.read().await;
        let entry = entries.get(&id).ok_or(CharacterError::NotFound)?;
        Ok(entry.card.data.character_book.clone())
    }

    /// Replace the embedded lorebook (`None` removes it).
    pub async fn set_lorebook(&self, id: CharacterId, book: Option<Lorebook>) -> Result<(), CharacterError> {
        self.modify(id, |card, _| {
            card.data.character_book = book.map(|mut b| {
                b.give_entries_ids();
                b
            });
            Ok(())
        })
        .await
    }

    /// The regex scripts used in a character's chats.
    pub async fn regexes(&self, id: CharacterId) -> Vec<RegexUse> {
        self.entries.read().await.get(&id).map(|e| e.meta.regexes.clone()).unwrap_or_default()
    }

    pub async fn set_regexes(&self, id: CharacterId, uses: Vec<RegexUse>) -> Result<(), CharacterError> {
        self.modify(id, |_, meta| {
            meta.regexes = uses;
            Ok(())
        })
        .await
    }

    pub async fn set_linked_lorebooks(&self, id: CharacterId, ids: Vec<Uuid>) -> Result<(), CharacterError> {
        let mut ids = ids;
        let mut seen = std::collections::HashSet::new();
        ids.retain(|id| seen.insert(*id));
        self.modify(id, |_, meta| {
            meta.lorebooks = ids;
            Ok(())
        })
        .await
    }

    /// Change a character's card and meta, and save both.
    async fn modify(
        &self,
        id: CharacterId,
        change: impl FnOnce(&mut CharacterCard, &mut Meta) -> Result<(), CharacterError>,
    ) -> Result<(), CharacterError> {
        let mut entries = self.entries.write().await;
        let entry = entries.get_mut(&id).ok_or(CharacterError::NotFound)?;
        let mut card = (*entry.card).clone();
        let mut meta = entry.meta.clone();
        change(&mut card, &mut meta)?;
        meta.updated_at = now_ms();
        let dir = self.path(id);
        storage::write_atomic(&dir.join("card.json"), card::to_json_v3(&card)).await?;
        storage::write_json(&dir.join("meta.json"), &meta).await?;
        entry.card = Arc::new(card);
        entry.meta = meta;
        Ok(())
    }

    /// Where its avatar is, if it has one.
    pub async fn avatar_path(&self, id: CharacterId) -> Option<PathBuf> {
        self.entries.read().await.get(&id)?.has_avatar.then(|| self.path(id).join("avatar"))
    }

    pub async fn avatar(&self, id: CharacterId) -> Option<Vec<u8>> {
        tokio::fs::read(self.avatar_path(id).await?).await.ok()
    }

    async fn insert(
        &self,
        card: CharacterCard,
        avatar: Option<&[u8]>,
        original: Option<(&[u8], String)>,
    ) -> anyhow::Result<CharacterId> {
        let mut card = card;
        if let Some(book) = &mut card.data.character_book {
            book.give_entries_ids();
        }
        let id = Uuid::new_v4();
        let dir = self.path(id);
        let now = now_ms();
        let meta = Meta {
            created_at: now,
            updated_at: now,
            source_file: original.as_ref().map(|o| o.1.clone()),
            lorebooks: Vec::new(),
            regexes: Vec::new(),
            defaults: CharacterDefaults::default(),
        };
        storage::write_atomic(&dir.join("card.json"), card::to_json_v3(&card)).await?;
        if let Some(avatar) = avatar {
            storage::write_atomic(&dir.join("avatar"), avatar.to_vec()).await?;
        }
        if let Some((bytes, _)) = original {
            storage::write_atomic(&dir.join("original"), bytes.to_vec()).await?;
        }
        storage::write_json(&dir.join("meta.json"), &meta).await?;
        let entry = Entry { meta, card: Arc::new(card), has_avatar: avatar.is_some() };
        self.entries.write().await.insert(id, entry);
        Ok(id)
    }

    /// Import a card file (PNG, CHARX or JSON).
    pub async fn import(
        &self,
        bytes: &[u8],
        file_name: Option<String>,
    ) -> Result<CharacterId, CharacterError> {
        let imported =
            card::import(bytes).map_err(|e| CharacterError::Invalid(format!("not a card: {e}")))?;
        // SillyTavern's stand-in for no picture isn't the character's.
        let avatar = imported
            .avatar()
            .filter(|a| image_type(a).is_some() && !shima_core::sillytavern::is_default_picture(a))
            .map(std::borrow::Cow::into_owned);
        let name = file_name.unwrap_or_else(|| "card".into());
        Ok(self.insert(imported.card, avatar.as_deref(), Some((bytes, name))).await?)
    }

    /// Set when a character was made and last changed, as they were where
    /// it was imported from (otherwise it'd be the import's time).
    pub async fn set_times(
        &self,
        id: CharacterId,
        created_at: u64,
        updated_at: u64,
    ) -> Result<(), CharacterError> {
        let mut entries = self.entries.write().await;
        let entry = entries.get_mut(&id).ok_or(CharacterError::NotFound)?;
        let mut meta = entry.meta.clone();
        meta.created_at = created_at;
        meta.updated_at = updated_at;
        storage::write_json(&self.path(id).join("meta.json"), &meta).await?;
        entry.meta = meta;
        Ok(())
    }

    pub async fn create(&self, fields: CharacterFields) -> Result<CharacterId, CharacterError> {
        let mut card = CharacterCard { data: CardData::default(), extra: serde_json::Map::default() };
        apply_fields(&mut card.data, fields)?;
        Ok(self.insert(card, None, None).await?)
    }

    pub async fn update(&self, id: CharacterId, fields: CharacterFields) -> Result<(), CharacterError> {
        self.modify(id, |card, _| apply_fields(&mut card.data, fields)).await
    }

    pub async fn rename(&self, id: CharacterId, name: &str) -> Result<String, CharacterError> {
        let name = name.trim();
        if name.is_empty() {
            return Err(CharacterError::Invalid("the character needs a name".into()));
        }
        self.modify(id, |card, _| {
            name.clone_into(&mut card.data.name);
            Ok(())
        })
        .await?;
        Ok(name.to_owned())
    }

    pub async fn set_avatar(&self, id: CharacterId, image: Vec<u8>) -> Result<(), CharacterError> {
        if image_type(&image).is_none() {
            return Err(CharacterError::Invalid("use a PNG, JPEG, WebP, GIF or AVIF image".into()));
        }
        self.replace_avatar(id, Some(image)).await
    }

    /// Use an avatar the character had before (one of the last
    /// [`KEPT_AVATARS`]), or none.
    pub async fn use_avatar(&self, id: CharacterId, avatar: Option<&str>) -> Result<(), CharacterError> {
        let image = match avatar {
            None => None,
            Some(sha) => {
                let gone = || CharacterError::Invalid("That avatar isn't kept any more.".into());
                let valid = sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit());
                if !valid {
                    return Err(gone());
                }
                let path = self.path(id).join("avatars").join(sha.to_ascii_lowercase());
                Some(tokio::fs::read(path).await.map_err(|_| gone())?)
            }
        };
        if self.avatar(id).await.map(|b| avatar_id(&b)) == image.as_deref().map(avatar_id) {
            return Ok(());
        }
        self.replace_avatar(id, image).await
    }

    /// Make `image` the avatar (or have none), keeping the one before and
    /// the new one among the kept avatars.
    async fn replace_avatar(&self, id: CharacterId, image: Option<Vec<u8>>) -> Result<(), CharacterError> {
        let mut entries = self.entries.write().await;
        let entry = entries.get_mut(&id).ok_or(CharacterError::NotFound)?;
        let mut meta = entry.meta.clone();
        meta.updated_at = now_ms();
        let dir = self.path(id);
        let kept = dir.join("avatars");
        tokio::fs::create_dir_all(&kept).await.context("making the kept avatars' folder")?;
        if let Ok(old) = tokio::fs::read(dir.join("avatar")).await {
            keep_avatar(&kept, old).await?;
        }
        match image {
            Some(image) => {
                keep_avatar(&kept, image.clone()).await?;
                storage::write_atomic(&dir.join("avatar"), image).await?;
            }
            None => match tokio::fs::remove_file(dir.join("avatar")).await {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(anyhow::Error::from(e).context("removing the avatar").into()),
            },
        }
        storage::write_json(&dir.join("meta.json"), &meta).await?;
        entry.has_avatar = dir.join("avatar").exists();
        entry.meta = meta;
        prune_avatars(&kept);
        Ok(())
    }

    pub async fn delete(&self, id: CharacterId) -> Result<(), CharacterError> {
        self.entries.write().await.remove(&id).ok_or(CharacterError::NotFound)?;
        let dir = self.path(id);
        tokio::fs::remove_dir_all(&dir).await.with_context(|| format!("deleting {}", dir.display()))?;
        Ok(())
    }

    pub async fn export(&self, id: CharacterId, format: ExportFormat) -> Result<Exported, CharacterError> {
        let card = self.card(id).await.ok_or(CharacterError::NotFound)?;
        let stem = file_stem(&card.data.name);
        let dir = self.path(id);
        let avatar = self.avatar(id).await;
        // Embedded files come from the imported original, if there was one.
        let files = match tokio::fs::read(dir.join("original")).await {
            Ok(bytes) => card::import(&bytes).map(|i| i.files).unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        let out = match format {
            ExportFormat::JsonV3 => Exported {
                bytes: card::to_json_v3(&card),
                file_name: format!("{stem}.json"),
                content_type: "application/json",
            },
            ExportFormat::JsonV2 => Exported {
                bytes: card::to_json_v2(&card),
                file_name: format!("{stem}.v2.json"),
                content_type: "application/json",
            },
            ExportFormat::Png => {
                // PNG cards need a PNG image; other avatar formats can't be used.
                let image = avatar
                    .filter(|a| image_type(a).is_some_and(|(mime, _)| mime == "image/png"))
                    .unwrap_or_else(card::png::blank_png);
                let png_assets: Vec<(&str, &[u8])> = files
                    .iter()
                    .filter_map(|(uri, b)| Some((uri.strip_prefix(card::URI_PNG_ASSET)?, b.as_slice())))
                    .collect();
                let bytes = card::to_png(&card, &image, &png_assets)
                    .map_err(|e| CharacterError::Io(anyhow::anyhow!("writing PNG: {e}")))?;
                Exported { bytes, file_name: format!("{stem}.png"), content_type: "image/png" }
            }
            ExportFormat::Charx => {
                let (card, files) = charx_contents(&card, avatar, files);
                let bytes = card::to_charx(&card, &files)
                    .map_err(|e| CharacterError::Io(anyhow::anyhow!("writing CHARX: {e}")))?;
                Exported { bytes, file_name: format!("{stem}.charx"), content_type: "application/zip" }
            }
        };
        Ok(out)
    }
}

/// The card and zip entries for a CHARX export. An avatar that isn't already
/// an embedded file (e.g. it came from a PNG card) is added as the main icon.
fn charx_contents(
    card: &CharacterCard,
    avatar: Option<Vec<u8>>,
    files: Vec<(String, Vec<u8>)>,
) -> (CharacterCard, Vec<(String, Vec<u8>)>) {
    let mut card = card.clone();
    let mut zip_files: Vec<(String, Vec<u8>)> = files
        .into_iter()
        .filter_map(|(uri, bytes)| Some((uri.strip_prefix(URI_EMBEDDED)?.to_owned(), bytes)))
        .collect();
    let icon_embedded = card.main_icon().is_some_and(|icon| icon.uri.starts_with(URI_EMBEDDED));
    if !icon_embedded && let Some(avatar) = avatar {
        let ext = image_type(&avatar).map_or("png", |(_, ext)| ext);
        let path = format!("assets/icon/images/main.{ext}");
        let mut assets: Vec<Asset> =
            card.assets().iter().filter(|a| !(a.kind == "icon" && a.name == "main")).cloned().collect();
        let mut icon = Asset::default_icon();
        icon.uri = format!("{URI_EMBEDDED}{path}");
        icon.ext = ext.into();
        assets.insert(0, icon);
        card.data.assets = Some(assets);
        zip_files.push((path, avatar));
    }
    (card, zip_files)
}

fn load_entry(dir: &Path) -> anyhow::Result<Entry> {
    let card_json = std::fs::read(dir.join("card.json")).context("reading card.json")?;
    let value = serde_json::from_slice(&card_json).context("parsing card.json")?;
    let (mut card, _) = card::from_value(value).context("reading card.json")?;
    if let Some(book) = &mut card.data.character_book {
        book.give_entries_ids();
    }
    let meta: Meta =
        serde_json::from_slice(&std::fs::read(dir.join("meta.json")).context("reading meta.json")?)
            .context("parsing meta.json")?;
    Ok(Entry { meta, card: Arc::new(card), has_avatar: dir.join("avatar").exists() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir() -> PathBuf {
        std::env::temp_dir().join(format!("shima-test-{}", Uuid::new_v4()))
    }

    #[tokio::test]
    async fn goes_back_to_an_avatar_it_had() {
        let dir = temp_dir();
        let store = CharacterStore::load(dir.clone()).unwrap();
        let card = CharacterCard {
            data: CardData { name: "Aki".into(), ..Default::default() },
            extra: serde_json::Map::default(),
        };
        let png = card::to_png(&card, &card::png::blank_png(), &[]).unwrap();
        let id = store.import(&png, None).await.unwrap();
        let first = store.detail(id).await.unwrap().avatar_id.unwrap();
        let mut other = card::png::blank_png();
        other.extend_from_slice(b"another");
        store.set_avatar(id, other.clone()).await.unwrap();
        assert_eq!(store.detail(id).await.unwrap().avatar_id, Some(avatar_id(&other)));

        store.use_avatar(id, Some(&first)).await.unwrap();
        assert_eq!(store.detail(id).await.unwrap().avatar_id.as_deref(), Some(first.as_str()));
        store.use_avatar(id, None).await.unwrap();
        let none = store.detail(id).await.unwrap();
        assert!(!none.summary.has_avatar && none.avatar_id.is_none());
        store.use_avatar(id, Some(&avatar_id(&other))).await.unwrap();
        assert_eq!(store.avatar(id).await, Some(other));
        assert!(store.use_avatar(id, Some(&"0".repeat(64))).await.is_err(), "one it never had");
        assert!(store.use_avatar(id, Some("../card.json")).await.is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn import_edit_reload_and_export() {
        let dir = temp_dir();
        let store = CharacterStore::load(dir.clone()).unwrap();
        let card = CharacterCard {
            data: CardData { name: "Aki".into(), first_mes: "Hi".into(), ..Default::default() },
            extra: serde_json::Map::default(),
        };
        let png = card::to_png(&card, &card::png::blank_png(), &[]).unwrap();
        let id = store.import(&png, Some("aki.png".into())).await.unwrap();
        assert!(store.avatar(id).await.is_some());

        let mut fields = store.detail(id).await.unwrap().fields;
        fields.description = "A fox.".into();
        store.update(id, fields).await.unwrap();

        let store = CharacterStore::load(dir.clone()).unwrap();
        let list = store.list().await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].preview, "A fox.");
        assert!(list[0].has_avatar);

        let charx = store.export(id, ExportFormat::Charx).await.unwrap();
        let back = card::import(&charx.bytes).unwrap();
        assert_eq!(back.card.data.description, "A fox.");
        assert!(back.avatar().is_some(), "the PNG avatar becomes the CHARX main icon");

        let png = store.export(id, ExportFormat::Png).await.unwrap();
        assert_eq!(card::import(&png.bytes).unwrap().card.data.name, "Aki");

        store.delete(id).await.unwrap();
        assert!(store.list().await.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn file_stems_are_safe() {
        assert_eq!(file_stem("../a/b:c"), "_a_b_c");
        assert_eq!(file_stem("..."), "character");
    }
}
