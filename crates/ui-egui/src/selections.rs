//! Saved selections (R2.14): messages of a project's conversation kept together under a name, in
//! the side panel's Saved tab ([`tab`]) under the starred messages (`crate::stars`). They are the
//! engine's (`workspace::selections`), kept in the project, so they outlive the app and the CLI and
//! MCP work on the same ones (`project_selections_list` and the tools beside it). Messages are
//! picked in `crate::selecting`; a selection opens in a window of its own
//! (`crate::message_window`).

use crate::i18n::{tr, trf};
use crate::icons::{self, Meaning};
use crate::state::{Feed, Modal, Screen, SideTab};
use crate::theme::{self, ControlSize, Tokens};
use crate::tooltip::{Hover as _, Tip};
use crate::{CraftApp, feed_view, message_actions, selecting, widgets};
use craft_anything_ai::rebuild::feed::FeedId;
use craft_anything_engine::evidence::ToolError;
use craft_anything_engine::feed::FeedStamp;
use craft_anything_engine::tools::selection_tools::{EDIT_TOOL, REMOVE_TOOL, SAVE_TOOL};
use craft_anything_engine::workspace::Workspace;
use craft_anything_engine::workspace::selections::{self, MAX_NAME_CHARS, Selection};
use egui::{Id, Rect, RichText, Sense, Ui, Vec2, pos2, vec2};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// The app's view of every project's saved selections.
#[derive(Default)]
pub struct Selections {
    /// Each project's selections as last read, or why they couldn't be read.
    read: HashMap<PathBuf, Result<Arc<Vec<Selection>>, String>>,
    /// How many messages of each of these are in the conversation as it was then ([`list`]).
    here: Option<(FeedStamp, Arc<Vec<Selection>>, Vec<usize>)>,
    /// Changes on their way, by job.
    jobs: HashMap<u64, (PathBuf, Change)>,
    /// The frame the Saved tab was last drawn in.
    drawn: Option<u64>,
    /// Where the keyboard goes once the dialog about a selection is gone, however it is closed: the
    /// row's button that opened it, or what `remove_modal` says instead ([`give_back`]).
    back: Option<Id>,
    /// The messages of a selection shown in the conversation, highlighted there ([`locate`]).
    located: Option<Located>,
}

/// The messages of `root`'s conversation that are highlighted, by number.
struct Located {
    root: PathBuf,
    messages: Arc<HashSet<u64>>,
    /// Off, they are only fading out.
    on: bool,
}

/// A change on its way.
enum Change {
    Save,
    Update,
    Rename,
    Remove,
}

impl Selections {
    /// Read `root`'s selections again when they are next shown.
    pub fn forget(&mut self, root: &Path) {
        self.read.remove(root);
    }
}

/// `root`'s selections as saved, or why they can't be read: read when they aren't known (a small
/// file, as the stars are). Messages that are gone are kept here; whoever shows them looks for each.
pub fn of(app: &mut CraftApp, root: &Path) -> Result<Arc<Vec<Selection>>, String> {
    let read = || {
        #[cfg(test)]
        crate::frame_time_tests::count(crate::frame_time_tests::Work::Read);
        selections::read(root).map(Arc::new).map_err(|e| e.for_people())
    };
    app.selections.read.entry(root.to_path_buf()).or_insert_with(read).clone()
}

/// `root`'s saved selection `id`, as [`of`] has it.
pub(crate) fn find(app: &mut CraftApp, root: &Path, id: u32) -> Option<Selection> {
    of(app, root).ok()?.iter().find(|s| s.id == id).cloned()
}

/// Read `root`'s stars and selections again when they are next shown: a build, the CLI or an agent
/// may have changed them while the project was open.
pub(crate) fn read_again(app: &mut CraftApp, root: &Path) {
    app.stars.read_again(root);
    app.selections.forget(root);
}

/// The dialog about a selection is gone: the keyboard goes back to what opened it.
pub(crate) fn give_back(app: &mut CraftApp, ctx: &egui::Context) {
    if let Some(to) = app.selections.back.take() {
        ctx.memory_mut(|m| m.request_focus(to));
    }
}

/// "1 message", "{n} messages".
pub(crate) fn messages_words(n: usize) -> String {
    if n == 1 { tr("1 message") } else { trf("{n} messages", &[("n", &n.to_string())]) }
}

/// The builder's name in `ws`'s conversation.
pub(crate) fn builder_name(app: &CraftApp, ws: &Workspace) -> String {
    app.resolve_builder(ws.manifest.builder.as_deref()).unwrap_or_else(|| tr("The builder"))
}

