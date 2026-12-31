//! A project's conversation, as data: what the person asked, what the builder did and said, its
//! checklist, questions and checks. It's kept in the project folder (`feed.json`); a rebuild run
//! appends to it as it goes (`ai::rebuild::feed`), and every client reads the same file.

use crate::inbox::{Inbox, Request, SubmissionStatus};
use crate::workspace::{CheckResult, Status, Step, Workspace, selections, stars};
use craft_anything_evidence::{ErrorCode, ToolError};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;
use std::io::Write as _;
use std::ops::{Deref, DerefMut};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// Where the conversation is kept in the project folder.
pub const FEED_FILE: &str = "feed.json";
/// Stable coordination file in the already-owned inbox namespace. A root-level `feed.lock`
/// may be an older project's app file and must never become one of our records.
pub const FEED_LOCK: &str = "inbox/feed.lock";

/// The format written today (7 gives each item an id and the time it was made; 6 binds saved
/// replies to delivery receipts; 5 marks open plan steps stopped at a run's end; 4 saves a
/// dismissed plan; 3 saved pictures); unversioned files are a bare list. An older Craft Anything
/// won't rewrite a file it can't read (`save` refuses a newer version).
pub const FEED_VERSION: u32 = 7;

/// What the person sent: as the feed shows it, and the pictures attached to it (their copies in
/// the project's `attachments/`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum UserItem {
    /// No pictures: saved as a plain string, as every earlier feed was.
    Text(String),
    WithPictures {
        text: String,
        pictures: Vec<PathBuf>,
    },
}

impl UserItem {
    pub fn new(text: String, pictures: Vec<PathBuf>) -> Self {
        if pictures.is_empty() { UserItem::Text(text) } else { UserItem::WithPictures { text, pictures } }
    }

    pub fn text(&self) -> &str {
        match self {
            UserItem::Text(text) | UserItem::WithPictures { text, .. } => text,
        }
    }

    /// The copies in the project's `attachments/`, in the order they were attached (pictures and,
    /// under the same saved name, videos).
    pub fn pictures(&self) -> &[PathBuf] {
        match self {
            UserItem::Text(_) => &[],
            UserItem::WithPictures { pictures, .. } => pictures,
        }
    }
}

impl From<String> for UserItem {
    fn from(text: String) -> Self {
        UserItem::Text(text)
    }
}

/// One step of the builder's own checklist (from its TodoWrite list).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanStep {
    pub text: String,
    /// What it says while doing this step ("Drawing the map").
    pub doing: String,
    pub status: PlanStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum PlanStatus {
    Todo,
    Doing,
    Done,
    /// A run ended with the step still open: stopped, not done (#504).
    Stopped,
}

/// One entry in a project's activity feed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum FeedItem {
    /// The builder's checklist, kept up to date in place (shown pinned above the prompt box).
    Plan(Vec<PlanStep>),
    User(UserItem),
    Step {
        step: Step,
        text: String,
    },
    /// The agent's words (streamed).
    Agent {
        text: String,
        streaming: bool,
    },
    /// A run of tool calls, collapsed in Simple mode: (tool, finished ok?).
    Work {
        tools: Vec<(String, Option<bool>)>,
        notes: Vec<String>,
    },
    /// A question or approval; `answer` keeps the person's reply. For a receipt-bound row,
    /// display callers project delivery evidence before claiming that reply was delivered.
    Ask {
        request: Request,
        answer: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        submission: Option<String>,
    },
    Check(CheckResult),
    Error {
        message: String,
        remediation: Option<String>,
        /// A log with everything known about the failure, to open and inspect.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        log: Option<std::path::PathBuf>,
    },
    /// The person paused the run (not a failure); a message or Continue carries on.
    Paused,
    /// The person folded the plan card above the prompt box (#504). It marks the plan before it as
    /// hidden; the steps are kept, and a later run's checklist shows again.
    PlanDismissed,
}

/// A feed item's id: unique within its project's conversation, never given to another item, and
/// kept for the item's whole life (saves, restarts, in-place updates, earlier items removed).
/// Only a [`Feed`] makes one, so no item can join a conversation without its own.
///
/// A saved item's id is a whole number. A row that is only shown, never saved (a waiting question
/// not yet in the file, a reply's delivery notice, the history rebuilt from the project, a notice
/// about the file itself), has a text id named after what it shows (`question:<request id>`), so
/// it is the same on every read and never equals a saved id. Such a row that is later saved takes
/// the next number from then on.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct FeedId(Id);

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Id {
    Saved(u64),
    Shown(Box<str>),
}

impl FeedId {
    fn saved(n: u64) -> FeedId {
        FeedId(Id::Saved(n))
    }

    /// The saved item's number; `None` for a row that is only shown.
    pub fn number(&self) -> Option<u64> {
        match &self.0 {
            Id::Saved(n) => Some(*n),
            Id::Shown(_) => None,
        }
    }

    /// A row that is only shown and isn't in the saved file.
    pub fn is_shown(&self) -> bool {
        matches!(self.0, Id::Shown(_))
    }
}

impl Serialize for FeedId {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match &self.0 {
            Id::Saved(n) => serializer.serialize_u64(*n),
            Id::Shown(key) => serializer.serialize_str(key),
        }
    }
}

/// The largest id or time kept: the largest whole number every JSON reader holds exactly, so a
/// client reading `feed.json` or a tool's output never sees two ids merge.
const MAX_NUMBER: u64 = (1 << 53) - 1;

/// The largest number a star, a selection or a damaged file can keep from being given out. A file
/// that claims a larger one is ignored: counting never gets there, and following it would use up
/// the numbers (`Feed::new_id` then counts from 1 again).
const MAX_HELD: u64 = MAX_NUMBER / 2;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Meta {
    id: FeedId,
    /// When the item was first made (milliseconds since 1970, UTC); `None` when it isn't known,
    /// as for every item saved before feeds recorded it (version 6 and earlier) and every row
    /// that is only shown.
    at_ms: Option<u64>,
}

/// One item with its id and time, as `feed.json` and the project tools give it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FeedEntry<'a> {
    pub id: FeedId,
    /// `null` when unknown; never guessed.
    pub at_ms: Option<u64>,
    pub item: &'a FeedItem,
}

/// A project's conversation: its items in order, each with its id and the time it was made.
///
/// It reads as a slice of items. Items change in place (`iter_mut`, `last_mut`, `get_mut`) and keep
/// their id; an item joins only through [`Feed::push`] or [`Feed::insert`] (a new id and the time
/// now), [`Feed::show`] (a row that is only shown) or [`Feed::adopt`] (an item that already has an
/// id, from the same project). There is deliberately no way to reorder items in place, which
/// would separate them from their ids.
#[derive(Clone)]
pub struct Feed {
    items: Vec<FeedItem>,
    meta: Vec<Meta>,
    /// The number the next new item gets; never lowered, so removing items frees no id.
    next: u64,
    /// The latest time this feed gave a new item, so a clock that steps back can't put a new item
    /// before the one made just before it.
    latest_ms: Option<u64>,
    clock: fn() -> u64,
    changes: Changes,
}

/// A [`Feed`] as it was at one time ([`Feed::stamp`]), for whoever keeps something made from it: the
/// same feed, unchanged, has the same stamp. Another feed, and a copy of one, never has.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct FeedStamp {
    feed: u64,
    change: u64,
}

/// How many places a feed changed at are kept.
const CHANGES_KEPT: usize = 64;

/// Where a feed changed, lately.
#[derive(Debug)]
struct Changes {
    stamp: FeedStamp,
    /// Changes and the first item each could have touched. One is dropped once a later change touched
    /// that item or an earlier one, so both numbers only rise.
    log: Vec<(u64, usize)>,
    /// The last change no longer in the log for its length.
    forgotten: u64,
}

impl Default for Changes {
    fn default() -> Self {
        static FEEDS: AtomicU64 = AtomicU64::new(0);
        Changes { stamp: FeedStamp { feed: FEEDS.fetch_add(1, Ordering::Relaxed), change: 0 }, log: Vec::new(), forgotten: 0 }
    }
}

/// A copy changes on its own, so it is another feed.
impl Clone for Changes {
    fn clone(&self) -> Self {
        Changes::default()
    }
}

impl Changes {
    /// The items from `index` on may have changed.
    fn touch(&mut self, index: usize) {
        self.stamp.change += 1;
        self.reaches(index);
    }

    /// The last change goes back to `index`.
    fn reaches(&mut self, index: usize) {
        while self.log.last().is_some_and(|(_, at)| *at >= index) {
            self.log.pop();
        }
        // Nothing to add when an earlier part of the same change went further back.
        if self.log.last().is_none_or(|(change, _)| *change != self.stamp.change) {
            self.log.push((self.stamp.change, index));
        }
        if self.log.len() > CHANGES_KEPT {
            self.forgotten = self.log.remove(0).0;
        }
    }

    fn unchanged_since(&self, then: FeedStamp) -> usize {
        if then.feed != self.stamp.feed || then.change < self.forgotten {
            return 0;
        }
        self.log.iter().find(|(change, _)| *change > then.change).map_or(usize::MAX, |(_, at)| *at)
    }
}

/// [`Feed::iter_mut`]: an item counts as changed once it is given out.
pub struct ItemsMut<'a> {
    items: std::iter::Enumerate<std::slice::IterMut<'a, FeedItem>>,
    changes: &'a mut Changes,
}

impl<'a> ItemsMut<'a> {
    fn give(&mut self, next: Option<(usize, &'a mut FeedItem)>) -> Option<&'a mut FeedItem> {
        next.map(|(index, item)| {
            self.changes.reaches(index);
            item
        })
    }
}

impl<'a> Iterator for ItemsMut<'a> {
    type Item = &'a mut FeedItem;

    fn next(&mut self) -> Option<Self::Item> {
        let next = self.items.next();
        self.give(next)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.items.size_hint()
    }
}

impl DoubleEndedIterator for ItemsMut<'_> {
    fn next_back(&mut self) -> Option<Self::Item> {
        let next = self.items.next_back();
        self.give(next)
    }
}

impl ExactSizeIterator for ItemsMut<'_> {}

impl Default for Feed {
    fn default() -> Self {
        Feed::new()
    }
}

impl PartialEq for Feed {
    fn eq(&self, other: &Self) -> bool {
        self.items == other.items && self.meta == other.meta
    }
}

impl std::fmt::Debug for Feed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.entries()).finish()
    }
}

impl Deref for Feed {
    type Target = [FeedItem];

    fn deref(&self) -> &[FeedItem] {
        &self.items
    }
}

/// Items saved with no record of their ids or times (a file from before version 7): numbered
/// from 1 in order, with no time. These numbers are what the next save keeps.
impl From<Vec<FeedItem>> for Feed {
    fn from(items: Vec<FeedItem>) -> Self {
        let meta = (1..=items.len() as u64).map(|id| Meta { id: FeedId::saved(id), at_ms: None }).collect();
        Feed { next: items.len() as u64 + 1, items, meta, latest_ms: None, clock: crate::inbox::now_ms, changes: Changes::default() }
    }
}

impl IntoIterator for Feed {
    type Item = FeedItem;
    type IntoIter = std::vec::IntoIter<FeedItem>;

    fn into_iter(self) -> Self::IntoIter {
        self.items.into_iter()
    }
}

impl FromIterator<FeedItem> for Feed {
    fn from_iter<I: IntoIterator<Item = FeedItem>>(iter: I) -> Self {
        Feed::from(iter.into_iter().collect::<Vec<_>>())
    }
}

/// The shown-only id of the person's first request, as the history rebuilt from a project has it.
const REQUEST_ROW: &str = "request";

impl Feed {
    pub fn new() -> Self {
        Feed::from(Vec::new())
    }

    /// The conversation a new project starts with before anything is saved: its request, as the
    /// history rebuilt from the project shows it (the same shown-only id).
    pub fn with_request(text: String) -> Self {
        let mut feed = Feed::new();
        feed.show(0, REQUEST_ROW, FeedItem::User(UserItem::new(text, Vec::new())));
        feed
    }

    /// Take new items' times from `clock` (milliseconds since 1970) instead of the system clock.
    /// Copies of this feed keep it.
    pub fn set_clock(&mut self, clock: fn() -> u64) {
        self.clock = clock;
    }

    pub fn as_slice(&self) -> &[FeedItem] {
        &self.items
    }

