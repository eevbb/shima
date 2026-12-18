//! Writing summaries: which messages each covers, the request that writes
//! it, and the jobs that run alongside replies, one summary at a time.
//!
//! Summaries are written lazily. After a reply, once messages no summary
//! covers would be left out of the next prompt, a stretch from the oldest
//! of them is summarized, up to the preset's messages per summary; the
//! prompt then sends that summary in place of the whole stretch. Past the
//! room for summaries, the oldest are themselves summarized into one.
//!
//! Fixing a chat's summaries does what those runs would have done, at
//! once and with as few requests as it can: it covers only what the next
//! prompt leaves out, keeps every summary still current, rewrites only the
//! out-of-date or cut-short ones the prompt sends, and combines once all
//! the rest are written.
//!
//! The summarizer gets exactly the messages it summarizes, as `Name: text`
//! lines: no card, persona or earlier summaries, which it would only repeat.

use std::collections::VecDeque;
use std::ops::Range;
use std::time::Instant;

use shima_core::macros::{MapEnv, RenderMode, render};
use shima_core::prompt::set_group;
use shima_core::rewrite::Purpose;
use shima_core::{Role, tokens};
use shima_protocol::UserInfo;
use shima_protocol::chat::{
    Author, ChatCommand, ChatOp, GenInfo, GenerationKind, MessageId, Summarizing, Summary, SummaryState,
    SummaryVersion,
};
use shima_protocol::connections::ProviderKind;
use shima_protocol::logs::{LogState, LogWhat};
use shima_protocol::presets::{AssembledPrompt, PartSource, SummaryFix};
use shima_protocol::ws::ServerMsg;
use shima_providers::{ChatMessage, ChatRequest, Completion, ReplyOptions, Sampling, Wire};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::{Actor, Outbox, PromptContext, millis};
use crate::logs::Target;
use crate::users::now_ms;

/// The most rounds of combining summaries one run does.
const MAX_COMBINES: usize = 20;

/// One summary to write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Job {
    /// Of these messages (by id: they may move meanwhile).
    New { from: MessageId, to: MessageId },
    /// The same summary again, from what it covers now.
    Refresh { id: Uuid },
    /// One standing for these summaries, oldest first.
    Condense { parts: Vec<Uuid> },
}

/// Summaries still to write, after the one being written.
pub(super) struct Jobs {
    user: UserInfo,
    queue: VecDeque<Job>,
    /// Whether it's an automatic run (which pauses if it doesn't help).
    auto: bool,
    /// Rounds of combining done once the rest were written.
    combines: usize,
}

/// The summary being written.
pub(super) struct SummaryRun {
    job: Job,
    summarizing: Summarizing,
    /// What it's written from (see `Chat::summary_fingerprint`).
    fingerprint: u64,
    rx: oneshot::Receiver<Result<Completion, String>>,
    task: JoinHandle<()>,
    log: Uuid,
    started: Instant,
    connection: String,
    provider: ProviderKind,
    model: String,
}

/// A command that writes a reply, held while a summary is written so the
/// reply has it.
pub(super) struct Waiting {
    pub user: UserInfo,
    pub request_id: u64,
    pub command: ChatCommand,
    pub outbox: Outbox,
}

pub(super) async fn next_summary(run: &mut Option<SummaryRun>) -> Result<Completion, String> {
    match run {
        Some(r) => (&mut r.rx).await.unwrap_or_else(|_| Err("the summary stopped".into())),
        None => std::future::pending().await,
    }
}

/// The preset's summary sizes, in tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Sizes {
    /// The most messages one summary covers.
    content: usize,
    /// The longest a summary may be.
    length: usize,
    /// The most all of them may take.
    total: usize,
}

impl Sizes {
    fn of(ctx: &PromptContext) -> Self {
        let s = &ctx.preset.summaries;
        Self { content: s.max_content as usize, length: s.max_length as usize, total: s.max_total as usize }
    }
}

/// From `from` back to `floor` at most, while the messages fit in
/// `budget` (one at least).
fn back(costs: &[usize], floor: usize, from: usize, budget: usize) -> usize {
    let (mut at, mut sum) = (from, 0);
    while at > floor {
        let cost = costs[at - 1];
        if sum + cost > budget && at < from {
            break;
        }
        sum += cost;
        at -= 1;
    }
    at
}

