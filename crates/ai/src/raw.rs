//! The raw agent stream (#547) records messages, API requests, tool calls, results, and summaries
//! in order. It shows where a run's time and tokens go.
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
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::Instant;

/// Longest text kept in one entry (bytes), a request aside. Longer text is cut, and the entry says so.
pub const ENTRY_BYTES: usize = 64 * 1024;
// Keep a bounded normalization tail for markers split across streamed deltas.
const STREAM_REPLY_BYTES: usize = ENTRY_BYTES * 2 + 256;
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

/// Scrub a diagnostic string before it is stored or displayed.
pub fn scrub(text: &str) -> String {
    scrub_text(text, 0)
}

fn scrub_text(text: &str, depth: usize) -> String {
    // JSON carried inside strings can introduce more levels than serde_json's parser limit.
    if depth == 32 {
        return "(redacted)".into();
    }
    let start = text.trim_start();
    let looks_json = start.starts_with(['{', '[', '"']);
    if looks_json && let Ok(value) = serde_json::from_str(text) {
        let pretty = text.contains('\n');
        if depth != 0 || start.starts_with('"') {
            let legacy = journal::scrubbed_line(text);
            if legacy != text && legacy != json_text(&Scrubbed { value: &value, depth: None }, pretty) {
                // The original spelling let the journal hide more than individual strings.
                return "(redacted)".into();
            }
        }
        return scrubbed_json(&value, depth, pretty);
    } else if !looks_json
        && let Some(at) = text.find(['{', '['])
        && let Ok(value) = serde_json::from_str(&text[at..])
        && text_boundary(&text[..at]).1.is_empty()
        && journal::scrubbed_line(text) == text
    {
        // A label can precede a complete JSON result.
        return omit_data_urls(&text[..at]).0 + &scrubbed_json(&value, depth, text.contains('\n'));
    }

    let (end, replacement) = text_boundary(text);
    let prefix = &text[..end];
    let legacy = journal::scrubbed_line(prefix);
    let (out, pictures) = omit_data_urls(&legacy);
    // The journal can change part of a URL before it reaches the picture filter.
    if legacy != prefix && omit_data_urls(prefix).1 > pictures {
        return PICTURE.into();
    }
    out + replacement
}

/// An assignment in opaque text hides the rest when its value's extent is unknown.
fn text_boundary(text: &str) -> (usize, &'static str) {
    let wrappers = |c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\\');
    let mut start = 0;
    let mut data = None;
    let mut base64 = false;
    let mut boundary = (text.len(), "");
    for (at, _) in text.match_indices([':', '=']) {
        let mut label = text[start..at].trim_end_matches(wrappers);
        while let Some(prefix) = label.strip_suffix("\\n").or_else(|| label.strip_suffix("\\r")).or_else(|| label.strip_suffix("\\t")) {
            label = prefix.trim_end_matches(wrappers);
        }
        start = at + 1;
        let name = label.rsplit(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-' | '.' | '\\'))).next().unwrap_or_default();
        // A serialized line break can start a new label even in a cut JSON string. At
        // any escape depth, the last backslash in the run is the one before n, r or t.
        let name = name.rmatch_indices('\\').find_map(|(at, _)| name[at + 1..].strip_prefix(['n', 'r', 't'])).unwrap_or(name);
        let decoded;
        let name = if name.contains('\\') {
            decoded = serde_json::from_str::<String>(&format!("\"{name}\"")).unwrap_or_else(|_| name.to_owned());
            decoded.as_str()
        } else {
            name
        };
        let name = name.trim_matches(wrappers).trim_start_matches('-');
        if !name.is_empty() && secret_field(name.rsplit('.').next().unwrap_or(name)) {
            if boundary.1.is_empty() {
                boundary = (start, " [hidden]");
            }
            if data.is_none() || base64 {
                break;
            }
        }
        // A cut image object is opaque. Its type tag is enough to omit the data tail.
        if name.eq_ignore_ascii_case("data") && text[start..].trim_start().starts_with(['"', '\'', '\\']) {
            data.get_or_insert(start);
        } else if name.eq_ignore_ascii_case("type") {
            let value = text[start..].trim_start_matches(wrappers);
            base64 |= value.get(..6).is_some_and(|s| s.eq_ignore_ascii_case("base64")) && value[6..].chars().next().is_none_or(|c| !c.is_alphanumeric());
        }
    }
    if let Some(at) = data.filter(|at| base64 && *at < boundary.0) {
        return (at, PICTURE);
    }
    boundary
}

fn secret_field(name: &str) -> bool {
    let field = Value::Object(serde_json::Map::from_iter([(name.to_string(), Value::Null)]));
    !journal::redacted(&field)[name].is_null()
}

/// Copy the text around data URLs, consuming each header and payload from left to right.
fn omit_data_urls(text: &str) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut pictures = 0;
    let is_marker = |bytes: &[u8]| bytes.eq_ignore_ascii_case(b";base64,");
    for mut chunk in text.split_inclusive(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '\\' | '<' | '>' | '(' | ')' | '[' | ']' | '{' | '}' | '`')) {
        while let Some(at) = chunk.as_bytes().windows(5).position(|w| w.eq_ignore_ascii_case(b"data:")) {
            let data = &chunk[at + 5..];
            let Some(marker) = data.as_bytes().windows(8).position(is_marker) else { break };
            let payload = &data[marker + 8..];
            let mut end = payload.bytes().take_while(|b| b.is_ascii_alphanumeric() || b"+/=%_-".contains(b)).count();
            if payload.as_bytes().get(end) == Some(&b':')
                && payload.as_bytes()[end.saturating_sub(4)..end].eq_ignore_ascii_case(b"data")
                && payload.as_bytes()[end + 1..].windows(8).any(is_marker)
            {
                // Adjacent URLs can share a chunk even when the first payload has no padding.
                end -= 4;
            }
            out.push_str(&chunk[..at]);
            out.push_str(PICTURE);
            pictures += 1;
            chunk = &payload[end..];
        }
        out.push_str(chunk);
    }
    (out, pictures)
}

