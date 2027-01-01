//! Command palette (Ctrl/⌘ K): the app's commands (`crate::commands`, each with its keys) plus
//! every registry tool. Picking a tool opens a params form generated from its schema.

use crate::commands::{self, Command};
use crate::i18n::{tr, trf};
use crate::notice::Notice;
use crate::panes::{self, Pane};
use crate::state::{Screen, SideTab};
use crate::theme::{self, Tokens};
use crate::tooltip::{Hover as _, Tip};
use crate::widgets::NamedScroll as _;
use crate::{CraftApp, Pick, Route, icons, schema_form, widgets};
use craft_anything_engine::{Consent, Mode};
use egui::{RichText, Vec2};

/// The app's own commands; each has its row in [`commands::COMMANDS`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AppCommand {
    /// Opens or closes the palette, and starts a two-step shortcut.
    Palette,
    /// The keyboard shortcuts list.
    Shortcuts,
    OpenFile,
    OpenFolder,
    ToggleMode,
    ToggleDeep,
    ToggleTheme,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Settings,
    ExportReport,
    Home,
    /// Make, with the sample requests in view (`crate::samples`).
    TrySample,
    NeedsYou,
    /// Line up what is in the prompt box to run after the build (`crate::follow_ups`).
    QueueFollowUp,
    /// Star the message the keyboard is in, or take its star off (`crate::stars`).
    StarMessage,
    /// The message the keyboard is in, copied or in a window of its own (`crate::message_actions`).
    CopyMessage,
    OpenMessage,
    /// Starts or stops selecting messages, and what can be done with the ones selected
    /// (`crate::selecting`).
    SelectMessages,
    SaveSelection,
    CopySelection,
    OpenSelection,
    /// The open project's rare actions, as its page's More menu has them.
    RenameProject,
    DuplicateProject,
    ProjectLimits,
    ExportBuildReport,
    /// The builder's next turn starts a new conversation.
    FreshConversation,
    DeleteProject,
    /// The panes, as their tabs fold and show them (`crate::panes`).
    FoldSidebar,
    ShowSidebar,
    FoldSidePanel,
    ShowSidePanel,
    /// The side panel's tabs.
    SideOverview,
    SideChecks,
    /// Advanced mode's own tab (`crate::outline`).
    SideOutline,
    /// The starred messages and the saved selections (`crate::selections`).
    SideSaved,
    /// The keyboard to the next or the previous pane of a project's page (`crate::keys`).
    NextPane,
    PreviousPane,
    /// The find bar over a project's conversation (`crate::find`).
    FindInFeed,
    /// The keyboard to the project's prompt box.
    FocusPrompt,
}

/// Where one of the palette's rows drew its parts: its title (cut short to fit), its keys and
/// its tag, kept for the tests to check that nothing in a row is drawn over anything else
/// ([`rows`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// The title's whole words.
    pub name: String,
    pub title: egui::Rect,
    /// The title was cut short to fit.
    pub cut: bool,
    pub keys: Option<egui::Rect>,
    pub tag: egui::Rect,
}

/// How tall each row is; the list is at least one row tall.
const ROW_HEIGHT: f32 = 40.0;

fn rows_id() -> egui::Id {
    egui::Id::unique("palette-rows")
}

/// The rows the palette last drew, top to bottom; none once it is closed.
pub fn rows(ctx: &egui::Context) -> Vec<Row> {
    ctx.data(|d| d.get_temp::<Vec<Row>>(rows_id())).unwrap_or_default()
}

