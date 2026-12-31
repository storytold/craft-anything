//! "Try next" (R2.14): once a build has finished, up to three next requests the person can pick,
//! so an empty prompt box isn't the only way on. The engine decides them (`rounds::suggested`,
//! which `project_rounds_list` returns too): for each requirement the last check found unmet, a
//! request to make it true, then the builder's own proposals, shown as the builder wrote them.
//!
//! They are one line in "Needs you" (`crate::needs_you`): "Try next", a chip for each, and a
//! button that puts them away. They show only while no build runs, nothing waits on the person
//! and the prompt box is empty. A chip writes its request into the prompt box and gives it the
//! keyboard; nothing is sent. Nor do they show while requests are queued for after the build: the
//! person has already said what comes next. Sending anything, typing in the box or the close button puts them
//! away until a newer round, kept per project in [`crate::state::UiState::try_next_put_away`].

use crate::CraftApp;
use crate::i18n::{tr, trf};
use crate::icons::{self, Meaning};
use crate::theme::{self, ControlSize, Tokens};
use crate::tooltip::Hover as _;
use crate::widgets;
use craft_anything_engine::workspace::Workspace;
use craft_anything_engine::workspace::rounds::{self, Suggestion, SuggestionSource};
use egui::{Response, Sense, Ui, Vec2};
use std::path::Path;

/// The newest round the project has recorded, which the suggestions belong to (0 before any); its
/// rounds are read when they aren't known yet.
fn latest_round(app: &mut CraftApp, root: &Path) -> u32 {
    crate::project_side::load_rounds(app, root);
    app.rounds.get(root).and_then(|r| r.as_ref().ok()?.last()).map_or(0, |r| r.round)
}

/// The suggestions to show in the open project now: none while a build runs, while something
/// waits on the person (`waiting`), while the prompt box holds anything or asks questions, while
/// the person has lined up what comes next (`crate::follow_ups`), and once they were put away for
/// the newest round.
pub fn shown(app: &mut CraftApp, ws: &Workspace, waiting: bool) -> Vec<Suggestion> {
    let typed = !app.state.project_input.trim().is_empty() || !app.state.project_attachments.is_empty();
    if waiting || typed || app.state.just_ask || app.running() || !crate::follow_ups::items(app, &ws.root).is_empty() {
        return Vec::new();
    }
    let round = latest_round(app, &ws.root);
    if app.state.try_next_put_away.get(&ws.root) == Some(&round) {
        return Vec::new();
    }
    let latest = app.rounds.get(&ws.root).and_then(|r| r.as_ref().ok()).and_then(|r| r.last());
    rounds::suggested(latest, &ws.manifest.checks)
}

/// Puts the project's suggestions away until a newer round is recorded.
pub fn put_away(app: &mut CraftApp, root: &Path) {
    let round = latest_round(app, root);
    app.state.try_next_put_away.insert(root.to_path_buf(), round);
}

/// The words a suggestion puts in the prompt box: an unmet requirement as the goal, in the
/// person's language, with what the check found in brackets after it; the builder's proposal as
/// it wrote it (never translated).
pub fn request(s: &Suggestion) -> String {
    match (s.source, &s.requirement, &s.finding) {
        (SuggestionSource::UnmetRequirement, Some(goal), Some(found)) => {
            trf("Make this true: {requirement} (now: {finding})", &[("requirement", goal), ("finding", found)])
        }
        (SuggestionSource::UnmetRequirement, Some(goal), None) => trf("Make this true: {requirement}", &[("requirement", goal)]),
        _ => s.text.clone(),
    }
}

/// What the person did on the line this frame.
#[derive(Default)]
pub struct Picked {
    /// A chip's request, for the prompt box.
    pub request: Option<String>,
    /// The close button was pressed.
    pub put_away: bool,
}

