#![allow(clippy::unwrap_used)]

//! The files in `examples/` must stay importable.

use shima_core::card;
use shima_core::lorebook::parse_lorebook_file;

#[test]
fn example_lorebooks_parse() {
    for (file, entries) in [
        (&include_bytes!("../../../examples/lorebooks/willowmere.lorebook.json")[..], 9),
        (&include_bytes!("../../../examples/lorebooks/old-magic.lorebook.json")[..], 5),
    ] {
        let book = parse_lorebook_file(file).unwrap();
        assert_eq!(book.entries.len(), entries);
    }
}

#[test]
fn example_character_parses_with_its_book() {
    let imported = card::import(include_bytes!("../../../examples/mira.character.json")).unwrap();
    assert_eq!(imported.card.data.name, "Mira");
    assert_eq!(imported.card.data.character_book.unwrap().entries.len(), 2);
}
