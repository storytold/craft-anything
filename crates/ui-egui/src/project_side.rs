//! A project's side panel (R2.14), in tabs: Overview, Checks and what the person kept, the starred
//! messages (`crate::stars`) and the saved selections (`crate::selections`), and in Advanced mode
//! the conversation's outline (`crate::outline`).
//!
//! **Overview**: the four steps as a stepper with one line on what is happening now, how long this
//! build has run, and a warning when the builder has said nothing for a while; the likeness, large,
//! with its history across checks; four tiles (rounds, files changed, time, cost); then the
//! project's tokens and plan limits, where it came from, and what else there is to do with it.
//!
//! **Checks**: one entry per round, newest first and open, the others folded to one line: the
//! original and the build in one frame with a divider to swipe between them, the requirements met
//! and not, and what the builder says changed, checked against the files.
//!
//! The rounds come from the project's `rounds.json`, read as `project_rounds_list` reads it, when
//! the project is first shown and again when it is reopened or one of its rounds ends; never on
//! every frame. A project from before rounds were recorded shows what its checks have.

use crate::i18n::{tr, trf};
use crate::icons::Meaning;
use crate::motion::{self, Motion};
use crate::project::Thumb;
use crate::state::{FeedItem, SideTab};
use crate::theme::{self, ControlSize, Tokens};
use crate::tooltip::{Hover as _, Tip};
use crate::{CraftApp, icons, widgets};
use craft_anything_ai::rebuild::Step;
use craft_anything_engine::workspace::rounds::{self, ListVerdict, RoundEnd, RoundRecord};
use craft_anything_engine::workspace::{CheckResult, Workspace};
use egui::{Id, Rect, RichText, Sense, Ui, Vec2, pos2, vec2};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// How long the builder may say nothing while it builds before the panel says it may be stuck.
/// The feed's own note comes at a minute; a step that runs three minutes without a word (a
/// long install says what it does) is rare enough to be worth a look.
pub const STALL_AFTER: Duration = Duration::from_secs(180);
/// How far one press of Left or Right moves the divider between the two pictures, in percent.
const SWIPE_STEP: f64 = 5.0;
/// The likeness chart's height.
const SPARK_HEIGHT: f32 = 44.0;
/// The tallest the two pictures are shown.
const PICTURE_HEIGHT: f32 = 260.0;
/// The likeness, large.
const BIG: f32 = 30.0;
/// A tile's number.
const TILE_VALUE: f32 = theme::LEAD;

/// The side panel: its tabs, and what the chosen one shows.
pub fn show(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    load_rounds(app, &ws.root);
    // The scroll bar's room, with a gap beside the content, is set aside by the scroll area
    // (`theme::SCROLL_ROOM`).
    ui.add_space(theme::space::XS);
    // The outline is Advanced mode's: in Simple mode its tab isn't there, and the panel shows the
    // Overview in its place.
    let tabs: Vec<_> = TABS.into_iter().filter(|(tab, _)| *tab != SideTab::Outline || !app.beginner()).collect();
    if !tabs.iter().any(|(x, _)| *x == app.state.side_tab) {
        app.state.side_tab = SideTab::Overview;
    }
    tab_row(ui, &tabs, &mut app.state.side_tab);
    ui.add_space(theme::space::LG);
    match app.state.side_tab {
        SideTab::Overview => overview(app, ui, ws),
        SideTab::Checks => checks(app, ui, ws),
        SideTab::Outline => crate::outline::show(app, ui, ws),
        SideTab::Saved => crate::selections::tab(app, ui, ws),
    }
    ui.add_space(theme::space::LG);
}

/// Reads the project's rounds when they aren't known yet (first shown, reopened, or a round
/// ended); never on every frame.
pub(crate) fn load_rounds(app: &mut CraftApp, root: &Path) {
    if !app.rounds.contains_key(root) {
        #[cfg(test)]
        crate::frame_time_tests::count(crate::frame_time_tests::Work::Read);
        let read = rounds::read(root).map(Arc::new).map_err(|e| e.for_people());
        app.rounds.insert(root.to_path_buf(), read);
    }
}

// ---- tabs -------------------------------------------------------------------------------------

/// Every tab, in order, as their keys number them. The outline is Advanced mode's only.
const TABS: [(SideTab, &str); 4] =
    [(SideTab::Overview, "gauge"), (SideTab::Checks, "list-checks"), (SideTab::Outline, Meaning::Outline.icon()), (SideTab::Saved, Meaning::Saved.icon())];

/// A tab's name, translated.
fn tab_name(tab: SideTab) -> String {
    match tab {
        SideTab::Overview => tr("Overview"),
        SideTab::Checks => tr("Checks"),
        SideTab::Outline => tr("Outline"),
        SideTab::Saved => tr("Saved"),
    }
}

/// The id of `tab`'s tab: where the keyboard lands in the side panel (`crate::keys`).
pub(crate) fn tab_focus_id(tab: SideTab) -> Id {
    Id::unique(("side-tab", tab))
}

/// The command that shows `tab`, whose keys its tooltip gives.
fn tab_command(tab: SideTab) -> crate::palette::AppCommand {
    match tab {
        SideTab::Overview => crate::palette::AppCommand::SideOverview,
        SideTab::Checks => crate::palette::AppCommand::SideChecks,
        SideTab::Outline => crate::palette::AppCommand::SideOutline,
        SideTab::Saved => crate::palette::AppCommand::SideSaved,
    }
}

/// How every tab is shown: all of them the same way, never mixed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TabForm {
    IconAndWord,
    Word,
    /// The last resort: each tab keeps its name for screen readers and in its tooltip.
    Icon,
}

/// The form the tabs take in a row `room` wide, and how wide each one is, given their names'
/// widths and the least room a word alone keeps each side (`pad`). Words are kept over icons, so
/// the icon goes first and the word only when even it alone doesn't fit; and the words over tabs
/// of one width, so where four words don't fit four equal tabs, each tab is as wide as its word
/// needs.
pub(crate) fn tab_forms(names: &[f32], room: f32, pad: f32) -> (TabForm, Vec<f32>) {
    let n = names.len().max(1) as f32;
    let equal = vec![room / n; names.len()];
    let widest = names.iter().copied().fold(0.0, f32::max);
    let word_pad = 2.0 * pad;
    let left = room - names.iter().sum::<f32>() - n * word_pad;
    if widest <= room / n - 2.0 * theme::space::SM - theme::icon::SM - theme::space::XS {
        (TabForm::IconAndWord, equal)
    } else if widest <= room / n - word_pad {
        (TabForm::Word, equal)
    } else if left >= 0.0 {
        (TabForm::Word, names.iter().map(|w| w + word_pad + left / n).collect())
    } else {
        (TabForm::Icon, equal)
    }
}

