//! Selecting messages of a project's conversation (R2.14): any of them, next to each other or not,
//! to copy together, open in a window of their own or save under a name (`crate::selections`).
//!
//! It starts with a message's Select button (`crate::message_actions`) or with "Select messages",
//! and a column of checkboxes then slides in on the conversation's left, one for every saved message,
//! level with its first line ([`Column`]). A click anywhere on a message does what its checkbox does,
//! but for the controls on it (Show more, its actions), which keep their own; a drag over its words
//! still selects them (`crate::project::row_pointer`). The conversation gives it the room: its left edge moves,
//! its right edge doesn't. What can be done with the ones ticked is in the bar over the page, in
//! place of the project's own (`crate::project_bar`): it stays in view, and covers neither the
//! conversation nor what is under it. Esc, Cancel, the command again, another project or page, and a conversation read again
//! without the messages ticked stop it.

use crate::i18n::{tr, trf};
use crate::icons::{self, Meaning};
use crate::motion::{self, Motion};
use crate::state::{Feed, Modal, Screen};
use crate::theme::{self, ControlSize, Tokens};
use crate::widgets::{self, ButtonKind};
use crate::{CraftApp, message_actions, selections, stars};
use craft_anything_ai::rebuild::feed::FeedId;
use craft_anything_engine::workspace::Workspace;
use craft_anything_engine::workspace::selections::{MAX_MESSAGES, Selection};
use egui::{Id, RichText, Ui};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The messages being selected.
#[derive(Clone, Debug, Default)]
pub struct Selecting {
    /// The project whose conversation they are in.
    pub root: PathBuf,
    /// The numbers of the ones ticked.
    pub ticked: HashSet<u64>,
    /// The last one ticked or not, where Shift+click starts from.
    anchor: Option<u64>,
    /// The saved selection these came from, which saving can change ([`opened`] has it as it is
    /// now).
    pub opened: Option<u32>,
    /// The save on its way, until the ticks change: what is ticked is what it saves.
    pub(crate) saving: Option<u64>,
    /// The name was asked for, and nothing has had the keyboard since that dialog went: it goes
    /// back to the bar, or, once they are saved, where [`close`] puts it.
    asked: bool,
    /// What had the keyboard when it started.
    from: Option<Id>,
    /// The conversation goes to another place as it starts: the column is there at once, so that
    /// place is found in a conversation that has its width already.
    at_once: bool,
}

/// The column of checkboxes, as it is drawn this frame.
pub(crate) struct Column {
    /// How far in it is, from 0 to 1.
    pub open: f32,
    /// The numbers ticked, while messages are being selected; until the column is gone, the ones
    /// that were.
    pub ticked: Arc<HashSet<u64>>,
    /// Messages are being selected: the checkboxes can be pressed.
    pub on: bool,
}

impl Column {
    /// The room between the checkboxes and the messages.
    pub const GAP: f32 = theme::space::SM;
    /// The room it takes once it is in.
    pub const WIDTH: f32 = ControlSize::Small.height() + Self::GAP;

    /// The room it takes now.
    pub fn width(&self) -> f32 {
        Self::WIDTH * self.open
    }

    /// It is on its way in or out.
    pub fn moving(&self) -> bool {
        self.open > 0.0 && self.open < 1.0
    }
}

fn column_id(root: &Path) -> Id {
    Id::unique(("selecting-column", root))
}

/// The column beside the conversation of `root`, sliding in while messages are being selected and
/// out once they aren't (at once with Reduce motion). Asked on every frame that draws it.
pub(crate) fn column(app: &mut CraftApp, ctx: &egui::Context, root: &Path) -> Column {
    let selecting = app.selecting.as_ref().filter(|s| s.root == root);
    let on = selecting.is_some();
    if selecting.is_some_and(|s| s.at_once) {
        motion::put(ctx, column_id(root), true);
    }
    let open = motion::ease(ctx, column_id(root), on, Motion::Pane);
    if let Some(s) = selecting {
        if *app.was_ticked != s.ticked {
            app.was_ticked = Arc::new(s.ticked.clone());
        }
    } else if open <= 0.0 && !app.was_ticked.is_empty() {
        app.was_ticked = Arc::default();
    }
    Column { open, ticked: app.was_ticked.clone(), on }
}

