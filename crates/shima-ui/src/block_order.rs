//! How the preset editor lays out prompt blocks, and where a moved block
//! lands. Pure functions, so drag and drop and the ↑/↓ buttons share one
//! set of rules (and they're tested natively).
//!
//! The list has two zones:
//! - the top level: blocks sent around the chat, in order, one of them the
//!   chat history block;
//! - inside the history block: blocks inserted into the chat at a depth.
//!   They're shown deepest first, with bars saying how many messages lie
//!   between groups, so the order on screen is the order in the prompt.
//!
//! A *slot* is a gap between rows. Dropping a block into a chat slot gives
//! it the depth of that gap: the messages counted by the bars below it.

use std::cmp::Reverse;

use shima_protocol::presets::{BlockKind, PromptBlock};
use uuid::Uuid;

/// A row inside the chat history block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Row {
    Block(Uuid),
    /// The messages before the deepest inserted block (or all of them).
    Earlier,
    /// This many messages, between two depth groups or after the last.
    Messages(u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Layout {
    /// Top-level blocks, in order (the history block among them).
    pub top: Vec<Uuid>,
    /// The rows inside the history block. Always starts with `Earlier`.
    pub chat: Vec<Row>,
}

/// A gap before a row: `Top(i)` is before `top[i]`, `Chat(j)` before `chat[j]`.
/// The index may equal the length (the end).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    Top(usize),
    Chat(usize),
}

pub fn is_history(b: &PromptBlock) -> bool {
    b.kind == BlockKind::ChatHistory
}

fn nested_depth(b: &PromptBlock) -> Option<u32> {
    if is_history(b) { None } else { b.depth }
}

pub fn layout(blocks: &[PromptBlock]) -> Layout {
    let top = blocks.iter().filter(|b| nested_depth(b).is_none()).map(|b| b.id).collect();
    let mut nested: Vec<(u32, Uuid)> =
        blocks.iter().filter_map(|b| nested_depth(b).map(|d| (d, b.id))).collect();
    // Stable: blocks at the same depth keep their order.
    nested.sort_by_key(|(d, _)| Reverse(*d));
    let mut chat = vec![Row::Earlier];
    for (i, (depth, id)) in nested.iter().enumerate() {
        chat.push(Row::Block(*id));
        let next = nested.get(i + 1).map_or(0, |(d, _)| *d);
        if next < *depth {
            chat.push(Row::Messages(depth - next));
        }
    }
    Layout { top, chat }
}

/// The depth a block dropped before `chat[j]` gets.
pub fn depth_at(chat: &[Row], j: usize) -> u32 {
    chat.iter()
        .skip(j)
        .map(|r| match r {
            Row::Messages(n) => *n,
            _ => 0,
        })
        .sum()
}

/// Where the block is now.
pub fn current_slot(lay: &Layout, id: Uuid) -> Option<Slot> {
    if let Some(i) = lay.top.iter().position(|b| *b == id) {
        return Some(Slot::Top(i));
    }
    lay.chat.iter().position(|r| *r == Row::Block(id)).map(Slot::Chat)
}

/// Slot 0 inside the chat (above "earlier messages") isn't a real place:
/// it means the top of the inserted blocks.
pub fn normalize(lay: &Layout, slot: Slot) -> Slot {
    match slot {
        Slot::Top(i) => Slot::Top(i.min(lay.top.len())),
        Slot::Chat(j) => Slot::Chat(j.clamp(1, lay.chat.len())),
    }
}

/// Every slot, top to bottom as on screen. The history block itself can't
/// go inside the chat.
pub fn slots(blocks: &[PromptBlock], lay: &Layout, moving_history: bool) -> Vec<Slot> {
    let history =
        blocks.iter().find(|b| is_history(b)).and_then(|h| lay.top.iter().position(|id| *id == h.id));
    let mut out = Vec::new();
    match history {
        Some(h) if !moving_history => {
            out.extend((0..=h).map(Slot::Top));
            out.extend((1..=lay.chat.len()).map(Slot::Chat));
            out.extend((h + 1..=lay.top.len()).map(Slot::Top));
        }
        _ => out.extend((0..=lay.top.len()).map(Slot::Top)),
    }
    out
}

/// The blocks after moving `id` into `slot`; `None` if it can't go there.
pub fn drop_at(blocks: &[PromptBlock], id: Uuid, slot: Slot) -> Option<Vec<PromptBlock>> {
    let moving = blocks.iter().find(|b| b.id == id)?;
    let lay = layout(blocks);
    let mut top = lay.top.clone();
    let mut chat: Vec<Uuid> = lay
        .chat
        .iter()
        .filter_map(|r| match r {
            Row::Block(b) => Some(*b),
            _ => None,
        })
        .collect();
    let depth = match normalize(&lay, slot) {
        Slot::Top(mut i) => {
            if let Some(k) = top.iter().position(|b| *b == id) {
                top.remove(k);
                if k < i {
                    i -= 1;
                }
            }
            chat.retain(|b| *b != id);
            top.insert(i, id);
            None
        }
        Slot::Chat(j) => {
            if is_history(moving) {
                return None;
            }
            let before = lay.chat[..j].iter().filter(|r| matches!(r, Row::Block(b) if *b != id)).count();
            top.retain(|b| *b != id);
            chat.retain(|b| *b != id);
            chat.insert(before, id);
            Some(depth_at(&lay.chat, j))
        }
    };
    let find = |id: &Uuid| blocks.iter().find(|b| b.id == *id).cloned();
    let mut out: Vec<PromptBlock> = top.iter().chain(&chat).filter_map(find).collect();
    if let Some(b) = out.iter_mut().find(|b| b.id == id) {
        b.depth = depth;
    }
    Some(out)
}

