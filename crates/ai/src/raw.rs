//! The raw agent stream (#547): what each agent was sent and what it sent back, in order and in
//! with caps (its messages, its tool calls with their JSON, the tool results it was given, and the
//! summaries that replaced older context), for someone who wants to see where a run's time and
//! tokens go without tailing logs.
//!
//! The record is kept in memory only and is never sent anywhere. It is capped (per entry, per
//! agent, and in the number of agents) and every text is redacted the way the journal redacts:
//! secret-named JSON fields by name ([`journal::redacted`]), and anything that looks like a
//! credential in text by its form ([`journal::scrubbed_line`]).
//!
//! Each agent has its own [`RawLog`]; [`RawStreams`] keeps one per agent, so the logs of agents
//! running at once never mix. Front ends hand it the events they already poll
//! ([`RawStreams::record`]) and the messages they send ([`RawStreams::record_sent`]), then read
//! the entries back: the GUI draws them, the CLI prints them.

use crate::AgentEvent;
use craft_anything_engine::journal;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{HashSet, VecDeque};
use std::ops::Range;
use std::time::Instant;

/// Longest text kept in one entry (bytes), a request aside. Longer text is cut, and the entry says so.
pub const ENTRY_BYTES: usize = 64 * 1024;
/// Most text kept for one agent (bytes), requests aside. The oldest entries go first.
pub const AGENT_BYTES: usize = 2 * 1024 * 1024;
/// Longest request kept in one entry (bytes): the system prompt, the tool list and the history.
pub const REQUEST_BYTES: usize = 2 * 1024 * 1024;
/// Most request text kept for one agent (bytes), beside [`AGENT_BYTES`]. The oldest requests go
/// first, and the newest one always stays.
pub const REQUESTS_BYTES: usize = 4 * 1024 * 1024;
/// Most non-request entries kept for one agent.
pub const AGENT_ENTRIES: usize = 4000;
/// Most requests kept for one agent, beside [`AGENT_ENTRIES`].
const REQUESTS_ENTRIES: usize = 1024;
/// Most agents kept at once. The one updated longest ago goes first.
pub const AGENTS: usize = 8;
/// How far back a tool's result looks for its call (entries).
const CALL_LOOKBACK: usize = 256;
/// What stands for a picture in a request's text.
const PICTURE: &str = "(picture left out)";

/// What an entry is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RawKind {
    /// A message the agent was sent.
    Sent,
    /// What one turn sent the service: the request's body, without its pictures.
    Request,
    /// Text the agent sent back.
    Received,
    /// A tool call the agent made, with its input as JSON.
    ToolCall,
    /// What a tool gave back: in full where the agent loop reports it, else its summary.
    ToolResult,
    /// A summary that replaced the oldest part of the conversation (a compaction).
    Summary,
    /// A status line, a permission asked, or a turn's token count.
    Note,
    Error,
}

/// The groups the Raw view filters by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RawFilter {
    Messages,
    ToolCalls,
    Results,
    Requests,
}

impl RawKind {
    pub fn filter(self) -> RawFilter {
        match self {
            RawKind::ToolCall => RawFilter::ToolCalls,
            RawKind::ToolResult => RawFilter::Results,
            RawKind::Request => RawFilter::Requests,
            RawKind::Sent | RawKind::Received | RawKind::Summary | RawKind::Note | RawKind::Error => RawFilter::Messages,
        }
    }

    /// A short label for the entry's header.
    pub fn label(self) -> &'static str {
        match self {
            RawKind::Sent => "Sent",
            RawKind::Request => "Request",
            RawKind::Received => "Received",
            RawKind::ToolCall => "Tool call",
            RawKind::ToolResult => "Tool result",
            RawKind::Summary => "Summary",
            RawKind::Note => "Note",
            RawKind::Error => "Error",
        }
    }
}

/// One entry of an agent's raw record. Its text is already redacted and within [`ENTRY_BYTES`]
/// ([`REQUEST_BYTES`] for a request).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RawEntry {
    /// Numbers entries in the order they were recorded, from 0, per agent.
    pub seq: u64,
    /// Milliseconds since this agent's record began.
    pub at_ms: u64,
    pub kind: RawKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub call_id: Option<String>,
    /// Whether the tool succeeded, for a tool result once it's known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
    pub text: String,
    /// The text was longer than its cap and only its start is kept.
    #[serde(default)]
    pub cut: bool,
}