/// The messages of `feed` in `wanted`, each under who said it, as they are copied.
pub(crate) fn as_text(feed: &Feed, wanted: &HashSet<u64>, builder: &str) -> String {
    let said = selections::parts(feed, wanted).into_iter().filter_map(|part| {
        let who = match feed_view::speaker_of(part.entry.item, builder)? {
            feed_view::Speaker::You => tr("You"),
            feed_view::Speaker::Builder(name) => name.to_string(),
        };
        Some(format!("{who}:\n{}", message_actions::words(part.entry.item)?))
    });
    said.collect::<Vec<_>>().join("\n\n")
}

// ---- shown in the conversation --------------------------------------------------------------------

/// Saved selection `id` as it is now, read again, with the numbers of its messages that are in the
/// conversation, in its order, and the first of them. When there are none, says why.
pub(crate) fn in_conversation(app: &mut CraftApp, ws: &Workspace, id: u32) -> Option<(Selection, Vec<u64>, FeedId)> {
    app.selections.forget(&ws.root);
    if let Err(why) = of(app, &ws.root) {
        app.toast(format!("{} {why}", tr("Selections couldn't be read:")), true);
        return None;
    }
    let Some(selection) = find(app, &ws.root, id) else {
        app.toast(tr("This selection was removed."), true);
        return None;
    };
    let here = selecting::numbers(&app.state.feed, &selection.messages.iter().copied().collect());
    let first = here.first().and_then(|n| app.state.feed.entries().find(|e| e.id.number() == Some(*n))).map(|e| e.id);
    let Some(first) = first else {
        let reading = crate::project::reading_conversation(app, &ws.root);
        app.toast(if reading { selecting::still_reading() } else { tr("Its messages are no longer in the conversation.") }, true);
        return None;
    };
    Some((selection, here, first))
}

fn located_id(root: &Path) -> Id {
    Id::unique(("located-messages", root))
}

/// Brings saved selection `id`'s messages into view, the first with the keyboard, and highlights
/// all of them, until a click in the conversation or Esc, or another page. Nothing is ticked, and
/// what is ticked stays.
pub(crate) fn locate(app: &mut CraftApp, ctx: &egui::Context, ws: &Workspace, id: u32) {
    let Some((selection, here, first)) = in_conversation(app, ws, id) else { return };
    // The highlight is nowhere near the keyboard for all but the first, and only colour for the eye.
    let what = messages_words(here.len());
    crate::keys::say(app, trf("Showing {what} from {name}", &[("what", &what), ("name", &selection.name)]));
    crate::motion::put(ctx, located_id(&ws.root), false);
    app.selections.located = Some(Located { root: ws.root.clone(), messages: Arc::new(here.into_iter().collect()), on: true });
    crate::outline::go_to(app, &ws.root, first);
}

/// The messages highlighted in `root`'s conversation, and how far in the highlight is, from 0 to 1.
/// Asked on every frame that draws it.
pub(crate) fn located(app: &mut CraftApp, ctx: &egui::Context, root: &Path) -> (Arc<HashSet<u64>>, f32) {
    let Some(l) = app.selections.located.as_ref().filter(|l| l.root == root) else { return Default::default() };
    let shown = crate::motion::ease(ctx, located_id(root), l.on, crate::motion::Motion::Hover);
    if shown <= 0.0 && !l.on {
        app.selections.located = None;
        return Default::default();
    }
    (l.messages.clone(), shown)
}

/// The highlight of the messages shown goes. Whether there was one.
pub(crate) fn forget_located(app: &mut CraftApp) -> bool {
    app.selections.located.as_mut().is_some_and(|l| std::mem::take(&mut l.on))
}

/// The highlight is gone once its conversation isn't the page's. Called on every frame.
pub(crate) fn follow_page(app: &mut CraftApp) {
    let shown = app.workspace.as_ref().filter(|_| app.state.screen == Screen::Project).map(|w| &w.root);
    if app.selections.located.as_ref().is_some_and(|l| Some(&l.root) != shown) {
        app.selections.located = None;
    }
}

// ---- the Saved tab ------------------------------------------------------------------------------

/// The side panel's Saved tab: the starred messages, then the saved selections, read again each
/// time the tab is opened.
pub fn tab(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    let frame = ui.ctx().cumulative_frame_nr();
    if app.selections.drawn.replace(frame).is_none_or(|last| last + 1 < frame) {
        read_again(app, &ws.root);
    }
    section(ui, "Starred messages");
    crate::stars::show(app, ui, ws);
    ui.add_space(theme::space::XL);
    section(ui, "Selections");
    list(app, ui, ws);
}

