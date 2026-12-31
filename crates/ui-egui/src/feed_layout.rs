//! Where the parts of a conversation are, kept from frame to frame, so a frame costs what is on
//! screen and not what was ever said.
//!
//! [`Places`] holds the feed's [`Block`]s with how far down each starts. What is out of view is
//! stepped over in one go ([`Places::jump`]); only what is in view, and the few parts that have to
//! be gone through anyway, are. When the conversation changes, the parts before the change are kept
//! ([`Feed::unchanged_since`]) and the rest is worked out and gone through again.
//!
//! [`Needs`] says which items out of view have to be drawn all the same, and [`Known`] what the page
//! asks of the whole conversation, looked up once a change.

use crate::feed_view::{self, Block, Summary};
use crate::needs_you::Pending;
use crate::state::{Feed, FeedItem};
use craft_anything_ai::rebuild::feed::FeedId;
use craft_anything_engine::feed::FeedStamp;
use std::ops::Range;
use std::sync::Arc;

/// A change of height smaller than this is rounding, not a change.
const SAME: f32 = 0.05;

/// One part of the conversation.
#[derive(Clone, Debug)]
pub(crate) struct Part {
    pub block: Block,
    /// What a run of work held.
    pub summary: Option<Summary>,
    /// The builder has been named since the person last spoke, once this part is over.
    pub named: bool,
    /// How tall what is shown before it is: questions about the build.
    lead: f32,
    /// Its place, from 1, among the ones that show something.
    pub nth: usize,
}

impl Part {
    fn start(&self) -> usize {
        match &self.block {
            Block::Item(i) => *i,
            Block::Run(run) => run.start,
        }
    }

    fn end(&self) -> usize {
        match &self.block {
            Block::Item(i) => i + 1,
            Block::Run(run) => run.end,
        }
    }

    pub fn items(&self) -> Range<usize> {
        self.start()..self.end()
    }
}

/// A part laid out where nobody sees it, to know how tall it is at another width.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Measured {
    pub part: usize,
    pub height: f32,
    pub restless: bool,
}

/// How far down a part starts, and how many of the page's own ids the parts before it took.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Place {
    top: f64,
    ids: u64,
}

/// A key pressed that may move the keyboard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Keys {
    /// Tab or Shift+Tab, to the next place for it.
    Tab,
    /// An arrow key, to the nearest one that way; nothing further up or down than `far` is.
    Arrow { far: f32 },
}

/// What going through a part showed.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Walked {
    pub height: f32,
    /// What of it is before the part itself.
    pub lead: f32,
    pub ids: u64,
    pub named: bool,
    /// Its height is on its way to another: it is gone through on every frame until it is there.
    pub restless: bool,
}

/// A step over parts out of view.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Jump {
    /// The part it goes to.
    pub to: usize,
    pub height: f32,
    pub ids: u64,
}

#[derive(Default)]
pub(crate) struct Places {
    /// The conversation it is of, and what else decides the parts.
    stamp: Option<FeedStamp>,
    advanced: bool,
    breaks: Vec<usize>,
    running: bool,
    pub parts: Vec<Part>,
    /// Where each part starts, as far as they were gone through, and where the last of those ends.
    places: Vec<Place>,
    /// Parts gone through on every frame, in or out of view: a question still open (its answer may
    /// be being typed), a height on its way, and the end of the conversation, which still grows.
    open: Vec<usize>,
    restless: Vec<usize>,
    ending: usize,
}

impl Places {
    /// How many parts it is known where they are.
    pub fn known(&self) -> usize {
        self.places.len().saturating_sub(1)
    }

    /// How tall the conversation is, once all of its parts were gone through.
    #[cfg(test)]
    pub fn height(&self) -> Option<f64> {
        self.places.last().filter(|_| self.known() == self.parts.len()).map(|end| end.top)
    }