/// How much of the first message names a new selection.
const NAME_CHARS: usize = 40;

/// Whether messages are being selected.
pub fn on(app: &CraftApp) -> bool {
    app.selecting.is_some()
}

fn count_words(n: usize) -> String {
    trf("{n} selected", &[("n", &n.to_string())])
}

/// The saved selection being changed, as it is now: none when it was removed meanwhile.
fn opened(app: &mut CraftApp) -> Option<Selection> {
    let (root, id) = app.selecting.as_ref().and_then(|s| Some((s.root.clone(), s.opened?)))?;
    selections::find(app, &root, id)
}

fn begin(app: &mut CraftApp, ctx: &egui::Context, root: PathBuf, ticked: HashSet<u64>, opened: Option<u32>) {
    let said = trf("Selecting messages: {n} selected", &[("n", &ticked.len().to_string())]);
    let anchor = ticked.iter().copied().next().filter(|_| ticked.len() == 1);
    app.selecting = Some(Selecting { root, ticked, anchor, opened, from: ctx.memory(|m| m.focused()), ..Default::default() });
    crate::keys::say(app, said);
}

/// Stop selecting; what is ticked is forgotten.
fn stop(app: &mut CraftApp) {
    if app.selecting.take().is_some() {
        crate::keys::say(app, tr("Stopped selecting messages."));
    }
}

/// The message of `root`'s conversation the keyboard was last in, if it can be selected.
fn last_message(app: &CraftApp, root: &Path) -> Option<FeedId> {
    let id = app.outline.focused.as_ref().filter(|(r, _)| r == root).map(|(_, id)| id)?;
    message_actions::find(&app.state.feed, id).filter(|item| message_actions::is_kept(item, id)).map(|_| id.clone())
}

/// Put the keyboard on the message it was last in, or back on what had it, or, with `anywhere`, in
/// the prompt box. Not on the conversation as a whole, whose ring is a frame around the page.
fn give_back(app: &CraftApp, ctx: &egui::Context, s: &Selecting, anywhere: bool) {
    let message = last_message(app, &s.root).map(|id| message_actions::select_id(&s.root, &id));
    if let Some(to) = message.or(s.from) {
        ctx.memory_mut(|m| m.request_focus(to));
    } else if anywhere {
        crate::project::focus_prompt(ctx);
    }
}

/// Stop selecting, from Esc or Cancel: the keyboard goes to the message it was last in, or back to
/// what had it.
pub(crate) fn close(app: &mut CraftApp, ctx: &egui::Context) {
    if let Some(s) = app.selecting.clone() {
        // With nothing having had it (a pointer pressed Cancel), it isn't moved.
        let on_bar = ctx.memory(|m| m.focused()).is_some();
        give_back(app, ctx, &s, on_bar);
        stop(app);
    }
}

/// The save with this job is done. Saved, selecting is over and the keyboard goes where [`close`]
/// puts it, unless something took it meanwhile. Otherwise the messages stay ticked and can be
/// saved again.
pub(crate) fn save_done(app: &mut CraftApp, job: u64, saved: bool) {
    let Some(s) = app.selecting.as_mut().filter(|s| s.saving == Some(job)) else { return };
    if !saved {
        s.saving = None;
        return;
    }
    let Some(s) = app.selecting.take() else { return };
    if let Some(ctx) = app.jobs.repaint_ctx().filter(|ctx| s.asked && ctx.memory(|m| m.focused()).is_none()).cloned() {
        give_back(app, &ctx, &s, true);
    }
}

