//! The custom title bar: app mark, what's open, Clean room / Deep, AI backend, Simple · Advanced,
//! settings and the window buttons. Empty parts drag the window. On Windows and Linux the native
//! frame is off, so we draw the window buttons and the window edges resize it; macOS keeps its own
//! frame and buttons, drawn over the bar's left end.

use crate::i18n::tr;
use crate::state::Screen;
use crate::theme::{self, Tokens};
use crate::tooltip::{CutLabel, Hover as _, Tip, Tone};
use crate::widgets::NamedScroll as _;
use crate::{CraftApp, icons, widgets};
use craft_anything_engine::Mode;
use egui::viewport::ResizeDirection;
use egui::{RichText, Ui, Vec2};

/// macOS draws its own window buttons, frame and resize edges (#20).
pub const NATIVE_FRAME: bool = cfg!(target_os = "macos");
/// Height of the custom title bar. On macOS it matches the system's title bar, so its window
/// buttons sit centred in it.
pub const HEIGHT: f32 = if NATIVE_FRAME { 32.0 } else { 40.0 };
/// Height of the switches and buttons in the bar.
const CONTROL: f32 = if NATIVE_FRAME { 26.0 } else { 30.0 };
/// How close to the window edge the pointer must be to resize.
const EDGE: f32 = 5.0;
/// Room left of the app mark for macOS's window buttons.
const NATIVE_BUTTONS_WIDTH: f32 = 84.0;

/// How much the bar's sizes are scaled: on macOS it keeps its size when the app is zoomed
/// (Cmd − / Cmd =), like the system's window buttons beside it, so every size in it is divided by
/// the zoom and only the rest of the window zooms. Sizes, not a scaled layer, keep text sharp.
fn scale(ctx: &egui::Context) -> f32 {
    if NATIVE_FRAME { 1.0 / ctx.zoom_factor() } else { 1.0 }
}

/// The title bar across the top of the window.
pub fn bar(app: &mut CraftApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let height = HEIGHT * scale(ui.ctx());
    egui::Panel::top("titlebar").exact_size(height).frame(egui::Frame::new().fill(t.chrome)).show(ui, |ui| {
        crate::guard_ui(ui, "title bar", |ui| show(app, ui));
    });
}

fn maximized(ctx: &egui::Context) -> bool {
    ctx.input(|i| i.viewport().maximized.unwrap_or(false) || i.viewport().fullscreen.unwrap_or(false))
}

/// The window edge (or corner) under the pointer, when the window can be resized from there.
pub fn edge_at(ctx: &egui::Context) -> Option<ResizeDirection> {
    if NATIVE_FRAME || maximized(ctx) {
        return None;
    }
    let pos = ctx.input(|i| i.pointer.hover_pos())?;
    let r = ctx.content_rect();
    let (w, e, n, s) = (pos.x - r.left() < EDGE, r.right() - pos.x < EDGE, pos.y - r.top() < EDGE, r.bottom() - pos.y < EDGE);
    Some(match (w, e, n, s) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (_, true, true, _) => ResizeDirection::NorthEast,
        (true, _, _, true) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::West,
        (_, true, ..) => ResizeDirection::East,
        (_, _, true, _) => ResizeDirection::North,
        (_, _, _, true) => ResizeDirection::South,
        _ => return None,
    })
}

/// A 1 px edge around the window (the native frame is off), so it doesn't melt into the desktop.
/// Windows draws a line of its own along the top of a window without a frame; a second one from
/// us made the top edge twice as thick as the others, so there the top is left to it.
pub fn window_edge(ctx: &egui::Context) {
    if NATIVE_FRAME || maximized(ctx) {
        return;
    }
    let t = Tokens::get(ctx);
    let painter = ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("window-edge")));
    let stroke = egui::Stroke::new(1.0, t.card_border);
    let r = ctx.content_rect().shrink(0.5);
    if !cfg!(windows) {
        painter.hline(r.x_range(), r.top(), stroke);
    }
    painter.hline(r.x_range(), r.bottom(), stroke);
    painter.vline(r.left(), r.y_range(), stroke);
    painter.vline(r.right(), r.y_range(), stroke);
}

/// Resizing from the window edges (the native frame is off, so we provide it).
pub fn resize_edges(ctx: &egui::Context) {
    let Some(dir) = edge_at(ctx) else { return };
    ctx.set_cursor_icon(match dir {
        ResizeDirection::North => egui::CursorIcon::ResizeNorth,
        ResizeDirection::South => egui::CursorIcon::ResizeSouth,
        ResizeDirection::East => egui::CursorIcon::ResizeEast,
        ResizeDirection::West => egui::CursorIcon::ResizeWest,
        ResizeDirection::NorthEast => egui::CursorIcon::ResizeNorthEast,
        ResizeDirection::NorthWest => egui::CursorIcon::ResizeNorthWest,
        ResizeDirection::SouthEast => egui::CursorIcon::ResizeSouthEast,
        ResizeDirection::SouthWest => egui::CursorIcon::ResizeSouthWest,
    });
    if ctx.input(|i| i.pointer.primary_pressed()) {
        ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(dir));
    }
}

/// A thin vertical rule between title bar cells.
fn rule(ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let s = scale(ui.ctx());
    let (r, _) = ui.allocate_exact_size(Vec2::new(s, HEIGHT * s), egui::Sense::hover());
    // Not `separator`: on the bar's colour in Studio Light that one can't be seen.
    ui.painter().vline(r.center().x, r.y_range(), egui::Stroke::new(s, t.card_border));
}

/// One of the window buttons (minimise, maximise, close): a full-height cell.
fn window_button(ui: &mut Ui, icon: &str, tip: &str, close: bool) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(46.0, HEIGHT), egui::Sense::click());
    let hot = resp.hovered();
    if hot {
        ui.painter().rect_filled(rect, 0.0, if close { t.danger } else { t.hover });
    }
    let col = if hot && close { t.on_accent } else { t.icon };
    icons::paint(ui, egui::Rect::from_center_size(rect.center(), Vec2::splat(14.0)), icon, theme::icon::SM, col);
    widgets::focus_ring(ui, &resp, rect.shrink(3.0));
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr(tip)));
    resp.tip(Tip::titled(tr(tip)))
}

