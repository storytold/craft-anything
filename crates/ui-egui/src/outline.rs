//! The outline of a project's conversation (R2.14, Advanced mode): one of the side panel's tabs.
//!
//! It lists the conversation oldest first, one row per message (who said it, its first line, when),
//! the work between two messages folded into one quiet row ("Work: 12 steps"), and each check,
//! problem, question and approval as one row with its icon. Choosing a row scrolls the feed to that
//! item and gives it the keyboard, through the same path the find bar uses to bring a match into
//! view. The row for the item at the top of the feed's view is marked as the current one.
//!
//! Filters above the list narrow it, never the feed: You, the builder, Checks, Problems, Needs you
//! (questions and approvals) and Starred (`crate::stars`). The kinds chosen add up; Starred keeps
//! only the starred rows of those kinds. They are kept per project for this session only.
//!
//! The rows are built from the conversation when it changes, not on every frame, and only the rows
//! in view are drawn. The list is one place for Tab; the arrow keys, Home and End move in it, and
//! Enter or Space chooses a row.

use crate::i18n::{tr, trf};
use crate::state::{Feed, FeedItem};
use crate::theme::{self, ControlSize, Tokens};
use crate::tooltip::{Hover as _, Tip};
use crate::{CraftApp, feed_view, icons, widgets};
use craft_anything_ai::rebuild::feed::FeedId;
use craft_anything_engine::feed::FeedStamp;
use craft_anything_engine::inbox::RequestKind;
use craft_anything_engine::workspace::Workspace;
use egui::{Id, Rect, Sense, Ui, Vec2, pos2, vec2};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What a row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    You,
    Builder,
    /// The work between two messages: steps and, in Advanced mode, tool calls.
    Work,
    /// A check, passed or not.
    Check {
        passed: bool,
    },
    Problem,
    /// A question or an approval asked of the person.
    Ask {
        approval: bool,
    },
}

/// One row of the outline.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// The item the row is (for work, its first item): where the feed goes when it is chosen.
    pub id: FeedId,
    /// The feed's items it stands for.
    pub span: Range<usize>,
    pub kind: Kind,
    /// Its words: a message's first line, a check's title, a question's; for work, what it held.
    pub line: String,
    /// When its item was made, if that is known.
    pub at_ms: Option<u64>,
}

/// The outline's filters.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Filter {
    You,
    Builder,
    Checks,
    Problems,
    NeedsYou,
    Starred,
}

/// The filters, in the order they are shown.
pub const FILTERS: [Filter; 6] = [Filter::You, Filter::Builder, Filter::Checks, Filter::Problems, Filter::NeedsYou, Filter::Starred];

impl Filter {
    /// Its chip's words, translated.
    pub fn name(self) -> String {
        match self {
            Filter::You => tr("You"),
            Filter::Builder => tr("Builder"),
            Filter::Checks => tr("Checks"),
            Filter::Problems => tr("Problems"),
            Filter::NeedsYou => tr("Needs you"),
            Filter::Starred => tr("Starred"),
        }
    }

    /// What it keeps, in a sentence, for its tooltip.
    fn tip(self) -> String {
        match self {
            Filter::You => tr("Show your messages"),
            Filter::Builder => tr("Show the builder's messages"),
            Filter::Checks => tr("Show the checks"),
            Filter::Problems => tr("Show the problems"),
            Filter::NeedsYou => tr("Show the questions and approvals"),
            Filter::Starred => tr("Show only starred messages"),
        }
    }

    /// Whether a row of `kind` is one this filter is about (Starred is about every kind).
    fn kind_matches(self, kind: Kind) -> bool {
        match self {
            Filter::You => kind == Kind::You,
            Filter::Builder => kind == Kind::Builder,
            Filter::Checks => matches!(kind, Kind::Check { .. }),
            Filter::Problems => kind == Kind::Problem,
            Filter::NeedsYou => matches!(kind, Kind::Ask { .. }),
            Filter::Starred => true,
        }
    }
}

/// A message's first line that isn't empty, trimmed.
pub fn first_line(text: &str) -> &str {
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default()
}

/// What an item is to the outline: a row of its own, work, or nothing (the plan, a pause).
enum Part {
    Row(Kind, String),
    Work,
    /// Draws nothing in the outline and doesn't end a run of work (the plan is updated in place).
    Quiet,
    /// Draws nothing in the outline, but ends a run of work.
    Break,
}

