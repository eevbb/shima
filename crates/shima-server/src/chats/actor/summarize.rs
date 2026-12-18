//! Writing summaries: which messages each covers, the request that writes
//! it, and the jobs that run alongside replies, one summary at a time.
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
    Author, ChatCommand, ChatOp, GenInfo, GenerationKind, MessageId, Summarizing, Summary, SummaryScope,
    SummaryState, SummaryVersion,
};
use shima_protocol::connections::ProviderKind;
use shima_protocol::logs::{LogState, LogWhat};
use shima_protocol::presets::AssembledPrompt;
use shima_protocol::ws::ServerMsg;
use shima_providers::{ChatMessage, ChatRequest, Completion, ReplyOptions, Sampling, Wire};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use uuid::Uuid;

use super::{Actor, Outbox, PromptContext, millis};
use crate::logs::Target;
use crate::users::now_ms;

/// A summary covers at most about this many times its own length.
const RATIO: usize = 16;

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
    /// For an automatic run: the messages left out with no summary before
    /// it, to tell whether it helped.
    auto: Option<usize>,
    /// Whether condensing was considered once the rest were written.
    condensed: bool,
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

/// The tokens of the messages a summary of `words` words may cover: about
/// `RATIO` times its length, and what fits in one request.
fn chunk(words: u32, request_room: usize) -> usize {
    let own = words as usize * 4 / 3;
    (own * RATIO).min(request_room).max(1)
}