/// The title bar's More menu's id, so tests can tell whether it is open.
pub const MORE_MENU: &str = "titlebar-more-menu";
/// The AI picker's menu when the picker shows only its icon.
const AI_MENU: &str = "titlebar-ai-menu";

/// The room right of the bar's last control: as much as left of it, or without window buttons
/// there, enough to keep it off the window's rounded corner.
const END: f32 = if NATIVE_FRAME { theme::space::MD } else { theme::space::SM };

/// The least of the document's name kept while another part of the bar can still give way.
const NAME_MIN: f32 = 96.0;

/// How a part of the bar is shown in the room it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Shown {
    Words,
    Icon,
    /// In the More menu.
    More,
}

/// What the bar shows in the room it has ([`fit`]). The window buttons, the app mark and Help
/// never give way, and the Clean room switch keeps its icon and its switch.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Fit {
    /// "Craft Anything" beside the app mark.
    pub wordmark: bool,
    pub ai: Shown,
    pub mode: Shown,
    pub settings_in_more: bool,
    /// What the AI has used, the live request figures, a download and the jobs running.
    pub extras_in_more: bool,
    pub deep_words: bool,
}

/// What gives way, in order: everything in words; the AI picker shows its icon; the app's name
/// goes (its mark stays); the mode switch shows its icons; the figures and a download move into
/// More; then the AI picker, the mode switch and Settings; last the Clean room switch drops its
/// word. The document's name is cut short all along, keeping [`NAME_MIN`] until the last step.
const STEPS: [Fit; 9] = {
    const ALL: Fit = Fit { wordmark: true, ai: Shown::Words, mode: Shown::Words, settings_in_more: false, extras_in_more: false, deep_words: true };
    const A: Fit = Fit { ai: Shown::Icon, ..ALL };
    const B: Fit = Fit { wordmark: false, ..A };
    const C: Fit = Fit { mode: Shown::Icon, ..B };
    const D: Fit = Fit { extras_in_more: true, ..C };
    const E: Fit = Fit { ai: Shown::More, ..D };
    const F: Fit = Fit { mode: Shown::More, ..E };
    const G: Fit = Fit { settings_in_more: true, ..F };
    const H: Fit = Fit { deep_words: false, ..G };
    [ALL, A, B, C, D, E, F, G, H]
};

/// Widths a bar is made of, measured before it is drawn, each with the gaps and rule that go with
/// it; zero for a part the bar doesn't have now.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct Widths {
    /// Always there whole: the app mark, Help, the window buttons and the gaps around them.
    pub fixed: f32,
    /// What's open, whole.
    pub name: f32,
    pub wordmark: f32,
    pub ai_words: f32,
    pub ai_icon: f32,
    pub mode_words: f32,
    pub mode_icon: f32,
    pub settings: f32,
    pub extras: f32,
    pub deep_words: f32,
    pub deep_icon: f32,
    /// The More button, there only when something is in it.
    pub more: f32,
}

impl Widths {
    /// The room `f` takes, less the document's name.
    fn need(&self, f: Fit) -> f32 {
        let shown = |s: Shown, words: f32, icon: f32| match s {
            Shown::Words => words,
            Shown::Icon => icon,
            Shown::More => 0.0,
        };
        let more = self.in_more(f);
        self.fixed
            + if f.wordmark { self.wordmark } else { 0.0 }
            + shown(f.ai, self.ai_words, self.ai_icon)
            + shown(f.mode, self.mode_words, self.mode_icon)
            + if f.settings_in_more { 0.0 } else { self.settings }
            + if f.extras_in_more { 0.0 } else { self.extras }
            + if f.deep_words { self.deep_words } else { self.deep_icon }
            + if more { self.more } else { 0.0 }
    }

    /// Whether anything the bar has now is in More under `f`.
    fn in_more(&self, f: Fit) -> bool {
        (f.ai == Shown::More && self.ai_words > 0.0)
            || (f.mode == Shown::More && self.mode_words > 0.0)
            || (f.settings_in_more && self.settings > 0.0)
            || (f.extras_in_more && self.extras > 0.0)
    }
}

/// The first of [`STEPS`] that fits in `room` with the document's name at its least, or the last;
/// and the room left for the name.
pub(crate) fn fit(room: f32, w: &Widths) -> (Fit, f32) {
    let name = w.name.min(NAME_MIN);
    let f = STEPS.iter().copied().find(|f| w.need(*f) + name <= room).unwrap_or(STEPS[STEPS.len() - 1]);
    (f, (room - w.need(f)).clamp(0.0, w.name))
}