fn part(item: &FeedItem) -> Part {
    match item {
        FeedItem::User(u) => Part::Row(Kind::You, first_line(u.text()).to_string()),
        FeedItem::Agent { text, .. } => {
            let shown = craft_anything_engine::workspace::rounds::shown_reply(text);
            match first_line(&shown) {
                "" => Part::Quiet,
                line => Part::Row(Kind::Builder, line.to_string()),
            }
        }
        // What the person asked for the next turn (#2436), not work: the work after it is a later build's.
        item if crate::project::is_fresh_conversation_note(item) => Part::Break,
        FeedItem::Step { .. } | FeedItem::Work { .. } => Part::Work,
        FeedItem::Plan(_) | FeedItem::PlanDismissed => Part::Quiet,
        FeedItem::Paused => Part::Break,
        FeedItem::Check(c) => Part::Row(Kind::Check { passed: c.passed }, crate::project::check_title(c)),
        FeedItem::Error { message, .. } => Part::Row(Kind::Problem, first_line(message).to_string()),
        FeedItem::Ask { request, .. } => Part::Row(Kind::Ask { approval: request.kind == RequestKind::Approval }, first_line(&request.title).to_string()),
    }
}

/// The outline's rows for a conversation, oldest first: the work between two rows folded into
/// one, worded as the feed words its folded work.
pub fn rows(feed: &Feed) -> Vec<Row> {
    rows_from(feed, 0)
}

/// [`rows`] from item `from` on: the first one, or one right after an item with a row of its own.
fn rows_from(feed: &Feed, from: usize) -> Vec<Row> {
    let mut out = Vec::new();
    let mut work: Option<Range<usize>> = None;
    let close = |work: &mut Option<Range<usize>>, out: &mut Vec<Row>| {
        if let Some(run) = work.take()
            && let Some(id) = feed.id(run.start)
        {
            let summary = feed_view::summary(feed, &run, true);
            let what = feed_view::parts(&summary).into_iter().map(|p| p.text).collect::<Vec<_>>().join(", ");
            out.push(Row { id, at_ms: feed.at_ms(run.start), span: run, kind: Kind::Work, line: what });
        }
    };
    for (i, item) in feed.iter().enumerate().skip(from) {
        #[cfg(test)]
        crate::frame_time_tests::count(crate::frame_time_tests::Work::Row);
        match part(item) {
            Part::Work => match &mut work {
                Some(run) => run.end = i + 1,
                None => work = Some(i..i + 1),
            },
            Part::Quiet => {}
            Part::Break => close(&mut work, &mut out),
            Part::Row(kind, line) => {
                close(&mut work, &mut out);
                if let Some(id) = feed.id(i) {
                    out.push(Row { id, span: i..i + 1, kind, line, at_ms: feed.at_ms(i) });
                }
            }
        }
    }
    close(&mut work, &mut out);
    out
}

/// Whether `row` is kept by `filters` (none: every row). The kinds chosen add up; Starred keeps
/// only rows whose item is in `starred`, of the kinds chosen.
pub fn keeps(row: &Row, filters: &BTreeSet<Filter>, starred: &HashSet<u64>) -> bool {
    let mut kinds = filters.iter().filter(|f| **f != Filter::Starred).peekable();
    let kind_ok = kinds.peek().is_none() || kinds.any(|f| f.kind_matches(row.kind));
    let star_ok = !filters.contains(&Filter::Starred) || row.id.number().is_some_and(|n| starred.contains(&n));
    kind_ok && star_ok
}

/// The rows its filters keep, with what they were worked out for.
struct Shown {
    rows: Arc<Vec<Row>>,
    filters: BTreeSet<Filter>,
    starred: Arc<HashSet<u64>>,
    /// Their places among `rows`.
    kept: Arc<Vec<usize>>,
}