/// Scrub the raw text, including JSON fragments in prose or inside encoded strings. A field
/// name is enough to redact its value, even when the rest of the value has been cut off.
pub fn scrub(mut text: &str) -> String {
    if text.starts_with("data:") && text.contains(";base64,") {
        return PICTURE.into();
    }
    if !text.contains('"') {
        return journal::scrubbed_line(text);
    }
    let mut out = String::with_capacity(text.len());
    let mut objects = Vec::<ObjectFields>::new();
    while let Some(at) = text.find(['"', '{', '}']) {
        let (plain, tail) = text.split_at(at);
        text = tail;
        if let Some(quoted) = text.strip_prefix('"') {
            let end = quote_end(quoted);
            let (string, rest) = text.split_at(end.map_or(text.len(), |n| n + 2));
            text = rest;
            if let Some(value) = text.trim_start().strip_prefix(':')
                && let Ok(name) = serde_json::from_str::<String>(string)
            {
                let value = value.trim_start();
                let replacement = journal::redacted(&Value::Object(serde_json::Map::from_iter([(name.clone(), Value::Null)])));
                let key = journal::scrubbed_line(&name);
                let key = objects.last_mut().map_or_else(|| key.clone(), |object| object.unique_key(&key));
                out.push_str(&journal::scrubbed_line(plain));
                out.push_str(&encode_string(&key));
                out.push_str(&text[..text.len() - value.len()]);
                text = value;
                if !replacement[&name].is_null() {
                    out.push_str(&replacement[&name].to_string());
                    text = &text[value_end(text)..];
                } else if let Some(object) = objects.last_mut() {
                    if name == "type" {
                        object.base64 |=
                            text.strip_prefix('"').and_then(quote_end).and_then(|n| serde_json::from_str::<String>(&text[..n + 2]).ok()).as_deref()
                                == Some("base64");
                    } else if name == "data"
                        && let Some(quoted) = text.strip_prefix('"')
                    {
                        let end = quote_end(quoted);
                        let (data, rest) = text.split_at(end.map_or(text.len(), |n| n + 2));
                        let start = out.len();
                        out.push_str(&scrub_string(data, end.is_some()));
                        object.data.push(start..out.len());
                        text = rest;
                    }
                }
            } else {
                let string = scrub_string(string, end.is_some());
                if objects.is_empty() && !plain.is_empty() {
                    out.push_str(&journal::scrubbed_line(&format!("{plain}{string}")));
                } else {
                    out.push_str(&journal::scrubbed_line(plain));
                    out.push_str(&string);
                }
            }
            continue;
        }

        out.push_str(&journal::scrubbed_line(plain));
        if text.starts_with('{') {
            objects.push(ObjectFields::default());
            out.push('{');
        } else {
            if let Some(object) = objects.pop() {
                object.omit_picture(&mut out);
            }
            out.push('}');
        }
        text = &text[1..];
    }
    out.push_str(&journal::scrubbed_line(text));
    for object in objects.into_iter().rev() {
        object.omit_picture(&mut out);
    }
    out
}

#[derive(Default)]
struct ObjectFields {
    keys: HashSet<String>,
    base64: bool,
    data: Vec<Range<usize>>,
}

impl ObjectFields {
    fn unique_key(&mut self, key: &str) -> String {
        let mut candidate = key.to_owned();
        let mut suffix = 2;
        while !self.keys.insert(candidate.clone()) {
            candidate = format!("{key} ({suffix})");
            suffix += 1;
        }
        candidate
    }

    fn omit_picture(self, out: &mut String) {
        if self.base64 {
            let picture = encode_string(PICTURE);
            for data in self.data.into_iter().rev() {
                out.replace_range(data, &picture);
            }
        }
    }
}

fn encode_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// Find the closing quote in the text after an opening quote, skipping escapes.
fn quote_end(text: &str) -> Option<usize> {
    let mut escaped = false;
    for (i, byte) in text.bytes().enumerate() {
        if escaped {
            escaped = false;
        } else if byte == b'\\' {
            escaped = true;
        } else if byte == b'"' {
            return Some(i);
        }
    }
    None
}

/// Skip one complete field value. A malformed or cut value consumes the remaining text.
fn value_end(text: &str) -> usize {
    let mut values = serde_json::Deserializer::from_str(text).into_iter::<serde::de::IgnoredAny>();
    if matches!(values.next(), Some(Ok(_))) { values.byte_offset() } else { text.len() }
}

