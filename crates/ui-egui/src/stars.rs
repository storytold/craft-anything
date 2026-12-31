//! Starred messages (R2.14): a star on what the person or the builder said, to find it again under
//! the side panel's Saved tab ([`show`]) and with the outline's Starred filter
//! (`crate::outline`). The stars are the engine's (`workspace::stars`), kept in the project, so
//! they outlive the app and the CLI and MCP change the same ones (`project_star_add`,
//! `project_star_remove`, `project_stars_list`).
//!
//! Not the sidebar's pinned builds: a pin keeps a copy of a build to open; a star marks a message.
//! They have their own words and their own icon so the two are never confused.
//!
//! A message's star is one of its actions (`crate::message_actions`), and always shows on a starred
//! message, where it is the mark. "Star or unstar this message" acts on the message the keyboard
//! is in.

use crate::i18n::{tr, trf};
use crate::theme::{self, ControlSize, Tokens};
use crate::tooltip::{Hover as _, Tip};
use crate::{CraftApp, feed_view, icons, message_actions, widgets};
use craft_anything_ai::rebuild::feed::FeedId;
use craft_anything_engine::evidence::ToolError;
use craft_anything_engine::feed::{FeedEntry, FeedStamp};
use craft_anything_engine::tools::star_tools::{ADD_TOOL, REMOVE_TOOL};
use craft_anything_engine::workspace::Workspace;
use craft_anything_engine::workspace::stars;
use egui::{Id, Rect, Sense, Ui, Vec2, pos2, vec2};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The app's view of every project's stars.
#[derive(Default)]
pub struct Stars {
    /// Each project's starred item numbers as last read, with the changes on their way applied,
    /// or why they couldn't be read.
    read: HashMap<PathBuf, Result<Arc<HashSet<u64>>, String>>,
    /// What there is when they couldn't be read: one, as what is made from the stars is kept while
    /// they are the same.
    none: Arc<HashSet<u64>>,
    /// Where the starred messages are in the conversation as it was then ([`show`]).
    rows: Option<(FeedStamp, Arc<HashSet<u64>>, Vec<usize>)>,
    /// Changes on their way, by job: the project, the item, and whether it is being starred.
    jobs: HashMap<u64, (PathBuf, u64, bool)>,
}

impl Stars {
    /// Read `root`'s stars again when they are next shown.
    pub fn forget(&mut self, root: &Path) {
        self.read.remove(root);
    }

    /// [`Stars::forget`], for what another program may have changed. Not with a change on its way:
    /// it is shown already, and they are read again once it is done.
    pub(crate) fn read_again(&mut self, root: &Path) {
        if !self.jobs.values().any(|(r, ..)| r == root) {
            self.forget(root);
        }
    }
}

/// `root`'s starred item numbers: read when they aren't known (a small file, as the follow-ups and
/// the rounds are read), with a change on its way shown already. Stars whose message is gone are
/// kept here; whoever shows them looks for the message.
pub fn of(app: &mut CraftApp, root: &Path) -> Arc<HashSet<u64>> {
    let read = || {
        #[cfg(test)]
        crate::frame_time_tests::count(crate::frame_time_tests::Work::Read);
        stars::read(root).map(|s| Arc::new(s.iter().map(|s| s.id).collect())).map_err(|e| e.for_people())
    };
    match app.stars.read.entry(root.to_path_buf()).or_insert_with(read) {
        Ok(stars) => stars.clone(),
        Err(_) => app.stars.none.clone(),
    }
}

/// Why `root`'s stars couldn't be read, if they couldn't.
pub fn unreadable(app: &mut CraftApp, root: &Path) -> Option<String> {
    of(app, root);
    app.stars.read.get(root).and_then(|r| r.as_ref().err().cloned())
}

/// A message's star, at `rect`: on for a starred message, which it marks (an icon, the state
/// screen readers hear, and the accent: never colour alone).
pub fn toggle(ui: &mut Ui, rect: Rect, id: Id, starred: bool) -> egui::Response {
    toggle_sensing(ui, rect, id, Sense::click(), starred)
}