/// The tabs on a sunken track, the chosen one a lighter card on it, as the app's switches look.
/// A tab list: the arrow keys (and Home, End) move between the tabs and pick the one they reach.
fn tab_row(ui: &mut Ui, tabs: &[(SideTab, &'static str)], tab: &mut SideTab) {
    let size = ControlSize::Medium;
    let (height, pad, icon) = (size.height(), 4.0, theme::icon::SM);
    let width = ui.available_width();
    let at = tabs.iter().position(|(x, _)| x == tab).unwrap_or_default();
    let mut picked = None;
    let list = ui.scope_builder(egui::UiBuilder::new().id_salt("side-tabs"), |ui| {
        let (rect, _) = ui.allocate_exact_size(vec2(width, height), Sense::hover());
        ui.painter().add(widgets::segment_track(ui, rect, 1.0));
        let ink = Tokens::get(ui.ctx()).text;
        let room = rect.width() - 2.0 * pad;
        let measured = |text: f32, pad: f32| {
            let names: Vec<f32> = tabs.iter().map(|(which, _)| widgets::label_galley(ui, &tab_name(*which), text, ink).size().x).collect();
            tab_forms(&names, room, pad)
        };
        // Smaller words before crowded ones, and crowded ones before none.
        let (mut text, (mut form, mut widths)) = (size.text(), measured(size.text(), theme::space::SM));
        for pad in [theme::space::SM, theme::space::XS] {
            if form == TabForm::Icon {
                text = ControlSize::Small.text();
                (form, widths) = measured(text, pad);
            }
        }
        let before = |i: usize| widths.iter().take(i).sum::<f32>();
        let width_of = |i: usize| widths.get(i).copied().unwrap_or_default();
        let slid = motion::slide(ui.ctx(), Id::unique("side-tab-card"), before(at), Motion::Segment);
        let card_w = motion::slide(ui.ctx(), Id::unique("side-tab-card-width"), width_of(at), Motion::Segment);
        let card = Rect::from_min_size(pos2(rect.left() + pad + slid, rect.top() + pad), vec2(card_w, height - 2.0 * pad));
        ui.painter().add(widgets::segment_card(ui, card, 1.0));
        for (i, (which, glyph)) in tabs.iter().enumerate() {
            let seg = Rect::from_min_size(pos2(rect.left() + pad + before(i), rect.top() + pad), vec2(width_of(i), height - 2.0 * pad));
            let resp = ui.interact(seg, tab_focus_id(*which), Sense::click());
            let name = tab_name(*which);
            let on = i == at;
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Tab, true, &name));
            // A tab is selected, not pressed: screen readers say "selected" for it.
            ui.ctx().accesskit_node_builder(resp.id, |n| n.set_selected(on));
            let ink = widgets::segment_ink(ui, &resp, on);
            match form {
                TabForm::IconAndWord | TabForm::Word => {
                    let g = widgets::label_galley(ui, &name, text, ink);
                    let lead = if form == TabForm::IconAndWord { icon + theme::space::XS } else { 0.0 };
                    let content = lead + g.size().x;
                    let left = seg.center().x - content.min(seg.width()) / 2.0;
                    if form == TabForm::IconAndWord {
                        icons::paint(ui, Rect::from_min_size(pos2(left, seg.center().y - icon / 2.0), Vec2::splat(icon)), glyph, icon, ink);
                    }
                    let text_at = pos2(left + lead, seg.center().y - g.size().y / 2.0);
                    ui.painter().with_clip_rect(seg.intersect(ui.clip_rect())).galley_with_override_text_color(text_at, g, ink);
                }
                TabForm::Icon => icons::paint(ui, Rect::from_center_size(seg.center(), Vec2::splat(icon)), glyph, icon, ink),
            }
            widgets::focus_ring(ui, &resp, seg);
            let resp = resp.tip(Tip::titled(name.as_str()).command(tab_command(*which)));
            if resp.clicked() {
                picked = Some(i);
            }
            // Once a key moved the keyboard this frame, the tab it moved to doesn't read the
            // same key again.
            if resp.has_focus() && picked.is_none() {
                ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
                let last = tabs.len() - 1;
                let to = ui.input(|inp| {
                    if inp.key_pressed(egui::Key::ArrowRight) {
                        Some(if i == last { 0 } else { i + 1 })
                    } else if inp.key_pressed(egui::Key::ArrowLeft) {
                        Some(if i == 0 { last } else { i - 1 })
                    } else if inp.key_pressed(egui::Key::Home) {
                        Some(0)
                    } else if inp.key_pressed(egui::Key::End) {
                        Some(last)
                    } else {
                        None
                    }
                });
                if let Some(to) = to {
                    picked = Some(to);
                    ui.memory_mut(|m| m.request_focus(tab_focus_id(tabs[to].0)));
                }
            }
        }
        ui.unique_id()
    });
    let r = list.response.rect;
    ui.ctx().accesskit_node_builder(list.inner, |n| {
        n.set_role(egui::accesskit::Role::TabList);
        n.set_label(tr("Side panel"));
        n.set_bounds(egui::accesskit::Rect { x0: r.min.x.into(), y0: r.min.y.into(), x1: r.max.x.into(), y1: r.max.y.into() });
    });
    if let Some((x, _)) = picked.and_then(|i| tabs.get(i)) {
        *tab = *x;
    }
}

// ---- what the panel works out (pure, tested) ---------------------------------------------------

/// The likeness of each check that was compared, in order: its number and how alike.
pub(crate) fn likeness_history(checks: &[CheckResult]) -> Vec<(u32, f64)> {
    checks.iter().filter_map(|c| c.similarity.filter(|s| s.is_finite()).map(|s| (c.shown_number(), s.clamp(0.0, 100.0)))).collect()
}

/// How much the likeness moved at the last check, in the whole points shown; `None` before two.
pub(crate) fn likeness_change(history: &[(u32, f64)]) -> Option<i64> {
    let [.., (_, before), (_, now)] = history else { return None };
    Some(now.round() as i64 - before.round() as i64)
}

/// Whether to warn that the builder may be stuck: it is building (`quiet` is how long since it last
/// said anything), has said nothing for `after`, and isn't waiting for the person's answer.
pub(crate) fn stalled(quiet: Option<Duration>, after: Duration, waiting_for_person: bool) -> bool {
    !waiting_for_person && quiet.is_some_and(|q| q >= after)
}

/// The most checks the chart's tooltip gives a row each.
const MOST_CHECK_ROWS: usize = 8;

/// One of the Overview's four tiles.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Tile {
    pub icon: &'static str,
    pub value: String,
    pub label: String,
    /// Under the label, faint: what the number covers.
    pub note: Option<String>,
    /// Its tooltip, under the label.
    pub tip: Tip,
}

/// The highest round number a project has, from its records or, before rounds were recorded,
/// from its checks.
fn rounds_so_far(records: &[RoundRecord], checks: &[CheckResult]) -> u32 {
    records.last().map_or(0, |r| r.round).max(checks.iter().map(|c| c.round).max().unwrap_or(0))
}

