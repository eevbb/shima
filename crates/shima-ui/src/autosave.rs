//! Editors save as you go: there is no Save button.
//!
//! An editor hands its state to an [`Autosave`], which saves it a moment
//! after the last change, and at once when the editor closes. A reply is
//! never written from settings that haven't been saved: commands that
//! generate wait for [`Saves::flush_all`] first, and don't run if a save
//! failed.
//!
//! Saves say which version they were edited from. If the thing changed
//! elsewhere meanwhile (another tab, another device), the edit is merged
//! into the new version (`shima_core::merge`) and saved again; changes made
//! elsewhere also show up in an open editor as they happen.
//!
//! Each editor keeps a checkpoint, set when it opens and whenever you ask:
//! "Revert" goes back to it. Changes made elsewhere go into the checkpoint
//! too, so Revert only undoes your own.

use std::cell::RefCell;
use std::rc::Rc;

use futures::future::{FutureExt, LocalBoxFuture, Shared};
use gloo_timers::callback::Timeout;
use leptos::prelude::*;
use leptos::task::spawn_local;
use send_wrapper::SendWrapper;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use shima_core::merge::merge3;
use shima_protocol::ws::Resource;

use wasm_bindgen::JsCast;

use crate::api::{SaveError, Versioned};
use crate::socket::Socket;
use crate::ui::{Ic, Icon};

/// How long after the last change a save starts.
const DELAY_MS: u32 = 600;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveState {
    Saved,
    /// Changed; the save starts in a moment.
    Waiting,
    Saving,
    Failed(String),
}

type Saved = (Value, Option<String>);

enum Fail {
    Conflict(Saved),
    Failed(String),
}

/// A save of an editor's state, edited from a version.
pub type SaveFuture<T> = LocalBoxFuture<'static, Result<Versioned<T>, SaveError<T>>>;
type Entry = (u64, Rc<RefCell<Core>>, Shown);

type SaveFn = Rc<dyn Fn(Value, Option<String>) -> LocalBoxFuture<'static, Result<Saved, Fail>>>;
/// Called with the old base and the new.
type RebaseFn = Rc<dyn Fn(&Value, &Value)>;
type LoadFn = Rc<dyn Fn() -> LocalBoxFuture<'static, Result<Saved, String>>>;
type Running = Shared<LocalBoxFuture<'static, Result<(), String>>>;

/// What an editor gives its [`Autosave`].
pub struct Spec<T> {
    /// What is being edited, for messages: "the preset".
    pub label: String,
    /// Changes to this on the server are merged into the editor. For
    /// something that isn't one, see [`Autosave::follow`].
    pub resource: Option<Resource>,
    /// The version the editor's state was loaded at.
    pub version: Option<String>,
    /// The editor's state (a tracked read).
    pub read: Box<dyn Fn() -> T>,
    /// Replace the editor's state (with a merge, or on Revert).
    pub write: Box<dyn Fn(T)>,
    pub save: Box<dyn Fn(T, Option<String>) -> SaveFuture<T>>,
    pub load: Box<dyn Fn() -> LocalBoxFuture<'static, Result<Versioned<T>, String>>>,
}

/// One editor's saving, kept apart from the editor's reactive state so a
/// save can finish after the editor closes.
struct Core {
    label: String,
    write: Rc<dyn Fn(Value)>,
    save: SaveFn,
    load: LoadFn,
    /// Takes a change made elsewhere (from the old base to the new) into
    /// the checkpoint.
    rebase: RebaseFn,
    /// The editor's state as last seen.
    latest: Value,
    /// The last state the server took from us, or loaded with no edits.
    sent: Value,
    /// The server's version of it (it may tidy what it's sent).
    base: Value,
    version: Option<String>,
    timer: Option<Timeout>,
    running: Option<Running>,
    /// A change elsewhere arrived during a save: look again after it.
    stale: bool,
    /// The editor has closed: once saved, this is forgotten.
    closed: bool,
}

/// The signals an [`Autosave`] shows; set with `try_set`, as they go when
/// the editor closes but a save may still be finishing.
#[derive(Clone, Copy)]
struct Shown {
    state: RwSignal<SaveState>,
    notice: RwSignal<Option<String>>,
}