    /// Each item with its id and time, in order.
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = FeedEntry<'_>> + ExactSizeIterator {
        self.items.iter().zip(&self.meta).map(|(item, meta)| FeedEntry { id: meta.id.clone(), at_ms: meta.at_ms, item })
    }

    /// The item's id at `index`.
    pub fn id(&self, index: usize) -> Option<FeedId> {
        self.meta.get(index).map(|m| m.id.clone())
    }

    /// When the item at `index` was made, if that's known.
    pub fn at_ms(&self, index: usize) -> Option<u64> {
        self.meta.get(index).and_then(|m| m.at_ms)
    }

    /// Where the item with this id is now.
    pub fn position(&self, id: &FeedId) -> Option<usize> {
        self.meta.iter().position(|m| &m.id == id)
    }

    /// This feed as it is now: what was made from it still holds while this stays the same.
    pub fn stamp(&self) -> FeedStamp {
        self.changes.stamp
    }

    /// How many items at the start are as they were at `then`, with their ids and times: 0 when
    /// that isn't known, or `then` is another feed's.
    pub fn unchanged_since(&self, then: FeedStamp) -> usize {
        self.changes.unchanged_since(then).min(self.items.len())
    }

    pub fn iter_mut(&mut self) -> ItemsMut<'_> {
        self.changes.stamp.change += 1;
        ItemsMut { items: self.items.iter_mut().enumerate(), changes: &mut self.changes }
    }

    pub fn last_mut(&mut self) -> Option<&mut FeedItem> {
        self.changes.touch(self.items.len().saturating_sub(1));
        self.items.last_mut()
    }

    pub fn get_mut(&mut self, index: usize) -> Option<&mut FeedItem> {
        self.changes.touch(index);
        self.items.get_mut(index)
    }

    /// Add a new item at the end, with a new id and the time now.
    pub fn push(&mut self, item: FeedItem) {
        let index = self.items.len();
        self.insert(index, item);
    }

    /// Add a new item at `index`, with a new id and the time now.
    pub fn insert(&mut self, index: usize, item: FeedItem) {
        let meta = Meta { id: self.new_id(), at_ms: Some(self.now()) };
        self.changes.touch(index);
        self.items.insert(index, item);
        self.meta.insert(index, meta);
    }

    /// Add new items at the end, each with a new id and the time now.
    pub fn extend(&mut self, items: impl IntoIterator<Item = FeedItem>) {
        for item in items {
            self.push(item);
        }
    }

    /// Add a row that is only shown at `index`, with an id named by `key` after what it shows, so
    /// every read gives it the same id, and no time. It takes no number: saved ids are unchanged.
    /// If the row is saved later, it takes the next number then.
    pub fn show(&mut self, index: usize, key: &str, item: FeedItem) {
        let id = self.unused_shown(key);
        self.changes.touch(index);
        self.items.insert(index, item);
        self.meta.insert(index, Meta { id, at_ms: None });
    }

    /// Put an item that already has an id in this project (one read back from its saved file, or
    /// moved from another copy of this conversation) at `index`, keeping its id and time. When
    /// this feed already has that id, the item gets a new one of the same kind instead, so ids
    /// stay unique.
    pub fn adopt(&mut self, index: usize, id: FeedId, at_ms: Option<u64>, item: FeedItem) -> FeedId {
        let id = match &id.0 {
            Id::Shown(key) if self.position(&id).is_some() => self.unused_shown(key),
            Id::Shown(_) => id,
            Id::Saved(n) if self.position(&id).is_some() || *n > MAX_NUMBER => self.new_id(),
            Id::Saved(n) => {
                self.next = self.next.max(n + 1);
                id
            }
        };
        self.changes.touch(index);
        self.items.insert(index, item);
        self.meta.insert(index, Meta { id: id.clone(), at_ms });
        id
    }

    pub fn remove(&mut self, index: usize) -> FeedItem {
        self.changes.touch(index);
        self.meta.remove(index);
        self.items.remove(index)
    }

    pub fn pop(&mut self) -> Option<FeedItem> {
        self.changes.touch(self.items.len().saturating_sub(1));
        self.meta.pop();
        self.items.pop()
    }

    pub fn retain(&mut self, mut keep: impl FnMut(&FeedItem) -> bool) {
        let mut meta = std::mem::take(&mut self.meta).into_iter();
        let items = std::mem::take(&mut self.items);
        let mut first_gone = None;
        for item in items {
            let Some(m) = meta.next() else { break };
            if keep(&item) {
                self.items.push(item);
                self.meta.push(m);
            } else {
                first_gone.get_or_insert(self.items.len());
            }
        }
        if let Some(index) = first_gone {
            self.changes.touch(index);
        }
    }

    /// Remove every item. Their ids stay used.
    pub fn clear(&mut self) {
        self.changes.touch(0);
        self.items.clear();
        self.meta.clear();
    }

    /// Take the items from `index` on, with their ids and times, as their own feed. The ids stay
    /// used in this one.
    pub fn split_off(&mut self, index: usize) -> Feed {
        let index = index.min(self.items.len());
        self.changes.touch(index);
        Feed { items: self.items.split_off(index), meta: self.meta.split_off(index), ..self.clone_empty() }
    }

    /// Move every item of `other` to the end, keeping their ids where this feed doesn't use them.
    pub fn append(&mut self, other: Feed) {
        self.next = self.next.max(other.next);
        for (item, meta) in other.items.into_iter().zip(other.meta) {
            let index = self.items.len();
            self.adopt(index, meta.id, meta.at_ms, item);
        }
    }

    /// The items with their ids and times, by value.
    fn into_parts(self) -> impl Iterator<Item = (Meta, FeedItem)> {
        self.meta.into_iter().zip(self.items)
    }

    fn clone_empty(&self) -> Feed {
        Feed { items: Vec::new(), meta: Vec::new(), next: self.next, latest_ms: self.latest_ms, clock: self.clock, changes: Changes::default() }
    }

    /// Ids of `other` (another read of the same project) are never given out here.
    fn reserve_ids_of(&mut self, other: &Feed) {
        self.next = self.next.max(other.next);
    }

    /// Never give out `number`, which something outside this feed holds, or one before it.
    fn reserve(&mut self, number: u64) {
        if number <= MAX_HELD {
            self.next = self.next.max(number + 1);
        }
    }

    /// Give each row that was only shown the next number, in order, as it is about to be saved.
    /// A writer that will save its copy (a run) does this when it opens it, so the items it adds
    /// after them, and the copies shown from it, have the numbers they are saved with.
    pub fn number_shown(&mut self) {
        for index in 0..self.meta.len() {
            if self.meta[index].id.is_shown() {
                let id = self.new_id();
                self.changes.touch(index);
                self.meta[index].id = id;
            }
        }
    }

    /// Give the shown-only row at `index` a saved row's id and time when this feed doesn't use it.
    fn claim(&mut self, index: usize, saved: Meta) {
        if self.meta.get(index).is_some_and(|m| m.id.is_shown())
            && !saved.id.is_shown()
            && self.position(&saved.id).is_none()
            && let Some(n) = saved.id.number()
        {
            self.next = self.next.max(n + 1);
            self.changes.touch(index);
            self.meta[index] = saved;
        }
    }

    fn unused_shown(&self, key: &str) -> FeedId {
        let mut id = FeedId(Id::Shown(key.into()));
        let mut n = 2;
        while self.position(&id).is_some() {
            id = FeedId(Id::Shown(format!("{key}#{n}").into()));
            n += 1;
        }
        id
    }

    fn new_id(&mut self) -> FeedId {
        if self.next > MAX_NUMBER {
            // Only a file that claims ids near the limit gets here: number the saved items again
            // from 1, in order, rather than give one out twice.
            let mut n = 0;
            self.changes.touch(0);
            for meta in self.meta.iter_mut().filter(|m| !m.id.is_shown()) {
                n += 1;
                meta.id = FeedId::saved(n);
            }
            self.next = n + 1;
        }
        let id = FeedId::saved(self.next);
        self.next += 1;
        id
    }

    fn now(&mut self) -> u64 {
        let now = (self.clock)().min(MAX_NUMBER).max(self.latest_ms.unwrap_or(0));
        self.latest_ms = Some(now);
        now
    }

    /// A version 7 file's items. Ids that are missing, not whole numbers, too large or already
    /// used by an earlier item get new ones after the largest kept id, in file order; a time
    /// that isn't a usable number is unknown. The same file always loads the same way.
    fn from_saved(saved: Vec<SavedEntry>, next_id: Option<u64>) -> Feed {
        let mut seen = HashSet::new();
        let kept: Vec<Option<u64>> = saved.iter().map(|e| e.id.as_u64().filter(|id| (1..=MAX_NUMBER).contains(id) && seen.insert(*id))).collect();
        let largest = kept.iter().flatten().copied().max().unwrap_or(0);
        let mut feed = Feed::new();
        feed.next = (largest + 1).max(next_id.filter(|n| *n <= MAX_NUMBER + 1).unwrap_or(0)).max(1);
        for (entry, id) in saved.into_iter().zip(kept) {
            let id = match id {
                Some(id) => FeedId::saved(id),
                None => feed.new_id(),
            };
            feed.items.push(entry.item);
            feed.meta.push(Meta { id, at_ms: entry.at_ms.as_u64().filter(|t| *t <= MAX_NUMBER) });
        }
        feed
    }
}

/// One saved item as read: its id and time are checked by [`Feed::from_saved`], not refused.
#[derive(Deserialize)]
struct SavedEntry {
    #[serde(default)]
    id: Value,
    #[serde(default)]
    at_ms: Value,
    item: FeedItem,
}

/// The plan card to show: the checklist, unless the person folded it after it was last updated.
pub fn visible_plan(feed: &[FeedItem]) -> Option<&[PlanStep]> {
    let at = feed.iter().rposition(|i| matches!(i, FeedItem::Plan(_)))?;
    if feed[at + 1..].iter().any(|i| matches!(i, FeedItem::PlanDismissed)) {
        return None;
    }
    match &feed[at] {
        FeedItem::Plan(steps) => Some(steps.as_slice()),
        _ => None,
    }
}

/// Fold the plan card in a feed. Returns false when there's no plan to fold or it's folded already.
pub fn dismiss_plan(feed: &mut Feed) -> bool {
    if visible_plan(feed).is_none() {
        return false;
    }
    feed.push(FeedItem::PlanDismissed);
    true
}

/// Fold the plan card in a project's saved conversation (the UI's write, while no run is going).
pub fn dismiss_plan_saved(ws: &Workspace) -> Result<bool, ToolError> {
    let mut feed = load_for_write(ws);
    let folded = dismiss_plan(&mut feed);
    if folded {
        save(&ws.root, &mut feed)?;
    }
    Ok(folded)
}

/// Mark a question or approval answered, with the words shown for the answer.
pub fn answered(feed: &mut Feed, id: &str, shown: &str) {
    each_ask(feed, id, |answer, _| {
        if answer.is_none() {
            *answer = Some(shown.to_string());
        }
    });
}

/// Changes the answer and the submission of each request `id`; every other item counts as
/// unchanged ([`Feed::unchanged_since`]).
fn each_ask(feed: &mut Feed, id: &str, change: impl Fn(&mut Option<String>, &mut Option<String>)) {
    for i in 0..feed.len() {
        if matches!(feed.get(i), Some(FeedItem::Ask { request, .. }) if request.id == id)
            && let Some(FeedItem::Ask { answer, submission, .. }) = feed.get_mut(i)
        {
            change(answer, submission);
        }
    }
}

/// Bind a saved reply to its exact submission, including retries with changed words. Only
/// the inbox's persist-before-publish path should save this mutation.
pub fn submitted(feed: &mut Feed, id: &str, shown: &str, submission: &str) {
    each_ask(feed, id, |answer, recorded| {
        *answer = Some(shown.into());
        *recorded = Some(submission.into());
    });
}

/// The saved file: `{version, next_id, items: [{id, at_ms, item}]}`. Versions 1 to 6 were
/// `{version, items: [item]}`, and earlier files the bare list of items.
#[derive(Serialize)]
struct Saved<'a> {
    version: u32,
    /// The id the next new item gets, so an id freed by a removed item is never given again.
    next_id: u64,
    items: Vec<FeedEntry<'a>>,
}