/// The outline's state: the rows as last built, each project's filters for this session, and where
/// the feed and the keyboard are.
#[derive(Default)]
pub struct Outline {
    /// The conversation the rows are of, and their language.
    built: Option<(FeedStamp, String)>,
    rows: Arc<Vec<Row>>,
    shown: Option<Shown>,
    filters: HashMap<PathBuf, BTreeSet<Filter>>,
    /// The row the list's keyboard is on (its one place for Tab), and where that was in the list.
    active: Option<FeedId>,
    active_at: usize,
    /// An item to bring into view and give the keyboard, chosen here (`crate::project` does it).
    pub goto: Option<(PathBuf, FeedId)>,
    /// The feed's item at the top of its view on the last frame.
    pub top: Option<(PathBuf, usize)>,
    /// The feed's item the keyboard was last in, kept while the palette or a shortcut is open over
    /// it, so "Star this message" from there acts on it.
    pub focused: Option<(PathBuf, FeedId)>,
}

impl Outline {
    /// The project's filters.
    pub fn filters(&self, root: &Path) -> BTreeSet<Filter> {
        self.filters.get(root).cloned().unwrap_or_default()
    }

    /// The conversation's rows. When it changed since, they are built again from there.
    fn rows_for(&mut self, feed: &Feed) -> Arc<Vec<Row>> {
        let key = (feed.stamp(), crate::i18n::language());
        if self.built.as_ref() != Some(&key) {
            let unchanged = self.built.as_ref().filter(|(_, language)| *language == key.1).map_or(0, |(then, _)| feed.unchanged_since(*then));
            // After a row that is one item: a run of work goes by what comes after it too.
            let kept = self.rows.iter().rposition(|r| r.kind != Kind::Work && r.span.start < unchanged).map_or(0, |at| at + 1);
            // Let go of first, so the rows aren't copied to be changed.
            self.shown = None;
            let rows = Arc::make_mut(&mut self.rows);
            rows.truncate(kept);
            let from = rows.last().map_or(0, |r| r.span.end);
            rows.extend(rows_from(feed, from));
            self.built = Some(key);
        }
        self.rows.clone()
    }

    /// Where the rows its filters keep are among `rows`, worked out again when any of that changed.
    fn kept(&mut self, rows: &Arc<Vec<Row>>, filters: &BTreeSet<Filter>, starred: &Arc<HashSet<u64>>) -> Arc<Vec<usize>> {
        let same = |s: &&Shown| Arc::ptr_eq(&s.rows, rows) && s.filters == *filters && Arc::ptr_eq(&s.starred, starred);
        if let Some(shown) = self.shown.as_ref().filter(same) {
            return shown.kept.clone();
        }
        let kept: Arc<Vec<usize>> = Arc::new(rows.iter().enumerate().filter(|(_, r)| keeps(r, filters, starred)).map(|(i, _)| i).collect());
        self.shown = Some(Shown { rows: rows.clone(), filters: filters.clone(), starred: starred.clone(), kept: kept.clone() });
        kept
    }
}

/// The rows in the list, in order.
#[derive(Clone, Copy)]
struct Listed<'a> {
    rows: &'a [Row],
    kept: &'a [usize],
}

impl<'a> Listed<'a> {
    fn get(&self, i: usize) -> Option<&'a Row> {
        self.rows.get(*self.kept.get(i)?)
    }
}

/// A row's height: a target of more than 24 points, with room for one line.
fn row_height() -> f32 {
    ControlSize::Medium.height()
}

fn row_id(id: &FeedId) -> Id {
    Id::unique(("outline-row", id))
}

/// Who or what a row is, as said before its words: the speaker's name, or the kind.
fn lead(kind: Kind, builder: &str) -> Option<String> {
    match kind {
        Kind::You => Some(tr("You")),
        Kind::Builder => Some(builder.to_string()),
        Kind::Work => Some(tr("Work")),
        Kind::Problem => Some(tr("Problem")),
        Kind::Ask { approval: true } => Some(tr("Approval")),
        Kind::Ask { approval: false } => Some(tr("Question")),
        // A check's title says it is one.
        Kind::Check { .. } => None,
    }
}

/// The row's icon and its colour: the speaker's mark as the feed has it, else the icon its kind
/// has in the feed.
fn icon(kind: Kind, builder: &str, t: &Tokens, ink: egui::Color32) -> (&'static str, egui::Color32) {
    match kind {
        Kind::You => {
            let m = feed_view::mark(feed_view::Speaker::You, t);
            (m.icon, m.tint)
        }
        Kind::Builder => {
            let m = feed_view::mark(feed_view::Speaker::Builder(builder), t);
            (m.icon, m.tint)
        }
        Kind::Work => ("list-checks", ink),
        Kind::Check { passed: true } => (icons::Meaning::Passed.icon(), t.success),
        Kind::Check { passed: false } => (icons::Meaning::Failed.icon(), t.warning),
        Kind::Problem => (icons::Meaning::Problem.icon(), t.danger),
        Kind::Ask { approval: true } => (icons::Meaning::Approval.icon(), ink),
        Kind::Ask { approval: false } => (icons::Meaning::Question.icon(), ink),
    }
}