/// Draws the bar: the app mark and what's open on the left, the switches, settings and (off
/// macOS) the window buttons on the right. Empty parts move the window; a double-click zooms it.
/// In a narrow window the parts give way in the order [`STEPS`] gives, measured in the language
/// shown, so nothing is drawn over anything else.
pub fn show(app: &mut CraftApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let ctx = ui.ctx().clone();
    let s = scale(&ctx);
    let bar = ui.max_rect();
    // Empty parts of the bar move the window and double-click maximises. This is registered
    // before the controls, so they get their own clicks.
    // Not focusable: it's the window's own frame, with nothing a key could do, so tabbing
    // stopped on a nameless strip (#2813). Moving the window from the keyboard is the system's.
    let drag = ui.interact(bar, ui.scope_id().with("titlebar-drag"), egui::Sense::click_and_drag() - egui::Sense::FOCUSABLE);
    if edge_at(&ctx).is_none() && drag.drag_started_by(egui::PointerButton::Primary) {
        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
    }
    if drag.double_clicked() {
        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!maximized(&ctx)));
    }
    ui.painter().hline(bar.x_range(), bar.bottom() - 0.5 * s, egui::Stroke::new(s, t.separator));
    // A download anywhere in the app fills the bottom edge of the bar, on every screen.
    let download = crate::engine_ui::global_download(app);
    if let Some((_, Some(f), _)) = &download {
        let x = bar.left() + bar.width() * f.clamp(0.0, 1.0);
        ui.painter().line_segment([egui::pos2(bar.left(), bar.bottom() - s), egui::pos2(x, bar.bottom() - s)], egui::Stroke::new(2.0 * s, t.accent));
    }
    let gap = theme::space::SM * s;
    // A project's page names it in its own bar, with its status (`project_bar`).
    let in_project = app.state.screen == Screen::Project;
    let open = Open {
        project: if in_project { None } else { app.view.project.clone() },
        target: if in_project { None } else { app.view.active_target().map(|t| (t.name.clone(), t.kind)) },
    };
    let parts = Parts::now(app, &download);
    let w = measure(app, ui, &parts, &open);
    let (f, name_room) = fit(bar.width(), &w);
    ui.horizontal_centered(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        // Room for macOS's buttons, kept in full screen too: they slide back in when the pointer
        // reaches the top of the screen, and land there instead of over the app mark.
        ui.add_space(if NATIVE_FRAME { NATIVE_BUTTONS_WIDTH } else { 12.0 } * s);
        let home = ui.add(crate::app_icon(22.0 * s).sense(egui::Sense::click()));
        // A button to Home, named as its tooltip says; egui gave the picture no name (#2813).
        home.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, tr("Home")));
        if home.tip(Tip::titled(tr("Home"))).clicked() {
            app.state.screen = Screen::Home;
        }
        if f.wordmark {
            ui.label(theme::label_text("Craft Anything", theme::LABEL * s).color(t.text).strong());
        }
        if open.any() {
            // Room either side of the divider, so the app's name and what's open read apart.
            ui.add_space(theme::space::XS * s);
            rule(ui);
            ui.add_space(theme::space::XS * s);
            what_is_open(ui, &open, w.name, name_room);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            if !NATIVE_FRAME {
                if window_button(ui, crate::icons::Meaning::Close.icon(), "Close", true).clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                let max = maximized(&ctx);
                if window_button(ui, if max { crate::icons::Meaning::Restore.icon() } else { "square" }, if max { "Restore" } else { "Maximise" }, false)
                    .clicked()
                {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!max));
                }
                if window_button(ui, "minus", "Minimise", false).clicked() {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                }
                rule(ui);
            }
            ui.spacing_mut().item_spacing.x = theme::space::SM * s;
            ui.add_space(END * s);
            // Help sits at the end of the bar, apart from what changes how the app works.
            #[cfg(not(target_arch = "wasm32"))]
            {
                let help = icons::button_box(ui, crate::icons::Meaning::Help.icon(), CONTROL * s, false, "Help");
                egui::Popup::from_toggle_button_response(&help).show(|ui| {
                    if widgets::menu_item(ui, false, tr("Check for Updates…")).clicked() {
                        app.updates.check(ui.ctx());
                        ui.close();
                    }
                });
                rule(ui);
            }
            // What gave way, in a menu of its own, beside Help.
            if w.in_more(f) {
                more(app, ui, f, &w, &parts);
            }
            if !f.extras_in_more
                && let Some((title, fraction, message)) = &parts.download
            {
                if download_pill(ui, title, *fraction).tip(download_tip(title, *fraction, message)).clicked() {
                    open_download(app);
                }
                rule(ui);
            }
            // During first run there is nothing to switch or set yet.
            if !app.settings.first_run_done {
                return;
            }
            // Simple mode keeps the bar to the essentials: Settings is in the sidebar, the mode
            // switch and AI picker are in Settings, and the Clean room switch stays in view.
            if app.beginner() {
                deep_toggle(app, ui, f.deep_words);
                if !f.extras_in_more {
                    usage_pill(app, ui);
                    crate::requests_ui::label(app, ui, CONTROL, s);
                } else {
                    crate::requests_ui::announce_now(ui);
                }
                return;
            }
            if !f.settings_in_more {
                let name = tr("Settings");
                let tip = Tip::titled(name.as_str()).command(crate::palette::AppCommand::Settings);
                if icons::button_tip(ui, crate::icons::Meaning::Settings.icon(), CONTROL * s, app.state.settings_open, &name, tip).clicked() {
                    app.state.settings_open = !app.state.settings_open;
                }
                rule(ui);
            }
            let sel = usize::from(app.mode() == Mode::Experienced);
            let picked = match f.mode {
                Shown::Words => widgets::segmented_scaled(ui, &MODES, sel, CONTROL, theme::LABEL, s),
                Shown::Icon => widgets::segmented_icons_only_scaled(ui, &mode_segments(), sel, CONTROL, theme::LABEL, s),
                Shown::More => None,
            };
            if let Some(i) = picked {
                app.set_mode(if i == 0 { Mode::Beginner } else { Mode::Experienced });
            }
            if f.mode != Shown::More {
                rule(ui);
            }
            match f.ai {
                Shown::Words => backend_picker(app, ui),
                Shown::Icon => backend_icon(app, ui),
                Shown::More => {}
            }
            deep_toggle(app, ui, f.deep_words);
            if f.extras_in_more {
                crate::requests_ui::announce_now(ui);
                return;
            }
            usage_pill(app, ui);
            crate::requests_ui::label(app, ui, CONTROL, s);
            if let Some(n) = parts.jobs {
                ui.add(crate::widgets::Spinner::new().size(14.0 * s).color(t.accent)).tip(Tip::titled(jobs_words(n)));
            }
        });
    });
}

/// The mode switch's choices.
const MODES: [&str; 2] = ["Simple", "Advanced"];

/// The mode switch's choices with their icons, for the switch that shows only its icons.
fn mode_segments() -> [widgets::Segment<'static>; 2] {
    [
        widgets::Segment { icon: Some(crate::icons::Meaning::Simple.icon()), label: MODES[0] },
        widgets::Segment { icon: Some(crate::icons::Meaning::Advanced.icon()), label: MODES[1] },
    ]
}

/// What the bar names as open, left of its switches.
struct Open {
    project: Option<String>,
    target: Option<(String, craft_anything_engine::TargetKind)>,
}