/// From `start` on to `ceil` at most, while the messages fit in `budget`
/// (one at least).
fn forward(costs: &[usize], start: usize, ceil: usize, budget: usize) -> usize {
    let (mut at, mut sum) = (start, 0);
    while at < ceil {
        let cost = costs[at];
        if sum + cost > budget && at > start {
            break;
        }
        sum += cost;
        at += 1;
    }
    at
}

/// What an automatic run covers, given the prompt's `cut` (where the
/// messages it sends start): from the oldest message just left out that
/// no summary covers, on for up to `content` tokens, short of the newest
/// message. Nothing if the newest message left out is summarized.
///
/// "Just left out" is everything since the summary before, if that's no
/// more than one summary covers; past that (an imported chat, or one that
/// went without), only from the newest left out: the backlog is for fixing.
fn lazy_range(gaps: &[Range<usize>], costs: &[usize], cut: usize, content: usize) -> Option<Range<usize>> {
    let last_out = cut.checked_sub(1)?;
    let gap = gaps.iter().find(|g| g.contains(&last_out))?;
    let backlog: usize = costs[gap.start..cut].iter().sum();
    let start = if backlog <= content { gap.start } else { last_out };
    let ceil = gap.end.min(costs.len() - 1).max(cut);
    Some(start..forward(costs, start, ceil, content))
}

/// A stretch in as few pieces of `chunk` tokens as it takes, about the
/// same size: each ends where the messages so far pass its share.
fn split(stretch: Range<usize>, costs: &[usize], chunk: usize) -> Vec<Range<usize>> {
    let total: usize = costs[stretch.clone()].iter().sum();
    let pieces = total.div_ceil(chunk.max(1)).max(1);
    let mut out = Vec::new();
    let (mut start, mut sum) = (stretch.start, 0);
    for i in stretch.clone() {
        sum += costs[i];
        if out.len() + 1 < pieces && sum * pieces >= (out.len() + 1) * total {
            out.push(start..i + 1);
            start = i + 1;
        }
    }
    if start < stretch.end {
        out.push(start..stretch.end);
    }
    out
}

/// The stretches to summarize so a prompt with `room` tokens for messages
/// and summaries leaves nothing out that no summary covers: the gaps
/// before where its messages would start (`gaps(cut)`), in pieces of up to
/// `s.content`. The summaries are counted as they'll be once written: those
/// sent now (`sent` tokens) and each new one at its longest, all of them at
/// most `s.total` (past which they're combined). Each new one takes room,
/// so more may be left out: it's worked out again until it settles.
fn to_cover(
    gaps: impl Fn(usize) -> Vec<Range<usize>>,
    costs: &[usize],
    room: usize,
    sent: usize,
    s: Sizes,
) -> Vec<Range<usize>> {
    let mut pieces: Vec<Range<usize>> = Vec::new();
    // Each round only adds pieces, and there are at most as many as messages.
    for _ in 0..=costs.len() {
        let summaries = (sent + pieces.len() * s.length).min(s.total);
        let cut = back(costs, 0, costs.len(), room.saturating_sub(summaries));
        let next: Vec<Range<usize>> =
            gaps(cut).into_iter().flat_map(|g| split(g, costs, s.content)).collect();
        let settled = next.len() == pieces.len();
        pieces = next;
        if settled {
            break;
        }
    }
    pieces
}

/// Which summaries to combine into one next, once all of them (`spans`:
/// their ranges and tokens, in order) take more than `s.total`: the oldest
/// that follow on from each other, as few as bring the total under it,
/// and no more than one request holds (`s.content`). Only a run that's
/// longer than the summary it becomes is worth combining.
fn to_combine(spans: &[(Range<usize>, usize)], s: Sizes) -> Option<Range<usize>> {
    let total: usize = spans.iter().map(|(_, t)| t).sum();
    if total <= s.total {
        return None;
    }
    let mut i = 0;
    while i + 1 < spans.len() {
        let (mut j, mut sum) = (i + 1, spans[i].1);
        let mut best = None;
        while j < spans.len() && spans[j].0.start == spans[j - 1].0.end && sum + spans[j].1 <= s.content {
            sum += spans[j].1;
            j += 1;
            if sum > s.length {
                best = Some(i..j);
                if total - sum + s.length <= s.total {
                    break;
                }
            }
        }
        if best.is_some() {
            return best;
        }
        i = j;
    }
    None
}