/// The line: a label with its icon, a chip for each suggestion, wrapping, and a button that puts
/// them away, pinned to the end of the first line (as a notice's dismiss button is), so it stays
/// put however the chips wrap. `focus`: the keyboard was asked to come to the first chip.
pub fn line(ui: &mut Ui, list: &[Suggestion], focus: bool, t: &Tokens) -> Picked {
    let mut out = Picked::default();
    let hint = tr("Puts this request in the prompt box, to change and send.");
    let gap = theme::space::XS;
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(gap);
        // The chips wrap in the room left of the close button.
        let room = (ui.available_width() - ControlSize::Small.height() - gap).max(0.0);
        ui.allocate_ui_with_layout(Vec2::new(room, 0.0), egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_width(room);
            ui.horizontal_wrapped(|ui| {
                ui.set_row_height(ControlSize::Small.height());
                icons::show(ui, Meaning::Suggestion.icon(), theme::icon::SM, t.text_dim);
                ui.label(egui::RichText::new(tr("Try next")).font(theme::medium(theme::SMALL)).color(t.text_dim));
                ui.add_space(gap);
                // Each chip is placed straight in the line (a scope of its own would never wrap),
                // and is at most as wide as the room, so it goes to a line of its own before it
                // is cut.
                for (i, s) in list.iter().enumerate() {
                    let words = request(s);
                    let chip = chip(ui, &words, &hint, room, t);
                    if focus && i == 0 {
                        chip.request_focus();
                    }
                    if chip.clicked() {
                        out.request = Some(words);
                    }
                }
            });
        });
        out.put_away = icons::button(ui, Meaning::Close.icon(), ControlSize::Small, false, "Hide these suggestions").clicked();
    });
    out
}

/// One suggestion: a small secondary button with its words on one line, cut short with "…" when
/// the line is too narrow (the whole request then in its tooltip). Its name is its whole request.
fn chip(ui: &mut Ui, words: &str, hint: &str, line_width: f32, t: &Tokens) -> Response {
    let size = ControlSize::Small;
    let pad = size.pad_x();
    let room = (line_width - 2.0 * pad).max(0.0);
    let galley = egui::WidgetText::from(theme::label_text(words, size.text()).color(t.text)).into_galley(
        ui,
        Some(egui::TextWrapMode::Truncate),
        room,
        egui::FontSelection::Default,
    );
    let wanted = Vec2::new(galley.size().x + 2.0 * pad, (galley.size().y + theme::space::SM).max(size.height()));
    let (rect, resp) = ui.allocate_exact_size(wanted, Sense::click());
    let h = widgets::hover_t(ui, &resp);
    let fill = if resp.is_pointer_button_down_on() { t.pressed } else { theme::mix(t.field, t.hover, h) };
    ui.painter().rect(rect, t.radius, fill, egui::Stroke::new(1.0, theme::mix(t.card_border, t.field_border, h)), egui::StrokeKind::Inside);
    let at = egui::pos2(rect.left() + pad, rect.center().y - galley.size().y / 2.0);
    let cut = galley.elided;
    ui.painter().galley_with_override_text_color(at, galley, t.text);
    widgets::focus_ring(ui, &resp, rect);
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, words));
    let hint = hint.to_string();
    ui.ctx().accesskit_node_builder(resp.id, |n| n.set_description(hint));
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if cut { resp.tip(words) } else { resp }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unmet(finding: Option<&str>) -> Suggestion {
        Suggestion {
            text: "Make this true: /about doesn't scroll sideways at 390 px".into(),
            source: SuggestionSource::UnmetRequirement,
            requirement: Some("/about doesn't scroll sideways at 390 px".into()),
            finding: finding.map(String::from),
        }
    }

    #[test]
    fn a_requirement_is_worded_by_the_app_and_a_proposal_is_kept_as_written() {
        let alone = request(&unmet(None));
        assert!(alone.contains("/about doesn't scroll sideways at 390 px"), "the requirement's own words: {alone}");
        let with = request(&unmet(Some("it's 412 px wide")));
        let goal = with.find("/about doesn't scroll").unwrap_or(usize::MAX);
        let found = with.find("(now: it's 412 px wide)").unwrap_or(0);
        assert!(goal < found, "the goal, then what was found in brackets: {with}");
        let proposal = Suggestion { text: "Ajoute un pied de page".into(), source: SuggestionSource::Builder, requirement: None, finding: None };
        assert_eq!(request(&proposal), "Ajoute un pied de page", "the builder's words, as written");
    }
}
