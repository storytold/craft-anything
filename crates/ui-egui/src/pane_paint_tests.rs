//! What the window paints on each frame while its panes slide and its width changes, read from the
//! shapes a frame puts out: the state behind a slide can be right while the person sees none of it.
//!
//! A pane is folded by a click on its tab, as a person does it: what the click changes on its own
//! frame, before the pane has moved, is part of what is seen.

use crate::CraftApp;
use crate::panes::Pane;
use crate::project::items_laid_out;
use crate::state::{FeedItem, UserItem};
use crate::theme::ThemeKind;
use craft_anything_engine::Mode;
use craft_anything_engine::settings::ReduceMotion;
use egui::accesskit::Role;
use egui::{Event, Pos2, Rangef, Rect, Shape, pos2, vec2};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use std::collections::BTreeMap;

/// One frame at 60 a second.
const FRAME: f64 = 1.0 / 60.0;

struct Window {
    ctx: egui::Context,
    app: CraftApp,
    size: egui::Vec2,
    scale: f32,
    time: f64,
    pointer: Pos2,
}

/// What a frame painted.
struct Frame {
    /// Each shape with the part of the window it may paint in.
    shapes: Vec<(Rect, Shape)>,
    /// How many of the conversation's items were laid out for it, and in how many passes.
    laid_out: usize,
    passes: usize,
    /// It asked for the next frame at once.
    more: bool,
}

/// A message's words as painted: the part of them in view, their top, and how solid they are.
struct Words {
    seen: Rect,
    clip: Rect,
    top: f32,
    solid: f32,
}

fn flat(clip: Rect, shape: Shape, to: &mut Vec<(Rect, Shape)>) {
    match shape {
        Shape::Vec(parts) => parts.into_iter().for_each(|s| flat(clip, s, to)),
        s => to.push((clip, s)),
    }
}

impl Frame {
    /// The visible part of every solid rectangle at least half as tall as `window`, in order: the
    /// surfaces the panes and the page are painted on.
    fn surfaces(&self, window: Rect) -> Vec<Rect> {
        self.shapes
            .iter()
            .filter_map(|(clip, s)| match s {
                Shape::Rect(r) if r.fill.is_opaque() => Some(clip.intersect(r.rect)),
                _ => None,
            })
            .filter(|r| r.is_positive() && r.height() > window.height() / 2.0)
            .collect()
    }

    /// The page beside the panes: the last surface painted.
    fn page(&self, window: Rect) -> Rect {
        *self.surfaces(window).last().unwrap()
    }

    /// The panes' tabs, by where they are.
    fn tabs(&self) -> Vec<Rect> {
        let tab = |s: &Shape| if let Shape::Rect(r) = s { Some(r.rect).filter(|r| (r.size() - crate::panes::TAB).length() < 0.1) } else { None };
        self.shapes.iter().filter_map(|(_, s)| tab(s)).collect()
    }

    /// The conversation's messages in view, by name ("Request 3").
    fn messages(&self) -> BTreeMap<String, Words> {
        let mut all = BTreeMap::new();
        for (clip, s) in &self.shapes {
            let Shape::Text(t) = s else { continue };
            let text = t.galley.text();
            let seen = clip.intersect(s.visual_bounding_rect());
            if text.contains(" word ") && seen.is_positive() {
                let name = text.split(' ').take(2).collect::<Vec<_>>().join(" ");
                all.insert(name, Words { seen, clip: *clip, top: t.pos.y, solid: t.opacity_factor });
            }
        }
        all
    }

    fn text(&self, words: &str) -> Option<Rect> {
        self.shapes.iter().find_map(|(clip, s)| match s {
            Shape::Text(t) if t.galley.text() == words => Some(clip.intersect(s.visual_bounding_rect())),
            _ => None,
        })
    }
}

impl Window {
    /// A project with its side panel filled and a conversation of many lengths, at rest at its end.
    fn new(scale: f32) -> Window {
        Window::of(scale, 60)
    }