/// How many rounds of combining `spans` will take, each combined summary
/// counted at its longest.
fn combines(mut spans: Vec<(Range<usize>, usize)>, s: Sizes) -> usize {
    let mut n = 0;
    while n < MAX_COMBINES
        && let Some(run) = to_combine(&spans, s)
    {
        let range = spans[run.start].0.start..spans[run.end - 1].0.end;
        spans.splice(run, [(range, s.length)]);
        n += 1;
    }
    n
}

/// The summarizer's instructions, with `{{char}}`, `{{user}}` and
/// `{{group}}` filled in.
fn instructions(template: &str, ctx: &PromptContext) -> String {
    let names = ctx.names();
    let char_name = shima_protocol::chat::join_names(names.iter().copied());
    let mut env =
        MapEnv::new(Uuid::new_v4().as_u64_pair().0).with("char", &char_name).with("user", &ctx.playing.name);
    set_group(&mut env, &char_name, &ctx.group_names());
    render(template, &mut env, RenderMode::Prompt).trim().to_owned()
}

impl Actor {
    /// The messages' tokens, as the prompt counts them (none for hidden
    /// ones, which it doesn't send).
    fn message_costs(&self, ctx: &PromptContext) -> Vec<usize> {
        self.chat
            .messages
            .iter()
            .map(
                |m| {
                    if m.hidden {
                        0
                    } else {
                        tokens::count(ctx.tokenizer, m.text()) + tokens::MESSAGE_OVERHEAD
                    }
                },
            )
            .collect()
    }

    /// Whether a stretch has a message to summarize: one not hidden.
    fn has_shown(&self, r: &Range<usize>) -> bool {
        self.chat.messages[r.clone()].iter().any(|m| !m.hidden)
    }

    /// The summaries standing on their own, with their tokens.
    fn sized_spans(&self, ctx: &PromptContext) -> Vec<(Range<usize>, usize, Uuid)> {
        self.chat
            .summary_spans()
            .iter()
            .map(|s| (s.range(), tokens::count(ctx.tokenizer, s.summary.text()), s.summary.id))
            .collect()
    }

    /// What an automatic run would summarize now (see [`lazy_range`]).
    fn lazy(&self, ctx: &PromptContext, prompt: &AssembledPrompt) -> Option<Range<usize>> {
        if prompt.uncovered_dropped == 0 {
            return None;
        }
        let costs = self.message_costs(ctx);
        let n = costs.len();
        // Where the messages sent start.
        let cut = prompt
            .parts
            .iter()
            .filter_map(|p| match p.source {
                PartSource::History { index } => Some(index),
                _ => None,
            })
            .min()
            .unwrap_or(n);
        lazy_range(&self.chat.summary_gaps(n), &costs, cut, Sizes::of(ctx).content)
            .filter(|r| self.has_shown(r))
    }

    /// Rewrite `id` if it's out of date, or cut short and `sent` (the
    /// prompt has it); its parts first, as it's written from them.
    fn rewrites(&self, id: Uuid, sent: bool, jobs: &mut Vec<Job>) {
        let Some(s) = self.chat.summary(id) else { return };
        for part in &s.parts {
            self.rewrites(*part, false, jobs);
        }
        let job = Job::Refresh { id };
        let state = self.chat.summary_state(s);
        if (state == SummaryState::Stale || (sent && s.cut_off())) && !jobs.contains(&job) {
            jobs.push(job);
        }
    }