/// Stop selecting once its conversation isn't the page's. Called on every frame.
pub(crate) fn follow_page(app: &mut CraftApp, ctx: &egui::Context) {
    let shown = app.workspace.as_ref().filter(|_| app.state.screen == Screen::Project).map(|w| &w.root);
    if let Some(s) = app.selecting.as_ref().filter(|s| Some(&s.root) != shown) {
        // Out of sight, so gone at once: nothing slides when the project is opened again.
        motion::put(ctx, column_id(&s.root), false);
        stop(app);
    }
}

/// The conversation was read again: selecting stops when a message ticked isn't in it.
pub(crate) fn conversation_replaced(app: &mut CraftApp) {
    let Some(s) = &app.selecting else { return };
    if numbers(&app.state.feed, &s.ticked).len() != s.ticked.len() {
        stop(app);
    }
}

/// "Select messages": starts with the message the keyboard is in, if it is in one that can be
/// selected, and puts the keyboard on its checkbox; or stops.
pub(crate) fn toggle(app: &mut CraftApp, ctx: &egui::Context) {
    if on(app) {
        return stop(app);
    }
    let Some(root) = app.workspace.as_ref().map(|w| w.root.clone()) else { return };
    let first = last_message(app, &root);
    let to = first.as_ref().map_or_else(crate::keys::feed_id, |id| message_actions::select_id(&root, id));
    begin(app, ctx, root, first.and_then(|id| id.number()).into_iter().collect(), None);
    ctx.memory_mut(|m| m.request_focus(to));
}

/// Saved selection `id`'s messages ticked where they are in the conversation, the first in view, to
/// change them. Ticks that aren't saved aren't replaced: it says to save or cancel them first.
pub(crate) fn show_saved(app: &mut CraftApp, ctx: &egui::Context, ws: &Workspace, id: u32) {
    // Read again: what is changed, and saved over, is the selection as it is now.
    let Some((_, here, first)) = selections::in_conversation(app, ws, id) else { return };
    let here = here.into_iter().collect();
    if unsaved(app, &here) {
        return app.toast(tr("Save or cancel the messages you're selecting first."), true);
    }
    // They are ticked now, which has its own highlight.
    selections::forget_located(app);
    begin(app, ctx, ws.root.clone(), here, Some(id));
    if let Some(s) = &mut app.selecting {
        s.at_once = true;
    }
    crate::outline::go_to(app, &ws.root, first);
}

pub(crate) fn still_reading() -> String {
    tr("The conversation is still being read. Try again in a moment.")
}

/// Whether ticking `next` instead would lose what is ticked: some messages, not the same ones and
/// not those of the saved selection they came from.
fn unsaved(app: &mut CraftApp, next: &HashSet<u64>) -> bool {
    let Some(ticked) = app.selecting.as_ref().map(|s| s.ticked.clone()).filter(|t| !t.is_empty() && t != next) else { return false };
    let saved = opened(app).map(|s| numbers(&app.state.feed, &s.messages.into_iter().collect()));
    saved.is_none_or(|saved| saved.into_iter().collect::<HashSet<_>>() != ticked)
}

/// A message's Select button or checkbox was pressed, in `items`, the conversation being drawn.
/// With `range`, every message from the last one pressed to this one is ticked.
pub(crate) fn pressed(app: &mut CraftApp, ctx: &egui::Context, ws: &Workspace, items: &Feed, id: &FeedId, range: bool) {
    let Some(n) = id.number() else { return };
    let Some(s) = app.selecting.as_mut().filter(|s| s.root == ws.root) else {
        return begin(app, ctx, ws.root.clone(), HashSet::from([n]), None);
    };
    let mut ticked = s.ticked.clone();
    match s.anchor.filter(|_| range) {
        Some(from) => {
            let order: Vec<u64> = items.entries().filter(|e| message_actions::is_kept(e.item, &e.id)).filter_map(|e| e.id.number()).collect();
            let at = |n: u64| order.iter().position(|x| *x == n);
            let (Some(a), Some(b)) = (at(from), at(n)) else { return };
            ticked.extend(order.get(a.min(b)..=a.max(b)).unwrap_or_default());
        }
        None => {
            if !ticked.remove(&n) {
                ticked.insert(n);
            }
        }
    }
    if ticked.len() > MAX_MESSAGES {
        let most = trf("A selection holds at most {n} messages, so these weren't added.", &[("n", &MAX_MESSAGES.to_string())]);
        return app.toast(most, true);
    }
    s.anchor = Some(n);
    s.saving = None;
    let said = count_words(ticked.len());
    s.ticked = ticked;
    crate::keys::say(app, said);
}

