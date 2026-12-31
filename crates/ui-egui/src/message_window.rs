//! Messages of a project's conversation in a window of their own (R2.14), so they stay in view while
//! the conversation goes on: one message, with Copy, Show in the conversation and Star, or several, selected
//! (`crate::selecting`) or saved as a selection (`crate::selections`), in the conversation's order
//! with a line where others were left out between two, laid out as it lays them out
//! (`feed_view::message`). Several windows can be open; opening the
//! same thing again brings its window to the front.
//!
//! A window keeps no copy of the words: it shows the messages from the open project's conversation
//! each time it is drawn, and says so when that project isn't open or messages are gone; a saved
//! selection's window follows its changes. It is closed with its own close button or Esc. Where the
//! system has no windows for it, it is drawn inside the app's, as a build's activity is
//! (`crate::activity_box`).
//!
//! Showing a message in the conversation brings the app's window to the front and leaves this one
//! open. One drawn inside the app's closes instead: it lies over the conversation.

use crate::feed_layout::{Keyboard, Keys};
use crate::i18n::{tr, trf};
use crate::state::{Feed, FeedItem, Screen};
use crate::theme::{self, ControlSize, Tokens};
use crate::widgets::NamedScroll as _;
use crate::{CraftApp, feed_view, icons, message_actions, outline, project, selections, stars};
use craft_anything_ai::rebuild::feed::FeedId;
use craft_anything_engine::workspace::Workspace;
use craft_anything_engine::workspace::selections::Selection;
use egui::{Id, Key, Modifiers, Rect, RichText, Sense, Ui, Vec2, ViewportCommand, vec2};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

const SIZE: Vec2 = vec2(560.0, 420.0);
const SMALLEST: Vec2 = vec2(280.0, 160.0);
/// What stays in view of the app's window around one drawn inside it, its title included.
const AROUND: Vec2 = vec2(48.0, 96.0);

/// What a window shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Of {
    /// One message, by its id in the conversation.
    Message(FeedId),
    /// The saved selection with this id, as it is now.
    Saved(u32),
    /// Messages selected and not saved, by their numbers.
    Messages(Vec<u64>),
}

/// One or more messages with a window of their own.
#[derive(Clone, Debug)]
pub struct MessageWindow {
    /// Their project's folder, and which they are.
    pub root: PathBuf,
    pub of: Of,
    /// Their project's name, and the window's title (who said it, or the selection's name, and
    /// that name), as last known: they are needed also while the project isn't open.
    project: String,
    title: String,
    /// To be brought to the front, and given the keyboard, when it is next drawn.
    front: bool,
    /// It is drawn inside the app's window.
    embedded: bool,
    /// What had the keyboard when it was opened, which gets it back from one inside the app's.
    from: Option<Id>,
    /// How tall each message was last drawn, at that width and length, to pass over the ones out
    /// of view.
    heights: HashMap<u64, ([u32; 2], usize, f32)>,
    /// The message the keyboard is in, and where it was.
    keyboard_in: Option<u64>,
    keyboard: Keyboard,
}

impl MessageWindow {
    fn part(&self, part: &str) -> Id {
        Id::unique(("message-window", &self.root, &self.of, part))
    }

    /// The keyboard goes back to what had it, from a window inside the app's. The system moves it
    /// from a real one.
    fn give_back(&self, ctx: &egui::Context) {
        if let Some(from) = self.from.filter(|_| self.embedded) {
            ctx.memory_mut(|m| m.request_focus(from));
        }
    }
}

/// Open the open project's message `id` in its own window, or bring its window to the front.
pub fn open(app: &mut CraftApp, ctx: &egui::Context, id: &FeedId) {
    let Some(ws) = app.workspace.clone() else { return };
    if !message_actions::find(&app.state.feed, id).is_some_and(|item| message_actions::is_kept(item, id)) {
        return app.toast(tr("This message isn't saved yet, so it can't have its own window. Try again once the build has saved it."), true);
    }
    open_from(app, ctx, &ws, id);
}

