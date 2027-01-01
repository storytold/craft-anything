//! The bar over a project's page (R2.14): the project's name and how it stands on the left; on the
//! right, the button that shows what it made and a labelled More button holding the rare actions
//! (rename, duplicate, the build limits, the build report, a new builder conversation, and delete
//! last, apart and in the danger colour). Each entry runs one of the palette's commands
//! ([`AppCommand`]), which goes through the project's tools as the CLI and MCP do. A narrow page
//! cuts the name short first (the whole name is its tooltip and its accessible name), then More
//! keeps only its icon, then the status only its icon; the button that shows the result keeps its
//! words.

use crate::i18n::tr;
use crate::palette::{self, AppCommand};
use crate::theme::{self, ControlSize, Tokens};
use crate::tooltip::{CutLabel, Hover as _, Tip};
use crate::{CraftApp, icons, make, widgets};
use craft_anything_engine::workspace::{Status, Workspace};
use egui::{Response, Ui, Vec2};

/// The More menu's id, so tests can tell whether it is open.
pub const MORE_MENU: &str = "project-more-menu";

/// The least of the name kept before a button or the status gives up its words.
const NAME_MIN: f32 = 96.0;

/// Which of the bar's parts keep their words in the room it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fit {
    pub more_words: bool,
    pub status_words: bool,
}

/// Widths a bar is made of, measured before it is drawn.
pub(crate) struct Widths {
    /// What is always there whole: the project's mark, the result button and the gaps.
    pub fixed: f32,
    pub status_words: f32,
    pub status_icon: f32,
    pub more_words: f32,
    pub more_icon: f32,
}

/// What fits in `room`: everything in words while the name keeps [`NAME_MIN`]; else More gives up
/// its words first, then the status.
pub(crate) fn fit(room: f32, w: &Widths) -> Fit {
    let fits = |status: f32, more: f32| w.fixed + status + more + NAME_MIN <= room;
    if fits(w.status_words, w.more_words) {
        Fit { more_words: true, status_words: true }
    } else if fits(w.status_words, w.more_icon) {
        Fit { more_words: false, status_words: true }
    } else {
        Fit { more_words: false, status_words: false }
    }
}

/// The bar, in a page-wide strip over the side panel and the feed, its controls at `size` (smaller
/// on a short page, where the feed, "Needs you" and the prompt box need the height).
pub fn show(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, size: ControlSize) {
    let t = Tokens::get(ui.ctx());
    ui.spacing_mut().item_spacing.x = theme::space::SM;
    let gap = ui.spacing().item_spacing.x;
    let (label, look) = make::status_of(app, ws);
    let result = crate::project::outcome_width(app, ui, ws, size);
    let mark = size.height();
    // Gaps: after the mark, the name, the status and (with one) the result button.
    let gaps = gap * if result > 0.0 { 4.0 } else { 3.0 };
    let widths = Widths {
        fixed: mark + result + gaps,
        status_words: pill_width(ui, &tr(label), true),
        status_icon: pill_width(ui, &tr(label), false),
        more_words: more_widget(size).width(ui),
        more_icon: size.height(),
    };
    let f = fit(ui.available_width(), &widths);
    let status_w = if f.status_words { widths.status_words } else { widths.status_icon };
    let more_w = if f.more_words { widths.more_words } else { widths.more_icon };
    let right = result + if result > 0.0 { gap } else { 0.0 } + more_w;
    ui.horizontal(|ui| {
        ui.set_min_height(size.height());
        let m = &ws.manifest;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(mark), egui::Sense::hover());
        ui.painter().rect_filled(rect, t.radius, t.accent_soft);
        icons::paint(ui, rect, make::project_icon(m), theme::icon::MD, t.accent_ink);
        // The name takes what the rest leaves, cut short with its whole self in a tooltip.
        let room = (ui.available_width() - gap - status_w - gap - right).max(0.0);
        let name = ui
            .allocate_ui_with_layout(Vec2::new(room, size.height()), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(CutLabel::new(theme::heading(&m.name, theme::CARD)))
            })
            .inner;
        // The page's heading, named in full even when it is cut short.
        ui.ctx().accesskit_node_builder(name.id, |n| {
            n.set_role(egui::accesskit::Role::Heading);
            n.set_level(1);
            n.set_label(m.name.clone());
        });
        status_pill(ui, label, look, f.status_words);
        let rest = ui.available_width() - right;
        if rest > 0.0 {
            ui.add_space(rest);
        }
        crate::project::outcome_button(app, ui, ws, size, widgets::ButtonKind::Primary);
        more(app, ui, ws, f.more_words, size);
    });
}