impl Open {
    fn any(&self) -> bool {
        self.project.is_some() || self.target.is_some()
    }
}

/// The parts of the bar that come and go with what the app is doing.
struct Parts {
    /// A download's title, how far it is, and its message.
    download: Option<(String, Option<f32>, String)>,
    /// What the AI has used this session.
    usage: Option<String>,
    /// The live request figures.
    requests: Option<String>,
    /// How many jobs run, in Advanced mode.
    jobs: Option<usize>,
}

impl Parts {
    fn now(app: &CraftApp, download: &Option<(String, Option<f32>, String)>) -> Self {
        let set = app.settings.first_run_done;
        Parts {
            download: download.clone(),
            usage: set.then(|| usage_text(app)).flatten(),
            requests: set.then(crate::requests_ui::label_words).flatten(),
            jobs: (set && !app.beginner() && app.jobs.busy()).then(|| app.jobs.running().filter(|j| j.visible).count()),
        }
    }
}

fn jobs_words(n: usize) -> String {
    crate::i18n::trf("{n} job(s) running", &[("n", &n.to_string())])
}

/// Each part's width as [`show`] draws it, in the language shown.
fn measure(app: &CraftApp, ui: &Ui, parts: &Parts, open: &Open) -> Widths {
    let t = Tokens::get(ui.ctx());
    let s = scale(ui.ctx());
    let gap = theme::space::SM * s;
    let rule = s + gap;
    let text = |words: &str, size: f32| widgets::label_galley(ui, words, size, t.text).size().x;
    let mut w = Widths::default();
    // The app mark; the window buttons and their rule; the room after Help; Help and its rule.
    let (left, buttons) = if NATIVE_FRAME { (NATIVE_BUTTONS_WIDTH, 0.0) } else { (12.0, 3.0 * 46.0 + 1.0) };
    let help = if cfg!(target_arch = "wasm32") { 0.0 } else { CONTROL * s + gap + rule };
    w.fixed = (left + 22.0 + END) * s + gap + buttons + help;
    if open.any() {
        // The divider with the room either side of it, and the gap after the name.
        w.fixed += 2.0 * theme::space::XS * s + rule + gap;
        w.name = name_width(ui, open);
    }
    w.wordmark = text("Craft Anything", theme::LABEL * s) + gap;
    w.more = CONTROL * s + gap;
    let pill = |words: &str| widgets::pill_size(widgets::label_galley(ui, words, theme::CAPTION * s, t.text).size(), theme::CAPTION * s).x + gap;
    w.extras = parts.download.as_ref().map_or(0.0, |(title, fraction, _)| download_width(ui, title, *fraction) + gap + rule);
    if !app.settings.first_run_done {
        return w;
    }
    w.extras += parts.usage.as_deref().map_or(0.0, pill) + parts.requests.as_deref().map_or(0.0, pill) + parts.jobs.map_or(0.0, |_| 14.0 * s + gap);
    let deep = tr(if app.settings.deep_mode { "Deep" } else { "Clean room" });
    w.deep_words = text(&deep, theme::LABEL * s) + 64.0 * s + gap;
    w.deep_icon = DEEP_ICON_ONLY * s + gap;
    if app.beginner() {
        return w;
    }
    w.settings = CONTROL * s + gap + rule;
    w.mode_words = widgets::segmented_scaled_width(ui, &MODES, theme::LABEL, s) + gap + rule;
    w.mode_icon = widgets::segmented_icons_only_width(MODES.len(), theme::LABEL, s) + gap + rule;
    w.ai_words = picker_width(app, ui) + gap;
    w.ai_icon = CONTROL * s + gap;
    w
}

/// The width of what's open drawn whole: the project, a slash, the target's icon and its name.
fn name_width(ui: &Ui, open: &Open) -> f32 {
    let t = Tokens::get(ui.ctx());
    let s = scale(ui.ctx());
    let gap = theme::space::SM * s;
    let mut w = 0.0;
    if let Some(p) = &open.project {
        w += widgets::label_galley(ui, p, theme::LABEL * s, t.text).size().x;
        if open.target.is_some() {
            let slash = ui.painter().layout_no_wrap("/".into(), egui::TextStyle::Body.resolve(ui.style()), t.text).size().x;
            w += gap + slash + gap;
        }
    }
    if let Some((name, _)) = &open.target {
        let g = ui.painter().layout_no_wrap(name.clone(), theme::mono(theme::CAPTION * s), t.text);
        w += 14.0 * s + gap + g.size().x;
    }
    w
}

/// What's open, in `room` (at most `whole`, its width drawn whole): the target's name is cut short
/// first when both are named, each with its whole self in its tooltip and as its name.
fn what_is_open(ui: &mut Ui, open: &Open, whole: f32, room: f32) {
    let t = Tokens::get(ui.ctx());
    let s = scale(ui.ctx());
    let height = ui.available_height();
    ui.allocate_ui_with_layout(Vec2::new(room, height), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
        let short = room + 0.5 < whole;
        if let Some(p) = &open.project {
            // Beside a target, the project's name keeps at most its share of a short room.
            let most = if short && open.target.is_some() { room * 0.4 } else { room };
            let r = ui.allocate_ui(Vec2::new(most, height), |ui| ui.add(CutLabel::new(theme::label_text(p, theme::LABEL * s).color(t.text_dim)))).inner;
            named_whole(&r, p);
            if open.target.is_some() {
                ui.label(RichText::new("/").color(t.text_faint));
            }
        }
        if let Some((name, kind)) = &open.target {
            let mark = icons::show(ui, crate::kind_icon(*kind), 14.0 * s, t.icon);
            if ui.available_width() < 24.0 * s {
                // No room for even a few letters: the kind's icon stands for it, named as it is.
                mark.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, name));
                mark.tip(Tip::titled(name.as_str()).body(&tr(kind.plain())));
                return;
            }
            let r = ui.add(CutLabel::new(RichText::new(name).font(theme::mono(theme::CAPTION * s)).color(t.text)).bare());
            named_whole(&r, name);
            r.tip(Tip::titled(name.as_str()).body(&tr(kind.plain())));
        }
    });
}

