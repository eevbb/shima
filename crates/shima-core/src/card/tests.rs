use serde_json::{Value, json};

use super::*;

/// A spec-complete V3 card exercising every field, plus unknown extras.
fn v3_fixture() -> Value {
    json!({
        "spec": "chara_card_v3",
        "spec_version": "3.0",
        "x_tool_meta": {"exported_by": "some tool"},
        "data": {
            "name": "Seraphina",
            "description": "{{char}} is a guardian of the forest.",
            "personality": "kind, protective",
            "scenario": "{{user}} wakes up in a glade.",
            "first_mes": "*She smiles.* Hello, {{user}}.",
            "mes_example": "<START>\n{{user}}: Hi\n{{char}}: Hello!",
            "creator_notes": "Be nice.",
            "system_prompt": "",
            "post_history_instructions": "",
            "alternate_greetings": ["Oh, you're awake."],
            "character_book": {
                "name": "Forest lore",
                "scan_depth": 4,
                "token_budget": 512,
                "recursive_scanning": false,
                "extensions": {},
                "entries": [
                    {
                        "keys": ["glade"], "content": "@@depth 2\nThe glade is sacred.",
                        "extensions": {"depth": 4}, "enabled": true, "insertion_order": 100,
                        "use_regex": false, "constant": false, "id": 0, "position": "after_char"
                    },
                    {
                        "keys": ["/drag(on|ons)/i"], "content": "Dragons sleep here.",
                        "extensions": {}, "enabled": true, "insertion_order": 50, "use_regex": true,
                        "secondary_keys": [], "selective": false, "name": "dragons", "priority": 2, "id": "b"
                    }
                ]
            },
            "tags": ["fantasy", "female"],
            "creator": "someone",
            "character_version": "1.2",
            "extensions": {"talkativeness": "0.5", "depth_prompt": {"prompt": "", "depth": 4}},
            "assets": [
                {"type": "icon", "uri": "ccdefault:", "name": "main", "ext": "png"},
                {"type": "emotion", "uri": "embeded://assets/emotion/images/happy.png", "name": "happy", "ext": "png"}
            ],
            "nickname": "Sera",
            "creator_notes_multilingual": {"ja": "優しくして"},
            "source": ["https://example.com/sera"],
            "group_only_greetings": ["Hi all."],
            "creation_date": 1_700_000_000,
            "modification_date": 1_700_000_500,
            "x_unknown_data_field": 42
        }
    })
}

fn v2_fixture() -> Value {
    json!({
        "spec": "chara_card_v2",
        "spec_version": "2.0",
        "data": {
            "name": "Aqua",
            "description": "A water spirit.",
            "personality": "", "scenario": "", "first_mes": "Splash!", "mes_example": "",
            "creator_notes": "", "system_prompt": "", "post_history_instructions": "",
            "alternate_greetings": [],
            "character_book": {
                "extensions": {},
                "entries": [{
                    "keys": ["lake"], "content": "The lake is deep.", "extensions": {},
                    "enabled": true, "insertion_order": 10, "case_sensitive": false,
                    "selective": true, "secondary_keys": ["boat"], "position": "before_char", "id": 1
                }]
            },
            "tags": [], "creator": "", "character_version": "",
            "extensions": {"world": "Water"}
        }
    })
}

fn import_value(value: &Value) -> ImportedCard {
    import(&serde_json::to_vec(value).unwrap()).unwrap()
}

#[test]
fn v3_json_round_trips_exactly() {
    let fixture = v3_fixture();
    let imported = import_value(&fixture);
    assert_eq!(imported.spec, SpecVersion::V3);
    assert_eq!(imported.container, Container::Json);
    assert_eq!(imported.card.data.extra["x_unknown_data_field"], 42);
    assert_eq!(to_v3_value(&imported.card), fixture);
}

#[test]
fn v2_json_round_trips_exactly_as_v2() {
    let fixture = v2_fixture();
    let imported = import_value(&fixture);
    assert_eq!(imported.spec, SpecVersion::V2);
    assert_eq!(to_v2_value(&imported.card), fixture);
}

