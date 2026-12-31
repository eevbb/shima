//! The rest of a SillyTavern user data folder: personas and lorebook
//! choices from `settings.json`, groups, and what has no equivalent in
//! shima ([`Gap`]), for an import to say what it leaves out.
//!
//! Characters, chats and World Info files are read by the importers in
//! the parent module and in [`crate::card`].

use serde_json::{Map, Value};
use shima_protocol::Role;
use shima_protocol::chat::{AuthorsNote, NotePlace};

use super::{AttachedFrom, ImportError, bool_of, format, int_of, str_of, strings_of, to_int};
use crate::card::CharacterCard;

/// What `settings.json` says about personas and lorebooks.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Settings {
    pub personas: Vec<Persona>,
    /// The default persona's picture file.
    pub default_persona: Option<String>,
    /// Lorebooks (by name) used in every chat.
    pub global_lorebooks: Vec<String>,
    /// More lorebooks (by name) linked to a character, by its card's file
    /// name without the extension.
    pub character_lorebooks: Vec<(String, Vec<String>)>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Persona {
    /// Its picture's file in `User Avatars/`, which is also its id.
    pub avatar: String,
    pub name: String,
    pub description: String,
    pub title: String,
    /// Where the description goes: 0 is in the prompt, 9 nowhere.
    pub position: i64,
    pub lorebook: Option<String>,
    /// Characters (card files) it's the persona for.
    pub characters: Vec<String>,
    /// Locked to some group.
    pub groups: bool,
}

/// Read `settings.json`.
pub fn settings(v: &Value) -> Settings {
    let power = v.get("power_user").unwrap_or(&Value::Null);
    let descriptions = power.get("persona_descriptions").unwrap_or(&Value::Null);
    let mut personas: Vec<Persona> = match power.get("personas") {
        Some(Value::Object(names)) => names
            .iter()
            .filter_map(|(avatar, name)| {
                let name = name.as_str()?.trim();
                let d = descriptions.get(avatar).unwrap_or(&Value::Null);
                let connections =
                    d.get("connections").and_then(Value::as_array).map_or(&[][..], Vec::as_slice);
                let linked = |kind: &str| -> Vec<String> {
                    connections
                        .iter()
                        .filter(|c| str_of(c, "type") == Some(kind))
                        .filter_map(|c| {
                            c.get("id").map(|id| id.as_str().map_or_else(|| id.to_string(), str::to_owned))
                        })
                        .collect()
                };
                Some(Persona {
                    avatar: avatar.clone(),
                    name: if name.is_empty() { "Persona".into() } else { name.to_owned() },
                    description: str_of(d, "description").unwrap_or_default().to_owned(),
                    title: str_of(d, "title").unwrap_or_default().trim().to_owned(),
                    position: int_of(d, "position").unwrap_or(0),
                    lorebook: str_of(d, "lorebook")
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_owned),
                    characters: linked("character"),
                    groups: !linked("group").is_empty(),
                })
            })
            .collect(),
        _ => Vec::new(),
    };
    personas.sort_by_key(|p| p.name.to_lowercase());
    let wi = v.get("world_info_settings").and_then(|w| w.get("world_info")).or_else(|| v.get("world_info"));
    let wi = wi.unwrap_or(&Value::Null);
    Settings {
        personas,
        default_persona: str_of(power, "default_persona").filter(|p| !p.is_empty()).map(str::to_owned),
        global_lorebooks: strings_of(wi, "globalSelect"),
        character_lorebooks: wi
            .get("charLore")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| {
                let name = str_of(c, "name")?.trim();
                let stem = name.strip_suffix(".png").unwrap_or(name);
                let books = strings_of(c, "extraBooks");
                (!stem.is_empty() && !books.is_empty()).then(|| (stem.to_owned(), books))
            })
            .collect(),
    }
}

/// How a group picks who replies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    /// By who's mentioned, then by talkativeness.
    Natural,
    /// Everyone, in order.
    List,
    /// Only when asked.
    Manual,
    /// Each in turn, those who haven't spoken first.
    Pooled,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Group {
    pub id: String,
    pub name: String,
    /// Card files, in order.
    pub members: Vec<String>,
    /// Members that don't reply on their own.
    pub disabled: Vec<String>,
    /// Its chats' ids: files in `group chats/`.
    pub chats: Vec<String>,
    pub activation: Activation,
    /// The members' cards are joined into one prompt.
    pub joined_cards: bool,
    /// Older versions kept each chat's settings here, by chat id.
    pub past_metadata: Map<String, Value>,
}