/// Where the recent messages kept word for word start: the newest that
/// fill `keep_recent` percent of `room` (the newest at least).
fn keep_from(costs: &[usize], room: usize, keep_recent: u8) -> usize {
    let keep = room * usize::from(keep_recent.min(100)) / 100;
    let (mut at, mut sum) = (costs.len(), 0);
    while at > 0 {
        let cost = costs[at - 1];
        if sum + cost > keep && at < costs.len() {
            break;
        }
        sum += cost;
        at -= 1;
    }
    at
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

/// What the automatic summary covers: what's just been left out of the
/// prompt (from `cut` back, up to half a summary's worth), and on from
/// there, short of the recent messages, so there's room before the next.
/// Older stretches no summary covers are left alone. Nothing if the
/// message just left out is summarized already.
fn next_range(
    gaps: &[Range<usize>],
    costs: &[usize],
    cut: usize,
    keep: usize,
    chunk: usize,
) -> Option<Range<usize>> {
    let last_out = cut.checked_sub(1)?;
    let gap = gaps.iter().find(|g| g.contains(&last_out))?;
    let start = back(costs, gap.start, cut, chunk / 2);
    let end = forward(costs, start, gap.end.min(keep.max(cut)), chunk).max(cut);
    Some(start..end)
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

/// Which summaries to condense into one, once they take more than `limit`
/// tokens: the oldest that follow on from each other, until they're half
/// of all (two at least). `spans` are the summaries' ranges and tokens.
fn to_condense(spans: &[(Range<usize>, usize)], limit: usize) -> Option<Range<usize>> {
    let total: usize = spans.iter().map(|(_, t)| t).sum();
    if total <= limit {
        return None;
    }
    let mut i = 0;
    while i + 1 < spans.len() {
        let mut j = i + 1;
        let mut sum = spans[i].1;
        while j < spans.len() && spans[j].0.start == spans[j - 1].0.end && sum < total / 2 {
            sum += spans[j].1;
            j += 1;
        }
        if j - i >= 2 {
            return Some(i..j);
        }
        i = j;
    }
    None
}

/// The summarizer's instructions, with `{{words}}`, `{{char}}`, `{{user}}`
/// and `{{group}}` filled in.
fn instructions(template: &str, words: u32, ctx: &PromptContext) -> String {
    let names = ctx.names();
    let char_name = shima_protocol::chat::join_names(names.iter().copied());
    let mut env = MapEnv::new(Uuid::new_v4().as_u64_pair().0)
        .with("char", &char_name)
        .with("user", &ctx.playing.name)
        .with("words", words.to_string());
    set_group(&mut env, &char_name, &ctx.group_names());
    render(template, &mut env, RenderMode::Prompt).trim().to_owned()
}

impl Actor {
    /// The messages' tokens, as the prompt counts them.
    fn message_costs(&self, ctx: &PromptContext) -> Vec<usize> {
        self.chat
            .messages
            .iter()
            .map(|m| tokens::count(ctx.tokenizer, m.text()) + tokens::MESSAGE_OVERHEAD)
            .collect()
    }

    /// The summaries to write for `scope`.
    fn plan_summaries(
        &self,
        ctx: &PromptContext,
        prompt: &AssembledPrompt,
        scope: SummaryScope,
    ) -> Result<Vec<Job>, String> {
        let s = &ctx.preset.summaries;
        let costs = self.message_costs(ctx);
        let n = costs.len();
        let out = reply_tokens(ctx);
        let request_room = (prompt.context_tokens as usize).saturating_sub(out + 500);
        let chunk = chunk(s.words, request_room);
        let keep = keep_from(&costs, prompt.history_room, s.keep_recent);
        let ranges = match scope {
            SummaryScope::Next => {
                let cut = n - prompt.history_used.min(n);
                next_range(&self.chat.summary_gaps(n), &costs, cut, keep, chunk).into_iter().collect()
            }
            SummaryScope::Everything => {
                let ranges: Vec<_> =
                    self.chat.summary_gaps(keep).into_iter().flat_map(|g| split(g, &costs, chunk)).collect();
                if ranges.is_empty() {
                    return Err("Everything but the recent messages is summarized already.".into());
                }
                ranges
            }
            SummaryScope::UpTo { message_id } => {
                let at = self.chat.index_of(message_id).ok_or("That message no longer exists.")?;
                let gaps = self.chat.summary_gaps(at + 1);
                let gap = gaps
                    .into_iter()
                    .find(|g| g.contains(&at))
                    .ok_or("That message is summarized already.")?;
                split(gap, &costs, chunk)
            }
        };
        let id = |i: usize| self.chat.messages[i].id;
        Ok(ranges.into_iter().map(|r| Job::New { from: id(r.start), to: id(r.end - 1) }).collect())
    }

    /// Write these summaries, one after another, once the one being
    /// written (if any) is done.
    pub(super) fn queue_summaries(&mut self, user: &UserInfo, jobs: Vec<Job>, auto: Option<usize>) {
        self.summary_jobs = Some(Jobs { user: user.clone(), queue: jobs.into(), auto, condensed: false });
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
            ChatCommand::Summarize { scope } => {
                let prompt = self.assemble(&ctx, GenerationKind::New);
                let jobs = self.plan_summaries(&ctx, &prompt, scope)?;
                if jobs.is_empty() {
                    return Err("Nothing is being left out that isn't summarized.".into());
                }
                jobs
            }
            ChatCommand::RefreshSummary { id } => {
                self.chat.summary(id).ok_or(super::NO_SUMMARY)?;
                vec![Job::Refresh { id }]
            }
            ChatCommand::RefreshStale => {
                // Condensed ones last: they're written from the others.
                let stale = |condensed: bool| {
                    self.chat
                        .header
                        .summaries
                        .iter()
                        .filter(move |s| s.parts.is_empty() != condensed)
                        .filter(|s| self.chat.summary_state(s) == SummaryState::Stale)
                        .map(|s| Job::Refresh { id: s.id })
                };
                let jobs: Vec<Job> = stale(false).chain(stale(true)).collect();
                if jobs.is_empty() {
                    return Err("No summary is out of date.".into());
                }
                jobs
            }
            _ => return Ok(()),
        };
        // Doing it by hand starts automatic summaries again.
        self.auto_paused = false;
        self.queue_summaries(user, jobs, None);
        Ok(())
    }

    /// After a reply: summarize what it pushed out of the prompt.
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
        if !prompt.summary_block || prompt.uncovered_dropped == 0 {
            return;
        }
        match self.plan_summaries(&ctx, &prompt, SummaryScope::Next) {
            Ok(jobs) if !jobs.is_empty() => self.queue_summaries(user, jobs, Some(prompt.uncovered_dropped)),
            _ => {}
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
    /// isn't, consider condensing, and then say it's over.
    pub(super) async fn next_summary_job(&mut self) {
        while let Some(mut jobs) = self.summary_jobs.take() {
            let user = jobs.user.clone();
            let Some(job) = jobs.queue.pop_front() else {
                if !jobs.condensed {
                    jobs.condensed = true;
                    if let Some(job) = self.condense_job(&user).await {
                        jobs.queue.push_back(job);
                    }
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

    /// Past the preset's share of the context, the oldest summaries are
    /// condensed into one.
    async fn condense_job(&self, user: &UserInfo) -> Option<Job> {
        let ctx = self.prompt_context(user, None, self.next_speaker()?).await.ok()?;
        let spans = self.chat.summary_spans();
        let sized: Vec<(Range<usize>, usize)> =
            spans.iter().map(|s| (s.range(), tokens::count(ctx.tokenizer, s.summary.text()))).collect();
        let limit =
            ctx.preset.sampling.context_tokens as usize * usize::from(ctx.preset.summaries.budget) / 100;
        let pick = to_condense(&sized, limit)?;
        Some(Job::Condense { parts: spans[pick].iter().map(|s| s.summary.id).collect() })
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
            self.transcript(&ctx, range)
        } else {
            let Some(text) = self.joined(&probe.parts) else { return Ok(false) };
            text
        };
        if text.trim().is_empty() {
            return Ok(false);
        }
        let s = &ctx.preset.summaries;
        let request = ChatRequest {
            model: model.clone(),
            messages: vec![
                ChatMessage { role: Role::System, content: instructions(&s.prompt, s.words, &ctx) },
                ChatMessage { role: Role::User, content: text },
            ],
            sampling: Sampling {
                max_tokens: Some(u32::try_from(reply_tokens(&ctx)).unwrap_or(u32::MAX)),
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

    /// No more summaries to write. An automatic run that didn't summarize
    /// anything left out pauses automatic summaries, so they don't run
    /// after every reply for nothing.
    async fn summaries_done(&mut self, user: &UserInfo, auto: Option<usize>, mut error: Option<String>) {
        if let (Some(before), None) = (auto, &error)
            && let Some(speaker) = self.next_speaker()
            && let Ok(ctx) = self.prompt_context(user, None, speaker).await
            && self.assemble(&ctx, GenerationKind::New).uncovered_dropped >= before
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

const PAUSED: &str = "Automatic summaries are paused in this chat: the last one didn't make up for the \
    messages left out. Summarize by hand to start them again.";

/// The longest a summary may be, in tokens: twice the words asked for, or
/// the preset's longest reply if that's more (for models that reason).
fn reply_tokens(ctx: &PromptContext) -> usize {
    (ctx.preset.summaries.words as usize * 2).max(ctx.preset.sampling.max_tokens as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_messages_are_kept() {
        let costs = [10; 10];
        assert_eq!(keep_from(&costs, 100, 50), 5);
        assert_eq!(keep_from(&costs, 100, 0), 9, "the newest at least");
        assert_eq!(keep_from(&costs, 1000, 50), 0);
    }

    #[test]
    #[allow(clippy::single_range_in_vec_init)] // lists of one gap
    fn the_next_summary_covers_what_was_just_left_out_and_on() {
        let costs = [10; 100];
        let all = vec![0..100];
        // A chat that just outgrew the prompt: from the start, a summary's
        // worth, short of the recent messages.
        assert_eq!(next_range(&all, &costs, 1, 60, 200), Some(0..20));
        assert_eq!(next_range(&all, &costs, 1, 10, 200), Some(0..10));
        // A long chat that was never summarized (imported): only what's
        // just left out, not everything before.
        assert_eq!(next_range(&all, &costs, 90, 95, 200), Some(80..95));
        // After the summary before, from where it ends.
        let gaps = vec![20..100];
        assert_eq!(next_range(&gaps, &costs, 25, 60, 200), Some(20..40));
        // Nothing when what's left out is summarized.
        assert_eq!(next_range(&gaps, &costs, 20, 60, 200), None);
        assert_eq!(next_range(&gaps, &costs, 0, 60, 200), None);
        // It always reaches the cut.
        assert_eq!(next_range(&all, &costs, 30, 10, 100), Some(25..30));
    }

    #[test]
    fn long_stretches_are_split_evenly() {
        let costs = [10; 25];
        assert_eq!(split(0..25, &costs, 100), [0..9, 9..17, 17..25]);
        assert_eq!(split(3..5, &costs, 100), vec![3..5]);
        assert_eq!(split(0..1, &costs, 5), vec![0..1]);
    }

    #[test]
    fn the_oldest_summaries_in_a_row_are_condensed() {
        let spans = [(0..5, 100), (5..9, 100), (9..12, 100), (20..30, 100)];
        assert_eq!(to_condense(&spans, 500), None);
        assert_eq!(to_condense(&spans, 300), Some(0..2));
        // Not across a stretch no summary covers.
        let apart = [(0..5, 100), (6..9, 100), (9..12, 100), (12..14, 100)];
        assert_eq!(to_condense(&apart, 300), Some(1..3));
        assert_eq!(to_condense(&[(0..5, 900), (6..9, 100)], 300), None);
    }

    #[test]
    fn a_summary_covers_up_to_sixteen_times_its_length() {
        assert_eq!(chunk(300, 100_000), 400 * RATIO);
        assert_eq!(chunk(300, 1000), 1000);
        assert_eq!(chunk(300, 0), 1);
    }
}
