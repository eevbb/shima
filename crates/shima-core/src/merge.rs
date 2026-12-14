//! Three-way merge of JSON documents, for saving an edit made against an
//! older version of something (a preset, a lorebook, a character) that has
//! changed since.
//!
//! Objects merge key by key. Arrays whose items are objects with distinct
//! `id`s (preset blocks, lorebook entries, personas) merge item by item;
//! any other value is replaced whole. Where both sides changed the same
//! value differently, the edit being saved wins and the place is reported.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

/// The result of [`merge3`].
#[derive(Debug, Clone, PartialEq)]
pub struct Merged {
    pub value: Value,
    /// Where both sides changed the same thing (as JSON-pointer-like paths,
    /// e.g. `/blocks/<id>/content`). `mine` was kept there.
    pub conflicts: Vec<String>,
}

/// Merge `mine` (an edit of `base`) with `theirs` (what `base` became
/// meanwhile).
pub fn merge3(base: &Value, mine: &Value, theirs: &Value) -> Merged {
    let mut conflicts = Vec::new();
    let value = merge_at(base, mine, theirs, "", &mut conflicts);
    Merged { value, conflicts }
}

fn merge_at(base: &Value, mine: &Value, theirs: &Value, path: &str, conflicts: &mut Vec<String>) -> Value {
    if mine == theirs || theirs == base {
        return mine.clone();
    }
    if mine == base {
        return theirs.clone();
    }
    match (base, mine, theirs) {
        (Value::Object(b), Value::Object(m), Value::Object(t)) => {
            Value::Object(merge_objects(b, m, t, path, conflicts))
        }
        (Value::Array(b), Value::Array(m), Value::Array(t)) => match (by_id(b), by_id(m), by_id(t)) {
            (Some(bi), Some(mi), Some(ti)) => {
                Value::Array(merge_lists(b, m, t, &bi, &mi, &ti, path, conflicts))
            }
            _ => conflict(mine, path, conflicts),
        },
        _ => conflict(mine, path, conflicts),
    }
}

fn conflict(mine: &Value, path: &str, conflicts: &mut Vec<String>) -> Value {
    conflicts.push(if path.is_empty() { "/".to_owned() } else { path.to_owned() });
    mine.clone()
}

fn merge_objects(
    base: &Map<String, Value>,
    mine: &Map<String, Value>,
    theirs: &Map<String, Value>,
    path: &str,
    conflicts: &mut Vec<String>,
) -> Map<String, Value> {
    // Keys in mine's order, then keys only theirs has.
    let keys = mine.keys().chain(theirs.keys().filter(|k| !mine.contains_key(*k)));
    let mut out = Map::new();
    let mut seen = HashSet::new();
    for key in keys {
        if !seen.insert(key) {
            continue;
        }
        let at = format!("{path}/{key}");
        // A missing key is `null`: removed on one side, changed on the other
        // is then an ordinary conflict.
        let pick = |m: &Map<String, Value>| m.get(key).cloned().unwrap_or(Value::Null);
        let (b, m, t) = (pick(base), pick(mine), pick(theirs));
        let merged = merge_at(&b, &m, &t, &at, conflicts);
        let absent = |side: &Map<String, Value>| !side.contains_key(key);
        // Keep a key out if the merge took a side that doesn't have it.
        let dropped =
            (merged == m && absent(mine) && m.is_null()) || (merged == t && absent(theirs) && t.is_null());
        if !dropped {
            out.insert(key.clone(), merged);
        }
    }
    out
}

/// The items' ids, if every item is an object with an `id` and no two share one.
fn by_id(items: &[Value]) -> Option<HashMap<String, usize>> {
    let mut ids = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        let id = item.as_object()?.get("id")?;
        if id.is_null() || ids.insert(id.to_string(), i).is_some() {
            return None;
        }
    }
    Some(ids)
}