/// Read a group file (`groups/*.json`).
pub fn group(v: &Value) -> Result<Group, ImportError> {
    let members = strings_of(v, "members");
    if members.is_empty() && v.get("members").is_none() {
        return Err(format("not a SillyTavern group: it has no members"));
    }
    let id =
        v.get("id").map(|id| id.as_str().map_or_else(|| id.to_string(), str::to_owned)).unwrap_or_default();
    let mut chats = strings_of(v, "chats");
    if let Some(current) = str_of(v, "chat_id").filter(|c| !chats.iter().any(|x| x == c)) {
        chats.push(current.to_owned());
    }
    Ok(Group {
        name: str_of(v, "name").map(str::trim).filter(|n| !n.is_empty()).unwrap_or("Group").to_owned(),
        id,
        members,
        disabled: strings_of(v, "disabled_members"),
        chats,
        activation: match int_of(v, "activation_strategy").unwrap_or(0) {
            1 => Activation::List,
            2 => Activation::Manual,
            3 => Activation::Pooled,
            _ => Activation::Natural,
        },
        joined_cards: int_of(v, "generation_mode").unwrap_or(0) != 0,
        past_metadata: match v.get("past_metadata") {
            Some(Value::Object(m)) => m.clone(),
            _ => Map::new(),
        },
    })
}

/// A card's talkativeness, as a chance in percent (SillyTavern's default
/// is half).
pub fn talkativeness(card: &CharacterCard) -> u8 {
    let t = card.data.extensions.get("talkativeness");
    let t = t.and_then(|t| t.as_f64().or_else(|| t.as_str()?.trim().parse().ok())).unwrap_or(0.5);
    // In 0..=100 by the clamp.
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let chance = (t.clamp(0.0, 1.0) * 100.0).round() as u8;
    chance
}

/// The lorebook a card links to (by name), if any.
pub fn card_lorebook(card: &CharacterCard) -> Option<String> {
    let world = card.data.extensions.get("world")?.as_str()?.trim();
    (!world.is_empty()).then(|| world.to_owned())
}

/// Something of SillyTavern's that shima has no place for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Gap {
    // Chats.
    AuthorsNoteOff,
    AuthorsNoteInterval,
    ChatScenario,
    ChatVariables,
    /// Files whose message points to a file that wasn't in the folder
    /// (found when importing, not here: see [`chat_gaps`]).
    MissingAttachments,
    LinkedAttachments,
    PictureCaptions,
    ExtensionSummaries,
    // Characters.
    CharactersNote,
    CardRegexes,
    Favorite,
    // Personas.
    PersonaPosition,
    PersonaTitle,
    PersonaLorebook,
    PersonaGroups,
    // Groups.
    Groups,
    PooledOrder,
    JoinedCards,
    MissingMembers,
    // Lorebooks, and links to them.
    MissingLorebooks,
    EntryChance,
    InclusionGroups,
    TimedEffects,
    RecursionOptions,
    VectorMatching,
    OtherPlaces,
    KeyLogic,
    CharacterFilter,
    GenerationTriggers,
}

