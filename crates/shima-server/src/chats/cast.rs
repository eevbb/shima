//! Who replies, in a chat with a cast.
//!
//! Each character that isn't muted replies to a message with its own
//! chance, in the cast's order. A message always gets a reply while someone
//! isn't muted: when no chance comes up, the most talkative one replies.

use shima_protocol::chat::{CastMember, CharacterId};

/// The characters that reply, in order. `last` wrote the message before:
/// it doesn't reply first unless it's the only one who can. `roll` answers
/// 0 to 99.
pub fn speakers(
    cast: &[CastMember],
    last: Option<CharacterId>,
    mut roll: impl FnMut() -> u8,
) -> Vec<CharacterId> {
    let unmuted: Vec<&CastMember> = cast.iter().filter(|m| !m.muted).collect();
    let mut picked: Vec<CharacterId> =
        unmuted.iter().filter(|m| roll() < m.chance).map(|m| m.character_id).collect();
    if picked.is_empty() {
        let others = unmuted.iter().filter(|m| Some(m.character_id) != last);
        // The first of the most talkative.
        let best = |m: &&&CastMember| std::cmp::Reverse(m.chance);
        let pick = others.clone().min_by_key(best).or_else(|| unmuted.iter().min_by_key(best));
        picked.extend(pick.map(|m| m.character_id));
    }
    if picked.len() > 1 && picked.first() == last.as_ref() {
        picked.rotate_left(1);
    }
    picked
}

/// The character that would reply next if every chance came up: the first
/// that isn't muted (and didn't just write), for previews.
pub fn next(cast: &[CastMember], last: Option<CharacterId>) -> Option<CharacterId> {
    speakers(cast, last, || 0).first().copied()
}

/// Numbers 0 to 99 from a seed (`SplitMix64`).
pub fn rolls(mut seed: u64) -> impl FnMut() -> u8 {
    move || {
        seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        u8::try_from(z % 100).expect("under 100")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    fn member(n: u128, chance: u8, muted: bool) -> CastMember {
        CastMember { muted, chance, ..CastMember::new(Uuid::from_u128(n)) }
    }

    fn ids(list: &[u128]) -> Vec<CharacterId> {
        list.iter().map(|n| Uuid::from_u128(*n)).collect()
    }

    /// Rolls these, then 99s.
    fn fixed(list: &[u8]) -> impl FnMut() -> u8 {
        let mut list = list.iter().copied();
        move || list.next().unwrap_or(99)
    }

    #[test]
    fn everyone_at_full_chance_replies_in_order() {
        let cast = [member(1, 100, false), member(2, 100, false), member(3, 100, false)];
        assert_eq!(speakers(&cast, None, fixed(&[])), ids(&[1, 2, 3]));
        // The one who just wrote doesn't go first.
        assert_eq!(speakers(&cast, Some(Uuid::from_u128(1)), fixed(&[])), ids(&[2, 3, 1]));
        assert_eq!(speakers(&cast[..1], Some(Uuid::from_u128(1)), fixed(&[])), ids(&[1]));
    }

    #[test]
    fn muted_characters_dont_reply() {
        let cast = [member(1, 100, true), member(2, 100, false)];
        assert_eq!(speakers(&cast, None, fixed(&[])), ids(&[2]));
        let all_muted = [member(1, 100, true), member(2, 100, true)];
        assert!(speakers(&all_muted, None, fixed(&[])).is_empty());
        assert_eq!(next(&all_muted, None), None);
    }

    #[test]
    fn chances_pick_who_replies() {
        let cast = [member(1, 50, false), member(2, 50, false), member(3, 0, false)];
        // Rolls are taken in order, for each unmuted character.
        assert_eq!(speakers(&cast, None, fixed(&[49, 50, 0])), ids(&[1]));
        assert_eq!(speakers(&cast, None, fixed(&[50, 10, 0])), ids(&[2]));
    }

    #[test]
    fn someone_replies_when_no_chance_comes_up() {
        let cast = [member(1, 20, false), member(2, 60, false), member(3, 60, false), member(4, 90, true)];
        assert_eq!(speakers(&cast, None, fixed(&[99, 99, 99])), ids(&[2]));
        // Not the one who just wrote, while there's another.
        assert_eq!(speakers(&cast, Some(Uuid::from_u128(2)), fixed(&[99, 99, 99])), ids(&[3]));
        let one = [member(1, 0, false)];
        assert_eq!(speakers(&one, Some(Uuid::from_u128(1)), fixed(&[99])), ids(&[1]));
    }

    #[test]
    fn rolls_are_spread_and_repeatable() {
        let mut a = rolls(7);
        let first: Vec<u8> = (0..1000).map(|_| a()).collect();
        let mut b = rolls(7);
        assert!(first.iter().all(|r| *r == b()));
        assert!(first.iter().all(|r| *r < 100));
        let low = first.iter().filter(|r| **r < 50).count();
        assert!((400..600).contains(&low), "{low} of 1000 under 50");
    }
}