    /// Before the conversation is drawn: the parts again from the first that may have changed.
    pub fn update(&mut self, feed: &Feed, advanced: bool, breaks: &[usize], running: bool) {
        let same_way = (self.advanced, self.breaks.as_slice()) == (advanced, breaks);
        let unchanged = match self.stamp {
            Some(then) if same_way => feed.unchanged_since(then),
            _ => 0,
        };
        if self.stamp == Some(feed.stamp()) && same_way && self.running == running {
            return;
        }
        // The parts up to an item that ends whatever is before it, and doesn't look different for
        // what comes after it, as the last problem does: it offers to try again, also with a new
        // conversation asked for since.
        let settled = |item: &FeedItem| {
            feed_view::ends_work(item, advanced) && !matches!(item, FeedItem::Error { .. }) && !crate::project::is_fresh_conversation_note(item)
        };
        let kept = self.parts.iter().rposition(|p| matches!(p.block, Block::Item(i) if i < unchanged && feed.get(i).is_some_and(settled)));
        let kept = kept.map_or(0, |at| at + 1);
        self.parts.truncate(kept);
        self.places.truncate(kept + 1);
        if self.places.is_empty() {
            self.places.push(Place::default());
        }
        self.open.retain(|p| *p < kept);
        self.restless.retain(|p| *p < kept);
        let from = self.parts.last().map_or(0, Part::end);
        for block in feed_view::blocks_from(feed, from, advanced, breaks, running) {
            #[cfg(test)]
            crate::frame_time_tests::count(crate::frame_time_tests::Work::Part);
            let summary = match &block {
                Block::Run(run) => Some(feed_view::summary(feed, run, advanced)),
                Block::Item(i) => {
                    if matches!(feed.get(*i), Some(FeedItem::Ask { answer: None, .. } | FeedItem::Agent { streaming: true, .. })) {
                        self.open.push(self.parts.len());
                    }
                    None
                }
            };
            let shows = match &block {
                Block::Run(_) => true,
                Block::Item(i) => feed.get(*i).is_some_and(|item| crate::project::shows(item, advanced)),
            };
            let nth = self.shown() + usize::from(shows);
            self.parts.push(Part { block, summary, named: false, lead: 0.0, nth });
        }
        let last = feed.iter().rposition(|item| !crate::project::is_fresh_conversation_note(item)).unwrap_or(0);
        self.ending = self.part_of(last);
        self.stamp = Some(feed.stamp());
        (self.advanced, self.running) = (advanced, running);
        self.breaks = breaks.to_vec();
    }

    /// The part item `i` is in.
    pub fn part_of(&self, i: usize) -> usize {
        self.parts.partition_point(|p| p.start() <= i).saturating_sub(1)
    }

    /// The parts to go through though they are out of view, in order: the ones it knows of, the ones
    /// the items in `needed` are in, and the ones a question about the build is shown before.
    pub fn stops(&self, needed: &[Range<usize>]) -> Vec<usize> {
        let mut stops: Vec<usize> = self.open.iter().chain(&self.restless).copied().collect();
        stops.extend(self.ending..self.parts.len());
        stops.extend(self.breaks.iter().map(|after| self.parts.partition_point(|p| p.start() < *after)));
        for items in needed.iter().filter(|items| !items.is_empty()) {
            stops.extend(self.part_of(items.start)..=self.part_of(items.end - 1));
        }
        stops.sort_unstable();
        stops.dedup();
        stops
    }