/// The numbers of `wanted` that are messages of `feed`, in its order.
pub(crate) fn numbers(feed: &Feed, wanted: &HashSet<u64>) -> Vec<u64> {
    feed.entries().filter(|e| message_actions::is_kept(e.item, &e.id)).filter_map(|e| e.id.number()).filter(|n| wanted.contains(n)).collect()
}

/// The numbers ticked, in the conversation's order; when there are none, says how to select some,
/// or that the conversation they are in is still being read.
fn chosen(app: &mut CraftApp) -> Option<Vec<u64>> {
    let ticked = app.selecting.as_ref().map(|s| numbers(&app.state.feed, &s.ticked)).unwrap_or_default();
    if ticked.is_empty() {
        let reading = app.selecting.as_ref().is_some_and(|s| !s.ticked.is_empty() && crate::project::reading_conversation(app, &s.root));
        let how = tr("Select messages first: point at one and press Select this message, or use the command Select messages.");
        app.toast(if reading { still_reading() } else { how }, true);
        return None;
    }
    Some(ticked)
}

/// "Copy the selected messages": each under who said it, in the conversation's order.
pub(crate) fn copy(app: &mut CraftApp, ctx: &egui::Context) {
    let (Some(ticked), Some(ws)) = (chosen(app), app.workspace.clone()) else { return };
    ctx.copy_text(selections::as_text(&app.state.feed, &ticked.iter().copied().collect(), &selections::builder_name(app, &ws)));
    app.toast(trf("{what} copied.", &[("what", &selections::messages_words(ticked.len()))]), false);
}

/// "Open the selection in its own window".
pub(crate) fn open_window(app: &mut CraftApp, ctx: &egui::Context) {
    if let Some(ticked) = chosen(app) {
        crate::message_window::open_messages(app, ctx, ticked);
    }
}

/// "Save the selected messages…": asks for a name, offering the first message's first words, or
/// the name of the saved selection these came from. One save at a time.
pub(crate) fn ask_name(app: &mut CraftApp) {
    if app.selecting.as_ref().is_some_and(|s| s.saving.is_some()) {
        return app.toast(tr("The selected messages are already being saved."), false);
    }
    let Some(ticked) = chosen(app) else { return };
    let words = app.state.feed.entries().find(|e| e.id.number() == ticked.first().copied()).and_then(|e| message_actions::words(e.item));
    let first = words.map(|w| first_words(&w)).filter(|w| !w.is_empty()).unwrap_or_else(|| tr("Selection"));
    let name = opened(app).map_or(first, |s| s.name);
    let Some(s) = app.selecting.as_mut() else { return };
    s.asked = true;
    app.state.rename_input = name;
    app.state.modal = Some(Modal::SelectionSave);
}

/// The first words of a message, whole ones, on one line.
fn first_words(text: &str) -> String {
    let line: String = stars::plain(text, NAME_CHARS + 1).split(|c: char| c.is_whitespace() || c.is_control()).collect::<Vec<_>>().join(" ");
    let line = line.trim();
    if line.chars().count() <= NAME_CHARS {
        return line.to_string();
    }
    let cut: String = line.chars().take(NAME_CHARS).collect();
    // A script without spaces is cut where the room ends.
    cut.rsplit_once(' ').map_or(cut.clone(), |(words, _)| words.to_string())
}