/// The Rounds tile. While a build this app started is going (`this_run`: when it began, in ms,
/// and how many rounds of fixes it may take after its first), the round under way of the most
/// the build loop runs; else every round so far.
///
/// The loop (`ai::rebuild`) builds once, checks, and sends the builder back to fix what the
/// check found at most `max_rounds` times, so a build runs up to `max_rounds + 1` rounds. Notes
/// sent while it builds start rounds of their own beyond that, so the most grows to the round
/// under way rather than reading "8 of 7".
pub(crate) fn rounds_tile(records: &[RoundRecord], checks: &[CheckResult], this_run: Option<(u64, u32)>) -> Tile {
    match this_run {
        Some((began_ms, fixes)) => {
            let done = records.iter().filter(|r| r.started_ms >= began_ms).count();
            let now = u32::try_from(done).unwrap_or(u32::MAX).saturating_add(1);
            let most = fixes.saturating_add(1).max(now);
            Tile {
                icon: Meaning::Round.icon(),
                value: trf("{n} of {most}", &[("n", &now.to_string()), ("most", &most.to_string())]),
                label: tr("Round"),
                note: Some(tr("this build")),
                tip: trf(
                    "The round under way in this build. A build is the first version and up to {fixes} rounds of fixes (Settings, Builds); it stops sooner once it is good enough, and notes you send add rounds.",
                    &[("fixes", &fixes.to_string())],
                )
                .into(),
            }
        }
        None => Tile {
            icon: Meaning::Round.icon(),
            value: rounds_so_far(records, checks).to_string(),
            label: tr("Rounds"),
            note: None,
            tip: tr("Each round is the builder's turn and the check after it.").into(),
        },
    }
}

/// The Files tile: the files the last round the builder worked in changed.
pub(crate) fn files_tile(records: &[RoundRecord]) -> Tile {
    let latest = records.iter().rev().find(|r| r.builder_worked);
    let (value, tip) = match latest {
        None => ("—".to_string(), tr("Recorded from the next build.").into()),
        Some(r) => match &r.files {
            None => ("—".to_string(), r.files_not_counted.clone().unwrap_or_else(|| tr("The files weren't counted in that round.")).into()),
            Some(f) => (
                f.total().to_string(),
                Tip::default()
                    .row(tr("Files added"), f.added.to_string())
                    .row(tr("Files edited"), f.modified.to_string())
                    .row(tr("Files removed"), f.removed.to_string())
                    .row(tr("Lines added"), f.lines_added.to_string())
                    .row(tr("Lines removed"), f.lines_removed.to_string()),
            ),
        },
    };
    Tile { icon: "file-code", value, label: tr("Files changed"), note: latest.map(|_| tr("last round")), tip }
}

/// The Time and Cost tiles, from the project's usage record (every build, the one going now too).
pub(crate) fn usage_tiles(clock: Option<&crate::usage::ProjectClock>) -> [Tile; 2] {
    let clock = clock.filter(|c| c.shown());
    let tip = clock.map_or_else(|| tr("Nothing has been built yet.").into(), |c| c.tip("Every build of this project."));
    let time = Tile {
        icon: crate::icons::Meaning::Time.icon(),
        value: clock.map_or_else(|| "—".into(), crate::usage::ProjectClock::time_words),
        label: tr("Time spent"),
        note: None,
        tip: tip.clone(),
    };
    let cost = match clock.and_then(crate::usage::ProjectClock::cost) {
        Some(c) => Tile { icon: crate::icons::Meaning::Cost.icon(), value: c.value, label: tr(c.label), note: None, tip },
        None => Tile {
            icon: crate::icons::Meaning::Cost.icon(),
            value: "—".into(),
            label: tr("AI cost"),
            note: None,
            tip: tr("The builder hasn't reported a price, so the cost isn't known.").into(),
        },
    };
    [time, cost]
}

/// "just now", "12 min ago", "3 h ago", "2 d ago".
pub(crate) fn ago(now_ms: u64, at_ms: u64) -> String {
    let s = now_ms.saturating_sub(at_ms) / 1000;
    match s {
        0..60 => tr("just now"),
        60..3600 => trf("{n} min ago", &[("n", &(s / 60).to_string())]),
        3600..86_400 => trf("{n} h ago", &[("n", &(s / 3600).to_string())]),
        _ => trf("{n} d ago", &[("n", &(s / 86_400).to_string())]),
    }
}

/// One entry of the Checks tab: a round, its record when it has one, and its checks.
#[derive(Debug)]
pub(crate) struct Entry<'a> {
    pub round: u32,
    pub record: Option<&'a RoundRecord>,
    pub checks: Vec<&'a CheckResult>,
}

/// The Checks tab's entries, newest first: one per recorded round, or, for a project from before
/// rounds were recorded, one per round of its checks.
pub(crate) fn entries<'a>(records: &'a [RoundRecord], checks: &'a [CheckResult]) -> Vec<Entry<'a>> {
    let of = |round: u32| checks.iter().filter(|c| c.round == round).collect::<Vec<_>>();
    if !records.is_empty() {
        return records
            .iter()
            .rev()
            .map(|r| Entry { round: r.round, record: Some(r), checks: r.check.as_ref().map(|c| of(c.round)).unwrap_or_default() })
            .collect();
    }
    let mut rounds: Vec<u32> = checks.iter().map(|c| c.round).collect();
    rounds.sort_unstable();
    rounds.dedup();
    rounds.into_iter().rev().map(|round| Entry { round, record: None, checks: of(round) }).collect()
}

/// Where a check keeps the original's picture and the build's: a website's start page at the
/// first width it is compared at, or an app's window. `None` for a check that compares no pictures.
pub(crate) fn picture_paths(ws: &Workspace, c: &CheckResult, width: u32) -> Option<(PathBuf, PathBuf)> {
    if c.check == CheckResult::WEB_VISUAL {
        let dir = c.pages.first().map_or("", |p| p.dir.as_str());
        let shot = format!("screenshot-{width}.png");
        return Some((ws.capture_dir().join(dir).join(&shot), ws.checks_dir().join(format!("round-{}", c.round)).join(dir).join(&shot)));
    }
    c.similarity?;
    let built = c.artifacts.iter().find(|a| a.extension().is_some_and(|e| e.eq_ignore_ascii_case("png")))?;
    Some((ws.capture_dir().join("window.png"), ws.root.join(built)))
}

// ---- Overview ---------------------------------------------------------------------------------

fn overview(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    stage(app, ui, ws);
    ui.add_space(theme::space::LG);
    likeness(app, ui, ws);
    ui.add_space(theme::space::LG);
    tiles(app, ui, ws);
    ui.add_space(theme::space::SM);
    if crate::project::usage_details(app, ui, ws) {
        app.reset_usage(&ws.root);
    }
    ui.add_space(theme::space::XL);
    crate::project::side_details(app, ui, ws);
}

