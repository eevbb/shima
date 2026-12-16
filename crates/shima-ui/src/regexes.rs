//! Regex scripts: the library, the editor (with a box to try a script on),
//! and the picker that uses scripts everywhere, with a preset or with a
//! character.

use futures::FutureExt;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;
use shima_core::macros::MapEnv;
use shima_core::rewrite::{self, Purpose};
use shima_protocol::regexes::{Affects, RegexMode, RegexScript, RegexUse};
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api;
use crate::autosave::{Autosave, AutosaveBar, Spec, download_saved};
use crate::dialog::{Yes, confirm, notify};
use crate::panel::links;
use crate::recent::recent;
use crate::socket::Socket;
use crate::ui::{
    Actions, Field, FieldLabel, Ic, Icon, Lead, ListInput, NumberField, PageHeader, Pick, SearchList, num,
};
use crate::util::chosen_file;

/// What a script does, in a few words.
pub fn summary(s: &RegexScript) -> String {
    let what = match s.mode {
        RegexMode::Ephemeral { display: true, prompt: true } => "Shown and sent changed",
        RegexMode::Ephemeral { display: true, prompt: false } => "Shown changed",
        RegexMode::Ephemeral { display: false, prompt: true } => "Sent changed",
        RegexMode::Ephemeral { display: false, prompt: false } => "Does nothing yet",
        RegexMode::Overwrite { .. } => "Rewrites messages",
    };
    let whose = match s.affects {
        Affects::Both => "everyone's messages",
        Affects::User => "your messages",
        Affects::Character => "the character's messages",
    };
    format!("{what} · {whose}")
}

/// Macro values for trying scripts out and for showing chats without a
/// character or persona.
pub fn sample_env(char_name: &str, user_name: &str) -> MapEnv {
    MapEnv::new(0).with("char", char_name).with("user", user_name)
}

#[component]
pub fn RegexesPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let scripts = LocalResource::new(move || {
        socket.version(Resource::Regexes);
        api::list_regexes()
    });
    let error = RwSignal::new(None::<String>);
    let links = links();
    let recent = recent();

    let create = move |_| {
        let script = RegexScript::new("New regex");
        spawn_local(async move {
            match api::create_regex(&script).await {
                Ok(s) => links.go(&format!("/regexes/{}", s.id)),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let import = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            match api::import_regexes(&file).await {
                Ok(made) if made.len() == 1 => links.go(&format!("/regexes/{}", made[0].id)),
                Ok(made) => notify(format!("Imported {} regexes.", made.len())),
                Err(e) => error.set(Some(format!("Couldn't import {}: {e}", file.name()))),
            }
        });
    };

    view! {
        <div class="stack narrow">
            <PageHeader>
                <h1>"Regexes"</h1>
                <Actions slot>
                    <label class="button secondary" title="Import regexes: SillyTavern's, or exported from shima">
                        "Import"
                        <input type="file" accept=".json,application/json" hidden on:change=import />
                    </label>
                    <button on:click=create>"New regex"</button>
                </Actions>
            </PageHeader>
            <p class="muted small">
                "Find-and-replace rules for chat messages. Use them in every chat (Settings), with a preset, or \
                 with a character."
            </p>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || scripts.get().map(|r| match r {
                    Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    Ok(list) if list.is_empty() => view! { <p class="muted center">"No regexes yet."</p> }.into_any(),
                    Ok(mut list) => {
                        recent.sort(&mut list, Used::Regex, |s| s.id, None);
                        view! {
                            <ul class="list card flush">
                                {list.into_iter().map(|s| {
                                    let id = s.id;
                                    let delete = move |_| {
                                        confirm("Delete this regex? This can't be reverted.", Yes::Danger("Delete"), move || {
                                            spawn_local(async move {
                                                if let Err(e) = api::delete_regex(id).await {
                                                    error.set(Some(e));
                                                }
                                            });
                                        });
                                    };
                                    view! {
                                        <li>
                                            <div class="list-item">
                                                <a class="grow" href=links.to(&format!("/regexes/{id}"))>
                                                    <strong class="clamp">{s.name.clone()}</strong>
                                                    <span class="muted small clamp">{summary(&s)}</span>
                                                </a>
                                                <a class="icon" title="Export (SillyTavern format)" href=api::regex_export_url(id) download on:click=download_saved()>
                                                    <Icon icon=Ic::Download />
                                                </a>
                                                <button class="icon" title="Delete" on:click=delete><Icon icon=Ic::Trash /></button>
                                            </div>
                                        </li>
                                    }
                                }).collect_view()}
                            </ul>
                            <p class="small">
                                <a href=api::REGEXES_EXPORT_URL download>"Export all"</a>
                                <span class="muted">" (SillyTavern format)"</span>
                            </p>
                        }.into_any()
                    }
                })}
            </Transition>
        </div>
    }
}