/// The blocks in layout order (what [`drop_at`] returns when nothing moves).
pub fn canonical(blocks: &[PromptBlock]) -> Vec<PromptBlock> {
    let lay = layout(blocks);
    let chat = lay.chat.iter().filter_map(|r| match r {
        Row::Block(b) => Some(b),
        _ => None,
    });
    lay.top.iter().chain(chat).filter_map(|id| blocks.iter().find(|b| b.id == *id).cloned()).collect()
}

/// Move `id` one step up (`-1`) or down (`1`): to the nearest slot that
/// changes anything. Inside the chat, passing a bar changes the depth.
pub fn step(blocks: &[PromptBlock], id: Uuid, dir: isize) -> Option<Vec<PromptBlock>> {
    let moving = blocks.iter().find(|b| b.id == id)?;
    let lay = layout(blocks);
    let slots = slots(blocks, &lay, is_history(moving));
    let current = current_slot(&lay, id)?;
    let mut pos = slots.iter().position(|s| *s == current)?.cast_signed();
    let unchanged = canonical(blocks);
    // Below itself is the same place as above itself.
    if dir > 0 {
        pos += 1;
    }
    loop {
        pos += dir;
        let slot = *slots.get(usize::try_from(pos).ok()?)?;
        if let Some(out) = drop_at(blocks, id, slot)
            && out != unchanged
        {
            return Some(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(n: u128, kind: BlockKind, depth: Option<u32>) -> PromptBlock {
        PromptBlock { id: Uuid::from_u128(n), depth, ..PromptBlock::new(kind) }
    }

    /// main, history, post, plus custom blocks 10 (depth 4), 11 (depth 0), 12 (depth 4).
    fn sample() -> Vec<PromptBlock> {
        vec![
            block(1, BlockKind::MainPrompt, None),
            block(2, BlockKind::ChatHistory, None),
            block(3, BlockKind::PostHistory, None),
            block(10, BlockKind::Custom, Some(4)),
            block(11, BlockKind::Custom, Some(0)),
            block(12, BlockKind::Custom, Some(4)),
        ]
    }

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    fn order(blocks: &[PromptBlock]) -> Vec<(u128, Option<u32>)> {
        blocks.iter().map(|b| (b.id.as_u128(), b.depth)).collect()
    }

    #[test]
    fn layout_groups_by_depth_with_bars() {
        let lay = layout(&sample());
        assert_eq!(lay.top, vec![id(1), id(2), id(3)]);
        assert_eq!(
            lay.chat,
            vec![Row::Earlier, Row::Block(id(10)), Row::Block(id(12)), Row::Messages(4), Row::Block(id(11))]
        );
        assert_eq!(depth_at(&lay.chat, 1), 4);
        assert_eq!(depth_at(&lay.chat, 4), 0);
        // A history block's depth is ignored.
        let mut blocks = sample();
        blocks[1].depth = Some(2);
        assert_eq!(layout(&blocks).top, vec![id(1), id(2), id(3)]);
    }

    #[test]
    fn dropping_sets_depth_from_the_bars_below() {
        let blocks = sample();
        // Main prompt into the chat, just after the bar: no messages below it,
        // so depth 0, first in its group.
        let out = drop_at(&blocks, id(1), Slot::Chat(4)).unwrap();
        assert_eq!(
            order(&out),
            vec![(2, None), (3, None), (10, Some(4)), (12, Some(4)), (1, Some(0)), (11, Some(0))]
        );
        // Just above the bar: last of the depth-4 group.
        let out = drop_at(&blocks, id(11), Slot::Chat(3)).unwrap();
        assert_eq!(order(&out)[3..], [(10, Some(4)), (12, Some(4)), (11, Some(4))]);
        // Slot 0 means the top of the inserted blocks.
        let out = drop_at(&blocks, id(3), Slot::Chat(0)).unwrap();
        assert_eq!(order(&out)[2..], [(3, Some(4)), (10, Some(4)), (12, Some(4)), (11, Some(0))]);
        // Back to the top level, after the history.
        let out = drop_at(&blocks, id(10), Slot::Top(2)).unwrap();
        assert_eq!(order(&out)[..4], [(1, None), (2, None), (10, None), (3, None)]);
        // The history block stays at the top level.
        assert!(drop_at(&blocks, id(2), Slot::Chat(1)).is_none());
        // Dropping in place changes nothing.
        assert_eq!(drop_at(&blocks, id(1), Slot::Top(1)).unwrap(), canonical(&blocks));
        assert_eq!(drop_at(&blocks, id(12), Slot::Chat(2)).unwrap(), canonical(&blocks));
    }

    #[test]
    fn steps_move_through_both_zones() {
        let blocks = sample();
        // Main prompt down: into the chat, at the deepest group.
        let out = step(&blocks, id(1), 1).unwrap();
        assert_eq!(order(&out)[..3], [(2, None), (3, None), (1, Some(4))]);
        // The last chat block up: past the bar, into the depth-4 group.
        let out = step(&blocks, id(11), -1).unwrap();
        assert_eq!(order(&out)[3..], [(10, Some(4)), (12, Some(4)), (11, Some(4))]);
        // ...and down from the end of the chat: out to the top level.
        let out = step(&blocks, id(11), 1).unwrap();
        assert_eq!(order(&out)[..4], [(1, None), (2, None), (11, None), (3, None)]);
        // The history block skips over the chat.
        let out = step(&blocks, id(2), 1).unwrap();
        assert_eq!(order(&out)[..3], [(1, None), (3, None), (2, None)]);
        // Nothing above the first block.
        assert!(step(&blocks, id(1), -1).is_none());
    }
}