enum Entry {
    App(&'static Command),
    Tool { id: &'static str, title: &'static str, summary: &'static str, toolset: &'static str },
}

/// Fuzzy score: every query char must appear in order; earlier and contiguous matches score higher.
pub fn score(hay: &str, query: &str) -> Option<i32> {
    if query.is_empty() {
        return Some(0);
    }
    let hay = hay.to_lowercase();
    let mut score = 0i32;
    let mut last: Option<usize> = None;
    let mut chars = hay.char_indices();
    for q in query.to_lowercase().chars().filter(|c| !c.is_whitespace()) {
        let (i, _) = chars.by_ref().find(|(_, c)| *c == q)?;
        score += match last {
            Some(l) if i == l + 1 => 8,
            _ => 1,
        };
        if i == 0 {
            score += 6;
        }
        last = Some(i);
    }
    if hay.contains(&query.to_lowercase()) {
        score += 30;
    }
    Some(score - (hay.len() as i32 / 16))
}

pub fn show(app: &mut CraftApp, ctx: &egui::Context) {
    if !app.state.palette.open {
        app.state.palette.shown = false;
        ctx.data_mut(|d| d.remove::<Vec<Row>>(rows_id()));
        return;
    }
    // The palette is drawn after the page, so on the frame it opens, the click or the Enter that
    // opened it (the workbench rail's icon, say) is still in the input: that click is not one
    // outside it, and that Enter is not a pick of its first row (#3288). Whatever opens it, it
    // reads the pointer and Enter from the next frame on.
    let opening = !std::mem::replace(&mut app.state.palette.shown, true);
    let t = Tokens::get(ctx);
    if let Some(tool) = app.state.palette.form_tool.clone() {
        form(app, ctx, &tool);
        return;
    }
    let entries: Vec<Entry> = commands::COMMANDS
        .iter()
        .filter(|c| c.palette)
        .map(Entry::App)
        .chain(app.engine.registry().all().iter().map(|s| Entry::Tool { id: s.id, title: s.title, summary: s.summary, toolset: s.toolset.title() }))
        .collect();
    let q = app.state.palette.query.clone();
    let mut ranked: Vec<(i32, &Entry)> = entries
        .iter()
        .filter_map(|e| {
            let hay = match e {
                Entry::App(c) => tr(c.label),
                Entry::Tool { id, title, .. } => format!("{} {title} {id}", tr(title)),
            };
            score(&hay, &q).map(|s| (s, e))
        })
        .collect();
    ranked.sort_by_key(|(s, _)| -s);
    ranked.truncate(60);
    let n = ranked.len();
    let (down, up, enter) = ctx.input_mut(|i| {
        (i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown), i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp), i.key_pressed(egui::Key::Enter))
    });
    let p = &mut app.state.palette;
    if down {
        p.selected = (p.selected + 1).min(n.saturating_sub(1));
    }
    if up {
        p.selected = p.selected.saturating_sub(1);
    }
    p.selected = p.selected.min(n.saturating_sub(1));
    // The list follows the selection only when the keys or typing moved it: every frame would pull
    // the wheel's scroll back to it (#584).
    let mut follow = down || up;
    let mut chosen: Option<usize> = None;
    let screen = ctx.content_rect();
    let width = 620.0_f32.min(screen.width() - 40.0);
    // Nearer the top in a short window, which the list then fits under (below).
    let pos = egui::pos2(screen.center().x - width / 2.0, screen.top() + 80.0_f32.min(screen.height() / 10.0));
    // Scrim
    ctx.layer_painter(egui::LayerId::new(egui::Order::Middle, egui::Id::unique("palette-scrim"))).rect_filled(screen, 0.0, t.shadow.gamma_multiply(0.6));
    let resp = egui::Area::new(egui::Id::unique("palette")).order(egui::Order::Foreground).fixed_pos(pos).show(ctx, |ui| {
        egui::Frame::new()
            .fill(t.card)
            .stroke(egui::Stroke::new(1.0, t.card_border))
            .corner_radius(t.r_lg())
            .shadow(ui.visuals().window_shadow)
            .inner_margin(theme::pad::PANEL)
            .show(ui, |ui| {
                ui.set_width(width);
                ui.horizontal(|ui| {
                    icons::show(ui, "search", theme::icon::LG, t.text_faint);
                    let r = ui.add(
                        egui::TextEdit::singleline(&mut app.state.palette.query)
                            .hint_text(tr("Type a command or tool…"))
                            .frame(egui::Frame::NONE)
                            .desired_width(f32::INFINITY)
                            .font(egui::FontId::proportional(theme::BODY)),
                    );
                    widgets::frameless_field(&r);
                    r.request_focus();
                    if r.changed() {
                        app.state.palette.selected = 0;
                        follow = true;
                    }
                });
                ui.add_space(theme::space::SM);
                widgets::separator(ui);
                // A second key is awaited: the list makes way for what it can be, and comes back
                // when the wait ends.
                if app.state.keys.chord.is_some() {
                    ui.add_space(theme::space::SM);
                    egui::Frame::new().inner_margin(egui::Margin::symmetric(theme::space::SM as i8, 0)).show(ui, |ui| {
                        crate::keys::chord_body(app, ui);
                    });
                    ui.add_space(theme::space::MD);
                    let modifier = ctx.format_modifiers(commands::STARTER.modifiers);
                    let hint = trf("Keep holding {modifier} and press a second key · Esc to cancel", &[("modifier", &modifier)]);
                    ui.label(RichText::new(hint).color(t.text_faint).size(theme::TINY));
                    return;
                }
                // The list is as tall as the window leaves it, with the hint under it and a
                // margin, so the palette never runs past the window's bottom.
                let hint = ui.fonts_mut(|f| f.row_height(&egui::FontId::proportional(theme::TINY)));
                let under = hint + theme::space::XS + f32::from(theme::pad::PANEL.bottom) + theme::space::LG;
                let tallest = (screen.bottom() - ui.cursor().top() - under).clamp(ROW_HEIGHT, 420.0);
                egui::ScrollArea::vertical().named(tr("Commands")).max_height(tallest).show(ui, |ui| {
                    let mut rows = Vec::with_capacity(ranked.len());
                    if ranked.is_empty() {
                        ui.label(RichText::new(tr("Nothing matches.")).color(t.text_faint));
                    }
                    for (i, (_, e)) in ranked.iter().enumerate() {
                        let on = i == app.state.palette.selected;
                        let (rect, r) = ui.allocate_exact_size(Vec2::new(ui.available_width(), ROW_HEIGHT), egui::Sense::click());
                        let ink = widgets::list_row_look(ui, &r, rect, on);
                        if on && follow {
                            r.scroll_to_me(None);
                        }
                        let (icon, title, sub, tag, keys) = match e {
                            Entry::App(c) => (c.icon, tr(c.label), String::new(), tr("App"), c.keys.first().copied()),
                            Entry::Tool { id, title, summary, toolset } => ("wrench", tr(title), format!("{id} · {summary}"), tr(toolset), None),
                        };
                        r.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, &title));
                        if let Some(k) = keys {
                            let said = k.format(ui.ctx());
                            ui.ctx().accesskit_node_builder(r.id, |n| n.set_keyboard_shortcut(said));
                        }
                        icons::paint(ui, egui::Rect::from_min_size(rect.min + Vec2::new(8.0, 12.0), Vec2::splat(16.0)), icon, 16.0, ink.icon);
                        let sub_g = ui.painter().layout_no_wrap(crate::evidence_ui::truncate(&sub, 90), egui::FontId::proportional(theme::TINY), t.text_faint);
                        ui.painter().with_clip_rect(rect.shrink(2.0)).galley(rect.min + Vec2::new(34.0, 23.0), sub_g, t.text_faint);
                        let tag_g = ui.painter().layout_no_wrap(tag, egui::FontId::proportional(theme::TINY), t.text_dim);
                        let tr_ =
                            egui::Rect::from_min_size(egui::pos2(rect.right() - tag_g.size().x - 18.0, rect.top() + 6.0), tag_g.size() + Vec2::new(10.0, 4.0));
                        ui.painter().rect_filled(tr_, t.r_sm(), t.raised);
                        ui.painter().galley(tr_.min + Vec2::new(5.0, 2.0), tag_g, t.text_dim);
                        // Its keys, right-aligned before the tag, on the tag's line.
                        let caps = keys.map(|k| crate::keys::keycaps(ui, k, egui::pos2(tr_.left() - theme::space::SM, tr_.center().y)));
                        // The title gets what the keys and the tag leave: the keys stay whole, and
                        // a title too long for the rest is cut short with an ellipsis, its whole
                        // words in its tooltip (and, as ever, its name).
                        let title_at = rect.min + Vec2::new(34.0, 5.0);
                        let end = caps.unwrap_or(tr_).left() - theme::space::SM;
                        let mut job = egui::text::LayoutJob::simple_singleline(title.clone(), theme::medium(theme::SMALL), ink.text);
                        job.wrap = egui::text::TextWrapping::truncate_at_width((end - title_at.x).max(1.0));
                        let title_g = ui.fonts_mut(|f| f.layout_job(job));
                        let cut = title_g.elided;
                        rows.push(Row { name: title.clone(), title: egui::Rect::from_min_size(title_at, title_g.size()), cut, keys: caps, tag: tr_ });
                        ui.painter().galley(title_at, title_g, ink.text);
                        let r = if cut { r.tip(Tip::titled(title.as_str())) } else { r };
                        if r.clicked() {
                            chosen = Some(i);
                        }
                    }
                    ui.data_mut(|d| d.insert_temp(rows_id(), rows));
                });
                ui.add_space(theme::space::XS);
                ui.label(RichText::new(tr("↑↓ to move · Enter to run · Esc to close")).color(t.text_faint).size(theme::TINY));
            });
    });
    if enter && n > 0 && !opening {
        chosen = Some(app.state.palette.selected);
    }
    if resp.response.clicked_elsewhere() && chosen.is_none() && !opening {
        app.state.palette.open = false;
    }
    let Some(i) = chosen else { return };
    match ranked.get(i).map(|(_, e)| *e) {
        Some(Entry::App(c)) => {
            app.state.palette.open = false;
            run_app_command(app, ctx, c.run);
        }
        Some(Entry::Tool { id, .. }) => {
            let id = id.to_string();
            let schema = app.engine.registry().get(&id).map(|s| app.engine.registry().input_schema(s)).unwrap_or_default();
            if schema_form::fields(&schema).is_empty() {
                app.state.palette.open = false;
                app.run_tool(&id, serde_json::json!({}), Route::Palette, Consent::NotAsked);
                app.set_mode(Mode::Experienced);
            } else {
                app.state.palette.form_tool = Some(id);
                app.state.palette.form.clear();
                app.state.palette.form_error = None;
            }
        }
        None => {}
    }
}