/// The step icons, in [`Step::ALL`]'s order.
fn step_icon(s: Step) -> &'static str {
    match s {
        Step::Study => "scan-search",
        Step::Build => "hammer",
        Step::Check => "list-checks",
        Step::Done => "rocket",
    }
}

/// The four steps, the current one emphasised; under them what is happening now and for how long,
/// and the stall warning.
fn stage(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    let t = Tokens::get(ui.ctx());
    let current = crate::project::current_step(app, ws);
    let live = current.is_some_and(|(_, live)| live);
    let idx = current.and_then(|(c, _)| Step::ALL.iter().position(|s| *s == c));
    let running = app.running();
    widgets::card(&t).inner_margin(theme::pad::ROW).show(ui, |ui| {
        ui.set_width(ui.available_width());
        widgets::caption(ui, "Progress");
        ui.add_space(theme::space::SM);
        let n = Step::ALL.len() as f32;
        let col = ui.available_width() / n;
        let dot = 26.0;
        let labels: Vec<_> = Step::ALL.iter().map(|s| ui.painter().layout(tr(s.label()), theme::medium(theme::CAPTION), t.text, col - 2.0)).collect();
        let label_h = labels.iter().map(|g| g.size().y).fold(0.0, f32::max);
        let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), dot + theme::space::XS + label_h), Sense::hover());
        let reduced = motion::reduced(ui.ctx());
        for (i, (s, g)) in Step::ALL.iter().zip(labels).enumerate() {
            let (done, now, here) = match idx {
                Some(c) if *s == Step::Done && c == i => (true, false, false),
                Some(c) => (i < c, i == c && live, i == c && !live),
                None => (false, false, false),
            };
            let cx = row.left() + col * (i as f32 + 0.5);
            let marker = Rect::from_center_size(pos2(cx, row.top() + dot / 2.0), Vec2::splat(dot));
            // The line to the next step: ink once this step is done, a hairline before that.
            if i + 1 < Step::ALL.len() {
                let colour = if done { t.text_dim } else { t.separator };
                ui.painter().hline(marker.right() + 2.0..=marker.left() + col - 2.0, marker.center().y, egui::Stroke::new(1.0, colour));
            }
            let r = dot / 2.0;
            let (ink, label_ink) = if done {
                ui.painter().rect_filled(marker, r, t.text);
                (t.canvas, t.text)
            } else if now {
                ui.painter().rect_filled(marker, r, t.accent);
                if !reduced {
                    let pulse = (motion::clock(ui.ctx()) as f32 * 2.5).sin().abs();
                    ui.painter().rect_stroke(
                        marker.expand(2.0 + pulse * 3.0),
                        r + 2.0 + pulse * 3.0,
                        egui::Stroke::new(1.0, t.accent.gamma_multiply(0.6 - pulse * 0.4)),
                        egui::StrokeKind::Outside,
                    );
                    motion::endless_at(ui, marker);
                }
                (t.on_accent, t.text)
            } else if here {
                ui.painter().rect(marker, r, t.card, egui::Stroke::new(1.5, t.accent), egui::StrokeKind::Inside);
                (t.accent_ink, t.text)
            } else {
                ui.painter().rect(marker, r, t.card, egui::Stroke::new(1.0, t.field_border), egui::StrokeKind::Inside);
                (t.text_faint, t.text_faint)
            };
            icons::paint(ui, marker, if done { crate::icons::Meaning::Chosen.icon() } else { step_icon(*s) }, theme::icon::SM, ink);
            let label_at = pos2(cx - g.size().x / 2.0, marker.bottom() + theme::space::XS);
            ui.painter().galley_with_override_text_color(label_at, g, label_ink);
            // Painted, so named for screen readers: "Build: Now". Where it stopped is the line
            // under the steps, said once.
            let state = if now {
                tr("Now")
            } else if done {
                tr("Done")
            } else {
                String::new()
            };
            let name = if state.is_empty() { tr(s.label()) } else { format!("{}: {state}", tr(s.label())) };
            let cell = Rect::from_min_size(pos2(row.left() + col * i as f32, row.top()), vec2(col, row.height()));
            let resp = ui.interact(cell, Id::unique(("side-step", i)), Sense::hover());
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
        }
        // What it is doing now, in the run's own words for its step, and for how long.
        if running {
            let mut done = app.state.feed.iter().rev().filter(|i| !crate::project::is_fresh_conversation_note(i));
            let words = done.find_map(|i| if let FeedItem::Step { text, .. } = i { Some(text.clone()) } else { None });
            let began = app.open_run().map(|r| r.started().elapsed());
            ui.add_space(theme::space::MD);
            ui.horizontal_top(|ui| {
                let clock = began.map(crate::usage::duration_words).unwrap_or_default();
                let clock_w = widgets::label_galley(ui, &clock, theme::SMALL, t.text_faint).size().x;
                ui.vertical(|ui| {
                    ui.set_max_width((ui.available_width() - clock_w - theme::space::SM).max(0.0));
                    if let Some(w) = words {
                        ui.add(egui::Label::new(RichText::new(w).color(t.text).size(theme::SMALL).line_height(Some(theme::leading(theme::SMALL)))).wrap());
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    let r = ui.label(RichText::new(&clock).font(theme::mono(theme::SMALL)).color(t.text_faint));
                    let name = trf("Running for {time}", &[("time", &clock)]);
                    ui.ctx().accesskit_node_builder(r.id, |n| n.set_label(name));
                });
            });
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        } else if let Some((s, false)) = current.filter(|(s, _)| *s != Step::Done) {
            ui.add_space(theme::space::SM);
            let line = format!("{}: {}", tr(s.label()), tr("Stopped here"));
            ui.label(RichText::new(line).color(t.text_dim).size(theme::SMALL));
        }
        let quiet = app.open_run().filter(|_| running).map(craft_anything_ai::rebuild::RebuildRun::quiet_for);
        if stalled(quiet, app.stall_after, app.asking.contains(&ws.root)) {
            let quiet = quiet.map(crate::usage::duration_words).unwrap_or_default();
            ui.add_space(theme::space::MD);
            let words = trf(
                "Nothing heard from the builder for {time}. It may be stuck: wait a little longer, or press Pause and tell it what to do.",
                &[("time", &quiet)],
            );
            crate::notice::Notice::warning(&words).announce().show(ui);
        }
    });
}