    /// The same with this many questions, each answered.
    fn of(scale: f32, questions: usize) -> Window {
        let mut app = crate::demo::app(crate::demo::engine(Mode::Beginner, true));
        crate::demo::fill_project(&mut app);
        app.settings.reduce_motion = ReduceMotion::Off;
        let mut feed = Vec::new();
        for i in 0..questions {
            feed.push(FeedItem::User(UserItem::Text(format!("Request {i} {}", "word ".repeat(40 + i % 60)))));
            feed.push(FeedItem::Agent { text: format!("Answer {i} {}", "word ".repeat(50 + i % 60)), streaming: false });
        }
        app.state.feed = feed.into();
        app.facts.open_questions.clear();
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        let mut w = Window { ctx, app, size: vec2(1280.0, 820.0), scale, time: 0.0, pointer: pos2(1.0, 1.0) };
        w.rest();
        w
    }

    fn rect(&self) -> Rect {
        Rect::from_min_size(Pos2::ZERO, self.size)
    }

    /// The next frame, `step` seconds after the last one.
    fn step(&mut self, step: f64, events: Vec<Event>) -> Frame {
        self.time += step;
        let mut raw = egui::RawInput { screen_rect: Some(self.rect()), time: Some(self.time), events, ..Default::default() };
        raw.viewports.entry(egui::ViewportId::ROOT).or_default().native_pixels_per_point = Some(self.scale);
        let app = &mut self.app;
        let before = items_laid_out();
        let mut out = self.ctx.run_ui(raw, |ui| app.show(ui));
        out.textures_delta.clear();
        let mut shapes = Vec::new();
        out.shapes.into_iter().for_each(|c| flat(c.clip_rect, c.shape, &mut shapes));
        let more = out.viewport_output[&egui::ViewportId::ROOT].repaint_delay.is_zero();
        Frame { shapes, laid_out: items_laid_out() - before, passes: out.platform_output.num_completed_passes, more }
    }

    /// Where each widget takes clicks after the last frame drawn.
    fn takes_clicks(&self) -> Vec<(egui::Id, Rect)> {
        self.ctx.viewport(|v| {
            let all = v.prev_pass.widgets.layers().flat_map(|(_, widgets)| widgets);
            let mut all: Vec<_> = all.filter(|w| w.sense.senses_click() && w.interact_rect.is_positive()).map(|w| (w.id, w.interact_rect)).collect();
            all.sort_by_key(|(id, _)| id.value());
            all
        })
    }

    fn frame(&mut self) -> Frame {
        self.step(FRAME, Vec::new())
    }

    fn rest(&mut self) -> Frame {
        (0..80).for_each(|_| drop(self.frame()));
        self.frame()
    }

    fn button(&self, pressed: bool) -> Event {
        Event::PointerButton { pos: self.pointer, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE }
    }

    /// Presses the tab of `pane` and lets it go: the frame that takes the click.
    fn click_tab(&mut self, pane: Pane) -> Frame {
        let tabs = self.frame().tabs();
        let x = |r: &Rect| r.center().x;
        let tab = if pane == Pane::Sidebar { tabs.iter().min_by(|a, b| x(a).total_cmp(&x(b))) } else { tabs.iter().max_by(|a, b| x(a).total_cmp(&x(b))) };
        self.pointer = tab.unwrap().center();
        self.step(FRAME, vec![Event::PointerMoved(self.pointer)]);
        self.step(FRAME, vec![self.button(true)]);
        self.step(FRAME, vec![self.button(false)])
    }

    /// Scrolls the conversation up from its end.
    fn scroll_up(&mut self) {
        let wheel = Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0.0, 1500.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        };
        self.step(FRAME, vec![Event::PointerMoved(pos2(600.0, 300.0)), wheel]);
        self.rest();
        self.step(FRAME, vec![Event::PointerGone]);
    }
}

