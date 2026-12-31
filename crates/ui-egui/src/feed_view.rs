//! The project feed, made readable: who is speaking, the builder's words on the page without a
//! box, the work between two of its messages folded into one line that says what it held, and a
//! long message folded past [`PROSE_LINES`].
//!
//! Which runs of work are open and which messages show in full is view state, not the project's:
//! it lives in egui's memory for this session, keyed by the item's id (a run by its first item's),
//! so it stays with its item when items before it go or new ones arrive.

use crate::i18n::{tr, trf};
use crate::motion::{self, Motion};
use crate::state::{Feed, FeedItem};
use crate::theme::{self, ControlSize, Tokens};
use crate::{chat, icons, widgets};
use craft_anything_ai::rebuild::feed::FeedId;
use egui::{Color32, Rect, RichText, Sense, Ui, Vec2};
use std::collections::HashMap;
use std::ops::Range;
use std::time::Duration;

/// How many lines of a builder's message show before the rest folds behind "Show more".
pub const PROSE_LINES: f32 = 14.0;

/// The builder's words start past its mark, in line with its name; the mark sits in the gutter. So
/// do the arrow of folded work and a step's mark, whose words start in the same line.
pub(crate) const GUTTER: f32 = theme::icon::MD + theme::space::XS;

/// The arrow of a collapsing section in the feed: in the middle of the gutter's marks. The section
/// indents by [`GUTTER`].
pub(crate) fn gutter_arrow(ui: &mut Ui, openness: f32, resp: &egui::Response) {
    let mut at = resp.clone();
    at.rect = at.rect.translate(egui::vec2((theme::icon::MD - GUTTER) / 2.0, 0.0));
    widgets::disclosure_icon(ui, openness, &at);
}

/// What an item is to the reading order of the feed in a mode.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    /// Work between two messages: a step, or (in Advanced mode) a run of tool calls.
    Work,
    /// Draws nothing here (the plan is pinned above the prompt box; Simple mode hides tool calls),
    /// so it neither shows in nor breaks a run of work.
    Quiet,
    /// Words, a card or a marker: what a run of work sits between.
    Other,
}

fn kind(item: &FeedItem, advanced: bool) -> Kind {
    match item {
        // What the person asked for the next turn (#2436), not work that was done: it shows as itself.
        item if crate::project::is_fresh_conversation_note(item) => Kind::Other,
        FeedItem::Step { .. } => Kind::Work,
        FeedItem::Work { .. } if advanced => Kind::Work,
        FeedItem::Work { .. } | FeedItem::Plan(_) | FeedItem::PlanDismissed => Kind::Quiet,
        _ => Kind::Other,
    }
}

/// How the feed is drawn, in order: an item on its own, or a run of finished work folded into
/// one line (its items' positions).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Block {
    Item(usize),
    Run(Range<usize>),
}

/// The feed's items as [`Block`]s. A run is the work between two other items, from its first
/// work item to its last; it isn't folded while it is the end of a build that's still going
/// (`running`), when it would show only one line anyway, or across a place where a question about
/// the build is shown (`breaks`: the positions questions are drawn before), so questions, cards
/// and messages are never inside a fold.
pub fn blocks(items: &[FeedItem], advanced: bool, breaks: &[usize], running: bool) -> Vec<Block> {
    blocks_from(items, 0, advanced, breaks, running)
}

/// Whether `item` ends the work before it, so what comes after it changes nothing before it.
pub(crate) fn ends_work(item: &FeedItem, advanced: bool) -> bool {
    kind(item, advanced) == Kind::Other
}