#[component]
pub fn RegexPage() -> impl IntoView {
    let params = use_params_map();
    let id = Memo::new(move |_| params.read().get("id").and_then(|s| Uuid::parse_str(&s).ok()));
    move || match id.get() {
        Some(id) => {
            // Loaded once: the editor keeps its own copy, saved as it changes.
            let script = LocalResource::new(move || api::regex(id));
            view! {
                <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                    {move || script.get().map(|r| match r {
                        Ok(s) => view! { <RegexEditor initial=s.value version=s.version /> }.into_any(),
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    })}
                </Transition>
            }
            .into_any()
        }
        None => view! { <p class="muted center">"No such regex."</p> }.into_any(),
    }
}

const INFO_PATTERN: &str = "A regular expression. You can paste one written as /pattern/flags, as \
SillyTavern and JavaScript write them: the flags are ticked for you.";
const INFO_REPLACEMENT: &str = "What each match is replaced with. $1, $2… insert what the pattern's groups \
matched, $<name> a named group, and {{match}} the whole match. Macros such as {{char}} and {{user}} are \
filled in. Leave it empty to delete what matches.";
const INFO_TRIM: &str = "Removed from what matched before it's put into the replacement.";
const INFO_MACROS: &str = "{{char}}, {{user}} and other macros in the pattern are filled in, and match their \
values exactly as written.";
const INFO_DEPTH: &str = "Counted from the end of the chat: 0 is the latest message, 1 the one before it. \
Empty means no limit.";
const INFO_EPHEMERAL: &str = "The messages stay as they were written; only the copy shown or sent is changed. \
Untick both and nothing changes.";
const INFO_OVERWRITE: &str = "The message is changed for good as it's added to the chat: a reply when it's \
done, your message when you send it.";