/// The side panel's Outline tab.
pub fn show(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    let t = Tokens::get(ui.ctx());
    let root = ws.root.clone();
    let builder = app.resolve_builder(ws.manifest.builder.as_deref()).unwrap_or_else(|| tr("The builder"));
    let starred = crate::stars::of(app, &root);
    if let Some(why) = crate::stars::unreadable(app, &root) {
        let lead = tr("Stars couldn't be read:");
        crate::notice::Notice::warning(&format!("{lead} {why}")).show(ui);
        ui.add_space(theme::space::SM);
    }
    let mut filters = app.outline.filters(&root);
    let before = filters.clone();
    chips(ui, &mut filters);
    if filters != before {
        app.outline.filters.insert(root.clone(), filters.clone());
    }
    ui.add_space(theme::space::SM);
    let all = app.outline.rows_for(&app.state.feed);
    let shown = app.outline.kept(&all, &filters, &starred);
    // How many of how many: said politely when it changes.
    let count = trf("{n} of {total}", &[("n", &shown.len().to_string()), ("total", &all.len().to_string())]);
    let c = ui.add(egui::Label::new(egui::RichText::new(&count).size(theme::SMALL).color(t.text_dim)).selectable(false));
    ui.ctx().accesskit_node_builder(c.id, |n| n.set_live(egui::accesskit::Live::Polite));
    ui.add_space(theme::space::XS);
    if all.is_empty() {
        ui.add(egui::Label::new(egui::RichText::new(tr("Nothing has been said in this conversation yet.")).color(t.text_dim)).wrap());
        return;
    }
    if shown.is_empty() {
        ui.add(egui::Label::new(egui::RichText::new(tr("Nothing in this conversation matches these filters.")).color(t.text_dim)).wrap());
        ui.add_space(theme::space::SM);
        if widgets::secondary(ui, Some(icons::Meaning::Close.icon()), "Clear filters").clicked() {
            app.outline.filters.remove(&root);
        }
        return;
    }
    let top = app.outline.top.as_ref().filter(|(r, _)| *r == root).map(|(_, i)| *i);
    // The rows are a list of their own for screen readers, named as the tab is.
    let scope = ui.scope_builder(egui::UiBuilder::new().id_salt("outline-list"), |ui| {
        (list(app, ui, Listed { rows: &all, kept: &shown }, &starred, &builder, top), ui.unique_id())
    });
    let ((chosen, list_id), r) = (scope.inner, scope.response.rect);
    let name = tr("Outline");
    ui.ctx().accesskit_node_builder(list_id, |node| {
        node.set_role(egui::accesskit::Role::List);
        node.set_label(name);
        node.set_bounds(egui::accesskit::Rect { x0: r.min.x.into(), y0: r.min.y.into(), x1: r.max.x.into(), y1: r.max.y.into() });
    });
    if let Some(id) = chosen {
        go_to(app, &root, id);
    }
}

/// Bring the feed's item `id` into view and give it the keyboard. In a narrow window the pane open
/// over the feed makes way.
pub(crate) fn go_to(app: &mut CraftApp, root: &Path, id: FeedId) {
    app.outline.goto = Some((root.to_path_buf(), id));
    if let Some(pane) = app.state.panes.over {
        crate::panes::set_open(app, pane, false);
    }
}

/// The button that goes to a message shown outside the conversation ([`go_to`]): the same one
/// wherever a message is shown. With `why_not`, translated, it is off and says why.
pub(crate) fn show_button(ui: &mut Ui, at: Rect, id: Id, why_not: Option<&str>) -> bool {
    let icon = icons::Meaning::InPlace.icon();
    match why_not {
        None => icons::button_at(ui, at, id, icon, "Show in the conversation").clicked(),
        Some(why) => {
            icons::off_button_at(ui, at, id, icon, &tr("Show in the conversation"), why);
            false
        }
    }
}