/// [`open`] for a saved message of `ws`'s conversation, while the feed that draws it has the
/// conversation.
pub(crate) fn open_from(app: &mut CraftApp, ctx: &egui::Context, ws: &Workspace, id: &FeedId) {
    show(app, ctx, ws, Of::Message(id.clone()));
}

/// Open the open project's saved selection `id` in its own window.
pub(crate) fn open_saved(app: &mut CraftApp, ctx: &egui::Context, id: u32) {
    if let Some(ws) = app.workspace.clone() {
        show(app, ctx, &ws, Of::Saved(id));
    }
}

/// Open these messages of the open project, by number and in order, together in one window.
pub(crate) fn open_messages(app: &mut CraftApp, ctx: &egui::Context, messages: Vec<u64>) {
    if let Some(ws) = app.workspace.clone() {
        show(app, ctx, &ws, Of::Messages(messages));
    }
}

fn show(app: &mut CraftApp, ctx: &egui::Context, ws: &Workspace, of: Of) {
    // Named from the start, also when there is nothing to show in it yet.
    let name = match &of {
        Of::Message(_) => None,
        Of::Saved(id) => Some(selections::find(app, &ws.root, *id).map_or_else(|| tr("Selected messages"), |s| s.name)),
        Of::Messages(_) => Some(tr("Selected messages")),
    };
    // Last is on top, and the first that Esc closes.
    let window = match app.message_windows.iter().position(|w| w.root == ws.root && w.of == of) {
        Some(i) => MessageWindow { front: true, ..app.message_windows.remove(i) },
        None => MessageWindow {
            root: ws.root.clone(),
            of,
            project: ws.manifest.name.clone(),
            title: name.map_or_else(|| ws.manifest.name.clone(), |name| titled(&name, &ws.manifest.name)),
            front: true,
            embedded: ctx.embed_viewports(),
            from: ctx.memory(|m| m.focused()),
            heights: HashMap::new(),
            keyboard_in: None,
            keyboard: Keyboard::default(),
        },
    };
    app.message_windows.push(window);
}

/// A window's title: whose words, or the selection's name, and the project's.
fn titled(name: &str, project: &str) -> String {
    format!("{name} · {project}")
}

/// Close the top message window drawn inside the app's own, for Esc there. False when there is
/// none; a real window has its own Esc.
pub(crate) fn close_top(app: &mut CraftApp, ctx: &egui::Context) -> bool {
    let Some(i) = app.message_windows.iter().rposition(|w| w.embedded) else { return false };
    app.message_windows.remove(i).give_back(ctx);
    true
}

/// A message a window shows this frame.
struct Said<'a> {
    id: FeedId,
    item: &'a FeedItem,
    words: Cow<'a, str>,
    who: feed_view::Mark,
    at_ms: Option<u64>,
    /// How many messages were left out between it and the one before it.
    skipped: usize,
}

fn said<'a>(id: FeedId, item: &'a FeedItem, at_ms: Option<u64>, skipped: usize, builder: &str, t: &Tokens) -> Option<Said<'a>> {
    let words = message_actions::words(item)?;
    let who = feed_view::mark(feed_view::speaker_of(item, builder)?, t);
    Some(Said { id, item, words, who, at_ms, skipped })
}

/// What a window shows this frame.
enum Shown<'a> {
    /// One message, and whether it is starred.
    One(Said<'a>, bool),
    /// A selection's name and messages, and how many of them are gone.
    Many(String, Vec<Said<'a>>, usize),
    /// Nothing, and why.
    Nothing(String),
}

impl Shown<'_> {
    /// How many buttons its head has that can be pressed, Close aside.
    fn buttons(&self) -> usize {
        match self {
            Shown::One(..) => 3,
            Shown::Many(_, said, _) => usize::from(!said.is_empty()),
            Shown::Nothing(_) => 0,
        }
    }
}

