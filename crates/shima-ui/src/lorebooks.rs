//! Lorebooks: the standalone library, and one editor for both standalone
//! books and a character's embedded book.

use std::collections::BTreeSet;

use futures::FutureExt;
use leptos::prelude::*;
use leptos::task::spawn_local;
use leptos_router::hooks::use_params_map;
use shima_core::lorebook::{Lorebook, LorebookEntry};
use shima_protocol::characters::card_lorebook_name;
use shima_protocol::lorebooks::LorebookSummary;
use shima_protocol::presets::TokensRequest;
use shima_protocol::usage::Used;
use shima_protocol::ws::Resource;
use uuid::Uuid;

use crate::api::{self, SaveError, Versioned};
use crate::autosave::{Autosave, AutosaveBar, Spec, download_saved};
use crate::dialog::{Yes, confirm};
use crate::fold::Fold;
use crate::list::{BY_USE, ListBar, Listing, Pager, no_match};
use crate::panel::links;
use crate::recent::recent;
use crate::socket::Socket;
use crate::tokens::{token_counts, tokens_label};
use crate::ui::{
    Actions, Field, Ic, Icon, Lead, ListInput, NumberField, PageHeader, Pick, Reorder, SearchList, num,
};
use crate::util::{chosen_file, plural};

#[component]
pub fn LorebooksPage() -> impl IntoView {
    let socket = expect_context::<Socket>();
    let books = LocalResource::new(move || {
        socket.version(Resource::Lorebooks);
        api::list_lorebooks()
    });
    let error = RwSignal::new(None::<String>);
    let links = links();
    let recent = recent();
    let listing = Listing::new("lorebooks", BY_USE, 100);
    let open = move |s: LorebookSummary| {
        links.go(&format!("/lorebooks/{}", s.id));
    };

    let create = move |_| {
        let book = Lorebook { name: Some("New lorebook".into()), ..Lorebook::default() };
        spawn_local(async move {
            match api::create_lorebook(&book).await {
                Ok(s) => open(s),
                Err(e) => error.set(Some(e)),
            }
        });
    };
    let import = move |ev: leptos::ev::Event| {
        let Some(file) = chosen_file(&ev) else { return };
        spawn_local(async move {
            match api::import_lorebook(&file).await {
                Ok(s) => open(s),
                Err(e) => error.set(Some(format!("Couldn't import {}: {e}", file.name()))),
            }
        });
    };

    view! {
        <div class="stack narrow">
            <PageHeader>
                <h1>"Lorebooks"</h1>
                <Actions slot>
                    <label class="button secondary" title="Import a lorebook: CCv3, a character book, or SillyTavern World Info">
                        "Import"
                        <input type="file" accept=".json,application/json" hidden on:change=import />
                    </label>
                    <button on:click=create>"New lorebook"</button>
                </Actions>
            </PageHeader>
            <p class="muted small">
                "Entries are added to the prompt when their keywords come up in the chat."
            </p>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}
            {move || books.get().and_then(Result::ok).is_some_and(|l| !l.is_empty()).then(|| view! { <ListBar listing what="lorebooks" /> })}
            <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                {move || books.get().map(|r| match r {
                    Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    Ok(list) if list.is_empty() => view! { <p class="muted center">"No lorebooks yet."</p> }.into_any(),
                    Ok(mut list) => {
                        recent.sort(&mut list, Used::Lorebook, |b| b.id, None);
                        if listing.sort() == "name" {
                            list.sort_by_cached_key(|b| b.name.to_lowercase());
                        }
                        listing.search(&mut list, |b| vec![b.name.clone(), b.description.clone()]);
                        if list.is_empty() {
                            return no_match(listing).into_any();
                        }
                        let (list, total) = listing.page(list);
                        view! {
                        <ul class="list card flush">
                            {list.into_iter().map(|b| {
                                let id = b.id;
                                let delete = move |()| {
                                    confirm_delete(move || {
                                        spawn_local(async move {
                                            if let Err(e) = api::delete_lorebook(id).await {
                                                error.set(Some(e));
                                            }
                                        });
                                    });
                                };
                                view! {
                                    <LorebookRow
                                        href=links.to(&format!("/lorebooks/{id}"))
                                        name=b.name
                                        description=b.description
                                        entries=b.entries
                                        export=api::lorebook_export_url(id)
                                        on_delete=Callback::new(delete)
                                    />
                                }
                            }).collect_view()}
                        </ul>
                        <Pager listing total />
                    }.into_any() }
                })}
            </Transition>
        </div>
    }
}

