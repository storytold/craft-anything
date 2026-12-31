//! Find in a project's conversation (R2.14): a bar over the top of the feed. Typing finds the words
//! in the conversation's saved items as the page shows them (the person's messages, the builder's
//! words and steps, in Advanced mode its tool calls and notes, questions and problems), counts them
//! ("3 of 12", said politely), and brings the match shown into view: a run of work folded into one
//! line, or a long message cut short, opens to show it. Enter and the down arrow go to the next
//! match, Shift+Enter and the up arrow to the one before; Esc closes the bar and gives the keyboard
//! back to what had it.
//!
//! The item holding the match is marked, not the words inside it. Matches are counted up to
//! [`MAX_HITS`], and only worked out again when the words looked for or the conversation change.

use crate::i18n::{tr, trf};
use crate::state::{Feed, FeedItem};
use crate::theme::{self, ControlSize, Tokens};
use crate::{CraftApp, icons, widgets};
use craft_anything_engine::feed::FeedStamp;
use egui::{Id, Rect, Ui, pos2, vec2};
use std::path::PathBuf;
use std::sync::Arc;

/// The most matches counted; past it the count says "999+".
pub const MAX_HITS: usize = 999;

/// The find bar's field, to give it the keyboard.
pub fn field_id() -> Id {
    Id::unique("feed-find-field")
}

/// The find bar, while it's open.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Find {
    pub query: String,
    /// Which of `hits` is shown.
    pub current: usize,
    /// The item each match is in, in order: an item holding two matches is here twice.
    pub hits: Vec<usize>,
    /// The items in `hits`, once each.
    found: Arc<Vec<usize>>,
    /// What `hits` was worked out for: the words, the conversation as it was and the mode.
    made_for: Option<(String, FeedStamp, bool)>,
    /// The match shown still has to be brought into view.
    pub reveal: bool,
    /// The field takes the keyboard on the next frame.
    focus: bool,
    /// What had the keyboard when the bar opened.
    return_to: Option<Id>,
    /// The project it was opened on: another project closes it.
    root: PathBuf,
}

/// What an item says as the page shows it in a mode; `None` for what isn't drawn.
fn item_text(item: &FeedItem, advanced: bool) -> Option<String> {
    Some(match item {
        FeedItem::User(u) => u.text().to_string(),
        FeedItem::Step { text, .. } => text.clone(),
        FeedItem::Agent { text, .. } => craft_anything_engine::workspace::rounds::shown_reply(text).into_owned(),
        FeedItem::Work { tools, notes } if advanced => {
            tools.iter().map(|(t, _)| t.replace('_', " ")).chain(notes.iter().cloned()).collect::<Vec<_>>().join("\n")
        }
        FeedItem::Ask { request, answer, .. } => {
            [Some(request.title.as_str()), Some(request.detail.as_str()), answer.as_deref()].into_iter().flatten().collect::<Vec<_>>().join("\n")
        }
        FeedItem::Error { message, remediation, .. } => [Some(message.as_str()), remediation.as_deref()].into_iter().flatten().collect::<Vec<_>>().join("\n"),
        _ => return None,
    })
}

/// Where `query` is found in `items`, ignoring case: each match's item, in order, at most
/// [`MAX_HITS`] of them. Nothing for an empty query.
pub fn hits(items: &[FeedItem], query: &str, advanced: bool) -> Vec<usize> {
    hits_after(Vec::new(), items, 0, query, advanced)
}

/// [`hits`], `out` being the ones in the items before `from`.
fn hits_after(mut out: Vec<usize>, items: &[FeedItem], from: usize, query: &str, advanced: bool) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() || out.len() >= MAX_HITS {
        return out;
    }
    for (i, item) in items.iter().enumerate().skip(from) {
        #[cfg(test)]
        crate::frame_time_tests::count(crate::frame_time_tests::Work::Search);
        let Some(text) = item_text(item, advanced) else { continue };
        let n = text.to_lowercase().matches(q.as_str()).count();
        out.extend(std::iter::repeat_n(i, n.min(MAX_HITS - out.len())));
        if out.len() >= MAX_HITS {
            break;
        }
    }
    out
}