/// A name cut short is still said whole to screen readers.
fn named_whole(r: &egui::Response, whole: &str) {
    r.ctx.accesskit_node_builder(r.id, |n| n.set_label(whole));
}

/// Opens the steps of the download under way.
fn open_download(app: &mut CraftApp) {
    app.state.modal = Some(match app.engine_flow.job {
        Some((b, _)) => crate::state::Modal::Engine(b),
        None => crate::state::Modal::Ghidra,
    });
}

/// What was picked in the title bar's More menu.
enum MorePick {
    Ai(AiPick),
    Command(crate::palette::AppCommand),
    Download,
    Requests,
}

/// The More button and its menu, holding what gave way, in the bar's order. The keyboard opens it
/// with Enter or Space and lands on its first entry; the arrow keys move in it, and Esc closes it
/// and gives the keyboard back to the button.
fn more(app: &mut CraftApp, ui: &mut Ui, f: Fit, w: &Widths, parts: &Parts) {
    let s = scale(ui.ctx());
    let id = egui::Id::unique(MORE_MENU);
    let was_open = egui::Popup::is_id_open(ui.ctx(), id);
    let button = icons::button_box(ui, crate::icons::Meaning::More.icon(), CONTROL * s, was_open, "More");
    let by_keys = button.clicked() && !button.clicked_by(egui::PointerButton::Primary);
    let mut picked: Option<(MorePick, bool)> = None;
    // A short window scrolls the menu rather than cutting off its end or moving it up over the
    // bar. Measured from the button, not the menu's own place, which its first frame doesn't know.
    let room = (ui.ctx().content_rect().bottom() - button.rect.bottom() - 2.0 * theme::space::LG).max(CONTROL * s * 2.0);
    egui::Popup::menu(&button).id(id).align(egui::RectAlign::BOTTOM_END).show(|ui| {
        let mut scroll = egui::ScrollArea::vertical().named(tr("Menu"));
        if !was_open {
            // Each opening starts at its first entry, not where the last one was scrolled to.
            scroll = scroll.vertical_scroll_offset(0.0);
        }
        scroll
            .max_height(room)
            .min_scrolled_height(0.0)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
            .show(ui, |ui| more_entries(app, ui, f, w, parts, by_keys, &mut picked));
        if picked.is_some() {
            ui.close();
        }
    });
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    ui.ctx().accesskit_node_builder(button.id, |n| {
        n.set_expanded(open);
        n.set_has_popup(egui::accesskit::HasPopup::Menu);
    });
    let escaped = was_open && !open && ui.input(|i| i.key_pressed(egui::Key::Escape));
    if let Some((pick, by_keys)) = picked {
        match pick {
            MorePick::Ai(pick) => apply_ai(app, pick),
            MorePick::Command(c) => crate::palette::run_app_command(app, ui.ctx(), c),
            MorePick::Download => open_download(app),
            MorePick::Requests => crate::requests_ui::open_list(app, ui),
        }
        // Back on the button, unless the entry opened a dialog, which takes the keyboard.
        if by_keys && app.state.modal.is_none() {
            button.request_focus();
        }
    } else if escaped {
        button.request_focus();
    }
}

/// The More menu's entries: what gave way, in the bar's order.
fn more_entries(app: &CraftApp, ui: &mut Ui, f: Fit, w: &Widths, parts: &Parts, by_keys: bool, picked: &mut Option<(MorePick, bool)>) {
    {
        let mut first = by_keys;
        let mut section = false;
        let take = |first: &mut bool, r: &egui::Response, pick: MorePick, picked: &mut Option<(MorePick, bool)>| {
            if std::mem::take(first) {
                r.request_focus();
            }
            if r.clicked() {
                *picked = Some((pick, !r.clicked_by(egui::PointerButton::Primary)));
            }
        };
        if f.ai == Shown::More && w.ai_words > 0.0 {
            heading(ui, "AI");
            for (r, pick) in backend_menu(app, ui) {
                take(&mut first, &r, MorePick::Ai(pick), picked);
            }
            section = true;
        }
        if f.mode == Shown::More && w.mode_words > 0.0 {
            if std::mem::replace(&mut section, true) {
                widgets::separator(ui);
            }
            heading(ui, "Mode");
            let beginner = app.beginner();
            for (i, label) in MODES.iter().enumerate() {
                let on = beginner == (i == 0);
                let r = widgets::menu_item(ui, on, tr(label));
                if on {
                    // Already the mode: nothing to switch.
                    if std::mem::take(&mut first) {
                        r.request_focus();
                    }
                } else {
                    take(&mut first, &r, MorePick::Command(crate::palette::AppCommand::ToggleMode), picked);
                }
            }
        }
        if (f.settings_in_more && w.settings > 0.0) || (f.extras_in_more && w.extras > 0.0) {
            if section {
                widgets::separator(ui);
            }
            if f.settings_in_more && w.settings > 0.0 {
                let r = widgets::menu_action(ui, crate::icons::Meaning::Settings.icon(), "Settings", false);
                take(&mut first, &r, MorePick::Command(crate::palette::AppCommand::Settings), picked);
            }
        }
        if f.extras_in_more {
            if let Some((title, fraction, message)) = &parts.download {
                let words = fraction.map_or_else(|| title.clone(), |x| format!("{title} · {:.0}%", x * 100.0));
                let r = widgets::menu_action(ui, "download", &words, false).tip(download_tip(title, *fraction, message));
                take(&mut first, &r, MorePick::Download, picked);
            }
            if let Some(words) = &parts.requests {
                let r = widgets::menu_action(ui, "activity", words, false);
                take(&mut first, &r, MorePick::Requests, picked);
            }
            if let Some(words) = &parts.usage {
                let line = crate::i18n::trf("AI use this session: {n}", &[("n", words)]);
                let u = &app.session_usage;
                heading(ui, &line).tip(usage_tip(u));
            }
            if let Some(n) = parts.jobs {
                heading(ui, &jobs_words(n));
            }
        }
    }
}