/// Asks before a lorebook (a card's too) is deleted, for good; `delete`
/// runs if the answer is yes.
pub fn confirm_delete(delete: impl FnOnce() + 'static) {
    confirm("Delete this lorebook? This can't be reverted.", Yes::Danger("Delete"), delete);
}

/// A lorebook in a list: its name and description open it; export and
/// delete beside them.
#[component]
pub fn LorebookRow(
    #[prop(into)] href: Signal<String>,
    #[prop(into)] name: Signal<String>,
    #[prop(into)] description: Signal<String>,
    #[prop(into)] entries: Signal<usize>,
    export: String,
    on_delete: Callback<()>,
) -> impl IntoView {
    let line = move || {
        let entries = plural(entries.get(), "entry");
        description.with(|d| if d.is_empty() { entries } else { format!("{entries} · {d}") })
    };
    view! {
        <li>
            <div class="list-item">
                <a class="grow" href=href>
                    <strong class="clamp">{name}</strong>
                    <span class="muted small clamp">{line}</span>
                </a>
                <a class="icon" title="Export" href=export download on:click=download_saved()><Icon icon=Ic::Download /></a>
                <button class="icon" title="Delete" on:click=move |_| on_delete.run(())><Icon icon=Ic::Trash /></button>
            </div>
        </li>
    }
}

/// Where the edited book is saved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Standalone(Uuid),
    /// A character's embedded book.
    Character(Uuid),
}

fn id_param() -> Memo<Option<Uuid>> {
    let params = use_params_map();
    Memo::new(move |_| params.read().get("id").and_then(|s| Uuid::parse_str(&s).ok()))
}

#[component]
pub fn LorebookPage() -> impl IntoView {
    let id = id_param();
    move || match id.get() {
        Some(id) => {
            // Loaded once: the editor keeps its own copy, saved as it changes.
            let book = LocalResource::new(move || api::lorebook(id));
            view! {
                <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                    {move || book.get().map(|r| match r {
                        Ok(b) => view! {
                            <LorebookEditor initial=b.value version=b.version target=Target::Standalone(id) back="/lorebooks".to_owned() unnamed="Untitled lorebook".to_owned() />
                        }.into_any(),
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    })}
                </Transition>
            }
            .into_any()
        }
        None => view! { <p class="muted center">"No such lorebook."</p> }.into_any(),
    }
}

#[component]
pub fn CharacterLorebookPage() -> impl IntoView {
    let id = id_param();
    move || match id.get() {
        Some(id) => {
            let back = format!("/characters/{id}");
            let loaded = LocalResource::new(move || async move {
                let detail = api::character(id).await?;
                let book = api::character_lorebook(id).await?;
                Ok::<_, String>((card_lorebook_name(&detail.summary.name, None), book))
            });
            view! {
                <Transition fallback=|| view! { <p class="muted">"Loading…"</p> }>
                    {move || loaded.get().map(|r| match r {
                        Ok((name, book)) => view! {
                            <LorebookEditor
                                initial=book.value.unwrap_or_default()
                                version=book.version
                                target=Target::Character(id)
                                back=back.clone()
                                unnamed=name
                            />
                        }.into_any(),
                        Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    })}
                </Transition>
            }
            .into_any()
        }
        None => view! { <p class="muted center">"No such character."</p> }.into_any(),
    }
}

fn entry_title(e: &LorebookEntry) -> String {
    let named = |s: &Option<String>| s.as_deref().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned);
    named(&e.name)
        .or_else(|| named(&e.comment))
        .or_else(|| e.keys.first().cloned())
        .unwrap_or_else(|| "Untitled entry".into())
}

type EditEntry = fn(&mut LorebookEntry);