/// [`toggle`] that senses what it is told to, as [`icons::button_sensing`].
pub fn toggle_sensing(ui: &mut Ui, rect: Rect, id: Id, sense: Sense, starred: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let resp = ui.interact(rect, id, sense);
    let h = widgets::hover_t(ui, &resp);
    let fill = if starred { t.accent_soft } else { theme::mix(egui::Color32::TRANSPARENT, t.hover, h) };
    ui.painter().rect_filled(rect, t.radius_sm, fill);
    let tint = if starred { t.accent_ink } else { theme::mix(t.icon, t.text, h) };
    icons::paint(ui, rect, icons::Meaning::Star.icon(), theme::icon::SM, tint);
    widgets::focus_ring(ui, &resp, rect);
    // A toggle keeps one name; its state says whether it is on.
    let label = tr("Star");
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, starred, &label));
    let tip = if starred { tr("Unstar this message") } else { tr("Star this message") };
    resp.on_hover_cursor(egui::CursorIcon::PointingHand).tip(Tip::titled(tip).command(crate::palette::AppCommand::StarMessage))
}

/// "Star or unstar this message": on the message the keyboard is in, or says why it can't.
pub fn star_focused(app: &mut CraftApp) {
    let Some((root, id)) = message_actions::focused(app) else { return };
    let on = id.number().is_some_and(|n| of(app, &root).contains(&n));
    app.set_star(&id, !on);
}

/// How many lines of a message its row in the Saved tab shows.
const ROW_LINES: usize = 2;
/// More of a message than those lines hold in the widest panel: the rest isn't laid out.
const ROW_CHARS: usize = 400;
/// The most of a message its tooltip shows: a long one would run past the window. The row's name
/// has the whole of it, and its own window shows it.
const TIP_CHARS: usize = 600;

fn row_id(root: &Path, n: u64) -> Id {
    Id::unique(("starred-row", root, n))
}

/// What was pressed among the starred messages.
enum Pressed {
    GoTo(FeedId),
    Open(FeedId),
    Unstar(FeedId),
}

/// The starred messages in the side panel's Saved tab, in the conversation's order, each with who
/// said it, when, and its first lines. Choosing one goes to it in the conversation, as the
/// first of its three buttons does; the others open it in a window of its own and take its star off.
pub fn show(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    let t = Tokens::get(ui.ctx());
    let starred = of(app, &ws.root);
    if let Some(why) = unreadable(app, &ws.root) {
        let lead = tr("Stars couldn't be read:");
        crate::notice::Notice::warning(&format!("{lead} {why}")).show(ui);
        return;
    }
    let builder = app.resolve_builder(ws.manifest.builder.as_deref()).unwrap_or_else(|| tr("The builder"));
    let feed = &app.state.feed;
    if !app.stars.rows.as_ref().is_some_and(|(at, of, _)| *at == feed.stamp() && Arc::ptr_eq(of, &starred)) {
        #[cfg(test)]
        crate::frame_time_tests::count(crate::frame_time_tests::Work::Look);
        // A star whose message is gone isn't shown.
        let kept = |e: &FeedEntry<'_>| e.id.number().is_some_and(|n| starred.contains(&n)) && message_actions::is_kept(e.item, &e.id);
        let at = feed.entries().enumerate().filter(|(_, e)| kept(e)).map(|(i, _)| i).collect();
        app.stars.rows = Some((feed.stamp(), starred.clone(), at));
    }
    let entry = |i: &usize| Some(FeedEntry { id: feed.id(*i)?, at_ms: feed.at_ms(*i), item: feed.get(*i)? });
    let rows: Vec<_> = app.stars.rows.iter().flat_map(|(_, _, at)| at).filter_map(entry).collect();
    if rows.is_empty() {
        if !starred.is_empty() && crate::project::reading_conversation(app, &ws.root) {
            widgets::working_since(ui, "Reading the conversation", None, None, None);
            return;
        }
        ui.add(egui::Label::new(tr("No starred messages yet.")).wrap());
        ui.add_space(theme::space::XS);
        let keys = crate::commands::keys(ui.ctx(), crate::palette::AppCommand::StarMessage).unwrap_or_default();
        let how = trf(
            "Point at a message in the conversation and press its star, or move the keyboard to it and press {keys}. It is listed here, to find it again.",
            &[("keys", &keys)],
        );
        ui.add(egui::Label::new(egui::RichText::new(how).color(t.text_dim)).wrap());
        return;
    }
    let (mut pressed, mut focus) = (None, None);
    let list = ui.scope_builder(egui::UiBuilder::new().id_salt("starred-list"), |ui| {
        ui.spacing_mut().item_spacing.y = theme::space::XS;
        for (i, e) in rows.iter().enumerate() {
            let Some(n) = e.id.number() else { continue };
            if let Some(p) = starred_row(ui, row_id(&ws.root, n), e, &builder, &t) {
                // The row goes with its star: the keyboard goes to the one that takes its place,
                // or to the tab when none does.
                if matches!(p, Pressed::Unstar(_)) {
                    let next = rows.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| rows.get(j))).and_then(|e| e.id.number());
                    focus = Some(next.map_or_else(|| crate::project_side::tab_focus_id(crate::state::SideTab::Saved), |n| row_id(&ws.root, n)));
                }
                pressed = Some(p);
            }
        }
        ui.unique_id()
    });
    // Once every row is drawn: a row drawn after the click gives up the keyboard to it.
    if let Some(to) = focus {
        ui.memory_mut(|m| m.request_focus(to));
    }
    let r = list.response.rect;
    ui.ctx().accesskit_node_builder(list.inner, |node| {
        node.set_role(egui::accesskit::Role::List);
        node.set_label(tr("Starred messages"));
        node.set_bounds(egui::accesskit::Rect { x0: r.min.x.into(), y0: r.min.y.into(), x1: r.max.x.into(), y1: r.max.y.into() });
    });
    match pressed {
        Some(Pressed::GoTo(id)) => crate::outline::go_to(app, &ws.root, id),
        Some(Pressed::Open(id)) => crate::message_window::open(app, ui.ctx(), &id),
        Some(Pressed::Unstar(id)) => app.set_star(&id, false),
        None => {}
    }
}