fn id_of(item: &Value) -> String {
    item.get("id").map(Value::to_string).unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn merge_lists(
    base: &[Value],
    mine: &[Value],
    theirs: &[Value],
    base_ids: &HashMap<String, usize>,
    mine_ids: &HashMap<String, usize>,
    theirs_ids: &HashMap<String, usize>,
    path: &str,
    conflicts: &mut Vec<String>,
) -> Vec<Value> {
    let order = |items: &[Value]| items.iter().map(id_of).collect::<Vec<_>>();
    let (base_order, mine_order, theirs_order) = (order(base), order(mine), order(theirs));
    let kept = |ids: &[String], present: &HashMap<String, usize>| {
        ids.iter().filter(|id| present.contains_key(*id)).cloned().collect::<Vec<_>>()
    };
    // Whose order to follow: the side that reordered what both still have.
    let mine_moved = kept(&mine_order, base_ids) != kept(&base_order, mine_ids);
    let lead = if mine_moved { &mine_order } else { &theirs_order };
    let other = if mine_moved { &theirs_order } else { &mine_order };
    let mut ids: Vec<String> = lead.clone();
    // Items only the other side has go after the item they followed there.
    for (i, id) in other.iter().enumerate() {
        if ids.contains(id) {
            continue;
        }
        let after = other[..i].iter().rev().find_map(|prev| ids.iter().position(|x| x == prev));
        ids.insert(after.map_or(0, |p| p + 1), id.clone());
    }

    let mut out = Vec::new();
    for id in ids {
        let at = format!("{path}/{}", id.trim_matches('"'));
        let b = base_ids.get(&id).map(|&i| &base[i]);
        let m = mine_ids.get(&id).map(|&i| &mine[i]);
        let t = theirs_ids.get(&id).map(|&i| &theirs[i]);
        match (b, m, t) {
            (Some(b), Some(m), Some(t)) => out.push(merge_at(b, m, t, &at, conflicts)),
            // Added on one side or both.
            (None, Some(m), Some(t)) => out.push(merge_at(&Value::Null, m, t, &at, conflicts)),
            (None, Some(v), None) | (None, None, Some(v)) => out.push(v.clone()),
            // Deleted on one side: gone, unless the other side changed it.
            (Some(b), Some(m), None) => {
                if m != b {
                    out.push(conflict(m, &at, conflicts));
                }
            }
            (Some(b), None, Some(t)) => {
                if t != b {
                    conflicts.push(at);
                }
            }
            (_, None, None) => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[allow(clippy::needless_pass_by_value)] // reads better with `json!` arguments
    fn merged(base: Value, mine: Value, theirs: Value) -> (Value, Vec<String>) {
        let m = merge3(&base, &mine, &theirs);
        (m.value, m.conflicts)
    }

    #[test]
    fn different_fields_both_kept() {
        let (v, c) = merged(json!({"a": 1, "b": 1}), json!({"a": 2, "b": 1}), json!({"a": 1, "b": 3}));
        assert_eq!(v, json!({"a": 2, "b": 3}));
        assert!(c.is_empty());
    }

    #[test]
    fn same_field_mine_wins_and_is_reported() {
        let (v, c) = merged(json!({"a": "x"}), json!({"a": "mine"}), json!({"a": "theirs"}));
        assert_eq!(v, json!({"a": "mine"}));
        assert_eq!(c, vec!["/a"]);
    }

    #[test]
    fn same_change_is_no_conflict() {
        let (v, c) = merged(json!({"a": 1}), json!({"a": 2}), json!({"a": 2}));
        assert_eq!(v, json!({"a": 2}));
        assert!(c.is_empty());
    }

    #[test]
    fn keys_added_and_removed() {
        let (v, c) = merged(json!({"a": 1, "b": 2}), json!({"a": 1, "b": 2, "new": 5}), json!({"a": 1}));
        assert_eq!(v, json!({"a": 1, "new": 5}));
        assert!(c.is_empty());
    }

    #[test]
    fn lists_by_id_merge_items() {
        let base = json!({"blocks": [{"id": "a", "text": "1"}, {"id": "b", "text": "1"}]});
        let mine = json!({"blocks": [{"id": "a", "text": "mine"}, {"id": "b", "text": "1"}]});
        let theirs = json!({"blocks": [{"id": "a", "text": "1"}, {"id": "b", "text": "theirs"}, {"id": "c", "text": "new"}]});
        let (v, c) = merged(base, mine, theirs);
        assert_eq!(
            v,
            json!({"blocks": [{"id": "a", "text": "mine"}, {"id": "b", "text": "theirs"}, {"id": "c", "text": "new"}]})
        );
        assert!(c.is_empty());
    }

    #[test]
    fn list_order_follows_the_side_that_moved() {
        let item = |id: &str| json!({"id": id});
        let base = json!([item("a"), item("b"), item("c")]);
        let mine = json!([item("c"), item("a"), item("b")]);
        let theirs = json!([item("a"), item("b"), item("d"), item("c")]);
        let (v, _) = merged(base, mine, theirs);
        // Mine moved c to the front, so mine's order leads; d, which theirs
        // added after b, goes after b.
        assert_eq!(v, json!([item("c"), item("a"), item("b"), item("d")]));
    }

    #[test]
    fn deleting_an_item_the_other_side_left_alone() {
        let base = json!([{"id": 1, "t": "x"}, {"id": 2, "t": "y"}]);
        let mine = json!([{"id": 1, "t": "x"}]);
        let theirs = json!([{"id": 1, "t": "changed"}, {"id": 2, "t": "y"}]);
        let (v, c) = merged(base, mine, theirs);
        assert_eq!(v, json!([{"id": 1, "t": "changed"}]));
        assert!(c.is_empty());
    }

    #[test]
    fn deleting_an_item_the_other_side_changed_is_a_conflict() {
        let base = json!([{"id": 1, "t": "x"}]);
        let mine = json!([]);
        let theirs = json!([{"id": 1, "t": "changed"}]);
        let (v, c) = merged(base, mine, theirs);
        assert_eq!(v, json!([]));
        assert_eq!(c, vec!["/1"]);
    }

    #[test]
    fn lists_without_ids_are_whole_values() {
        let (v, c) = merged(json!({"g": ["a"]}), json!({"g": ["a", "b"]}), json!({"g": ["c"]}));
        assert_eq!(v, json!({"g": ["a", "b"]}));
        assert_eq!(c, vec!["/g"]);
    }
}