/// What is downloading, how far it is and what it's doing now.
fn download_tip(title: &str, fraction: Option<f32>, message: &str) -> Tip {
    let tip = Tip::titled(title).body(message);
    match fraction {
        Some(x) => tip.state(Tone::Set, None, format!("{:.0}%", x * 100.0)),
        None => tip,
    }
}

/// A section's name in a menu, which isn't a choice itself, in line with the entries' words.
fn heading(ui: &mut Ui, words: &str) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    ui.horizontal(|ui| {
        ui.add_space(theme::space::SM);
        ui.label(RichText::new(tr(words)).size(theme::SMALL).color(t.text_dim))
    })
    .inner
}

/// What the AI has used since the app opened ("about $3.20", or tokens without a price), once
/// it has used anything; the details are in its tooltip.
fn usage_pill(app: &CraftApp, ui: &mut Ui) {
    let Some(text) = usage_text(app) else { return };
    let u = &app.session_usage;
    let t = Tokens::get(ui.ctx());
    let r = widgets::pill_sized(ui, &text, t.text_dim, t.raised, theme::CAPTION * scale(ui.ctx()));
    r.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &text));
    r.tip(usage_tip(u));
}

/// The session's use, part by part.
fn usage_tip(u: &craft_anything_engine::workspace::ProjectUsage) -> Tip {
    crate::usage::tip(u, "Since Craft Anything opened.").title(tr("AI use this session"))
}

/// The pill's words ("about $3.20"), once the AI has used anything this session.
fn usage_text(app: &CraftApp) -> Option<String> {
    let u = &app.session_usage;
    u.used_anything().then(|| if u.priced { crate::usage::cost_short(u) } else { crate::usage::token_total(u, true) })
}

/// A download's words: its title, and how far it is when that's known.
fn download_words(title: &str, fraction: Option<f32>) -> String {
    match fraction {
        Some(f) => format!("{title} · {:.0}%", f * 100.0),
        None => title.to_string(),
    }
}

/// [`download_pill`]'s width.
fn download_width(ui: &Ui, title: &str, fraction: Option<f32>) -> f32 {
    let s = scale(ui.ctx());
    widgets::label_galley(ui, &download_words(title, fraction), theme::LABEL * s, Tokens::get(ui.ctx()).text).size().x + (26.0 + 52.0) * s
}

/// "Getting Godot · 42%" with a small bar; opens the engine's steps when clicked.
fn download_pill(ui: &mut Ui, title: &str, fraction: Option<f32>) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    let text = download_words(title, fraction);
    let s = scale(ui.ctx());
    let g = widgets::label_galley(ui, &text, theme::LABEL * s, t.text);
    let size = Vec2::new(g.size().x + (26.0 + 52.0) * s, 26.0 * s);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let h = widgets::hover_t(ui, &resp);
    ui.painter().rect(rect, t.radius, crate::theme::mix(t.raised, t.hover, h), egui::Stroke::new(s, t.card_border), egui::StrokeKind::Inside);
    icons::paint(ui, egui::Rect::from_center_size(egui::pos2(rect.left() + 14.0 * s, rect.center().y), Vec2::splat(14.0 * s)), "download", 14.0 * s, t.accent);
    ui.painter().galley_with_override_text_color(egui::pos2(rect.left() + 26.0 * s, rect.center().y - g.size().y / 2.0), g, t.text);
    let track = egui::Rect::from_min_size(egui::pos2(rect.right() - 48.0 * s, rect.center().y - 1.5 * s), Vec2::new(38.0, 3.0) * s);
    ui.painter().rect_filled(track, 1.5 * s, t.separator);
    let f = fraction.unwrap_or_else(|| (crate::motion::clock(ui.ctx()) * 0.6).fract() as f32).clamp(0.0, 1.0);
    ui.painter().rect_filled(egui::Rect::from_min_size(track.min, Vec2::new(track.width() * f, track.height())), 1.5 * s, t.accent);
    widgets::focus_ring(ui, &resp, rect);
    match fraction {
        Some(_) => crate::motion::refresh(ui.ctx(), std::time::Duration::from_millis(250)),
        None => crate::motion::endless(ui.ctx()),
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, text.clone()));
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The Clean room switch's width with its icon and its switch, without its word.
const DEEP_ICON_ONLY: f32 = 58.0;

/// Clean room / Deep switch; without its word (`words` false) in a narrow bar, its icon and its
/// switch still say which it is.
fn deep_toggle(app: &mut CraftApp, ui: &mut Ui, words: bool) {
    let t = Tokens::get(ui.ctx());
    let deep = app.settings.deep_mode;
    let missing = app.ghidra_missing();
    let label = tr(if deep { "Deep" } else { "Clean room" });
    let s = scale(ui.ctx());
    let g = widgets::label_galley(ui, &label, theme::LABEL * s, t.text);
    let size = Vec2::new(if words { g.size().x + 64.0 * s } else { DEEP_ICON_ONLY * s }, CONTROL * s);
    let (rect, resp) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if resp.hovered() { t.hover } else { egui::Color32::TRANSPARENT };
    ui.painter().rect(rect, t.radius, fill, egui::Stroke::new(s, t.card_border), egui::StrokeKind::Inside);
    let icon_rect = egui::Rect::from_center_size(egui::pos2(rect.left() + 16.0 * s, rect.center().y), Vec2::splat(16.0 * s));
    let (icon, col) = if deep { ("microscope", t.accent) } else { ("shield-check", t.success) };
    icons::paint(ui, icon_rect, icon, 15.0 * s, col);
    if words {
        ui.painter().galley_with_override_text_color(egui::pos2(rect.left() + 30.0 * s, rect.center().y - g.size().y / 2.0), g, t.text);
    }
    // The little switch.
    let sw = egui::Rect::from_center_size(egui::pos2(rect.right() - 18.0 * s, rect.center().y), Vec2::new(22.0, 12.0) * s);
    let how = crate::motion::ease(ui.ctx(), resp.id, deep, crate::motion::Motion::Fold);
    ui.painter().rect_filled(sw, 6.0 * s, switch_track(&t, deep));
    let knob_x = egui::lerp(sw.left() + 6.0 * s..=sw.right() - 6.0 * s, how);
    ui.painter().circle_filled(egui::pos2(knob_x, sw.center().y), 4.5 * s, t.on_accent);
    widgets::focus_ring(ui, &resp, rect);
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, !deep, tr("Clean room")));
    let tip = Tip::titled(tr("Clean room"));
    let tip = if deep {
        tip.state(Tone::Plain, Some(crate::icons::Meaning::Without.icon()), tr("Off"))
    } else {
        tip.state(Tone::Good, Some(crate::icons::Meaning::Chosen.icon()), tr("On"))
    };
    let tip = tip
        .body(&tr("Nothing inside the original is read. We work from what you can see: pictures, the page as a visitor sees it, and watching it run."))
        .part(tr("Deep"), tr("We read its code, files and page source with every tool we have, and with Ghidra when it's installed."));
    let tip = if missing { tip.warn(tr("Ghidra isn't installed, so the built-in decompiler stands in. Get it in Settings → Engines.")) } else { tip };
    let resp = resp.tip(tip.note(tr("Click to switch.")));
    if resp.clicked() {
        app.set_deep(!deep);
    }
}