    /// What fixing the summaries would write, combining aside: rewrites of
    /// those sent that are out of date or cut short, then summaries of what
    /// the prompt would leave out, in order.
    fn fix_jobs(&self, ctx: &PromptContext, prompt: &AssembledPrompt) -> Vec<Job> {
        let mut jobs = Vec::new();
        for id in &prompt.summaries_sent {
            self.rewrites(*id, true, &mut jobs);
        }
        if prompt.uncovered_dropped > 0 {
            let costs = self.message_costs(ctx);
            let gaps = |cut| self.chat.summary_gaps(cut);
            let pieces =
                to_cover(gaps, &costs, prompt.history_room, prompt.breakdown.summaries, Sizes::of(ctx));
            let id = |i: usize| self.chat.messages[i].id;
            jobs.extend(
                pieces
                    .into_iter()
                    .filter(|r| self.has_shown(r))
                    .map(|r| Job::New { from: id(r.start), to: id(r.end - 1) }),
            );
        }
        jobs
    }

    /// What fixing the summaries takes, if they need it (for the preview).
    pub(super) async fn summary_fix(
        &self,
        user: &UserInfo,
        ctx: &PromptContext,
        prompt: &AssembledPrompt,
    ) -> Option<SummaryFix> {
        if !prompt.summary_block {
            return None;
        }
        let jobs = self.fix_jobs(ctx, prompt);
        let s = Sizes::of(ctx);
        // The summaries once those are written, new ones at their longest.
        let mut spans: Vec<(Range<usize>, usize)> =
            self.sized_spans(ctx).into_iter().map(|(r, t, _)| (r, t)).collect();
        for job in &jobs {
            if let Job::New { from, to } = job
                && let (Some(a), Some(b)) = (self.chat.index_of(*from), self.chat.index_of(*to))
            {
                spans.push((a..b + 1, s.length));
            }
        }
        spans.sort_by_key(|(r, _)| r.start);
        let requests = jobs.len() + combines(spans, s);
        if requests == 0 {
            return None;
        }
        let with = match self.summary_connection(user).await {
            Ok((_, model, connection, _)) => format!("{connection} · {model}"),
            Err(_) => String::new(),
        };
        Some(SummaryFix { requests, with })
    }

    /// Write these summaries, one after another, once the one being
    /// written (if any) is done; then combine them as needed.
    fn queue_summaries(&mut self, user: &UserInfo, jobs: Vec<Job>, auto: bool) {
        self.summary_jobs = Some(Jobs { user: user.clone(), queue: jobs.into(), auto, combines: 0 });
    }

    /// Handle a command about writing summaries.
    pub(super) async fn summary_command(
        &mut self,
        user: &UserInfo,
        command: ChatCommand,
    ) -> Result<(), String> {
        if let ChatCommand::StopSummarizing = command {
            self.stop_summarizing();
            return Ok(());
        }
        if self.summary.is_some() || self.summary_jobs.is_some() {
            return Err("Summaries are being written already.".into());
        }
        let speaker = self.next_speaker().ok_or("This chat has no character.")?;
        let ctx = self.prompt_context(user, None, speaker).await?;
        self.summary_connection(user).await?;
        let jobs = match command {
            ChatCommand::FixSummaries => {
                let prompt = self.assemble(&ctx, GenerationKind::New);
                if !prompt.summary_block {
                    return Err("The preset has no Summaries block, so summaries aren't sent.".into());
                }
                let jobs = self.fix_jobs(&ctx, &prompt);
                let sized: Vec<_> = self.sized_spans(&ctx).into_iter().map(|(r, t, _)| (r, t)).collect();
                if jobs.is_empty() && to_combine(&sized, Sizes::of(&ctx)).is_none() {
                    return Err("The summaries need nothing.".into());
                }
                jobs
            }
            ChatCommand::RefreshSummary { id } => {
                self.chat.summary(id).ok_or(super::NO_SUMMARY)?;
                vec![Job::Refresh { id }]
            }
            _ => return Ok(()),
        };
        // Doing it by hand starts automatic summaries again.
        self.auto_paused = false;
        self.queue_summaries(user, jobs, false);
        Ok(())
    }