/// [`blocks`] from item `from` on: the first one, or one that comes after an item that
/// [`ends_work`].
pub(crate) fn blocks_from(items: &[FeedItem], from: usize, advanced: bool, breaks: &[usize], running: bool) -> Vec<Block> {
    let mut out = Vec::new();
    let mut i = from;
    while i < items.len() {
        if kind(&items[i], advanced) != Kind::Work {
            out.push(Block::Item(i));
            i += 1;
            continue;
        }
        let mut last = i;
        for (j, item) in items.iter().enumerate().skip(i + 1) {
            if breaks.contains(&j) {
                break;
            }
            match kind(item, advanced) {
                Kind::Work => last = j,
                Kind::Quiet => {}
                Kind::Other => break,
            }
        }
        let run = i..last + 1;
        let live = running && items[run.end..].iter().all(|item| kind(item, advanced) == Kind::Quiet);
        let rows = items[run.clone()].iter().filter(|item| kind(item, advanced) == Kind::Work).count();
        let tools = advanced && items[run.clone()].iter().any(|item| matches!(item, FeedItem::Work { .. }));
        if !live && (rows > 1 || tools) {
            out.push(Block::Run(run.clone()));
        } else {
            out.extend(run.clone().map(Block::Item));
        }
        i = run.end;
    }
    out
}

/// What a run of work held, from its items alone. Simple mode counts only the steps it shows;
/// Advanced mode adds the tool calls, how many didn't work and their notes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    pub steps: usize,
    pub actions: usize,
    pub failed: usize,
    pub notes: usize,
    /// From when the run's first item was made to when the item after it was (or the run's last
    /// item, when nothing came after); `None` unless both times are known.
    pub span: Option<Duration>,
}

pub fn summary(feed: &Feed, run: &Range<usize>, advanced: bool) -> Summary {
    let mut s = Summary::default();
    for item in feed.get(run.clone()).unwrap_or_default() {
        match item {
            FeedItem::Step { .. } => s.steps += 1,
            FeedItem::Work { tools, notes } if advanced => {
                s.actions += tools.len();
                s.failed += tools.iter().filter(|(_, ok)| *ok == Some(false)).count();
                s.notes += notes.len();
            }
            _ => {}
        }
    }
    // What came next began when the work was over; a plan updated in place may be older. Asking for
    // a new conversation comes any time after the work, so it says nothing of when that ended.
    let next = feed.iter().enumerate().skip(run.end).find(|(_, item)| kind(item, advanced) != Kind::Quiet);
    let end = next.filter(|(_, item)| !crate::project::is_fresh_conversation_note(item)).map_or(run.end.saturating_sub(1), |(i, _)| i);
    s.span = match (feed.at_ms(run.start), feed.at_ms(end)) {
        (Some(from), Some(to)) if to >= from => Some(Duration::from_millis(to - from)),
        _ => None,
    };
    s
}

/// One fact of a [`Summary`], in words beside its icon.
#[derive(Clone, Debug, PartialEq)]
pub struct Part {
    pub icon: &'static str,
    pub text: String,
    /// Something didn't work: its icon takes the warning colour (its words say it too).
    pub warn: bool,
}

/// A summary in words. A time under a second isn't worth a place on the line.
pub fn parts(s: &Summary) -> Vec<Part> {
    let mut out = Vec::new();
    let mut add = |icon, text: String, warn| out.push(Part { icon, text, warn });
    if s.steps > 0 {
        add("list-checks", if s.steps == 1 { tr("1 step") } else { trf("{n} steps", &[("n", &s.steps.to_string())]) }, false);
    }
    if s.actions > 0 {
        add("wrench", if s.actions == 1 { tr("1 action") } else { trf("{n} actions", &[("n", &s.actions.to_string())]) }, false);
    }
    if s.steps == 0 && s.actions == 0 && s.notes > 0 {
        add("message-square", if s.notes == 1 { tr("1 note") } else { trf("{n} notes", &[("n", &s.notes.to_string())]) }, false);
    }
    if s.failed > 0 {
        add(crate::icons::Meaning::Failed.icon(), trf("{n} didn't work", &[("n", &s.failed.to_string())]), true);
    }
    if let Some(span) = s.span.filter(|d| d.as_secs() >= 1) {
        add(crate::icons::Meaning::Time.icon(), crate::usage::duration_words(span), false);
    }
    out
}