/// What was pressed in a window this frame.
#[derive(Default)]
struct Pressed {
    close: bool,
    star: Option<bool>,
    /// Go to this message in the conversation.
    go_to: Option<FeedId>,
}

/// The messages of `feed` whose numbers are `wanted`, as a window shows them.
fn many<'a>(feed: &'a Feed, wanted: &[u64], name: String, builder: &str, t: &Tokens) -> Shown<'a> {
    let wanted: HashSet<u64> = wanted.iter().copied().collect();
    let here: Vec<Said<'a>> = craft_anything_engine::workspace::selections::parts(feed, &wanted)
        .into_iter()
        .filter_map(|p| said(p.entry.id, p.entry.item, p.entry.at_ms, p.skipped, builder, t))
        .collect();
    let gone = wanted.len() - here.len();
    Shown::Many(name, here, gone)
}

/// Draw every message's window that is open.
pub fn windows(app: &mut CraftApp, ctx: &egui::Context) {
    if app.message_windows.is_empty() {
        return;
    }
    let mut open = std::mem::take(&mut app.message_windows);
    let project = app.workspace.clone();
    let builder = project.as_ref().map(|ws| selections::builder_name(app, ws)).unwrap_or_default();
    let ours = |w: &MessageWindow| project.as_ref().is_some_and(|ws| ws.root == w.root);
    let (mut starred, mut saved) = (Arc::default(), Ok(Arc::default()));
    if let Some(ws) = project.as_ref().filter(|_| open.iter().any(ours)) {
        starred = stars::of(app, &ws.root);
        saved = selections::of(app, &ws.root);
    }
    let t = Tokens::get(ctx);
    let (mut changes, mut go_to) = (Vec::new(), None);
    open.retain_mut(|w| {
        let shown = match project.as_ref().filter(|ws| ws.root == w.root) {
            Some(ws) => {
                w.project.clone_from(&ws.manifest.name);
                content(app, w, &starred, &saved, &builder, &t)
            }
            None => Shown::Nothing(match w.of {
                Of::Message(_) => trf("{project} isn't open. Open it to see this message here again.", &[("project", &w.project)]),
                _ => trf("{project} isn't open. Open it to see these messages here again.", &[("project", &w.project)]),
            }),
        };
        match &shown {
            Shown::One(m, _) => w.title = titled(&m.who.name, &w.project),
            Shown::Many(name, ..) => w.title = titled(name, &w.project),
            Shown::Nothing(_) => {}
        }
        let pressed = window(app, ctx, w, &shown);
        if let (Of::Message(id), Some(star)) = (&w.of, pressed.star) {
            changes.push((id.clone(), star));
        }
        if let Some(id) = pressed.go_to {
            go_to = Some((w.root.clone(), id, w.embedded));
            // The keyboard goes to the message, not back.
            return !w.embedded;
        }
        if pressed.close {
            w.give_back(ctx);
        }
        !pressed.close
    });
    app.message_windows = open;
    for (id, star) in changes {
        app.set_star(&id, star);
    }
    if let Some((root, id, embedded)) = go_to {
        app.state.screen = Screen::Project;
        outline::go_to(app, &root, id);
        if !embedded {
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, ViewportCommand::Focus);
        }
        ctx.request_repaint_of(egui::ViewportId::ROOT);
    }
}