/// Asks for the selection's name and saves it: a new one, or, for messages that came from a saved
/// one, that one changed (or a new one beside it).
pub fn save_modal(app: &mut CraftApp, ui: &mut Ui, close: &mut bool) {
    let opened = opened(app).map(|s| s.id);
    let Some(s) = &app.selecting else {
        *close = true;
        return;
    };
    let root = s.root.clone();
    let messages = numbers(&app.state.feed, &s.ticked);
    ui.label(theme::heading(tr("Save selection"), theme::SECTION));
    ui.label(RichText::new(selections::messages_words(messages.len())).color(Tokens::get(ui.ctx()).text_dim));
    ui.add_space(theme::space::SM);
    let (name, enter) = selections::name_field(app, ui);
    let ok = name.is_some();
    ui.add_space(theme::space::MD);
    let (mut save, mut add) = (enter, false);
    ui.horizontal_wrapped(|ui| {
        save |= widgets::primary_icon(ui, None, if opened.is_some() { "Update" } else { "Save" }, ok).clicked();
        if opened.is_some() {
            add = ui.add(widgets::Button::new(ButtonKind::Secondary, "Save as new").enabled(ok)).clicked();
        }
        *close |= widgets::secondary(ui, None, "Cancel").clicked();
    });
    if let Some(name) = name.filter(|_| save || add) {
        let job = app.save_selection(root, opened.filter(|_| !add), name, messages);
        if let Some(s) = app.selecting.as_mut() {
            s.saving = Some(job);
        }
        // Whatever has the keyboard from here on is what the person moved it to.
        ui.memory_mut(|m| {
            if let Some(id) = m.focused() {
                m.surrender_focus(id);
            }
        });
        *close = true;
    }
}

/// One of the bar's buttons.
struct Tool {
    kind: ButtonKind,
    icon: Meaning,
    label: &'static str,
    /// Its whole name, when only its icon is shown.
    tip: &'static str,
    run: fn(&mut CraftApp, &egui::Context),
    /// It works with nothing ticked too.
    always: bool,
}

const TOOLS: [Tool; 4] = [
    Tool { kind: ButtonKind::Primary, icon: Meaning::Saved, label: "Save selection…", tip: "Save selection…", run: |app, _| ask_name(app), always: false },
    Tool { kind: ButtonKind::Secondary, icon: Meaning::Copy, label: "Copy", tip: "Copy the selected messages", run: copy, always: false },
    Tool {
        kind: ButtonKind::Secondary,
        icon: Meaning::OwnWindow,
        label: "Open in its own window",
        tip: "Open in its own window",
        run: open_window,
        always: false,
    },
    Tool { kind: ButtonKind::Ghost, icon: Meaning::Close, label: "Cancel", tip: "Cancel", run: close, always: true },
];

/// The order the buttons give up their words in when the bar is too narrow.
const SHORTEN: [usize; 4] = [2, 1, 3, 0];