/// Opens or closes the palette (Ctrl/⌘ K), once first run is done.
pub(crate) fn toggle(app: &mut CraftApp) {
    if app.settings.first_run_done {
        app.state.palette.open = !app.state.palette.open;
        app.state.palette.query.clear();
        app.state.palette.selected = 0;
        app.state.palette.form_tool = None;
    }
}

/// Whether `c` opens a dialog. Turning Deep mode on may (it offers to get Ghidra).
fn opens_dialog(app: &CraftApp, c: AppCommand) -> bool {
    match c {
        AppCommand::Shortcuts | AppCommand::RenameProject | AppCommand::ProjectLimits | AppCommand::DeleteProject | AppCommand::SaveSelection => true,
        AppCommand::ToggleDeep => !app.settings.deep_mode,
        _ => false,
    }
}

/// Runs one of the app's own commands, from the palette, its keys, a menu or the macOS menu bar.
pub(crate) fn run_app_command(app: &mut CraftApp, ctx: &egui::Context, c: AppCommand) {
    // What only a project's page has says so anywhere else.
    // Away from one, nothing needs the person there either, which is what Go to what needs you says.
    if commands::get(c).scope == commands::Scope::Project && c != AppCommand::NeedsYou && !commands::on_project(app) {
        return app.toast(tr("Open a project first."), true);
    }
    // One dialog at a time: a second would take the first one's place with what was typed in it,
    // and leave what waits on it (a build after Ghidra) waiting.
    if app.state.modal.is_some() && opens_dialog(app, c) {
        if c != AppCommand::Shortcuts || app.state.modal != Some(crate::state::Modal::Shortcuts) {
            app.toast(tr("Close the open dialog first."), true);
        }
        return;
    }
    match c {
        AppCommand::Palette => toggle(app),
        AppCommand::Shortcuts => app.state.modal = Some(crate::state::Modal::Shortcuts),
        AppCommand::ZoomIn | AppCommand::ZoomOut | AppCommand::ZoomReset => {
            let zoom = ctx.zoom_factor();
            let to = match c {
                AppCommand::ZoomIn => zoom + 0.1,
                AppCommand::ZoomOut => zoom - 0.1,
                _ => 1.0,
            };
            app.set_ui_scale(ctx, to);
        }
        AppCommand::SideOverview | AppCommand::SideChecks | AppCommand::SideSaved => {
            app.state.side_tab = match c {
                AppCommand::SideOverview => SideTab::Overview,
                AppCommand::SideChecks => SideTab::Checks,
                _ => SideTab::Saved,
            };
            panes::set_open(app, Pane::Side, true);
        }
        // The outline is Advanced mode's: in Simple mode the command says so rather than switching
        // the mode by itself.
        AppCommand::SideOutline if app.beginner() => {
            app.toast(tr("The outline is part of Advanced mode. Switch to Advanced at the top of the window to use it."), true)
        }
        AppCommand::SideOutline => {
            app.state.side_tab = SideTab::Outline;
            panes::set_open(app, Pane::Side, true);
        }
        AppCommand::StarMessage => crate::stars::star_focused(app),
        AppCommand::CopyMessage => crate::message_actions::copy_focused(app, ctx),
        AppCommand::OpenMessage => crate::message_actions::open_focused(app, ctx),
        AppCommand::SelectMessages => crate::selecting::toggle(app, ctx),
        AppCommand::SaveSelection => crate::selecting::ask_name(app),
        AppCommand::CopySelection => crate::selecting::copy(app, ctx),
        AppCommand::OpenSelection => crate::selecting::open_window(app, ctx),
        AppCommand::NextPane | AppCommand::PreviousPane => crate::keys::move_pane(app, ctx, c == AppCommand::NextPane),
        AppCommand::FindInFeed => crate::find::open(app, ctx),
        AppCommand::FocusPrompt => crate::project::focus_prompt(ctx),
        AppCommand::OpenFile => app.pick(Pick::OpenFile),
        AppCommand::OpenFolder => app.pick(Pick::OpenFolder),
        AppCommand::ToggleMode => {
            let m = if app.beginner() { Mode::Experienced } else { Mode::Beginner };
            app.set_mode(m);
        }
        AppCommand::ToggleDeep => {
            let on = !app.settings.deep_mode;
            app.set_deep(on);
        }
        AppCommand::ToggleTheme => {
            let light = app.theme_kind() == theme::ThemeKind::Studio;
            crate::sidebar::set_light(app, light);
        }
        AppCommand::Settings => app.state.settings_open = true,
        AppCommand::ExportReport => app.export_report(),
        AppCommand::Home => {
            app.set_mode(Mode::Beginner);
            app.state.screen = Screen::Home;
        }
        AppCommand::TrySample => crate::samples::ask(app),
        // The project screen puts the keyboard on the first thing that needs the person, or says
        // there's nothing (see `needs_you::ask_focus`).
        AppCommand::NeedsYou if commands::on_project(app) => app.state.focus_needs_you = true,
        AppCommand::NeedsYou => app.toast(tr("Nothing needs you right now."), false),
        AppCommand::QueueFollowUp => app.queue_follow_up(),
        AppCommand::RenameProject
        | AppCommand::DuplicateProject
        | AppCommand::ProjectLimits
        | AppCommand::ExportBuildReport
        | AppCommand::FreshConversation
        | AppCommand::DeleteProject => project_command(app, c),
        AppCommand::FoldSidebar | AppCommand::ShowSidebar => panes::set_open(app, Pane::Sidebar, c == AppCommand::ShowSidebar),
        // The side panel is a project's: away from one there is nothing to show (said above).
        AppCommand::FoldSidePanel | AppCommand::ShowSidePanel => panes::set_open(app, Pane::Side, c == AppCommand::ShowSidePanel),
    }
}