/// The filter chips, placed in lines that fit the panel. Each one is a toggle.
fn chips(ui: &mut Ui, filters: &mut BTreeSet<Filter>) {
    let t = Tokens::get(ui.ctx());
    let size = ControlSize::Small;
    let gap = theme::space::XS;
    let width = ui.available_width();
    let tick = size.icon() + theme::space::XS;
    let named: Vec<(Filter, std::sync::Arc<egui::Galley>)> = FILTERS.iter().map(|f| (*f, widgets::label_galley(ui, &f.name(), size.text(), t.text))).collect();
    // Each chip's place: the next line when it doesn't fit beside the last.
    let mut placed = Vec::with_capacity(named.len());
    let (mut x, mut y) = (0.0_f32, 0.0_f32);
    for (f, g) in named {
        let w = (size.pad_x() * 2.0 + tick + g.size().x).min(width);
        if x > 0.0 && x + w > width {
            x = 0.0;
            y += size.height() + gap;
        }
        placed.push((f, g, Rect::from_min_size(pos2(x, y), vec2(w, size.height()))));
        x += w + gap;
    }
    let (_, area) = ui.allocate_space(vec2(width, y + size.height()));
    let group = ui.unique_id().with("outline-filters");
    for (f, g, at) in placed {
        let rect = at.translate(area.min.to_vec2());
        let on = filters.contains(&f);
        let resp = ui.interact(rect, group.with(f), Sense::click());
        let (fill, stroke) = widgets::choice_look(ui, &resp, on);
        ui.painter().rect(rect, rect.height() / 2.0, fill, stroke, egui::StrokeKind::Inside);
        let ink = if on { t.accent_ink } else { theme::mix(t.text_dim, t.text, widgets::hover_t(ui, &resp)) };
        // A tick on a chip that is on: not colour alone. The chip keeps the tick's room either
        // way, so turning it on moves nothing; what it shows is centred in it.
        let icon = if on {
            Some(icons::Meaning::Chosen.icon())
        } else if f == Filter::Starred {
            Some(icons::Meaning::Star.icon())
        } else {
            None
        };
        let content = if icon.is_some() { tick + g.size().x } else { g.size().x };
        let left = rect.center().x - content / 2.0;
        if let Some(icon) = icon {
            icons::paint(ui, Rect::from_min_size(pos2(left, rect.center().y - size.icon() / 2.0), Vec2::splat(size.icon())), icon, size.icon(), ink);
        }
        let text_at = pos2(left + content - g.size().x, rect.center().y - g.size().y / 2.0);
        ui.painter().with_clip_rect(rect.intersect(ui.clip_rect())).galley_with_override_text_color(text_at, g, ink);
        widgets::focus_ring(ui, &resp, rect);
        let name = f.name();
        resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &name));
        let resp = resp.tip(Tip::titled(f.tip())).on_hover_cursor(egui::CursorIcon::PointingHand);
        if resp.clicked() {
            if on {
                filters.remove(&f);
            } else {
                filters.insert(f);
            }
        }
    }
}