impl Gap {
    /// What it is.
    pub fn what(self) -> &'static str {
        match self {
            Gap::AuthorsNoteOff => "Author's notes that were turned off",
            Gap::AuthorsNoteInterval => "Author's notes sent only every few messages",
            Gap::ChatScenario => "Scenarios set for a chat",
            Gap::ChatVariables => "Chat variables",
            Gap::MissingAttachments => "Attached files that aren't in the folder",
            Gap::LinkedAttachments => "Attached files linked from other sites",
            Gap::PictureCaptions => "Picture captions added to the prompt",
            Gap::ExtensionSummaries => "Summaries from the Summarize extension",
            Gap::CharactersNote => "Character's notes",
            Gap::CardRegexes => "Regex scripts in cards",
            Gap::Favorite => "Favorites",
            Gap::PersonaPosition => "Where persona descriptions go",
            Gap::PersonaTitle => "Persona titles",
            Gap::PersonaLorebook => "Persona lorebooks",
            Gap::PersonaGroups => "Personas tied to groups",
            Gap::Groups => "Groups",
            Gap::PooledOrder => "Pooled order",
            Gap::JoinedCards => "Joined character cards",
            Gap::MissingMembers => "Group members whose card isn't in the folder",
            Gap::MissingLorebooks => "Links to lorebooks that aren't in the folder",
            Gap::EntryChance => "Entry trigger chances",
            Gap::InclusionGroups => "Inclusion groups",
            Gap::TimedEffects => "Sticky, cooldown and delay",
            Gap::RecursionOptions => "Recursion options of entries",
            Gap::VectorMatching => "Vector matching",
            Gap::OtherPlaces => "Entries placed at the author's note, the examples or an outlet",
            Gap::KeyLogic => "“Not all” and “And all” key logic",
            Gap::CharacterFilter => "Entries limited to some characters",
            Gap::GenerationTriggers => "Entries limited to some kinds of generation",
        }
    }

    /// What happens to it instead.
    pub fn instead(self) -> &'static str {
        match self {
            Gap::AuthorsNoteInterval => "they're sent every time",
            Gap::ChatVariables
            | Gap::CharactersNote
            | Gap::Favorite
            | Gap::PersonaTitle
            | Gap::TimedEffects
            | Gap::RecursionOptions => "not supported",
            Gap::ChatScenario => "the character's scenario is used",
            Gap::PictureCaptions => "attachments are never sent to the model",
            Gap::ExtensionSummaries => "summaries are written anew",
            Gap::CardRegexes => "they stay in the card, unused",
            Gap::PersonaPosition => "the description goes where the preset's Persona block is",
            Gap::PersonaLorebook => "not supported; the lorebook is imported on its own",
            Gap::PersonaGroups => "groups aren't supported",
            Gap::Groups => "each group chat becomes a chat with the group's characters",
            Gap::PooledOrder => "the characters reply by talkativeness instead",
            Gap::JoinedCards => "each character replies with its own card",
            Gap::AuthorsNoteOff
            | Gap::MissingMembers
            | Gap::MissingLorebooks
            | Gap::MissingAttachments
            | Gap::LinkedAttachments => "they're left out",
            Gap::EntryChance => "entries always trigger",
            Gap::InclusionGroups => "every matching entry is used",
            Gap::VectorMatching => "only keys trigger entries",
            Gap::OtherPlaces => "they go before or after the character instead",
            Gap::KeyLogic => "they act like “And any”",
            Gap::CharacterFilter | Gap::GenerationTriggers => "they apply everywhere",
        }
    }
}

/// A chat's author's note, from its metadata: none if it has no text or was
/// turned off. What isn't set is as SillyTavern starts one.
pub fn authors_note(meta: &Map<String, Value>) -> Option<AuthorsNote> {
    let text = note_text(meta).filter(|_| note_interval(meta) > 0)?;
    let int = |k: &str| meta.get(k).and_then(to_int);
    let default = AuthorsNote::default();
    Some(AuthorsNote {
        text: text.to_owned(),
        place: match int("note_position") {
            Some(0) => NotePlace::AfterPrompt,
            Some(2) => NotePlace::BeforePrompt,
            _ => NotePlace::InChat,
        },
        depth: int("note_depth")
            .and_then(|d| u32::try_from(d).ok())
            .map_or(default.depth, |d| d.min(AuthorsNote::MAX_DEPTH)),
        role: match int("note_role") {
            Some(1) => Role::User,
            Some(2) => Role::Assistant,
            _ => Role::System,
        },
    })
}

fn note_text(meta: &Map<String, Value>) -> Option<&str> {
    meta.get("note_prompt").and_then(Value::as_str).filter(|s| !s.trim().is_empty())
}

/// It's sent every this many of the user's messages; 0 is never.
fn note_interval(meta: &Map<String, Value>) -> i64 {
    meta.get("note_interval").and_then(to_int).unwrap_or(1)
}

/// What a chat has that shima doesn't.
pub fn chat_gaps(chat: &super::Chat) -> Vec<Gap> {
    let meta = &chat.metadata;
    let has_text = |k: &str| meta.get(k).and_then(Value::as_str).is_some_and(|s| !s.trim().is_empty());
    let has_items = |k: &str| match meta.get(k) {
        Some(Value::Object(m)) => !m.is_empty(),
        _ => false,
    };
    let any = |f: fn(&super::ChatMessage) -> bool| chat.messages.iter().any(f);
    [
        (Gap::AuthorsNoteOff, note_text(meta).is_some() && note_interval(meta) <= 0),
        (Gap::AuthorsNoteInterval, note_text(meta).is_some() && note_interval(meta) > 1),
        (Gap::ChatScenario, has_text("scenario")),
        (Gap::ChatVariables, has_items("variables")),
        (
            Gap::LinkedAttachments,
            any(|m| m.attachments.iter().flatten().any(|a| matches!(a.from, AttachedFrom::Link(_)))),
        ),
        (Gap::PictureCaptions, any(|m| m.captioned)),
        (Gap::ExtensionSummaries, any(|m| m.memory)),
    ]
    .into_iter()
    .filter_map(|(gap, found)| found.then_some(gap))
    .collect()
}