fn section(ui: &mut Ui, name: &str) {
    let resp = ui.add(egui::Label::new(theme::heading(tr(name), theme::BODY)).selectable(false));
    ui.ctx().accesskit_node_builder(resp.id, |n| {
        n.set_role(egui::accesskit::Role::Heading);
        n.set_level(2);
        n.set_label(tr(name));
    });
    ui.add_space(theme::space::XS);
}

fn row_id(root: &Path, id: u32) -> Id {
    Id::unique(("selection-row", root, id))
}

/// What was pressed among the selections.
enum Pressed {
    Open,
    Locate,
    Change,
    Rename,
    Remove,
}

/// The saved selections, the newest first: choosing one opens it in a window of its own; its
/// buttons show its messages in the conversation, tick them there to change which it has, rename it
/// and remove it.
fn list(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    let t = Tokens::get(ui.ctx());
    let saved = match of(app, &ws.root) {
        Ok(saved) => saved,
        Err(why) => {
            let lead = tr("Selections couldn't be read:");
            crate::notice::Notice::warning(&format!("{lead} {why}")).show(ui);
            return;
        }
    };
    if saved.is_empty() {
        let keys = crate::commands::keys(ui.ctx(), crate::palette::AppCommand::SelectMessages).unwrap_or_default();
        let how = trf(
            "None saved yet. Point at a message and press Select this message, or press {keys}; tick the messages you want, then save them under a name to open again here.",
            &[("keys", &keys)],
        );
        ui.add(egui::Label::new(RichText::new(how).color(t.text_dim)).wrap());
        return;
    }
    let reading = crate::project::reading_conversation(app, &ws.root);
    let feed = &app.state.feed;
    if !app.selections.here.as_ref().is_some_and(|(at, of, _)| *at == feed.stamp() && Arc::ptr_eq(of, &saved)) {
        #[cfg(test)]
        crate::frame_time_tests::count(crate::frame_time_tests::Work::Look);
        let here: HashSet<u64> = feed.entries().filter(|e| message_actions::is_kept(e.item, &e.id)).filter_map(|e| e.id.number()).collect();
        let left = saved.iter().map(|s| s.messages.iter().filter(|n| here.contains(n)).count()).collect();
        app.selections.here = Some((feed.stamp(), saved.clone(), left));
    }
    let here: &[usize] = app.selections.here.as_ref().map(|(_, _, left)| left.as_slice()).unwrap_or_default();
    let mut pressed = None;
    let list = ui.scope_builder(egui::UiBuilder::new().id_salt("selection-list"), |ui| {
        ui.spacing_mut().item_spacing.y = theme::space::XS;
        for (s, here) in saved.iter().zip(here).rev() {
            // While the conversation is still being read, none is said to be gone.
            let left = if reading { s.messages.len() } else { *here };
            if let Some(p) = row(ui, row_id(&ws.root, s.id), s, left, &t) {
                pressed = Some((s, p));
            }
        }
        ui.unique_id()
    });
    let r = list.response.rect;
    ui.ctx().accesskit_node_builder(list.inner, |node| {
        node.set_role(egui::accesskit::Role::List);
        node.set_label(tr("Selections"));
        node.set_bounds(egui::accesskit::Rect { x0: r.min.x.into(), y0: r.min.y.into(), x1: r.max.x.into(), y1: r.max.y.into() });
    });
    let Some((s, p)) = pressed else { return };
    let (dialog, button) = match p {
        Pressed::Open => return crate::message_window::open_saved(app, ui.ctx(), s.id),
        Pressed::Locate => return locate(app, ui.ctx(), ws, s.id),
        Pressed::Change => return selecting::show_saved(app, ui.ctx(), ws, s.id),
        Pressed::Rename => {
            app.state.rename_input.clone_from(&s.name);
            (Modal::SelectionRename(ws.root.clone(), s.id), "rename")
        }
        Pressed::Remove => (Modal::SelectionRemove(ws.root.clone(), s.id), "remove"),
    };
    app.selections.back = Some(row_id(&ws.root, s.id).with(button));
    app.state.modal = Some(dialog);
}