#[derive(Debug, Clone, PartialEq)]
struct Checkpoint {
    value: Value,
    at: String,
    /// Set when the editor opened (not by the Checkpoint button).
    opened: bool,
}

/// An editor's saving: see the module docs. Create it in the editor's
/// component; show it with [`AutosaveBar`].
#[derive(Clone, Copy)]
pub struct Autosave {
    core: StoredValue<Rc<RefCell<Core>>, LocalStorage>,
    shown: Shown,
    /// The editor's state, for Revert and the change summary.
    current: RwSignal<Value>,
    checkpoint: RwSignal<Checkpoint>,
}

fn to_value<T: Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or(Value::Null)
}

fn clock_time() -> String {
    let d = js_sys::Date::new_0();
    format!("{:02}:{:02}", d.get_hours(), d.get_minutes())
}

impl Autosave {
    pub fn new<T: Clone + Serialize + DeserializeOwned + 'static>(spec: Spec<T>) -> Self {
        let Spec { label, resource, version, read, write, save, load } = spec;
        let read = Rc::new(read);
        let first = to_value(&untrack(|| read()));
        let write = Rc::new(move |v: Value| {
            if let Ok(t) = serde_json::from_value(v) {
                write(t);
            }
        });
        let save: SaveFn =
            Rc::new(move |v: Value, version: Option<String>| match serde_json::from_value::<T>(v) {
                Ok(t) => save(t, version)
                    .map(|r| match r {
                        Ok(saved) => Ok((to_value(&saved.value), saved.version)),
                        Err(SaveError::Conflict(now)) => {
                            Err(Fail::Conflict((to_value(&now.value), now.version)))
                        }
                        Err(SaveError::Failed(e)) => Err(Fail::Failed(e)),
                    })
                    .boxed_local(),
                Err(e) => std::future::ready(Err(Fail::Failed(e.to_string()))).boxed_local(),
            });
        let load: LoadFn =
            Rc::new(move || load().map(|r| r.map(|now| (to_value(&now.value), now.version))).boxed_local());
        let checkpoint = RwSignal::new(Checkpoint { value: first.clone(), at: clock_time(), opened: true });
        let rebase = Rc::new(move |base: &Value, theirs: &Value| {
            checkpoint.try_update(|c| c.value = merge3(base, &c.value, theirs).value);
        });
        let core = Rc::new(RefCell::new(Core {
            label,
            write,
            save,
            load,
            rebase,
            latest: first.clone(),
            sent: first.clone(),
            base: first.clone(),
            version,
            timer: None,
            running: None,
            stale: false,
            closed: false,
        }));
        let auto = Self {
            core: StoredValue::new_local(core.clone()),
            shown: Shown { state: RwSignal::new(SaveState::Saved), notice: RwSignal::new(None) },
            current: RwSignal::new(first),
            checkpoint,
        };

        let socket = expect_context::<Socket>();
        let saves = socket.saves;
        let id = saves.add(core.clone(), auto.shown);
        let shown = auto.shown;

