//! Completion presets: `data/presets/<id>.json`.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use shima_protocol::presets::{BlockKind, Preset};
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::storage;
use crate::users::now_ms;

pub struct PresetStore {
    dir: PathBuf,
    presets: RwLock<HashMap<Uuid, Arc<Preset>>>,
}

#[derive(Debug, thiserror::Error)]
pub enum PresetError {
    #[error("{0}")]
    Invalid(String),
    #[error("no such preset")]
    NotFound,
    #[error(transparent)]
    Io(#[from] anyhow::Error),
}

fn invalid(message: impl Into<String>) -> PresetError {
    PresetError::Invalid(message.into())
}

fn finite_in(v: Option<f64>, lo: f64, hi: f64) -> Option<f64> {
    v.filter(|v| v.is_finite()).map(|v| v.clamp(lo, hi))
}

/// Check a preset and tidy it up (ids, names, ranges).
fn validate(mut p: Preset) -> Result<Preset, PresetError> {
    p.name = String::from(p.name.trim());
    if p.name.is_empty() || p.name.chars().count() > 80 {
        return Err(invalid("give the preset a name (up to 80 characters)"));
    }
    let mut kinds = HashSet::new();
    let mut ids = HashSet::new();
    for block in &mut p.blocks {
        if block.kind.is_unique() && !kinds.insert(block.kind) {
            return Err(invalid(format!("the preset has more than one “{}” block", block.kind.label())));
        }
        if block.id.is_nil() || !ids.insert(block.id) {
            block.id = Uuid::new_v4();
            ids.insert(block.id);
        }
        // Standard blocks are named after what they are; only custom ones are named freely.
        block.name = match block.kind {
            BlockKind::Custom => block.name.trim().chars().take(80).collect(),
            _ => String::new(),
        };
        if block.name.is_empty() {
            block.kind.label().clone_into(&mut block.name);
        }
        block.depth = match block.kind {
            BlockKind::ChatHistory => None,
            _ => block.depth.map(|d| d.min(10_000)),
        };
    }
    let s = &mut p.sampling;
    s.context_tokens = s.context_tokens.clamp(512, 10_000_000);
    s.max_tokens = s.max_tokens.clamp(16, s.context_tokens / 2);
    s.temperature = finite_in(s.temperature, 0.0, 2.0);
    s.top_p = finite_in(s.top_p, 0.0, 1.0);
    s.top_k = s.top_k.map(|k| k.min(1000));
    s.frequency_penalty = finite_in(s.frequency_penalty, -2.0, 2.0);
    s.presence_penalty = finite_in(s.presence_penalty, -2.0, 2.0);
    s.stop = s.stop.iter().filter(|x| !x.is_empty()).take(16).cloned().collect();
    let mut seen = HashSet::new();
    p.regexes.retain(|r| seen.insert(r.id));
    let l = &mut p.lore;
    l.scan_depth = l.scan_depth.min(1000);
    l.max_recursion = l.max_recursion.min(10);
    let m = &mut p.summaries;
    if m.prompt.trim().is_empty() {
        shima_protocol::presets::DEFAULT_SUMMARY_PROMPT.clone_into(&mut m.prompt);
    }
    if let Some(problem) = m.problem(s.context_tokens, s.max_tokens) {
        return Err(PresetError::Invalid(problem));
    }
    Ok(p)
}

/// The summary instructions presets had by default when they asked for
/// a number of words.
const OLD_SUMMARY_PROMPT: &str = "Summarize this part of a story in about {{words}} words. Keep what \
    will matter later: events, decisions, promises, how relationships changed, injuries, belongings, places, \
    and anything left unresolved. Name who did what. Write in the past tense, and write only the summary.";

/// Bring a preset saved by an earlier version up to date: whether it
/// changed.
fn upgrade(p: &mut Preset, before_summaries: bool) -> bool {
    let old = p.clone();
    // Saved before there were summaries: it gets the block new presets
    // have, once.
    if before_summaries {
        p.add_summary_block(Uuid::new_v4());
    }
    let m = &mut p.summaries;
    if m.prompt == OLD_SUMMARY_PROMPT {
        shima_protocol::presets::DEFAULT_SUMMARY_PROMPT.clone_into(&mut m.prompt);
    }
    // Sizes from before they were in tokens (the defaults stand in).
    *m = m.clone().fitted(p.sampling.context_tokens, p.sampling.max_tokens);
    *p != old
}

impl PresetStore {
    pub fn load(dir: PathBuf) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let mut presets = HashMap::new();
        for item in std::fs::read_dir(&dir)? {
            let path = item?.path();
            if path.extension().is_none_or(|e| e != "json") {
                continue;
            }
            let parsed = std::fs::read(&path)
                .context("reading")
                .and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).context("parsing"))
                .and_then(|v| {
                    let old = v.get("summaries").is_none();
                    Ok((serde_json::from_value::<Preset>(v).context("parsing")?, old))
                });
            match parsed {
                Ok((mut p, old)) => {
                    if upgrade(&mut p, old) {
                        storage::write_atomic_sync(&path, &serde_json::to_vec_pretty(&p)?)?;
                    }
                    presets.insert(p.id, Arc::new(p));
                }
                Err(e) => tracing::warn!("skipping preset {}: {e:#}", path.display()),
            }
        }
        if presets.is_empty() {
            let mut preset = Preset::default_named("Default");
            preset.id = Uuid::new_v4();
            preset.updated_at = now_ms();
            storage::write_atomic_sync(
                &dir.join(format!("{}.json", preset.id)),
                &serde_json::to_vec_pretty(&preset)?,
            )?;
            presets.insert(preset.id, Arc::new(preset));
        }
        Ok(Self { dir, presets: RwLock::new(presets) })
    }

    pub async fn list(&self) -> Vec<Preset> {
        let mut list: Vec<Preset> = self.presets.read().await.values().map(|p| (**p).clone()).collect();
        list.sort_by_key(|p| p.name.to_lowercase());
        list
    }

    pub async fn get(&self, id: Uuid) -> Option<Arc<Preset>> {
        self.presets.read().await.get(&id).cloned()
    }

    /// The chosen preset, or (if unset or deleted) the first by name.
    pub async fn resolve(&self, id: Option<Uuid>) -> Arc<Preset> {
        let presets = self.presets.read().await;
        if let Some(p) = id.and_then(|id| presets.get(&id)) {
            return p.clone();
        }
        presets
            .values()
            .min_by_key(|p| p.name.to_lowercase())
            .cloned()
            .unwrap_or_else(|| Arc::new(Preset::default_named("Default")))
    }

    async fn save(&self, preset: Preset) -> Result<Preset, PresetError> {
        storage::write_json(&self.dir.join(format!("{}.json", preset.id)), &preset).await?;
        self.presets.write().await.insert(preset.id, Arc::new(preset.clone()));
        Ok(preset)
    }

    /// Validate without saving (for previews).
    pub fn check(preset: Preset) -> Result<Preset, PresetError> {
        validate(preset)
    }

    pub async fn create(&self, preset: Preset) -> Result<Preset, PresetError> {
        let mut preset = validate(preset)?;
        preset.id = Uuid::new_v4();
        preset.updated_at = now_ms();
        self.save(preset).await
    }

    pub async fn update(&self, id: Uuid, preset: Preset) -> Result<Preset, PresetError> {
        if self.get(id).await.is_none() {
            return Err(PresetError::NotFound);
        }
        let mut preset = validate(preset)?;
        preset.id = id;
        preset.updated_at = now_ms();
        self.save(preset).await
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), PresetError> {
        let mut presets = self.presets.write().await;
        if !presets.contains_key(&id) {
            return Err(PresetError::NotFound);
        }
        if presets.len() == 1 {
            return Err(invalid("you can't delete the last preset"));
        }
        let path = self.dir.join(format!("{id}.json"));
        tokio::fs::remove_file(&path).await.with_context(|| format!("deleting {}", path.display()))?;
        presets.remove(&id);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use shima_protocol::presets::PromptBlock;

    #[tokio::test]
    async fn creates_a_default_and_validates() {
        let dir = std::env::temp_dir().join(format!("shima-test-{}", Uuid::new_v4()));
        let store = PresetStore::load(dir.clone()).unwrap();
        let list = store.list().await;
        assert_eq!(list.len(), 1);
        let default = &list[0];

        let mut copy = default.clone();
        copy.name = "  Copy ".into();
        copy.sampling.max_tokens = 1_000_000;
        copy.blocks.push(PromptBlock::new(BlockKind::Custom));
        copy.blocks.push(PromptBlock::new(BlockKind::Custom)); // nil ids are replaced
        let created = store.create(copy.clone()).await.unwrap();
        assert_eq!(created.name, "Copy");
        assert_eq!(created.sampling.max_tokens, created.sampling.context_tokens / 2);
        let ids: HashSet<_> = created.blocks.iter().map(|b| b.id).collect();
        assert_eq!(ids.len(), created.blocks.len());

        copy.blocks.push(PromptBlock::new(BlockKind::ChatHistory));
        assert!(matches!(store.create(copy).await, Err(PresetError::Invalid(_))));

        store.delete(created.id).await.unwrap();
        assert!(store.delete(default.id).await.is_err(), "the last preset stays");
        assert_eq!(PresetStore::load(dir.clone()).unwrap().list().await.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn presets_from_before_summaries_get_the_block_once() {
        let dir = std::env::temp_dir().join(format!("shima-test-{}", Uuid::new_v4()));
        let id = PresetStore::load(dir.clone()).unwrap().list().await[0].id;
        let path = dir.join(format!("{id}.json"));
        let summaries = |p: &Preset| p.blocks.iter().filter(|b| b.kind == BlockKind::Summary).count();
        let write = |old: bool| {
            let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            v["blocks"].as_array_mut().unwrap().retain(|b| b["kind"] != "summary");
            if old {
                v.as_object_mut().unwrap().remove("summaries");
            }
            std::fs::write(&path, serde_json::to_vec(&v).unwrap()).unwrap();
        };
        write(true);
        let p = PresetStore::load(dir.clone()).unwrap().list().await.remove(0);
        assert_eq!(summaries(&p), 1);
        let at = |kind| p.blocks.iter().position(|b| b.kind == kind);
        assert_eq!(
            at(BlockKind::Summary).map(|i| i + 1),
            at(BlockKind::ChatHistory),
            "right before the history"
        );
        // Taken out since: it stays out.
        write(false);
        let p = PresetStore::load(dir.clone()).unwrap().list().await.remove(0);
        assert_eq!(summaries(&p), 0);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