/// The colour of the Clean room switch's track: the app colour in Deep mode, else the colour of a
/// field's edge, the quietest that shows on the bar.
fn switch_track(t: &Tokens, deep: bool) -> egui::Color32 {
    if deep { t.accent } else { t.field_border }
}

/// A choice in the AI picker.
enum AiPick {
    /// This AI, or none.
    Use(Option<String>),
    /// Settings → AI, to set one up.
    SetUp,
}

/// The AI picker's words: "AI · Claude Code".
fn picker_text(app: &CraftApp) -> String {
    format!("{} · {}", tr("AI"), app.state.backend.clone().unwrap_or_else(|| tr("None")))
}

/// The AI picker's tooltip: the AI chosen, and what it is for.
fn picker_tip(app: &CraftApp) -> Tip {
    let tip = match &app.state.backend {
        Some(name) => Tip::titled(tr("AI")).state(Tone::Set, None, name.as_str()),
        None => Tip::titled(tr("AI")).state(Tone::Plain, None, tr("None")),
    };
    tip.body(&tr("Which AI answers your questions"))
}

/// The AI picker's width with its words: at least its set width, wider for a long name.
fn picker_width(app: &CraftApp, ui: &Ui) -> f32 {
    let s = scale(ui.ctx());
    let spacing = ui.spacing();
    let words = widgets::label_galley(ui, &picker_text(app), theme::LABEL * s, Tokens::get(ui.ctx()).text).size().x;
    (words + (2.0 * spacing.button_padding.x + spacing.icon_width + spacing.icon_spacing) * s).max(190.0 * s)
}

/// The AI picker's choices: the configured AIs, "No AI", "Set up a brain…"; each with what picking
/// it does.
fn backend_menu(app: &CraftApp, ui: &mut Ui) -> Vec<(egui::Response, AiPick)> {
    let mut entries = Vec::new();
    for b in &app.backends {
        let on = app.state.backend.as_ref() == Some(&b.name);
        let tip = Tip::titled(b.name.as_str()).row(tr("Type"), crate::settings_ui::kind_label(b));
        let tip = if b.model.is_empty() { tip } else { tip.row(tr("Model"), b.model.as_str()) };
        let r = widgets::menu_item(ui, on, &b.name).tip(tip);
        entries.push((r, AiPick::Use(Some(b.name.clone()))));
    }
    let r = widgets::menu_item(ui, app.state.backend.is_none(), tr("No AI (built-in engines only)"));
    entries.push((r, AiPick::Use(None)));
    widgets::separator(ui);
    entries.push((widgets::menu_item(ui, false, tr("Set up a brain…")), AiPick::SetUp));
    entries
}

fn apply_ai(app: &mut CraftApp, pick: AiPick) {
    match pick {
        AiPick::Use(c) => app.choose_backend(c),
        AiPick::SetUp => {
            app.state.settings_open = true;
            app.state.settings_tab = crate::state::SettingsTab::Ai;
            app.detect_backends();
        }
    }
}

/// AI backend picker: configured brains, "No AI", "Set up…".
fn backend_picker(app: &mut CraftApp, ui: &mut Ui) {
    let t = Tokens::get(ui.ctx());
    let current = picker_text(app);
    let mut pick = None;
    ui.scope(|ui| {
        let s = scale(ui.ctx());
        let spacing = ui.spacing_mut();
        spacing.interact_size.y = CONTROL * s;
        // The box takes its padding from the style, which zooms; keep it the bar's size too.
        spacing.button_padding *= s;
        spacing.icon_width *= s;
        spacing.icon_spacing *= s;
        // At rest it has no fill, so it is as quiet as the Clean room switch beside it. Its edge is
        // then all that shows where it is, so it keeps a field's, which holds 3:1 on the bar.
        let rest = &mut ui.visuals_mut().widgets.inactive;
        rest.weak_bg_fill = egui::Color32::TRANSPARENT;
        rest.bg_stroke = egui::Stroke::new(s, t.field_border);
        let picker = widgets::dropdown("backend-picker")
            .selected_text(theme::label_text(&current, theme::LABEL * s).color(if app.state.backend.is_some() { t.text } else { t.text_dim }))
            .icon(move |ui, rect, _, _| icons::paint(ui, rect.expand(2.0 * s), "chevron-down", 14.0 * s, Tokens::get(ui.ctx()).icon))
            .width(190.0 * s)
            .show_ui(ui, |ui| {
                pick = backend_menu(app, ui).into_iter().find_map(|(r, p)| r.clicked().then_some(p));
            })
            .response;
        // Named for the "AI" its text starts with; the choice is its value (#2813).
        widgets::named(picker, "AI").tip(picker_tip(app));
    });
    if let Some(p) = pick {
        apply_ai(app, p);
    }
}