        // The browser runs this on one thread: the wrappers only tell the
        // reactive system so.
        let read = SendWrapper::new(read);
        // Each change: note it, and save in a moment.
        let watched = SendWrapper::new(core.clone());
        Effect::new(move |_| {
            let value = to_value(&read());
            auto.current.set(value.clone());
            let changed = {
                let mut c = watched.borrow_mut();
                c.latest = value;
                c.latest != c.sent
            };
            if changed {
                schedule(&watched, shown);
            }
        });
        if let Some(resource) = resource {
            auto.follow(move || {
                socket.version(resource);
            });
        }
        // Closing the editor saves what's left, then forgets it.
        let core = SendWrapper::new(core);
        on_cleanup(move || {
            let core = core.take();
            let pending = {
                let mut c = core.borrow_mut();
                c.closed = true;
                c.timer.take().is_some() || c.latest != c.sent
            };
            if pending {
                // If this fails, the next reply tries again (see `flush_all`).
                spawn_local(async move {
                    if run(core, shown).await.is_ok() {
                        saves.remove(id);
                    }
                });
            } else {
                saves.remove(id);
            }
        });
        auto
    }

    /// Merge in changes made elsewhere whenever what `changed` reads
    /// (tracked) changes.
    pub fn follow(self, changed: impl Fn() + 'static) {
        let core = SendWrapper::new(self.core.get_value());
        let changed = SendWrapper::new(changed);
        Effect::new(move |seen: Option<()>| {
            changed();
            if seen.is_some() {
                spawn_local(refresh((*core).clone()));
            }
        });
    }

    pub fn state(self) -> Signal<SaveState> {
        self.shown.state.into()
    }

    /// Save now (a retry, after a failure).
    pub fn save_now(self) {
        let core = self.core.get_value();
        let shown = self.shown;
        core.borrow_mut().timer = None;
        spawn_local(async move {
            let _ = run(core, shown).await;
        });
    }

    /// Go back to the checkpoint.
    pub fn revert(self) {
        let value = self.checkpoint.with_untracked(|c| c.value.clone());
        let write = self.core.get_value().borrow().write.clone();
        write(value);
    }

    /// Make the current state the one Revert goes back to.
    pub fn set_checkpoint(self) {
        let value = self.current.get_untracked();
        self.checkpoint.set(Checkpoint { value, at: clock_time(), opened: false });
    }

    /// What changed since the checkpoint ("blocks (2), name"), or `None`.
    fn changes(self) -> Option<String> {
        let now = self.current.get();
        self.checkpoint.with(|c| (c.value != now).then(|| describe_changes(&c.value, &now)))
    }
}

/// Save `DELAY_MS` after now, replacing an earlier wait.
fn schedule(core: &Rc<RefCell<Core>>, shown: Shown) {
    let _ = shown.state.try_set(SaveState::Waiting);
    let later = core.clone();
    let timer = Timeout::new(DELAY_MS, move || {
        later.borrow_mut().timer = None;
        spawn_local(async move {
            let _ = run(later, shown).await;
        });
    });
    core.borrow_mut().timer = Some(timer);
}

/// Save until the server has the latest state, one save at a time.
async fn run(core: Rc<RefCell<Core>>, shown: Shown) -> Result<(), String> {
    loop {
        let running = core.borrow().running.clone();
        match running {
            Some(other) => {
                let _ = other.await;
            }
            None => break,
        }
    }
    let attempt = save_latest(core.clone(), shown).boxed_local().shared();
    core.borrow_mut().running = Some(attempt.clone());
    let result = attempt.await;
    let stale = {
        let mut c = core.borrow_mut();
        c.running = None;
        std::mem::take(&mut c.stale)
    };
    if stale {
        spawn_local(refresh(core));
    }
    result
}

async fn save_latest(core: Rc<RefCell<Core>>, shown: Shown) -> Result<(), String> {
    loop {
        let (latest, version, save) = {
            let c = core.borrow();
            if c.latest == c.sent {
                let _ = shown.state.try_set(SaveState::Saved);
                return Ok(());
            }
            (c.latest.clone(), c.version.clone(), c.save.clone())
        };
        let _ = shown.state.try_set(SaveState::Saving);
        match save(latest.clone(), version).await {
            Ok((value, version)) => {
                let mut c = core.borrow_mut();
                c.base = value;
                c.version = version;
                c.sent = latest;
                // Changes made during the save have their own wait.
                if c.timer.is_some() {
                    return Ok(());
                }
            }
            Err(Fail::Conflict((theirs, version))) => {
                let (merged, conflicts, write) = {
                    let mut c = core.borrow_mut();
                    let merged = merge3(&c.base, &c.latest, &theirs);
                    (c.rebase)(&c.base, &theirs);
                    c.base = theirs;
                    c.version = version;
                    let changed = merged.value != c.latest;
                    if changed {
                        c.latest = merged.value.clone();
                    }
                    (changed.then_some(merged.value), merged.conflicts, c.write.clone())
                };
                if let Some(value) = merged {
                    write(value);
                }
                if !conflicts.is_empty() {
                    let _ = shown.notice.try_set(Some(conflict_notice(&conflicts)));
                }
            }
            Err(Fail::Failed(e)) => {
                let _ = shown.state.try_set(SaveState::Failed(e.clone()));
                return Err(e);
            }
        }
    }
}