/// What a card has that shima doesn't use.
pub fn card_gaps(card: &CharacterCard) -> Vec<Gap> {
    let ext = &card.data.extensions;
    let note =
        ext.get("depth_prompt").and_then(|d| str_of(d, "prompt")).is_some_and(|p| !p.trim().is_empty());
    let regexes = ext.get("regex_scripts").and_then(Value::as_array).is_some_and(|r| !r.is_empty());
    let fav = ext.get("fav").is_some_and(|f| f.as_bool().unwrap_or(false) || f.as_str() == Some("true"));
    [(Gap::CharactersNote, note), (Gap::CardRegexes, regexes), (Gap::Favorite, fav)]
        .into_iter()
        .filter_map(|(gap, found)| found.then_some(gap))
        .collect()
}

/// What a persona has that shima doesn't.
pub fn persona_gaps(p: &Persona) -> Vec<Gap> {
    [
        (Gap::PersonaPosition, p.position != 0 && p.position != 9 && !p.description.trim().is_empty()),
        (Gap::PersonaTitle, !p.title.is_empty()),
        (Gap::PersonaLorebook, p.lorebook.is_some()),
        (Gap::PersonaGroups, p.groups),
    ]
    .into_iter()
    .filter_map(|(gap, found)| found.then_some(gap))
    .collect()
}

/// What a World Info file's entries use that shima doesn't have.
pub fn lorebook_gaps(v: &Value) -> Vec<Gap> {
    let Some(Value::Object(entries)) = v.get("entries") else { return Vec::new() };
    let mut gaps = Vec::new();
    for e in entries.values() {
        let positive = |k: &str| int_of(e, k).is_some_and(|n| n > 0);
        let on = |k: &str| bool_of(e, k).unwrap_or(false);
        let listed = |k: &str| !strings_of(e, k).is_empty();
        let filter = e.get("characterFilter").unwrap_or(&Value::Null);
        let found = [
            (Gap::EntryChance, on("useProbability") && int_of(e, "probability").is_some_and(|p| p < 100)),
            (Gap::InclusionGroups, str_of(e, "group").is_some_and(|g| !g.trim().is_empty())),
            (Gap::TimedEffects, positive("sticky") || positive("cooldown") || positive("delay")),
            (
                Gap::RecursionOptions,
                on("excludeRecursion") || on("preventRecursion") || on("delayUntilRecursion"),
            ),
            (Gap::VectorMatching, on("vectorized")),
            (Gap::OtherPlaces, matches!(int_of(e, "position"), Some(2 | 3 | 5 | 6 | 7))),
            (Gap::KeyLogic, matches!(int_of(e, "selectiveLogic"), Some(1 | 3)) && listed("keysecondary")),
            (Gap::CharacterFilter, listed_in(filter, "names") || listed_in(filter, "tags")),
            (Gap::GenerationTriggers, listed("triggers")),
        ];
        gaps.extend(found.into_iter().filter_map(|(gap, f)| f.then_some(gap)));
    }
    gaps.sort();
    gaps.dedup();
    gaps
}