#[component]
fn RegexEditor(initial: RegexScript, version: Option<String>) -> impl IntoView {
    let id = initial.id;
    let script = RwSignal::new(initial);
    let auto = Autosave::new(Spec {
        label: "the regex".into(),
        resource: Resource::Regexes,
        version,
        read: Box::new(move || script.get()),
        write: Box::new(move |s| {
            let _ = script.try_set(s);
        }),
        save: Box::new(move |s, version| {
            async move { api::update_regex(id, &s, version.as_deref()).await }.boxed_local()
        }),
        load: Box::new(move || api::regex(id).boxed_local()),
    });
    let edit = move |f: &dyn Fn(&mut RegexScript)| script.update(|s| f(s));
    let get = move |f: fn(&RegexScript) -> bool| move || script.with(f);
    let flag = move |text: &'static str, get: fn(&RegexScript) -> bool, set: fn(&mut RegexScript, bool)| {
        view! {
            <label class="inline">
                <input type="checkbox" prop:checked=move || script.with(get) on:change=move |ev| {
                    let on = event_target_checked(&ev);
                    edit(&|s| set(s, on));
                } />
                {text}
            </label>
        }
    };
    let compiled =
        Memo::new(move |_| script.with(|s| rewrite::compile(s, &mut sample_env("Character", "You")).err()));

    let is_overwrite = get(|s| matches!(s.mode, RegexMode::Overwrite { .. }));
    let set_mode = move |overwrite: bool| {
        edit(&|s| {
            s.mode = match (overwrite, s.mode) {
                (true, RegexMode::Ephemeral { .. }) => RegexMode::Overwrite { on_edit: false },
                (false, RegexMode::Overwrite { .. }) => RegexMode::default(),
                (_, mode) => mode,
            };
        });
    };
    let ephemeral = move |text: &'static str, which: bool| {
        let checked = move || {
            script.with(|s| match s.mode {
                RegexMode::Ephemeral { display, prompt } => {
                    if which {
                        prompt
                    } else {
                        display
                    }
                }
                RegexMode::Overwrite { .. } => false,
            })
        };
        view! {
            <label class="inline">
                <input type="checkbox" prop:checked=checked on:change=move |ev| {
                    let on = event_target_checked(&ev);
                    edit(&|s| if let RegexMode::Ephemeral { display, prompt } = &mut s.mode {
                        if which { *prompt = on } else { *display = on }
                    });
                } />
                {text}
            </label>
        }
    };
    let depth = move |get: fn(&RegexScript) -> Option<u32>, set: fn(&mut RegexScript, Option<u32>)| {
        view! {
            <NumberField
                value=Signal::derive(move || script.with(get))
                format=num::show_opt
                parse=num::opt
                placeholder="any"
                on_change=move |v| edit(&|s| set(s, v))
            />
        }
    };

    view! {
        <div class="stack narrow">
            <PageHeader back="/regexes">
                <input
                    class="grow title-input"
                    aria-label="Regex name"
                    prop:value=move || script.with(|s| s.name.clone())
                    on:input=move |ev| {
                        let name = event_target_value(&ev);
                        edit(&|s| s.name.clone_from(&name));
                    }
                />
                <Actions slot>
                    <a class="icon" title="Export (SillyTavern format)" href=api::regex_export_url(id) download on:click=download_saved()>
                        <Icon icon=Ic::Download />
                    </a>
                    <AutosaveBar auto />
                </Actions>
            </PageHeader>

            <section class="card stack">
                <h2>"Find"</h2>
                <Field label="Pattern" info=INFO_PATTERN>
                    <input
                        class="mono"
                        spellcheck="false"
                        placeholder="e.g. \\*(.+?)\\*"
                        prop:value=move || script.with(|s| s.pattern.clone())
                        on:input=move |ev| {
                            let text = event_target_value(&ev);
                            edit(&|s| match rewrite::split_slashed(&text) {
                                Some((pattern, flags)) => {
                                    s.pattern = pattern;
                                    s.flags.all = flags.contains('g');
                                    s.flags.ignore_case = flags.contains('i');
                                    s.flags.multiline = flags.contains('m');
                                    s.flags.dot_all = flags.contains('s');
                                }
                                None => s.pattern.clone_from(&text),
                            });
                        }
                    />
                </Field>
                {move || compiled.get().filter(|_| script.with(|s| !s.pattern.is_empty())).map(|e| view! {
                    <p class="error small regex-error">{e}</p>
                })}
                <div class="row wrap">
                    {flag("Every match", |s| s.flags.all, |s, on| s.flags.all = on)}
                    {flag("Ignore case", |s| s.flags.ignore_case, |s, on| s.flags.ignore_case = on)}
                    {flag("^ and $ at each line", |s| s.flags.multiline, |s, on| s.flags.multiline = on)}
                    {flag(". matches line breaks", |s| s.flags.dot_all, |s, on| s.flags.dot_all = on)}
                </div>
                <label class="inline">
                    <input type="checkbox" prop:checked=get(|s| s.macros_in_pattern) on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        edit(&|s| s.macros_in_pattern = on);
                    } />
                    <FieldLabel text="Fill in macros in the pattern" info=INFO_MACROS />
                </label>
            </section>

            <section class="card stack">
                <h2>"Replace with"</h2>
                <Field label="Replacement" info=INFO_REPLACEMENT>
                    <textarea class="mono" rows=3 spellcheck="false" placeholder="Empty: delete what matches"
                        prop:value=move || script.with(|s| s.replacement.clone())
                        on:input=move |ev| {
                            let text = event_target_value(&ev);
                            edit(&|s| s.replacement.clone_from(&text));
                        }
                    ></textarea>
                </Field>
                <Field label="Remove from matches" info=INFO_TRIM group=true>
                    <ListInput
                        items=Signal::derive(move || script.with(|s| s.trim.clone()))
                        on_change={move |trim: Vec<String>| edit(&|s| s.trim.clone_from(&trim))}
                        noun="text to remove"
                    />
                </Field>
            </section>

            <section class="card stack">
                <h2>"Where"</h2>
                <div class="fields">
                    <Field label="Messages">
                        <select on:change=move |ev| {
                            let i: usize = event_target_value(&ev).parse().unwrap_or(0);
                            let a = Affects::ALL.get(i).copied().unwrap_or_default();
                            edit(&|s| s.affects = a);
                        }>
                            {Affects::ALL.iter().enumerate().map(|(i, a)| {
                                let a = *a;
                                view! { <option value=i.to_string() selected=move || script.with(|s| s.affects == a)>{a.label()}</option> }
                            }).collect_view()}
                        </select>
                    </Field>
                </div>
                <div class="regex-modes stack tight" role="radiogroup" aria-label="What it changes">
                    <label class="inline">
                        <input type="radio" name="regex-mode" prop:checked=move || !is_overwrite() on:change=move |_| set_mode(false) />
                        <FieldLabel text="Change a copy, keep the message as written" info=INFO_EPHEMERAL />
                    </label>
                    <Show when=move || !is_overwrite()>
                        <div class="regex-sub stack tight">
                            {ephemeral("What you see in the chat", false)}
                            {ephemeral("What the model is sent", true)}
                            <Show when=move || script.with(|s| s.mode.is_idle())>
                                <p class="warn-text small">"With neither ticked, this regex changes nothing."</p>
                            </Show>
                        </div>
                    </Show>
                    <label class="inline">
                        <input type="radio" name="regex-mode" prop:checked=is_overwrite on:change=move |_| set_mode(true) />
                        <FieldLabel text="Rewrite the message itself, for good" info=INFO_OVERWRITE />
                    </label>
                    <Show when=is_overwrite>
                        <div class="regex-sub stack tight">
                            <label class="inline">
                                <input
                                    type="checkbox"
                                    prop:checked=move || script.with(|s| matches!(s.mode, RegexMode::Overwrite { on_edit: true }))
                                    on:change=move |ev| {
                                        let on = event_target_checked(&ev);
                                        edit(&|s| s.mode = RegexMode::Overwrite { on_edit: on });
                                    }
                                />
                                "Also when a message is edited"
                            </label>
                        </div>
                    </Show>
                </div>
                <div class="fields">
                    <Field label="From depth" info=INFO_DEPTH>
                        {depth(|s| s.min_depth, |s, v| s.min_depth = v)}
                    </Field>
                    <Field label="To depth" info=INFO_DEPTH>
                        {depth(|s| s.max_depth, |s, v| s.max_depth = v)}
                    </Field>
                </div>
            </section>

            <TryIt script />
        </div>
    }
}