/// Merge in what changed elsewhere.
async fn refresh(core: Rc<RefCell<Core>>) {
    let load = {
        let mut c = core.borrow_mut();
        if c.running.is_some() || c.timer.is_some() {
            c.stale = true;
            return;
        }
        c.load.clone()
    };
    let Ok((theirs, version)) = load().await else { return };
    let (merged, write) = {
        let mut c = core.borrow_mut();
        if c.running.is_some() || c.timer.is_some() {
            c.stale = true;
            return;
        }
        if version.is_some() && version == c.version {
            return;
        }
        let clean = c.latest == c.sent;
        let merged = merge3(&c.base, &c.latest, &theirs);
        (c.rebase)(&c.base, &theirs);
        c.base = theirs;
        c.version = version;
        if clean {
            c.sent = merged.value.clone();
        }
        let changed = merged.value != c.latest;
        if changed {
            c.latest = merged.value.clone();
        }
        (changed.then_some(merged.value), c.write.clone())
    };
    if let Some(value) = merged {
        write(value);
    }
}

fn conflict_notice(paths: &[String]) -> String {
    let what: Vec<_> =
        paths.iter().map(|p| humanize(p.trim_start_matches('/').split('/').next().unwrap_or(""))).collect();
    format!("{} also changed elsewhere; your version was kept.", join_unique(&what))
}

fn humanize(key: &str) -> String {
    if key.is_empty() { "Everything".to_owned() } else { key.replace('_', " ") }
}

fn join_unique(items: &[String]) -> String {
    let mut seen = Vec::new();
    for item in items {
        if !seen.contains(item) {
            seen.push(item.clone());
        }
    }
    let mut out = seen.join(", ");
    if let Some(first) = out.get(..1) {
        out = first.to_uppercase() + &out[1..];
    }
    out
}

/// "blocks (2), name": the top-level fields that differ, with how many
/// items changed in lists of things.
fn describe_changes(old: &Value, new: &Value) -> String {
    let (Value::Object(a), Value::Object(b)) = (old, new) else { return "everything".to_owned() };
    let mut out = Vec::new();
    for key in a.keys().chain(b.keys().filter(|k| !a.contains_key(*k))) {
        let (x, y) = (a.get(key), b.get(key));
        if x == y {
            continue;
        }
        let name = humanize(key);
        match (x, y) {
            (Some(Value::Array(x)), Some(Value::Array(y)))
                if x.iter().chain(y).all(|i| i.get("id").is_some()) =>
            {
                let id = |i: &Value| i.get("id").cloned();
                let changed = y.iter().filter(|i| !x.contains(i)).count()
                    + x.iter().filter(|i| !y.iter().any(|j| id(j) == id(i))).count();
                if changed == 0 {
                    out.push(format!("{name} (order)"));
                } else {
                    out.push(format!("{name} ({changed})"));
                }
            }
            _ => out.push(name),
        }
    }
    out.join(", ")
}

/// Every open editor's saving, so a reply can wait for them.
#[derive(Clone, Copy)]
pub struct Saves {
    list: StoredValue<Vec<Entry>, LocalStorage>,
    next: StoredValue<u64>,
    /// Waiting for saves before running a command.
    pub flushing: RwSignal<bool>,
}

impl Saves {
    pub fn new() -> Self {
        Self {
            list: StoredValue::new_local(Vec::new()),
            next: StoredValue::new(0),
            flushing: RwSignal::new(false),
        }
    }

    fn add(self, core: Rc<RefCell<Core>>, shown: Shown) -> u64 {
        let id = self.next.get_value();
        self.next.set_value(id + 1);
        self.list.update_value(|l| l.push((id, core, shown)));
        id
    }

    fn remove(self, id: u64) {
        let _ = self.list.try_update_value(|l| l.retain(|(i, ..)| *i != id));
    }

    /// Whether every change is saved (none waiting or being sent).
    pub fn all_saved(self) -> bool {
        self.list.with_value(|all| {
            all.iter().all(|(_, c, _)| {
                let c = c.borrow();
                c.latest == c.sent && c.running.is_none() && c.timer.is_none()
            })
        })
    }