/// The line a run of finished work folds into: a disclosure arrow, then each fact with its icon,
/// going on to more lines when the column is narrow. Activating it (pointer, Enter or Space)
/// opens or folds the run; its id stays with the run, so keyboard focus stays on it.
pub fn work_row(ui: &mut Ui, id: egui::Id, parts: &[Part], open: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let size = ControlSize::Small;
    let icon = size.icon();
    let font = egui::FontId::proportional(size.text());
    let pad = theme::space::SM;
    let width = ui.available_width();
    let room = (width - pad - GUTTER).max(1.0);
    // Each part where it goes: wrapped onto a new line when it doesn't fit beside the last.
    let mut placed = Vec::with_capacity(parts.len());
    let (mut x, mut y, mut line) = (0.0_f32, 0.0_f32, icon);
    for part in parts {
        let galley = ui.painter().layout(part.text.clone(), font.clone(), t.text_dim, (room - icon - theme::space::XS).max(1.0));
        let w = icon + theme::space::XS + galley.size().x;
        if x > 0.0 && x + w > room {
            y += line + theme::space::XXS;
            (x, line) = (0.0, icon);
        }
        line = line.max(galley.size().y);
        placed.push((egui::vec2(x, y), galley, part));
        x += w + theme::space::MD;
    }
    let height = size.height().max(y + line + pad);
    let (_, rect) = ui.allocate_space(Vec2::new(width, height));
    let resp = ui.interact(rect, id, Sense::click());
    let h = widgets::hover_t(ui, &resp);
    let fill = if resp.is_pointer_button_down_on() { t.pressed } else { theme::mix(Color32::TRANSPARENT, t.hover, h) };
    ui.painter().rect_filled(rect, t.radius_sm, fill);
    let top = rect.top() + (height - (y + line)) / 2.0;
    let arrow = Rect::from_center_size(egui::pos2(rect.left() + theme::icon::MD / 2.0, top + line / 2.0), Vec2::splat(icon));
    icons::paint(ui, arrow, if open { "chevron-down" } else { "chevron-right" }, theme::icon::XS, theme::mix(t.icon, t.text, h));
    let origin = egui::pos2(rect.left() + GUTTER, top);
    for (at, galley, part) in placed {
        let at = origin + at;
        let mark = Rect::from_min_size(egui::pos2(at.x, at.y + (galley.rows.first().map_or(icon, |r| r.height()) - icon) / 2.0), Vec2::splat(icon));
        icons::paint(ui, mark, part.icon, icon, if part.warn { t.warning } else { t.icon });
        ui.painter().galley_with_override_text_color(egui::pos2(mark.right() + theme::space::XS, at.y), galley, theme::mix(t.text_dim, t.text, h));
    }
    widgets::focus_ring(ui, &resp, rect);
    let name = parts.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(", ");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
    ui.ctx().accesskit_node_builder(resp.id, |node| node.set_expanded(open));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Who a message is from.
#[derive(Clone, Copy, Debug)]
pub enum Speaker<'a> {
    /// The person using the app.
    You,
    /// The builder, by the name the app knows it by.
    Builder(&'a str),
}

/// Who said `item`, by the builder's name; `None` for one nobody said.
pub fn speaker_of<'a>(item: &FeedItem, builder: &'a str) -> Option<Speaker<'a>> {
    match item {
        FeedItem::User(_) => Some(Speaker::You),
        FeedItem::Agent { .. } => Some(Speaker::Builder(builder)),
        _ => None,
    }
}

/// How a speaker is marked wherever it is named (over a message, in the outline).
pub struct Mark {
    pub icon: &'static str,
    pub name: String,
    /// What the mark's picture says the speaker is.
    pub role: String,
    pub tint: Color32,
}

/// `who`'s mark: a person or the builder, by its picture, its name and its tint.
pub fn mark(who: Speaker<'_>, t: &Tokens) -> Mark {
    match who {
        Speaker::You => Mark { icon: crate::icons::Meaning::You.icon(), name: tr("You"), role: tr("Person"), tint: t.accent_ink },
        Speaker::Builder(name) => Mark { icon: "bot", name: name.to_string(), role: tr("Builder"), tint: t.icon },
    }
}