    /// After a reply: summarize what the next prompt would leave out, if
    /// anything (see [`lazy_range`]).
    pub(super) async fn auto_summarize(&mut self, user: &UserInfo) {
        if self.auto_paused || self.summary.is_some() || self.summary_jobs.is_some() {
            return;
        }
        let Some(speaker) = self.next_speaker() else { return };
        let Ok(ctx) = self.prompt_context(user, None, speaker).await else { return };
        if !ctx.preset.summaries.auto {
            return;
        }
        let prompt = self.assemble(&ctx, GenerationKind::New);
        if !prompt.summary_block {
            return;
        }
        if let Some(r) = self.lazy(&ctx, &prompt) {
            let id = |i: usize| self.chat.messages[i].id;
            let job = Job::New { from: id(r.start), to: id(r.end - 1) };
            self.queue_summaries(user, vec![job], true);
        }
    }

    /// The connection and model that write summaries.
    async fn summary_connection(
        &self,
        user: &UserInfo,
    ) -> Result<(shima_providers::Endpoint, String, String, ProviderKind), String> {
        let state = &self.state;
        let settings = state.settings.get(user.id).await;
        let connections = state.connections.list().await;
        let connection = settings
            .summary_connection_id
            .and_then(|id| connections.iter().find(|c| c.id == id))
            .or_else(|| super::super::choice::connection(&settings, &connections))
            .ok_or("Choose a connection in Settings first.")?;
        let (endpoint, model) = state.connections.endpoint(connection.id).await.map_err(|e| e.to_string())?;
        let model = settings.summary_model.clone().unwrap_or(model);
        if model.is_empty() {
            return Err(format!("Choose a model for the connection \"{}\" first.", connection.name));
        }
        Ok((endpoint, model, connection.name.clone(), connection.provider))
    }

    /// Messages `range` as the summarizer reads them: `Name: text`, as
    /// the prompt's regex scripts leave them.
    fn transcript(&self, ctx: &PromptContext, range: Range<usize>) -> String {
        let (rules, mut env) = ctx.rules();
        let n = self.chat.messages.len();
        let mut lines = Vec::new();
        for i in range {
            let m = &self.chat.messages[i];
            if m.hidden {
                continue;
            }
            let text = rules.apply(m.text(), Purpose::Prompt, m.author.is_character(), n - 1 - i, &mut env);
            let text = text.trim();
            if !text.is_empty() {
                lines.push(match m.author {
                    Author::System => text.to_owned(),
                    _ => format!("{}: {text}", m.author.name()),
                });
            }
        }
        lines.join("\n\n")
    }

    /// The summaries' texts, oldest first, for condensing.
    fn joined(&self, parts: &[Uuid]) -> Option<String> {
        let texts: Option<Vec<&str>> =
            parts.iter().map(|p| self.chat.summary(*p).map(Summary::text)).collect();
        Some(texts?.join("\n\n"))
    }

    /// Start writing the next summary, if there's one to write; when there
    /// isn't, combine summaries while they need it, and then say it's over.
    pub(super) async fn next_summary_job(&mut self) {
        while let Some(mut jobs) = self.summary_jobs.take() {
            let user = jobs.user.clone();
            let Some(job) = jobs.queue.pop_front() else {
                if jobs.combines < MAX_COMBINES
                    && let Some(job) = self.combine_job(&user).await
                {
                    jobs.combines += 1;
                    jobs.queue.push_back(job);
                    self.summary_jobs = Some(jobs);
                    continue;
                }
                return self.summaries_done(&user, jobs.auto, None).await;
            };
            let left = jobs.queue.len();
            let auto = jobs.auto;
            self.summary_jobs = Some(jobs);
            match self.start_summary(&user, job, left).await {
                Ok(true) => return,
                Ok(false) => {}
                Err(e) => {
                    self.summary_jobs = None;
                    return self.summaries_done(&user, auto, Some(e)).await;
                }
            }
        }
    }

    /// Past the room for summaries, the oldest are combined into one (see
    /// [`to_combine`]).
    async fn combine_job(&self, user: &UserInfo) -> Option<Job> {
        let ctx = self.prompt_context(user, None, self.next_speaker()?).await.ok()?;
        let spans = self.sized_spans(&ctx);
        let sized: Vec<(Range<usize>, usize)> = spans.iter().map(|(r, t, _)| (r.clone(), *t)).collect();
        let pick = to_combine(&sized, Sizes::of(&ctx))?;
        Some(Job::Condense { parts: spans[pick].iter().map(|(_, _, id)| *id).collect() })
    }