/// The AI picker as its icon alone, for a narrow bar: the same choices in a menu of its own. It
/// is still a combo box named "AI" whose value is the AI chosen.
fn backend_icon(app: &mut CraftApp, ui: &mut Ui) {
    let s = scale(ui.ctx());
    let id = egui::Id::unique(AI_MENU);
    let was_open = egui::Popup::is_id_open(ui.ctx(), id);
    let current = picker_text(app);
    let button = icons::button_tip(ui, crate::icons::Meaning::Ai.icon(), CONTROL * s, was_open, &tr("AI"), picker_tip(app));
    let by_keys = button.clicked() && !button.clicked_by(egui::PointerButton::Primary);
    let mut picked = None;
    egui::Popup::menu(&button).id(id).align(egui::RectAlign::BOTTOM_END).show(|ui| {
        for (i, (r, p)) in backend_menu(app, ui).into_iter().enumerate() {
            if i == 0 && by_keys {
                r.request_focus();
            }
            if r.clicked() {
                picked = Some((p, !r.clicked_by(egui::PointerButton::Primary)));
            }
        }
        if picked.is_some() {
            ui.close();
        }
    });
    let open = egui::Popup::is_id_open(ui.ctx(), id);
    ui.ctx().accesskit_node_builder(button.id, |n| {
        n.set_role(egui::accesskit::Role::ComboBox);
        n.set_value(current.clone());
        n.set_expanded(open);
        n.set_has_popup(egui::accesskit::HasPopup::Menu);
    });
    let escaped = was_open && !open && ui.input(|i| i.key_pressed(egui::Key::Escape));
    if let Some((p, by_keys)) = picked {
        apply_ai(app, p);
        if by_keys && !app.state.settings_open {
            button.request_focus();
        }
    } else if escaped {
        button.request_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn widths() -> Widths {
        Widths {
            fixed: 250.0,
            name: 120.0,
            wordmark: 100.0,
            ai_words: 200.0,
            ai_icon: 38.0,
            mode_words: 170.0,
            mode_icon: 70.0,
            settings: 47.0,
            extras: 80.0,
            deep_words: 140.0,
            deep_icon: 66.0,
            more: 38.0,
        }
    }

    /// The Clean room switch shows on the bar, and its knob on its track, on or off, in both
    /// themes: 3:1, as any control.
    #[test]
    fn the_clean_room_switch_shows_on_the_bar_on_or_off() {
        for k in theme::ThemeKind::ALL {
            let t = Tokens::for_kind(k);
            for deep in [false, true] {
                let track = switch_track(&t, deep);
                let (on_bar, knob) = (theme::contrast(track, t.chrome), theme::contrast(t.on_accent, track));
                assert!(on_bar >= 3.0, "{k:?}, deep {deep}: the track on the bar: {on_bar:.2} (the old one {:.2})", theme::contrast(t.pressed, t.chrome));
                assert!(knob >= 3.0, "{k:?}, deep {deep}: the knob on the track: {knob:.2}");
            }
        }
    }

    /// The AI picker's painted edge shows on the bar in every theme: 3:1, as any control, at rest,
    /// under the pointer, with the keyboard focus and open.
    #[test]
    fn the_ai_pickers_edge_shows_on_the_bar_in_every_state() {
        use egui_kittest::kittest::Queryable as _;
        for k in theme::ThemeKind::ALL {
            let t = Tokens::for_kind(k);
            let mut ready = false;
            let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(400.0, 300.0)).build_ui_state(
                move |ui, app: &mut CraftApp| {
                    if !std::mem::replace(&mut ready, true) {
                        CraftApp::setup_context(ui.ctx());
                        theme::apply(ui.ctx(), k);
                        ui.ctx().request_repaint();
                        return;
                    }
                    ui.painter().rect_filled(ui.ctx().content_rect(), 0.0, t.chrome);
                    backend_picker(app, ui);
                },
                crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Experienced, true)),
            );
            h.run_steps(3);
            for state in ["at rest", "under the pointer", "focused", "open"] {
                let picker = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "AI");
                match state {
                    "under the pointer" => picker.hover(),
                    "focused" => picker.focus(),
                    "open" => picker.click(),
                    _ => {}
                }
                h.run_steps(10);
                let at = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "AI").rect();
                let edge = widgets::tests::painted_edge(&h.output().shapes, at).unwrap_or_else(|| panic!("{k:?}, {state}: the picker has no edge"));
                let ratio = theme::contrast(edge, t.chrome);
                assert!(ratio >= 3.0, "{k:?}, {state}: the picker's edge {edge:?} on the bar: {ratio:.2}");
            }
        }
    }

    /// The narrower the bar, the further along the order it gives way, never back; the name keeps
    /// its least until the last step; and the Clean room switch keeps its word until nothing else
    /// can give way, and never leaves the bar.
    #[test]
    fn the_bar_gives_way_in_order_as_it_narrows() {
        let w = widths();
        let step = |room: f32| STEPS.iter().position(|s| *s == fit(room, &w).0).unwrap_or(usize::MAX);
        let whole = w.need(STEPS[0]) + w.name;
        assert_eq!(step(whole), 0, "with room for everything, nothing gives way");
        assert_eq!(fit(whole, &w).1, w.name, "and the name is whole");
        assert_eq!(step(whole * 3.0), 0, "more room changes nothing");
        assert!(step(whole - w.name + NAME_MIN - 1.0) > 0, "the name is cut to its least before anything else gives way");
        let mut last = 0;
        let mut room = whole;
        while room > 0.0 {
            let (f, name) = fit(room, &w);
            let i = step(room);
            assert!(i >= last, "at {room} the bar took back what it had given up");
            if i < STEPS.len() - 1 {
                assert!(name >= NAME_MIN.min(w.name), "at {room} the name was cut below its least while {f:?} could still give way");
                assert!(f.deep_words, "at {room} the Clean room switch lost its word before the rest gave way");
            }
            last = i;
            room -= 7.0;
        }
        assert_eq!(last, STEPS.len() - 1, "a bar too narrow for all of it reaches the last step");
    }
}