/// The likeness now, large, how it moved at the last check, and its history as a small chart.
fn likeness(app: &CraftApp, ui: &mut Ui, ws: &Workspace) {
    let t = Tokens::get(ui.ctx());
    let history = likeness_history(&ws.manifest.checks);
    let good = app.settings.build.good_enough;
    widgets::card(&t).inner_margin(theme::pad::ROW).show(ui, |ui| {
        ui.set_width(ui.available_width());
        widgets::caption(ui, "Likeness");
        let Some(&(_, now)) = history.last() else {
            ui.label(RichText::new(tr("No check yet")).color(t.text_faint).size(theme::SMALL));
            return;
        };
        ui.horizontal(|ui| {
            let shown = format!("{now:.0}%");
            let big = ui.label(RichText::new(&shown).font(theme::semibold(BIG)).color(t.text));
            let name = trf("Likeness: {n}", &[("n", &shown)]);
            ui.ctx().accesskit_node_builder(big.id, |n| n.set_label(name));
            if let Some(change) = likeness_change(&history) {
                let (glyph, ink, said) = match change {
                    c if c > 0 => ("arrow-up", t.success, trf("Up {n} since the check before", &[("n", &c.to_string())])),
                    c if c < 0 => ("arrow-down", t.danger, trf("Down {n} since the check before", &[("n", &c.unsigned_abs().to_string())])),
                    _ => ("minus", t.text_dim, tr("The same as the check before")),
                };
                let text = if change > 0 {
                    format!("+{change}")
                } else if change < 0 {
                    format!("−{}", change.unsigned_abs())
                } else {
                    "0".into()
                };
                let chip = ui
                    .horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = theme::space::XXS;
                        icons::show(ui, glyph, theme::icon::SM, ink);
                        ui.label(RichText::new(text).font(theme::medium(theme::SMALL)).color(ink));
                    })
                    .response;
                let chip = ui.interact(chip.rect, Id::unique(("likeness-change", &ws.root)), Sense::hover());
                chip.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &said));
                chip.tip(said);
            }
        });
        if history.len() > 1 {
            ui.add_space(theme::space::XS);
            sparkline(ui, &history, good, &t);
        }
    });
}

/// The likeness at each check, a line over a soft area, one point per check, the latest marked.
/// A drawn surface: an image to screen readers, its values in words.
fn sparkline(ui: &mut Ui, history: &[(u32, f64)], good: f64, t: &Tokens) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), SPARK_HEIGHT), Sense::hover());
    let inner = rect.shrink2(vec2(5.0, 5.0));
    let lo = history.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let hi = history.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    // At least ten points tall, so a small change doesn't look like a cliff.
    let mid = (lo + hi) / 2.0;
    let half = ((hi - lo) / 2.0).max(5.0);
    let (lo, hi) = (mid - half, mid + half);
    let n = history.len().max(2) - 1;
    let at = |i: usize, v: f64| pos2(inner.left() + inner.width() * i as f32 / n as f32, inner.bottom() - inner.height() * ((v - lo) / (hi - lo)) as f32);
    let points: Vec<egui::Pos2> = history.iter().enumerate().map(|(i, p)| at(i, p.1)).collect();
    let painter = ui.painter();
    // The good-enough bar, where it falls inside the chart.
    if (lo..=hi).contains(&good) {
        let y = at(0, good).y;
        painter.add(egui::Shape::dashed_line(&[pos2(inner.left(), y), pos2(inner.right(), y)], egui::Stroke::new(1.0, t.text_faint), 3.0, 3.0));
    }
    let mut area = egui::Mesh::default();
    let fill = t.accent.gamma_multiply(0.18);
    for w in points.windows(2) {
        let [a, b] = [w[0], w[1]];
        let base = area.vertices.len() as u32;
        for p in [a, b, pos2(b.x, rect.bottom()), pos2(a.x, rect.bottom())] {
            area.colored_vertex(p, fill);
        }
        area.add_triangle(base, base + 1, base + 2);
        area.add_triangle(base, base + 2, base + 3);
    }
    painter.add(egui::Shape::mesh(area));
    painter.add(egui::Shape::line(points.clone(), egui::Stroke::new(1.5, t.accent)));
    for p in &points[..points.len() - 1] {
        painter.circle_filled(*p, 2.5, t.accent);
    }
    if let Some(last) = points.last() {
        painter.circle(*last, 4.0, t.card, egui::Stroke::new(2.0, t.accent));
    }
    let values = history.iter().map(|(n, v)| trf("check {n}: {v}%", &[("n", &n.to_string()), ("v", &format!("{v:.0}"))])).collect::<Vec<_>>().join(", ");
    let name = tr("Likeness at each check");
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &name));
    let value = values.clone();
    ui.ctx().accesskit_node_builder(resp.id, |n| n.set_value(value));
    let good_words = trf("The dashed line is good enough: {n}%.", &[("n", &format!("{good:.0}"))]);
    // A row for each check, while they are few enough to read as a list.
    let tip = if history.len() <= MOST_CHECK_ROWS {
        history.iter().fold(Tip::titled(name), |tip, (n, v)| tip.row(trf("Check {n}", &[("n", &n.to_string())]), format!("{v:.0}%")))
    } else {
        Tip::titled(name).body(&values)
    };
    resp.tip(tip.note(good_words));
}

/// The four tiles, two by two, each an icon and a number with a short label; or, before anything
/// was built, one quiet line.
fn tiles(app: &CraftApp, ui: &mut Ui, ws: &Workspace) {
    let t = Tokens::get(ui.ctx());
    let records = app.rounds.get(&ws.root).and_then(|r| r.as_ref().ok()).map(|r| r.as_slice()).unwrap_or_default();
    let clock = app.usage.get(&ws.root);
    if records.is_empty() && ws.manifest.checks.is_empty() && !clock.is_some_and(crate::usage::ProjectClock::shown) {
        ui.add(
            egui::Label::new(RichText::new(tr("Rounds, files, time and cost show here once the first build starts.")).color(t.text_faint).size(theme::SMALL))
                .wrap(),
        );
        return;
    }
    let this_run = app.open_run().filter(|_| app.running()).map(|r| {
        (
            craft_anything_engine::inbox::now_ms().saturating_sub(u64::try_from(r.started().elapsed().as_millis()).unwrap_or(u64::MAX)),
            // What `run_options` gives the run, so the tile counts what the run loop will do.
            app.settings.build.max_rounds,
        )
    });
    let [time, cost] = usage_tiles(clock);
    let all = [rounds_tile(records, &ws.manifest.checks, this_run), files_tile(records), time, cost];
    let gap = theme::space::SM;
    let w = ((ui.available_width() - gap) / 2.0).floor();
    for (row, pair) in all.chunks(2).enumerate() {
        let key = Id::unique(("side-tile-row", row));
        let min_h = ui.data(|d| d.get_temp::<f32>(key)).unwrap_or(0.0);
        let mut tallest: f32 = 0.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for tile in pair {
                let r = tile_frame(ui, tile, w, min_h, &t);
                tallest = tallest.max(r);
            }
        });
        if (tallest - min_h).abs() > 0.5 {
            ui.data_mut(|d| d.insert_temp(key, tallest));
            ui.ctx().request_discard("a tile row changed height");
        }
        ui.add_space(gap);
    }
}