/// The painted edge of a pane goes one way from where it rested to where it will, over several
/// frames, with its tab on it and nothing between it and the page; also when one frame takes long,
/// as the first one can in a big project.
#[test]
fn both_panes_are_seen_to_slide_both_ways() {
    for scale in [1.0, 1.5] {
        for pane in [Pane::Side, Pane::Sidebar] {
            for slow in [None, Some(0), Some(1)] {
                let mut w = Window::new(scale);
                for open in [false, true] {
                    let case = format!("{pane:?}, open {open}, scale {scale}, slow frame {slow:?}");
                    let all = w.app.state.feed.len();
                    let window = w.rect();
                    let edge = |f: &Frame| if pane == Pane::Side { f.page(window).right() } else { f.page(window).left() };
                    let first = w.rest();
                    let clicked = w.click_tab(pane);
                    assert!(clicked.laid_out < all, "{case}: the click alone lays out the whole conversation, which holds up the first frame of the slide");
                    let mut edges = vec![edge(&first), edge(&clicked)];
                    for i in 0..40 {
                        let f = w.step(if slow == Some(i) { 0.4 } else { FRAME }, Vec::new());
                        let at = edge(&f);
                        assert!(
                            f.tabs().iter().any(|t| t.x_range().expand(1.0).contains(at)),
                            "{case}, frame {i}: the edge is at {at}, the tabs at {:?}",
                            f.tabs()
                        );
                        if pane == Pane::Side {
                            // The panel begins where the page ends, and its contents are painted up
                            // to there.
                            let panel = f.surfaces(window).into_iter().rev().nth(1).filter(|r| r.right() >= window.right() && r.left() > window.center().x);
                            assert!(panel.is_none_or(|p| (p.left() - at).abs() <= 1.0), "{case}, frame {i}: the panel is {panel:?}, the page ends at {at}");
                            assert_eq!(panel.is_none(), at >= window.right(), "{case}, frame {i}: the panel is there until the page takes its place");
                            if let Some(tab) = f.text("Overview") {
                                assert!(tab.width() <= 0.0 || tab.left() >= at - 0.1, "{case}, frame {i}: its contents run into the page");
                            }
                        }
                        edges.push(at);
                    }
                    let (from, to) = (edges[0], edges[edges.len() - 1]);
                    let way = (to - from).signum();
                    assert!((to - from).abs() > 100.0, "{case}: {edges:?}");
                    assert!(edges.windows(2).all(|e| (e[1] - e[0]) * way >= 0.0), "{case}: it goes one way: {edges:?}");
                    edges.dedup();
                    let between = edges.iter().filter(|x| (**x - from).abs() > 1.0 && (**x - to).abs() > 1.0).count();
                    assert!(between > 3, "{case}: it is seen on its way: {edges:?}");
                }
            }
        }
    }
}