/// One row: its name with the four buttons, then how many messages, when it was saved, and who
/// saved it when that was an AI. `left`: how many of its messages are still in the conversation.
fn row(ui: &mut Ui, id: Id, s: &Selection, left: usize, t: &Tokens) -> Option<Pressed> {
    let side = ControlSize::Small.height();
    let (pad, gap) = (theme::space::SM, theme::space::XXS);
    let width = ui.available_width();
    let inner = (width - 2.0 * pad).max(1.0);
    let mut facts = Vec::new();
    if left > 0 {
        facts.push(messages_words(left));
    }
    match s.messages.len() - left {
        0 if left > 0 => {}
        0 => facts.push(tr("Its messages are no longer in the conversation.")),
        _ if left == 0 => facts.push(tr("Its messages are no longer in the conversation.")),
        gone => facts.push(trf("{n} no longer in the conversation", &[("n", &gone.to_string())])),
    }
    facts.push(crate::make::ago(s.saved_ms));
    if !s.added_by.is_person() {
        facts.push(tr("saved by an AI"));
    }
    let facts = facts.join(" · ");
    let under = egui::text::LayoutJob::simple(facts.clone(), egui::FontId::proportional(theme::CAPTION), t.text_dim, inner);
    let under = ui.fonts_mut(|f| f.layout_job(under));
    let (_, rect) = ui.allocate_space(vec2(width, pad + side + gap + under.size().y + pad));
    let resp = ui.interact(rect, id, Sense::click());
    widgets::list_row_look(ui, &resp, rect, false);
    let top = Rect::from_min_size(rect.min + Vec2::splat(pad), vec2(inner, side));
    let button = |i: usize| Rect::from_min_size(pos2(top.right() - side - i as f32 * (side + gap), top.top()), Vec2::splat(side));
    let mut name = egui::text::LayoutJob::simple_singleline(s.name.clone(), theme::medium(theme::SMALL), t.text);
    name.wrap = egui::text::TextWrapping::truncate_at_width((button(3).left() - theme::space::XS - top.left()).max(1.0));
    let name = ui.fonts_mut(|f| f.layout_job(name));
    let cut = name.elided;
    ui.painter().galley(pos2(top.left(), top.center().y - name.size().y / 2.0), name, t.text);
    ui.painter().galley(pos2(top.left(), top.bottom() + gap), under, t.text_dim);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::ListItem, true, trf("{name}, {what}", &[("name", &s.name), ("what", &facts)])));
    let does = tr("Open in its own window");
    let tip = if cut { Tip::titled(s.name.as_str()).note(does) } else { Tip::titled(does) };
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).tip(tip);
    let (locate_name, change_name) = (tr("Show these messages in the conversation"), tr("Select its messages again, to change the selection"));
    // With none of its messages left they are off, and say why.
    let mut to_messages = |at: usize, part: &str, icon: Meaning, name: &str| {
        if left > 0 {
            return icons::button_at(ui, button(at), id.with(part), icon.icon(), name).clicked();
        }
        icons::off_button_at(ui, button(at), id.with(part), icon.icon(), name, &tr("Its messages are no longer in the conversation."));
        false
    };
    let locate = to_messages(3, "locate", Meaning::InPlace, &locate_name);
    let change = to_messages(2, "change", Meaning::Select, &change_name);
    let rename = icons::button_at(ui, button(1), id.with("rename"), "pencil", "Rename this selection…");
    let remove = icons::button_at(ui, button(0), id.with("remove"), Meaning::Delete.icon(), "Remove this selection…");
    if locate {
        Some(Pressed::Locate)
    } else if change {
        Some(Pressed::Change)
    } else if rename.clicked() {
        Some(Pressed::Rename)
    } else if remove.clicked() {
        Some(Pressed::Remove)
    } else {
        resp.clicked().then_some(Pressed::Open)
    }
}

// ---- dialogs ------------------------------------------------------------------------------------

/// Set once the name's field had the keyboard since its dialog opened; `home::modals` forgets it
/// when no dialog is open.
pub(crate) fn name_focused_id() -> Id {
    Id::unique("selection-name-focused")
}

/// The field for a selection's name, ready to type in as the dialog opens and no trap for Tab.
/// Returns the name if it can be saved, and whether Enter was pressed; says why when it is too
/// long.
pub(crate) fn name_field(app: &mut CraftApp, ui: &mut Ui) -> (Option<String>, bool) {
    let t = Tokens::get(ui.ctx());
    let r = ui.add(egui::TextEdit::singleline(&mut app.state.rename_input).desired_width(f32::INFINITY).frame(widgets::text_field_frame(&t)));
    widgets::named(r.clone(), "Selection name");
    if !ui.data(|d| d.get_temp::<bool>(name_focused_id()).unwrap_or(false)) {
        r.request_focus();
        ui.data_mut(|d| d.insert_temp(name_focused_id(), true));
    }
    let name = app.state.rename_input.trim();
    let long = name.chars().count();
    if long > MAX_NAME_CHARS {
        ui.add_space(theme::space::XS);
        let why = trf("The name is too long: {n} characters of at most {most}.", &[("n", &long.to_string()), ("most", &MAX_NAME_CHARS.to_string())]);
        ui.add(egui::Label::new(RichText::new(why).color(t.danger).size(theme::SMALL)).wrap());
    }
    let ok = !name.is_empty() && long <= MAX_NAME_CHARS && !name.chars().any(char::is_control);
    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    (ok.then(|| name.to_string()), enter)
}