/// One tile, `w` wide and at least `min_h` tall; how tall its content needs it.
fn tile_frame(ui: &mut Ui, tile: &Tile, w: f32, min_h: f32, t: &Tokens) -> f32 {
    let pad = theme::pad::TIGHT;
    // The frame's 1-point border sits outside its margin, on both sides.
    let inner_w = w - f32::from(pad.left) - f32::from(pad.right) - 2.0;
    let mut needed = 0.0;
    let r = egui::Frame::new().fill(t.card).stroke(egui::Stroke::new(1.0, t.card_border)).corner_radius(t.r()).inner_margin(pad).show(ui, |ui| {
        ui.set_width(inner_w);
        ui.set_min_height((min_h - f32::from(pad.top) - f32::from(pad.bottom)).max(0.0));
        // The tiles sit in a row: each one's own content goes top to bottom.
        ui.vertical(|ui| {
            let top = ui.cursor().min.y;
            ui.spacing_mut().item_spacing.y = theme::space::XXS;
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = theme::space::XS;
                icons::show(ui, tile.icon, theme::icon::SM, t.icon);
                ui.add(
                    egui::Label::new(RichText::new(&tile.label).color(t.text_dim).size(theme::CAPTION).line_height(Some(theme::leading(theme::CAPTION))))
                        .wrap(),
                );
            });
            ui.add(egui::Label::new(RichText::new(&tile.value).font(theme::semibold(TILE_VALUE)).color(t.text)).wrap());
            if let Some(note) = &tile.note {
                ui.add(egui::Label::new(RichText::new(note).color(t.text_faint).size(theme::CAPTION)).wrap());
            }
            needed = ui.cursor().min.y - top;
        });
    });
    r.response.tip(tile.tip.clone().title(tile.label.as_str()));
    needed + f32::from(pad.top) + f32::from(pad.bottom)
}

// ---- Checks -----------------------------------------------------------------------------------

fn checks(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    let read = app.rounds.get(&ws.root).cloned().unwrap_or(Ok(Arc::default()));
    let records = match read {
        Ok(r) => r,
        Err(why) => {
            crate::notice::Notice::warning(&why).show(ui);
            ui.add_space(theme::space::SM);
            Arc::default()
        }
    };
    let list = entries(&records, &ws.manifest.checks);
    if list.is_empty() {
        widgets::empty_state(ui, "list-checks", "No checks yet", "Each round is listed here after its check.");
        return;
    }
    if records.is_empty() {
        crate::notice::Notice::info(&tr("What changed in each round is recorded from the next build.")).show(ui);
        ui.add_space(theme::space::SM);
    }
    let now = craft_anything_engine::inbox::now_ms();
    for (i, entry) in list.iter().enumerate() {
        ui.push_id(("side-round", entry.round, entry.record.is_some()), |ui| round_entry(app, ui, ws, entry, i == 0, now));
        ui.add_space(theme::space::SM);
    }
}

/// An icon and words, wrapping beside it.
fn note(ui: &mut Ui, glyph: &str, ink: egui::Color32, words: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing.x = theme::space::XS;
        icons::show(ui, glyph, theme::icon::SM, ink);
        ui.add(egui::Label::new(RichText::new(words).color(t.text_dim).size(theme::SMALL).line_height(Some(theme::leading(theme::SMALL)))).wrap())
    })
    .inner
}

/// The likeness an entry's checks reached, when one compared.
fn entry_likeness(entry: &Entry) -> Option<f64> {
    entry.checks.iter().rev().find_map(|c| c.similarity)
}

/// One round: its line (number, likeness, when, how it ended), and open, its pictures, its
/// requirements and what changed.
fn round_entry(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, entry: &Entry, newest: bool, now: u64) {
    let t = Tokens::get(ui.ctx());
    let fold = Id::unique(("side-round-open", &ws.root, entry.round, entry.record.is_some()));
    let open = ui.data(|d| d.get_temp::<bool>(fold)).unwrap_or(newest);
    let (glyph, ink, how) = match entry.record.map(|r| &r.ended) {
        Some(RoundEnd::Failed { .. }) => (Meaning::Problem.icon(), t.danger, tr("stopped with a problem")),
        Some(RoundEnd::Stopped) => (Meaning::Pause.icon(), t.text_dim, tr("paused")),
        _ if entry.checks.iter().any(|c| !c.passed) => (Meaning::Failed.icon(), t.warning, tr("didn't work")),
        _ => (Meaning::Passed.icon(), t.success, tr("checked")),
    };
    let when = entry.record.map(|r| r.ended_ms).or_else(|| entry.checks.iter().map(|c| c.at_ms).max()).filter(|ms| *ms > 0).map(|ms| ago(now, ms));
    let title = trf("Round {n}", &[("n", &entry.round.to_string())]);
    let likeness = entry_likeness(entry).map(|s| format!("{s:.0}%"));
    widgets::card(&t).inner_margin(theme::pad::TIGHT).show(ui, |ui| {
        ui.set_width(ui.available_width());
        let head = ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::space::XS;
            icons::show(ui, if open { "chevron-down" } else { "chevron-right" }, theme::icon::XS, t.text_faint);
            ui.label(RichText::new(&title).font(theme::semibold(theme::SMALL)).color(t.text));
            if let Some(l) = &likeness {
                ui.label(RichText::new(l).font(theme::medium(theme::SMALL)).color(t.text));
            }
            if let Some(w) = &when {
                ui.label(RichText::new(w).size(theme::CAPTION).color(t.text_faint));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                icons::show(ui, glyph, theme::icon::SM, ink);
            });
        });
        let resp = ui.interact(head.response.rect, fold.with("head"), Sense::click());
        let name = [Some(title.clone()), likeness.map(|l| trf("{n} alike", &[("n", &l)])), when.clone(), Some(how.clone())]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(", ");
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &name));
        ui.ctx().accesskit_node_builder(resp.id, |n| n.set_expanded(open));
        widgets::focus_ring(ui, &resp, head.response.rect);
        let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand).tip(&how);
        if resp.clicked() {
            ui.data_mut(|d| d.insert_temp(fold, !open));
        }
        if !open {
            return;
        }
        ui.add_space(theme::space::SM);
        round_body(app, ui, ws, entry, &t);
    });
}

fn round_body(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, entry: &Entry, t: &Tokens) {
    if let Some(r) = entry.record {
        match &r.ended {
            RoundEnd::Failed { why } => {
                let words = trf("Stopped with a problem: {why}", &[("why", why)]);
                crate::notice::Notice::danger(&words).show(ui);
            }
            RoundEnd::Stopped => {
                note(ui, Meaning::Pause.icon(), t.text_dim, &tr("Paused part-way, before its check."));
            }
            RoundEnd::Checked => {}
        }
        if !r.builder_worked {
            note(
                ui,
                crate::icons::Meaning::Info.icon(),
                t.text_dim,
                &tr("The builder didn't work in this round: it checked a build an earlier run left unchecked."),
            );
        }
        if r.check.as_ref().is_some_and(|c| c.reused) {
            note(ui, crate::icons::Meaning::Info.icon(), t.text_dim, &tr("Nothing the check looks at had changed, so an earlier round's results stand."));
        }
    }
    if !entry.checks.is_empty() {
        pictures(app, ui, ws, entry);
        ui.add_space(theme::space::SM);
        requirements(ui, entry, t);
    }
    if let Some(r) = entry.record {
        ui.add_space(theme::space::SM);
        what_changed(ui, r, t);
    }
}