#[test]
fn v2_upgrades_to_valid_v3() {
    let card = import_value(&v2_fixture()).card;
    let v3 = to_v3_value(&card);
    assert_eq!(v3["spec"], "chara_card_v3");
    assert_eq!(v3["spec_version"], "3.0");
    assert_eq!(v3["data"]["group_only_greetings"], json!([]), "required in V3");
    assert_eq!(v3["data"]["character_book"]["entries"][0]["use_regex"], false, "required in V3");
    assert!(v3["data"].get("assets").is_none(), "absent assets means the spec default");
    assert_eq!(card.assets().as_ref(), [Asset::default_icon()]);
}

#[test]
fn v3_to_v2_drops_v3_only_data() {
    let card = import_value(&v3_fixture()).card;
    let v2 = to_v2_value(&card);
    assert_eq!(v2["spec"], "chara_card_v2");
    for field in V3_ONLY_FIELDS {
        assert!(v2["data"].get(*field).is_none(), "{field} should be dropped");
    }
    let entry = &v2["data"]["character_book"]["entries"][0];
    assert!(entry.get("use_regex").is_none());
    assert_eq!(entry["content"], "The glade is sacred.", "decorators stripped for V2");
    assert_eq!(v2["data"]["x_unknown_data_field"], 42, "unknown fields kept");
}

#[test]
fn sillytavern_top_level_duplicates_are_dropped() {
    let mut value = v2_fixture();
    let obj = value.as_object_mut().unwrap();
    obj.insert("name".into(), "Stale name".into());
    obj.insert("first_mes".into(), "Stale".into());
    obj.insert("create_date".into(), "2024-1-1".into());
    obj.insert("x_keep_me".into(), true.into());
    let card = import_value(&value).card;
    assert_eq!(card.data.name, "Aqua");
    assert_eq!(card.extra.keys().collect::<Vec<_>>(), ["x_keep_me"]);
}

#[test]
fn v1_and_pygmalion_cards() {
    let v1 = import_value(&json!({
        "name": "Old", "description": "d", "personality": "p", "scenario": "s",
        "first_mes": "f", "mes_example": "m", "metadata": {"ignored": true}
    }));
    assert_eq!(v1.spec, SpecVersion::V1);
    assert_eq!(
        (v1.card.data.name.as_str(), v1.card.data.first_mes.as_str(), v1.card.data.mes_example.as_str()),
        ("Old", "f", "m")
    );

    let pyg = import_value(&json!({
        "char_name": "Pyg", "char_persona": "persona", "world_scenario": "world",
        "char_greeting": "hello", "example_dialogue": "ex"
    }));
    assert_eq!(pyg.card.data.name, "Pyg");
    assert_eq!(pyg.card.data.description, "persona");
    assert_eq!(pyg.card.data.scenario, "world");
    assert_eq!(pyg.card.data.first_mes, "hello");
}

#[test]
fn messy_cards_are_normalized() {
    let card = import_value(&json!({
        "spec": "chara_card_v2",
        "data": {
            "name": "Messy", "description": null, "tags": "solo", "alternate_greetings": null,
            "extensions": null, "character_book": null, "creation_date": 1.7e9
        }
    }))
    .card;
    assert_eq!(card.data.description, "");
    assert_eq!(card.data.tags, ["solo"]);
    assert!(card.data.alternate_greetings.is_empty());
    assert!(card.data.character_book.is_none());
    assert_eq!(card.data.creation_date, Some(1_700_000_000));
}

#[test]
fn rejects_non_cards() {
    assert!(matches!(import(b"[1,2]"), Err(CardError::NotACard)));
    assert!(matches!(import(b"{\"foo\": 1}"), Err(CardError::NotACard)));
    assert!(matches!(import(b"not json"), Err(CardError::Json(_))));
    assert!(matches!(import(&png::blank_png()), Err(CardError::NoCardInPng)));
}

#[test]
fn png_round_trip_writes_v3_and_v2_chunks() {
    let card = import_value(&v3_fixture()).card;
    let png_bytes = to_png(&card, &png::blank_png(), &[]).unwrap();
    let imported = import(&png_bytes).unwrap();
    assert_eq!(imported.spec, SpecVersion::V3);
    assert_eq!(imported.container, Container::Png);
    assert_eq!(imported.card, card);

    // The `chara` chunk holds a V2 card for V2-only apps.
    let texts = png::text_chunks(&png_bytes).unwrap();
    let chara = &texts.iter().find(|(k, _)| k == "chara").unwrap().1;
    assert_eq!(decode_payload(chara).unwrap()["spec"], "chara_card_v2");

    // Re-exporting replaces chunks rather than piling them up.
    let again = to_png(&imported.card, &png_bytes, &[]).unwrap();
    assert_eq!(png::text_chunks(&again).unwrap().len(), 2);
    assert_eq!(again, png_bytes);

    // The main icon is `ccdefault:`, i.e. the PNG itself.
    assert_eq!(imported.avatar().as_deref(), Some(png_bytes.as_slice()));
}