#[component]
fn LorebookEditor(
    initial: Lorebook,
    version: Option<String>,
    target: Target,
    back: String,
    /// The name shown while the book has none of its own.
    unnamed: String,
) -> impl IntoView {
    let mut initial = initial;
    let initial_entries = std::mem::take(&mut initial.entries);
    let next_key = StoredValue::new(u32::try_from(initial_entries.len()).unwrap_or(u32::MAX));
    let entries =
        RwSignal::new(initial_entries.into_iter().zip(0..).map(|(e, i)| (i, e)).collect::<Vec<_>>());
    let meta = RwSignal::new(initial.clone());
    let error = RwSignal::new(None::<String>);
    let filter = RwSignal::new(String::new());
    let open_entry = RwSignal::new(None::<u32>);
    // Each entry's tokens, by its text (one request for the whole book).
    let counted = token_counts(move || TokensRequest {
        texts: entries.with(|es| es.iter().map(|(_, e)| e.parsed_content().text.trim().to_owned()).collect()),
        character: None,
    });
    let tokens = EntryTokens {
        by_text: Memo::new(move |_| {
            counted.with(|c| {
                c.as_ref()
                    .map(|c| c.texts.iter().cloned().zip(c.counts.counts.iter().copied()).collect())
                    .unwrap_or_default()
            })
        }),
        exact: Memo::new(move |_| {
            counted.with(|c| c.as_ref().is_some_and(|c| c.counts.tokenizer.is_exact()))
        }),
    };
    let edit_meta = move |f: &dyn Fn(&mut Lorebook)| {
        meta.update(|m| f(m));
    };
    let edit_entry = move |key: u32, f: &dyn Fn(&mut LorebookEntry)| {
        entries.update(|es| {
            if let Some((_, e)) = es.iter_mut().find(|(k, _)| *k == key) {
                f(e);
            }
        });
    };

    let links = links();
    let back = StoredValue::new(back);
    // The book as one value, for saving; merged changes are split back into
    // the rows, each entry keeping its row (by its id).
    let read = move || {
        let mut book = meta.get();
        book.entries = entries.get().into_iter().map(|(_, e)| e).collect();
        book
    };
    let write = move |mut book: Lorebook| {
        let list = std::mem::take(&mut book.entries);
        let _ = meta.try_set(book);
        let _ = entries.try_update(|es| {
            let keys: Vec<_> = es.iter().map(|(k, e)| (e.id.clone(), *k)).collect();
            *es = list
                .into_iter()
                .map(|e| {
                    let key = keys.iter().find(|(id, _)| id.is_some() && *id == e.id).map_or_else(
                        || {
                            let k = next_key.get_value();
                            next_key.set_value(k + 1);
                            k
                        },
                        |(_, k)| *k,
                    );
                    (key, e)
                })
                .collect();
        });
    };
    let auto = Autosave::new(Spec {
        label: match target {
            Target::Standalone(_) => "the lorebook".into(),
            Target::Character(_) => "the character's lorebook".into(),
        },
        resource: Some(match target {
            Target::Standalone(_) => Resource::Lorebooks,
            Target::Character(_) => Resource::Characters,
        }),
        version,
        read: Box::new(read),
        write: Box::new(write),
        save: Box::new(move |book, version| {
            async move {
                match target {
                    Target::Standalone(id) => api::update_lorebook(id, &book, version.as_deref()).await,
                    Target::Character(id) => api::set_character_lorebook(id, Some(&book), version.as_deref())
                        .await
                        .map(|v| Versioned { value: v.value.unwrap_or_default(), version: v.version })
                        .map_err(|e| match e {
                            SaveError::Conflict(v) => SaveError::Conflict(Box::new(Versioned {
                                value: v.value.unwrap_or_default(),
                                version: v.version,
                            })),
                            SaveError::Failed(e) => SaveError::Failed(e),
                        }),
                }
            }
            .boxed_local()
        }),
        load: Box::new(move || {
            async move {
                match target {
                    Target::Standalone(id) => api::lorebook(id).await,
                    Target::Character(id) => api::character_lorebook(id)
                        .await
                        .map(|v| Versioned { value: v.value.unwrap_or_default(), version: v.version }),
                }
            }
            .boxed_local()
        }),
    });
    let delete_book = move |_| {
        confirm_delete(move || {
            spawn_local(async move {
                let deleted = match target {
                    Target::Standalone(id) => api::delete_lorebook(id).await,
                    Target::Character(id) => match api::set_character_lorebook(id, None, None).await {
                        Ok(_) | Err(SaveError::Conflict(_)) => Ok(()),
                        Err(SaveError::Failed(e)) => Err(e),
                    },
                };
                match deleted {
                    Ok(()) => links.back(&back.get_value()),
                    Err(e) => error.set(Some(e)),
                }
            });
        });
    };
    // A new entry's id: after the largest numeric one, so changes to it
    // can be told apart from changes to the others when merging.
    let new_entry_id = move || {
        let max = entries.with_untracked(|es| es.iter().filter_map(|(_, e)| e.id.as_ref()?.as_i64()).max());
        Some(serde_json::Value::from(max.unwrap_or(0).max(0) + 1))
    };
    let add_entry = move |_| {
        let key = next_key.get_value();
        next_key.set_value(key + 1);
        let order =
            entries.with_untracked(|es| es.iter().map(|(_, e)| e.insertion_order).max().unwrap_or(90) + 10);
        let id = new_entry_id();
        entries.update(|es| {
            es.push((key, LorebookEntry { id, insertion_order: order, ..LorebookEntry::default() }));
        });
        filter.set(String::new());
        open_entry.set(Some(key));
    };
    let duplicate = move |key: u32| {
        let new_key = next_key.get_value();
        next_key.set_value(new_key + 1);
        entries.update(|es| {
            if let Some(i) = es.iter().position(|(k, _)| *k == key) {
                let mut copy = es[i].1.clone();
                copy.id = es
                    .iter()
                    .filter_map(|(_, e)| e.id.as_ref()?.as_i64())
                    .max()
                    .map(|m| (m.max(0) + 1).into());
                copy.name = Some(format!("{} (copy)", entry_title(&copy)));
                es.insert(i + 1, (new_key, copy));
            }
        });
        open_entry.set(Some(new_key));
    };
    let remove = move |key: u32| {
        confirm("Delete this entry?", Yes::Danger("Delete"), move || {
            entries.update(|es| es.retain(|(k, _)| *k != key));
        });
    };

    let shown = move || {
        let needle = filter.get().trim().to_lowercase();
        entries.with(|es| {
            es.iter()
                .filter(|(_, e)| {
                    needle.is_empty()
                        || entry_title(e).to_lowercase().contains(&needle)
                        || e.keys.iter().any(|k| k.to_lowercase().contains(&needle))
                        || e.content.to_lowercase().contains(&needle)
                })
                .map(|(k, _)| *k)
                .collect::<Vec<_>>()
        })
    };
    let count = move || entries.with(Vec::len);
    let recursive = move || match meta.with(|m| m.recursive_scanning) {
        None => "",
        Some(true) => "on",
        Some(false) => "off",
    };
    let opt_number = move |get: fn(&Lorebook) -> Option<i64>, set: fn(&mut Lorebook, Option<i64>)| {
        view! {
            <NumberField
                value=Signal::derive(move || meta.with(get))
                format=num::show_opt
                parse=num::opt
                on_change=move |v| edit_meta(&|m| set(m, v))
            />
        }
    };

    view! {
        <div class="stack narrow lorebook-editor">
            <PageHeader back=back.get_value()>
                <input
                    class="title-input"
                    placeholder=unnamed
                    aria-label="Lorebook name"
                    prop:value=move || meta.with(|m| m.name.clone().unwrap_or_default())
                    on:input=move |ev| {
                        let name = event_target_value(&ev);
                        edit_meta(&|m| m.name = Some(name.clone()).filter(|n| !n.trim().is_empty()));
                    }
                />
                <Actions slot>
                    <AutosaveBar auto />
                </Actions>
            </PageHeader>
            {move || error.get().map(|e| view! { <p class="error">{e}</p> })}

            <section class="card stack">
                <Field label="Description">
                    <textarea
                        class="fold-empty"
                        placeholder=" "
                        rows=3
                        prop:value=move || meta.with(|m| m.description.clone().unwrap_or_default())
                        on:input=move |ev| {
                            let v = event_target_value(&ev);
                            edit_meta(&|m| m.description = Some(v.clone()).filter(|v| !v.is_empty()));
                        }
                    ></textarea>
                </Field>
                <div class="fields">
                    <Field label="Scan depth" hint="Recent messages searched. Empty: the preset's.">
                        {opt_number(|m| m.scan_depth, |m, v| m.scan_depth = v)}
                    </Field>
                    <Field label="Token budget" hint="For this book. Empty: no limit of its own.">
                        {opt_number(|m| m.token_budget, |m, v| m.token_budget = v)}
                    </Field>
                    <Field label="Recursive scanning" hint="Entries can activate entries.">
                        <select on:change=move |ev| {
                            let v = match event_target_value(&ev).as_str() {
                                "on" => Some(true),
                                "off" => Some(false),
                                _ => None,
                            };
                            edit_meta(&|m| m.recursive_scanning = v);
                        }>
                            <option value="" selected=move || recursive().is_empty()>"As the preset says"</option>
                            <option value="on" selected=move || recursive() == "on">"On"</option>
                            <option value="off" selected=move || recursive() == "off">"Off"</option>
                        </select>
                    </Field>
                </div>
                <div class="row">
                    <a
                        class="button secondary"
                        title="Download this lorebook as a file"
                        href=match target {
                            Target::Standalone(id) => api::lorebook_export_url(id),
                            Target::Character(id) => api::character_lorebook_export_url(id),
                        }
                        download
                        on:click=download_saved()
                    >
                        "Export"
                    </a>
                    <button class="danger secondary" on:click=delete_book>"Delete"</button>
                </div>
            </section>

            <div class="row wrap">
                <h2 class="grow">{move || format!("Entries ({})", count())}</h2>
                <input class="search" type="search" placeholder="Filter" bind:value=filter />
                <button class="secondary" on:click=add_entry>"Add entry"</button>
            </div>
            <ul class="entries">
                <For
                    each=shown
                    key=|k| *k
                    children=move |key| view! { <EntryRow key entries edit_entry open_entry duplicate remove tokens /> }
                />
            </ul>
            {move || (count() == 0).then(|| view! { <p class="muted center">"No entries yet."</p> })}
        </div>
    }
}