    /// Start writing a summary: false if there's nothing to write any more
    /// (its messages are gone).
    async fn start_summary(&mut self, user: &UserInfo, job: Job, left: usize) -> Result<bool, String> {
        let speaker = self.next_speaker().ok_or("This chat has no character.")?;
        let ctx = self.prompt_context(user, None, speaker).await?;
        let (endpoint, model, connection, provider) = self.summary_connection(user).await?;
        let chat = &self.chat;
        let (from, to, parts, refresh) = match &job {
            Job::New { from, to } => (*from, *to, Vec::new(), None),
            Job::Refresh { id } => {
                let Some(s) = chat.summary(*id) else { return Ok(false) };
                (s.from, s.to, s.parts.clone(), Some(*id))
            }
            Job::Condense { parts } => {
                let (Some(first), Some(last)) = (
                    parts.first().and_then(|p| chat.summary(*p)),
                    parts.last().and_then(|p| chat.summary(*p)),
                ) else {
                    return Ok(false);
                };
                (first.from, last.to, parts.clone(), None)
            }
        };
        let probe = Summary { id: Uuid::nil(), from, to, versions: Vec::new(), active: 0, parts };
        let Some(range) = chat.summary_range(&probe) else { return Ok(false) };
        let Some(fingerprint) = chat.summary_fingerprint(&probe) else { return Ok(false) };
        let text = if probe.parts.is_empty() {
            self.transcript(&ctx, range.clone())
        } else {
            let Some(text) = self.joined(&probe.parts) else { return Ok(false) };
            text
        };
        if text.trim().is_empty() {
            return Ok(false);
        }
        let system = instructions(&ctx.preset.summaries.prompt, &ctx);
        let length = Sizes::of(&ctx).length;
        // It has to fit the context, with the longest summary.
        let need = tokens::count(ctx.tokenizer, &system)
            + tokens::count(ctx.tokenizer, &text)
            + 2 * tokens::MESSAGE_OVERHEAD
            + length;
        let context = ctx.preset.sampling.context_tokens as usize;
        if need > context {
            let what = if probe.parts.is_empty() {
                format!("messages #{}–#{}", range.start, range.end - 1)
            } else {
                format!("{} summaries", probe.parts.len())
            };
            return Err(format!(
                "A summary of {what} needs about {need} tokens with the instructions and the longest summary: \
                 more than the preset's context size ({context})."
            ));
        }
        let request = ChatRequest {
            model: model.clone(),
            messages: vec![
                ChatMessage { role: Role::System, content: system },
                ChatMessage { role: Role::User, content: text },
            ],
            sampling: Sampling {
                max_tokens: Some(u32::try_from(length).unwrap_or(u32::MAX)),
                ..Sampling::default()
            },
            options: ReplyOptions::default(),
        };
        let logs = self.state.logs.clone();
        let target = Target { connection: &connection, provider, model: &model };
        let log = logs.start(user.id, LogWhat::Summary { chat_id: self.id() }, &target);
        let http = self.state.http.clone();
        let (tx, rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let mut ignore = |_| {};
            let mut tap = |wire: Wire<'_>| logs.tap(log, wire);
            let result =
                shima_providers::stream_chat(&http, &endpoint, &request, &mut ignore, &mut tap).await;
            let _ = tx.send(result.map_err(|e| e.to_string()));
        });
        let summarizing = Summarizing {
            from,
            to,
            refresh,
            condensing: matches!(job, Job::Condense { .. }),
            left,
            started_at: now_ms(),
        };
        let chat_id = self.id();
        self.broadcast(&ServerMsg::SummaryStarted { chat_id, summarizing: summarizing.clone() });
        self.summary = Some(SummaryRun {
            job,
            summarizing,
            fingerprint,
            rx,
            task,
            log,
            started: Instant::now(),
            connection,
            provider,
            model,
        });
        Ok(true)
    }

    /// The summary being written is back.
    pub(super) async fn on_summary(&mut self, result: Result<Completion, String>) {
        let Some(run) = self.summary.take() else { return };
        let state = match &result {
            Ok(_) => LogState::Done,
            Err(e) => LogState::Failed { error: e.clone() },
        };
        self.state.logs.finish(run.log, state);
        let user = self.summary_jobs.as_ref().map(|j| j.user.clone());
        let error = match result {
            Ok(c) if !c.text.trim().is_empty() => {
                let version = SummaryVersion {
                    text: c.text.trim().to_owned(),
                    fingerprint: run.fingerprint,
                    created_at: now_ms(),
                    gen_info: Some(GenInfo {
                        connection: run.connection,
                        model: run.model,
                        provider: Some(run.provider),
                        finish_reason: c.finish_reason,
                        stopped: false,
                        usage: c.usage,
                        elapsed_ms: millis(run.started.elapsed()),
                        reasoning_ms: None,
                    }),
                    edited: false,
                };
                let s = &run.summarizing;
                let op = match run.job {
                    Job::Refresh { id } => ChatOp::SummaryVersionAdded { id, version },
                    Job::New { .. } | Job::Condense { .. } => {
                        let parts = match run.job {
                            Job::Condense { parts } => parts,
                            _ => Vec::new(),
                        };
                        let summary = Summary {
                            id: Uuid::new_v4(),
                            from: s.from,
                            to: s.to,
                            versions: vec![version],
                            active: 0,
                            parts,
                        };
                        ChatOp::SummaryAdded { summary }
                    }
                };
                self.commit(vec![op], user.as_ref().map(|u| u.id)).await.err()
            }
            Ok(_) => Some("The model returned an empty summary.".to_owned()),
            Err(e) => Some(format!("Writing a summary failed: {e}")),
        };
        if let Some(error) = error {
            let jobs = self.summary_jobs.take();
            if let Some(jobs) = jobs {
                self.summaries_done(&jobs.user, jobs.auto, Some(error)).await;
            } else {
                let chat_id = self.id();
                self.broadcast(&ServerMsg::SummaryEnded { chat_id, error: Some(error) });
            }
        }
    }

    /// Stop writing summaries: the one being written is dropped.
    fn stop_summarizing(&mut self) {
        self.summary_jobs = None;
        if let Some(run) = self.summary.take() {
            run.task.abort();
            self.state.logs.finish(run.log, LogState::Stopped);
            let chat_id = self.id();
            self.broadcast(&ServerMsg::SummaryEnded { chat_id, error: None });
        }
    }

    /// No more summaries to write. An automatic run after which the next
    /// prompt still leaves out what it should have covered pauses automatic
    /// summaries, so they don't run after every reply for nothing.
    async fn summaries_done(&mut self, user: &UserInfo, auto: bool, mut error: Option<String>) {
        if auto
            && error.is_none()
            && let Some(speaker) = self.next_speaker()
            && let Ok(ctx) = self.prompt_context(user, None, speaker).await
            && self.lazy(&ctx, &self.assemble(&ctx, GenerationKind::New)).is_some()
        {
            self.auto_paused = true;
            error = Some(PAUSED.to_owned());
        }
        let chat_id = self.id();
        self.broadcast(&ServerMsg::SummaryEnded { chat_id, error });
    }

    /// Between messages: once no summary is being written, the commands
    /// that waited for one go ahead, then the next summary starts.
    pub(super) async fn pump(&mut self) {
        if self.summary.is_some() {
            return;
        }
        while let Some(w) = self.waiting.pop_front() {
            let error = self.command(&w.user, w.command).await.err();
            let _ = w.outbox.send(ServerMsg::CommandResult { request_id: w.request_id, error });
        }
        if self.summary_jobs.is_some() {
            self.next_summary_job().await;
        }
    }

    /// What's being written, for a new watcher.
    pub(super) fn summarizing(&self) -> Option<Summarizing> {
        self.summary.as_ref().map(|r| r.summarizing.clone())
    }

    /// Stop for good.
    pub(super) fn drop_summaries(&mut self) {
        self.summary_jobs = None;
        if let Some(run) = self.summary.take() {
            run.task.abort();
        }
    }
}