#[test]
fn png_with_only_v2_or_raw_json_chunk() {
    let v2 = encode_base64(&serde_json::to_vec(&v2_fixture()).unwrap());
    let png_bytes = png::rewrite_text_chunks(&png::blank_png(), |_| false, &[("chara", &v2)]).unwrap();
    let imported = import(&png_bytes).unwrap();
    assert_eq!(imported.spec, SpecVersion::V2);
    assert_eq!(imported.card.data.name, "Aqua");

    let raw = r#"{"name":"Raw","description":"x"}"#;
    let png_bytes = png::rewrite_text_chunks(&png::blank_png(), |_| false, &[("chara", raw)]).unwrap();
    assert_eq!(import(&png_bytes).unwrap().card.data.name, "Raw");
}

#[test]
fn png_embedded_assets() {
    let mut card = import_value(&v3_fixture()).card;
    card.data.assets = Some(vec![
        Asset::default_icon(),
        Asset {
            kind: "background".into(),
            uri: "__asset:0".into(),
            name: "main".into(),
            ext: "png".into(),
            extra: Map::new(),
        },
    ]);
    let png_bytes = to_png(&card, &png::blank_png(), &[("0", b"background bytes")]).unwrap();
    let imported = import(&png_bytes).unwrap();
    let bg = &imported.card.assets()[1];
    assert_eq!(imported.asset_bytes(bg).as_deref(), Some(&b"background bytes"[..]));
}

#[test]
fn charx_round_trip_with_assets() {
    let mut card = import_value(&v3_fixture()).card;
    let icon = Asset {
        kind: "icon".into(),
        uri: "embeded://assets/icon/images/main.png".into(),
        name: "main".into(),
        ext: "png".into(),
        extra: Map::new(),
    };
    card.data.assets = Some(vec![icon.clone()]);
    let files = vec![
        ("assets/icon/images/main.png".to_owned(), b"icon bytes".to_vec()),
        ("x_app_data.json".to_owned(), b"{}".to_vec()),
    ];
    let archive = to_charx(&card, &files).unwrap();
    let imported = import(&archive).unwrap();
    assert_eq!(imported.container, Container::Charx);
    assert_eq!(imported.spec, SpecVersion::V3);
    assert_eq!(imported.card, card);
    assert_eq!(imported.asset_bytes(&icon).as_deref(), Some(&b"icon bytes"[..]));
    assert_eq!(imported.avatar().as_deref(), Some(&b"icon bytes"[..]));
    assert!(
        imported.files.iter().any(|(uri, _)| uri == "embeded://x_app_data.json"),
        "unreferenced files kept"
    );
}

#[test]
fn charx_without_card_json_is_rejected() {
    let archive = charx::write(b"{}", &[]).unwrap();
    // Valid zip, but card.json content is not a card.
    assert!(matches!(import(&archive), Err(CardError::NotACard)));
    let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    zip.start_file("other.txt", zip::write::SimpleFileOptions::default()).unwrap();
    let bytes = zip.finish().unwrap().into_inner();
    assert!(matches!(import(&bytes), Err(CardError::Charx(charx::CharxError::MissingCard))));
}

#[test]
fn data_uri_assets_decode() {
    let imported = import_value(&v3_fixture());
    let asset = Asset {
        kind: "other".into(),
        uri: "data:image/png;base64,aGVsbG8=".into(),
        name: "x".into(),
        ext: "png".into(),
        extra: Map::new(),
    };
    assert_eq!(imported.asset_bytes(&asset).as_deref(), Some(&b"hello"[..]));
}

#[test]
fn display_name_prefers_nickname() {
    let mut card = import_value(&v3_fixture()).card;
    assert_eq!(card.display_name(), "Sera");
    card.data.nickname = Some("  ".into());
    assert_eq!(card.display_name(), "Seraphina");
}