/// One of the open project's rare actions. Each goes through its tool, as the CLI and MCP do:
/// rename (project_rename) and delete (project_delete) ask first, the limits open their dialog
/// (project_build_budget, project_command_limit), duplicate (project_duplicate), the build report
/// (project_report_export) and a new builder conversation (rebuild_conversation_restart) run at
/// once.
fn project_command(app: &mut CraftApp, c: AppCommand) {
    let Some(root) = app.workspace.as_ref().filter(|_| app.state.screen == Screen::Project).map(|w| w.root.clone()) else {
        return app.toast(tr("Open a project first."), true);
    };
    match c {
        AppCommand::RenameProject => crate::manage::ask_rename(app, &root),
        AppCommand::DuplicateProject => app.duplicate_project(&root),
        AppCommand::ProjectLimits => app.state.modal = Some(crate::state::Modal::Limits(root)),
        AppCommand::ExportBuildReport => app.export_build_report(&root),
        AppCommand::FreshConversation => crate::project::start_fresh_conversation(app, &root),
        // Never one that's building: `delete_project` refuses it too, so the dialog isn't opened
        // to fail.
        AppCommand::DeleteProject if app.runs.is_busy(&root) => app.toast(tr("Pause the build first, then delete the project."), true),
        AppCommand::DeleteProject => app.state.modal = Some(crate::state::Modal::Delete(root)),
        _ => {}
    }
}