/// Entries' token counts, by their text.
#[derive(Clone, Copy)]
struct EntryTokens {
    by_text: Memo<std::collections::HashMap<String, usize>>,
    exact: Memo<bool>,
}

#[component]
fn EntryRow(
    key: u32,
    entries: RwSignal<Vec<(u32, LorebookEntry)>>,
    edit_entry: impl Fn(u32, &dyn Fn(&mut LorebookEntry)) + Copy + Send + Sync + 'static,
    open_entry: RwSignal<Option<u32>>,
    duplicate: impl Fn(u32) + Copy + Send + Sync + 'static,
    remove: impl Fn(u32) + Copy + Send + Sync + 'static,
    tokens: EntryTokens,
) -> impl IntoView {
    let entry =
        Memo::new(move |_| entries.with(|es| es.iter().find(|(k, _)| *k == key).map(|(_, e)| e.clone())));
    let update = move |f: &dyn Fn(&mut LorebookEntry)| edit_entry(key, f);
    let expanded = move || open_entry.get() == Some(key);
    let toggle = move |_| open_entry.update(|o| *o = if *o == Some(key) { None } else { Some(key) });

    let enabled = move || entry.with(|e| e.as_ref().is_some_and(|e| e.enabled));
    let title = move || entry.with(|e| e.as_ref().map(entry_title).unwrap_or_default());
    let tags = move || {
        entry.with(|e| {
            let e = e.as_ref()?;
            let parsed = e.parsed_content();
            let mut tags = Vec::new();
            if e.constant == Some(true) {
                tags.push("always".to_owned());
            }
            if e.use_regex {
                tags.push("regex".to_owned());
            }
            if e.position.as_deref().is_some_and(|p| p.starts_with("after")) {
                tags.push("after char".to_owned());
            }
            if !parsed.decorators.is_empty() {
                tags.push(format!("{} @@", parsed.decorators.len()));
            }
            let text = parsed.text.trim();
            tags.push(match tokens.by_text.with(|m| m.get(text).copied()) {
                Some(n) => tokens_label(n, tokens.exact.get()),
                None => tokens_label(shima_core::tokens::estimate(text), false),
            });
            Some(tags.into_iter().map(|t| view! { <span class="tag">{t}</span> }).collect_view())
        })
    };
    let keys_preview = move || entry.with(|e| e.as_ref().map(|e| e.keys.join(", ")).unwrap_or_default());

    view! {
        <li class="entry card" class:disabled=move || !enabled()>
            <div class="entry-head">
                <input
                    type="checkbox"
                    title="Enabled"
                    prop:checked=enabled
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        update(&|e| e.enabled = on);
                    }
                />
                <button class="block-name grow" on:click=toggle>
                    <span class="stack tight grow">
                        <span class="clamp"><strong>{title}</strong></span>
                        <span class="muted small clamp">{keys_preview}</span>
                    </span>
                    {tags}
                </button>
                <button class="icon" title="Duplicate" on:click=move |_| duplicate(key)><Icon icon=Ic::Copy /></button>
                <button class="icon" title="Delete" on:click=move |_| remove(key)><Icon icon=Ic::Trash /></button>
            </div>
            <Fold open=Signal::derive(expanded)><EntryDetails entry update /></Fold>
        </li>
    }
}