pub fn rename_modal(app: &mut CraftApp, ui: &mut Ui, root: &Path, id: u32, close: &mut bool) {
    ui.label(theme::heading(tr("Rename the selection"), theme::SECTION));
    ui.add_space(theme::space::SM);
    let (name, enter) = name_field(app, ui);
    ui.add_space(theme::space::MD);
    ui.horizontal(|ui| {
        let go = widgets::primary_icon(ui, None, "Rename", name.is_some()).clicked() || enter;
        if let Some(name) = name.filter(|_| go) {
            let job = app.act(EDIT_TOOL, json!({"project": root, "id": id, "name": name}), tr("Rename the selection"));
            app.selections.jobs.insert(job, (root.to_path_buf(), Change::Rename));
            *close = true;
        }
        *close |= widgets::secondary(ui, None, "Cancel").clicked();
    });
}

pub fn remove_modal(app: &mut CraftApp, ui: &mut Ui, root: &Path, id: u32, close: &mut bool) {
    let t = Tokens::get(ui.ctx());
    // Without its row, the keyboard goes to the tab it was in.
    let tab = crate::project_side::tab_focus_id(SideTab::Saved);
    let Some(name) = find(app, root, id).map(|s| s.name) else {
        app.selections.back = Some(tab);
        *close = true;
        return;
    };
    ui.label(theme::heading(trf("Remove {name}?", &[("name", &name)]), theme::SECTION));
    ui.add_space(theme::space::SM);
    let what = tr("Only the selection goes; its messages stay in the conversation. This can't be undone.");
    ui.add(egui::Label::new(RichText::new(what).color(t.text_dim)).wrap());
    ui.add_space(theme::space::MD);
    ui.horizontal(|ui| {
        if widgets::danger(ui, Some(Meaning::Delete.icon()), "Remove the selection").clicked() {
            let job = app.act(REMOVE_TOOL, json!({"project": root, "id": id}), tr("Remove the selection"));
            app.selections.jobs.insert(job, (root.to_path_buf(), Change::Remove));
            app.selections.back = Some(tab);
            *close = true;
        }
        *close |= widgets::primary(ui, "Keep it").clicked();
    });
}

impl CraftApp {
    /// Save `messages` of `root`'s conversation as `name`: a new selection, or in place of what
    /// selection `update` has. What came of it is said once the tool is done. Returns its job.
    pub(crate) fn save_selection(&mut self, root: PathBuf, update: Option<u32>, name: String, messages: Vec<u64>) -> u64 {
        let title = tr("Save selection");
        let (job, change) = match update {
            Some(id) => (self.act(EDIT_TOOL, json!({"project": root, "id": id, "name": name, "messages": messages}), title), Change::Update),
            None => (self.act(SAVE_TOOL, json!({"project": root, "name": name, "messages": messages}), title), Change::Save),
        };
        self.selections.jobs.insert(job, (root, change));
        job
    }

    /// A selection tool finished: say what changed, or why it couldn't be. The messages stay
    /// selected when they weren't saved.
    pub(crate) fn selection_done(&mut self, job: u64, params: &Value, result: Result<Value, ToolError>) {
        let known = self.selections.jobs.remove(&job);
        // Read again from the file, which another window may have changed too.
        if let Some(root) = params.get("project").and_then(Value::as_str) {
            self.selections.forget(Path::new(root));
        }
        let Some((root, change)) = known else { return };
        self.selections.forget(&root);
        selecting::save_done(self, job, result.is_ok());
        match result {
            Ok(v) => {
                let name = v.pointer("/selection/name").and_then(Value::as_str).unwrap_or_default();
                let words = match change {
                    Change::Save => trf("Saved {name}. It's in the side panel, under Saved.", &[("name", name)]),
                    Change::Update => trf("Updated {name}.", &[("name", name)]),
                    Change::Rename => trf("Renamed to {name}.", &[("name", name)]),
                    Change::Remove => tr("Selection removed."),
                };
                self.toast(words, false);
            }
            Err(e) => {
                let lead = match change {
                    Change::Save => tr("The selection wasn't saved."),
                    Change::Update | Change::Rename => tr("The selection wasn't changed."),
                    Change::Remove => tr("The selection wasn't removed."),
                };
                self.toast(format!("{lead} {}", e.for_people()), true);
            }
        }
    }
}