/// A box to try the script on, whatever it's set to change.
#[component]
fn TryIt(script: RwSignal<RegexScript>) -> impl IntoView {
    let sample = RwSignal::new(String::new());
    let result = Memo::new(move |_| {
        let text = sample.get();
        script.with(|s| {
            let mut env = sample_env("Character", "You");
            let regex = rewrite::compile(s, &mut env).ok()?;
            Some(rewrite::run(s, &regex, &text, &mut env, Purpose::Prompt))
        })
    });
    view! {
        <section class="card stack">
            <h2>"Try it"</h2>
            <Field label="Text">
                <textarea rows=3 placeholder="Type or paste a message" prop:value=sample
                    on:input=move |ev| sample.set(event_target_value(&ev))></textarea>
            </Field>
            {move || {
                let text = sample.get();
                (!text.is_empty()).then(|| match result.get() {
                    None => view! { <p class="muted small">"Fix the pattern to see the result."</p> }.into_any(),
                    Some(out) if out == text => view! { <p class="muted small">"No match."</p> }.into_any(),
                    Some(out) => view! {
                        <div class="field">
                            <span class="field-label">"Result"</span>
                            <pre class="regex-result">{out}</pre>
                        </div>
                    }.into_any(),
                })
            }}
            <p class="hint">"{{char}} is \"Character\" here, {{user}} is \"You\"."</p>
        </section>
    }
}