const PAUSED: &str = "Automatic summaries are paused in this chat: the last one didn't make room for the \
    messages left out. Fixing the summaries starts them again.";

#[cfg(test)]
mod tests {
    use super::*;

    const S: Sizes = Sizes { content: 100, length: 20, total: 50 };

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // lists of one gap
    fn automatic_runs_cover_what_was_just_left_out_and_on() {
        let costs = [10; 100];
        let all = vec![0..100];
        // A chat that just outgrew the prompt: from the start, a summary's
        // worth.
        assert_eq!(lazy_range(&all, &costs, 1, 100), Some(0..10));
        // After the summary before, from where it ends, however many were
        // left out since (if a summary's worth at most).
        let gaps = vec![20..100];
        assert_eq!(lazy_range(&gaps, &costs, 23, 100), Some(20..30));
        assert_eq!(lazy_range(&gaps, &costs, 30, 100), Some(20..30));
        // A long chat that was never summarized (imported): only from the
        // newest left out, not the backlog before it.
        assert_eq!(lazy_range(&all, &costs, 90, 100), Some(89..99));
        // Never the newest message.
        assert_eq!(lazy_range(&all, &costs, 95, 100), Some(94..99));
        // Nothing when what's left out is summarized, or nothing is.
        assert_eq!(lazy_range(&gaps, &costs, 20, 100), None);
        assert_eq!(lazy_range(&gaps, &costs, 0, 100), None);
    }