/// The bar while messages are being selected: how many, the saved selection they came from, and
/// what to do with them. In a narrow window its buttons keep only their icons, one after another.
pub(crate) fn bar(app: &mut CraftApp, ui: &mut Ui, size: ControlSize) {
    let opened = opened(app);
    let free = ui.memory(|m| m.focused()).is_none();
    let Some(s) = app.selecting.as_mut() else { return };
    let n = s.ticked.len();
    let can_save = s.saving.is_none();
    // Once the dialog is gone; while it saves, the button can't take the keyboard yet.
    let back = s.asked && app.state.modal.is_none() && can_save;
    if app.state.modal.is_none() {
        s.asked &= !can_save && free;
    }
    let t = Tokens::get(ui.ctx());
    ui.spacing_mut().item_spacing.x = theme::space::SM;
    let gap = theme::space::SM;
    let count = widgets::label_galley(ui, &count_words(n), size.text(), t.text).size().x;
    let button = |tool: &Tool| widgets::Button::new(tool.kind, tool.label).icon(Some(tool.icon.icon())).size(size);
    let words: Vec<f32> = TOOLS.iter().map(|tool| button(tool).width(ui)).collect();
    let short = |given_up: usize, i: usize| SHORTEN.iter().take(given_up).any(|x| *x == i);
    let width = |given_up: usize| words.iter().enumerate().map(|(i, w)| if short(given_up, i) { size.height() } else { *w } + gap).sum::<f32>();
    let head = theme::icon::MD + gap + count + gap;
    let given_up = (0..=TOOLS.len()).find(|g| head + width(*g) <= ui.available_width()).unwrap_or(TOOLS.len());
    let mut run = None;
    ui.horizontal(|ui| {
        ui.set_min_height(size.height());
        icons::show(ui, Meaning::Select.icon(), theme::icon::MD, t.accent_ink);
        ui.add(egui::Label::new(RichText::new(count_words(n)).font(theme::medium(size.text())).color(t.text)).extend().selectable(false));
        let room = (ui.available_width() - width(given_up) + gap).max(0.0);
        // The name only where a few letters of it fit.
        if let Some(Selection { name, .. }) = opened.filter(|_| room > ControlSize::Hero.height()) {
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            ui.allocate_ui_with_layout(egui::vec2(room - gap, size.height()), layout, |ui| {
                ui.set_min_width(room - gap);
                let words = trf("from {name}", &[("name", &name)]);
                ui.add(crate::tooltip::CutLabel::new(RichText::new(words).size(theme::SMALL).color(t.text_dim)).selectable(false));
            });
        } else {
            // No gap follows a bare space, as one does the name.
            ui.add_space(room);
        }
        for (i, tool) in TOOLS.iter().enumerate() {
            let enabled = tool.always || (n > 0 && (i > 0 || can_save));
            let resp = if short(given_up, i) {
                ui.add_enabled_ui(enabled, |ui| icons::button_box(ui, tool.icon.icon(), size.height(), false, tool.tip)).inner
            } else {
                ui.add(button(tool).enabled(enabled))
            };
            if i == 0 && back && enabled {
                resp.request_focus();
            }
            if resp.clicked() {
                run = Some(tool.run);
            }
        }
    });
    if let Some(run) = run {
        run(app, ui.ctx());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The command can't start a second save of the same messages while the first is on its way.
    #[test]
    fn a_save_on_its_way_is_not_started_again() {
        let (_d, ws, n) = crate::message_window::tests::project();
        let mut app = crate::message_window::tests::opened(&ws);
        app.selecting = Some(Selecting { root: ws.root.clone(), ticked: n.into_iter().collect(), saving: Some(1), ..Default::default() });
        ask_name(&mut app);
        assert!(app.state.modal.is_none() && !app.state.toasts.is_empty(), "no second dialog, and it says why");
        app.selecting.as_mut().unwrap().saving = None;
        ask_name(&mut app);
        assert_eq!(app.state.modal, Some(Modal::SelectionSave));
    }

    /// A selection shown while the project's conversation is still being read isn't said to have
    /// lost its messages.
    #[test]
    fn showing_a_selection_before_the_conversation_is_read_says_to_wait() {
        let (_d, ws, n) = crate::message_window::tests::project();
        let saved = craft_anything_engine::workspace::selections::save(&ws, "Kept", &n, Default::default()).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(ws.clone());
        assert!(crate::project::reading_conversation(&app, &ws.root));
        show_saved(&mut app, &egui::Context::default(), &ws, saved.id);
        assert!(app.selecting.is_none());
        assert_eq!(app.state.toasts.last().map(|(t, _)| t.clone()), Some(still_reading()));
    }

    /// A new selection's name is whole words of its first message, on one line, short enough to
    /// save, also where words aren't parted by spaces.
    #[test]
    fn a_name_is_the_first_whole_words_and_can_be_saved() {
        let long = "Make the search box remember what was typed when the window closes";
        let name = first_words(long);
        assert!(long.starts_with(&name) && long[name.len()..].starts_with(' '), "whole words: {name}");
        assert_eq!(first_words("Add **tags**\n\n- and\ta search"), "Add tags and a search");
        for text in ["", "   \n", "\u{1F600}", &"検索".repeat(200), &format!("a\u{7}b {}", "x".repeat(500))] {
            let name = first_words(text);
            assert!(name.chars().count() <= NAME_CHARS && !name.chars().any(char::is_control), "{name:?}");
        }
    }
}