/// A small mark and a name over a message, on the side the message sits: the person's on the
/// trailing edge, the builder's on the leading one. The mark is a picture whose name says what
/// the speaker is (a person, the builder), so it is told apart by its shape and its words, not
/// only its colour. `when`: when it was said, after the name, where that is shown. `keep`: room
/// kept free at the row's other end for the message's actions, which also makes it as tall as they
/// are (0 for none). Returns where the mark and the name are.
pub fn speaker(ui: &mut Ui, who: Speaker<'_>, when: Option<&str>, keep: f32) -> Rect {
    let t = Tokens::get(ui.ctx());
    let Mark { icon, name, role, tint } = mark(who, &t);
    let layout = match who {
        Speaker::You => egui::Layout::right_to_left(egui::Align::Center),
        Speaker::Builder(_) => egui::Layout::left_to_right(egui::Align::Center),
    };
    let font = theme::medium(theme::LABEL);
    // A row of its own height: a layout given the scroll area's open height would centre in it.
    let height = theme::icon::MD.max(ui.fonts_mut(|f| f.row_height(&font)));
    let height = if keep > 0.0 { height.max(ControlSize::Small.height()) } else { height };
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), height), layout, |ui| {
        ui.set_min_height(height);
        ui.spacing_mut().item_spacing.x = theme::space::XS;
        let (rect, mark) = ui.allocate_exact_size(Vec2::splat(theme::icon::MD), Sense::hover());
        icons::paint(ui, rect, icon, theme::icon::MD, tint);
        mark.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &role));
        // Whole, whatever is left for the name.
        let when = when.map(|when| widgets::label_galley(ui, when, theme::CAPTION, t.text_dim));
        let kept = when.as_ref().map_or(0.0, |when| when.size().x + theme::space::SM);
        let most = (ui.available_width() - keep - kept).max(1.0);
        let name = crate::tooltip::CutLabel::new(RichText::new(name).font(font).color(t.text_dim)).most(most).selectable(false);
        let mut at = rect.union(ui.add(name).rect);
        if let Some(when) = when {
            ui.add_space(theme::space::SM - theme::space::XS);
            at = at.union(ui.add(egui::Label::new(when).selectable(false)).rect);
        }
        at
    })
    .inner
}

/// How a message is laid out, in the conversation or in a window of its own.
pub struct Look<'a> {
    /// Under it what is kept of how the message is shown (cut or whole).
    pub id: egui::Id,
    /// The builder's name.
    pub builder: &'a str,
    /// The builder is named over it; the person always is.
    pub named: bool,
    /// When it was said, beside the speaker's name, where that is shown.
    pub when: Option<&'a str>,
    /// How wide the message's actions are (0 for none), and whether they go beside it or, in a
    /// narrow column, on the line over it.
    pub actions: f32,
    pub beside: bool,
    /// A long one of the builder's isn't cut.
    pub whole: bool,
    pub glossary: bool,
    /// The colour behind it, which a cut message fades into.
    pub page: Color32,
}

/// Where a message was drawn, for what goes beside it.
pub struct Around<'a> {
    /// The message itself.
    pub over: Rect,
    /// The top left of its actions.
    pub at: egui::Pos2,
    /// The middle of its first line.
    pub line: f32,
    pub words: &'a str,
}