/// The original and the build, in one frame with a divider to swipe between them; or what there
/// is, and in words what isn't kept.
fn pictures(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, entry: &Entry) {
    let t = Tokens::get(ui.ctx());
    let width = app.settings.build.widths().first().copied().unwrap_or(1440);
    let Some((original, built)) = entry.checks.iter().find_map(|c| picture_paths(ws, c, width)) else {
        note(ui, crate::icons::Meaning::Info.icon(), t.text_dim, &tr("This round's check didn't compare pictures."));
        return;
    };
    let ctx = ui.ctx().clone();
    let (a, b) = (app.thumb(&ctx, &original), app.thumb(&ctx, &built));
    match (a, b) {
        (Thumb::Ready(a), Thumb::Ready(b)) => swipe(ui, &a, &b, Id::unique(("side-swipe", &ws.root, entry.round))),
        (Thumb::Loading, _) | (_, Thumb::Loading) => {
            ui.label(RichText::new(tr("Loading the pictures…")).color(t.text_faint).size(theme::SMALL));
        }
        (Thumb::Ready(a), Thumb::Missing) => {
            one_picture(ui, &a, "Original");
            note(
                ui,
                crate::icons::Meaning::Info.icon(),
                t.text_dim,
                &tr("The picture of your version from this check isn't kept, so there's nothing to compare."),
            );
        }
        (Thumb::Missing, Thumb::Ready(b)) => {
            one_picture(ui, &b, "Your version");
            note(
                ui,
                crate::icons::Meaning::Info.icon(),
                t.text_dim,
                &tr("No picture of the original was found for this check, so there's nothing to compare."),
            );
        }
        (Thumb::Missing, Thumb::Missing) => {
            note(ui, crate::icons::Meaning::Info.icon(), t.text_dim, &tr("The pictures from this check aren't kept."));
        }
    }
}

/// The top of a picture, `w` wide, at most [`PICTURE_HEIGHT`] tall: its size and the part shown.
fn fitted(tex: &egui::TextureHandle, w: f32) -> (Vec2, Rect) {
    let size = tex.size_vec2();
    let whole = w * size.y / size.x.max(1.0);
    let h = whole.clamp(1.0, PICTURE_HEIGHT);
    (vec2(w, h), Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, (h / whole.max(1.0)).min(1.0))))
}

fn one_picture(ui: &mut Ui, tex: &egui::TextureHandle, label: &str) {
    let t = Tokens::get(ui.ctx());
    widgets::caption(ui, label);
    let (size, uv) = fitted(tex, ui.available_width());
    let shown = ui.add(egui::Image::new(tex).uv(uv).fit_to_exact_size(size).corner_radius(t.r()));
    let name = tr(label);
    shown.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Image, true, &name));
}

/// Both pictures in one frame: the original left of the divider, the build right of it. Drag the
/// divider (or anywhere on the pictures); with the keyboard on it, Left and Right move it, Home and
/// End take it to either side. A slider to screen readers, its value how much of the original
/// shows.
fn swipe(ui: &mut Ui, original: &egui::TextureHandle, built: &egui::TextureHandle, id: Id) {
    let t = Tokens::get(ui.ctx());
    let (size, uv) = fitted(built, ui.available_width());
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let resp = ui.interact(rect, id, Sense::click_and_drag());
    let mut shown: f64 = ui.data(|d| d.get_temp(id)).unwrap_or(50.0);
    if let Some(p) = resp.interact_pointer_pos().filter(|_| resp.dragged() || resp.clicked()) {
        shown = f64::from(((p.x - rect.left()) / rect.width().max(1.0)).clamp(0.0, 1.0)) * 100.0;
    }
    let mut steps = ui.input(|i| {
        i.num_accesskit_action_requests(id, egui::accesskit::Action::Increment) as f64
            - i.num_accesskit_action_requests(id, egui::accesskit::Action::Decrement) as f64
    });
    if resp.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(id, egui::EventFilter { horizontal_arrows: true, ..Default::default() }));
        ui.input(|i| {
            if i.key_pressed(egui::Key::ArrowRight) {
                steps += 1.0;
            }
            if i.key_pressed(egui::Key::ArrowLeft) {
                steps -= 1.0;
            }
            if i.key_pressed(egui::Key::Home) {
                shown = 0.0;
            }
            if i.key_pressed(egui::Key::End) {
                shown = 100.0;
            }
        });
    }
    shown = (shown + steps * SWIPE_STEP).clamp(0.0, 100.0);
    ui.data_mut(|d| d.insert_temp(id, shown));
    let x = rect.left() + rect.width() * (shown / 100.0) as f32;
    let painter = ui.painter_at(rect);
    egui::Image::new((built.id(), rect.size())).uv(uv).paint_at(ui, rect);
    // The original over the left part, cut from the same place in its own picture.
    let (_, original_uv) = fitted(original, rect.width());
    let frac = (shown / 100.0) as f32;
    let left = Rect::from_min_max(rect.min, pos2(x, rect.bottom()));
    let left_uv = Rect::from_min_max(original_uv.min, pos2(egui::lerp(original_uv.min.x..=original_uv.max.x, frac), original_uv.max.y));
    if left.width() > 0.0 {
        egui::Image::new((original.id(), left.size())).uv(left_uv).paint_at(ui, left);
    }
    painter.rect_stroke(rect, t.radius, egui::Stroke::new(1.0, t.card_border), egui::StrokeKind::Inside);
    // Each side's name, on its own corner.
    for (label, right) in [("Original", false), ("Your version", true)] {
        let g = widgets::label_galley(ui, &tr(label), theme::CAPTION, t.text);
        let pad = vec2(theme::space::XS + 2.0, theme::space::XXS);
        let at = if right { pos2(rect.right() - g.size().x - 2.0 * pad.x - 6.0, rect.top() + 6.0) } else { pos2(rect.left() + 6.0, rect.top() + 6.0) };
        let chip = Rect::from_min_size(at, g.size() + 2.0 * pad);
        painter.rect_filled(chip, t.radius_sm, t.card.gamma_multiply(0.92));
        painter.galley_with_override_text_color(chip.min + pad, g, t.text);
    }
    // The divider, with a handle in its middle.
    painter.vline(x, rect.y_range(), egui::Stroke::new(3.0, t.canvas));
    painter.vline(x, rect.y_range(), egui::Stroke::new(1.5, t.text));
    let handle = Rect::from_center_size(pos2(x, rect.center().y), Vec2::splat(24.0));
    painter.rect(handle, 12.0, t.card, egui::Stroke::new(1.5, t.text), egui::StrokeKind::Inside);
    icons::paint(ui, Rect::from_center_size(handle.center() - vec2(4.0, 0.0), Vec2::splat(10.0)), "chevron-left", 10.0, t.text);
    icons::paint(ui, Rect::from_center_size(handle.center() + vec2(4.0, 0.0), Vec2::splat(10.0)), "chevron-right", 10.0, t.text);
    widgets::focus_ring(ui, &resp, rect);
    let name = tr("Swipe between the original and your version");
    resp.widget_info(|| {
        let mut info = egui::WidgetInfo::labeled(egui::Role::Slider, true, &name);
        info.value = Some(shown.round());
        info
    });
    let said = trf("{n}% of the original shown", &[("n", &format!("{shown:.0}"))]);
    ui.ctx().accesskit_node_builder(id, |n| {
        n.set_min_numeric_value(0.0);
        n.set_max_numeric_value(100.0);
        n.set_numeric_value_step(SWIPE_STEP);
        n.set_value(said);
        n.add_action(egui::accesskit::Action::Increment);
        n.add_action(egui::accesskit::Action::Decrement);
    });
    let _ = resp.on_hover_cursor(egui::CursorIcon::ResizeHorizontal);
}