// A missing depth projects just the journal's line rules onto the strings. Serializing
// the keys directly keeps duplicate scrubbed labels available for that comparison.
struct Scrubbed<'a> {
    value: &'a Value,
    depth: Option<usize>,
}

impl Serialize for Scrubbed<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let with_value = |value| Self { value, depth: self.depth };
        let text = |s: &str| match self.depth {
            Some(depth) => scrub_text(s, depth + 1),
            None => journal::scrubbed_line(s),
        };
        match self.value {
            Value::String(s) => serializer.serialize_str(&text(s)),
            Value::Array(items) => serializer.collect_seq(items.iter().map(with_value)),
            Value::Object(fields) => {
                let picture = self.depth.is_some()
                    && fields.iter().any(|(name, value)| name.eq_ignore_ascii_case("type") && value.as_str().is_some_and(|s| s.eq_ignore_ascii_case("base64")));
                let mut suffixes = HashMap::new();
                let mut used = HashSet::new();
                let mut map = serializer.serialize_map(Some(fields.len()))?;
                for (name, value) in fields {
                    let base = text(name);
                    let mut key = base.clone();
                    if self.depth.is_some() && !used.insert(key.clone()) {
                        let suffix = suffixes.entry(base.clone()).or_insert(2);
                        loop {
                            key = format!("{base} ({suffix})");
                            *suffix += 1;
                            if used.insert(key.clone()) {
                                break;
                            }
                        }
                    }
                    if picture && name.eq_ignore_ascii_case("data") {
                        map.serialize_entry(&key, PICTURE)?;
                    } else {
                        map.serialize_entry(&key, &with_value(value))?;
                    }
                }
                map.end()
            }
            value => value.serialize(serializer),
        }
    }
}

fn scrubbed_json(input: &Value, depth: usize, pretty: bool) -> String {
    json_text(&Scrubbed { value: &journal::redacted(input), depth: Some(depth) }, pretty)
}

fn json_text(value: &impl Serialize, pretty: bool) -> String {
    if pretty { serde_json::to_string_pretty(value) } else { serde_json::to_string(value) }.unwrap_or_default()
}

/// `input` as readable JSON, with secret-named fields and credential-looking text hidden.
pub fn scrub_json(input: &Value) -> String {
    scrubbed_json(input, 0, true)
}

/// What the raw stream shows of a request's body. The headers are never part of it.
pub fn request_text(body: &Value) -> String {
    // Bound the event copy too, after redacting the complete body.
    keep_redacted(scrub_json(body), REQUEST_BYTES * 2).0
}

/// A prefix of redacted text, with complete characters and redaction markers.
pub fn redacted_preview(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let bytes = text.as_bytes();
    for marker in ["[hidden]", "(redacted)", PICTURE] {
        let marker = marker.as_bytes();
        if let Some(left) = (1..marker.len()).find(|&left| bytes[..end].ends_with(&marker[..left]) && bytes[end..].starts_with(&marker[left..])) {
            end -= left;
        }
    }
    (&text[..end], true)
}

fn keep_redacted(text: String, max: usize) -> (String, bool) {
    let (prefix, cut) = redacted_preview(&text, max);
    if cut { (prefix.to_owned(), true) } else { (text, false) }
}