/// Opens the bar, or gives its field the keyboard again if it is open.
pub fn open(app: &mut CraftApp, ctx: &egui::Context) {
    let Some(root) = app.workspace.as_ref().map(|w| w.root.clone()) else { return };
    match &mut app.state.keys.find {
        Some(f) if f.root == root => f.focus = true,
        _ => app.state.keys.find = Some(Find { focus: true, return_to: ctx.memory(|m| m.focused()), root, ..Default::default() }),
    }
}

/// Closes the bar; the keyboard goes back to what had it.
pub fn close(app: &mut CraftApp, ctx: &egui::Context) {
    if let Some(back) = app.state.keys.find.take().and_then(|f| f.return_to) {
        ctx.memory_mut(|m| m.request_focus(back));
    }
}

/// The match after the one shown (`forward`) or before it, round the end.
pub fn step(find: &mut Find, forward: bool) {
    let n = find.hits.len();
    if n == 0 {
        return;
    }
    find.current = if forward { (find.current + 1) % n } else { (find.current + n - 1) % n };
    find.reveal = true;
}

/// Works the matches out again when what they depend on changed. Call before the feed is drawn.
pub fn update(app: &mut CraftApp) {
    let root = app.workspace.as_ref().map(|w| w.root.clone());
    if app.state.keys.find.as_ref().is_some_and(|f| Some(&f.root) != root.as_ref()) {
        app.state.keys.find = None;
    }
    let advanced = !app.beginner();
    let feed: &Feed = &app.state.feed;
    let Some(f) = app.state.keys.find.as_mut() else { return };
    let key = (f.query.clone(), feed.stamp(), advanced);
    if f.made_for.as_ref() != Some(&key) {
        let words_changed = f.made_for.as_ref().is_none_or(|k| k.0 != key.0);
        // The matches before the first item that changed are the same.
        let same = f.made_for.as_ref().filter(|k| (&k.0, k.2) == (&key.0, key.2)).map_or(0, |k| feed.unchanged_since(k.1));
        let mut before = std::mem::take(&mut f.hits);
        before.truncate(before.partition_point(|i| *i < same));
        f.hits = hits_after(before, feed, same, &f.query, advanced);
        let mut found = f.hits.clone();
        found.dedup();
        f.found = Arc::new(found);
        if words_changed {
            // New words: the first match, brought into view.
            f.current = 0;
            f.reveal = !f.hits.is_empty();
        }
        f.current = f.current.min(f.hits.len().saturating_sub(1));
        f.made_for = Some(key);
    }
}

/// The item of the match shown, every item holding a match (sorted, once each), and whether the
/// match shown still has to be brought into view.
pub fn targets(app: &CraftApp) -> (Option<usize>, Arc<Vec<usize>>, bool) {
    let Some(f) = &app.state.keys.find else { return Default::default() };
    (f.hits.get(f.current).copied(), f.found.clone(), f.reveal)
}

/// "3 of 12", "No matches", or nothing before anything is typed.
fn count_words(f: &Find) -> Option<String> {
    if f.query.trim().is_empty() {
        return None;
    }
    if f.hits.is_empty() {
        return Some(tr("No matches"));
    }
    let total = if f.hits.len() >= MAX_HITS { format!("{MAX_HITS}+") } else { f.hits.len().to_string() };
    Some(trf("{n} of {total}", &[("n", &(f.current + 1).to_string()), ("total", &total)]))
}