/// Decode a quoted string before scrubbing its contents, then restore the enclosing escapes.
/// If a cut interrupted an escape and it cannot be decoded, omit that string.
fn scrub_string(string: &str, closed: bool) -> String {
    let content = &string[1..string.len() - usize::from(closed)];
    let decoded;
    let plain = if !content.contains('\\') {
        content
    } else {
        let encoded = if closed { string.to_string() } else { format!("{string}\"") };
        let Ok(text) = serde_json::from_str::<String>(&encoded) else {
            return encode_string("(redacted)");
        };
        decoded = text;
        &decoded
    };
    let scrubbed = scrub(plain);
    if scrubbed == plain {
        string.to_string()
    } else {
        let mut out = encode_string(&scrubbed);
        if !closed {
            out.pop();
        }
        out
    }
}

/// `input` as readable JSON, with secret-named fields and credential-looking text hidden.
pub fn scrub_json(input: &Value) -> String {
    scrub(&serde_json::to_string_pretty(input).unwrap_or_default())
}

/// What the raw stream shows of a request's body. The headers are never part of it.
pub fn request_text(body: &Value) -> String {
    let mut out = scrub_json(body);
    // The entry cuts it to size; this only bounds what waits to be recorded.
    cut_to(&mut out, REQUEST_BYTES.saturating_mul(2));
    out
}

/// `text` cut to at most `max` bytes at a character boundary; true when it was cut.
fn cut_to(text: &mut String, max: usize) -> bool {
    if text.len() <= max {
        return false;
    }
    let mut end = max;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text.truncate(end);
    true
}

/// Redacted and within `max` bytes. Text far over the limit is cut before it's scrubbed, so
/// scrubbing stays cheap; the final cut is well inside what was scrubbed, so a secret split by the
/// first cut never survives the second.
fn kept(text: &str, max: usize) -> (String, bool) {
    let mut raw = text.to_string();
    let pre_cut = cut_to(&mut raw, max.saturating_mul(2));
    let mut out = scrub(&raw);
    let cut = cut_to(&mut out, max) || pre_cut;
    (out, cut)
}

/// One agent's raw record.
#[derive(Debug)]
pub struct RawLog {
    agent: String,
    began: Instant,
    entries: VecDeque<RawEntry>,
    bytes: usize,
    /// How much of `bytes` is requests.
    request_bytes: usize,
    request_count: usize,
    dropped: u64,
    /// How many of `dropped` were requests.
    dropped_requests: u64,
    next_seq: u64,
    /// The reply being streamed: its entry's number and its text as received (unredacted, never
    /// shown or kept beyond this), scrubbed into the entry once per batch of events.
    reply: Option<(u64, String, bool)>,
}

impl RawLog {
    pub fn new(agent: &str) -> Self {
        Self {
            agent: agent.to_string(),
            began: Instant::now(),
            entries: VecDeque::new(),
            bytes: 0,
            request_bytes: 0,
            request_count: 0,
            dropped: 0,
            dropped_requests: 0,
            next_seq: 0,
            reply: None,
        }
    }

    pub fn agent(&self) -> &str {
        &self.agent
    }

    /// The entries kept, oldest first.
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &RawEntry> + ExactSizeIterator {
        self.entries.iter()
    }

    /// How many older entries were let go to stay within the caps.
    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// How many of the entries let go were requests.
    pub fn dropped_requests(&self) -> u64 {
        self.dropped_requests
    }

    /// Bytes of text kept.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The number of the reply still being streamed, whose text may still grow.
    pub fn open(&self) -> Option<u64> {
        self.reply.as_ref().map(|(seq, ..)| *seq)
    }

    /// A message the agent was sent.
    pub fn record_sent(&mut self, text: &str) {
        self.close_reply();
        self.push(RawKind::Sent, None, None, text);
    }

    /// Take in events polled from the agent's conversation, in order.
    pub fn record(&mut self, events: &[AgentEvent]) {
        let mut reply_grew = false;
        for e in events {
            match e {
                AgentEvent::TextDelta { text } => {
                    if self.reply.is_none() {
                        let seq = self.push(RawKind::Received, None, None, "");
                        self.reply = Some((seq, String::new(), false));
                    }
                    if let Some((_, buf, cut)) = self.reply.as_mut() {
                        buf.push_str(text);
                        *cut |= cut_to(buf, ENTRY_BYTES.saturating_mul(2));
                    }
                    reply_grew = true;
                }
                // A program's own stderr: for logs, not part of what the agent sends or receives.
                AgentEvent::Output { .. } => {}
                other => {
                    if reply_grew {
                        self.settle_reply();
                        reply_grew = false;
                    }
                    self.close_reply();
                    self.record_other(other);
                }
            }
        }
        if reply_grew {
            self.settle_reply();
        }
    }