    /// The items out of view a key pressed may move the keyboard to, from the items `focused` or from
    /// outside the conversation. Tab goes to the next place for the keyboard on either side, or
    /// comes in at the first or the last one. An arrow key goes to the nearest one that way.
    ///
    /// `takes`: whether an item surely has such a place; `open`: whether the run from an item is.
    pub fn reach(&self, keys: Keys, focused: &[usize], takes: impl Fn(usize) -> bool, open: impl Fn(usize) -> bool) -> Vec<Range<usize>> {
        let count = self.parts.last().map_or(0, Part::end);
        // From item `at` on, up to the first with a place; a folded run's is its line.
        let next = |mut at: usize| {
            while at < count {
                match self.parts.get(self.part_of(at)).map(|p| &p.block) {
                    Some(Block::Run(run)) if run.start == at => return at + 1,
                    Some(Block::Run(run)) if !open(run.start) => at = run.end,
                    _ if takes(at) => return at + 1,
                    _ => at += 1,
                }
            }
            count
        };
        // The same before item `end`.
        let before = |mut end: usize| {
            while let Some(at) = end.checked_sub(1) {
                match self.parts.get(self.part_of(at)).map(|p| &p.block) {
                    Some(Block::Run(run)) if run.start == at || !open(run.start) => return run.start,
                    _ if takes(at) => return at,
                    _ => end = at,
                }
            }
            0
        };
        let mut items: Vec<_> = focused.iter().map(|i| before(*i)..next(*i + 1)).collect();
        match keys {
            Keys::Tab => items.extend([0..next(0), before(count)..count]),
            Keys::Arrow { far } => {
                for i in focused {
                    let from = self.part_of(*i);
                    let Some(top) = self.places.get(from).map(|p| p.top) else { continue };
                    let near = |(at, p): (usize, &Place)| ((p.top - top).abs() < f64::from(far)).then(|| self.parts.get(at)).flatten();
                    let (up, down) = (self.places.iter().enumerate().take(from).rev(), self.places.iter().enumerate().skip(from));
                    items.extend(up.map_while(near).chain(down.map_while(near)).map(|part| match part.block {
                        // Of an open run the ones beside the focused one are in reach already.
                        Block::Run(_) => part.start()..part.start() + 1,
                        Block::Item(i) => i..i + 1,
                    }));
                }
            }
        }
        items
    }

    /// The step from part `at`, whose top is at `y`, over the parts that aren't in `view` and aren't
    /// one of `stops`; `None` when `at` itself is to be gone through.
    pub fn jump(&self, at: usize, y: f32, view: egui::Rangef, stops: &[usize]) -> Option<Jump> {
        let known = self.known();
        let from = *self.places.get(at).filter(|_| at < known)?;
        let y_of = |place: &Place| f64::from(y) + place.top - from.top;
        let to = if y > view.max {
            known
        } else {
            // The first that ends in view or below it.
            let ends = self.places.get(at + 1..=known)?;
            at + ends.partition_point(|end| y_of(end) < f64::from(view.min))
        };
        let stop = stops.get(stops.partition_point(|s| *s < at)).copied().unwrap_or(known);
        let to = to.min(stop).min(known);
        let place = self.places.get(to).filter(|_| to > at)?;
        Some(Jump { to, height: (place.top - from.top) as f32, ids: place.ids - from.ids })
    }

    /// How many messages and lines of folded work the conversation shows.
    pub fn shown(&self) -> usize {
        self.parts.last().map_or(0, |p| p.nth)
    }

    /// Part `at` was gone through.
    pub fn walked(&mut self, at: usize, walked: Walked) {
        if let Some(part) = self.parts.get_mut(at) {
            (part.named, part.lead) = (walked.named, walked.lead);
        }
        self.rests(at, !walked.restless);
        let Some(from) = self.places.get(at).copied() else { return };
        let Some(end) = self.places.get(at + 1).copied() else {
            self.places.push(Place { top: from.top + f64::from(walked.height), ids: from.ids + walked.ids });
            return;
        };
        let taller = f64::from(walked.height) - (end.top - from.top);
        let taller = if taller.abs() < f64::from(SAME) { 0.0 } else { taller };
        let before = end.ids - from.ids;
        if taller != 0.0 || before != walked.ids {
            for place in self.places.iter_mut().skip(at + 1) {
                place.top += taller;
                place.ids = place.ids - before + walked.ids;
            }
        }
    }

    fn rests(&mut self, at: usize, rests: bool) {
        if rests {
            self.restless.retain(|p| *p != at);
        } else if !self.restless.contains(&at) {
            self.restless.push(at);
        }
    }

