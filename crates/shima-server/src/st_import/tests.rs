use serde_json::json;
use shima_core::card::{CardData, CharacterCard};
use shima_protocol::characters::CharacterFields;
use shima_protocol::chat::{AttachmentKind, NotePlace};

use super::*;
use crate::chats::tests::setup;

/// A card file named `name`, with these extensions, and maybe a lorebook.
fn card_png(name: &str, extensions: &Value, book: Option<Value>) -> Vec<u8> {
    let mut data = CardData { name: name.into(), ..CardData::default() };
    if let Value::Object(e) = extensions {
        data.extensions.clone_from(e);
    }
    data.character_book = book.map(|b| serde_json::from_value(b).unwrap());
    let card = CharacterCard { data, extra: serde_json::Map::new() };
    card::to_png(&card, &card::png::blank_png(), &[]).unwrap()
}

fn lines(values: &[Value]) -> Vec<u8> {
    values.iter().map(Value::to_string).collect::<Vec<_>>().join("\n").into_bytes()
}

/// A folder as SillyTavern keeps it: Aki is already here; Bo and Cy are
/// new, and in a group together with Zed, whose card is missing. Cy's card
/// has an old copy of the lorebook it links to.
fn folder(dir: &Path) -> BTreeMap<String, PathBuf> {
    let files: Vec<(&str, Vec<u8>)> = vec![
        (
            "settings.json",
            json!({
                "power_user": {
                    "personas": {"mo.png": "Mo", "kit.png": "Kit"},
                    "persona_descriptions": {"kit.png": {"description": "Small.", "position": 4,
                        "connections": [{"type": "character", "id": "Bo.png"}]}},
                    "default_persona": "kit.png"
                },
                "world_info_settings": {"world_info": {"globalSelect": ["Realm"],
                    "charLore": [{"name": "Bo", "extraBooks": ["Harbor", "Gone"]}]}}
            })
            .to_string()
            .into_bytes(),
        ),
        ("User Avatars/kit.png", card::png::blank_png()),
        (
            "worlds/Realm.json",
            json!({"entries": {"0": {"key": ["realm"], "content": "A realm."}}}).to_string().into_bytes(),
        ),
        (
            "worlds/Harbor.json",
            json!({"entries": {"0": {"key": ["dock"], "content": "Ships.",
            "useProbability": true, "probability": 50}}})
            .to_string()
            .into_bytes(),
        ),
        ("characters/Aki.png", card_png("Aki", &json!({}), None)),
        (
            "characters/Bo.png",
            card_png(
                "Bo",
                &json!({"talkativeness": "0.8", "depth_prompt": {"prompt": "Be Bo.", "depth": 4}}),
                None,
            ),
        ),
        (
            "characters/Cy.png",
            card_png(
                "Cy",
                &json!({"world": "Harbor"}),
                Some(json!({"entries": [{"keys": ["dock"], "content": "Boats."}]})),
            ),
        ),
        (
            "chats/Bo/Bo - 2024-01-02@15h00m00s.jsonl",
            lines(&[
                json!({"user_name": "Kit", "character_name": "Bo",
                   "chat_metadata": {"note_prompt": "Short replies.", "note_interval": 2, "note_position": 0, "persona": "kit.png", "world_info": "Harbor"}}),
                json!({"name": "Kit", "is_user": true, "mes": "Hello.", "force_avatar": "User Avatars/kit.png",
                "extra": {
                    "media": [{"url": "user/images/Bo/1734_-12.png", "type": "image", "title": "cat.png",
                        "source": "upload"}],
                    "files": [{"url": "/user/files/1734_98.txt", "name": "notes.pdf", "size": 5},
                        {"url": "user/files/gone.txt", "name": "gone.txt", "size": 1}],
                }}),
                json!({"name": "Bo", "is_user": false, "mes": "Ahoy.", "extra": {"api": "openrouter", "model": "m-1"}}),
            ]),
        ),
        (
            "chats/Aki/Aki - tea.jsonl",
            lines(&[
                json!({"user_name": "Mo", "character_name": "Aki"}),
                json!({"name": "Aki", "is_user": false, "mes": "Tea?"}),
                json!({"name": "Mo", "is_user": true, "is_system": true, "mes": "(Aside.)"}),
            ]),
        ),
        (
            "chats/Gone/Gone - x.jsonl",
            lines(&[
                json!({"user_name": "Mo", "character_name": "Nobody"}),
                json!({"name": "Nobody", "is_user": false, "mes": "Hi."}),
            ]),
        ),
        // Without messages: skipped, and said so.
        ("chats/Aki/Aki - unsaid.jsonl", lines(&[json!({"user_name": "Mo", "character_name": "Aki"})])),
        ("group chats/Tavern - 2.jsonl", vec![]),
        (
            "groups/1.json",
            json!({"id": "1", "name": "Tavern", "members": ["Bo.png", "Cy.png", "Zed.png"],
            "disabled_members": ["Cy.png"], "chats": ["Tavern - 1", "Tavern - 2"], "activation_strategy": 0})
            .to_string()
            .into_bytes(),
        ),
        (
            "group chats/Tavern - 1.jsonl",
            lines(&[
                json!({"name": "Kit", "is_user": true, "mes": "Evening.", "force_avatar": "User Avatars/kit.png",
                    "send_date": "2024-03-01T20:00:00.000Z"}),
                json!({"name": "Bo", "is_user": false, "mes": "Evening!", "original_avatar": "Bo.png",
                    "send_date": "2024-03-01T20:01:00.000Z",
                    "extra": {"image": "data:image/gif;base64,R0lGODlhAQABAAAAACw="}}),
                json!({"name": "Cy", "is_user": false, "mes": "Hm.", "original_avatar": "Cy.png",
                    "send_date": "2024-03-01T20:02:00.000Z"}),
            ]),
        ),
        ("group chats/stray.jsonl", lines(&[json!({"name": "Bo", "mes": "Lost."})])),
        ("thumbnails/ignored.png", vec![]),
        ("user/images/Bo/1734_-12.png", card::png::blank_png()),
        ("user/images/Bo/gallery.png", card::png::blank_png()),
        ("user/files/1734_98.txt", b"Notes".to_vec()),
    ];
    std::fs::create_dir_all(dir).unwrap();
    let mut staged = BTreeMap::new();
    for (i, (path, bytes)) in files.into_iter().enumerate() {
        if FileKind::of(path).is_none() {
            continue;
        }
        let file = dir.join(i.to_string());
        std::fs::write(&file, bytes).unwrap();
        staged.insert(path.to_owned(), file);
    }
    staged
}