fn listed_in(v: &Value, key: &str) -> bool {
    !strings_of(v, key).is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn personas_and_lorebooks_from_settings() {
        let s = settings(&json!({
            "power_user": {
                "personas": {"b.png": "Mo", "a.png": "  "},
                "persona_descriptions": {
                    "b.png": {"description": "Tall.", "position": 4, "title": "Captain", "lorebook": "Mo's",
                              "connections": [{"type": "character", "id": "Aki.png"}, {"type": "group", "id": 17}]}
                },
                "default_persona": "b.png"
            },
            "world_info_settings": {"world_info": {
                "globalSelect": ["Realm"],
                "charLore": [{"name": "Aki", "extraBooks": ["Harbor", "Sea"]}, {"name": "Empty", "extraBooks": []}]
            }}
        }));
        let names: Vec<_> = s.personas.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Mo", "Persona"]);
        let mo = &s.personas[0];
        assert_eq!(
            (mo.avatar.as_str(), mo.description.as_str(), mo.characters.clone(), mo.groups),
            ("b.png", "Tall.", vec!["Aki.png".to_owned()], true)
        );
        assert_eq!(
            persona_gaps(mo),
            [Gap::PersonaPosition, Gap::PersonaTitle, Gap::PersonaLorebook, Gap::PersonaGroups]
        );
        assert!(persona_gaps(&s.personas[1]).is_empty());
        assert_eq!(s.default_persona.as_deref(), Some("b.png"));
        assert_eq!(s.global_lorebooks, ["Realm"]);
        assert_eq!(s.character_lorebooks, [("Aki".to_owned(), vec!["Harbor".to_owned(), "Sea".to_owned()])]);
        assert_eq!(settings(&json!({})), Settings::default());
    }

    #[test]
    fn groups() {
        let g = group(&json!({"id": 1700, "name": "Tavern", "members": ["Aki.png", "Bo.png"],
            "disabled_members": ["Bo.png"], "chats": ["c1"], "chat_id": "c2", "activation_strategy": 3,
            "generation_mode": 1}))
        .unwrap();
        assert_eq!(
            (g.id.as_str(), g.name.as_str(), g.chats.len(), g.activation, g.joined_cards),
            ("1700", "Tavern", 2, Activation::Pooled, true)
        );
        assert_eq!(g.disabled, ["Bo.png"]);
        assert!(group(&json!({"name": "x"})).is_err());
    }

    #[test]
    fn authors_notes() {
        let note = |v: Value| authors_note(v.as_object().unwrap());
        let brief = |place, depth, role| Some(AuthorsNote { text: "Be brief.".into(), place, depth, role });
        assert_eq!(note(json!({"note_prompt": "Be brief."})), brief(NotePlace::InChat, 4, Role::System));
        assert_eq!(
            note(json!({"note_prompt": "Be brief.", "note_position": 1, "note_depth": "0", "note_role": 2})),
            brief(NotePlace::InChat, 0, Role::Assistant)
        );
        assert_eq!(
            note(json!({"note_prompt": "Be brief.", "note_position": 0, "note_role": 1, "note_interval": 5})),
            brief(NotePlace::AfterPrompt, 4, Role::User)
        );
        assert_eq!(
            note(json!({"note_prompt": "Be brief.", "note_position": 2})),
            brief(NotePlace::BeforePrompt, 4, Role::System)
        );
        assert_eq!(note(json!({"note_prompt": " ", "note_position": 2})), None);
        assert_eq!(note(json!({"note_prompt": "Be brief.", "note_interval": 0})), None);
    }

    #[test]
    fn what_chats_and_lorebooks_have_that_shima_doesnt() {
        let file = [
            r#"{"user_name":"Mo","character_name":"Aki","chat_metadata":{"note_prompt":"Be brief.","note_interval":3,"variables":{}}}"#,
            r#"{"name":"Aki","is_user":false,"is_system":true,"mes":"Hidden."}"#,
            r#"{"name":"Mo","is_user":true,"mes":"Look.","extra":{"image":"user/images/x.png"}}"#,
            r#"{"name":"Mo","is_user":true,"mes":"And.","extra":{"media":[{"url":"https://a.b/c.png","append_title":true}]}}"#,
        ]
        .join("\n");
        let chat = super::super::chat(&file, 0).unwrap();
        assert_eq!(
            chat_gaps(&chat),
            [Gap::AuthorsNoteInterval, Gap::LinkedAttachments, Gap::PictureCaptions]
        );
        assert_eq!(chat.messages[0].attachments, [vec![]]);
        assert_eq!((chat.messages[1].attachments[0].len(), chat.messages[2].attachments[0].len()), (1, 1));
        let book = json!({"entries": {
            "0": {"key": ["a"], "useProbability": true, "probability": 50, "position": 2},
            "1": {"key": ["b"], "useProbability": true, "probability": 100, "selectiveLogic": 3, "keysecondary": [],
                  "characterFilter": {"names": ["Aki"], "tags": []}, "sticky": 0, "group": " "}
        }});
        assert_eq!(lorebook_gaps(&book), [Gap::EntryChance, Gap::OtherPlaces, Gap::CharacterFilter]);
    }
}