/// The bar, at the top right of `room` (the feed's place); how tall it is.
pub fn bar(app: &mut CraftApp, ui: &mut Ui, room: Rect) -> f32 {
    let Some(f) = app.state.keys.find.as_mut() else { return 0.0 };
    let t = Tokens::get(ui.ctx());
    let width = room.width().clamp(200.0, 440.0).min(room.width());
    let at = pos2(room.right() - width, room.top());
    let mut over = ui.new_child(
        egui::UiBuilder::new()
            .id_salt("feed-find")
            .max_rect(Rect::from_min_size(at, vec2(width, room.height())))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    let mut close_it = false;
    let height = egui::Frame::new()
        .fill(t.card)
        .stroke(egui::Stroke::new(1.0, t.card_border))
        .corner_radius(t.r_lg())
        .inner_margin(egui::Margin::symmetric(theme::space::SM as i8, theme::space::XS as i8))
        .show(&mut over, |ui| {
            ui.set_width(width - 2.0 * theme::space::SM);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = theme::space::XS;
                icons::show(ui, "search", theme::icon::SM, t.text_faint);
                let count = count_words(f);
                let buttons = 3.0 * ControlSize::Small.height() + 3.0 * theme::space::XS;
                let count_w = count.as_ref().map_or(0.0, |c| widgets::label_galley(ui, c, theme::SMALL, t.text_dim).size().x + theme::space::XS);
                let r = ui.add(
                    egui::TextEdit::singleline(&mut f.query)
                        .id(field_id())
                        .hint_text(tr("Find in the conversation"))
                        .frame(egui::Frame::NONE)
                        .desired_width((ui.available_width() - buttons - count_w).max(60.0))
                        // Enter goes to the next match; the field keeps the keyboard.
                        .return_key(None)
                        .event_filter(egui::EventFilter { horizontal_arrows: true, vertical_arrows: true, ..Default::default() }),
                );
                widgets::frameless_field(&r);
                widgets::named(r.clone(), "Find in the conversation");
                if std::mem::take(&mut f.focus) {
                    r.request_focus();
                }
                if r.has_focus() {
                    let (next, back) = ui.input_mut(|i| {
                        let back = i.consume_key(egui::Modifiers::SHIFT, egui::Key::Enter) || i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                        let next = i.consume_key(egui::Modifiers::NONE, egui::Key::Enter) || i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                        (next, back)
                    });
                    if next || back {
                        step(f, next);
                    }
                }
                if let Some(count) = &count {
                    let c = ui.add(egui::Label::new(egui::RichText::new(count).size(theme::SMALL).color(t.text_dim)).selectable(false));
                    ui.ctx().accesskit_node_builder(c.id, |n| n.set_live(egui::accesskit::Live::Polite));
                }
                let any = !f.hits.is_empty();
                if ui.add_enabled_ui(any, |ui| icons::button(ui, "chevron-up", ControlSize::Small, false, "Previous match")).inner.clicked() {
                    step(f, false);
                }
                if ui.add_enabled_ui(any, |ui| icons::button(ui, "chevron-down", ControlSize::Small, false, "Next match")).inner.clicked() {
                    step(f, true);
                }
                if icons::button(ui, crate::icons::Meaning::Close.icon(), ControlSize::Small, false, "Close find").clicked() {
                    close_it = true;
                }
            });
        })
        .response
        .rect
        .height();
    if close_it {
        let ctx = ui.ctx().clone();
        close(app, &ctx);
    }
    height
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::UserItem;
    use craft_anything_ai::rebuild::Step;

    fn items() -> Vec<FeedItem> {
        vec![
            FeedItem::User(UserItem::Text("Make a Header blue".into())),
            FeedItem::Step { step: Step::Build, text: "Reading the header".into() },
            FeedItem::Work { tools: vec![("write_header".into(), Some(true))], notes: vec!["header done".into()] },
            FeedItem::Agent { text: "The header is blue; the HEADER's font too.".into(), streaming: false },
        ]
    }

    /// Matches ignore case, count each time the words come in an item, and look only at what the
    /// mode shows: a tool call only in Advanced mode.
    #[test]
    fn matches_ignore_case_and_count_what_the_mode_shows() {
        assert_eq!(hits(&items(), "header", false), [0, 1, 3, 3]);
        assert_eq!(hits(&items(), "HEADER", true), [0, 1, 2, 2, 3, 3]);
        assert!(hits(&items(), "  ", true).is_empty(), "nothing looked for, nothing found");
        assert!(hits(&items(), "purple", true).is_empty());
    }

    /// A conversation with more matches than are counted stops at the most.
    #[test]
    fn matches_are_counted_up_to_the_most() {
        let many = vec![FeedItem::Step { step: Step::Build, text: "a ".repeat(MAX_HITS * 2) }; 3];
        assert_eq!(hits(&many, "a", false).len(), MAX_HITS);
    }

    /// Next and back go round the ends.
    #[test]
    fn moving_between_matches_goes_round_the_ends() {
        let mut f = Find { hits: vec![0, 1, 3], ..Default::default() };
        step(&mut f, false);
        assert_eq!(f.current, 2, "back from the first is the last");
        step(&mut f, true);
        assert_eq!(f.current, 0, "on from the last is the first");
        assert!(f.reveal);
    }
}