    /// The heights of `parts`, in their order, at the width there is now; how much taller each got.
    pub fn measured(&mut self, parts: &[Measured]) -> Vec<f32> {
        let known = self.known();
        let mut taller = Vec::with_capacity(parts.len());
        for m in parts {
            self.rests(m.part, !m.restless);
            let lead = self.parts.get(m.part).map_or(0.0, |p| p.lead);
            let was = self.places.get(m.part).zip(self.places.get(m.part + 1)).map(|(from, end)| end.top - from.top);
            taller.push(was.map_or(0.0, |was| f64::from(lead + m.height) - was));
        }
        let mut next = parts.iter().zip(&taller).peekable();
        let mut all = 0.0;
        for (at, place) in self.places.iter_mut().enumerate().take(known + 1) {
            while let Some((_, by)) = next.next_if(|(m, _)| m.part < at) {
                all += by;
            }
            place.top += all;
        }
        taller.into_iter().map(|by| by as f32).collect()
    }
}

/// An item, and where it last was: found again at once while it is still there.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Spot {
    id: FeedId,
    at: usize,
}

impl Spot {
    pub fn new(id: FeedId, at: usize) -> Spot {
        Spot { id, at }
    }

    #[cfg(test)]
    pub fn at(&self) -> usize {
        self.at
    }

    fn find(&self, feed: &Feed) -> Option<usize> {
        if feed.id(self.at).as_ref() == Some(&self.id) { Some(self.at) } else { feed.position(&self.id) }
    }
}

/// Which items out of view are needed this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Needs {
    pub items: Vec<Range<usize>>,
}

impl Needs {
    pub fn has(&self, i: usize) -> bool {
        self.items.iter().any(|items| items.contains(&i))
    }
}

/// What the conversation was drawn with last, for [`Needs`].
#[derive(Default)]
pub(crate) struct LastDrawn {
    pub root: std::path::PathBuf,
    /// Each item drawn, and its place.
    pub items: Vec<(Spot, egui::Rect)>,
    /// The widgets in it that had the keyboard last, and their items: it can be given back to one.
    had: Vec<(egui::Id, FeedId)>,
    /// What a screen reader was told of each message as, and what to call it once it is put on it.
    pub nodes: Vec<(egui::Id, FeedId, Option<String>)>,
    pub keyboard: Keyboard,
}

/// Where the keyboard was, to see that a key or a screen reader moved it.
#[derive(Clone, Debug, Default)]
pub(crate) struct Keyboard {
    /// What had it, in the list or not.
    on: Option<egui::Id>,
    /// The last frame on which one of them may have moved it.
    moved: Option<u64>,
    /// What is still to be brought into view, and how often that was asked for.
    bring: Option<(egui::Id, u8)>,
    /// Until when the last scroll for that eases, in the context's time.
    until: f64,
}

/// How often at most what has the keyboard is brought into view: it can be taller than the view.
const BROUGHT: u8 = 4;

impl Keyboard {
    /// Once the list in `ui` is drawn: the place of what in it it was moved to; `keys`: whether a key
    /// pressed on this frame may move it. Egui moves it back, and with an arrow key, only once the
    /// frame is over.
    pub fn moved_to(&mut self, ui: &egui::Ui, keys: bool) -> Option<egui::Response> {
        let (ctx, frame) = (ui.ctx(), ui.ctx().cumulative_frame_nr());
        let reader = |e: &egui::Event| matches!(e, egui::Event::AccessKitActionRequest(asked) if asked.action == egui::accesskit::Action::Focus);
        if keys || ctx.input(|i| i.events.iter().any(reader)) {
            self.moved = Some(frame);
        }
        let on = ctx.memory(|m| m.focused());
        let was = std::mem::replace(&mut self.on, on);
        let on = on.filter(|on| Some(*on) != was && self.moved.is_some_and(|moved| frame <= moved + 1))?;
        // What can be clicked outside the list's view is not in it, but beside it: a bar under it.
        let beside = |at: &egui::Response| at.interact_rect.is_positive() && !ui.clip_rect().expand(1.0).contains_rect(at.interact_rect);
        ctx.read_response(on).filter(|at| at.layer_id == ui.layer_id() && !beside(at))
    }