/// The person's message in its bubble on the right, or the builder's on the page, under who said
/// it; nothing for an item nobody said. `around` draws what goes beside it. True while its height
/// is changing (folding or unfolding), so it isn't the one to remember.
pub fn message(ui: &mut Ui, item: &FeedItem, look: &Look<'_>, around: impl FnOnce(&mut Ui, Around<'_>)) -> bool {
    use craft_anything_engine::workspace::rounds;
    let body = ui.text_style_height(&egui::TextStyle::Body);
    let half = ControlSize::Small.height() / 2.0;
    let room = if look.actions > 0.0 { look.actions + theme::space::SM } else { 0.0 };
    match item {
        FeedItem::User(text) => {
            let name = speaker(ui, Speaker::You, look.when, if look.beside { 0.0 } else { room });
            let (over, first) = chat::user_bubble_beside(ui, text.text(), false, if look.beside { look.actions } else { 0.0 });
            let at = if look.beside { first } else { egui::pos2(name.left() - room, name.center().y - half) };
            // What goes beside a bubble starts a point over its words.
            around(ui, Around { over, at, line: first.y + 1.0 + body / 2.0, words: text.text() });
            false
        }
        FeedItem::Agent { text, streaming } => {
            // The line over the message that its actions are on, in a narrow column.
            let line = if look.named {
                let name = speaker(ui, Speaker::Builder(look.builder), look.when, if look.beside { 0.0 } else { room });
                (!look.beside).then(|| name.center().y)
            } else if look.beside {
                None
            } else {
                let (_, line) = ui.allocate_space(Vec2::new(ui.available_width(), ControlSize::Small.height()));
                Some(line.center().y)
            };
            // Without the builder's change list (R2.14), even half written as it streams.
            let words = if *streaming { rounds::shown_streaming(text) } else { rounds::shown_reply(text) };
            let words = words.trim();
            let place = Place { beside: if look.beside { room } else { 0.0 }, page: look.page, whole: look.whole };
            prose(ui, look.id, words, *streaming, look.glossary, place, |ui, over| {
                let at = egui::pos2(over.right() - look.actions, line.map_or(over.top(), |y| y - half));
                // A paragraph's first line stands at the foot of a row as tall as a control.
                around(ui, Around { over, at, line: over.top() + ControlSize::Small.height() - body / 2.0, words });
            })
            .moving
        }
        _ => false,
    }
}

/// What a builder's message is laid on.
pub struct Place {
    /// Room kept free on its right for the message's actions.
    pub beside: f32,
    /// The colour behind it, which a cut message fades into.
    pub page: Color32,
    /// It isn't cut however long it is, and has no "Show more".
    pub whole: bool,
}

/// How a builder's message came out this frame.
pub struct Prose {
    /// Shown whole after "Show more".
    pub open: bool,
    /// Its height is changing (folding or unfolding), so it isn't the one to remember.
    pub moving: bool,
}