const INFO_KEYS: &str = "The entry is added to the prompt when one of these appears in the recent messages. \
They match whole words, in any case, \
unless \"Case-sensitive\" is ticked.\n\n\
A keyword written as `/pattern/flags` is a regular expression (JavaScript syntax), e.g. `/drag(on|ons)\\b/i`.";
const INFO_SECONDARY: &str = "Optional. If set, the entry only activates when one of the keywords above and \
one of these appear.";
const INFO_ORDER: &str = "Where the entry goes among the other activated entries. Lower comes first.";
const INFO_PRIORITY: &str = "When more entries activate than the token budget allows, those with the highest \
priority are kept. Empty means the order is used instead.";
const INFO_DECORATORS: &str = "Lines at the top of the content that start with `@@` change how the entry behaves. \
They aren't sent. For example:\n\n\
- `@@depth 2` inserts it into the chat, 2 messages from the end\n\
- `@@role user` sends it as a user message\n\
- `@@activate_only_after 5` only after 5 messages\n\
- `@@activate_only_every 3` every third message\n\
- `@@probability 50` half the time\n\
- `@@exclude_keys a,b` not when these appear\n\
- `@@scan_depth 10` searches further back";

/// The fields of an open entry. Every input shows the entry as it is now,
/// never as it was when opened.
#[component]
fn EntryDetails(
    entry: Memo<Option<LorebookEntry>>,
    update: impl Fn(&dyn Fn(&mut LorebookEntry)) + Copy + Send + Sync + 'static,
) -> impl IntoView {
    let get =
        move |f: fn(&LorebookEntry) -> String| move || entry.with(|e| e.as_ref().map(f).unwrap_or_default());
    let flag = move |label: &'static str,
                     hint: &'static str,
                     on: fn(&LorebookEntry) -> bool,
                     set: EditEntry,
                     unset: EditEntry| {
        view! {
            <label class="inline" title=hint>
                <input
                    type="checkbox"
                    prop:checked=move || entry.with(|e| e.as_ref().is_some_and(on))
                    on:change=move |ev| if event_target_checked(&ev) { update(&set) } else { update(&unset) }
                />
                {label}
            </label>
        }
    };
    let after = move || {
        entry.with(|e| e.as_ref().and_then(|e| e.position.as_deref()).is_some_and(|p| p.starts_with("after")))
    };

    view! {
        <div class="block-body stack">
            <div class="fields two">
                <Field label="Name">
                    <input prop:value=get(|e| e.name.clone().unwrap_or_default()) on:input=move |ev| {
                        let v = event_target_value(&ev);
                        update(&|e| e.name = Some(v.clone()).filter(|v| !v.is_empty()));
                    } />
                </Field>
                <Field label="Position">
                    <select on:change=move |ev| {
                        let v = event_target_value(&ev);
                        update(&|e| e.position = Some(v.clone()));
                    }>
                        <option value="before_char" selected=move || !after()>"Before the character"</option>
                        <option value="after_char" selected=after>"After the character"</option>
                    </select>
                </Field>
            </div>
            <Field label="Keywords" info=INFO_KEYS group=true>
                <ListInput
                    items=Signal::derive(move || entry.with(|e| e.as_ref().map(|e| e.keys.clone()).unwrap_or_default()))
                    on_change=move |keys| update(&|e| e.keys.clone_from(&keys))
                    noun="keyword"
                />
            </Field>
            <Field label="And also one of" info=INFO_SECONDARY group=true>
                <ListInput
                    items=Signal::derive(move || entry.with(|e| e.as_ref().and_then(|e| e.secondary_keys.clone()).unwrap_or_default()))
                    on_change=move |keys| update(&|e| {
                        e.selective = Some(!keys.is_empty());
                        e.secondary_keys = Some(keys.clone());
                    })
                    noun="keyword"
                />
            </Field>
            <Field label="Content" info=INFO_DECORATORS hint="Macros work. Lines starting with `@@` at the top are decorators.">
                <textarea class="fold-empty" placeholder=" " rows=6 prop:value=get(|e| e.content.clone()) on:input=move |ev| {
                    let v = event_target_value(&ev);
                    update(&|e| e.content.clone_from(&v));
                }></textarea>
            </Field>
            <div class="fields">
                <Field label="Order" info=INFO_ORDER>
                    <NumberField
                        value=Signal::derive(move || entry.with(|e| e.as_ref().map_or(0, |e| e.insertion_order)))
                        format=num::show
                        parse=num::req
                        on_change=move |v: i64| update(&|e| e.insertion_order = v)
                    />
                </Field>
                <Field label="Priority" info=INFO_PRIORITY>
                    <NumberField
                        value=Signal::derive(move || entry.with(|e| e.as_ref().and_then(|e| e.priority)))
                        format=num::show_opt
                        parse=num::opt
                        on_change={move |v: Option<i64>| update(&|e| e.priority = v)}
                    />
                </Field>
            </div>
            <div class="row wrap">
                {flag("Always active", "Added whether or not a keyword appears", |e| e.constant == Some(true),
                    |e| e.constant = Some(true), |e| e.constant = Some(false))}
                {flag("Case-sensitive", "Keywords must match case", |e| e.case_sensitive == Some(true),
                    |e| e.case_sensitive = Some(true), |e| e.case_sensitive = Some(false))}
                {flag("Keywords are regular expressions", "Each keyword is a regex", |e| e.use_regex,
                    |e| e.use_regex = true, |e| e.use_regex = false)}
            </div>
            <Field label="Notes" hint="For you; not sent.">
                <input prop:value=get(|e| e.comment.clone().unwrap_or_default()) on:input=move |ev| {
                    let v = event_target_value(&ev);
                    update(&|e| e.comment = Some(v.clone()).filter(|v| !v.is_empty()));
                } />
            </Field>
        </div>
    }
}