    /// Scrolls the list in `ui` to what the keyboard moved to (`to`, else on an earlier frame), on
    /// each frame until all of it is in `view`. `scrolls`: something else has the list on its way
    /// somewhere, so where that will be isn't known yet; it is waited for.
    pub fn bring_into_view(&mut self, ui: &egui::Ui, to: Option<egui::Id>, view: egui::Rect, scrolls: bool) {
        let (ctx, now) = (ui.ctx(), ui.input(|i| i.time));
        self.bring = to.map(|to| (to, 0)).or(self.bring);
        let Some((id, asked)) = self.bring else { return };
        let there = ctx.read_response(id).filter(|_| ctx.memory(|m| m.has_focus(id)));
        let Some(at) = there else { return self.leave() };
        // The next key goes on from a scroll of its own; else that is looked at once it is over.
        if scrolls || (to.is_none() && self.eases(now)) {
            return crate::motion::next_frame(ctx);
        }
        let in_view = at.rect.top() >= view.top() && at.rect.bottom() <= view.bottom();
        if in_view || asked >= BROUGHT {
            // Still on its way for a key before, it is looked at again after that.
            return if self.eases(now) { crate::motion::next_frame(ctx) } else { self.leave() };
        }
        ui.scroll_to_rect(at.rect.expand2(egui::vec2(0.0, crate::theme::space::LG)), None);
        (self.bring, self.until) = (Some((id, asked + 1)), now + crate::project::SCROLL_EASES);
        crate::motion::next_frame(ctx);
    }

    /// Whether a scroll it asked for is on its way.
    pub fn eases(&self, now: f64) -> bool {
        now < self.until
    }

    /// The person, or something they chose, has the list go elsewhere.
    pub fn leave(&mut self) {
        (self.bring, self.until) = (None, 0.0);
    }
}

/// How many of the widgets that had the keyboard are remembered.
const HAD: usize = 32;

impl LastDrawn {
    /// Nothing yet of the conversation of `root`.
    pub fn of(root: &std::path::Path) -> LastDrawn {
        LastDrawn { root: root.to_path_buf(), ..Default::default() }
    }

    /// The keyboard is on `widget`, in the item `id`.
    pub fn keyboard_in(&mut self, widget: egui::Id, id: FeedId) {
        if self.had.last().is_none_or(|(last, _)| *last != widget) {
            self.had.retain(|(w, _)| *w != widget);
            self.had.push((widget, id));
            let old = self.had.len().saturating_sub(HAD);
            self.had.drain(..old);
        }
    }

    /// The item that holds `widget`, which wasn't drawn: one that had the keyboard before, or what
    /// every message, or a run of work, has.
    fn holds(&self, widget: egui::Id, feed: &Feed) -> Option<usize> {
        let had = self.had.iter().find(|(w, _)| *w == widget).and_then(|(_, id)| feed.position(id));
        had.or_else(|| {
            feed.entries().position(|e| {
                crate::message_actions::is_one(crate::message_actions::row_id(&self.root, &e.id), widget)
                    || crate::project::item_anchor(&self.root, &e.id) == widget
                    || crate::project::fold_id(&self.root, &e.id) == widget
            })
        })
    }
}

/// The items the keyboard is in, in or out of view: egui takes it from what isn't drawn. The ones
/// text is selected in aren't needed: egui drops a selection that is out of view, drawn or not.
pub(crate) fn focused(ui: &egui::Ui, last: &LastDrawn, feed: &Feed) -> Vec<usize> {
    let ctx = ui.ctx();
    // A pane's tab is outside the conversation, and has the keyboard while its pane slides.
    let Some(focused) = ctx.memory(|m| m.focused()).filter(|id| !crate::panes::is_tab(*id) && !ctx.text_edit_focused()) else { return Vec::new() };
    match ctx.read_response(focused) {
        // Level with an item: in it, or in its actions or its checkbox beside it.
        Some(at) if at.layer_id == ui.layer_id() => {
            last.items.iter().filter(|(_, r)| r.y_range().contains(at.rect.center().y)).filter_map(|(spot, _)| spot.find(feed)).collect()
        }
        Some(_) => Vec::new(),
        None => last.holds(focused, feed).into_iter().collect(),
    }
}