fn more_widget(size: ControlSize) -> widgets::Button<'static> {
    widgets::Button::new(widgets::ButtonKind::Secondary, "More").icon(Some(crate::icons::Meaning::More.icon())).size(size)
}

/// The More button and its menu. The keyboard opens it with Enter or Space and lands on its first
/// entry; the arrow keys move in it, and Esc closes it and gives the keyboard back to the button.
fn more(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, words: bool, size: ControlSize) {
    let id = egui::Id::unique(MORE_MENU);
    let was_open = egui::Popup::is_id_open(ui.ctx(), id);
    let tip = Tip::titled(tr("More")).body(&tr("Rename, duplicate, build limits, build report, new conversation or delete"));
    let button = if words {
        ui.add(more_widget(size)).tip(tip)
    } else {
        icons::button_tip(ui, crate::icons::Meaning::More.icon(), size.height(), was_open, &tr("More"), tip)
    };
    let by_keys = button.clicked() && !button.clicked_by(egui::PointerButton::Primary);
    let busy = app.runs.is_busy(&ws.root);
    let mut picked: Option<(AppCommand, bool)> = None;
    egui::Popup::menu(&button).id(id).align(egui::RectAlign::BOTTOM_END).show(|ui| {
        // Above the separator, top to bottom; delete follows, last and apart. Labels and icons are
        // the commands' own (`crate::commands`), in the menu's shorter words.
        let entries = [
            (AppCommand::RenameProject, None),
            (AppCommand::DuplicateProject, Some(tr("A copy to try something else from here."))),
            (AppCommand::ProjectLimits, None),
            (AppCommand::ExportBuildReport, Some(tr("Every round's time, cost and what changed, as a Markdown file in the project's folder."))),
        ];
        for (i, (command, tip)) in entries.into_iter().enumerate() {
            let (label, icon) = menu_entry(command);
            let r = widgets::menu_action(ui, icon, &label, false);
            let r = match tip {
                Some(tip) => r.tip(tip),
                None => r,
            };
            if i == 0 && by_keys {
                r.request_focus();
            }
            if r.clicked() {
                picked = Some((command, !r.clicked_by(egui::PointerButton::Primary)));
                ui.close();
            }
        }
        // For a project the builder has worked on, and not while it builds or waits to; once asked,
        // it says so instead.
        use crate::project::FreshConversation::{Asked, Ready};
        let fresh = crate::project::fresh_conversation(app, ws);
        if matches!(fresh, Ready | Asked) {
            let (label, icon) = menu_entry(AppCommand::FreshConversation);
            let label = if fresh == Asked { tr("The builder's next turn starts a new conversation.") } else { label };
            let start = ui.add_enabled_ui(fresh == Ready, |ui| widgets::menu_action(ui, icon, &label, false)).inner.tip(tr(
                "The builder's next turn starts fresh from the brief and what the project kept, instead of carrying the whole earlier conversation. Long builds cost much less this way.",
            ));
            if start.clicked() {
                picked = Some((AppCommand::FreshConversation, !start.clicked_by(egui::PointerButton::Primary)));
                ui.close();
            }
        }
        widgets::separator(ui);
        // Not while it builds, as `delete_project` refuses it then; the reason is on the entry.
        let (label, icon) = menu_entry(AppCommand::DeleteProject);
        let delete = ui.add_enabled_ui(!busy, |ui| widgets::menu_action(ui, icon, &label, true)).inner.off_tip(tr("Pause the build first."));
        if delete.clicked() {
            picked = Some((AppCommand::DeleteProject, !delete.clicked_by(egui::PointerButton::Primary)));
            ui.close();
        }
    });
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    ui.ctx().accesskit_node_builder(button.id, |n| {
        n.set_expanded(open);
        n.set_has_popup(egui::accesskit::HasPopup::Menu);
    });
    let escaped = was_open && !open && ui.input(|i| i.key_pressed(egui::Key::Escape));
    if let Some((command, by_keys)) = picked {
        palette::run_app_command(app, ui.ctx(), command);
        // Back on the button, unless the entry opened a dialog, which takes the keyboard.
        if by_keys && app.state.modal.is_none() {
            button.request_focus();
        }
    } else if escaped {
        button.request_focus();
    }
}