/// A book [`LorebookPicker`] shows as used from elsewhere.
#[derive(Clone, PartialEq)]
pub struct Locked {
    pub book: LockedBook,
    /// Where it comes from: "global", "character".
    pub from: &'static str,
}

#[derive(Clone, PartialEq)]
pub enum LockedBook {
    Library(Uuid),
    /// The one embedded in a character's card.
    Card {
        character: Uuid,
        name: String,
        entries: usize,
    },
}

/// A lorebook as [`LorebookPicker`] lists it.
#[derive(Clone)]
struct Row {
    name: String,
    entries: usize,
    /// Where it's used from, when not from here.
    from: Option<&'static str>,
    /// Its editor.
    href: String,
    /// Which book it is, for switching it off.
    book: Switchable,
    /// Its id, when it's chosen here (so it can be moved and removed).
    own: Option<Uuid>,
}

/// A lorebook a chat can leave out.
#[derive(Clone, Copy, PartialEq)]
enum Switchable {
    /// The one in this character's card.
    Card(Uuid),
    Book(Uuid),
}

/// Lorebooks a chat can leave out: its characters' card lorebooks, and
/// others.
#[derive(Clone, Copy)]
pub struct LoreSwitch {
    /// What's left out: (the characters whose card lorebook, others).
    pub off: Signal<(BTreeSet<Uuid>, Vec<Uuid>)>,
    pub set: Callback<(BTreeSet<Uuid>, Vec<Uuid>)>,
}

