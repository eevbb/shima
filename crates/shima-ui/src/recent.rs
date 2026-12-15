//! Lists of personas, presets, connections, lorebooks and keys put what was
//! used last first (the server keeps when: `GET /api/usage`). Lists and the
//! pickers choosing from them sort the same way, with [`Recent::sort`].

use std::cmp::Reverse;

use leptos::prelude::*;
use shima_protocol::usage::{LastUsed, Used};
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::socket::Socket;

/// When things were last used, kept up to date. Get it with [`recent`].
#[derive(Clone, Copy)]
pub struct Recent(RwSignal<LastUsed>);

/// Loads the usage, for every page below (once, when logged in).
pub fn provide() {
    let socket = expect_context::<Socket>();
    let loaded = LocalResource::new(move || {
        socket.version(Resource::Usage);
        api::usage()
    });
    let usage = RwSignal::new(LastUsed::default());
    // What's marked here (see `Recent::touch`) stays until the server has
    // it too.
    Effect::new(move |_| {
        if let Some(Ok(server)) = loaded.get() {
            usage.update(|u| merge(u, &server));
        }
    });
    provide_context(Recent(usage));
}

pub fn recent() -> Recent {
    expect_context()
}

impl Recent {
    /// Sorts `list` of `kind`: `first` (the default, or the one set) at
    /// the top, then the latest used. What was never used keeps the order
    /// it came in (by name, from the server). Tracked.
    pub fn sort<T>(self, list: &mut [T], kind: Used, id: impl Fn(&T) -> Uuid, first: Option<Uuid>) {
        self.0.with(|used| order(used, list, kind, id, first));
    }

    /// Marks `id` as used now, before the server hears of it: something
    /// made here (a persona) goes to the top at once, not when it's saved.
    pub fn touch(self, kind: Used, id: Uuid) {
        let now = crate::util::js_to_ms(js_sys::Date::now());
        self.0.update(|u| {
            u.of_mut(kind).insert(id, now);
        });
    }
}

/// `server`'s times into `mine`, the later of each.
fn merge(mine: &mut LastUsed, server: &LastUsed) {
    for kind in [Used::Persona, Used::Preset, Used::Connection, Used::Lorebook, Used::Key] {
        for (id, at) in server.of(kind) {
            let t = mine.of_mut(kind).entry(*id).or_insert(0);
            *t = (*t).max(*at);
        }
    }
}

fn order<T>(used: &LastUsed, list: &mut [T], kind: Used, id: impl Fn(&T) -> Uuid, first: Option<Uuid>) {
    list.sort_by_key(|t| {
        let i = id(t);
        (Some(i) != first, Reverse(used.at(kind, i)))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_first_then_latest() {
        let id = Uuid::from_u128;
        let mut used = LastUsed::default();
        used.presets.insert(id(2), 50);
        used.presets.insert(id(3), 90);
        let mut list = vec![id(1), id(2), id(3), id(4), id(5)];
        order(&used, &mut list, Used::Preset, |u| *u, Some(id(5)));
        assert_eq!(list, vec![id(5), id(3), id(2), id(1), id(4)]);
        let mut list = vec![id(1), id(2)];
        order(&used, &mut list, Used::Connection, |u| *u, None);
        assert_eq!(list, vec![id(1), id(2)], "other kinds' use doesn't count");
    }
}