/// A More entry's words (translated) and icon, from its command's row.
fn menu_entry(c: AppCommand) -> (String, &'static str) {
    let row = crate::commands::get(c);
    (tr(row.menu.unwrap_or(row.label)), row.icon)
}

/// A status pill's width, with its words or with its icon alone.
fn pill_width(ui: &Ui, words: &str, with_words: bool) -> f32 {
    let h = ControlSize::Small.height();
    if !with_words {
        return h;
    }
    let g = widgets::label_galley(ui, words, theme::LABEL, Tokens::get(ui.ctx()).text);
    theme::space::SM + theme::icon::SM + theme::space::XS + g.size().x + theme::space::SM
}

/// How the project stands, in words with an icon, so colour is never the only sign. Said to screen
/// readers when it changes.
fn status_pill(ui: &mut Ui, label: &str, look: Status, with_words: bool) -> Response {
    let t = Tokens::get(ui.ctx());
    let (fg, bg) = match look {
        Status::Ready => (t.success, t.success_soft),
        Status::NeedsYou => (t.warning, t.warning_soft),
        Status::Stopped | Status::New => (t.text_dim, t.raised),
        Status::Inspecting | Status::Building | Status::Checking => (t.accent_ink, t.accent_soft),
    };
    let words = tr(label);
    let size = Vec2::new(pill_width(ui, &words, with_words), ControlSize::Small.height());
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::hover());
    ui.painter().rect_filled(rect, rect.height() / 2.0, bg);
    let icon_at = if with_words { egui::pos2(rect.left() + theme::space::SM + theme::icon::SM / 2.0, rect.center().y) } else { rect.center() };
    icons::paint(ui, egui::Rect::from_center_size(icon_at, Vec2::splat(theme::icon::SM)), status_icon(label, look), theme::icon::SM, fg);
    if with_words {
        let g = widgets::label_galley(ui, &words, theme::LABEL, fg);
        let x = rect.left() + theme::space::SM + theme::icon::SM + theme::space::XS;
        ui.painter().galley_with_override_text_color(egui::pos2(x, rect.center().y - g.size().y / 2.0), g, fg);
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &words));
    ui.ctx().accesskit_node_builder(resp.id, |n| n.set_live(egui::accesskit::Live::Polite));
    if with_words { resp } else { resp.tip(Tip::titled(words)) }
}

/// The icon beside a status's words (`make::status_of`'s label and look).
fn status_icon(label: &str, look: Status) -> &'static str {
    match (label, look) {
        ("Waiting", _) => crate::icons::Meaning::Waiting.icon(),
        (_, Status::NeedsYou) => crate::icons::Meaning::NeedsYou.icon(),
        (_, Status::Ready) => crate::icons::Meaning::Passed.icon(),
        (_, Status::Stopped) => crate::icons::Meaning::Stop.icon(),
        (_, Status::New) => "sparkles",
        (_, Status::Inspecting) => "scan-search",
        (_, Status::Building) => "hammer",
        (_, Status::Checking) => "list-checks",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widths() -> Widths {
        Widths { fixed: 300.0, status_words: 90.0, status_icon: 24.0, more_words: 90.0, more_icon: 32.0 }
    }

    /// With room, everything keeps its words; with less, More gives up its words before the
    /// status does, and neither does while the name still has its least.
    #[test]
    fn the_buttons_keep_their_words_until_the_name_is_as_short_as_it_gets() {
        let w = widths();
        let all = w.fixed + w.status_words + w.more_words + NAME_MIN;
        assert_eq!(fit(all, &w), Fit { more_words: true, status_words: true }, "the name is cut first");
        let less = fit(all - 1.0, &w);
        assert!(!less.more_words && less.status_words, "then More shows only its icon: {less:?}");
        let least = fit(w.fixed + w.status_words + w.more_icon + NAME_MIN - 1.0, &w);
        assert!(!least.more_words && !least.status_words, "then the status: {least:?}");
        assert_eq!(fit(all * 3.0, &w), fit(all, &w), "more room changes nothing");
    }
}