/// What changes the page's width while the conversation is looked at.
#[derive(Clone, Copy, Debug)]
enum Change {
    Tab(Pane),
    /// The window's edge is dragged this far at a time, with these numbers of frames from one time
    /// to the next, over and over: the pointer doesn't move on every frame.
    Drag(f32, &'static [usize]),
    /// Selecting messages begins or ends: the column of checkboxes slides in or out.
    Checks,
}

/// On how many frames from the start the window's edge can be dragged, and how far at most.
const DRAGGED: usize = 30;
const FARTHEST: f32 = 240.0;

impl Change {
    /// Whether it drags the window's edge on frame `i`.
    fn drags(self, i: usize) -> Option<f32> {
        let Change::Drag(by, gaps) = self else { return None };
        let mut at = 0;
        let times = (FARTHEST / by.abs()) as usize;
        for gap in gaps.iter().cycle().take(times).take_while(|_| i < DRAGGED) {
            if at >= i {
                return (at == i).then_some(by);
            }
            at += gap;
        }
        None
    }
}

/// The largest height without a message between the first and the last one in view.
fn widest_gap(messages: &BTreeMap<String, Words>) -> f32 {
    let mut seen: Vec<Rangef> = messages.values().map(|m| m.seen.y_range()).collect();
    seen.sort_by(|a, b| a.min.total_cmp(&b.min));
    seen.windows(2).map(|p| p[1].min - p[0].max).fold(0.0, f32::max)
}

/// Makes `change` to the window at rest, and looks at the conversation on every frame of it: it is
/// there, solid, without a hole, cut where it was cut before, and in its place, which is its end or
/// the message at the top of the view. Egui warns of a page drawn twice on three frames in a row.
/// Returns on how many frames the whole conversation was laid out, and how many were drawn twice.
fn stays_in_place(w: &mut Window, change: Change, at_end: bool, case: &str) -> (usize, usize) {
    let all = w.app.state.feed.len();
    let rest = w.rest().messages();
    let view = |m: &BTreeMap<String, Words>| m.values().map(|w| w.clip.y_range()).reduce(|a, b| Rangef::new(a.min.min(b.min), a.max.max(b.max))).unwrap();
    let in_view = view(&rest);
    // Its end by the foot of its view: what is under that takes more lines in a narrower window.
    let ctx = w.ctx.clone();
    let under = move || in_view.min + ctx.data(|d| d.get_temp::<f32>(egui::Id::unique("project-feed-height"))).unwrap();
    let place = |m: &BTreeMap<String, Words>| {
        if at_end {
            m.values().map(|w| w.seen.bottom()).fold(f32::MIN, f32::max) - under()
        } else {
            let first = rest.iter().min_by(|a, b| a.1.top.total_cmp(&b.1.top)).unwrap().0;
            m.get(first).map_or(f32::NAN, |w| w.top)
        }
    };
    let (gap, was) = (widest_gap(&rest), place(&rest));
    let (mut twice, mut whole, mut again) = (0, 0, 0);
    for i in 0..DRAGGED + 40 {
        if let Some(by) = change.drags(i) {
            w.size.x += by;
        }
        let f = match change {
            Change::Tab(pane) if i == 0 => w.click_tab(pane),
            Change::Checks if i == 0 => {
                crate::selecting::toggle(&mut w.app, &w.ctx);
                // As with the pointer: a control with the keyboard needs every item.
                if let Some(id) = w.ctx.memory(|m| m.focused()) {
                    w.ctx.memory_mut(|m| m.surrender_focus(id));
                }
                w.frame()
            }
            _ => w.frame(),
        };
        let shown = f.messages();
        for (name, m) in &shown {
            assert!(m.solid >= 1.0, "{case}, frame {i}: {name} is see-through: {}", m.solid);
        }
        let now = place(&shown);
        assert!((now - was).abs() <= 1.0, "{case}, frame {i}: the conversation went from {was} to {now}");
        assert!(widest_gap(&shown) <= gap + 1.0, "{case}, frame {i}: a hole of {} where the widest was {gap}", widest_gap(&shown));
        let cut = view(&shown);
        assert!(
            cut.min >= in_view.min - 1.0 && cut.max <= under() + 1.0,
            "{case}, frame {i}: painted in {cut:?}, the view is from {} to {}",
            in_view.min,
            under()
        );
        let top = shown.values().map(|m| m.seen.top()).fold(f32::MAX, f32::min);
        assert!(top <= in_view.min + gap + 1.0, "{case}, frame {i}: nothing over {top}, the view starts at {}", in_view.min);
        twice = if f.passes > 1 { twice + 1 } else { 0 };
        assert!(twice < 3, "{case}, frame {i}: the page is drawn twice on {twice} frames in a row");
        whole += usize::from(f.laid_out >= all);
        again += usize::from(f.passes > 1);
    }
    (whole, again)
}

/// The conversation stays in place while a pane slides, and while the window's edge is dragged with
/// a new width on every frame or only on some, and all of it is laid out once, when that is over.
#[test]
fn the_conversation_stays_in_view_and_in_place_as_its_width_changes() {
    let mut changes = vec![Change::Tab(Pane::Side), Change::Tab(Pane::Side), Change::Tab(Pane::Sidebar), Change::Tab(Pane::Sidebar)];
    changes.extend([-3.0, 3.0].map(|by| Change::Drag(by, &[1])));
    for gaps in [&[1][..], &[2], &[3], &[1, 3, 2, 1, 1, 4]] {
        changes.extend([-7.0, 7.0].map(|by| Change::Drag(by, gaps)));
    }
    for scale in [1.0, 1.5] {
        for at_end in [true, false] {
            let mut w = Window::new(scale);
            if !at_end {
                w.scroll_up();
            }
            for &change in &changes {
                let case = format!("{change:?}, at its end {at_end}, scale {scale}");
                let (whole, _) = stays_in_place(&mut w, change, at_end, &case);
                assert!(whole <= 1, "{case}: the whole conversation was laid out on {whole} frames");
            }
        }
    }
}

/// With a screen reader too, no frame of a drag lays out a long conversation whole, though each step
/// of the drag moves its end by more than the height of the view.
#[test]
fn a_long_conversation_with_a_screen_reader_stays_in_place_as_its_width_changes() {
    for at_end in [true, false] {
        let mut w = Window::of(1.0, 200);
        if !at_end {
            w.scroll_up();
        }
        w.ctx.enable_accesskit();
        for gaps in [&[1][..], &[2]] {
            for by in [-5.0, 5.0] {
                let change = Change::Drag(by, gaps);
                let case = format!("{change:?}, at its end {at_end}");
                let (whole, again) = stays_in_place(&mut w, change, at_end, &case);
                assert_eq!(whole, 0, "{case}: laid out whole on {whole} frames");
                assert!(again <= 2, "{case}: drawn twice as the drag begins and ends at most, not on {again} frames");
            }
        }
    }
}

/// The column of checkboxes makes the messages a little narrower on each frame of its slide. In
/// these windows some message in view wraps anew on several frames in a row: a high one shows many.
#[test]
fn the_conversation_stays_in_place_as_the_checkboxes_slide_in_and_out() {
    for scale in [1.0, 1.5] {
        for size in [vec2(1238.0, 1600.0), vec2(1160.0, 1600.0), vec2(1175.0, 820.0)] {
            for at_end in [true, false] {
                let mut w = Window::new(scale);
                w.size = size;
                if !at_end {
                    w.scroll_up();
                }
                for way in ["in", "out"] {
                    stays_in_place(&mut w, Change::Checks, at_end, &format!("{way}, {size}, at its end {at_end}, scale {scale}"));
                }
            }
        }
    }
}

/// In a low window one long message is many times as tall as the conversation's view, and each step
/// of a fast drag changes its height by more than that view.
#[test]
fn a_long_message_in_a_low_window_stays_at_its_end_in_a_fast_drag() {
    let mut w = Window::new(1.0);
    // A builder's long answer is cut until "Show more" is pressed; a person's message never is.
    w.app.state.feed.push(FeedItem::User(UserItem::Text(format!("Request last {}", "word ".repeat(1500)))));
    w.click_tab(Pane::Side);
    w.rest();
    w.click_tab(Pane::Sidebar);
    w.size = vec2(760.0, 400.0);
    w.rest();
    for gaps in [&[1][..], &[2]] {
        for by in [-40.0, 40.0] {
            let change = Change::Drag(by, gaps);
            stays_in_place(&mut w, change, true, &format!("{change:?}"));
        }
    }
}

/// A conversation that fits its view has nowhere to go: it is drawn once on each frame. Not dragged
/// so far that the panel beside it needs more lines.
#[test]
fn a_short_conversation_stays_in_place_as_its_width_changes() {
    let mut w = Window::of(1.0, 1);
    for gaps in [&[1][..], &[2]] {
        for by in [-2.0, 2.0] {
            let change = Change::Drag(by, gaps);
            let (_, again) = stays_in_place(&mut w, change, false, &format!("{change:?}"));
            assert_eq!(again, 0, "{change:?}: nothing is drawn twice");
        }
    }
}

/// While the width changes, messages just out of view take clicks where the project's bar is. Once
/// it keeps still, and with no input to draw another frame, that is over.
#[test]
fn clicks_go_where_they_belong_on_the_last_frame_after_a_drag() {
    for by in [-7.0, 7.0] {
        for at_end in [true, false] {
            let mut w = Window::new(1.0);
            if !at_end {
                w.scroll_up();
            }
            for _ in 0..10 {
                w.size.x += by;
                w.frame();
            }
            let drawn = (0..100).take_while(|_| w.frame().more).count();
            assert!(drawn < 100, "{by}, at its end {at_end}: it goes on drawing");
            let last = w.takes_clicks();
            w.rest();
            let rest = w.takes_clicks();
            let wrong: Vec<_> = last.iter().filter(|l| !rest.contains(l)).collect();
            assert!(wrong.is_empty(), "{by}, at its end {at_end}: after {drawn} frames these take clicks where they don't once it is at rest: {wrong:?}");
        }
    }
}

type App = Harness<'static, CraftApp>;

/// The sidebar with more projects than fit.
#[derive(Clone, Copy, Debug)]
struct Full {
    size: (f32, f32),
    scale: f32,
    fold: bool,
    pins: bool,
    theme: ThemeKind,
}

impl Full {
    fn open(self) -> App {
        let mut h =
            Harness::builder().with_size(vec2(self.size.0, self.size.1)).with_pixels_per_point(self.scale).with_step_dt(1.0 / 60.0).build_eframe(move |cc| {
                CraftApp::setup_context(&cc.egui_ctx);
                let mut a = crate::demo::app(crate::demo::engine(Mode::Beginner, true));
                crate::demo::fill_sidebar(&mut a, self.pins);
                a.state.sidebar_folded = self.fold;
                a.settings.theme = self.theme.id().into();
                a
            });
        h.run_steps(60);
        assert_eq!(h.state().theme_kind(), self.theme);
        h
    }
}

/// What the app paints now, with the part of each that is in view.
fn painted(h: &App) -> Vec<(Rect, Shape)> {
    let mut shapes = Vec::new();
    h.output().shapes.iter().for_each(|c| flat(c.clip_rect, c.shape.clone(), &mut shapes));
    shapes.into_iter().map(|(clip, s)| (clip.intersect(s.visual_bounding_rect()), s)).filter(|(seen, _)| seen.is_positive()).collect()
}

/// The room the sidebar's scroll bar takes and senses the pointer in, if there is one.
fn sidebar_bar(h: &App) -> Option<Rect> {
    let named = |name| h.query_by_role_and_label(Role::ScrollBar, name).map(|n| n.rect());
    named("Projects").or_else(|| named("Sidebar"))
}

/// The middles of the folded strip's icons in view, across: each is the picture in its button.
fn icon_line(h: &App) -> Vec<f32> {
    // From the first row down: the title bar is over it.
    let top = row(h, "New project").top();
    let buttons: Vec<_> = h.query_all_by_role(Role::Button).map(|n| n.rect()).filter(|r| r.right() < crate::sidebar::FOLDED && r.top() >= top).collect();
    pictures_in(h, &buttons)
}

/// The middles, across, of the pictures in `buttons`.
fn pictures_in(h: &App, buttons: &[Rect]) -> Vec<f32> {
    let pictures = painted(h).into_iter().filter(|(_, s)| matches!(s, Shape::Rect(r) if r.brush.is_some()) || matches!(s, Shape::Mesh(_)));
    pictures.filter(|(seen, _)| buttons.iter().any(|b| b.contains_rect(*seen))).map(|(seen, _)| seen.center().x).collect()
}

fn row(h: &App, name: &str) -> Rect {
    h.get_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with(name))).rect()
}