/// What the page asks of the whole conversation, looked up again only when it changed.
#[derive(Clone, Default)]
pub(crate) struct Known {
    stamp: Option<FeedStamp>,
    /// The requests that wait for the person, as "Needs you" has them.
    pub pending: Arc<Vec<Pending>>,
    /// The first request that waits, and the plan shown, by their items.
    asked: Option<usize>,
    plan: Option<usize>,
    /// The last step said.
    pub step: Option<usize>,
    /// How many of the builder's actions are done since then.
    pub done_since: usize,
}

impl Known {
    pub fn update(&mut self, feed: &Feed) {
        if self.stamp == Some(feed.stamp()) {
            return;
        }
        #[cfg(test)]
        crate::frame_time_tests::count(crate::frame_time_tests::Work::Look);
        let step = feed.iter().rposition(|i| matches!(i, FeedItem::Step { .. }));
        let done = |i: &FeedItem| if let FeedItem::Work { tools, .. } = i { tools.iter().filter(|(_, d)| d.is_some()).count() } else { 0 };
        *self = Known {
            stamp: Some(feed.stamp()),
            pending: Arc::new(crate::needs_you::pending(feed)),
            asked: feed.iter().position(|i| matches!(i, FeedItem::Ask { answer: None, .. })),
            plan: craft_anything_engine::feed::visible_plan(feed).and_then(|_| feed.iter().rposition(|i| matches!(i, FeedItem::Plan(_)))),
            step,
            done_since: feed.iter().skip(step.map_or(0, |s| s + 1)).map(done).sum(),
        };
    }