/// The rows, drawing only those in view (and the one with the keyboard). Returns the item of a
/// row that was chosen.
fn list(app: &mut CraftApp, ui: &mut Ui, shown: Listed<'_>, starred: &HashSet<u64>, builder: &str, top: Option<usize>) -> Option<FeedId> {
    let t = Tokens::get(ui.ctx());
    let h = row_height();
    let width = ui.available_width();
    let n = shown.kept.len();
    // The list's one place for Tab: the row it was on, else the current one, else the first. The
    // current one is the first that ends past the item at the top, as the rows are in order.
    let ends_before = |i: usize| shown.kept.partition_point(|at| shown.rows.get(*at).is_some_and(|r| r.span.end <= i));
    let current = top.map(ends_before).filter(|at| *at < n);
    let is_active = |at: &usize| shown.get(*at).map(|r| &r.id) == app.outline.active.as_ref();
    let was_active = app.outline.active.as_ref().and_then(|_| Some(app.outline.active_at).filter(is_active).or_else(|| (0..n).find(is_active)));
    let active = was_active.or(current).unwrap_or(0);
    let id_of = |i: usize| shown.get(i).map(|r| r.id.clone());
    let active_id = id_of(active)?;
    let (_, area) = ui.allocate_space(vec2(width, h * n as f32));
    let at = |i: usize| Rect::from_min_size(pos2(area.left(), area.top() + h * i as f32), vec2(width, h));
    // The keyboard: the arrow keys, Home and End move between rows.
    let focused = ui.memory(|m| m.has_focus(row_id(&active_id)));
    let mut moved_to = None;
    if focused {
        ui.memory_mut(|m| m.set_focus_lock_filter(row_id(&active_id), egui::EventFilter { vertical_arrows: true, ..Default::default() }));
        let to = ui.input_mut(|i| {
            if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                Some((active + 1).min(n - 1))
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                Some(active.saturating_sub(1))
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::Home) {
                Some(0)
            } else if i.consume_key(egui::Modifiers::NONE, egui::Key::End) {
                Some(n - 1)
            } else {
                None
            }
        });
        moved_to = to.filter(|to| *to != active);
    }
    let active = moved_to.unwrap_or(active);
    (app.outline.active, app.outline.active_at) = (id_of(active), active);
    let clip = ui.clip_rect();
    let first = (((clip.top() - area.top()) / h).floor().max(0.0) as usize).min(n);
    let last = (((clip.bottom() - area.top()) / h).ceil().max(0.0) as usize).min(n);
    let mut chosen = None;
    let draw: Vec<usize> = (first..last).chain((!(first..last).contains(&active)).then_some(active)).collect();
    for i in draw {
        let Some(row) = shown.get(i) else { continue };
        let state = RowState {
            tab_stop: i == active,
            current: current == Some(i) && row.span.contains(&top.unwrap_or(usize::MAX)),
            starred: row.id.number().is_some_and(|x| starred.contains(&x)),
        };
        let resp = row_ui(ui, at(i), row, state, builder, &t);
        if resp.clicked() {
            (app.outline.active, app.outline.active_at) = (Some(row.id.clone()), i);
            chosen = Some(row.id.clone());
        }
    }
    if let Some((to, id)) = moved_to.and_then(|to| Some((to, id_of(to)?))) {
        ui.memory_mut(|m| m.request_focus(row_id(&id)));
        ui.scroll_to_rect(at(to), None);
    }
    chosen
}

/// How a row is shown: whether it is the list's place for Tab, the current one, and starred.
#[derive(Clone, Copy)]
struct RowState {
    tab_stop: bool,
    current: bool,
    starred: bool,
}

/// One row: the speaker's mark or the kind's icon, who or what, its first line cut to fit, a star
/// when starred, and when it was made.
fn row_ui(ui: &mut Ui, rect: Rect, row: &Row, state: RowState, builder: &str, t: &Tokens) -> egui::Response {
    let RowState { tab_stop, current, starred } = state;
    let sense = if tab_stop { Sense::click() } else { Sense::CLICK };
    let resp = ui.interact(rect, row_id(&row.id), sense);
    let ink = widgets::list_row_look(ui, &resp, rect, current);
    let pad = theme::space::SM;
    let mark = theme::icon::MD;
    let (glyph, tint) = icon(row.kind, builder, t, ink.icon);
    icons::paint(ui, Rect::from_min_size(pos2(rect.left() + pad, rect.center().y - mark / 2.0), Vec2::splat(mark)), glyph, mark, tint);
    let when = row.at_ms.map(crate::make::ago);
    let font = egui::FontId::proportional(theme::SMALL);
    let small = egui::FontId::proportional(theme::CAPTION);
    // The right end: the star, then the time.
    let mut right = rect.right() - pad;
    if let Some(w) = &when {
        let g = ui.painter().layout_no_wrap(w.clone(), small.clone(), t.text_dim);
        right -= g.size().x;
        ui.painter().galley(pos2(right, rect.center().y - g.size().y / 2.0), g, t.text_dim);
        right -= theme::space::SM;
    }
    if starred {
        let s = theme::icon::XS;
        right -= s;
        icons::paint(ui, Rect::from_min_size(pos2(right, rect.center().y - s / 2.0), Vec2::splat(s)), icons::Meaning::Star.icon(), s, t.accent_ink);
        right -= theme::space::SM;
    }
    let left = rect.left() + pad + mark + theme::space::SM;
    let lead = lead(row.kind, builder);
    let mut job = egui::text::LayoutJob::default();
    if let Some(l) = &lead {
        job.append(l, 0.0, egui::TextFormat { font_id: theme::medium(theme::SMALL), color: t.text_dim, ..Default::default() });
        job.append("  ", 0.0, egui::TextFormat { font_id: font.clone(), color: ink.text, ..Default::default() });
    }
    job.append(&row.line, 0.0, egui::TextFormat { font_id: font, color: ink.text, ..Default::default() });
    job.wrap = egui::text::TextWrapping::truncate_at_width((right - left).max(1.0));
    let g = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(pos2(left, rect.center().y - g.size().y / 2.0), g, ink.text);
    // What a screen reader hears: who, the whole first line, when, and whether it is starred.
    let words = match &lead {
        Some(l) => trf("{who}: {what}", &[("who", l), ("what", &row.line)]),
        None => row.line.clone(),
    };
    let mut name = match &when {
        Some(w) => trf("{what}, {when}", &[("what", &words), ("when", w)]),
        None => words.clone(),
    };
    if starred {
        name = trf("{what}, starred", &[("what", &name)]);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListItem, true, &name));
    ui.ctx().accesskit_node_builder(resp.id, |n| n.set_selected(current));
    resp.tip(name).on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// What the feed's item says for a screen reader when it has the keyboard: who or what, and its