    /// Save everything that has changed, now. `Err` names what couldn't be.
    pub async fn flush_all(self) -> Result<(), String> {
        if self.all_saved() {
            return Ok(());
        }
        let all = self.list.get_value();
        self.flushing.set(true);
        let mut failed = Vec::new();
        for (id, core, shown) in all {
            core.borrow_mut().timer = None;
            let (label, closed) = {
                let c = core.borrow();
                (c.label.clone(), c.closed)
            };
            let result = run(core, shown).await;
            if let Err(e) = &result {
                // An open editor shows the failure and can retry; a closed
                // one can't, so its change is given up after saying so.
                if closed {
                    failed.push(format!("Couldn't save {label}: {e}. That change was not kept."));
                } else {
                    failed.push(format!("Couldn't save {label}: {e}."));
                }
            }
            if closed {
                self.remove(id);
            }
        }
        let _ = self.flushing.try_set(false);
        if failed.is_empty() { Ok(()) } else { Err(failed.join(" ")) }
    }
}

/// An `on:click` for a download link (`<a href download>`): changes being
/// saved are saved first, so the file has them.
pub fn download_saved() -> impl Fn(leptos::ev::MouseEvent) + Copy + 'static {
    let saves = expect_context::<crate::socket::Socket>().saves;
    let download = downloader();
    move |ev| {
        if saves.all_saved() {
            return;
        }
        let Some(link) = ev.current_target().and_then(|t| t.dyn_into::<web_sys::HtmlAnchorElement>().ok())
        else {
            return;
        };
        ev.prevent_default();
        download(link.href());
    }
}

/// Downloads the file at a URL, as a download link would, changes being
/// saved saved first, so the file has them.
pub fn downloader() -> impl Fn(String) + Copy + Send + Sync + 'static {
    let saves = expect_context::<crate::socket::Socket>().saves;
    move |href| {
        let get = move || {
            if let Ok(a) = document().create_element("a") {
                let a: web_sys::HtmlAnchorElement = a.unchecked_into();
                a.set_href(&href);
                a.set_download("");
                a.click();
            }
        };
        if saves.all_saved() {
            get();
            return;
        }
        leptos::task::spawn_local(async move {
            match saves.flush_all().await {
                Ok(()) => get(),
                Err(e) => crate::dialog::notify(format!("{e} The file wasn't downloaded.")),
            }
        });
    }
}

/// Saving status, Revert and Checkpoint, for an editor's header.
#[component]
pub fn AutosaveBar(auto: Autosave) -> impl IntoView {
    let status = move || match auto.state().get() {
        SaveState::Saved => view! { <span class="muted small">"Saved"</span> }.into_any(),
        SaveState::Waiting | SaveState::Saving => {
            view! { <span class="muted small">"Saving…"</span> }.into_any()
        }
        SaveState::Failed(e) => view! {
            <span class="error small" title=e.clone()>{format!("Couldn't save: {e}")}</span>
            <button class="secondary small" on:click=move |_| auto.save_now()>"Retry"</button>
        }
        .into_any(),
    };
    let changes = Memo::new(move |_| auto.changes());
    let title = move || {
        let since = auto.checkpoint.with(|c| {
            if c.opened { format!("when opened ({})", c.at) } else { format!("the checkpoint ({})", c.at) }
        });
        match changes.get() {
            Some(c) => format!("Back to {since}, undoing: {c}"),
            None => format!("Nothing changed since {since}"),
        }
    };
    view! {
        <div class="autosave">
            <button class="secondary small" title=title disabled=move || changes.get().is_none() on:click=move |_| auto.revert()>
                "Revert changes"
            </button>
            <button
                class="secondary small"
                title="Revert changes will come back to how things are now"
                disabled=move || changes.get().is_none()
                on:click=move |_| auto.set_checkpoint()
            >
                "Checkpoint"
            </button>
            <span class="autosave-state" role="status">{status}</span>
            {move || auto.shown.notice.get().map(|n| view! {
                <span class="notice small">
                    {n}
                    <button class="icon" title="Dismiss" on:click=move |_| auto.shown.notice.set(None)><Icon icon=Ic::Close /></button>
                </span>
            })}
        </div>
    }
}