fn left_out(plan: &ImportPlan, what: Gap) -> Option<&[String]> {
    plan.left_out.iter().find(|l| l.what == what.what()).map(|l| l.places.as_slice())
}

#[tokio::test]
async fn a_folder_is_planned_then_imported_and_importing_again_skips_it() {
    let (state, user, dir) = setup("http://127.0.0.1:9").await;
    let aki =
        state.characters.create(CharacterFields { name: "Aki".into(), ..Default::default() }).await.unwrap();
    let files = folder(&dir.join("staged"));
    // Only the files the chats have are sent.
    let wanted = wanted_paths(&files, &HashSet::new());
    assert_eq!(wanted, ["user/files/1734_98.txt", "user/files/gone.txt", "user/images/Bo/1734_-12.png"]);
    let (plan, shown) = analyze(&files, &Existing::of(&state, &user).await);

    assert_eq!((shown.characters, shown.reused_characters.as_slice()), (2, &["Aki".to_owned()][..]));
    assert_eq!((shown.personas, shown.reused_personas.as_slice()), (1, &["Mo".to_owned()][..]));
    assert_eq!((shown.lorebooks, shown.global_lorebooks.as_slice()), (2, &["Realm".to_owned()][..]));
    assert_eq!((shown.chats, shown.group_chats, shown.already_imported.len()), (2, 1, 0));
    assert_eq!(shown.empty_chats, ["Aki - unsaid", "Tavern - 2"]);
    let bad: Vec<_> = shown.unreadable.iter().map(|u| u.path.as_str()).collect();
    assert_eq!(bad, ["chats/Gone/Gone - x.jsonl", "group chats/stray.jsonl"], "{:?}", shown.unreadable);
    let gone = &shown.unreadable[0];
    assert!(!gone.reason.contains("Gone"), "the reason is shared: {}", gone.reason);
    assert_eq!(gone.detail.as_deref(), Some("characters/Gone.png, “Nobody”"));
    assert_eq!(
        left_out(&shown, Gap::AuthorsNoteInterval),
        Some(&["Bo - 2024-01-02@15h00m00s".to_owned()][..])
    );
    assert_eq!(left_out(&shown, Gap::MissingLorebooks), Some(&["Bo".to_owned()][..]));
    assert_eq!(left_out(&shown, Gap::MissingMembers), Some(&["Tavern".to_owned()][..]));
    assert_eq!(left_out(&shown, Gap::Groups), Some(&["Tavern".to_owned()][..]));
    assert_eq!(left_out(&shown, Gap::PersonaPosition), Some(&["Kit".to_owned()][..]));
    assert_eq!(left_out(&shown, Gap::CharactersNote), Some(&["Bo".to_owned()][..]));
    assert_eq!(left_out(&shown, Gap::EntryChance), Some(&["Harbor".to_owned()][..]));
    assert_eq!(
        left_out(&shown, Gap::MissingAttachments),
        Some(&["Bo - 2024-01-02@15h00m00s".to_owned()][..])
    );
    assert_eq!(shown.left_out.len(), 8, "{:?}", shown.left_out);

    let total = plan.steps();
    let session = Session {
        owner: user.id,
        dir: dir.join("staged"),
        staged: Mutex::new(Staged {
            progress: Some(ImportProgress { total, ..ImportProgress::default() }),
            ..Staged::default()
        }),
    };
    execute(&state, &user, &session, &plan).await;
    let progress = session.staged().progress.clone().unwrap();
    assert_eq!((progress.done, progress.total, progress.finished), (total, 2 + 1 + 2 + 3, true));
    assert!(progress.failed.is_empty(), "{:?}", progress.failed);

    let books: HashMap<String, Uuid> =
        state.lorebooks.list().await.into_iter().map(|b| (b.name, b.id)).collect();
    let settings = state.settings.get(user.id).await;
    let kit = settings.personas.iter().find(|p| p.name == "Kit").unwrap();
    assert!(kit.avatar != 0 && kit.description == "Small.", "the persona comes with its picture");
    assert_eq!(settings.personas.len(), 2, "Mo was already here");
    assert_ne!(settings.persona_id, Some(kit.id), "the default persona stays when there was one");
    assert_eq!(settings.lorebook_ids, [books["Realm"]], "global lorebooks are used everywhere");
    let sources = state.characters.sources().await;
    let id_of = |name: &str| sources.iter().find(|(_, n, _)| n == name).unwrap().0;
    let (bo, cy) = (id_of("Bo"), id_of("Cy"));
    assert_eq!(sources.len(), 3, "Aki was used, not imported again");
    assert_eq!(state.characters.linked_lorebooks(bo).await, [books["Harbor"]]);
    let cy_book = state.characters.lorebook(cy).await.unwrap().unwrap();
    let texts: Vec<_> = cy_book.entries.iter().map(|e| e.content.as_str()).collect();
    assert_eq!(texts, ["Ships."], "the linked lorebook takes the place of the card's old copy");
    assert!(state.characters.linked_lorebooks(cy).await.is_empty());
    assert_eq!(state.characters.defaults(bo).await.persona_id, Some(kit.id), "a persona tied to a character");

    let chats = state.chats.list(&user);
    let chat =
        |title: &str| chats.iter().find(|c| c.title == title).unwrap_or_else(|| panic!("no {title}")).id;
    let solo = state.chats.snapshot(&state, chat("Bo - 2024-01-02@15h00m00s")).await.unwrap();
    assert_eq!(
        (solo.header.persona_id, solo.header.lorebooks.clone()),
        (Some(kit.id), vec![books["Harbor"]])
    );
    let note = &solo.header.authors_note;
    assert_eq!((note.text.as_str(), note.place), ("Short replies.", NotePlace::AfterPrompt));
    assert!(matches!(solo.messages[0].author, Author::User { persona_id: Some(p), .. } if p == kit.id));
    let attached: Vec<_> =
        solo.messages[0].swipes[0].attachments.iter().map(|a| (a.name.as_str(), a.kind, a.size)).collect();
    assert_eq!(
        attached,
        [
            ("cat.png", AttachmentKind::Picture, card::png::blank_png().len() as u64),
            ("notes.pdf", AttachmentKind::File, 5)
        ]
    );
    let kept = state.chats.files_dir(solo.id());
    assert_eq!(std::fs::read(kept.join(&solo.messages[0].swipes[0].attachments[1].id)).unwrap(), b"Notes");
    let info = solo.messages[1].current().gen_info.clone().unwrap();
    assert_eq!((info.connection.as_str(), info.model.as_str()), ("openrouter", "m-1"));
    let tea = state.chats.snapshot(&state, chat("Aki - tea")).await.unwrap();
    assert_eq!(tea.header.lead(), Some(aki));
    let hidden: Vec<_> = tea.messages.iter().map(|m| m.hidden).collect();
    assert_eq!(hidden, [false, true], "hidden messages stay hidden");
    let group = state.chats.snapshot(&state, chat("Tavern - 1")).await.unwrap();
    let cast: Vec<_> = group.header.cast.iter().map(|m| (m.character_id, m.muted, m.chance)).collect();
    assert_eq!(cast, [(bo, false, 80), (cy, true, 50)], "talkativeness is the chance, half by default");
    assert!(matches!(group.messages[2].author, Author::Character { character_id: Some(c), .. } if c == cy));
    let inline = &group.messages[1].swipes[0].attachments;
    assert_eq!(
        (inline.len(), inline[0].name.as_str(), inline[0].kind),
        (1, "picture.gif", AttachmentKind::Picture)
    );

    // Times are the chats' own, not the import's: the group chat (with no
    // date of its own) began with its first message, and its characters
    // were last active in it.
    let march = 1_709_323_200_000;
    let summary = chats.iter().find(|c| c.title == "Tavern - 1").unwrap();
    assert_eq!((summary.created_at, summary.updated_at), (march, march + 120_000));
    let listed = state.characters.list().await;
    let cy_listed = listed.iter().find(|c| c.id == cy).unwrap();
    assert_eq!((cy_listed.created_at, cy_listed.updated_at), (march, march + 120_000));

    // Again: everything is here already.
    let (plan, shown) = analyze(&files, &Existing::of(&state, &user).await);
    assert_eq!((shown.characters, shown.reused_characters.len()), (0, 3));
    assert_eq!((shown.chats, shown.group_chats, shown.already_imported.len(), plan.steps()), (0, 0, 3, 0));
    let _ = std::fs::remove_dir_all(dir);
}