/// What the window `w` of the open project shows.
fn content<'a>(
    app: &'a CraftApp,
    w: &MessageWindow,
    starred: &HashSet<u64>,
    saved: &Result<Arc<Vec<Selection>>, String>,
    builder: &str,
    t: &Tokens,
) -> Shown<'a> {
    let feed = &app.state.feed;
    // While the conversation is read again, the one read before is still here: only what isn't in it
    // waits. A window emptied meanwhile would lose its place.
    let reading = crate::project::reading_conversation(app, &w.root);
    let shown = match &w.of {
        Of::Message(id) => {
            let message = feed.position(id).and_then(|i| said(id.clone(), feed.get(i)?, feed.at_ms(i), 0, builder, t));
            match message {
                Some(m) => Shown::One(m, id.number().is_some_and(|n| starred.contains(&n))),
                None if reading => Shown::Nothing(tr("Reading the conversation")),
                None => Shown::Nothing(tr("This message is no longer in the conversation.")),
            }
        }
        Of::Messages(numbers) => many(feed, numbers, tr("Selected messages"), builder, t),
        Of::Saved(id) => match saved {
            Ok(list) => match list.iter().find(|s| s.id == *id) {
                Some(s) => many(feed, &s.messages, s.name.clone(), builder, t),
                None => Shown::Nothing(tr("This selection was removed.")),
            },
            Err(why) => Shown::Nothing(format!("{} {why}", tr("Selections couldn't be read:"))),
        },
    };
    match shown {
        Shown::Many(_, said, gone) if reading && said.is_empty() && gone > 0 => Shown::Nothing(tr("Reading the conversation")),
        shown => shown,
    }
}

fn window(app: &CraftApp, ctx: &egui::Context, w: &mut MessageWindow, shown: &Shown<'_>) -> Pressed {
    let mut size = SIZE;
    if w.embedded {
        size = size.min((ctx.content_rect().size() - AROUND).max(SMALLEST));
    }
    let view = egui::ViewportBuilder::default().with_title(&w.title).with_inner_size(size).with_min_inner_size(SMALLEST);
    ctx.show_viewport_immediate(egui::ViewportId::from_hash_of(w.part("window")), view, |ui, class| {
        w.embedded = class == egui::ViewportClass::EmbeddedWindow;
        let mut pressed = Pressed::default();
        let front = std::mem::take(&mut w.front);
        if !w.embedded {
            pressed.close = ui.input(|i| i.viewport().close_requested()) || ui.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape));
            if front {
                ui.ctx().send_viewport_cmd(ViewportCommand::Minimized(false));
                ui.ctx().send_viewport_cmd(ViewportCommand::Focus);
            }
        } else if front {
            ui.ctx().move_to_top(ui.layer_id());
            // The first of its buttons there will be.
            let first = w.part(if shown.buttons() > 0 { "copy the words" } else { "close" });
            ui.memory_mut(|m| m.request_focus(first));
        }
        let t = Tokens::get(ui.ctx());
        // Inside the app's window the frame and the title are egui's.
        let frame = if w.embedded { egui::Frame::new() } else { egui::Frame::new().fill(t.canvas).inner_margin(theme::pad::PANEL) };
        frame.show(ui, |ui| {
            head(ui, w, shown, &mut pressed);
            ui.add_space(theme::space::SM);
            let name = tr(if matches!(shown, Shown::Many(..)) { "Messages" } else { "Message" });
            egui::ScrollArea::vertical().named(name).id_salt("message").auto_shrink([false, false]).show(ui, |ui| match shown {
                // What can be done with it is in the window's head, in view however long it is.
                Shown::One(m, _) => message(ui, w.part("words"), m, 0, app.beginner(), |_, _| {}),
                Shown::Many(_, said, gone) => list(ui, w, said, *gone, app.beginner(), &mut pressed),
                Shown::Nothing(why) => {
                    ui.add(egui::Label::new(RichText::new(why).color(t.text_dim)).wrap());
                }
            });
        });
        pressed
    })
}

/// The room between the buttons beside a message, as between the actions of one in the conversation.
const GAP: f32 = theme::space::XXS;

/// A message as the conversation shows it (the person's in a bubble on the right, the builder's on
/// the page), whole, under who said it and when. `draw` is given where each of its `buttons` small
/// buttons goes.
fn message(ui: &mut Ui, id: Id, m: &Said<'_>, buttons: usize, glossary: bool, draw: impl FnOnce(&mut Ui, &[Rect])) {
    let side = ControlSize::Small.height();
    let when = m.at_ms.map(crate::make::ago);
    let look = feed_view::Look {
        id,
        builder: &m.who.name,
        named: true,
        when: when.as_deref(),
        actions: (buttons as f32 * (side + GAP) - GAP).max(0.0),
        beside: message_actions::beside(ui.available_width()),
        whole: true,
        glossary,
        page: Tokens::get(ui.ctx()).canvas,
    };
    feed_view::message(ui, m.item, &look, |ui, around| {
        let places: Vec<Rect> = (0..buttons).map(|i| Rect::from_min_size(around.at + vec2(i as f32 * (side + GAP), 0.0), Vec2::splat(side))).collect();
        draw(ui, &places);
    });
}