fn to_json(feed: &Feed) -> Result<Vec<u8>, ToolError> {
    serde_json::to_vec(&Saved { version: FEED_VERSION, next_id: feed.next, items: feed.entries().collect() }).map_err(|e| ToolError::internal(e.to_string()))
}

/// A writer retains the result of its original read, so a fallback cannot overwrite a file
/// that becomes readable later. Read-only callers use `load`.
#[derive(Debug, Clone)]
pub struct LoadedFeed {
    items: Feed,
    not_loaded: Option<ToolError>,
    damaged: Option<Vec<u8>>,
}

impl LoadedFeed {
    /// Whether a save may write this copy: false after a failed read, whose notice stays shown.
    pub fn can_save(&self) -> bool {
        self.not_loaded.is_none()
    }

    /// Whether this is the saved conversation as written: read and understood, not the history
    /// rebuilt in place of a file that is missing, unreadable or damaged.
    pub fn is_saved_whole(&self) -> bool {
        self.not_loaded.is_none() && self.damaged.is_none()
    }
}

impl Deref for LoadedFeed {
    type Target = Feed;

    fn deref(&self) -> &Self::Target {
        &self.items
    }
}

impl DerefMut for LoadedFeed {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.items
    }
}

const MAX_FEED_BYTES: u64 = 64 * 1024 * 1024;
const DAMAGED_NOTICE: &str = "This project's saved conversation is damaged. Showing the history kept in the project.";
const MISSING_NOTICE: &str = "This project's saved conversation is missing. Showing the history kept in the project.";
/// Added to either notice when the project has stars or saved selections.
const MARKS_LEFT_OUT: &str = "Messages in it that you starred or saved in a selection no longer show there.";
const BACKUP_DIR: &str = "feed-recovery";
static BACKUP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Absence must be established separately: a dangling symlink is still an existing entry.
fn read_previous(path: &Path) -> Result<Option<Vec<u8>>, ToolError> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(ToolError::io(path.display(), e)),
        Ok(_) => {}
    }
    craft_anything_platform::fs::read_file_capped(path, MAX_FEED_BYTES).map(Some).map_err(|error| {
        if error.code == ErrorCode::OverLimit {
            error.with_remediation("The original is unchanged. Keep a copy before restoring a smaller conversation, then reopen the project.")
        } else {
            error
        }
    })
}

/// Parse the bytes once. Inspect the version before converting the already parsed value into
/// items, including when a future version's items are no longer readable by this build.
/// Items saved before version 7 have no ids or times: they are numbered in order, with no time.
fn decode(bytes: &[u8]) -> Result<Option<Feed>, ToolError> {
    let Ok(mut value) = serde_json::from_slice::<Value>(bytes) else { return Ok(None) };
    if value.is_array() {
        return Ok(serde_json::from_value::<Vec<FeedItem>>(value).ok().map(Feed::from));
    }
    let Some(version) = value.get("version").and_then(Value::as_u64) else { return Ok(None) };
    if version > u64::from(FEED_VERSION) {
        return Err(ToolError::unsupported("This project's conversation was saved by a newer Craft Anything, so it isn't changed.")
            .with_remediation("Update Craft Anything and reopen the project to keep its conversation up to date."));
    }
    if version < 7 {
        return Ok(serde_json::from_value::<Vec<FeedItem>>(value["items"].take()).ok().map(Feed::from));
    }
    let next_id = value.get("next_id").and_then(Value::as_u64);
    Ok(serde_json::from_value::<Vec<SavedEntry>>(value["items"].take()).ok().map(|saved| Feed::from_saved(saved, next_id)))
}

/// The largest item number the project's stars and saved selections hold; `None` when they hold
/// none. In place of a file that can't be read, one from a newer Craft Anything among them, it is
/// the time now in milliseconds when the conversation is `rebuilt`, a number no count reaches.
fn last_marked(root: &Path, rebuilt: bool) -> Option<u64> {
    let stars = stars::read(root).map(|stars| stars.iter().map(|s| s.id).max());
    let selected = selections::read(root).map(|all| all.iter().flat_map(|s| &s.messages).copied().max());
    [stars, selected].into_iter().filter_map(|last| last.unwrap_or_else(|_| rebuilt.then(crate::inbox::now_ms))).max()
}

/// The largest item number damaged bytes still say was given out, by their `next_id` or an `id`. A
/// quote inside a message is escaped, so its words are never taken for either.
fn last_claimed(bytes: &[u8]) -> Option<u64> {
    let largest = |key: &[u8]| {
        let numbers = bytes.windows(key.len()).enumerate().filter(|(_, found)| *found == key).filter_map(|(at, _)| {
            let digits: Vec<u8> = bytes[at + key.len()..].trim_ascii_start().iter().copied().take(20).take_while(u8::is_ascii_digit).collect();
            std::str::from_utf8(&digits).ok()?.parse::<u64>().ok()
        });
        numbers.filter(|n| *n <= MAX_HELD).max()
    };
    largest(b"\"next_id\":").map(|next| next.saturating_sub(1)).max(largest(b"\"id\":"))
}

/// The feed for a project: what was saved, else rebuilt from its manifest. Questions still
/// waiting in its inbox are always there.
pub fn load(ws: &Workspace) -> Feed {
    load_for_write(ws).items
}

/// Read a conversation for display on a worker. Saved staged replies stay in writer data,
/// but only matching publication evidence lets a card say the answer was delivered.
pub fn for_display(ws: &Workspace) -> Feed {
    for_display_with(ws, |notice| notice.english())
}

/// Read the same delivery projection with client-specific display wording. CLI and MCP use
/// the English default; the UI translates these notices without changing stored feed data.
pub fn for_display_with(ws: &Workspace, notice: impl FnMut(DeliveryNotice<'_>) -> String) -> Feed {
    let mut items = load(ws);
    project_deliveries_with(&ws.root, &mut items, notice);
    items
}

/// Transient delivery wording, kept separate from the person's question and reply so clients
/// can translate a stable template before inserting those literal values.
pub enum DeliveryNotice<'a> {
    Unconfirmed { question: &'a str, reply: &'a str },
    Retry,
    ReadFailed { reason: &'a str },
}

impl DeliveryNotice<'_> {
    fn english(self) -> String {
        match self {
            Self::Unconfirmed { question, reply } => format!("Your reply to ‘{question}’ is saved, but its delivery isn't confirmed: {reply}"),
            Self::Retry => "Retry these words while the question is still waiting. If it has ended, keep them for your next message.".into(),
            Self::ReadFailed { reason } => format!("Delivery status couldn't be confirmed: {reason}"),
        }
    }
}

/// Project delivery evidence onto a fresh clone of writer data. This performs filesystem I/O;
/// live UI callers run it on a worker, never while drawing or holding their feed mutex.
pub fn project_deliveries(root: &Path, items: &mut Feed) {
    project_deliveries_with(root, items, |notice| notice.english());
}