/// Every kind of sidebar with more projects than fit, and the folded one in a window so low that all
/// of it scrolls.
fn full_sidebars() -> Vec<Full> {
    let mut all = Vec::new();
    for theme in [ThemeKind::Studio, ThemeKind::StudioLight] {
        for pins in [false, true] {
            for scale in [1.0, 1.5] {
                all.extend([false, true].map(|fold| Full { size: (1280.0, 820.0), scale, fold, pins, theme }));
            }
        }
        all.push(Full { size: (760.0, 420.0), scale: 1.5, fold: true, pins: true, theme });
    }
    all
}

/// Folded or not, the sidebar's scroll bar is seen, has room of its own beside the rows and all they
/// show, and is clear of the pane's tab: with the pointer away, on a row, and on the bar, which then
/// is at its widest and shows its rail.
#[test]
fn the_sidebars_scroll_bar_is_clear_of_its_rows_and_of_its_tab() {
    for case in full_sidebars() {
        // Less the pixel that edges are put on at a fractional scale.
        let least = crate::theme::SCROLL_GAP - if case.scale.fract() == 0.0 { 0.01 } else { 1.0 / case.scale };
        let mut h = case.open();
        let bar = sidebar_bar(&h).unwrap_or_else(|| panic!("{case:?}: there is no scroll bar"));
        let tab = h.get_by_label(&Pane::Sidebar.handle_label(!case.fold)).rect();
        assert!(!bar.intersects(tab), "{case:?}: the bar {bar:?} and the tab {tab:?} share a place to click");
        for pointer in [pos2(600.0, 300.0), pos2(30.0, bar.center().y), bar.center()] {
            h.event(Event::PointerMoved(pointer));
            h.run_steps(30);
            let case = format!("{case:?}, pointer {pointer:?}");
            let shapes = painted(&h);
            let of_bar: Vec<_> = shapes.iter().map(|(seen, _)| *seen).filter(|r| bar.expand(0.5).contains_rect(*r)).collect();
            assert!(!of_bar.is_empty(), "{case}: no scroll bar is seen");
            if pointer == bar.center() {
                assert!(of_bar.iter().any(|r| r.height() > bar.height() - 1.0 && r.width() > bar.width() - 1.0), "{case}: its rail isn't seen: {of_bar:?}");
            }
            let rows: Vec<_> =
                h.query_all_by_role(Role::Button).map(|n| n.rect()).filter(|r| r.left() < bar.left() && r.y_range().intersects(bar.y_range())).collect();
            assert!(rows.len() > 1, "{case}: rows are found beside the bar: {rows:?}");
            let widest = rows.iter().map(|r| r.width()).fold(0.0, f32::max);
            // What the rows show: all that is painted beside the bar but the pane itself.
            let shown =
                shapes.iter().map(|(seen, _)| *seen).filter(|r| r.left() < bar.left() && r.width() <= widest + 0.5 && r.y_range().intersects(bar.y_range()));
            let near: Vec<_> = rows.iter().copied().chain(shown).filter(|r| r.right() + least > bar.left()).collect();
            assert!(near.is_empty(), "{case}: too close to the bar {bar:?}: {near:?}");
        }
    }
}