/// A row `buttons` small buttons wide at its end, with what `lead` draws before them. Returns
/// where the buttons go.
fn row_with_buttons(ui: &mut Ui, buttons: usize, lead: impl FnOnce(&mut Ui, f32)) -> Vec<Rect> {
    let side = ControlSize::Small.height();
    ui.horizontal(|ui| {
        ui.set_min_height(side);
        ui.spacing_mut().item_spacing.x = theme::space::XS;
        let room = buttons as f32 * (side + theme::space::XS);
        lead(ui, (ui.available_width() - room).max(1.0));
        ui.add_space((ui.available_width() - room).max(0.0));
        (0..buttons).map(|_| ui.allocate_exact_size(Vec2::splat(side), Sense::hover()).0).collect()
    })
    .inner
}

/// A selection's name and how many messages it has, and at the other end Copy, for one message Show
/// in the conversation and Star, and, inside the app's window, Close. Show stays, off with the
/// reason, while its one message can't be shown.
fn head(ui: &mut Ui, w: &MessageWindow, shown: &Shown<'_>, pressed: &mut Pressed) {
    let t = Tokens::get(ui.ctx());
    let off = match shown {
        Shown::Nothing(why) if matches!(w.of, Of::Message(_)) => Some(why.as_str()),
        _ => None,
    };
    let buttons = shown.buttons() + usize::from(off.is_some());
    let places = row_with_buttons(ui, buttons + usize::from(w.embedded), |ui, most| match shown {
        Shown::Many(name, said, _) => {
            let mut job = egui::text::LayoutJob::default();
            job.append(name, 0.0, egui::TextFormat { font_id: theme::semibold(theme::BODY), color: t.text, ..Default::default() });
            let font_id = egui::FontId::proportional(theme::CAPTION);
            job.append(&selections::messages_words(said.len()), theme::space::SM, egui::TextFormat { font_id, color: t.text_dim, ..Default::default() });
            job.wrap = egui::text::TextWrapping::truncate_at_width(most);
            let name = ui.fonts_mut(|f| f.layout_job(job));
            ui.add(egui::Label::new(name).selectable(false));
        }
        // Who said the one message is over it.
        Shown::One(..) | Shown::Nothing(_) => {}
    });
    let copy = w.part("copy the words");
    match (shown, places.as_slice()) {
        (Shown::Nothing(_), [at, ..]) if off.is_some() => {
            outline::show_button(ui, *at, w.part("show"), off);
        }
        (Shown::One(m, starred), [at, show, star, ..]) => {
            if icons::button_at(ui, *at, copy, icons::Meaning::Copy.icon(), "Copy the message").clicked() {
                ui.ctx().copy_text(m.words.to_string());
            }
            if outline::show_button(ui, *show, w.part("show"), None) {
                pressed.go_to = Some(m.id.clone());
            }
            if stars::toggle(ui, *star, w.part("star"), *starred).clicked() {
                pressed.star = Some(!starred);
            }
        }
        (Shown::Many(_, said, _), [at, ..])
            if buttons > 0 && icons::button_at(ui, *at, copy, icons::Meaning::Copy.icon(), "Copy every message here").clicked() =>
        {
            let all: Vec<String> = said.iter().map(|m| format!("{}:\n{}", m.who.name, m.words)).collect();
            ui.ctx().copy_text(all.join("\n\n"));
        }
        _ => {}
    }
    if let Some(at) = places.get(buttons) {
        pressed.close |= icons::button_at(ui, *at, w.part("close"), icons::Meaning::Close.icon(), "Close this window").clicked();
    }
}