/// A builder's message on the page, in line with its name and as wide as the column. A finished
/// message taller than [`PROSE_LINES`] lines is cut there with a fade and a "Show more" button; a
/// message still arriving is never cut. `actions` draws the message's actions, given where the
/// words are shown.
pub fn prose(ui: &mut Ui, id: egui::Id, text: &str, streaming: bool, glossary: bool, place: Place, actions: impl FnOnce(&mut Ui, Rect)) -> Prose {
    let Place { beside, page, whole } = place;
    let cuts = !streaming && !whole;
    let ctx = ui.ctx().clone();
    let width = ui.available_width();
    let content = (width - GUTTER - beside).max(1.0);
    let top = ui.cursor().min;
    let text_at = top + Vec2::new(GUTTER.min(width), 0.0);
    let open_id = id.with("open");
    let open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    let openness = motion::ease(&ctx, id.with("openness"), open, Motion::Fold);
    let limit = (PROSE_LINES * ui.text_style_height(&egui::TextStyle::Body)).round();
    // The whole message's height as it was last laid out: where an unfolding one stops growing.
    let full_id = id.with("full");
    let before = ui.data(|d| d.get_temp::<f32>(full_id));
    let cut = (cuts && openness < 1.0).then_some(match before {
        Some(full) if full > limit => limit + (full - limit) * openness,
        _ => limit,
    });
    let mut body = ui.new_child(
        egui::UiBuilder::new().max_rect(Rect::from_min_size(text_at, Vec2::new(content, f32::INFINITY))).layout(egui::Layout::top_down(egui::Align::Min)),
    );
    if let Some(cut) = cut {
        body.set_clip_rect(ui.clip_rect().intersect(Rect::from_min_size(top, Vec2::new(width, cut))));
    }
    chat::rich_text(&mut body, text, glossary);
    if streaming {
        widgets::thinking(&mut body);
    }
    let full = body.min_rect().height();
    ui.data_mut(|d| d.insert_temp(full_id, full));
    let long = cuts && full > limit + 0.5;
    let shown = match cut {
        Some(cut) if long => cut.min(full),
        _ => full,
    };
    let rect = Rect::from_min_size(top, Vec2::new(width, shown));
    ui.advance_cursor_after_rect(rect);
    actions(ui, rect);
    if !long {
        return Prose { open, moving: false };
    }
    if openness < 1.0 {
        // The last lines fade into the page, so the cut reads as "there's more".
        let fade =
            Rect::from_min_max(egui::pos2(rect.left(), rect.bottom() - (2.0 * ui.text_style_height(&egui::TextStyle::Body)).min(shown)), rect.right_bottom());
        let mut mesh = egui::Mesh::default();
        for (at, colour) in
            [(fade.left_top(), Color32::TRANSPARENT), (fade.right_top(), Color32::TRANSPARENT), (fade.left_bottom(), page), (fade.right_bottom(), page)]
        {
            mesh.colored_vertex(at, colour);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(1, 2, 3);
        ui.painter().add(mesh);
    }
    // In line with the words it shows more of.
    let more = ui.horizontal_top(|ui| {
        ui.add_space(GUTTER);
        more_button(ui, id.with("more"), open)
    });
    if more.inner.clicked() {
        ui.data_mut(|d| d.insert_temp(open_id, !open));
    }
    Prose { open, moving: openness > 0.0 && openness < 1.0 }
}

/// "Show more" under a cut message, "Show less" once it's whole: a quiet button that reports
/// whether the message is expanded.
fn more_button(ui: &mut Ui, id: egui::Id, open: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let size = ControlSize::Small;
    let (label, icon) = if open { (tr("Show less"), "chevron-up") } else { (tr("Show more"), "chevron-down") };
    let galley = widgets::label_galley(ui, &label, size.text(), t.text);
    let gap = theme::space::XS;
    let wanted = Vec2::new(size.pad_x() * 2.0 + size.icon() + gap + galley.size().x, size.height().max(galley.size().y + theme::space::SM));
    let (_, rect) = ui.allocate_space(wanted);
    let resp = ui.interact(rect, id, Sense::click());
    let h = widgets::hover_t(ui, &resp);
    let fill = if resp.is_pointer_button_down_on() { t.pressed } else { theme::mix(Color32::TRANSPARENT, t.hover, h) };
    ui.painter().rect_filled(rect, t.radius, fill);
    let ink = theme::mix(t.text_dim, t.text, h);
    let mark = Rect::from_min_size(egui::pos2(rect.left() + size.pad_x(), rect.center().y - size.icon() / 2.0), Vec2::splat(size.icon()));
    icons::paint(ui, mark, icon, size.icon(), ink);
    ui.painter().galley_with_override_text_color(egui::pos2(mark.right() + gap, rect.center().y - galley.size().y / 2.0), galley, ink);
    widgets::focus_ring(ui, &resp, rect);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &label));
    ui.ctx().accesskit_node_builder(resp.id, |node| node.set_expanded(open));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// When each of a project's feed items started to show, for the fade it comes in with. The fade
/// changes how an item is painted, never its size, so it doesn't move what's laid out after it.
///
/// When the feed opens, the items then in view fade in one after another ([`Motion::Stagger`]
/// apart, all started within [`motion::FEED_OPEN_MAX`]), and the ones out of view are there
/// already; after that, an item fades in once, when it is first drawn.
#[derive(Clone, Default)]
pub struct Arrivals {
    /// The frame the feed was last drawn on; a gap means it has been opened again.
    frame: Option<u64>,
    /// This frame opens the feed.
    opening: bool,
    opened: f64,
    /// Items in view given a turn in the opening so far.
    turns: usize,
    /// By item id, and for the line a run of work folds into, by its first item's id (`true`).
    start: HashMap<(FeedId, bool), f64>,
}

impl Arrivals {
    /// Start a frame of the feed. On a frame that opens it, every item it holds is known.
    pub fn begin(&mut self, ctx: &egui::Context, items: &Feed) {
        let frame = ctx.cumulative_frame_nr();
        self.opening = self.frame.is_none_or(|last| frame > last + 1);
        self.frame = Some(frame);
        if self.opening {
            self.opened = ctx.input(|i| i.time);
            self.turns = 0;
            self.start = items.entries().flat_map(|e| [((e.id.clone(), false), f64::NEG_INFINITY), ((e.id, true), f64::NEG_INFINITY)]).collect();
        }
    }