/// Folded, every icon of the strip is on one line, the same one whether the projects fit or not, and
/// the same one as at full width.
#[test]
fn the_folded_sidebars_icons_stay_on_one_line() {
    for case in full_sidebars().into_iter().filter(|c| c.fold) {
        let mut h = case.open();
        let full = icon_line(&h);
        assert!(sidebar_bar(&h).is_some(), "{case:?}");
        h.state_mut().projects.truncate(1);
        h.run_steps(60);
        let few = icon_line(&h);
        if case.size.1 > 800.0 {
            assert!(sidebar_bar(&h).is_none(), "{case:?}: they fit now");
        }
        assert!(full.len().min(few.len()) > 3, "{case:?}: the icons are found: {full:?}, {few:?}");
        crate::panes::set_open(h.state_mut(), Pane::Sidebar, true);
        h.run_steps(60);
        let new_project = row(&h, "New project");
        assert!(new_project.width() > crate::sidebar::FOLDED, "{case:?}: it is at full width");
        let wide = pictures_in(&h, &[new_project]);
        assert_eq!(wide.len(), 1, "{case:?}");
        // Within the pixel an icon is put on.
        let off: Vec<_> = full.iter().chain(&few).chain(&wide).filter(|x| (*x - full[0]).abs() > 1.0 / case.scale).collect();
        assert!(off.is_empty(), "{case:?}: off the line at {}: {off:?}", full[0]);
    }
}