    fn record_other(&mut self, e: &AgentEvent) {
        match e {
            // Plan usage is shown with the project's usage, not in the raw stream.
            AgentEvent::TextDelta { .. } | AgentEvent::Output { .. } | AgentEvent::PlanUsage { .. } => {}
            AgentEvent::Status { text } => {
                self.push(RawKind::Note, None, None, text);
            }
            AgentEvent::PlanUpdated { steps } => {
                self.push(RawKind::Note, None, None, &scrub_json(&serde_json::json!({"checklist": steps})));
            }
            AgentEvent::ToolStarted { call_id, tool, input } => {
                let text = scrub_json(input);
                self.push(RawKind::ToolCall, Some(tool.clone()), Some(call_id.clone()), &text);
            }
            AgentEvent::Raw { kind, call_id, text } => {
                let tool = call_id.as_ref().and_then(|id| self.call_tool(id));
                self.push(*kind, tool, call_id.clone(), text);
            }
            AgentEvent::ToolFinished { call_id, tool, ok, summary, .. } => {
                // The full result came first: mark it, rather than adding the summary after it.
                let full = self.entries.iter_mut().rev().take(CALL_LOOKBACK).find(|x| x.kind == RawKind::ToolResult && x.call_id.as_ref() == Some(call_id));
                match full {
                    Some(entry) => entry.ok = Some(*ok),
                    None => {
                        let seq = self.push(RawKind::ToolResult, Some(tool.clone()), Some(call_id.clone()), summary);
                        if let Some(entry) = self.entries.back_mut().filter(|x| x.seq == seq) {
                            entry.ok = Some(*ok);
                        }
                    }
                }
            }
            AgentEvent::ConsentNeeded { tool, title, .. } => {
                self.push(RawKind::Note, Some(tool.clone()), None, &format!("Asked permission: {title}"));
            }
            AgentEvent::TurnDone { backend, input_tokens, output_tokens, tokens_unknown, .. } => {
                let usage = if *tokens_unknown { "token count unknown".to_string() } else { format!("{input_tokens} tokens in, {output_tokens} out") };
                self.push(RawKind::Note, None, None, &format!("{backend}: turn done ({usage})"));
            }
            AgentEvent::Error { message, remediation, .. } => {
                let text = match remediation {
                    Some(r) => format!("{message}\n{r}"),
                    None => message.clone(),
                };
                self.push(RawKind::Error, None, None, &text);
            }
        }
    }

    /// The tool a call was made to, from its call entry.
    fn call_tool(&self, call_id: &str) -> Option<String> {
        self.entries
            .iter()
            .rev()
            .take(CALL_LOOKBACK)
            .find(|x| x.kind == RawKind::ToolCall && x.call_id.as_deref() == Some(call_id))
            .and_then(|x| x.tool.clone())
    }

    /// Scrub the streamed reply into its entry.
    fn settle_reply(&mut self) {
        let Some((seq, buf, pre_cut)) = self.reply.as_ref() else { return };
        let (text, cut) = kept(buf, ENTRY_BYTES);
        let cut = cut || *pre_cut;
        let seq = *seq;
        if let Some(entry) = self.entries.iter_mut().rev().find(|x| x.seq == seq) {
            self.bytes = self.bytes.saturating_sub(entry.text.len()).saturating_add(text.len());
            entry.text = text;
            entry.cut = cut;
        }
        self.trim(false);
    }

    fn close_reply(&mut self) {
        self.reply = None;
    }