/// Delivery projection with translated display-only notices, using the same publication
/// evidence and waiting-request decisions as the English default.
pub fn project_deliveries_with(root: &Path, items: &mut Feed, mut notice: impl FnMut(DeliveryNotice<'_>) -> String) {
    let inbox = Inbox::new(root.join("inbox"));
    let mut notices = Vec::new();
    let mut withdrawn_rows = Vec::new();
    for (index, item) in items.iter_mut().enumerate() {
        let FeedItem::Ask { request, answer, submission: Some(submission) } = item else { continue };
        let Some(shown) = answer.as_ref() else { continue };
        let status = inbox.submission_status(&request.id, submission);
        if matches!(status, Ok(SubmissionStatus::Delivered)) {
            continue;
        }
        let withdrawn = matches!(status, Ok(SubmissionStatus::Withdrawn));
        let guidance = match status {
            Err(error) => notice(DeliveryNotice::ReadFailed { reason: &error.for_people() }),
            _ => notice(DeliveryNotice::Retry),
        };
        let row =
            FeedItem::Error { message: notice(DeliveryNotice::Unconfirmed { question: &request.title, reply: shown }), remediation: Some(guidance), log: None };
        notices.push((format!("delivery:{}", request.id), row));
        *answer = None;
        if withdrawn {
            withdrawn_rows.push(index);
        }
    }
    let pending = inbox.pending();
    // A withdrawn question keeps its saved words in the notice, not an answerable old card.
    // Absence from a best-effort pending read is not evidence that the request ended.
    for index in withdrawn_rows.into_iter().rev() {
        items.remove(index);
    }
    // A historical or failed submission must not hide a request that is still waiting.
    for request in pending {
        if !items.iter().any(|item| matches!(item, FeedItem::Ask { request: shown, answer: None, .. } if shown.id == request.id)) {
            let end = items.len();
            items.show(end, &question_row(&request.id), FeedItem::Ask { request, answer: None, submission: None });
        }
    }
    // Keep the most recent run event last. A display-only delivery notice must not look like
    // the error that explains a later Finished event when live events are folded into this copy.
    // Both kinds of row are only shown: their ids name what they are about, and take no number.
    for (index, (key, notice)) in notices.into_iter().enumerate() {
        items.show(index, &key, notice);
    }
}

/// Load a conversation for later edits. A read failure stays read-only until the project is
/// loaded again. Readable damaged bytes are retained for the required backup before saving.
///
/// New items are numbered after every number a star or a saved selection holds, and after what
/// damaged bytes still say was given out. The conversation may have been rebuilt, or be an older
/// copy put back, and a mark made on one message must never come to name another.
pub fn load_for_write(ws: &Workspace) -> LoadedFeed {
    let loaded = read_previous(&ws.root.join(FEED_FILE)).and_then(|previous| match previous {
        None => {
            let mut items = history(ws);
            if let Some(last) = last_marked(&ws.root, true) {
                items.reserve(last);
                items.show(0, "missing", FeedItem::Error { message: MISSING_NOTICE.into(), remediation: Some(MARKS_LEFT_OUT.into()), log: None });
            }
            Ok((items, None))
        }
        Some(bytes) => match decode(&bytes)? {
            Some(mut items) => {
                if let Some(last) = last_marked(&ws.root, false) {
                    items.reserve(last);
                }
                Ok((items, None))
            }
            None => {
                let mut items = history(ws);
                let marked = last_marked(&ws.root, true);
                for last in [marked, last_claimed(&bytes)].into_iter().flatten() {
                    items.reserve(last);
                }
                let mut kept = "The original is unchanged. A complete copy will be kept before saving a new conversation.".to_string();
                if marked.is_some() {
                    kept = format!("{kept} {MARKS_LEFT_OUT}");
                }
                items.show(0, "damaged", FeedItem::Error { message: DAMAGED_NOTICE.into(), remediation: Some(kept), log: None });
                Ok((items, Some(bytes)))
            }
        },
    });
    let (mut feed, damaged) = match loaded {
        Ok(loaded) => loaded,
        Err(error) => {
            let mut items = history(ws);
            items.show(
                0,
                "unreadable",
                FeedItem::Error {
                    message: format!("This project's conversation couldn't be loaded: {}", error.message),
                    remediation: Some(
                        error
                            .remediation
                            .clone()
                            .unwrap_or_else(|| "The original is unchanged. Make it readable, then reopen the project before saving.".into()),
                    ),
                    log: None,
                },
            );
            return LoadedFeed { items, not_loaded: Some(error), damaged: None };
        }
    };
    // Nothing is streaming any more after a restart. A reply's words are kept as saved: what is
    // shown of them is decided when they are drawn (`rounds::shown_reply`), so a rule that reads
    // them is never written back over the builder's text.
    for item in feed.iter_mut() {
        if let FeedItem::Agent { streaming, .. } = item {
            *streaming = false;
        }
    }
    number_saved_checks(&mut feed, &ws.manifest.checks);
    let shown: HashSet<String> = feed.iter().filter_map(|i| if let FeedItem::Ask { request, .. } = i { Some(request.id.clone()) } else { None }).collect();
    for request in Inbox::new(ws.inbox_dir()).pending().into_iter().filter(|r| !shown.contains(&r.id)) {
        let end = feed.len();
        feed.show(end, &question_row(&request.id), FeedItem::Ask { request, answer: None, submission: None });
    }
    LoadedFeed { items: feed, not_loaded: None, damaged }
}

/// Check cards saved before checks were numbered take their number from the manifest's record of
/// the same check (same round, check and time), so two checks of one round get their own titles.
fn number_saved_checks(feed: &mut Feed, recorded: &[CheckResult]) {
    for item in feed.iter_mut() {
        if let FeedItem::Check(c) = item
            && c.number == 0
            && let Some(r) = recorded.iter().find(|r| r.round == c.round && r.check == c.check && r.at_ms == c.at_ms)
        {
            c.number = r.number;
        }
    }
}

/// A feed rebuilt from what a project saved: the request, the checks, the agent's last words,
/// and anything still waiting for an answer.
/// Nothing in it is saved yet: each row is only shown, with an id named after what it is and no
/// time, until a save gives it a number.
pub fn history(ws: &Workspace) -> Feed {
    let m = &ws.manifest;
    let mut feed = Feed::with_request(m.request.clone());
    for (n, check) in m.checks.iter().enumerate() {
        feed.show(feed.len(), &format!("check:{n}"), FeedItem::Check(check.clone()));
    }
    if !m.last_reply.is_empty() {
        feed.show(feed.len(), "reply", FeedItem::Agent { text: m.last_reply.clone(), streaming: false });
    }
    if matches!(m.status, Status::NeedsYou) && !m.note.is_empty() {
        feed.show(feed.len(), "note", FeedItem::Error { message: m.note.clone(), remediation: None, log: None });
    }
    for request in Inbox::new(ws.inbox_dir()).pending() {
        feed.show(feed.len(), &question_row(&request.id), FeedItem::Ask { request, answer: None, submission: None });
    }
    feed
}

/// The shown-only id of a question still waiting that the saved conversation doesn't have.
fn question_row(request: &str) -> String {
    format!("question:{request}")
}

/// Write the feed into the project folder (only one that exists; never creates one). A feed
/// saved by a newer Craft Anything is never written over (docs/file-formats.md).
pub fn save(root: &Path, feed: &mut LoadedFeed) -> Result<(), ToolError> {
    save_with_limit(root, feed, MAX_FEED_BYTES)
}

/// Append one item to the project's conversation, reading the latest feed while holding its lock
/// so an event another writer saved just before it is kept. A notice from outside the run's live
/// feed uses this; [`save`] starts from the caller's snapshot. When no feed file exists yet, it
/// starts from the conversation rebuilt from the project, so the manifest history is kept.
pub fn append(ws: &Workspace, item: FeedItem) -> Result<(), ToolError> {
    if !ws.root.is_dir() {
        return Err(ToolError::new(ErrorCode::FileError, "The project's folder isn't available, so its conversation wasn't saved."));
    }
    // The rebuilt history is only the fallback for a project with no feed file yet. Under the
    // lock an existing feed always wins, so a save that landed meanwhile is never overwritten.
    let fallback = load_for_write(ws).items;
    let _guard = lock_feed(&ws.root)?;
    let path = ws.root.join(FEED_FILE);
    let mut items = match read_previous(&path)? {
        Some(bytes) => match decode(&bytes)? {
            Some(mut items) => {
                if let Some(last) = last_marked(&ws.root, false) {
                    items.reserve(last);
                }
                items
            }
            None => {
                return Err(ToolError::new(ErrorCode::FileError, "This project's saved conversation is damaged, so the notice wasn't saved.")
                    .with_remediation("Reopen the project to read the current conversation. Nothing was written."));
            }
        },
        None => fallback,
    };
    items.number_shown();
    items.push(item);
    let json = to_json(&items)?;
    if json.len() as u64 > MAX_FEED_BYTES {
        return Err(ToolError::new(ErrorCode::OverLimit, "The conversation is too large to save the notice safely. Its saved file is unchanged."));
    }
    crate::project::write_atomic(&path, &json)?;
    #[cfg(unix)]
    std::fs::File::open(&ws.root).and_then(|file| file.sync_all()).map_err(|error| ToolError::io(ws.root.display(), error))?;
    Ok(())
}

/// Report in the project's conversation that an approval was allowed once but "always for this
/// project" couldn't be saved. Best effort: the one-time approval stands, and the person sees why
/// it will be asked again. The notice is appended under the feed lock, so it keeps whatever the
/// run saved just before it and is not overwritten by the next live save (which keeps errors).
/// A run already showing its conversation doesn't reload the feed: the notice appears when the
/// conversation is next read. Live refresh belongs in a separate UI change.
pub fn note_approval_not_saved(ws: &Workspace, error: &ToolError) {
    let guidance = error.remediation.clone().unwrap_or_else(|| error.message.clone());
    let item = FeedItem::Error {
        message: "The action was allowed this time, but \"always for this project\" couldn't be saved.".into(),
        remediation: Some(format!("It will be asked again next time. {guidance}")),
        log: None,
    };
    if let Err(save_error) = append(ws, item) {
        log::warn!("Couldn't report an unsaved approval in {}'s conversation: {}", ws.root.display(), save_error.message);
    }
}

/// Save under the feed lock, keeping receipt-bound answers and error notices another writer
/// appended to the previous file.
fn save_with_limit(root: &Path, feed: &mut LoadedFeed, max_bytes: u64) -> Result<(), ToolError> {
    if let Some(error) = &feed.not_loaded {
        return Err(error.clone());
    }
    if !root.is_dir() {
        return Err(ToolError::new(ErrorCode::FileError, "The project's folder isn't available, so its conversation wasn't saved."));
    }
    // This stable file is never removed by saving. A submitter already owns its request lock;
    // nothing inside this guard may acquire a request lock (request → feed, never the reverse).
    let _guard = lock_feed(root)?;
    let path = root.join(FEED_FILE);
    let previous = read_previous(&path)?;
    if let Some(original) = &feed.damaged
        && previous.as_deref() != Some(original.as_slice())
    {
        return Err(ToolError::new(ErrorCode::FileChanged, "The damaged conversation changed before it could be saved.")
            .with_remediation("Reopen the project to read the current conversation. Nothing was written."));
    }
    let mut items = feed.items.clone();
    let (mut file_items, damaged) = match previous {
        Some(bytes) => match decode(&bytes)? {
            Some(saved) => {
                // Ids another writer gave out are never given again here.
                items.reserve_ids_of(&saved);
                // A notice another writer appended while this snapshot was in memory (a failed
                // "always" save) isn't in it; keep it in the file, or the live run's next save
                // erases it. The live snapshot is not refreshed here: the notice appears when the
                // conversation is next read (a known limitation; live refresh is a separate UI
                // change). Nothing removes an Error item on purpose today: runs only add them,
                // plan updates drop Plan rows, and delivery projection drops withdrawn Ask rows.
                // This merge relies on that; a future writer that clears a failure row must
                // record the removal here, or the previous file's copy returns on every save.
                let kept_errors: Vec<(Meta, FeedItem)> =
                    saved.entries().filter(|e| matches!(e.item, FeedItem::Error { .. })).map(|e| (Meta { id: e.id, at_ms: e.at_ms }, e.item.clone())).collect();
                merge_submissions(root, &mut items, saved)?;
                // Rows that were only shown are saved now, so they take numbers.
                items.number_shown();
                let mut file_items = items.clone();
                // Keep the latest run event at the tail: TextDelta folds only into a streaming
                // Agent that is last, and a failed Finished adds its message unless an Error is
                // last. A notice goes just before the latest event, not after it.
                let at = file_items.len().saturating_sub(1);
                let missing: Vec<(Meta, FeedItem)> = kept_errors.into_iter().filter(|(_, error)| !file_items.contains(error)).collect();
                for (k, (meta, error)) in missing.into_iter().enumerate() {
                    file_items.adopt(at + k, meta.id, meta.at_ms, error);
                }
                // A kept notice whose id this writer had given out meanwhile got a new one.
                items.reserve_ids_of(&file_items);
                (file_items, None)
            }
            None => {
                items.number_shown();
                (items.clone(), Some(bytes))
            }
        },
        None => {
            items.number_shown();
            (items.clone(), None)
        }
    };
    let backup = damaged.as_ref().map(|_| unused_backup_path(root)).transpose()?;
    if let Some(backup) = &backup {
        let mut kept_at = format!("The complete original is kept at {}.", backup.display());
        if last_marked(root, true).is_some() {
            kept_at = format!("{kept_at} {MARKS_LEFT_OUT}");
        }
        let notice = FeedItem::Error { message: DAMAGED_NOTICE.into(), remediation: Some(kept_at), log: None };
        let is_notice = |item: &FeedItem| matches!(item, FeedItem::Error { message, .. } if message == DAMAGED_NOTICE);
        for target in [&mut items, &mut file_items] {
            if let Some(item) = target.iter_mut().find(|item| is_notice(item)) {
                *item = notice.clone();
            }
        }
        // One notice with one id in both copies.
        if !file_items.iter().any(is_notice) {
            file_items.insert(0, notice.clone());
        }
        if !items.iter().any(is_notice)
            && let Some(id) = file_items.id(0)
        {
            items.adopt(0, id, file_items.at_ms(0), notice);
        }
    }
    let json = to_json(&file_items)?;
    if json.len() as u64 > max_bytes {
        return Err(ToolError::new(ErrorCode::OverLimit, "The conversation is too large to save safely. Its saved file is unchanged."));
    }
    if let Some((backup, bytes)) = backup.as_ref().zip(damaged.as_ref()) {
        keep_damaged(root, backup, bytes)?;
    }
    crate::project::write_atomic(&path, &json)?;
    feed.items = items;
    feed.damaged = None;
    #[cfg(unix)]
    std::fs::File::open(root).and_then(|file| file.sync_all()).map_err(|error| ToolError::io(root.display(), error))?;
    Ok(())
}

/// Choose a name without writing anything, so the final notice fits the save limit before a
/// recovery copy is made. The writer still uses `create_new` if another process takes the name.
fn unused_backup_path(root: &Path) -> Result<PathBuf, ToolError> {
    let dir = root.join(BACKUP_DIR);
    for _ in 0..64 {
        let id = BACKUP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = dir.join(format!("feed-{}-{id}.json", std::process::id()));
        match std::fs::symlink_metadata(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(path),
            Ok(_) => continue,
            Err(error) => return Err(ToolError::io(path.display(), error)),
        }
    }
    Err(ToolError::new(ErrorCode::FileError, "Couldn't reserve a new conversation recovery copy. The original is unchanged."))
}

/// Keep one new, private copy. These are personal recovery files: never overwrite or delete an
/// existing entry, including a partial copy left by a failed write.
fn keep_damaged(root: &Path, path: &Path, bytes: &[u8]) -> Result<(), ToolError> {
    let dir = root.join(BACKUP_DIR);
    match std::fs::create_dir(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            if !std::fs::symlink_metadata(&dir).map_err(|e| ToolError::io(dir.display(), e))?.is_dir() {
                return Err(ToolError::invalid(format!("{} is not a recovery folder", dir.display())));
            }
        }
        Err(error) => return Err(ToolError::io(dir.display(), error)),
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|error| ToolError::io(path.display(), error))?;
    file.write_all(bytes).and_then(|()| file.sync_all()).map_err(|e| {
        ToolError::io(path.display(), e).with_remediation("The original conversation is unchanged. The incomplete copy is kept at the reported path.")
    })?;
    #[cfg(unix)]
    for parent in [&dir, root] {
        std::fs::File::open(parent).and_then(|file| file.sync_all()).map_err(|e| ToolError::io(parent.display(), e))?;
    }
    Ok(())
}

/// Record an answer given while no run is going (straight into the saved feed). `request` is the
/// question, taken before it was answered: one the saved conversation doesn't have yet (posted
/// from outside a run) is added with its answer, rather than lost once it stops waiting (#176).
pub fn record_answer(ws: &Workspace, request: &Request, shown: &str) -> Result<(), ToolError> {
    let mut feed = load_for_write(ws);
    if !feed.iter().any(|i| matches!(i, FeedItem::Ask { request: r, .. } if r.id == request.id)) {
        feed.push(FeedItem::Ask { request: request.clone(), answer: None, submission: None });
    }
    answered(&mut feed, &request.id, shown);
    save(&ws.root, &mut feed)
}

/// Persist the exact reply while the inbox owns its request lock. Failure is returned before
/// answer publication, so the waiting agent cannot consume words that were never saved.
pub(crate) fn record_submission(ws: &Workspace, request: &Request, shown: &str, submission: &str) -> Result<(), ToolError> {
    let mut feed = load_for_write(ws);
    if !feed.iter().any(|item| matches!(item, FeedItem::Ask { request: current, .. } if current.id == request.id)) {
        feed.push(FeedItem::Ask { request: request.clone(), answer: None, submission: None });
    }
    submitted(&mut feed, &request.id, shown, submission);
    save(&ws.root, &mut feed)
}