/// Every project can be reached, with the wheel and with the keyboard.
#[test]
fn the_sidebars_last_project_is_reached() {
    for full in full_sidebars().into_iter().filter(|c| c.theme == ThemeKind::Studio) {
        let case = format!("{full:?}");
        let mut h = full.open();
        let window = Rect::from_min_size(Pos2::ZERO, h.ctx.content_rect().size());
        // Above the theme switch and Settings.
        let reached = |h: &App| window.contains_rect(row(h, "Project 39")) && row(h, "Project 39").bottom() <= row(h, "Settings").top();
        assert!(!reached(&h), "{case}: there is more than fits");
        let on_a_row = row(&h, "Project 00").center();
        h.event(Event::PointerMoved(on_a_row));
        for _ in 0..40 {
            h.event(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Line,
                delta: vec2(0.0, -3.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            });
            h.run_steps(4);
        }
        h.run_steps(60);
        assert!(reached(&h), "{case}: the wheel reaches the last project, at {:?}", row(&h, "Project 39"));

        let mut h = full.open();
        h.get_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with("New project"))).focus();
        h.run_steps(2);
        for _ in 0..80 {
            if h.get_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with("Project 39"))).is_focused() {
                break;
            }
            h.event(Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
            h.run_steps(2);
        }
        h.run_steps(60);
        assert!(reached(&h), "{case}: Tab reaches the last project, at {:?}", row(&h, "Project 39"));
    }
}