    #[test]
    fn long_stretches_are_split_evenly() {
        let costs = [10; 25];
        assert_eq!(split(0..25, &costs, 100), [0..9, 9..17, 17..25]);
        assert_eq!(split(3..5, &costs, 100), vec![3..5]);
        assert_eq!(split(0..1, &costs, 5), vec![0..1]);
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // lists of one gap
    fn fixing_covers_only_what_the_prompt_leaves_out() {
        let costs = [10; 100];
        let s = Sizes { content: 250, ..S };
        // No summaries: room for 30 messages, less what the summaries will
        // take once written (at most their room, 50: 5 messages).
        let none = |cut: usize| vec![0..cut];
        assert_eq!(to_cover(none, &costs, 300, 0, s), [0..25, 25..50, 50..75]);
        // A summary already covers 0..40 (and is sent): only the rest of
        // what's left out is new work.
        let after = |cut: usize| if cut > 40 { vec![40..cut] } else { vec![] };
        assert_eq!(to_cover(after, &costs, 300, 20, s), [40..58, 58..75]);
        // Smaller pieces, more of them, but never past what their room
        // leaves out.
        let pieces = to_cover(none, &costs, 300, 0, Sizes { content: 50, ..S });
        assert_eq!((pieces.len(), pieces.last().unwrap().end), (15, 75), "{pieces:?}");
        // Nothing left out, nothing to do.
        assert!(to_cover(|_| vec![], &costs, 2000, 0, S).is_empty());
    }

    #[test]
    fn the_oldest_summaries_in_a_row_are_combined_as_few_as_will_do() {
        let spans = [(0..5, 20), (5..9, 20), (9..12, 20), (20..30, 20)];
        // 80 tokens with room for 50: the oldest two (40) become one (20):
        // 60, still over: so three.
        assert_eq!(to_combine(&spans, S), Some(0..3));
        assert_eq!(to_combine(&spans, Sizes { total: 100, ..S }), None);
        assert_eq!(to_combine(&spans, Sizes { total: 65, ..S }), Some(0..2));
        // Not across a stretch no summary covers, nor past what one request
        // holds; and only when it shrinks them.
        let apart = [(0..5, 30), (6..9, 30), (9..12, 30), (12..14, 30)];
        assert_eq!(to_combine(&apart, Sizes { content: 60, ..S }), Some(1..3));
        assert_eq!(to_combine(&[(0..5, 5), (5..9, 5), (20..30, 60)], S), None);
        // Rounds of it, counted for the estimate.
        assert_eq!(combines(spans.to_vec(), S), 1);
        let many: Vec<_> = (0..10).map(|i| (i * 5..i * 5 + 5, 20)).collect();
        assert_eq!(combines(many, S), 2);
    }
}