/// The requirements the round's check judged: how many were met and not, the unmet ones listed,
/// the met ones folded; and a check that didn't work, with its words.
fn requirements(ui: &mut Ui, entry: &Entry, t: &Tokens) {
    let claims: Vec<_> = entry.checks.iter().flat_map(|c| &c.claims).collect();
    let failed: Vec<_> = entry.checks.iter().filter(|c| !c.passed).collect();
    if claims.is_empty() && failed.is_empty() {
        return;
    }
    widgets::caption(ui, "Requirements");
    let met = claims.iter().filter(|c| c.passed).count();
    let unmet = claims.len() - met;
    if !claims.is_empty() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = theme::space::XS;
            let met_words = trf("{n} met", &[("n", &met.to_string())]);
            let unmet_words = trf("{n} not met", &[("n", &unmet.to_string())]);
            for (glyph, ink, words) in [(Meaning::Passed.icon(), t.success, met_words), (Meaning::Failed.icon(), t.danger, unmet_words)] {
                icons::show(ui, glyph, theme::icon::SM, ink);
                ui.label(RichText::new(words).size(theme::SMALL).color(t.text));
                ui.add_space(theme::space::SM);
            }
        });
    }
    for c in &failed {
        let words = if c.note.is_empty() { tr("This check didn't work.") } else { trf("This check didn't work: {why}", &[("why", &c.note)]) };
        note(ui, Meaning::Failed.icon(), t.danger, &words);
    }
    for c in claims.iter().filter(|c| !c.passed) {
        let words = c.words();
        // The cross says "not met" to the eye; the name says it to a screen reader.
        let shown = note(ui, Meaning::Failed.icon(), t.danger, &words);
        let name = format!("{words} ({})", tr("Not met"));
        ui.ctx().accesskit_node_builder(shown.id, |n| n.set_label(name));
    }
    if met > 0 {
        egui::CollapsingHeader::new(RichText::new(tr("Show the ones that are met")).size(theme::SMALL))
            .id_salt(("side-met", entry.round))
            .icon(widgets::disclosure_icon)
            .show(ui, |ui| {
                for c in claims.iter().filter(|c| c.passed) {
                    note(ui, Meaning::Passed.icon(), t.success, &c.title);
                }
            });
    }
}

/// What the builder says it changed, each item marked by whether the files it names changed, and
/// the files and lines the round changed. Nothing is shown as checked that wasn't.
fn what_changed(ui: &mut Ui, r: &RoundRecord, t: &Tokens) {
    widgets::caption(ui, "What changed");
    match &r.changes {
        None if r.builder_worked => {
            note(ui, crate::icons::Meaning::Question.icon(), t.text_dim, &tr("The builder gave no list of what it changed."));
        }
        None => {}
        Some(list) => {
            match list.verdict {
                ListVerdict::Checked => {}
                ListVerdict::Unverified => {
                    note(ui, Meaning::Question.icon(), t.warning, &tr("Unverified: the builder lists changes, but no file changed in this round."));
                }
                ListVerdict::NotChecked => {
                    note(ui, crate::icons::Meaning::Question.icon(), t.text_dim, &tr("Not checked: the files weren't counted in this round."));
                }
            }
            if list.items.is_empty() {
                note(ui, "minus", t.text_dim, &tr("Nothing, the builder says."));
            }
            for item in &list.items {
                let (glyph, ink, tip) = match item.matched {
                    Some(true) => (Meaning::Passed.icon(), t.success, tr("Its files changed.")),
                    // Not a failure: the change may be real but isn't backed by the files that
                    // changed. The cross is kept for a requirement that isn't met.
                    Some(false) => (Meaning::Question.icon(), t.warning, tr("Not confirmed by the files that changed.")),
                    None => ("minus", t.text_faint, tr("Not checked: it names no files, or the files weren't counted.")),
                };
                let shown = note(ui, glyph, ink, &item.text);
                let name = format!("{} ({})", item.text, tip.trim_end_matches('.'));
                ui.ctx().accesskit_node_builder(shown.id, |n| n.set_label(name));
                shown.tip(tip);
            }
            if list.cut {
                note(ui, Meaning::Info.icon(), t.text_faint, &tr("The builder listed more; the rest were left out."));
            }
            if list.verdict == ListVerdict::Checked && list.uncovered_files > 0 {
                let words = trf("{n} other files changed that no item names.", &[("n", &list.uncovered_files.to_string())]);
                note(ui, "file-code", t.text_dim, &words);
            }
        }
    }
    match &r.files {
        Some(f) if f.total() > 0 => {
            let words = trf(
                "{files} files, {plus} lines added, {minus} removed",
                &[("files", &f.total().to_string()), ("plus", &f.lines_added.to_string()), ("minus", &f.lines_removed.to_string())],
            );
            ui.label(RichText::new(words).font(theme::mono(theme::CODE)).color(t.text_dim));
        }
        Some(_) if r.builder_worked => {
            ui.label(RichText::new(tr("No files changed.")).size(theme::SMALL).color(t.text_dim));
        }
        None if r.builder_worked => {
            let why = r.files_not_counted.clone().unwrap_or_else(|| tr("The files weren't counted in this round."));
            note(ui, crate::icons::Meaning::Info.icon(), t.text_faint, &why);
        }
        _ => {}
    }
}

#[cfg(test)]
#[path = "project_side_tests.rs"]
mod tests;