/// The standalone lorebooks in use somewhere (a chat, a character, all
/// your chats): a list of them, in order, and a search to add more.
/// Libraries can be large, so books not in use aren't listed until
/// searched for.
#[component]
pub fn LorebookPicker(
    #[prop(into)] selected: Signal<Vec<Uuid>>,
    on_change: impl Fn(Vec<Uuid>) + Copy + Send + Sync + 'static,
    /// Books used from elsewhere, shown first and in this order, tagged with
    /// where they come from; they can't be moved or removed here.
    #[prop(optional, into)]
    locked: Signal<Vec<Locked>>,
    /// A box on each book, to use it or not.
    #[prop(optional)]
    switch: Option<LoreSwitch>,
) -> impl IntoView {
    let socket = expect_context::<Socket>();
    let books = LocalResource::new(move || {
        socket.version(Resource::Lorebooks);
        api::list_lorebooks()
    });
    let books = Memo::new(move |_| books.get().and_then(Result::ok));
    let adding = RwSignal::new(false);
    let root = NodeRef::<leptos::html::Div>::new();
    let links = links();
    let reorder = Reorder::new();
    let source = move |id: Uuid| {
        locked.with(|l| l.iter().any(|b| matches!(b.book, LockedBook::Library(x) if x == id)))
    };
    // The books in use, in order: from elsewhere first, then the chosen ones.
    let rows = move || {
        let all = books.get().unwrap_or_default();
        let find = |id: Uuid| all.iter().find(|b| b.id == id);
        let mut rows: Vec<Row> = locked
            .get()
            .into_iter()
            .filter_map(|l| match l.book {
                LockedBook::Library(id) => find(id).map(|b| Row {
                    name: b.name.clone(),
                    entries: b.entries,
                    from: Some(l.from),
                    href: format!("/lorebooks/{id}"),
                    book: Switchable::Book(id),
                    own: None,
                }),
                LockedBook::Card { character, name, entries } => Some(Row {
                    name,
                    entries,
                    from: Some(l.from),
                    href: format!("/characters/{character}/lorebook"),
                    book: Switchable::Card(character),
                    own: None,
                }),
            })
            .collect();
        for id in selected.get() {
            if !source(id)
                && let Some(b) = find(id)
            {
                rows.push(Row {
                    name: b.name.clone(),
                    entries: b.entries,
                    from: None,
                    href: format!("/lorebooks/{id}"),
                    book: Switchable::Book(id),
                    own: Some(id),
                });
            }
        }
        rows
    };
    // Whether a book is used, and using it or not.
    let is_on = move |book: Switchable| {
        switch.is_none_or(|s| {
            s.off.with(|(cards, ids)| match book {
                Switchable::Card(id) => !cards.contains(&id),
                Switchable::Book(id) => !ids.contains(&id),
            })
        })
    };
    let set_on = move |book: Switchable, on: bool| {
        let Some(s) = switch else { return };
        let (mut cards, mut ids) = s.off.get_untracked();
        match book {
            Switchable::Card(id) => {
                if on {
                    cards.remove(&id);
                } else {
                    cards.insert(id);
                }
            }
            Switchable::Book(id) => {
                ids.retain(|x| *x != id);
                if !on {
                    ids.push(id);
                }
            }
        }
        s.set.run((cards, ids));
    };
    let recent = recent();
    let options = Signal::derive(move || {
        let mut list = books.get().unwrap_or_default();
        recent.sort(&mut list, Used::Lorebook, |b| b.id, None);
        list.into_iter()
            .filter(|b| !source(b.id) && !selected.with(|s| s.contains(&b.id)))
            .map(|b| Pick {
                key: b.id.to_string(),
                title: b.name,
                detail: Some(plural(b.entries, "entry")),
                lead: Some(Lead::Icon(Ic::Lorebooks)),
            })
            .collect::<Vec<_>>()
    });
    let add = move |key: String| {
        if let Ok(id) = Uuid::parse_str(&key) {
            let mut ids = selected.get_untracked();
            ids.retain(|x| *x != id);
            ids.push(id);
            on_change(ids);
            // Added to be used.
            if !is_on(Switchable::Book(id)) {
                set_on(Switchable::Book(id), true);
            }
        }
        adding.set(false);
    };
    let remove_book = move |id: Uuid| {
        let mut ids = selected.get_untracked();
        ids.retain(|x| *x != id);
        on_change(ids);
        // Nothing to leave out once it's gone (unless it's used from
        // elsewhere too, where it stays as it was).
        if !source(id) && !is_on(Switchable::Book(id)) {
            set_on(Switchable::Book(id), true);
        }
    };
    // The chosen books in their new order; the rest (not listed) after.
    let move_books = move |mut ids: Vec<Uuid>| {
        let rest: Vec<Uuid> = selected.get_untracked().into_iter().filter(|id| !ids.contains(id)).collect();
        ids.extend(rest);
        on_change(ids);
    };
    let row = move |r: Row, place: Option<usize>| {
        let Row { name, entries, from, href, book, own } = r;
        let toggle = switch.map(|_| {
            view! {
                <input
                    type="checkbox"
                    title="Use it in this chat"
                    aria-label=format!("Use {name} in this chat")
                    prop:checked=move || is_on(book)
                    on:change=move |ev| set_on(book, event_target_checked(&ev))
                />
            }
        });
        let off = move || !is_on(book);
        let moving = place.map_or_else(|| Signal::from(false), |i| reorder.is_moving(i));
        view! {
            <li class="lore-pick" class:off=off class:moving=moving data-sort=place.map(|i| i.to_string())>
                {match place {
                    Some(i) => reorder.grip(i, move_books).into_any(),
                    None => Reorder::no_grip().into_any(),
                }}
                {toggle}
                <Icon icon=Ic::Lorebooks />
                <a class="grow clamp" href=links.to(&href)>
                    {name}
                    <span class="muted small">{format!(" · {}", plural(entries, "entry"))}</span>
                </a>
                {from.map(|s| view! { <span class="tag">{s}</span> })}
                {own.map(|id| view! {
                    <button class="icon" title="Remove" on:click=move |_| remove_book(id)><Icon icon=Ic::Close /></button>
                })}
            </li>
        }
    };
    view! {
        <div class="stack tight lore-picker">
            {move || {
                let (own, fixed): (Vec<Row>, Vec<Row>) = rows().into_iter().partition(|r| r.own.is_some());
                let empty = own.is_empty() && fixed.is_empty();
                view! {
                    {empty.then(|| view! { <p class="muted small">"None yet."</p> })}
                    <ul class="lore-picked" node_ref=reorder.list()>
                        {fixed.into_iter().map(|r| row(r, None)).collect_view()}
                        {reorder.arrange(own, |r| r.own.unwrap_or_default()).into_iter().map(|(i, r)| row(r, Some(i))).collect_view()}
                    </ul>
                }
            }}
            <div class="lore-add" node_ref=root>
                <button class="secondary small" class:active=adding on:click=move |_| adding.update(|v| *v = !*v)>
                    <Icon icon=Ic::Plus />
                    "Add lorebook"
                </button>
                {move || adding.get().then(|| view! {
                    <SearchList
                        options
                        placeholder="Search lorebooks"
                        limit=8
                        within=root
                        empty=Signal::derive(move || {
                            if books.with(|b| b.as_ref().is_some_and(Vec::is_empty)) {
                                "No lorebooks yet: make or import one on the Lorebooks page.".to_owned()
                            } else {
                                "Every lorebook is in use already.".to_owned()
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