/// The scripts used somewhere (every chat, a preset, a character), each
/// with a box to switch it on or off there, and a search to add more.
#[component]
pub fn RegexPicker(
    #[prop(into)] selected: Signal<Vec<RegexUse>>,
    on_change: impl Fn(Vec<RegexUse>) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let scripts = LocalResource::new(move || {
        socket.version(Resource::Regexes);
        api::list_regexes()
    });
    let scripts = Memo::new(move |_| scripts.get().and_then(Result::ok));
    let adding = RwSignal::new(false);
    let root = NodeRef::<leptos::html::Div>::new();
    let links = links();
    let recent = recent();
    let rows = move || {
        let all = scripts.get().unwrap_or_default();
        selected
            .get()
            .into_iter()
            .filter_map(|u| all.iter().find(|s| s.id == u.id).map(|s| (u, s.clone())))
            .collect::<Vec<_>>()
    };
    let options = Signal::derive(move || {
        let mut list = scripts.get().unwrap_or_default();
        recent.sort(&mut list, Used::Regex, |s| s.id, None);
        list.into_iter()
            .filter(|s| !selected.with(|u| u.iter().any(|u| u.id == s.id)))
            .map(|s| Pick {
                key: s.id.to_string(),
                detail: Some(summary(&s)),
                title: s.name,
                lead: Some(Lead::Icon(Ic::Regex)),
            })
            .collect::<Vec<_>>()
    });
    let add = move |key: String| {
        if let Ok(id) = Uuid::parse_str(&key) {
            let mut uses = selected.get_untracked();
            uses.retain(|u| u.id != id);
            uses.push(RegexUse { id, enabled: true });
            on_change(uses);
        }
        adding.set(false);
    };
    let change = move |f: &dyn Fn(&mut Vec<RegexUse>)| {
        let mut uses = selected.get_untracked();
        f(&mut uses);
        on_change(uses);
    };
    view! {
        <div class="stack tight lore-picker">
            {move || {
                let list = rows();
                let empty = list.is_empty();
                view! {
                    {empty.then(|| view! { <p class="muted small">"None yet."</p> })}
                    <ul class="lore-picked">
                        {list.into_iter().map(|(u, s)| {
                            let id = u.id;
                            let name = s.name.clone();
                            view! {
                                <li class="lore-pick" class:off=!u.enabled>
                                    <input
                                        type="checkbox"
                                        title="Switch it on or off here"
                                        aria-label=format!("Use {name}")
                                        prop:checked=u.enabled
                                        on:change=move |ev| {
                                            let on = event_target_checked(&ev);
                                            change(&|uses| for u in uses.iter_mut().filter(|u| u.id == id) {
                                                u.enabled = on;
                                            });
                                        }
                                    />
                                    <Icon icon=Ic::Regex />
                                    <a class="grow clamp" href=links.to(&format!("/regexes/{id}"))>
                                        {s.name.clone()}
                                        <span class="muted small">{format!(" · {}", summary(&s))}</span>
                                    </a>
                                    <button class="icon" title="Remove" on:click=move |_| change(&|uses| uses.retain(|u| u.id != id))>
                                        <Icon icon=Ic::Close />
                                    </button>
                                </li>
                            }
                        }).collect_view()}
                    </ul>
                }
            }}
            <div class="lore-add" node_ref=root>
                <button class="secondary small" class:active=adding on:click=move |_| adding.update(|v| *v = !*v)>
                    <Icon icon=Ic::Plus />
                    "Add regex"
                </button>
                {move || adding.get().then(|| view! {
                    <SearchList
                        options
                        placeholder="Search regexes"
                        limit=8
                        within=root
                        empty=Signal::derive(move || {
                            if scripts.with(|s| s.as_ref().is_some_and(Vec::is_empty)) {
                                "No regexes yet: make or import one on the Regexes page.".to_owned()
                            } else {
                                "Every regex is in use here already.".to_owned()
                            }
                        })
                        on_pick=add
                        on_close=move || adding.set(false)
                    />
                })}
            </div>
        </div>
    }
}