/// One row: who and when with the three buttons, then the message's first lines, cut to fit.
fn starred_row(ui: &mut Ui, id: Id, e: &craft_anything_ai::rebuild::feed::FeedEntry<'_>, builder: &str, t: &Tokens) -> Option<Pressed> {
    let words = message_actions::words(e.item)?;
    let who = feed_view::speaker_of(e.item, builder)?;
    let mark = feed_view::mark(who, t);
    let when = e.at_ms.map(crate::make::ago);
    let side = ControlSize::Small.height();
    let pad = theme::space::SM;
    let width = ui.available_width();
    let font = egui::FontId::proportional(theme::SMALL);
    let mut job = egui::text::LayoutJob::simple(plain(&words, ROW_CHARS), font, t.text, (width - 2.0 * pad).max(1.0));
    job.wrap.max_rows = ROW_LINES;
    let lines = ui.fonts_mut(|f| f.layout_job(job));
    let height = pad + side + theme::space::XXS + lines.size().y + pad;
    let (_, rect) = ui.allocate_space(vec2(width, height));
    let resp = ui.interact(rect, id, Sense::click());
    widgets::list_row_look(ui, &resp, rect, false);
    let top = Rect::from_min_size(rect.min + Vec2::splat(pad), vec2((width - 2.0 * pad).max(1.0), side));
    // The right end: show, open, then the star.
    let star_at = Rect::from_min_size(pos2(top.right() - side, top.top()), Vec2::splat(side));
    let open_at = star_at.translate(vec2(-side - theme::space::XXS, 0.0));
    let show_at = open_at.translate(vec2(-side - theme::space::XXS, 0.0));
    let glyph = theme::icon::SM;
    icons::paint(ui, Rect::from_min_size(pos2(top.left(), top.center().y - glyph / 2.0), Vec2::splat(glyph)), mark.icon, glyph, mark.tint);
    // Short of room, the name is cut before when it was said.
    let name_at = top.left() + glyph + theme::space::XS;
    let mut room = (show_at.left() - theme::space::XS - name_at).max(1.0);
    let line = |ui: &mut Ui, words: &str, font: egui::FontId, ink: egui::Color32, most: f32| {
        let mut job = egui::text::LayoutJob::simple_singleline(words.to_string(), font, ink);
        job.wrap = egui::text::TextWrapping::truncate_at_width(most);
        ui.fonts_mut(|f| f.layout_job(job))
    };
    let time = when.as_ref().map(|w| line(ui, w, egui::FontId::proportional(theme::CAPTION), t.text_dim, room));
    if let Some(time) = &time {
        room = (room - time.size().x - theme::space::SM).max(1.0);
    }
    let name = line(ui, &mark.name, theme::medium(theme::SMALL), t.text, room);
    let time_at = name_at + name.size().x + theme::space::SM;
    ui.painter().galley(pos2(name_at, top.center().y - name.size().y / 2.0), name, t.text);
    if let Some(time) = time {
        ui.painter().galley(pos2(time_at, top.center().y - time.size().y / 2.0), time, t.text_dim);
    }
    ui.painter().galley(pos2(top.left(), top.bottom() + theme::space::XXS), lines, t.text);
    // The whole message is its name.
    resp.widget_info(|| {
        let said = trf("{who}: {what}", &[("who", &mark.name), ("what", &words)]);
        let said = match &when {
            Some(w) => trf("{what}, {when}", &[("what", &said), ("when", w)]),
            None => said,
        };
        egui::WidgetInfo::labeled(egui::Role::ListItem, true, said)
    });
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).tip(crate::evidence_ui::truncate(&words, TIP_CHARS));
    // Its message is in the conversation, or it had no row: never off.
    let shown = crate::outline::show_button(ui, show_at, id.with("show"), None);
    let opened = icons::button_at(ui, open_at, id.with("open"), icons::Meaning::OwnWindow.icon(), "Open in its own window");
    let unstarred = toggle(ui, star_at, id.with("star"), true);
    if opened.clicked() {
        Some(Pressed::Open(e.id.clone()))
    } else if unstarred.clicked() {
        Some(Pressed::Unstar(e.id.clone()))
    } else {
        (shown || resp.clicked()).then(|| Pressed::GoTo(e.id.clone()))
    }
}