    /// How far in (0 to 1) the part keyed `key` is, drawn now with its top `in_view` or not.
    pub fn shown(&mut self, ctx: &egui::Context, key: &(FeedId, bool), in_view: bool) -> f32 {
        let length = motion::duration(ctx, Motion::FeedItem);
        if length <= 0.0 {
            return 1.0;
        }
        let now = ctx.input(|i| i.time);
        let start = match self.start.get(key) {
            // In view as the feed opens: its turn.
            Some(s) if self.opening && in_view && *s == f64::NEG_INFINITY => {
                let wait = (self.turns as f32 * motion::duration(ctx, Motion::Stagger)).min((motion::FEED_OPEN_MAX - length).max(0.0));
                self.turns += 1;
                self.opened + f64::from(wait)
            }
            Some(s) => *s,
            // New since the feed opened.
            None => now,
        };
        self.start.insert(key.clone(), start);
        let t = ((now - start) / f64::from(length)).clamp(0.0, 1.0) as f32;
        if t < 1.0 {
            motion::next_frame(ctx);
        }
        Motion::FeedItem.eased(t)
    }
}

/// How far from the end the feed has to be scrolled, as a share of its height, before "Jump to
/// latest" shows.
pub const JUMP_AWAY: f32 = 0.5;

/// "Jump to latest", at the bottom of `view`: the feed's view, which it floats over, or on a short
/// page a row of its own under it. True when it was used.
pub fn jump_button(ui: &mut Ui, view: Rect, id: egui::Id) -> egui::Response {
    let mut over =
        ui.new_child(egui::UiBuilder::new().id_salt(id).max_rect(view.shrink(theme::space::SM)).layout(egui::Layout::bottom_up(egui::Align::Center)));
    over.add(widgets::Button::new(widgets::ButtonKind::Secondary, "Jump to latest").icon(Some("chevron-down")).size(ControlSize::Small))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::UserItem;
    use craft_anything_ai::rebuild::Step;

    fn step(text: &str) -> FeedItem {
        FeedItem::Step { step: Step::Build, text: text.into() }
    }

    fn work(tools: &[Option<bool>]) -> FeedItem {
        FeedItem::Work { tools: tools.iter().map(|ok| ("tool".to_string(), *ok)).collect(), notes: Vec::new() }
    }

    fn words(text: &str) -> FeedItem {
        FeedItem::Agent { text: text.into(), streaming: false }
    }

    /// A feed whose items were made at the given times (`None`: not known).
    fn feed_at(items: Vec<(FeedItem, Option<u64>)>) -> Feed {
        let (items, times): (Vec<_>, Vec<_>) = items.into_iter().unzip();
        let numbered = Feed::from(items);
        let mut feed = Feed::new();
        for (index, (entry, at)) in numbered.entries().zip(times).enumerate() {
            feed.adopt(index, entry.id, at, entry.item.clone());
        }
        feed
    }

    /// The facts come from the items: steps and tool calls counted, failures counted only from
    /// calls that reported one, and a time only when both ends of the run have one.
    #[test]
    fn a_summary_counts_what_its_items_hold_and_gives_a_time_only_when_both_ends_have_one() {
        let feed = feed_at(vec![
            (words("Starting."), Some(1_000)),
            (step("Building"), Some(2_000)),
            (work(&[Some(true), Some(false), Some(true)]), Some(3_000)),
            (step("Checking"), None),
            (words("Done."), Some(65_000)),
        ]);
        let blocks = blocks(&feed, true, &[], false);
        let Some(Block::Run(run)) = blocks.iter().find(|b| matches!(b, Block::Run(_))).cloned() else { panic!("{blocks:?}") };
        assert_eq!(run, 1..4, "the run is the work between the two messages");
        let s = summary(&feed, &run, true);
        assert_eq!((s.steps, s.actions, s.failed), (2, 3, 1));
        let span = s.span.expect("both ends have a time");
        assert!(span >= Duration::from_secs(60) && span < Duration::from_secs(64), "from the first step until the words after it: {span:?}");
        // Simple mode counts the steps it shows, nothing it hides.
        let simple = summary(&feed, &run, false);
        assert_eq!((simple.steps, simple.actions, simple.failed), (2, 0, 0));
        assert!(!parts(&simple).iter().any(|p| p.warn), "no failure is shown in Simple mode");

        // The run's first item has no time: no span is made up.
        let unknown = feed_at(vec![(words("a"), Some(1_000)), (step("x"), None), (step("y"), Some(5_000)), (words("b"), Some(9_000))]);
        assert_eq!(summary(&unknown, &(1..3), true).span, None);
        // Nor when what follows has none.
        let unknown = feed_at(vec![(words("a"), Some(1_000)), (step("x"), Some(2_000)), (step("y"), Some(5_000)), (words("b"), None)]);
        assert_eq!(summary(&unknown, &(1..3), true).span, None);
        // Asking for a new conversation later on is no work: it isn't folded in, and the run's time
        // ends with the run.
        let note = step(craft_anything_engine::workspace::FRESH_CONVERSATION_NOTE);
        let asked = feed_at(vec![(step("x"), Some(1_000)), (step("y"), Some(5_000)), (note, Some(9_000_000))]);
        assert_eq!(super::blocks(&asked, true, &[], false), vec![Block::Run(0..2), Block::Item(2)]);
        assert_eq!(summary(&asked, &(0..2), true).span, Some(Duration::from_secs(4)));
        // A time shows in the words only when there is one.
        assert!(parts(&summary(&feed, &run, true)).iter().any(|p| p.icon == crate::icons::Meaning::Time.icon()));
        assert!(!parts(&summary(&unknown, &(1..3), true)).iter().any(|p| p.icon == crate::icons::Meaning::Time.icon()));
    }

    /// Work runs between messages; cards, questions and the person's messages are never inside
    /// one, and the end of a build that is still going isn't folded until something follows it.
    #[test]
    fn runs_hold_only_finished_work_and_never_a_card_or_a_question() {
        use craft_anything_engine::inbox::{Request, RequestKind};
        let ask = FeedItem::Ask {
            request: Request {
                id: "1".into(),
                kind: RequestKind::Approval,
                title: "Run it".into(),
                detail: String::new(),
                choices: Vec::new(),
                allow_text: false,
                action: None,
                created_ms: 0,
            },
            answer: None,
            submission: None,
        };
        let items =
            vec![FeedItem::User(UserItem::Text("Make it".into())), step("a"), FeedItem::Plan(Vec::new()), step("b"), ask, step("c"), step("d"), step("e")];
        let runs = |running, breaks: &[usize]| -> Vec<Range<usize>> {
            blocks(&items, false, breaks, running)
                .into_iter()
                .filter_map(|b| match b {
                    Block::Run(r) => Some(r),
                    Block::Item(_) => None,
                })
                .collect()
        };
        for run in runs(false, &[]).iter().chain(&runs(false, &[6])) {
            assert!(items[run.clone()].iter().all(|i| matches!(i, FeedItem::Step { .. } | FeedItem::Plan(_))), "only work in {run:?}");
        }
        assert_eq!(runs(false, &[]), vec![1..4, 5..8], "the plan between two steps doesn't split them; the card does");
        // While the build goes on, its last run shows as it happens.
        assert_eq!(runs(true, &[]), vec![1..4]);
        // A question about the build shown before item 6 splits the run there.
        assert_eq!(runs(false, &[6]), vec![1..4, 6..8], "item 5 is alone on its side, so it shows as itself");
        // Each item is drawn once, in order.
        let order: Vec<usize> = blocks(&items, false, &[6], true)
            .into_iter()
            .flat_map(|b| match b {
                Block::Item(i) => vec![i],
                Block::Run(r) => r.collect(),
            })
            .collect();
        assert_eq!(order, (0..items.len()).collect::<Vec<_>>());
    }
}