    /// Add an entry; returns its number.
    fn push(&mut self, kind: RawKind, tool: Option<String>, call_id: Option<String>, text: &str) -> u64 {
        let request = kind == RawKind::Request;
        let (text, cut) = kept(text, if request { REQUEST_BYTES } else { ENTRY_BYTES });
        if request {
            self.request_bytes += text.len();
            self.request_count += 1;
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.saturating_add(1);
        let at_ms = u64::try_from(self.began.elapsed().as_millis()).unwrap_or(u64::MAX);
        self.bytes = self.bytes.saturating_add(text.len());
        self.entries.push_back(RawEntry { seq, at_ms, kind, tool, call_id, ok: None, text, cut });
        self.trim(request);
        seq
    }

    /// Each class pays for its own caps, oldest first.
    fn trim(&mut self, request: bool) {
        while if request {
            self.request_bytes > REQUESTS_BYTES || self.request_count > REQUESTS_ENTRIES
        } else {
            self.bytes - self.request_bytes > AGENT_BYTES || self.entries.len() - self.request_count > AGENT_ENTRIES
        } {
            let Some(i) = self.entries.iter().position(|e| (e.kind == RawKind::Request) == request) else { break };
            self.let_go(i);
        }
    }

    fn let_go(&mut self, i: usize) {
        let Some(old) = self.entries.remove(i) else { return };
        self.bytes = self.bytes.saturating_sub(old.text.len());
        if old.kind == RawKind::Request {
            self.request_bytes -= old.text.len();
            self.request_count -= 1;
            self.dropped_requests = self.dropped_requests.saturating_add(1);
        }
        self.dropped = self.dropped.saturating_add(1);
        if self.open() == Some(old.seq) {
            self.reply = None;
        }
    }
}

/// One raw record per agent, so agents running at once each keep their own.
#[derive(Debug, Default)]
pub struct RawStreams {
    /// In the order the agents first appeared, each with when it was last updated.
    logs: Vec<(u64, RawLog)>,
    clock: u64,
}

impl RawStreams {
    /// The record for `agent`, started if there is none. Past [`AGENTS`], the record updated
    /// longest ago goes.
    fn log_mut(&mut self, agent: &str) -> Option<&mut RawLog> {
        self.clock = self.clock.saturating_add(1);
        let now = self.clock;
        if !self.logs.iter().any(|(_, l)| l.agent == agent) {
            if self.logs.len() >= AGENTS
                && let Some(oldest) = self.logs.iter().enumerate().min_by_key(|(_, (t, _))| *t).map(|(i, _)| i)
            {
                self.logs.remove(oldest);
            }
            self.logs.push((now, RawLog::new(agent)));
        }
        let slot = self.logs.iter_mut().find(|(_, l)| l.agent == agent)?;
        slot.0 = now;
        Some(&mut slot.1)
    }

    /// A message `agent` was sent.
    pub fn record_sent(&mut self, agent: &str, text: &str) {
        if let Some(log) = self.log_mut(agent) {
            log.record_sent(text);
        }
    }

    /// Events polled from `agent`'s conversation, in order.
    pub fn record(&mut self, agent: &str, events: &[AgentEvent]) {
        if !events.is_empty()
            && let Some(log) = self.log_mut(agent)
        {
            log.record(events);
        }
    }

    pub fn get(&self, agent: &str) -> Option<&RawLog> {
        self.logs.iter().map(|(_, l)| l).find(|l| l.agent == agent)
    }

    /// The agents with a record, in the order they first appeared.
    pub fn agents(&self) -> impl Iterator<Item = &str> {
        self.logs.iter().map(|(_, l)| l.agent.as_str())
    }