    /// The first request in `feed` that waits for the person.
    pub fn asked<'a>(&self, feed: &'a Feed) -> Option<&'a craft_anything_engine::inbox::Request> {
        match feed.get(self.asked?)? {
            FeedItem::Ask { request, answer: None, .. } => Some(request),
            _ => None,
        }
    }

    /// The plan's steps in `feed`, the conversation it was last brought up to date with.
    pub fn plan<'a>(&self, feed: &'a Feed) -> Option<&'a [craft_anything_engine::feed::PlanStep]> {
        match feed.get(self.plan?)? {
            FeedItem::Plan(steps) => Some(steps),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::UserItem;
    use craft_anything_ai::rebuild::Step;

    fn said(n: usize) -> FeedItem {
        FeedItem::User(UserItem::Text(format!("Message {n}")))
    }

    fn step(n: usize) -> FeedItem {
        FeedItem::Step { step: Step::Build, text: format!("Step {n}") }
    }

    /// Goes through every part not known, each `height` tall.
    fn walk(places: &mut Places, height: f32) {
        for at in places.known()..places.parts.len() {
            places.walked(at, Walked { height, ids: 1, ..Default::default() });
        }
    }

    fn blocks(places: &Places) -> Vec<Block> {
        places.parts.iter().map(|p| p.block.clone()).collect()
    }

    /// However the conversation changes, the parts kept and the parts worked out again are together
    /// the parts of the conversation as it is, and none kept is one that changed.
    #[test]
    fn parts_follow_every_change() {
        let mut feed: Feed =
            (0..40).flat_map(|n| [said(n), step(n), step(n + 100), FeedItem::Agent { text: format!("Reply {n}"), streaming: false }]).collect();
        let mut places = Places::default();
        type Change = fn(&mut Feed);
        let changes: [Change; 9] = [
            |f| f.push(step(1)),
            |f| f.push(step(2)),
            |f| f.push(said(1)),
            |f| f.push(FeedItem::Error { message: "It failed".into(), remediation: None, log: None }),
            |f| f.push(FeedItem::Agent { text: "New".into(), streaming: true }),
            |f| drop(f.remove(30)),
            |f| f.insert(61, step(3)),
            |f| *f.get_mut(80).unwrap() = said(9),
            |f| f.retain(|i| !matches!(i, FeedItem::Error { .. })),
        ];
        for (n, change) in changes.into_iter().enumerate() {
            places.update(&feed, true, &[], true);
            walk(&mut places, 10.0);
            let then = feed.stamp();
            change(&mut feed);
            for (running, breaks) in [(true, &[][..]), (false, &[]), (false, &[42])] {
                places.update(&feed, true, breaks, running);
                assert_eq!(blocks(&places), feed_view::blocks(&feed, true, breaks, running), "change {n}, running {running}, {breaks:?}");
                let kept = places.parts.get(..places.known()).unwrap().last().map_or(0, Part::end);
                assert!(kept <= feed.unchanged_since(then), "change {n}: the parts up to item {kept} kept");
            }
        }
        // A reply that grows leaves all but the end.
        places.update(&feed, true, &[], true);
        walk(&mut places, 10.0);
        feed.push(FeedItem::Agent { text: "More".into(), streaming: true });
        places.update(&feed, true, &[], true);
        assert!(places.known() + 3 > places.parts.len(), "{} of {} parts kept", places.known(), places.parts.len());
    }

    /// A step over what is out of view stops at what is in view and at what has to be gone through,
    /// and is as tall as what it steps over, also after a part got another height.
    #[test]
    fn a_step_stops_at_the_view_and_at_what_is_needed() {
        let feed: Feed = (0..100).map(said).collect();
        let mut places = Places::default();
        places.update(&feed, true, &[], false);
        assert_eq!(places.jump(0, 0.0, egui::Rangef::new(500.0, 700.0), &[]), None, "nothing is known yet");
        walk(&mut places, 10.0);
        let view = egui::Rangef::new(505.0, 700.0);
        let step = places.jump(0, 0.0, view, &[]).unwrap();
        assert_eq!((step.to, step.height, step.ids), (50, 500.0, 50), "to the first part that reaches into view");
        assert_eq!(places.jump(step.to, step.height, view, &[]), None, "which is gone through");
        let needed = places.stops(&[7..9, 20..21]);
        assert_eq!(places.jump(0, 0.0, view, &needed).unwrap().to, 7, "or to the part needed before it");
        assert_eq!(places.jump(7, 70.0, view, &needed), None);
        let below = places.jump(71, 710.0, view, &places.stops(&[])).unwrap();
        assert_eq!(below.to, 99, "below the view, to the end, which may still grow");
        places.walked(3, Walked { height: 60.0, ids: 1, ..Default::default() });
        let step = places.jump(0, 0.0, view, &[]).unwrap();
        assert_eq!((step.to, step.height), (45, 500.0), "a taller part moves the ones after it");
        places.walked(20, Walked { height: 10.0, ids: 1, restless: true, ..Default::default() });
        assert!(places.stops(&[]).contains(&20), "one on its way to another height is gone through");
        places.walked(20, Walked { height: 12.0, ids: 1, ..Default::default() });
        assert!(!places.stops(&[]).contains(&20), "until it is there");
        // Two measured at another width move each what comes after it.
        let top = |p: &Places, at: usize| p.jump(0, 0.0, egui::Rangef::new(1.0e6, 1.0e6), &[at]).unwrap().height;
        let before = [30, 31, 41, 99].map(|at| top(&places, at));
        let taller = places.measured(&[(30, 25.0), (40, 5.0)].map(|(part, height)| Measured { part, height, restless: false }));
        assert_eq!(taller, [15.0, -5.0]);
        assert_eq!([30, 31, 41, 99].map(|at| top(&places, at)), [before[0], before[1] + 15.0, before[2] + 10.0, before[3] + 10.0]);
    }
}