/// A selection's messages as the conversation shows them, each under who said it and when, with Copy
/// and Show in the conversation, and a line between two where messages were left out.
fn list(ui: &mut Ui, w: &mut MessageWindow, said: &[Said<'_>], gone: usize, glossary: bool, pressed: &mut Pressed) {
    let t = Tokens::get(ui.ctx());
    if gone > 0 {
        let why = if said.is_empty() {
            tr("Its messages are no longer in the conversation.")
        } else {
            trf("{n} no longer in the conversation", &[("n", &gone.to_string())])
        };
        ui.add(egui::Label::new(RichText::new(why).color(t.text_dim)).wrap());
        ui.add_space(theme::space::SM);
    }
    let width = ui.available_width();
    // Of the ones out of view, the one the keyboard is in is drawn; and when a key may move it, the
    // ones it can go to: the next on either side, the first and the last, and with an arrow key what
    // is near. Each has buttons it can go to.
    let keys = project::keyboard_moves(ui, width);
    let had = w.keyboard_in.and_then(|n| said.iter().position(|m| m.id.number() == Some(n)));
    let from = ui.memory(|m| m.focused()).and_then(|id| ui.ctx().read_response(id)).map(|on| on.rect.center().y);
    let needed = |i: usize, y: f32| {
        let beside = had.is_some_and(|had| had.abs_diff(i) <= 1);
        had == Some(i)
            || match keys {
                Some(Keys::Tab) => beside || i == 0 || i + 1 == said.len(),
                Some(Keys::Arrow { far }) => beside || (had.is_some() && from.is_some_and(|from| (y - from).abs() < far)),
                None => false,
            }
    };
    let view = ui.clip_rect();
    let list = project::tell_list(ui, w.part("messages"), said.len());
    let mut places = Vec::new();
    let key = [width, ui.ctx().pixels_per_point()].map(f32::to_bits);
    for (i, m) in said.iter().enumerate() {
        let Some(n) = m.id.number() else { continue };
        if m.skipped > 0 {
            left_out(ui, m.skipped);
        } else if i > 0 {
            ui.add_space(theme::space::MD);
        }
        // Out of view and drawn like this before: only its room.
        let known = w.heights.get(&n).filter(|(k, len, _)| *k == key && *len == m.words.len()).map(|(.., h)| vec2(width, *h));
        let room = |size: Vec2| Rect::from_min_size(ui.cursor().min, size);
        let away = |size: &Vec2| !ui.is_rect_visible(room(*size).expand2(vec2(0.0, project::BESIDE_VIEW))) && !needed(i, room(*size).center().y);
        if let Some(size) = known.filter(away) {
            ui.allocate_space(size);
            continue;
        }
        #[cfg(test)]
        DRAWN.with(|drawn| drawn.set(drawn.get() + 1));
        let mut node = None;
        let drawn = ui.scope_builder(project::message_ui(("message", n), list), |ui| {
            node = list.map(|_| project::tell_message(ui, Some(i + 1)));
            let id = w.part("message").with(n);
            message(ui, id, m, 2, glossary, |ui, places| {
                let [copy, show] = places else { return };
                if icons::button_at(ui, *copy, id.with("copy its words"), icons::Meaning::Copy.icon(), "Copy the message").clicked() {
                    ui.ctx().copy_text(m.words.to_string());
                }
                if outline::show_button(ui, *show, id.with("show"), None) {
                    pressed.go_to = Some(m.id.clone());
                }
            });
        });
        let rect = drawn.response.rect;
        if let Some(node) = node {
            project::tell_place(ui, node, rect);
        }
        w.heights.insert(n, (key, m.words.len(), rect.height()));
        places.push((n, rect));
    }
    let moved = w.keyboard.moved_to(ui, keys.is_some());
    let on = ui.memory(|m| m.focused()).and_then(|id| ui.ctx().read_response(id)).filter(|on| on.layer_id == ui.layer_id());
    w.keyboard_in = on.and_then(|on| places.iter().find(|(_, r)| r.y_range().contains(on.rect.center().y) && r.intersects(on.rect)).map(|(n, _)| *n));
    if ui.input(|i| i.smooth_scroll_delta().y != 0.0 || i.pointer.any_pressed()) {
        w.keyboard.leave();
    }
    let moved = moved.filter(|_| w.keyboard_in.is_some()).map(|on| on.id);
    w.keyboard.bring_into_view(ui, moved, view, false);
}

#[cfg(test)]
thread_local! {
    /// How many messages a selection's window laid out on this thread.
    static DRAWN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The mark where `n` messages were left out: their number, on a thin line across.
fn left_out(ui: &mut Ui, n: usize) {
    let t = Tokens::get(ui.ctx());
    let words = if n == 1 { tr("1 message not in this selection") } else { trf("{n} messages not in this selection", &[("n", &n.to_string())]) };
    ui.add_space(theme::space::SM);
    let galley = egui::WidgetText::from(RichText::new(&words).size(theme::CAPTION).color(t.text_dim));
    let galley = galley.into_galley(ui, Some(egui::TextWrapMode::Truncate), ui.available_width(), egui::TextStyle::Body);
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), galley.size().y), Sense::hover());
    let at = egui::Align2::CENTER_CENTER.align_size_within_rect(galley.size(), rect);
    let line = egui::Stroke::new(1.0, t.separator);
    for x in [rect.left()..=at.left() - theme::space::SM, at.right() + theme::space::SM..=rect.right()] {
        if x.start() < x.end() {
            ui.painter().hline(x, rect.center().y, line);
        }
    }
    ui.painter().galley(at.min, galley, t.text_dim);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &words));
    ui.add_space(theme::space::SM);
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::state::UserItem;
    use craft_anything_engine::workspace::{TargetRef, selections as saved_selections};

    /// A project with two messages in its saved conversation, and their numbers.
    pub(crate) fn project() -> (tempfile::TempDir, Workspace, Vec<u64>) {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let mut feed = craft_anything_engine::feed::load_for_write(&ws);
        feed.clear();
        feed.extend(["Make a notes app", "Add tags"].map(|t| FeedItem::User(UserItem::Text(t.into()))));
        craft_anything_engine::feed::save(&ws.root, &mut feed).unwrap();
        let n = craft_anything_engine::feed::load(&ws).entries().filter_map(|e| e.id.number()).collect();
        (d, ws, n)
    }

    /// The app with `ws` open and its conversation read.
    pub(crate) fn opened(ws: &Workspace) -> CraftApp {
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(ws.clone());
        let started = std::time::Instant::now();
        while crate::project::reading_conversation(&app, &ws.root) {
            assert!(started.elapsed().as_secs() < 10, "the conversation was read");
            app.take_finished_jobs();
            app.poll_run();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        app
    }

    /// What the last window opened shows now: how many messages, or why there are none.
    fn shown(app: &mut CraftApp, ws: &Workspace) -> Result<usize, String> {
        let saved = selections::of(app, &ws.root);
        let w = app.message_windows.last().unwrap();
        match content(app, w, &HashSet::new(), &saved, "The builder", &Tokens::get(&egui::Context::default())) {
            Shown::One(..) => Ok(1),
            Shown::Many(_, said, _) => Ok(said.len()),
            Shown::Nothing(why) => Err(why),
        }
    }

    /// A long selection's window lays out what is in view, also for a screen reader and when a key is
    /// pressed; the keys walk through every message, and a reader is told of each and of its place.
    #[test]
    fn a_long_selections_window_lays_out_what_is_in_view() {
        let n = 200;
        let t = Tokens::get(&egui::Context::default());
        let (_d, ws, _) = project();
        let mut feed = craft_anything_engine::feed::load_for_write(&ws);
        feed.clear();
        feed.extend((0..n).map(|i| FeedItem::User(UserItem::Text(format!("Request {i}")))));
        craft_anything_engine::feed::save(&ws.root, &mut feed).unwrap();
        let feed = craft_anything_engine::feed::load(&ws);
        let all: Vec<Said<'_>> = feed.entries().filter_map(|e| said(e.id, e.item, None, 0, "The builder", &t)).collect();
        assert_eq!(all.len(), n);
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        let mut w = MessageWindow {
            of: Of::Messages(Vec::new()),
            root: "project".into(),
            project: String::new(),
            title: String::new(),
            front: false,
            embedded: false,
            from: None,
            heights: HashMap::new(),
            keyboard_in: None,
            keyboard: Keyboard::default(),
        };
        let mut frame = |events: Vec<egui::Event>| {
            DRAWN.with(|n| n.set(0));
            let screen_rect = Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(400.0, 400.0)));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| {
                egui::ScrollArea::vertical().animated(false).show(ui, |ui| list(ui, &mut w, &all, 0, false, &mut Pressed::default()));
            });
            out.textures_delta.clear();
            let nodes = out.platform_output.accesskit_update.map(|u| u.nodes).unwrap_or_default();
            let told: Vec<_> = nodes.iter().filter_map(|(_, node)| node.position_in_set()).collect();
            (DRAWN.with(std::cell::Cell::get), told, w.keyboard_in)
        };
        frame(Vec::new());
        let (in_view, ..) = frame(Vec::new());
        assert!(in_view > 0 && in_view * 5 < n, "{in_view} of {n} drawn");
        ctx.enable_accesskit();
        frame(Vec::new());
        assert_eq!(frame(Vec::new()).0, in_view, "a reader lays out no more");
        let tab = egui::Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        let (mut at, mut told) = (Vec::new(), std::collections::BTreeSet::new());
        for _ in 0..n * 4 {
            let (drawn, now, _) = frame(vec![tab.clone()]);
            assert!(drawn * 5 < n, "{drawn} of {n} drawn when Tab is pressed");
            told.extend(now);
            let (.., on) = frame(Vec::new());
            if on.is_some() && at.last() != Some(&on) {
                at.push(on);
            }
            if at.len() == n {
                break;
            }
        }
        let every: Vec<_> = all.iter().map(|m| m.id.number()).collect();
        assert_eq!(at, every, "Tab goes to each message in turn");
        assert!(told.into_iter().eq(0..n), "a reader was told of each");
    }

    /// A selection's window keeps its messages, and so its place, while the same conversation is
    /// read again; opened before it was read at all, it says so and has its name already.
    #[test]
    fn a_selections_window_keeps_its_messages_while_the_conversation_is_read_again() {
        let (_d, ws, n) = project();
        let id = saved_selections::save(&ws, "Kept", &n, Default::default()).unwrap().id;
        let ctx = egui::Context::default();
        for of in [Of::Saved(id), Of::Messages(n.clone())] {
            let mut app = opened(&ws);
            show(&mut app, &ctx, &ws, of.clone());
            assert_eq!(shown(&mut app, &ws), Ok(n.len()));
            app.read_conversation(&ws);
            assert!(crate::project::reading_conversation(&app, &ws.root));
            assert_eq!(shown(&mut app, &ws), Ok(n.len()), "{of:?}: while it is read again");
            // One of its messages was gone before: the others still show.
            app.state.feed.remove(0);
            assert_eq!(shown(&mut app, &ws), Ok(n.len() - 1), "{of:?}");

            let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
            app.open_workspace(ws.clone());
            show(&mut app, &ctx, &ws, of.clone());
            assert_eq!(shown(&mut app, &ws), Err(tr("Reading the conversation")), "{of:?}");
            let name = if of == Of::Saved(id) { "Kept" } else { "Selected messages" };
            assert!(app.message_windows[0].title.contains(name), "{of:?}: {}", app.message_windows[0].title);
        }
    }
}