    pub fn is_empty(&self) -> bool {
        self.logs.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn delta(t: &str) -> AgentEvent {
        AgentEvent::TextDelta { text: t.into() }
    }

    fn texts(log: &RawLog) -> Vec<(RawKind, String)> {
        log.entries().map(|e| (e.kind, e.text.clone())).collect()
    }

    #[test]
    fn records_messages_calls_and_results_in_order() {
        let mut log = RawLog::new("Claude");
        log.record_sent("What does main do?");
        log.record(&[
            delta("Let me "),
            delta("look."),
            AgentEvent::ToolStarted { call_id: "c1".into(), tool: "native_function_pseudocode".into(), input: json!({"function": "main"}) },
            AgentEvent::Raw { kind: RawKind::ToolResult, call_id: Some("c1".into()), text: "int main() { return 0; }".into() },
            AgentEvent::ToolFinished {
                call_id: "c1".into(),
                tool: "native_function_pseudocode".into(),
                ok: true,
                summary: "1 function".into(),
                evidence_id: None,
            },
            delta("It returns 0."),
        ]);
        let got = texts(&log);
        assert_eq!(got.len(), 5, "{got:?}");
        assert_eq!(got[0], (RawKind::Sent, "What does main do?".into()));
        assert_eq!(got[1], (RawKind::Received, "Let me look.".into()));
        assert_eq!(got[2].0, RawKind::ToolCall);
        assert!(got[2].1.contains("\"function\": \"main\""), "{}", got[2].1);
        // The full result is kept once, marked with the outcome; the summary isn't added after it.
        assert_eq!(got[3], (RawKind::ToolResult, "int main() { return 0; }".into()));
        let result = log.entries().nth(3).cloned();
        assert_eq!(result.as_ref().and_then(|r| r.ok), Some(true));
        assert_eq!(result.and_then(|r| r.tool), Some("native_function_pseudocode".into()));
        assert_eq!(got[4], (RawKind::Received, "It returns 0.".into()));
    }

    #[test]
    fn a_result_without_its_full_text_keeps_the_summary() {
        let mut log = RawLog::new("Codex");
        log.record(&[
            AgentEvent::ToolStarted { call_id: "c1".into(), tool: "Bash".into(), input: json!({"command": "ls"}) },
            AgentEvent::ToolFinished { call_id: "c1".into(), tool: "Bash".into(), ok: false, summary: "exit 2".into(), evidence_id: None },
        ]);
        let last = log.entries().last().cloned();
        assert_eq!(last.as_ref().map(|e| (e.kind, e.text.as_str(), e.ok)), Some((RawKind::ToolResult, "exit 2", Some(false))));
    }

    #[test]
    fn secrets_are_hidden_in_every_kind_of_entry() {
        let key = "sk-test-abcdefghijklmnopqrstuvwxyz0123456789";
        let mut log = RawLog::new("Claude");
        log.record_sent(&format!("use the key {key} please"));
        log.record(&[
            AgentEvent::ToolStarted {
                call_id: "c1".into(),
                tool: "web_request".into(),
                input: json!({"api_key": "plain-value-123", "url": "https://example.com/?token=abc123def", "headers": {"Authorization": "Bearer abc"}}),
            },
            AgentEvent::Raw { kind: RawKind::ToolResult, call_id: Some("c1".into()), text: format!("password: hunter2\nkey {key}") },
            AgentEvent::Raw { kind: RawKind::Summary, call_id: None, text: format!("Earlier we used {key}.") },
            AgentEvent::Error { message: format!("refused {key}"), remediation: None, log: None },
        ]);
        // A secret inside compact JSON, with no space before it.
        log.record(&[AgentEvent::Raw { kind: RawKind::ToolResult, call_id: None, text: r#"{"a":"x","note":"password: swordfish"}"#.into() }]);
        // A key split across two deltas is still hidden.
        let (a, b) = key.split_at(12);
        log.record(&[delta("the key is "), delta(a), delta(b), delta(" ok")]);
        let all: String = log.entries().map(|e| e.text.clone()).collect::<Vec<_>>().join("\n");
        for secret in [key, "plain-value-123", "abc123def", "hunter2", "Bearer abc", "swordfish"] {
            assert!(!all.contains(secret), "{secret} survived in:\n{all}");
        }
        // What isn't secret stays readable.
        assert!(all.contains("use the key"), "{all}");
        assert!(all.contains("https://example.com/?token="), "{all}");
        assert!(all.contains("Earlier we used"), "{all}");
    }

    #[test]
    fn a_long_entry_is_cut_and_says_so() {
        let mut log = RawLog::new("Claude");
        log.record(&[AgentEvent::Raw { kind: RawKind::ToolResult, call_id: None, text: "é".repeat(ENTRY_BYTES) }]);
        let e = log.entries().last().cloned();
        let e = e.as_ref();
        assert!(e.is_some_and(|e| e.cut && e.text.len() <= ENTRY_BYTES && !e.text.is_empty()));
        // A streamed reply is cut the same way, however many deltas it arrives in.
        let chunk = "x".repeat(4096);
        let many: Vec<AgentEvent> = (0..64).map(|_| delta(&chunk)).collect();
        log.record(&many);
        let reply = log.entries().last().cloned();
        assert!(reply.is_some_and(|r| r.kind == RawKind::Received && r.cut && r.text.len() <= ENTRY_BYTES));
    }

    #[test]
    fn an_agent_keeps_within_its_caps_dropping_the_oldest() {
        let mut log = RawLog::new("Claude");
        let big = "y".repeat(ENTRY_BYTES / 2);
        let n = AGENT_BYTES / big.len() * 3;
        for i in 0..n {
            log.record_sent(&format!("{i} {big}"));
        }
        assert!(log.bytes() <= AGENT_BYTES, "{} bytes", log.bytes());
        assert!(log.dropped() > 0);
        assert_eq!(log.entries().len() as u64 + log.dropped(), n as u64);
        // The newest stays; the first went.
        assert!(log.entries().last().is_some_and(|e| e.text.starts_with(&format!("{} ", n - 1))));
        assert!(log.entries().next().is_some_and(|e| !e.text.starts_with("0 ")));
        let mut small = RawLog::new("x");
        for i in 0..AGENT_ENTRIES + 10 {
            small.record(&[AgentEvent::Status { text: i.to_string() }]);
        }
        assert_eq!(small.entries().len(), AGENT_ENTRIES);
        assert_eq!(small.dropped(), 10);
    }

    #[test]
    fn long_requests_push_out_older_requests_and_not_the_rest() {
        let mut log = RawLog::new("Claude");
        log.record_sent("What does main do?");
        let big = "y ".repeat(REQUEST_BYTES / 4);
        let n = REQUESTS_BYTES / big.len() * 3;
        for i in 0..n {
            log.record(&[AgentEvent::Raw { kind: RawKind::Request, call_id: None, text: format!("{i} {big}") }]);
        }
        assert!(log.dropped() > 0);
        assert!(log.entries().any(|e| e.kind == RawKind::Sent), "the message stays");
        assert!(log.entries().last().is_some_and(|e| e.text.starts_with(&format!("{} ", n - 1))), "the newest request stays");
        assert!(!log.entries().any(|e| e.text.starts_with("0 ")), "the oldest request went");
        assert!(log.bytes() < n * big.len());
    }

    #[test]
    fn secrets_in_json_kept_as_text_and_in_keys_are_hidden() {
        let key_name = "ghp_FAKEAUDIT000000000";
        let inner = json!({"password": "fake-nested-value", "visible": "retain this"}).to_string();
        let arguments = serde_json::Map::from_iter([(key_name.to_string(), json!("keep this"))]);
        let body = json!({"messages": [
            {"role": "tool", "content": json!({"result": inner}).to_string()},
            {"tool_calls": [{"function": {"arguments": Value::Object(arguments).to_string()}}]}
        ]});
        // The event's own text, before anything is recorded or cut, and then each kind of entry.
        let sent = request_text(&body);
        let mut log = RawLog::new("Claude");
        log.record(&[
            AgentEvent::Raw { kind: RawKind::Request, call_id: None, text: sent.clone() },
            AgentEvent::ToolStarted { call_id: "c1".into(), tool: "web_request".into(), input: body },
        ]);
        for text in std::iter::once(sent).chain(log.entries().map(|e| e.text.clone())) {
            assert!(!text.contains("fake-nested-value") && !text.contains(key_name), "{text}");
            assert!(text.contains("retain this") && text.contains("keep this"), "{text}");
        }
    }

    #[test]
    fn each_cap_is_paid_by_the_entries_that_count_against_it() {
        let request = || AgentEvent::Raw { kind: RawKind::Request, call_id: None, text: "request".into() };
        // The entry cap, filled by requests: an older request goes, not the message.
        let mut log = RawLog::new("Claude");
        log.record_sent("What does main do?");
        for _ in 0..AGENT_ENTRIES {
            log.record(&[request()]);
        }
        assert!(log.dropped() > 0);
        assert!(log.entries().any(|e| e.kind == RawKind::Sent), "the message stays");
        // The byte cap of the rest, passed by a growing reply: one message goes, not the request.
        let mut log = RawLog::new("Claude");
        log.record(&[request()]);
        let full = "s".repeat(ENTRY_BYTES);
        for _ in 0..AGENT_BYTES / ENTRY_BYTES {
            log.record_sent(&full);
        }
        log.record(&[delta("reply")]);
        assert_eq!(log.dropped(), 1);
        assert!(log.entries().any(|e| e.kind == RawKind::Request), "the request stays");
    }

    #[test]
    fn a_requests_text_leaves_its_pictures_out() {
        let text = request_text(&json!({"messages": [{"content": [
            {"type": "text", "text": "what is this"},
            {"type": "image_url", "image_url": {"url": "data:image/png;base64,QUJDREVG"}},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": "R0hJSktM"}}
        ]}]}));
        assert!(!text.contains("QUJDREVG") && !text.contains("R0hJSktM"), "{text}");
        assert!(text.contains("what is this"), "{text}");
    }

    #[test]
    fn compacted_and_wrapped_results_are_scrubbed_in_a_request() {
        let compact_marker = "synthetic-compact-value";
        let result = json!({"password": format!("{compact_marker}{}", "q".repeat(ENTRY_BYTES))});
        let (preview, _, _) = crate::agent::compact(&craft_anything_engine::ToolOutput::Value(result));
        assert!(preview.contains("[truncated:"));
        let prose = "The token and password words are ordinary here.";
        let wrapped = json!(json!({"password": ["synthetic-wrapped-value"], "note": prose}).to_string()).to_string();
        let prefixed = r#"Observation: {"pass\u0077ord":{"note":"synthetic-prefixed-value"},"note":"keep the observation"}"#;
        let text = request_text(&json!({"messages": [
            {"content": format!("Observation: {preview}")}, {"content": wrapped}, {"content": prefixed}
        ]}));
        for marker in [compact_marker, "synthetic-wrapped-value", "synthetic-prefixed-value"] {
            assert!(!text.contains(marker), "request retained {marker}");
        }
        assert!(text.contains("keep the observation") && text.contains(prose));
    }

    #[test]
    fn cut_secret_values_are_scrubbed_in_a_result_and_a_streamed_reply() {
        let marker = "synthetic-cut-value";
        let result = format!(r#"Observation: {{"password":[{{"note":"{marker}{}"}}]}}"#, "q".repeat(ENTRY_BYTES * 3));
        let reply = format!(r#"Observation: {{"token":"{marker}"#);
        let mut log = RawLog::new("Claude");
        log.record(&[AgentEvent::Raw { kind: RawKind::ToolResult, call_id: None, text: result }, delta(&reply)]);
        assert!(log.entries().next().unwrap().cut);
        for entry in log.entries() {
            assert!(!entry.text.contains(marker), "{:?} retained the synthetic value", entry.kind);
            assert!(entry.text.contains("Observation"));
        }
    }

    #[test]
    fn a_request_leaves_the_message_entry_budget_available() {
        let mut log = RawLog::new("Claude");
        for _ in 0..AGENT_ENTRIES {
            log.record_sent("message");
        }
        log.record(&[AgentEvent::Raw { kind: RawKind::Request, call_id: None, text: "request".into() }]);
        assert_eq!(log.entries().filter(|e| e.kind == RawKind::Sent).count(), AGENT_ENTRIES);
        assert!(log.entries().any(|e| e.kind == RawKind::Request));
        assert_eq!(log.dropped(), 0);
    }

    #[test]
    fn a_requests_json_text_leaves_its_pictures_out() {
        let nested = json!({
            "url": "data:image/png;base64,QUJDREVG",
            "source": {"data": "R0hJSktM", "type": "base64"},
            "note": "keep me"
        });
        let text = request_text(&json!({"content": nested.to_string()}));
        for data in ["QUJDREVG", "R0hJSktM"] {
            assert!(!text.contains(data), "request retained picture data {data}");
        }
        assert!(text.contains("keep me"));
    }

    #[test]
    fn keys_that_scrub_to_the_same_name_keep_both_values() {
        let first = "ghp_FAKEAUDIT000000001";
        let second = "ghp_FAKEAUDIT000000002";
        let text = request_text(&json!({"content": json!({first: "first value", second: "second value"}).to_string()}));
        let body: Value = serde_json::from_str(&text).unwrap();
        let nested: Value = serde_json::from_str(body["content"].as_str().unwrap()).unwrap();
        let fields = nested.as_object().unwrap();
        assert_eq!(fields.len(), 2);
        for value in ["first value", "second value"] {
            assert!(fields.values().any(|v| v == value));
        }
        assert!(!text.contains(first) && !text.contains(second));
    }

    #[test]
    fn agents_running_at_once_keep_separate_records() {
        let mut s = RawStreams::default();
        s.record_sent("builder: snake", "build it");
        s.record_sent("builder: notes", "make notes");
        // Their replies arrive interleaved; neither stream joins the other's.
        s.record("builder: snake", &[delta("Snake ")]);
        s.record("builder: notes", &[delta("Notes ")]);
        s.record("builder: snake", &[delta("game.")]);
        s.record("builder: notes", &[delta("app.")]);
        let snake = s.get("builder: snake").map(texts).unwrap_or_default();
        let notes = s.get("builder: notes").map(texts).unwrap_or_default();
        assert_eq!(snake, vec![(RawKind::Sent, "build it".into()), (RawKind::Received, "Snake game.".into())]);
        assert_eq!(notes, vec![(RawKind::Sent, "make notes".into()), (RawKind::Received, "Notes app.".into())]);
        assert_eq!(s.agents().collect::<Vec<_>>(), vec!["builder: snake", "builder: notes"]);
    }

    #[test]
    fn past_the_agent_cap_the_one_updated_longest_ago_goes() {
        let mut s = RawStreams::default();
        for i in 0..AGENTS {
            s.record_sent(&format!("a{i}"), "hi");
        }
        // a0 is updated again, so a1 is now the oldest.
        s.record_sent("a0", "again");
        s.record_sent("new", "hi");
        assert_eq!(s.agents().count(), AGENTS);
        assert!(s.get("a0").is_some());
        assert!(s.get("a1").is_none());
        assert!(s.get("new").is_some());
    }
}