/// The start of a message, its first `chars` characters or so, on one line: without the marks for
/// headings, lists, bold and code, which its row would show as they were typed.
pub(crate) fn plain(text: &str, chars: usize) -> String {
    let mut out = String::new();
    let bare = |l: &str| -> String {
        let l = l.trim_start().trim_start_matches('#').trim();
        l.strip_prefix("- ").or_else(|| l.strip_prefix("* ")).unwrap_or(l).to_string()
    };
    for line in text.lines().map(bare).filter(|l| !l.is_empty() && !l.starts_with("```")) {
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(&line.replace("**", "").replace('`', ""));
        if let Some((cut, _)) = out.char_indices().nth(chars) {
            out.truncate(cut);
            break;
        }
    }
    out
}

impl CraftApp {
    /// Star the open project's message `id` (`star`), or take its star off.
    /// Shown at once; said through the live region once it is saved, and put back with the reason
    /// if it couldn't be.
    pub fn set_star(&mut self, id: &FeedId, star: bool) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root.clone()) else { return };
        let Some(n) = id.number() else {
            return self.toast(tr("This message isn't saved yet, so it can't be starred. Try again once the build has saved it."), true);
        };
        // A read that failed is tried once more: what stopped it may be over.
        if unreadable(self, &root).is_some() {
            self.stars.forget(&root);
        }
        if let Some(why) = unreadable(self, &root) {
            return self.toast(why, true);
        }
        let (tool, title) = if star { (ADD_TOOL, tr("Star this message")) } else { (REMOVE_TOOL, tr("Unstar this message")) };
        let job = self.act(tool, json!({"project": root, "id": n}), title);
        if let Some(Ok(set)) = self.stars.read.get_mut(&root) {
            let set = Arc::make_mut(set);
            if star {
                set.insert(n);
            } else {
                set.remove(&n);
            }
        }
        self.stars.jobs.insert(job, (root, n, star));
    }

    /// A star tool finished: say what changed, or put the star back as it was and say why.
    pub(crate) fn star_done(&mut self, job: u64, params: &Value, result: Result<Value, ToolError>) {
        let Some((root, _, star)) = self.stars.jobs.remove(&job) else {
            if let Some(root) = params.get("project").and_then(Value::as_str) {
                self.stars.forget(Path::new(root));
            }
            return;
        };
        // Read again from the file, which another window may have changed too.
        self.stars.forget(&root);
        match result {
            Ok(_) => crate::keys::say(self, tr(if star { "Starred." } else { "Star removed." })),
            Err(e) => {
                let lead = tr(if star { "It wasn't starred." } else { "Its star wasn't removed." });
                self.toast(format!("{lead} {}", e.for_people()), true);
            }
        }
    }
}