/// Take the project's feed lock, creating the reserved inbox first. The returned file holds the
/// lock; dropping it releases it.
fn lock_feed(root: &Path) -> Result<std::fs::File, ToolError> {
    crate::inbox::ensure_dir(root)?;
    let path = root.join(FEED_LOCK);
    let file = craft_anything_platform::fs::open_lock_file(&path, true)?;
    let started = std::time::Instant::now();
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(file),
            Err(std::fs::TryLockError::WouldBlock) if started.elapsed() < std::time::Duration::from_secs(2) => {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            Err(std::fs::TryLockError::WouldBlock) => {
                return Err(ToolError::new(ErrorCode::TimedOut, "Another writer is saving this project's conversation.")
                    .with_remediation("Keep your reply and retry after that save finishes."));
            }
            Err(std::fs::TryLockError::Error(error)) => return Err(ToolError::io(path.display(), error)),
        }
    }
}

/// Merge only receipt-bound answers, under the feed lock. Independent requests may have
/// loaded the same old feed; each save must retain the other one's already persisted words.
/// A saved row this writer doesn't have joins with its saved id; one it has keeps its own id.
fn merge_submissions(root: &Path, items: &mut Feed, saved: Feed) -> Result<(), ToolError> {
    let inbox = Inbox::new(root.join("inbox"));
    for (meta, item) in saved.into_parts() {
        let FeedItem::Ask { request, submission: Some(saved_id), .. } = &item else { continue };
        let Some(at) = items.iter().position(|item| matches!(item, FeedItem::Ask { request: local, .. } if local.id == request.id)) else {
            let end = items.len();
            items.adopt(end, meta.id, meta.at_ms, item);
            continue;
        };
        // A question this writer only showed is the saved row: it takes the saved id.
        items.claim(at, meta);
        let Some(local) = items.get_mut(at) else { continue };
        let FeedItem::Ask { submission: local_id, .. } = local else { continue };
        if local_id.as_ref().is_none_or(|local_id| local_id == saved_id) {
            *local = item;
            continue;
        }
        let current = inbox.current_submission(&request.id)?;
        if current == *local_id {
            continue;
        }
        // A different staged receipt can belong to a retry whose feed save failed. It does
        // not supersede the reply already on disk. Keep that reply while retaining this
        // writer's other events, rather than making every later save fail on its stale row.
        *local = item;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::RequestKind;
    use crate::workspace::TargetRef;

    // Existing format fixtures seed a writable value directly. Production writers retain load state.
    fn save(root: &Path, items: &[FeedItem]) -> Result<(), ToolError> {
        super::save(root, &mut LoadedFeed { items: Feed::from(items.to_vec()), not_loaded: None, damaged: None })
    }

    /// A notice appended while a live run's feed snapshot is open in memory is kept in the file
    /// when that snapshot saves, without refreshing the live snapshot; it appears on the next read.
    #[test]
    fn a_saved_notice_stays_in_the_file_until_the_next_read() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Keep the conversation", TargetRef::None).unwrap();
        let mut live = load_for_write(&ws);
        live.push(FeedItem::Step { step: Step::Build, text: "building".into() });
        super::save(&ws.root, &mut live).unwrap();
        let mut snapshot = load_for_write(&ws);
        note_approval_not_saved(&ws, &ToolError::new(ErrorCode::TimedOut, "busy"));
        snapshot.push(FeedItem::Step { step: Step::Check, text: "checking".into() });
        super::save(&ws.root, &mut snapshot).unwrap();
        let saved = load(&ws);
        assert!(saved.iter().any(|item| matches!(item, FeedItem::Step { text, .. } if text == "checking")), "{saved:?}");
        assert!(saved.iter().any(|item| matches!(item, FeedItem::Error { message, .. } if message.contains("always for this project"))), "{saved:?}");
        assert!(matches!(saved.last(), Some(FeedItem::Step { text, .. }) if text == "checking"), "the latest run event stays at the tail: {saved:?}");
        assert!(
            !snapshot.items.iter().any(|item| matches!(item, FeedItem::Error { message, .. } if message.contains("always for this project"))),
            "the live snapshot isn't refreshed: {:?}",
            snapshot.items
        );
        let reopened = load_for_write(&ws);
        assert!(
            reopened.items.iter().any(|item| matches!(item, FeedItem::Error { message, .. } if message.contains("always for this project"))),
            "{:?}",
            reopened.items
        );
        assert!(matches!(reopened.items.last(), Some(FeedItem::Step { text, .. }) if text == "checking"), "{:?}", reopened.items);
    }

    /// The append reads the latest feed under its lock, so an event saved just before it stays.
    #[test]
    fn an_appended_notice_keeps_a_concurrent_event() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Keep the conversation", TargetRef::None).unwrap();
        let mut concurrent = load_for_write(&ws);
        concurrent.push(FeedItem::Step { step: Step::Build, text: "building".into() });
        super::save(&ws.root, &mut concurrent).unwrap();
        note_approval_not_saved(&ws, &ToolError::new(ErrorCode::TimedOut, "busy"));
        let saved = load(&ws);
        assert!(saved.iter().any(|item| matches!(item, FeedItem::Step { text, .. } if text == "building")), "{saved:?}");
        assert!(saved.iter().any(|item| matches!(item, FeedItem::Error { message, .. } if message.contains("always for this project"))), "{saved:?}");
    }

    /// With no feed file yet, the append starts from the conversation rebuilt from the project,
    /// so the manifest history is not replaced by the notice alone.
    #[test]
    fn an_appended_notice_keeps_the_manifest_history() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Keep the history", TargetRef::None).unwrap();
        assert!(!ws.root.join(FEED_FILE).exists(), "no feed saved yet");
        note_approval_not_saved(&ws, &ToolError::invalid("busy"));
        let saved = load(&ws);
        assert!(saved.iter().any(|item| matches!(item, FeedItem::User(UserItem::Text(text)) if text == "Keep the history")), "{saved:?}");
        assert!(saved.iter().any(|item| matches!(item, FeedItem::Error { message, .. } if message.contains("always for this project"))), "{saved:?}");
    }

    #[test]
    fn a_failed_new_retry_does_not_block_a_stale_runs_later_events() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Keep the conversation", TargetRef::None).unwrap();
        let inbox = Inbox::new(ws.inbox_dir());
        let id = inbox.post(RequestKind::Question, "Which colour?", "", Vec::new(), true, None).unwrap();
        let answer = |text: &str| crate::inbox::Answer { text: Some(text.into()), ..Default::default() };
        let stage_saved = |text: &str| {
            inbox.answer_with(&id, &answer(text), text, |request, submission| {
                record_submission(&ws, request, text, submission)?;
                Err(ToolError::invalid("Publication was interrupted."))
            })
        };
        assert!(stage_saved("Blue").is_err());
        let mut live = load_for_write(&ws);
        assert!(stage_saved("Green").is_err());
        let saved_reply = load(&ws).into_iter().find(|item| matches!(item, FeedItem::Ask { request, .. } if request.id == id)).unwrap();
        assert!(matches!(&saved_reply, FeedItem::Ask { answer: Some(shown), .. } if shown == "Green"));
        assert!(inbox.answer_with(&id, &answer("Red"), "Red", |_, _| Err(ToolError::invalid("The new reply could not be saved."))).is_err());

        let event = FeedItem::Agent { text: "The run continued while the retry was pending.".into(), streaming: false };
        live.push(event.clone());
        super::save(&ws.root, &mut live).expect("a failed newer retry must not block later run events");
        for items in [&live.items, &load(&ws)] {
            assert!(items.contains(&saved_reply), "the already saved reply survives the stale writer");
            assert!(items.contains(&event), "unsaved run events are reconciled with the saved reply");
        }
        let mut displayed = live.items.clone();
        project_deliveries(&ws.root, &mut displayed);
        assert!(displayed.iter().any(|item| matches!(item, FeedItem::Ask { request, answer: None, .. } if request.id == id)));
        assert!(displayed.iter().any(|item| matches!(item, FeedItem::Error { message, .. } if message.contains("Green"))));

        inbox.answer_recorded(&ws, &id, &answer("Red"), "Red").unwrap();
        let saved = load(&ws);
        assert!(saved.contains(&event));
        assert!(saved.iter().any(|item| matches!(item, FeedItem::Ask { request, answer: Some(shown), .. } if request.id == id && shown == "Red")));
    }

    #[test]
    fn delivery_notices_translate_templates_without_changing_saved_words() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Keep the words", TargetRef::None).unwrap();
        let inbox = Inbox::new(ws.inbox_dir());
        let id = inbox.post(RequestKind::Question, "Question {reply}", "", Vec::new(), true, None).unwrap();
        let shown = "Reply {question}";
        let answer = crate::inbox::Answer { text: Some(shown.into()), ..Default::default() };
        assert!(
            inbox
                .answer_with(&id, &answer, shown, |request, submission| {
                    record_submission(&ws, request, shown, submission)?;
                    Err(ToolError::invalid("Publication was interrupted."))
                })
                .is_err()
        );
        let saved = std::fs::read(ws.root.join(FEED_FILE)).unwrap();
        for unreadable in [false, true] {
            if unreadable {
                std::fs::write(ws.inbox_dir().join(format!("{id}.delivery.json")), b"malformed receipt").unwrap();
            }
            let translated = for_display_with(&ws, |notice| match notice {
                DeliveryNotice::Unconfirmed { question, reply } => {
                    craft_anything_platform::text::fill("Saved reply: {reply}; question: {question}", &[("reply", reply), ("question", question)])
                }
                DeliveryNotice::Retry => "Translated retry guidance".into(),
                DeliveryNotice::ReadFailed { reason } => format!("Translated failure: {reason}"),
            });
            let (message, guidance) = translated
                .iter()
                .find_map(|item| match item {
                    FeedItem::Error { message, remediation, .. } if message.starts_with("Saved reply:") => Some((message, remediation.as_deref().unwrap())),
                    _ => None,
                })
                .expect("the projected notice uses the client's wording");
            assert_eq!(message, "Saved reply: Reply {question}; question: Question {reply}", "inserted user text remains literal");
            assert!(if unreadable { guidance.starts_with("Translated failure:") } else { guidance == "Translated retry guidance" });
            assert_eq!(std::fs::read(ws.root.join(FEED_FILE)).unwrap(), saved, "translation never changes the saved reply or receipt identity");
            if unreadable {
                assert_eq!(std::fs::read(ws.inbox_dir().join(format!("{id}.delivery.json"))).unwrap(), b"malformed receipt");
            }
            assert!(translated.iter().any(|item| matches!(item, FeedItem::Ask { request, answer: None, .. } if request.id == id)));
        }
    }

    #[test]
    fn an_unusable_inbox_does_not_redirect_the_feed_lock_or_replace_history() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Keep my conversation", TargetRef::None).unwrap();
        let original = br#"{"version":5,"items":[{"User":"Keep this conversation"}]}"#;
        let path = ws.root.join(FEED_FILE);
        std::fs::write(&path, original).unwrap();
        let mut loaded = load_for_write(&ws);
        loaded.push(FeedItem::Paused);
        let before = loaded.items.clone();
        std::fs::remove_dir_all(ws.inbox_dir()).unwrap();
        std::fs::write(ws.inbox_dir(), b"An unexpected record").unwrap();
        assert!(super::save(&ws.root, &mut loaded).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(std::fs::read(ws.inbox_dir()).unwrap(), b"An unexpected record");
        assert_eq!(loaded.items, before);

        #[cfg(unix)]
        {
            std::fs::remove_file(ws.inbox_dir()).unwrap();
            let outside = d.path().join("outside");
            std::fs::create_dir(&outside).unwrap();
            std::os::unix::fs::symlink(&outside, ws.inbox_dir()).unwrap();
            assert!(super::save(&ws.root, &mut loaded).is_err());
            assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "a linked inbox cannot receive our lock");
            assert_eq!(std::fs::read(&path).unwrap(), original);
            assert_eq!(loaded.items, before);
        }
    }

    #[test]
    fn an_unreadable_feed_stays_read_only_after_it_is_repaired() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Fallback", TargetRef::None).unwrap();
        let path = ws.root.join(FEED_FILE);
        std::fs::create_dir(&path).unwrap();
        let mut loaded = load_for_write(&ws);
        std::fs::remove_dir(&path).unwrap();
        let repaired = br#"{"version":5,"items":[{"User":"Keep this conversation"}]}"#;
        std::fs::write(&path, repaired).unwrap();
        loaded.push(FeedItem::Paused);
        assert!(super::save(&ws.root, &mut loaded).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), repaired);
    }

    #[test]
    fn damaged_bytes_are_kept_and_the_copy_is_reported_before_replacement() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Fallback", TargetRef::None).unwrap();
        let path = ws.root.join(FEED_FILE);
        let original = b"{\"version\":5,\"items\":[\xff\x00";
        std::fs::write(&path, original).unwrap();
        let dir = ws.root.join(BACKUP_DIR);
        std::fs::create_dir(&dir).unwrap();
        let personal = dir.join("personal-notes.txt");
        std::fs::write(&personal, "Keep my notes").unwrap();
        let mut loaded = load_for_write(&ws);
        loaded.push(FeedItem::Paused);
        super::save(&ws.root, &mut loaded).unwrap();
        let backup = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).find(|p| p != &personal).unwrap();
        assert_eq!(std::fs::read(&backup).unwrap(), original);
        assert_eq!(std::fs::read_to_string(&personal).unwrap(), "Keep my notes");
        assert!(
            load(&ws).iter().any(|item| matches!(item, FeedItem::Error { remediation: Some(message), .. } if message.contains(&backup.display().to_string())))
        );
        super::save(&ws.root, &mut loaded).unwrap();
        assert_eq!(std::fs::read_dir(dir).unwrap().count(), 2, "ordinary saves do not make more backups");
    }

    #[test]
    fn a_failed_backup_does_not_replace_the_source_or_claim_success() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Fallback", TargetRef::None).unwrap();
        let path = ws.root.join(FEED_FILE);
        let original = b"broken bytes";
        std::fs::write(&path, original).unwrap();
        let blocked = ws.root.join(BACKUP_DIR);
        std::fs::write(&blocked, "An existing personal file").unwrap();
        let mut loaded = load_for_write(&ws);
        let before = loaded.items.clone();
        assert!(super::save(&ws.root, &mut loaded).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original);
        assert_eq!(loaded.items, before);
        assert_eq!(std::fs::read_to_string(&blocked).unwrap(), "An existing personal file");
        std::fs::remove_file(blocked).unwrap();
        super::save(&ws.root, &mut loaded).unwrap();
        assert_ne!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn oversized_save_retries_leave_damaged_bytes_without_recovery_copies() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Fallback", TargetRef::None).unwrap();
        let path = ws.root.join(FEED_FILE);
        let mut loaded = load_for_write(&ws);
        let original = b"broken conversation";
        std::fs::write(&path, original).unwrap();
        let before = loaded.items.clone();
        let without_path = to_json(&before).unwrap().len() as u64;
        let dir = ws.root.join(BACKUP_DIR);

        // The original items fit; adding the complete recovery path is what exceeds the limit.
        // Use a small limit to exercise the real save path without a 64 MiB fixture.
        for _ in 0..2 {
            assert_eq!(save_with_limit(&ws.root, &mut loaded, without_path).unwrap_err().code, ErrorCode::OverLimit);
            assert!(!dir.exists(), "a rejected save must not create a recovery folder or copy");
            assert_eq!(std::fs::read(&path).unwrap(), original);
            assert_eq!(loaded.items, before);
        }

        std::fs::create_dir(&dir).unwrap();
        let personal = dir.join("personal-notes.txt");
        std::fs::write(&personal, "Keep my notes").unwrap();
        assert_eq!(save_with_limit(&ws.root, &mut loaded, without_path).unwrap_err().code, ErrorCode::OverLimit);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        assert_eq!(std::fs::read_to_string(&personal).unwrap(), "Keep my notes");

        super::save(&ws.root, &mut loaded).unwrap();
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "a later valid save keeps exactly one complete copy");
        let backup = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).find(|p| p != &personal).unwrap();
        assert_eq!(std::fs::read(backup).unwrap(), original);
        assert_ne!(std::fs::read(path).unwrap(), original);
    }

    #[test]
    fn a_damaged_feed_replaced_elsewhere_must_be_loaded_again() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Fallback", TargetRef::None).unwrap();
        let path = ws.root.join(FEED_FILE);
        std::fs::write(&path, "damaged").unwrap();
        let mut loaded = load_for_write(&ws);
        let repaired = br#"[{"User":"Recovered elsewhere"}]"#;
        std::fs::write(&path, repaired).unwrap();
        assert_eq!(super::save(&ws.root, &mut loaded).unwrap_err().code, ErrorCode::FileChanged);
        assert_eq!(std::fs::read(path).unwrap(), repaired);
        assert!(!ws.root.join(BACKUP_DIR).exists());
    }

    #[test]
    fn oversized_and_newer_feeds_cannot_be_replaced_by_fallback_history() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Fallback", TargetRef::None).unwrap();
        let path = ws.root.join(FEED_FILE);
        std::fs::File::create(&path).unwrap().set_len(MAX_FEED_BYTES + 1).unwrap();
        let mut loaded = load_for_write(&ws);
        assert_eq!(super::save(&ws.root, &mut loaded).unwrap_err().code, ErrorCode::OverLimit);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), MAX_FEED_BYTES + 1);
        let future = br#"{"version":999,"items":{"future":"shape"}}"#;
        std::fs::write(&path, future).unwrap();
        let mut loaded = load_for_write(&ws);
        assert_eq!(super::save(&ws.root, &mut loaded).unwrap_err().code, ErrorCode::NotSupported);
        assert_eq!(std::fs::read(path).unwrap(), future);
        assert!(!ws.root.join(BACKUP_DIR).exists());
    }

    #[test]
    fn file_formats_doc_lists_current_manifest_and_feed_versions() {
        let doc = include_str!("../../../docs/file-formats.md");
        let manifest = format!("`MANIFEST_VERSION` = {} ", crate::workspace::MANIFEST_VERSION);
        let feed = format!("`FEED_VERSION` = {} ", FEED_VERSION);
        assert!(doc.contains(&manifest), "docs/file-formats.md must list {manifest}");
        assert!(doc.contains(&feed), "docs/file-formats.md must list {feed}");
    }

    #[test]
    fn history_rebuilds_from_the_manifest() {
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "x", "Clone it", TargetRef::None).unwrap();
        ws.manifest.checks.push(CheckResult { similarity: Some(70.0), ..CheckResult::new(CheckResult::WEB_VISUAL, 1, true, "") });
        ws.manifest.last_reply = "Built a page.".into();
        ws.save().unwrap();
        Inbox::new(ws.inbox_dir()).post(RequestKind::Question, "Blue or red?", "", vec![], true, None).unwrap();
        let f = history(&ws);
        assert!(matches!(&f[0], FeedItem::User(r) if r.text() == "Clone it"));
        assert!(matches!(f.last(), Some(FeedItem::Ask { answer: None, .. })), "pending questions come back");
        assert_eq!(f.len(), 4);
    }

    /// #2814: a project saved before checks were numbered (two checks of round 1, both without a
    /// number in craft.json and feed.json) opens with each card numbered by its place.
    #[test]
    fn checks_saved_before_they_were_numbered_get_their_places() {
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "x", "Clone it", TargetRef::None).unwrap();
        let round = [CheckResult::new(CheckResult::BUILD, 1, true, "Build succeeded."), CheckResult::new("mechanics", 1, true, "All there.")];
        ws.manifest.checks.extend(round.iter().cloned());
        ws.save().unwrap();
        assert!(!std::fs::read_to_string(ws.root.join(crate::workspace::MANIFEST)).unwrap().contains("\"number\""), "saved as an older build would");
        save(&ws.root, &round.iter().cloned().map(FeedItem::Check).collect::<Vec<_>>()).unwrap();
        let ws = Workspace::open(&ws.root).unwrap();
        assert_eq!(ws.manifest.checks.iter().map(|c| c.number).collect::<Vec<_>>(), [1, 2]);
        let numbers = |feed: &[FeedItem]| feed.iter().filter_map(|i| if let FeedItem::Check(c) = i { Some(c.number) } else { None }).collect::<Vec<_>>();
        assert_eq!(numbers(&load(&ws)), [1, 2], "the saved feed's cards");
        assert_eq!(numbers(&history(&ws)), [1, 2], "a feed rebuilt from craft.json");
    }

    #[test]
    fn a_prompt_keeps_its_pictures_with_it() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Clone it", TargetRef::None).unwrap();
        let pictures = vec![ws.root.join("attachments/picture-1.png"), ws.root.join("attachments/picture-2.webp")];
        save(&ws.root, &[FeedItem::User(UserItem::new("Make it blue".into(), pictures.clone()))]).unwrap();
        let loaded = load(&ws);
        assert!(matches!(&loaded[0], FeedItem::User(u) if u.text() == "Make it blue" && u.pictures() == pictures.as_slice()));
        // A prompt with no pictures is still saved as the plain string older feeds hold.
        save(&ws.root, &[FeedItem::User(UserItem::new("Add tags".into(), Vec::new()))]).unwrap();
        let raw: Value = serde_json::from_slice(&std::fs::read(ws.root.join(FEED_FILE)).unwrap()).unwrap();
        assert_eq!(raw["items"][0]["item"]["User"], "Add tags");
        assert!(raw["items"][0]["item"]["User"].is_string());
    }

    /// #504: a plan card can be folded, the steps stay in the conversation, and a folded plan stays
    /// folded after a restart. A file from before folding (version 3) still shows its plan.
    #[test]
    fn a_folded_plan_stays_folded_and_its_steps_are_kept() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "A game", TargetRef::None).unwrap();
        let steps = vec![PlanStep { text: "Lay out the arena".into(), doing: "Laying out the arena".into(), status: PlanStatus::Doing }];
        save(&ws.root, &[FeedItem::User(UserItem::Text("A game".into())), FeedItem::Plan(steps.clone())]).unwrap();
        assert!(visible_plan(&load(&ws)).is_some(), "the plan shows before it's folded");
        assert!(dismiss_plan_saved(&ws).unwrap(), "the plan folds");
        let folded = load(&ws);
        assert!(visible_plan(&folded).is_none(), "folded after a restart too");
        assert!(folded.iter().any(|i| matches!(i, FeedItem::Plan(p) if p == &steps)), "the steps are kept");
        assert!(!dismiss_plan_saved(&ws).unwrap(), "folding again changes nothing");
        save(&ws.root, &[FeedItem::User(UserItem::Text("Hi".into()))]).unwrap();
        assert!(!dismiss_plan_saved(&ws).unwrap(), "a conversation with no plan has nothing to fold");
        std::fs::write(ws.root.join(FEED_FILE), br#"{"version":3,"items":[{"Plan":[{"text":"Lay out","doing":"Laying out","status":"Doing"}]}]}"#).unwrap();
        assert!(visible_plan(&load(&ws)).is_some(), "a version 3 plan still shows");
    }

    /// #504: a step marked stopped when a run ended stays in the saved conversation (it's part of
    /// the plan card's data, not a display flourish).
    #[test]
    fn a_stopped_step_is_kept_across_saves() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "A game", TargetRef::None).unwrap();
        let steps = vec![
            PlanStep { text: "Lay out the arena".into(), doing: "Laying out the arena".into(), status: PlanStatus::Done },
            PlanStep { text: "Add the snake".into(), doing: "Adding the snake".into(), status: PlanStatus::Stopped },
            PlanStep { text: "Keep score".into(), doing: "Keeping score".into(), status: PlanStatus::Todo },
        ];
        save(&ws.root, &[FeedItem::User(UserItem::Text("A game".into())), FeedItem::Plan(steps)]).unwrap();
        let loaded = load(&ws);
        assert!(matches!(visible_plan(&loaded), Some(p) if p.iter().any(|s| s.status == PlanStatus::Stopped)));
    }

    /// A saved reply is loaded, and saved again, word for word: what is shown of it is decided when
    /// it is drawn, so a `[next]` table quoted in a code block, or a block left open, is never lost.
    #[test]
    fn a_saved_reply_is_loaded_and_saved_again_word_for_word() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Clone it", TargetRef::None).unwrap();
        let replies = [
            "Put this in settings.toml:\n\n```toml\n[server]\nport = 8080\n\n[next]\nopen_browser = true\n```\n\nThen run it.",
            "Add this to the file:\n[next]\nopen_browser = true",
        ];
        let items: Vec<FeedItem> = replies.iter().map(|r| FeedItem::Agent { text: (*r).into(), streaming: false }).collect();
        save(&ws.root, &items).unwrap();
        let mut loaded = load_for_write(&ws);
        let texts = |f: &[FeedItem]| f.iter().filter_map(|i| if let FeedItem::Agent { text, .. } = i { Some(text.clone()) } else { None }).collect::<Vec<_>>();
        assert_eq!(texts(&loaded), replies, "loaded as saved");
        super::save(&ws.root, &mut loaded).unwrap();
        assert_eq!(texts(&load(&ws)), replies, "and saved again as it was");
    }

    #[test]
    fn older_files_load_answers_are_kept_and_newer_files_are_left_alone() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Clone it", TargetRef::None).unwrap();
        save(&ws.root, &[FeedItem::User(UserItem::Text("Clone it".into())), FeedItem::Agent { text: "Done.".into(), streaming: true }]).unwrap();
        assert!(matches!(load(&ws).as_slice(), [FeedItem::User(_), FeedItem::Agent { streaming: false, .. }]), "nothing streams after a restart");
        let raw: Value = serde_json::from_slice(&std::fs::read(ws.root.join(FEED_FILE)).unwrap()).unwrap();
        assert_eq!(raw["version"], FEED_VERSION);
        // A feed saved before versioning (the bare list) still loads.
        std::fs::write(ws.root.join(FEED_FILE), br#"[{"User":"Old request"}]"#).unwrap();
        assert!(matches!(load(&ws).as_slice(), [FeedItem::User(r)] if r.text() == "Old request"));
        // Answers given with no run going are saved too.
        let inbox = Inbox::new(ws.inbox_dir());
        let id = inbox.post(RequestKind::Question, "Blue or red?", "", vec![], true, None).unwrap();
        let question = inbox.pending().into_iter().find(|r| r.id == id).unwrap();
        inbox.answer(&id, &crate::inbox::Answer { choice: Some("Blue".into()), ..Default::default() }).unwrap();
        record_answer(&ws, &question, "Blue").unwrap();
        assert!(std::fs::read_to_string(ws.root.join(FEED_FILE)).unwrap().contains("\"Blue\""));
        // #176: one the saved conversation never had (posted from outside a run, answered before
        // anything saved it) is kept with its answer, once, and still after the inbox forgets it.
        save(&ws.root, &[FeedItem::User(UserItem::Text("Clone it".into()))]).unwrap();
        let id = inbox.post(RequestKind::Question, "Which scope?", "", vec![], true, None).unwrap();
        let question = inbox.pending().into_iter().find(|r| r.id == id).unwrap();
        inbox.answer(&id, &crate::inbox::Answer { choice: Some("Minimal".into()), ..Default::default() }).unwrap();
        let _ = std::fs::remove_file(inbox.dir().join(format!("{id}.request.json")));
        let _ = std::fs::remove_file(inbox.dir().join(format!("{id}.answer.json")));
        record_answer(&ws, &question, "Minimal").unwrap();
        let asks =
            |f: &[FeedItem]| f.iter().filter(|i| matches!(i, FeedItem::Ask { request, answer: Some(a), .. } if request.id == id && a == "Minimal")).count();
        assert_eq!(asks(&load(&ws)), 1, "kept with its answer");
        record_answer(&ws, &question, "Minimal").unwrap();
        assert_eq!(asks(&load(&ws)), 1, "not twice");
        // One from a newer Craft Anything is shown as far as we can, never written over.
        let newer = br#"{"version":99,"items":[{"User":"From the future"}],"extra":1}"#;
        std::fs::write(ws.root.join(FEED_FILE), newer).unwrap();
        assert!(save(&ws.root, &[FeedItem::User(UserItem::Text("x".into()))]).is_err());
        assert_eq!(std::fs::read(ws.root.join(FEED_FILE)).unwrap(), newer);
        // The version just after this one, in today's item shape, is refused the same way.
        let next = format!(r#"{{"version":{},"next_id":2,"items":[{{"id":1,"at_ms":5,"item":{{"User":"Next"}}}}]}}"#, FEED_VERSION + 1);
        std::fs::write(ws.root.join(FEED_FILE), &next).unwrap();
        let mut loaded = load_for_write(&ws);
        loaded.push(FeedItem::Paused);
        assert_eq!(super::save(&ws.root, &mut loaded).unwrap_err().code, ErrorCode::NotSupported);
        assert_eq!(std::fs::read(ws.root.join(FEED_FILE)).unwrap(), next.as_bytes());
    }

    fn ids(feed: &Feed) -> Vec<FeedId> {
        feed.entries().map(|e| e.id).collect()
    }

    fn unique(feed: &Feed) -> bool {
        ids(feed).iter().collect::<HashSet<_>>().len() == feed.len()
    }

    /// What is made from a feed is made again from the first item [`Feed::unchanged_since`] doesn't
    /// vouch for: it never vouches for one that changed, and a reply growing at the end leaves all
    /// before it.
    #[test]
    fn a_feed_knows_what_is_unchanged_since_a_stamp() {
        let mut feed: Feed = (0..200).map(|n| FeedItem::Step { step: Step::Build, text: n.to_string() }).collect();
        type Change = (&'static str, fn(&mut Feed));
        let changes: [Change; 14] = [
            ("push", |f| f.push(FeedItem::Paused)),
            ("last_mut", |f| *f.last_mut().unwrap() = FeedItem::PlanDismissed),
            ("get_mut", |f| *f.get_mut(120).unwrap() = FeedItem::Paused),
            ("insert", |f| f.insert(90, FeedItem::PlanDismissed)),
            ("found from the end", |f| *f.iter_mut().rev().nth(3).unwrap() = FeedItem::PlanDismissed),
            ("found from the start", |f| *f.iter_mut().nth(60).unwrap() = FeedItem::Paused),
            ("show", |f| f.show(70, "row", FeedItem::Paused)),
            ("number_shown", Feed::number_shown),
            ("remove", |f| drop(f.remove(50))),
            ("pop", |f| drop(f.pop())),
            ("retain", |f| f.retain(|i| !matches!(i, FeedItem::Paused))),
            ("split_off", |f| drop(f.split_off(100))),
            ("append", |f| f.append(vec![FeedItem::Paused; 100].into())),
            ("clear", Feed::clear),
        ];
        let start = (feed.stamp(), feed.clone());
        for (what, change) in changes {
            let (then, before) = (feed.stamp(), feed.clone());
            change(&mut feed);
            assert_ne!(feed.stamp(), then, "{what}");
            for (then, before) in [(then, &before), (start.0, &start.1)] {
                let same = feed.unchanged_since(then);
                assert!(feed.entries().take(same).eq(before.entries().take(same)), "{what}: a changed item among the first {same}");
            }
        }
        let mut feed: Feed = vec![FeedItem::Paused; 500].into();
        let then = feed.stamp();
        assert_eq!(feed.unchanged_since(then), feed.len());
        *feed.iter_mut().next_back().unwrap() = FeedItem::PlanDismissed;
        assert_eq!(feed.unchanged_since(then), 499, "only the last was given out");
        for n in 0..300 {
            feed.push(FeedItem::Paused);
            let last = feed.stamp();
            *feed.last_mut().unwrap() = FeedItem::Step { step: Step::Build, text: n.to_string() };
            assert_eq!(feed.unchanged_since(last), feed.len() - 1, "a reply grows");
        }
        assert!(feed.unchanged_since(then) <= 499, "however long ago that was");
        assert_eq!(feed.clone().unchanged_since(feed.stamp()), 0, "a copy is another feed");
    }

    #[test]
    fn ids_and_times_survive_a_save_and_a_reload() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Clone it", TargetRef::None).unwrap();
        let mut live = load_for_write(&ws);
        live.push(FeedItem::Step { step: Step::Build, text: "building".into() });
        live.push(FeedItem::Agent { text: "Done.".into(), streaming: false });
        super::save(&ws.root, &mut live).unwrap();
        let reopened = load(&ws);
        assert!(unique(&reopened), "{reopened:?}");
        assert_eq!(reopened, live.items, "every item comes back with its id and time");
        assert!(reopened.at_ms(reopened.len() - 1).is_some(), "an item made now has its time: {reopened:?}");
        let mut again = load_for_write(&ws);
        again.push(FeedItem::Paused);
        super::save(&ws.root, &mut again).unwrap();
        let last = load(&ws);
        assert_eq!(ids(&last)[..reopened.len()], ids(&reopened)[..], "a later save keeps the earlier ids");
        assert!(unique(&last), "{last:?}");
    }

    /// Every earlier format still opens; its items are numbered on load with no time, and the
    /// numbers are what the next save keeps.
    #[test]
    fn older_files_get_ids_that_stay_and_no_invented_times() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Clone it", TargetRef::None).unwrap();
        let path = ws.root.join(FEED_FILE);
        let older: [&[u8]; 3] = [
            br#"{"version":6,"items":[{"User":"Old request"},{"Agent":{"text":"Done.","streaming":false}},"Paused"]}"#,
            br#"{"version":3,"items":[{"User":"Old request"},{"Plan":[{"text":"Lay out","doing":"Laying out","status":"Doing"}]},"Paused"]}"#,
            br#"[{"User":"Old request"},{"Step":{"step":"build","text":"building"}},"Paused"]"#,
        ];
        for bytes in older {
            std::fs::write(&path, bytes).unwrap();
            let first = load(&ws);
            assert_eq!(first.len(), 3, "{first:?}");
            assert!(unique(&first), "{first:?}");
            assert!((0..first.len()).all(|i| first.at_ms(i).is_none()), "no time is made up: {first:?}");
            assert_eq!(ids(&load(&ws)), ids(&first), "the same file numbers the same way");
            let mut writer = load_for_write(&ws);
            writer.push(FeedItem::Paused);
            super::save(&ws.root, &mut writer).unwrap();
            let raw: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(raw["version"], FEED_VERSION);
            let reopened = load(&ws);
            assert_eq!(ids(&reopened)[..first.len()], ids(&first)[..], "the ids given on load are the ones saved");
            assert!((0..first.len()).all(|i| reopened.at_ms(i).is_none()), "still unknown after the save: {reopened:?}");
            assert!(reopened.at_ms(first.len()).is_some() && unique(&reopened), "{reopened:?}");
        }
    }

    /// Removing items, earlier or last, changes no other item's id, and no removed id comes back,
    /// even after a restart.
    #[test]
    fn removed_items_free_no_ids_and_move_no_others() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "A game", TargetRef::None).unwrap();
        super::save(&ws.root, &mut load_for_write(&ws)).unwrap();
        let mut live = load_for_write(&ws);
        live.push(FeedItem::Plan(Vec::new()));
        live.push(FeedItem::Agent { text: "Working.".into(), streaming: false });
        let later = live.id(2).unwrap();
        assert!(dismiss_plan(&mut live));
        live.retain(|item| !matches!(item, FeedItem::Plan(_)));
        assert_eq!(live.position(&later), Some(1), "the later item keeps its id after an earlier one goes");
        let removed = live.id(live.len() - 1).unwrap();
        live.pop();
        super::save(&ws.root, &mut live).unwrap();
        let mut reopened = load_for_write(&ws);
        assert_eq!(reopened.position(&later), Some(1));
        reopened.push(FeedItem::Paused);
        let new = reopened.id(reopened.len() - 1).unwrap();
        assert!(new > removed, "a removed item's id is never given again: {new:?} {removed:?}");
    }

    /// A conversation rebuilt from damaged bytes goes on after the numbers they still show, with
    /// nothing starred: an open window or an agent may hold one. A message's words and numbers no
    /// count reaches are not among them.
    #[test]
    fn a_rebuilt_conversation_goes_on_after_the_damaged_files_numbers() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "A game", TargetRef::None).unwrap();
        let words = serde_json::to_string(r#"Set "next_id":900 and "id":901"#).unwrap();
        for (damaged, last) in [
            (r#"{"version":7,"next_id":41,"items":[{"id":3,"at_ms"#.to_string(), 40),
            (r#"{"items":[{"id": 7,"at_ms":1},{"id":12"#.to_string(), 12),
            (format!(r#"{{"next_id":5,"items":[{{"id":4,"item":{{"User":{words}}}"#), 4),
            (format!(r#"{{"next_id":{MAX_NUMBER},"items":[{{"id":{}"#, u64::MAX), 0),
            (r#""next_id":"id":"#.to_string(), 0),
        ] {
            std::fs::write(ws.root.join(FEED_FILE), &damaged).unwrap();
            let mut feed = load_for_write(&ws);
            feed.push(FeedItem::Paused);
            super::save(&ws.root, &mut feed).unwrap();
            let least = load(&ws).entries().filter_map(|e| e.id.number()).min().unwrap();
            assert_eq!(least, last + 1, "{damaged}");
        }
    }

    /// A star that claims a number no count reaches doesn't use up the conversation's numbers.
    #[test]
    fn a_star_with_a_huge_number_renumbers_nothing() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "A game", TargetRef::None).unwrap();
        let mut feed = load_for_write(&ws);
        // Not numbered from 1, so numbering it again would show.
        feed.extend([FeedItem::Paused, FeedItem::Paused]);
        feed.remove(1);
        super::save(&ws.root, &mut feed).unwrap();
        let before = ids(&load(&ws));
        for huge in [MAX_NUMBER, u64::MAX] {
            std::fs::write(ws.root.join(stars::STARS_FILE), format!(r#"{{"version":1,"items":[{{"id":{huge},"added_ms":0}}]}}"#)).unwrap();
            for _ in 0..3 {
                append(&ws, FeedItem::Paused).unwrap();
            }
            assert_eq!(ids(&load(&ws))[..before.len()], before[..], "{huge}");
        }
    }

    static CLOCK: AtomicU64 = AtomicU64::new(0);

    fn test_clock() -> u64 {
        CLOCK.load(Ordering::SeqCst)
    }

    /// A new item's time comes from the feed's clock, and a clock that steps back can't put a new
    /// item before the one made just before it.
    #[test]
    fn a_new_item_is_never_timed_before_the_one_before_it() {
        let mut feed = Feed::new();
        feed.set_clock(test_clock);
        CLOCK.store(5_000, Ordering::SeqCst);
        feed.push(FeedItem::Paused);
        CLOCK.store(1_000, Ordering::SeqCst);
        feed.push(FeedItem::Paused);
        CLOCK.store(9_000, Ordering::SeqCst);
        feed.insert(0, FeedItem::Paused);
        let (first, second, third) = (feed.at_ms(1).unwrap(), feed.at_ms(2).unwrap(), feed.at_ms(0).unwrap());
        assert!(first >= 5_000 && second >= first && third > second, "{feed:?}");
        assert!(third <= 9_000, "a clock going forward is followed: {feed:?}");
    }

    /// Damaged ids and times in a version 7 file are repaired on load, the same way every time,
    /// without losing the conversation: a valid id stays, a missing, duplicated, out-of-range or
    /// non-numeric one gets a new one, and a time that isn't a usable number is unknown.
    #[test]
    fn malformed_ids_and_times_are_repaired_the_same_way_every_time() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Clone it", TargetRef::None).unwrap();
        let path = ws.root.join(FEED_FILE);
        let item = r#"{"User":"Kept"}"#;
        let entries = [
            format!(r#"{{"id":4,"at_ms":10,"item":{item}}}"#),
            format!(r#"{{"id":4,"at_ms":"soon","item":{item}}}"#),
            format!(r#"{{"at_ms":-1,"item":{item}}}"#),
            format!(r#"{{"id":"7","at_ms":1.5,"item":{item}}}"#),
            format!(r#"{{"id":0,"item":{item}}}"#),
            format!(r#"{{"id":-3,"at_ms":null,"item":{item}}}"#),
            format!(r#"{{"id":18446744073709551615,"at_ms":18446744073709551615,"item":{item}}}"#),
            format!(r#"{{"id":2.0,"item":{item}}}"#),
            format!(r#"{{"id":9,"at_ms":20,"item":{item}}}"#),
        ];
        for next_id in ["", r#""next_id":"x","#, r#""next_id":1,"#, r#""next_id":18446744073709551615,"#] {
            std::fs::write(&path, format!(r#"{{"version":7,{next_id}"items":[{}]}}"#, entries.join(","))).unwrap();
            let loaded = load(&ws);
            assert_eq!(loaded.len(), entries.len(), "nothing is dropped or replaced by history: {loaded:?}");
            assert!(unique(&loaded), "{loaded:?}");
            assert_eq!((loaded.id(0).and_then(|id| id.number()), loaded.at_ms(0)), (Some(4), Some(10)), "a valid first id and time stay");
            assert_eq!((loaded.id(8).and_then(|id| id.number()), loaded.at_ms(8)), (Some(9), Some(20)));
            assert!((1..8).all(|i| loaded.at_ms(i).is_none()), "{loaded:?}");
            assert_eq!(ids(&load(&ws)), ids(&loaded), "repaired the same way each time");
            let mut writer = load_for_write(&ws);
            writer.push(FeedItem::Paused);
            let new = writer.id(writer.len() - 1).unwrap();
            assert!(unique(&writer), "{:?}", writer.items);
            super::save(&ws.root, &mut writer).unwrap();
            assert_eq!(load(&ws).position(&new), Some(entries.len()), "and saved as repaired");
        }
        // Ids at the largest a JSON reader holds exactly are kept, and the next new item still
        // gets an id of its own.
        std::fs::write(&path, format!(r#"{{"version":7,"items":[{{"id":{MAX_NUMBER},"item":{item}}},{{"id":3,"item":{item}}}]}}"#)).unwrap();
        let mut writer = load_for_write(&ws);
        writer.push(FeedItem::Paused);
        writer.push(FeedItem::Paused);
        assert!(unique(&writer) && writer.entries().all(|e| e.id.number().is_some_and(|n| n <= MAX_NUMBER)), "{:?}", writer.items);
        // An item that can't be read at all is still a damaged file, as before.
        std::fs::write(&path, r#"{"version":7,"items":[{"id":1}]}"#).unwrap();
        assert!(matches!(load(&ws).first(), Some(FeedItem::Error { message, .. }) if message == DAMAGED_NOTICE));
    }

    /// Two writers that each gave out the same next id (a notice appended under the lock while a
    /// run's snapshot added its own item) never save one id twice, and the notice keeps the id it
    /// was saved with when it can.
    #[test]
    fn two_writers_never_save_one_id_twice() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Keep the conversation", TargetRef::None).unwrap();
        let mut live = load_for_write(&ws);
        super::save(&ws.root, &mut live).unwrap();
        let mut live = load_for_write(&ws);
        note_approval_not_saved(&ws, &ToolError::new(ErrorCode::TimedOut, "busy"));
        let noticed = load(&ws);
        let notice = noticed.id(noticed.len() - 1).unwrap();
        live.push(FeedItem::Step { step: Step::Check, text: "checking".into() });
        let mine = live.id(live.len() - 1).unwrap();
        assert_eq!(mine, notice, "both writers started from the same next id");
        super::save(&ws.root, &mut live).unwrap();
        let saved = load(&ws);
        assert!(unique(&saved), "{saved:?}");
        assert_eq!(saved.position(&mine), Some(saved.len() - 1), "the run's own item keeps its id");
        live.push(FeedItem::Paused);
        let later = live.id(live.len() - 1).unwrap();
        super::save(&ws.root, &mut live).unwrap();
        let saved_again = load(&ws);
        assert!(unique(&saved_again), "{saved_again:?}");
        let moved = saved.entries().find(|e| matches!(e.item, FeedItem::Error { .. })).unwrap().id;
        assert!(saved_again.position(&moved).is_some() && moved != later, "the notice's new id stays and isn't given again: {saved_again:?}");
    }

    /// A project shown with both kinds of display-only row: a reply whose delivery isn't
    /// confirmed (shown with a delivery notice) and a question still waiting that the saved
    /// conversation doesn't have.
    fn with_display_rows() -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "x", "Keep the words", TargetRef::None).unwrap();
        let inbox = Inbox::new(ws.inbox_dir());
        let id = inbox.post(RequestKind::Question, "Which colour?", "", Vec::new(), true, None).unwrap();
        let answer = crate::inbox::Answer { text: Some("Blue".into()), ..Default::default() };
        let staged = inbox.answer_with(&id, &answer, "Blue", |request, submission| {
            record_submission(&ws, request, "Blue", submission)?;
            Err(ToolError::invalid("Publication was interrupted."))
        });
        assert!(staged.is_err());
        inbox.post(RequestKind::Question, "Which shape?", "", Vec::new(), true, None).unwrap();
        (d, ws)
    }

    /// The display-only rows of a shown conversation: the delivery notice and the waiting question.
    fn display_rows(feed: &Feed) -> [FeedId; 2] {
        let id = |found: fn(&FeedItem) -> bool| feed.entries().find(|e| found(e.item)).map(|e| e.id).expect("the row is shown");
        [
            id(|i| matches!(i, FeedItem::Error { message, .. } if message.contains("Blue"))),
            id(|i| matches!(i, FeedItem::Ask { request, .. } if request.title == "Which shape?")),
        ]
    }

    /// A row that is only shown keeps one id on every read while it stands for the same thing,
    /// even when the saved conversation grew in between.
    #[test]
    fn a_display_only_row_keeps_its_id_across_reads() {
        let (_d, ws) = with_display_rows();
        let first = display_rows(&for_display(&ws));
        let mut writer = load_for_write(&ws);
        writer.items.retain(|item| !matches!(item, FeedItem::Ask { request, .. } if request.title == "Which shape?"));
        writer.push(FeedItem::Step { step: Step::Build, text: "building".into() });
        super::save(&ws.root, &mut writer).unwrap();
        let second = display_rows(&for_display(&ws));
        assert_eq!(first, second);
        assert!(first.iter().all(FeedId::is_shown), "a client can tell them from saved ids: {first:?}");
    }

    /// Saving new items after a conversation was shown never gives one an id a display-only row
    /// had, and a waiting question that is saved takes a number of its own.
    #[test]
    fn saving_after_display_never_reuses_a_displayed_id() {
        let (_d, ws) = with_display_rows();
        let shown = display_rows(&for_display(&ws));
        let mut writer = load_for_write(&ws);
        writer.push(FeedItem::Step { step: Step::Build, text: "building".into() });
        writer.push(FeedItem::Paused);
        super::save(&ws.root, &mut writer).unwrap();
        let saved = load(&ws);
        assert!(saved.entries().all(|e| !shown.contains(&e.id)), "{shown:?} {saved:?}");
        let question = saved.entries().find(|e| matches!(e.item, FeedItem::Ask { request, .. } if request.title == "Which shape?")).unwrap();
        assert!(question.id.number().is_some(), "{saved:?}");
    }

    /// Nothing that is only shown reaches the saved file: every saved id is a number, and the
    /// delivery notice and the history rebuilt from the project aren't written as shown rows.
    #[test]
    fn nothing_display_only_reaches_the_saved_file() {
        let (_d, ws) = with_display_rows();
        let mut writer = load_for_write(&ws);
        assert!(writer.entries().any(|e| e.id.is_shown()), "the waiting question is only shown until it is saved");
        writer.push(FeedItem::Paused);
        super::save(&ws.root, &mut writer).unwrap();
        note_approval_not_saved(&ws, &ToolError::invalid("busy"));
        let raw: Value = serde_json::from_slice(&std::fs::read(ws.root.join(FEED_FILE)).unwrap()).unwrap();
        let items = raw["items"].as_array().unwrap();
        assert!(items.iter().all(|i| i["id"].is_u64()), "{raw}");
        assert!(!raw.to_string().contains("delivery isn't confirmed"), "{raw}");
        assert!(writer.entries().all(|e| !e.id.is_shown()), "the writer's copy matches what it saved: {:?}", writer.items);
        // A project with no saved conversation: its rebuilt history is numbered as it is written.
        let fresh = Workspace::create(_d.path(), "y", "Start here", TargetRef::None).unwrap();
        assert!(history(&fresh).entries().all(|e| e.id.is_shown()));
        note_approval_not_saved(&fresh, &ToolError::invalid("busy"));
        let raw: Value = serde_json::from_slice(&std::fs::read(fresh.root.join(FEED_FILE)).unwrap()).unwrap();
        assert!(raw["items"].as_array().unwrap().iter().all(|i| i["id"].is_u64()), "{raw}");
    }
}