/// first line, as its outline row says it.
pub fn item_name(item: &FeedItem, builder: &str) -> Option<String> {
    let Part::Row(kind, line) = part(item) else { return None };
    Some(match lead(kind, builder) {
        Some(l) => trf("{who}: {what}", &[("who", &l), ("what", &line)]),
        None => line,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::UserItem;
    use craft_anything_ai::rebuild::Step;
    use craft_anything_engine::inbox::Request;
    use craft_anything_engine::workspace::CheckResult;

    fn ask(approval: bool, answered: bool) -> FeedItem {
        FeedItem::Ask {
            request: Request {
                id: "q".into(),
                kind: if approval { RequestKind::Approval } else { RequestKind::Question },
                title: "Use placeholder text?\nMore detail".into(),
                detail: String::new(),
                choices: Vec::new(),
                allow_text: false,
                action: None,
                created_ms: 0,
            },
            answer: answered.then(|| "Yes".to_string()),
            submission: None,
        }
    }

    /// A conversation with every kind of item: messages, work split by a pause, a check, a problem
    /// and a question.
    fn feed() -> Feed {
        Feed::from(vec![
            FeedItem::User(UserItem::Text("\n  Make a site\nwith a header".into())),
            FeedItem::Step { step: Step::Build, text: "Building".into() },
            FeedItem::Plan(Vec::new()),
            FeedItem::Work { tools: vec![("write".into(), Some(true)), ("bash".into(), Some(false))], notes: Vec::new() },
            FeedItem::Agent { text: "Done: the header is blue.\nMore words.".into(), streaming: false },
            FeedItem::Step { step: Step::Check, text: "Checking".into() },
            FeedItem::Paused,
            FeedItem::Step { step: Step::Build, text: "Again".into() },
            FeedItem::Check(CheckResult::new(CheckResult::WEB_VISUAL, 1, true, "ok")),
            FeedItem::Error { message: "npm failed\nstack".into(), remediation: None, log: None },
            ask(false, true),
            FeedItem::User(UserItem::Text("Thanks".into())),
        ])
    }

    fn kinds(rows: &[Row]) -> Vec<Kind> {
        rows.iter().map(|r| r.kind).collect()
    }

    /// Rows follow the conversation's order, one per message, check, problem and question, with
    /// the work between two of them as one row (a pause ends it; the plan doesn't).
    #[test]
    fn rows_follow_the_conversation_with_the_work_between_messages_folded() {
        let f = feed();
        let rows = rows(&f);
        assert_eq!(
            kinds(&rows),
            [
                Kind::You,
                Kind::Work,
                Kind::Builder,
                Kind::Work,
                Kind::Work,
                Kind::Check { passed: true },
                Kind::Problem,
                Kind::Ask { approval: false },
                Kind::You
            ]
        );
        assert_eq!(rows[1].span, 1..4, "the steps and the tool calls around the plan are one row");
        assert!(rows.windows(2).all(|w| w[0].span.end <= w[1].span.start), "in order, none overlapping");
        assert_eq!(rows[0].line, "Make a site", "a message's first line that has words");
        assert_eq!(rows[6].line, "npm failed");
        assert!(rows[1].line.contains('2') || rows[1].line.contains('3'), "the work says what it held: {}", rows[1].line);
        assert_eq!(rows.iter().map(|r| r.id.clone()).collect::<HashSet<_>>().len(), rows.len(), "each row its own item");
    }

    /// No filter keeps everything; each kind's filter keeps that kind only; kinds add up, and
    /// Starred keeps only starred rows of the kinds chosen.
    #[test]
    fn each_filter_narrows_to_its_kind_and_starred_narrows_further() {
        let f = feed();
        let rows = rows(&f);
        let none = BTreeSet::new();
        let starred: HashSet<u64> = [rows[0].id.number().unwrap(), rows[2].id.number().unwrap()].into();
        let kept = |filters: &[Filter]| -> Vec<Kind> {
            let set: BTreeSet<Filter> = filters.iter().copied().collect();
            rows.iter().filter(|r| keeps(r, &set, &starred)).map(|r| r.kind).collect()
        };
        assert_eq!(rows.iter().filter(|r| keeps(r, &none, &starred)).count(), rows.len());
        assert_eq!(kept(&[Filter::You]), [Kind::You, Kind::You]);
        assert_eq!(kept(&[Filter::Builder]), [Kind::Builder]);
        assert_eq!(kept(&[Filter::Checks]), [Kind::Check { passed: true }]);
        assert_eq!(kept(&[Filter::Problems]), [Kind::Problem]);
        assert_eq!(kept(&[Filter::NeedsYou]), [Kind::Ask { approval: false }]);
        assert_eq!(kept(&[Filter::You, Filter::Problems]).len(), 3, "kinds add up");
        assert_eq!(kept(&[Filter::Starred]), [Kind::You, Kind::Builder], "only what is starred");
        assert_eq!(kept(&[Filter::Starred, Filter::You]), [Kind::You], "starred ones of the kind chosen");
    }

    /// The rows are built again when the conversation changes, and only then.
    #[test]
    fn rows_are_built_again_only_when_the_conversation_changes() {
        let mut f = feed();
        let mut o = Outline::default();
        let first = o.rows_for(&f).len();
        let key = o.built.clone();
        o.rows_for(&f);
        assert_eq!(o.built, key, "nothing changed: nothing built");
        if let Some(FeedItem::User(u)) = f.iter_mut().next() {
            *u = UserItem::Text("Something else entirely".into());
        }
        assert_ne!(o.rows_for(&f)[0].line, "Make a site", "an item changed in place");
        f.push(FeedItem::Error { message: "Another".into(), remediation: None, log: None });
        assert!(o.rows_for(&f).len() > first, "an item added");
    }

    /// Built again only from where the conversation changed, the rows are the ones it has now, and
    /// so are the ones the filters keep.
    #[test]
    fn rows_built_again_from_a_change_are_the_conversations() {
        let mut f = feed();
        let mut o = Outline::default();
        let (problems, starred) = (BTreeSet::from([Filter::Problems]), Arc::default());
        type Change = fn(&mut Feed);
        let changes: [Change; 8] = [
            |f| f.push(FeedItem::Step { step: Step::Build, text: "More".into() }),
            |f| f.push(FeedItem::Step { step: Step::Build, text: "And more".into() }),
            |f| f.push(FeedItem::Agent { text: String::new(), streaming: true }),
            |f| *f.last_mut().unwrap() = FeedItem::Agent { text: "Growing".into(), streaming: true },
            |f| f.push(FeedItem::Error { message: "Another".into(), remediation: None, log: None }),
            |f| drop(f.remove(3)),
            |f| f.insert(5, FeedItem::Paused),
            |f| f.retain(|i| !matches!(i, FeedItem::Error { .. })),
        ];
        for (n, change) in changes.into_iter().enumerate() {
            o.rows_for(&f);
            change(&mut f);
            let now = o.rows_for(&f);
            assert_eq!(*now, rows(&f), "change {n}");
            let kept: Vec<&Row> = o.kept(&now, &problems, &starred).iter().map(|i| &now[*i]).collect();
            assert_eq!(kept, now.iter().filter(|r| r.kind == Kind::Problem).collect::<Vec<_>>(), "change {n}");
        }
    }
}