fn form(app: &mut CraftApp, ctx: &egui::Context, tool: &str) {
    let t = Tokens::get(ctx);
    let Some(spec) = app.engine.registry().get(tool).copied() else {
        app.state.palette.form_tool = None;
        return;
    };
    let fields = schema_form::fields(&app.engine.registry().input_schema(&spec));
    let mut run = false;
    let mut back = false;
    let mut open = true;
    egui::Window::new(RichText::new(tr(spec.title)).font(theme::semibold(theme::BODY)))
        .id(egui::Id::unique("tool-form"))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(520.0)
        .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, 80.0))
        .show(ctx, |ui| {
            ui.label(RichText::new(spec.summary).color(t.text_dim));
            ui.label(RichText::new(spec.id).font(theme::mono(theme::CAPTION)).color(t.text_faint));
            if spec.effects.needs_consent() {
                Notice::warning(&tr("This runs code from the target or changes a device. Clicking Run is your OK.")).show(ui);
            }
            ui.add_space(theme::space::SM);
            schema_form::show(ui, &fields, &mut app.state.palette.form);
            if let Some(e) = &app.state.palette.form_error {
                Notice::danger(e).announce().show(ui);
            }
            ui.add_space(theme::space::MD);
            ui.horizontal(|ui| {
                if widgets::primary_icon(ui, Some(icons::Meaning::Continue.icon()), "Run", true).clicked() {
                    run = true;
                }
                if widgets::secondary(ui, None, "Back").clicked() {
                    back = true;
                }
            });
        });
    if !open {
        app.state.palette.open = false;
        app.state.palette.form_tool = None;
    }
    if back {
        app.state.palette.form_tool = None;
    }
    if run {
        match schema_form::build(&fields, &app.state.palette.form) {
            Ok(params) => {
                app.state.palette.open = false;
                app.state.palette.form_tool = None;
                let consent = if spec.effects.needs_consent() { Consent::Granted } else { Consent::NotAsked };
                app.run_tool(spec.id, params, Route::Palette, consent);
                app.set_mode(Mode::Experienced);
            }
            Err(e) => app.state.palette.form_error = Some(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn fuzzy_scores_prefer_prefix_and_contiguous() {
        assert!(score("Open a file", "open").unwrap() > score("Session status open", "open").unwrap());
        assert!(score("native_sections_list", "lst").is_some());
        assert!(score("native_sections_list", "xyz").is_none());
        assert_eq!(score("anything", ""), Some(0));
    }
}