/// Redact the entire entry before applying the display limit.
fn kept(text: &str) -> (String, bool) {
    let (out, cut) = keep_redacted(scrub(text), ENTRY_BYTES);
    // Keep the cut notice for oversized source entries even if redaction shrank them.
    (out, cut || text.len() > ENTRY_BYTES * 2)
}

/// A streamed reply retained until it can be scrubbed into its entry.
#[derive(Debug)]
struct ReplyBuffer {
    seq: u64,
    text: String,
    discarded: bool,
}

impl ReplyBuffer {
    fn new(seq: u64) -> Self {
        Self { seq, text: String::new(), discarded: false }
    }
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
    /// The reply being streamed, scrubbed into its entry once per batch of events.
    reply: Option<ReplyBuffer>,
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
        self.reply.as_ref().map(|reply| reply.seq)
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
                        self.reply = Some(ReplyBuffer::new(seq));
                    }
                    if let Some(reply) = self.reply.as_mut() {
                        let limit = STREAM_REPLY_BYTES;
                        if !reply.discarded {
                            if text.len() > limit.saturating_sub(reply.text.len()) {
                                reply.text = String::new();
                                reply.discarded = true;
                            } else {
                                reply.text.push_str(text);
                            }
                        }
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
                self.push_scrubbed(RawKind::Note, None, None, scrub_json(&serde_json::json!({"checklist": steps})));
            }
            AgentEvent::ToolStarted { call_id, tool, input } => {
                let text = scrub_json(input);
                self.push_scrubbed(RawKind::ToolCall, Some(tool.clone()), Some(call_id.clone()), text);
            }
            AgentEvent::Raw { kind, call_id, text } => {
                let tool = call_id.as_ref().and_then(|id| self.call_tool(id));
                if *kind == RawKind::Request {
                    // The provider prepared this diagnostic copy before emitting the event.
                    self.push_scrubbed(*kind, tool, call_id.clone(), text.clone());
                } else {
                    self.push(*kind, tool, call_id.clone(), text);
                }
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
        let Some(reply) = self.reply.as_ref() else { return };
        let (text, cut) = if reply.discarded { ("(redacted)".into(), true) } else { kept(&reply.text) };
        let seq = reply.seq;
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
        self.push_entry(kind, tool, call_id, kept(text))
    }

    fn push_scrubbed(&mut self, kind: RawKind, tool: Option<String>, call_id: Option<String>, text: String) -> u64 {
        let max = if kind == RawKind::Request { REQUEST_BYTES } else { ENTRY_BYTES };
        self.push_entry(kind, tool, call_id, keep_redacted(text, max))
    }

    fn push_entry(&mut self, kind: RawKind, tool: Option<String>, call_id: Option<String>, (text, cut): (String, bool)) -> u64 {
        let request = kind == RawKind::Request;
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
    fn streamed_reply_discards_before_retaining_oversized_delta_and_keeps_marker_text() {
        let mut log = RawLog::new("Claude");
        log.record(&[delta(&"x".repeat(ENTRY_BYTES * 3))]);

        let reply = log.reply.as_ref().expect("streamed reply stays open");
        assert!(reply.discarded);
        assert!(reply.text.is_empty(), "discarded reply retained {} bytes", reply.text.len());
        assert_eq!(reply.text.capacity(), 0, "discarded reply kept its allocation");
        let discarded = log.entries().last().expect("reply entry");
        assert!(discarded.cut);
        assert_eq!(discarded.text, "(redacted)");

        log.record_sent("next turn");
        log.record(&[delta("(redacted)")]);
        let literal = log.entries().last().expect("literal marker reply");
        assert_eq!(literal.text, "(redacted)");
        assert!(!literal.cut, "literal marker text was treated as discard state");
    }

    #[test]
    fn streamed_reply_redacts_across_batches_and_restarts_in_order() {
        let mut log = RawLog::new("Claude");
        let secret = "sk-test-abcdefghijklmnopqrstuvwxyz0123456789";
        let (first, rest) = secret.split_at(12);
        log.record(&[delta("The key is "), delta(first)]);
        log.record(&[delta(rest), delta(" and remains hidden.")]);
        log.record(&[AgentEvent::Status { text: "reply finished".into() }, delta("A new answer.")]);

        let entries: Vec<_> = log.entries().collect();
        assert_eq!(entries.iter().map(|entry| entry.kind).collect::<Vec<_>>(), [RawKind::Received, RawKind::Note, RawKind::Received]);
        assert!(entries[0].text.contains("The key is ") && entries[0].text.contains("remains hidden"));
        assert!(!entries[0].text.contains(secret), "synthetic secret survived redaction: {}", entries[0].text);
        assert_eq!(entries[1].text, "reply finished");
        assert_eq!(entries[2].text, "A new answer.");
        assert_eq!(log.open(), Some(entries[2].seq));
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
    fn a_raw_result_hides_assignments_in_incomplete_text() {
        let mut log = RawLog::new("Claude");
        for (text, marker) in [
            (r#"Observation: {foo, password: "synthetic-brace value""#, "synthetic-brace"),
            (r#"Observation: note "foo token=\"synthetic-escape value\""#, "synthetic-escape"),
            (r#"Observation: {Authorization: Bearer "synthetic-auth value"}"#, "synthetic-auth"),
            (r#"Observation: {foo, \"password\"\t: \"synthetic-tab value\""#, "synthetic-tab"),
            (r#"Observation: {foo, \u0022\u0070assword\u0022: "synthetic-encoded value""#, "synthetic-encoded"),
        ] {
            log.record(&[AgentEvent::Raw { kind: RawKind::ToolResult, call_id: None, text: text.into() }]);
            let entry = log.entries().last().unwrap();
            assert!(entry.text.starts_with("Observation:"));
            assert!(!entry.text.contains(marker) && !entry.text.contains("value"), "{}", entry.text);
        }
        let prose = "A token and password can be reset.";
        log.record_sent(prose);
        assert_eq!(log.entries().last().unwrap().text, prose);
    }

    #[test]
    fn a_request_omits_inline_pictures_and_mixed_case_picture_fields() {
        let nested = json!({
            "note": "Before DATA:image/png;BASE64,QUJDREVG after data:image/gif;base64,R0hJSktMDATA:image/png;base64,U1RVVldYDATA: end.",
            "source": {"TYPE": "Base64", "DATA": "synthetic-picture"}
        });
        let text = request_text(&json!({"content": nested.to_string()}));
        let request: Value = serde_json::from_str(&text).unwrap();
        let content: Value = serde_json::from_str(request["content"].as_str().unwrap()).unwrap();
        let note = content["note"].as_str().unwrap();
        assert!(note.starts_with("Before ") && note.contains(" after ") && note.ends_with(" end."), "{note}");
        for marker in ["QUJDREVG", "R0hJSktM", "U1RVVldY", "DATA:", "synthetic-picture"] {
            assert!(!text.contains(marker), "{text}");
        }
    }

    #[test]
    fn raw_entries_redact_before_cutting() {
        let secret = "sk-test-abcdefghijklmnopqrstuvwxyz0123456789";
        let (first, second) = secret.split_at(15);
        let picture = format!("data:image/png;base64,{} ", "A".repeat(ENTRY_BYTES * 2 - "data:image/png;base64, ".len() - first.len()));
        let mut log = RawLog::new("local");
        log.record_sent(&format!("{picture}{secret} after"));
        log.record(&[delta(&picture), delta(first)]);
        log.record(&[delta(second), delta(" after")]);
        for entry in log.entries() {
            assert_eq!(entry.text, format!("{PICTURE} [hidden] after"), "{:?}", entry.kind);
        }
    }

    #[test]
    fn raw_previews_keep_redaction_markers_whole() {
        for marker in ["[hidden]", "(redacted)", PICTURE] {
            let text = format!("é {marker} tail");
            for cap in "é ".len() + 1.."é ".len() + marker.len() {
                assert_eq!(redacted_preview(&text, cap), ("é ", true));
            }
            assert_eq!(redacted_preview(&text, "é ".len() + marker.len()).0, format!("é {marker}"));
        }
    }

    #[test]
    fn compacted_tool_text_recognizes_escaped_assignment_lines() {
        use craft_anything_engine::ToolOutput;
        let marker = "synthetic-assignment-value";
        for (break_char, name) in [('\n', "password"), ('\r', "TOKEN"), ('\t', "secret")] {
            let mut result = format!("port=1234{break_char}{name}={marker}\n{}", "filler line\n".repeat(2000));
            for _ in 0..4 {
                let (content, _, _) = crate::agent::compact(&ToolOutput::Value(json!({"text": result})));
                assert!(content.contains("[truncated:") && content.contains(marker));
                let request = request_text(&json!({"messages": [{"role": "tool", "content": content}]}));
                assert!(!request.contains(marker) && request.contains("port=1234"), "{request:.256}");
                let shown = scrub(&content);
                assert!(!shown.contains(marker) && shown.contains("port=1234"), "{shown:.256}");
                result = json!({"text": result}).to_string();
            }
        }
        let ordinary = r"paths: C:\notes=ready C:\report=done C:\task=pending";
        assert_eq!(scrub(ordinary), ordinary);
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
