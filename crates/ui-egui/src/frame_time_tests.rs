//! What a frame of the project page costs does not grow with the conversation. The tests count work
//! (what is laid out, built again or read) and never time it; [`frame_times`] prints the times, run
//! by hand:
//!
//! ```sh
//! cargo test -p craft-anything-ui-egui --lib frame_times -- --ignored --nocapture
//! ```

use crate::CraftApp;
use crate::state::{Feed, FeedItem, SideTab, UserItem};
use craft_anything_ai::rebuild::Step;
use craft_anything_engine::Mode;
use craft_anything_engine::inbox::{Request, RequestKind};
use craft_anything_engine::workspace::{CheckResult, Claim, TargetRef, Workspace};
use egui::accesskit::{Action, ActionRequest, Role};
use egui::{Context, Event, Pos2, Rect, Vec2};
use std::cell::Cell;
use std::path::Path;
use std::time::{Duration, Instant};

/// Work that must not be done again for a conversation that didn't change, or for more of it than is
/// on screen.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Work {
    /// A part of the feed worked out (`feed_layout::Places::update`).
    Part,
    /// A part of the feed gone through to draw it.
    Walk,
    /// The whole conversation looked through for something.
    Look,
    /// An item looked at for the outline's rows.
    Row,
    /// An item searched by the find bar.
    Search,
    /// A project's small record read from disk.
    Read,
}

thread_local! {
    static DONE: Cell<[usize; 6]> = const { Cell::new([0; 6]) };
}

/// Counts one of `work`, done on this thread.
pub(crate) fn count(work: Work) {
    DONE.with(|done| {
        let mut n = done.get();
        n[work as usize] += 1;
        done.set(n);
    });
}

/// A conversation of about `n` items of every kind, in the shares a long build has them.
fn conversation(n: usize) -> Feed {
    let mut feed = Feed::new();
    let mut i = 0;
    while feed.len() < n {
        i += 1;
        feed.push(FeedItem::User(UserItem::Text(format!("Request {i}: make the list on page {i} sort by date, and keep the header in view."))));
        for part in 0..3 {
            feed.push(FeedItem::Step { step: Step::Build, text: format!("Building part {part} of request {i}") });
            for _ in 0..3 {
                feed.push(FeedItem::Work { tools: vec![("write_file".into(), Some(true)), ("run_command".into(), Some(part != 1))], notes: Vec::new() });
            }
            let code = "```rust\nfn sort(items: &mut Vec<Item>) {\n    items.sort_by_key(|i| i.date);\n}\n```";
            let words = "The list now sorts by **date**, newest first. ".repeat(part + 1);
            feed.push(FeedItem::Agent {
                text: format!("Answer {i}.{part}. {words}\n\n- The `header` stays\n- So does the *filter*\n\n{code}"),
                streaming: false,
            });
        }
        if i % 4 == 0 {
            let mut check = CheckResult::new(CheckResult::BUILD, i as u32, true, "It builds and starts.");
            check.claims = (0..4).map(|c| Claim::new(format!("Requirement {c} holds"), c != 3, "It doesn't yet.")).collect();
            feed.push(FeedItem::Check(check));
        }
        if i % 6 == 0 {
            feed.push(FeedItem::Error { message: format!("npm run build failed in round {i}"), remediation: Some("Run npm install.".into()), log: None });
        }
        if i % 5 == 0 {
            let request = Request {
                id: format!("q{i}"),
                kind: RequestKind::Question,
                title: format!("Should page {i} have a footer?"),
                detail: "The original has one on some pages.".into(),
                choices: vec!["Yes".into(), "No".into()],
                allow_text: true,
                action: None,
                created_ms: i as u64,
            };
            feed.push(FeedItem::Ask { request, answer: Some("Yes".into()), submission: None });
        }
    }
    feed
}

/// The project page with a conversation of about `n` items, drawn frame by frame.
struct Page {
    _dir: tempfile::TempDir,
    ctx: Context,
    app: CraftApp,
    ws: Workspace,
    time: f64,
    size: Vec2,
}

/// The middle of the conversation, clear of the panes.
const IN_FEED: Pos2 = egui::pos2(640.0, 300.0);

impl Page {
    fn new(n: usize, mode: Mode) -> Page {
        let dir = tempfile::tempdir().unwrap();
        let ws = Workspace::create(dir.path(), "Game", "Make a game", TargetRef::None).unwrap();
        let mut feed = craft_anything_engine::feed::load_for_write(&ws);
        feed.clear();
        feed.append(conversation(n));
        craft_anything_engine::feed::save(&ws.root, &mut feed).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(mode, true));
        app.settings.projects_dir = Some(dir.path().to_path_buf());
        app.settings.project_folders.clear();
        app.open_workspace(ws.clone());
        let ctx = Context::default();
        CraftApp::setup_context(&ctx);
        let mut page = Page { _dir: dir, ctx, app, ws, time: 0.0, size: Vec2::new(1280.0, 820.0) };
        page.wait();
        page.rest();
        page
    }

    /// One frame, 16 ms after the one before.
    fn frame(&mut self, events: Vec<Event>) -> egui::FullOutput {
        self.time += 0.016;
        let screen_rect = Some(Rect::from_min_size(Pos2::ZERO, self.size));
        let raw = egui::RawInput { screen_rect, time: Some(self.time), events, ..Default::default() };
        let app = &mut self.app;
        let mut out = self.ctx.run_ui(raw, |ui| app.show(ui));
        out.textures_delta.clear();
        out
    }

    /// Until the reads behind the page are done.
    fn wait(&mut self) {
        let started = Instant::now();
        loop {
            self.frame(Vec::new());
            if self.app.jobs.running().next().is_none() {
                break;
            }
            assert!(started.elapsed() < Duration::from_secs(60), "the reads finish");
            std::thread::sleep(Duration::from_millis(2));
        }
        self.frame(Vec::new());
    }

    /// Until nothing moves.
    fn rest(&mut self) {
        for _ in 0..70 {
            self.frame(Vec::new());
        }
    }

    fn root(&self) -> &Path {
        &self.ws.root
    }

    fn press(&mut self, at: Pos2) {
        for pressed in [true, false] {
            let button = Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
            self.frame(vec![Event::PointerMoved(at), button]);
        }
    }

    /// The middle and the worst of the next frames, in milliseconds.
    fn time(&mut self, frames: usize, mut before: impl FnMut(&mut Page, usize) -> Vec<Event>) -> (f64, f64) {
        let mut took: Vec<f64> = (0..frames)
            .map(|i| {
                let events = before(self, i);
                let started = Instant::now();
                self.frame(events);
                started.elapsed().as_secs_f64() * 1000.0
            })
            .collect();
        took.sort_by(f64::total_cmp);
        (took[took.len() / 2], took[took.len() - 1])
    }
}

/// What a frame did, for each kind of [`Work`], and how many items it laid out.
type Did = ([usize; 6], usize);

impl Page {
    fn did(&mut self, events: Vec<Event>) -> Did {
        let (work, laid_out) = (DONE.with(Cell::get), crate::project::items_laid_out());
        self.frame(events);
        let now = DONE.with(Cell::get);
        (std::array::from_fn(|i| now[i] - work[i]), crate::project::items_laid_out() - laid_out)
    }

    /// The widgets that take clicks in the conversation's part of the window, and where.
    fn clickable(&self) -> Vec<(egui::Id, Rect)> {
        self.ctx.viewport(|v| {
            let all = v.prev_pass.widgets.layers().flat_map(|(_, widgets)| widgets);
            let mut all: Vec<_> = all.filter(|w| w.sense.senses_click() && w.interact_rect.is_positive()).map(|w| (w.id, w.interact_rect)).collect();
            all.sort_by_key(|(id, _)| id.value());
            all
        })
    }

    /// A place on the words of a message in view.
    fn words(&mut self) -> Pos2 {
        let out = self.frame(Vec::new());
        let words = out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with("Answer ") => Some(t.pos + egui::vec2(20.0, 8.0)).filter(|at| s.clip_rect.contains(*at)),
            _ => None,
        });
        words.expect("a message in view")
    }

    fn find(&mut self, query: &str) {
        let ctx = self.ctx.clone();
        crate::find::open(&mut self.app, &ctx);
        self.app.state.keys.find.as_mut().unwrap().query = query.into();
        self.rest();
    }

    /// Selects messages, with the first ones ticked.
    fn select(&mut self) {
        let mut selecting = crate::selecting::Selecting::default();
        selecting.root = self.root().to_path_buf();
        selecting.ticked = self.app.state.feed.entries().filter_map(|e| e.id.number()).take(40).collect();
        self.app.selecting = Some(selecting);
        self.rest();
    }
}

/// While nothing changed, a frame looks nothing up in the conversation, reads nothing, and goes
/// through and lays out no more of a long conversation than of a short one: whatever is open
/// beside it, with the keyboard on the page, and with text selected in it.
#[test]
fn a_frame_costs_what_is_on_screen_however_long_the_conversation_is() {
    for mode in [Mode::Beginner, Mode::Experienced] {
        let mut most = 0;
        for n in [60, 1500] {
            let mut p = Page::new(n, mode);
            // As much as a short conversation has.
            if most == 0 {
                most = p.app.state.feed.len();
            }
            let still = |p: &mut Page, case: &str| {
                let ([part, walk, look, row, search, read], laid_out) = p.did(Vec::new());
                assert_eq!([part, look, row, search, read], [0; 5], "{mode:?}, {n} items, {case}: parts, looks, outline rows, items searched, reads");
                assert!(walk <= most && laid_out <= most, "{mode:?}, {n} items, {case}: {walk} parts gone through, {laid_out} items laid out");
            };
            for tab in [SideTab::Overview, SideTab::Checks, SideTab::Saved, SideTab::Outline] {
                if tab != SideTab::Outline || mode == Mode::Experienced {
                    p.app.state.side_tab = tab;
                    p.rest();
                    still(&mut p, &format!("{tab:?}"));
                }
            }
            p.find("header");
            still(&mut p, "finding");
            let ctx = p.ctx.clone();
            crate::find::close(&mut p.app, &ctx);
            p.select();
            still(&mut p, "selecting");
            p.app.selecting = None;
            p.rest();
            ctx.memory_mut(|m| m.request_focus(crate::project_side::tab_focus_id(SideTab::Overview)));
            p.rest();
            assert!(ctx.memory(|m| m.focused()).is_some() || mode == Mode::Experienced, "the keyboard is on a tab of the side panel");
            still(&mut p, "the keyboard beside the conversation");
        }
    }
}

/// The page back from another window: its files are read behind it, and the conversation isn't gone
/// through again.
#[test]
fn coming_back_to_the_window_reads_nothing_and_builds_nothing_again() {
    let mut p = Page::new(1500, Mode::Experienced);
    p.app.headless = false;
    let mut did = vec![p.did(vec![Event::WindowFocused(false), Event::WindowFocused(true)])];
    assert!(p.app.jobs.running().next().is_some(), "what may have changed is read in the background");
    let started = Instant::now();
    while p.app.jobs.running().next().is_some() {
        assert!(started.elapsed() < Duration::from_secs(60), "the reads finish");
        std::thread::sleep(Duration::from_millis(2));
        did.push(p.did(Vec::new()));
    }
    did.push(p.did(Vec::new()));
    let long = p.app.state.feed.len();
    for (i, ([part, walk, look, row, search, read], laid_out)) in did.into_iter().enumerate() {
        assert_eq!([part, look, row, search, read], [0; 5], "frame {i}: parts, looks, outline rows, items searched, reads");
        assert!(walk * 5 < long && laid_out * 5 < long, "frame {i}: {walk} parts gone through, {laid_out} of {long} items laid out");
    }
}

/// A pane slides open and shut: no frame of it, nor the ones after it, lays out more than some of a
/// long conversation, and once it is over all of it has the heights a fresh layout gives it.
#[test]
fn no_frame_of_a_slide_lays_out_the_whole_conversation() {
    let mut p = Page::new(1500, Mode::Experienced);
    let long = p.app.state.feed.len();
    // Little enough that the pane takes some of the conversation's column.
    p.widen(1150.0, 0);
    p.measured();
    let mut tall = vec![crate::project::conversation_height(&p.app)];
    for open in [false, true] {
        crate::panes::set_open(&mut p.app, crate::panes::Pane::Side, open);
        for i in 0..90 {
            let (_, laid_out) = p.did(Vec::new());
            assert!(laid_out * 5 < long, "open {open}, frame {i}: {laid_out} of {long} items laid out");
        }
        let slid = crate::project::conversation_height(&p.app);
        p.app.feed_heights = Default::default();
        p.rest();
        let fresh = crate::project::conversation_height(&p.app);
        assert!((slid - fresh).abs() < 1.0, "open {open}: {slid} tall after the slide, {fresh} laid out afresh");
        assert!((slid - tall[tall.len() - 1]).abs() > 100.0, "open {open}: the slide wrapped messages anew: {slid} tall, {tall:?} before");
        tall.push(slid);
    }
}

/// What is on screen is the same however it was gone to: with what is above it stepped over, and
/// with all of it laid out, as on the first frame of a conversation. So what egui keeps by a
/// widget's id (a hover, a press begun) stays with it.
#[test]
fn stepping_over_what_is_out_of_view_changes_no_widget() {
    for mode in [Mode::Beginner, Mode::Experienced] {
        let mut p = Page::new(300, mode);
        p.rest();
        let (_, few) = p.did(Vec::new());
        let stepped = p.clickable();
        p.app.feed_heights = Default::default();
        let (_, all) = p.did(Vec::new());
        assert!(few * 3 < all, "{mode:?}: {few} laid out, then all {all}");
        assert_eq!(stepped, p.clickable(), "{mode:?}");
    }
}

/// Text selected in a message, as a click on its words leaves it too, lays out no more than is in
/// view, however it is scrolled.
#[test]
fn text_selected_in_a_message_does_not_lay_out_the_conversation() {
    let mut p = Page::new(1500, Mode::Beginner);
    let long = p.app.state.feed.len();
    let selected = |p: &Page| p.ctx.plugin_opt::<egui::text_selection::LabelSelectionState>().is_some_and(|s| s.lock().has_selection());
    let at = p.words();
    let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    p.frame(vec![Event::PointerMoved(at)]);
    p.frame(vec![button(at, true)]);
    let end = at + egui::vec2(60.0, 0.0);
    p.frame(vec![Event::PointerMoved(end)]);
    p.frame(vec![button(end, false)]);
    for i in 0..12 {
        assert!(selected(&p) || i > 2, "the drag selects");
        let (unit, phase, source) = (egui::MouseWheelUnit::Point, egui::TouchPhase::Move, egui::MouseWheelSource::Unknown);
        // Little enough at first to keep it in view.
        let delta = egui::vec2(0.0, if i < 3 { 4.0 } else { 900.0 });
        let (_, laid_out) = p.did(vec![Event::MouseWheel { unit, delta, phase, source, modifiers: egui::Modifiers::NONE }]);
        assert!(laid_out * 5 < long, "frame {i}: {laid_out} of {long} items laid out");
    }
}

/// The message the keyboard is in keeps it when it is scrolled out of view, and is all that is laid
/// out for it.
#[test]
fn the_message_with_the_keyboard_keeps_it_out_of_view() {
    let mut p = Page::new(1500, Mode::Beginner);
    let long = p.app.state.feed.len();
    // Back from the prompt box, into the last message in view that takes the keyboard.
    let back = Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::SHIFT };
    for _ in 0..60 {
        if p.app.outline.focused.is_some() {
            break;
        }
        p.frame(vec![back.clone()]);
        p.frame(Vec::new());
    }
    assert!(p.app.outline.focused.is_some(), "the keyboard is in a message");
    p.rest();
    let had = p.ctx.memory(|m| m.focused()).expect("the keyboard is in the conversation");
    for i in 0..30 {
        let (unit, phase, source) = (egui::MouseWheelUnit::Point, egui::TouchPhase::Move, egui::MouseWheelSource::Unknown);
        let wheel = Event::MouseWheel { unit, delta: egui::vec2(0.0, 900.0), phase, source, modifiers: egui::Modifiers::NONE };
        let (_, laid_out) = p.did(vec![Event::PointerMoved(IN_FEED), wheel]);
        assert!(laid_out * 5 < long, "frame {i}: {laid_out} of {long} items laid out");
    }
    let at = p.ctx.read_response(had).expect("still drawn").rect;
    assert!(at.top() > p.size.y, "out of view");
    assert_eq!(p.ctx.memory(|m| m.focused()), Some(had), "it keeps the keyboard");
}

/// However the conversation changes, what is kept of it (the find bar's matches, what waits, the
/// heights) is what the conversation as it is gives. The outline's rows have a test of their own.
#[test]
fn what_is_kept_follows_the_conversation() {
    let mut p = Page::new(300, Mode::Experienced);
    p.app.state.side_tab = SideTab::Outline;
    p.find("header");
    type Change = fn(&mut Feed);
    let request = |id: &str| Request {
        id: id.into(),
        kind: RequestKind::Question,
        title: "Which header?".into(),
        detail: String::new(),
        choices: Vec::new(),
        allow_text: true,
        action: None,
        created_ms: 1,
    };
    p.app.state.feed.push(FeedItem::Ask { request: request("waits"), answer: None, submission: None });
    let changes: [(&str, Change); 6] = [
        ("a new item", |f| f.push(FeedItem::User(UserItem::Text("Another header, with many words. ".repeat(20))))),
        ("an item edited", |f| *f.get_mut(100).unwrap() = FeedItem::User(UserItem::Text("One header more. ".repeat(60)))),
        ("an item taken out", |f| drop(f.remove(40))),
        ("an item put in", |f| f.insert(10, FeedItem::User(UserItem::Text("A header first".into())))),
        ("a question answered", |f| {
            for item in f.iter_mut() {
                if let FeedItem::Ask { answer, .. } = item {
                    *answer = Some("Yes".into());
                }
            }
        }),
        ("another conversation", |f| *f = conversation(80)),
    ];
    for (case, change) in changes {
        change(&mut p.app.state.feed);
        // As soon as it is drawn.
        p.frame(Vec::new());
        let feed = &p.app.state.feed;
        let find = p.app.state.keys.find.as_ref().unwrap();
        assert_eq!(find.hits, crate::find::hits(feed, "header", true), "{case}: the matches");
        assert_eq!(p.app.known.pending.len(), crate::needs_you::pending(feed).len(), "{case}: what waits");
        p.rest();
        let kept = crate::project::conversation_height(&p.app);
        p.app.feed_heights = Default::default();
        p.rest();
        let fresh = crate::project::conversation_height(&p.app);
        assert!((kept - fresh).abs() < 1.0, "{case}: {kept} tall, laid out afresh {fresh}");
    }
}

/// Stars that can't be read are kept as that: the outline's rows go by them being the same.
#[test]
fn stars_that_cannot_be_read_are_the_same_ones_each_time() {
    let mut p = Page::new(30, Mode::Experienced);
    let root = p.root().to_path_buf();
    std::fs::write(root.join(craft_anything_engine::workspace::stars::STARS_FILE), "{damaged").unwrap();
    p.app.stars.forget(&root);
    assert!(crate::stars::unreadable(&mut p.app, &root).is_some());
    let first = crate::stars::of(&mut p.app, &root);
    assert!(std::sync::Arc::ptr_eq(&first, &crate::stars::of(&mut p.app, &root)));
}

/// How wide the window is made, and back, so that its messages wrap anew: a side pane that opens
/// in a wide window leaves the column as wide as it was.
const WIDE: f32 = 1280.0;
const NARROW: f32 = 700.0;

fn key(key: egui::Key) -> Event {
    Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE }
}

/// The wheel turned over the conversation; `up` it.
fn wheel(up: f32) -> Vec<Event> {
    let (unit, phase, source) = (egui::MouseWheelUnit::Point, egui::TouchPhase::Move, egui::MouseWheelSource::Unknown);
    vec![Event::PointerMoved(IN_FEED), Event::MouseWheel { unit, delta: Vec2::new(0.0, up), phase, source, modifiers: egui::Modifiers::NONE }]
}

impl Page {
    /// Another width, and `frames` drawn since.
    fn widen(&mut self, to: f32, frames: usize) {
        self.size.x = to;
        for _ in 0..frames {
            self.frame(Vec::new());
        }
    }

    /// Until every height is that of the width there is now, which takes a while.
    fn measured(&mut self) {
        self.rest();
        for _ in 0..200 {
            if !crate::project::measuring(&self.app) {
                break;
            }
            self.frame(Vec::new());
        }
        assert!(!crate::project::measuring(&self.app), "all of it is measured in the end");
        self.rest();
    }

    /// Until some of the conversation is measured at its new width, and most isn't.
    fn half_measured(&mut self, to: f32) {
        self.size.x = to;
        for _ in 0..60 {
            self.frame(Vec::new());
            if crate::project::measuring(&self.app) {
                self.frame(Vec::new());
                assert!(crate::project::measuring(&self.app), "more than a frame's worth is left");
                return;
            }
        }
        panic!("the width changed nothing");
    }

    fn at(&self, item: usize) -> Option<Rect> {
        crate::project::drawn_items(&self.app).into_iter().find(|(i, _)| *i == item).map(|(_, r)| r)
    }

    fn go_to(&mut self, item: usize) {
        let (root, id) = (self.root().to_path_buf(), self.app.state.feed.id(item).unwrap());
        crate::outline::go_to(&mut self.app, &root, id);
    }

    fn keyboard_in_the_conversation(&mut self) {
        self.ctx.memory_mut(|m| m.request_focus(crate::keys::feed_id()));
        self.frame(Vec::new());
    }

    /// The first message at `from` or after it.
    fn message(&self, from: usize) -> usize {
        from + self.app.state.feed.iter().skip(from).position(|i| matches!(i, FeedItem::User(_))).unwrap()
    }
}

/// Something gone to right after the window changed width, or while the heights that gave are
/// measured, is where it is once all is: the same place in the view, with the keyboard.
#[test]
fn a_jump_lands_where_it_should_while_heights_are_measured() {
    type Jump = fn(&mut Page);
    let jumps: [(&str, Mode, Jump); 6] = [
        ("a message", Mode::Beginner, |p| p.go_to(p.message(400))),
        ("a message near the start", Mode::Experienced, |p| p.go_to(p.message(30))),
        ("a folded run of work", Mode::Experienced, |p| {
            let work = p.app.state.feed.iter().skip(500).position(|i| matches!(i, FeedItem::Work { .. })).unwrap();
            p.go_to(500 + work);
        }),
        ("the find bar's next match", Mode::Beginner, |p| crate::find::step(p.app.state.keys.find.as_mut().unwrap(), true)),
        ("the find bar's previous match", Mode::Experienced, |p| crate::find::step(p.app.state.keys.find.as_mut().unwrap(), false)),
        ("a located selection", Mode::Beginner, |p| {
            use craft_anything_engine::workspace::{follow_ups::AddedBy, selections};
            let messages = [p.message(200), p.message(300)].map(|i| p.app.state.feed.id(i).unwrap().number().unwrap());
            let saved = selections::save(&p.ws, "These", &messages, AddedBy::Person).unwrap();
            crate::selections::locate(&mut p.app, &p.ctx, &p.ws, saved.id);
        }),
    ];
    for (case, mode, jump) in jumps {
        let mut p = Page::new(900, mode);
        if case.contains("find bar") {
            p.find("page 8");
        }
        let target = |p: &Page| {
            let find = p.app.state.keys.find.as_ref();
            // What it went to: the find bar's match, or the item with the keyboard.
            find.map(|f| f.hits[f.current]).or_else(|| p.app.outline.focused.as_ref().and_then(|(_, id)| p.app.state.feed.position(id)))
        };
        let from = p.app.state.keys.find.as_ref().map(|f| f.current);
        for width in [NARROW, WIDE] {
            p.widen(width, 0);
            p.measured();
            p.app.state.keys.find.iter_mut().for_each(|f| f.current = from.unwrap());
            jump(&mut p);
            p.measured();
            let item = target(&p).unwrap_or_else(|| panic!("{case}: something has the keyboard"));
            let there = p.at(item).unwrap_or_else(|| panic!("{case}: it is in view"));
            for frames in [0, 4, 9, 14] {
                // Back where it was, at the other width.
                p.widen(WIDE + NARROW - width, 0);
                p.app.state.keys.find.iter_mut().for_each(|f| f.current = from.unwrap());
                p.go_to(p.app.state.feed.len() - 1);
                p.measured();
                p.widen(width, frames);
                jump(&mut p);
                p.measured();
                assert_eq!(target(&p), Some(item), "{case}, {width} wide, {frames} frames after");
                let now = p.at(item).map(|r| r.top());
                assert!(now.is_some_and(|y| (y - there.top()).abs() < 2.0), "{case}, {width} wide, {frames} frames after: at {now:?}, not {}", there.top());
            }
        }
    }
}

/// The same as messages start being selected: the column of checkboxes makes them narrower in a
/// window of any width.
#[test]
fn a_jump_lands_where_it_should_as_messages_start_being_selected() {
    let mut p = Page::new(900, Mode::Beginner);
    let item = p.message(400);
    let ticked = |p: &mut Page| {
        let mut selecting = crate::selecting::Selecting::default();
        selecting.root = p.root().to_path_buf();
        selecting.ticked = [1].into();
        p.app.selecting = Some(selecting);
    };
    ticked(&mut p);
    p.measured();
    p.go_to(item);
    p.measured();
    let there = p.at(item).unwrap().top();
    for frames in [0, 6, 12, 20, 30] {
        p.app.selecting = None;
        p.go_to(p.app.state.feed.len() - 1);
        p.measured();
        ticked(&mut p);
        (0..frames).for_each(|_| drop(p.frame(Vec::new())));
        p.go_to(item);
        p.measured();
        let now = p.at(item).map(|r| r.top());
        assert!(now.is_some_and(|y| (y - there).abs() < 2.0), "{frames} frames after: at {now:?}, not {there}");
    }
}

/// The scroll bar's thumb, held where it is while heights are still to be measured, holds the
/// conversation; moved a little, it moves it one way only; let go, the rest is measured.
#[test]
fn the_conversation_keeps_still_under_a_held_scroll_bar() {
    let mut p = Page::new(1500, Mode::Experienced);
    let middle = p.message(700);
    for width in [NARROW, WIDE] {
        p.widen(WIDE + NARROW - width, 0);
        p.go_to(middle);
        p.measured();
        p.half_measured(width);
        let bar = p.app.feed_anchor.bar(&p.ctx).unwrap().rect;
        let button = |pos, pressed| Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let mut at = bar.center();
        p.frame(vec![Event::PointerMoved(at), button(at, true)]);
        for _ in 0..3 {
            p.frame(Vec::new());
        }
        assert!(crate::project::measuring(&p.app), "{width} wide: heights are left to measure");
        let there = |p: &Page| crate::project::drawn_items(&p.app).into_iter().find(|(_, r)| r.bottom() > 300.0).unwrap();
        let (item, was) = there(&p);
        for i in 0..40 {
            p.frame(Vec::new());
            let now = p.at(item).map(|r| r.top());
            assert!(now.is_some_and(|y| (y - was.top()).abs() < 1.0), "{width} wide, held for {i} frames: at {now:?}, not {}", was.top());
        }
        let mut first = item;
        for _ in 0..40 {
            at.y += 0.5;
            p.frame(vec![Event::PointerMoved(at)]);
            let now = there(&p).0;
            assert!(now >= first, "{width} wide: dragged down it went up, from {first} to {now}");
            first = now;
        }
        assert!(first > item, "{width} wide: the drag scrolls it");
        p.frame(vec![button(at, false)]);
        p.measured();
        assert!(p.at(first).is_some(), "{width} wide: let go, it stays where it was dragged to");
    }
}

/// What comes after the last message keeps its place too, when a low view shows nothing else.
#[test]
fn the_continue_card_keeps_its_place_while_heights_are_measured() {
    let mut p = Page::new(900, Mode::Beginner);
    p.app.state.feed.push(FeedItem::Paused);
    p.app.workspace.as_mut().unwrap().manifest.status = craft_anything_engine::workspace::Status::Stopped;
    let card = |out: &egui::FullOutput| {
        out.shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text().starts_with("Everything so far is kept.") => Some(t.pos.y).filter(|y| s.clip_rect.y_range().contains(*y)),
            _ => None,
        })
    };
    let mut alone = 0;
    for height in [260.0, 280.0, 300.0, 360.0, 440.0] {
        p.size = Vec2::new(WIDE, height);
        p.measured();
        p.keyboard_in_the_conversation();
        p.frame(vec![key(egui::Key::End)]);
        p.measured();
        let mut up = wheel(6.0);
        up[0] = Event::PointerMoved(egui::pos2(IN_FEED.x, p.app.feed_anchor.bar(&p.ctx).unwrap().rect.center().y));
        p.frame(up);
        p.rest();
        assert!(!p.app.feed_anchor.ended(), "{height} high: scrolled up a little");
        alone += usize::from(p.app.outline.top.is_none());
        let was = card(&p.frame(Vec::new())).expect("the card is in view");
        p.size.x = NARROW;
        let mut measured = 0;
        for i in 0..60 {
            let now = card(&p.frame(Vec::new()));
            assert!(now.is_some_and(|y| (y - was).abs() < 2.0), "{height} high, frame {i}: the card is at {now:?}, not {was}");
            measured += usize::from(crate::project::measuring(&p.app));
        }
        assert!(measured > 2, "{height} high: heights were measured for {measured} frames");
    }
    assert!(alone > 0, "no view shows only what comes after the last message");
}

/// The keys that scroll the conversation, and "Jump to latest", go as far as they do otherwise.
#[test]
fn scrolling_goes_all_the_way_while_heights_are_measured() {
    let mut p = Page::new(900, Mode::Beginner);
    let last = p.app.state.feed.len() - 1;
    let middle = p.message(400);
    for (n, frames) in [0, 4, 9, 14].into_iter().enumerate() {
        let width = if n % 2 == 0 { NARROW } else { WIDE };
        for how in ["Jump to latest", "End", "Home", "Page Up", "Page Down"] {
            p.widen(WIDE + NARROW - width, 0);
            p.go_to(middle);
            p.measured();
            p.keyboard_in_the_conversation();
            p.widen(width, frames);
            let case = format!("{how}, {width} wide, {frames} frames after");
            let before = crate::project::drawn_items(&p.app);
            let pressed = match how {
                "Jump to latest" => {
                    let jump = egui::Id::unique(("feed-jump", p.root()));
                    p.ctx.data_mut(|d| d.insert_temp(jump, true));
                    Vec::new()
                }
                "End" => vec![key(egui::Key::End)],
                "Home" => vec![key(egui::Key::Home)],
                "Page Up" => vec![key(egui::Key::PageUp)],
                _ => vec![key(egui::Key::PageDown)],
            };
            p.frame(pressed);
            p.measured();
            match how {
                "Jump to latest" | "End" => {
                    assert!(p.app.feed_anchor.ended(), "{case}: at its end");
                    assert!(p.at(last).is_some(), "{case}: the last message is drawn");
                }
                "Home" => assert_eq!(p.app.outline.top.as_ref().map(|(_, i)| *i), Some(0), "{case}"),
                _ => {
                    let up = how == "Page Up";
                    // A page keeps a little of what was in view.
                    let both = before.iter().filter(|(i, r)| r.bottom() > 150.0 && r.top() < 500.0 && *i != last).filter_map(|(i, r)| Some((*r, p.at(*i)?)));
                    let moved: Vec<f32> = both.map(|(was, now)| now.center().y - was.center().y).collect();
                    assert!(!moved.is_empty(), "{case}: some of what was in view is still drawn");
                    assert!(moved.iter().all(|by| if up { *by > 100.0 } else { *by < -100.0 }), "{case}: moved by {moved:?}");
                }
            }
        }
    }
}

/// A reply coming in is followed through a change of width and all the frames it takes to measure
/// the conversation again.
#[test]
fn a_reply_is_followed_while_heights_are_measured() {
    for mode in [Mode::Beginner, Mode::Experienced] {
        let mut p = Page::new(1500, mode);
        p.app.state.feed.push(FeedItem::Agent { text: "Working on it.".into(), streaming: true });
        p.measured();
        for width in [NARROW, WIDE] {
            p.size.x = width;
            let mut measured = 0;
            for i in 0..120 {
                if let Some(FeedItem::Agent { text, .. }) = p.app.state.feed.last_mut() {
                    text.push_str(" More words come in.");
                }
                p.frame(Vec::new());
                measured += usize::from(crate::project::measuring(&p.app));
                let last = p.at(p.app.state.feed.len() - 1).expect("the reply is drawn");
                assert!(last.bottom() < p.size.y, "{mode:?}, {width} wide, frame {i}: the reply ends {} down", last.bottom());
            }
            assert!(measured > 5, "{mode:?}: heights were measured for {measured} frames");
            (0..5).for_each(|_| drop(p.frame(Vec::new())));
            assert!(p.app.feed_anchor.ended(), "{mode:?}, {width} wide: at its end");
        }
        // Not once the person scrolls up, though more comes in and is measured.
        p.half_measured(NARROW);
        for i in 0..60 {
            if let Some(FeedItem::Agent { text, .. }) = p.app.state.feed.last_mut() {
                text.push_str(" More words come in.");
            }
            p.frame(if i == 0 { wheel(400.0) } else { Vec::new() });
        }
        assert!(!p.app.feed_anchor.ended(), "{mode:?}: it stays where the person scrolled it");
    }
}

/// A key that may move the keyboard has what it can go to laid out, also halfway through measuring
/// the conversation, and no more: what is in view stays where it is.
#[test]
fn a_key_moves_nothing_while_heights_are_measured() {
    let mut p = Page::new(1500, Mode::Beginner);
    for (n, pressed) in [egui::Key::Tab, egui::Key::ArrowLeft, egui::Key::ArrowDown].into_iter().enumerate() {
        let width = if n % 2 == 0 { NARROW } else { WIDE };
        p.go_to(p.message(700));
        p.measured();
        p.ctx.memory_mut(|m| m.focused().into_iter().for_each(|id| m.surrender_focus(id)));
        p.frame(Vec::new());
        p.half_measured(width);
        let top = p.app.outline.top.clone().unwrap().1;
        let was = p.at(top).unwrap().top();
        let (_, laid_out) = p.did(vec![key(pressed)]);
        assert!(laid_out * 5 < p.app.state.feed.len(), "{pressed:?}: {laid_out} laid out");
        for i in 0..30 {
            let now = p.at(top).map(|r| r.top());
            assert!(now.is_some_and(|y| (y - was).abs() < 2.0), "{pressed:?}, frame {i}: at {now:?}, not {was}");
            p.frame(Vec::new());
        }
    }
}

/// The arrow keys move the cursor in the prompt box, not the keyboard to a message.
#[test]
fn an_arrow_key_in_the_prompt_box_does_not_lay_out_the_conversation() {
    let mut p = Page::new(1500, Mode::Beginner);
    let long = p.app.state.feed.len();
    crate::project::focus_prompt(&p.ctx);
    p.rest();
    assert!(p.ctx.text_edit_focused(), "the keyboard is in the prompt box");
    for pressed in [egui::Key::ArrowLeft, egui::Key::ArrowRight, egui::Key::ArrowUp, egui::Key::ArrowDown] {
        let (_, laid_out) = p.did(vec![key(pressed)]);
        assert!(laid_out * 5 < long, "{pressed:?}: {laid_out} of {long} items laid out");
    }
}

/// What is measured out of view takes nothing from what is in view: the keyboard stays on a run of
/// work's line, and the line where it is drawn.
#[test]
fn a_run_of_work_keeps_the_keyboard_while_heights_are_measured() {
    let mut p = Page::new(1500, Mode::Experienced);
    p.go_to(p.message(700));
    p.measured();
    let lines = |p: &Page| -> Vec<egui::Id> {
        let drawn = crate::project::drawn_items(&p.app).into_iter().filter(|(_, r)| r.top() > 150.0 && r.bottom() < 500.0);
        let folds = drawn.filter_map(|(i, _)| Some(egui::Id::unique(("feed-work", p.root(), &p.app.state.feed.id(i)?))));
        folds.filter(|id| p.ctx.read_response(*id).is_some()).collect()
    };
    let line = *lines(&p).first().expect("a run of work in view");
    p.ctx.memory_mut(|m| m.request_focus(line));
    p.frame(Vec::new());
    for width in [NARROW, WIDE] {
        p.half_measured(width);
        for i in 0..80 {
            assert_eq!(p.ctx.memory(|m| m.focused()), Some(line), "{width} wide, frame {i}: the line keeps the keyboard");
            let at = p.ctx.read_response(line).expect("it is drawn");
            assert!(at.enabled() && at.rect.bottom() < p.size.y, "{width} wide, frame {i}: it takes clicks where it is drawn, at {}", at.rect);
            p.frame(Vec::new());
        }
    }
}

/// What a screen reader is told of the conversation on a frame.
struct Read {
    /// The list, the messages in it in order, and the words of each with all that is in it.
    list: egui::accesskit::Node,
    messages: Vec<(egui::accesskit::NodeId, egui::accesskit::Node, String)>,
    focus: egui::accesskit::NodeId,
}

impl Page {
    fn read(&mut self, events: Vec<Event>) -> Read {
        let update = self.frame(events).platform_output.accesskit_update.expect("a reader is attached");
        let focus = update.focus;
        let all: std::collections::HashMap<_, _> = update.nodes.into_iter().collect();
        let list = all.values().find(|n| n.size_of_set().is_some() && n.role() == Role::List).expect("the list of messages").clone();
        let words = |id: egui::accesskit::NodeId| {
            let (mut said, mut left) = (String::new(), vec![id]);
            while let Some(id) = left.pop() {
                let node = &all[&id];
                left.extend(node.children().iter().rev());
                said.extend([node.label(), node.value()].into_iter().flatten().flat_map(|words| [words, "\n"]));
            }
            said
        };
        let messages = list.children().iter().map(|id| (*id, all[id].clone(), words(*id))).collect();
        Read { list, messages, focus }
    }

    /// Asks for `action` on `target`, as a screen reader does.
    fn act(&mut self, action: Action, target: egui::accesskit::NodeId) {
        let request = ActionRequest { action, target_tree: egui::accesskit::TreeId::ROOT, target_node: target, data: None };
        self.frame(vec![Event::AccessKitActionRequest(request)]);
    }

    /// Each place the keyboard goes to with `pressed`, over and over, until it leaves the messages:
    /// the message, the widget, and where that is in the window once it rests.
    /// `whole`: with all of the conversation laid out when the key is pressed.
    fn walk(&mut self, pressed: Event, whole: bool) -> Vec<(usize, egui::Id, Rect)> {
        let mut to = Vec::new();
        while to.len() < 5000 {
            if whole {
                self.app.feed_heights.forget();
            }
            self.frame(vec![pressed.clone()]);
            (0..25).for_each(|_| drop(self.frame(Vec::new())));
            let item = self.app.outline.focused.as_ref().and_then(|(_, id)| self.app.state.feed.position(id));
            let on = self.ctx.memory(|m| m.focused()).and_then(|id| Some((item?, id, self.ctx.read_response(id)?.rect)));
            // The conversation as a whole has it before its first message.
            let on = on.filter(|(_, id, _)| *id != crate::keys::feed_id());
            let Some(on) = on.filter(|(_, id, _)| to.last().is_none_or(|(_, was, _)| was != id)) else { break };
            to.push(on);
        }
        to
    }
}

/// With a screen reader attached, or any program that asks the system what the window shows, a frame
/// lays out and goes through no more than without one, however long the conversation is.
#[test]
fn a_screen_reader_lays_out_no_more() {
    for mode in [Mode::Beginner, Mode::Experienced] {
        for n in [40, 4000] {
            let mut p = Page::new(n, mode);
            for from in [n - 1, n / 2, 0] {
                p.go_to(p.message(from.min(p.app.state.feed.len() - 20)));
                p.measured();
                let without = p.did(Vec::new());
                p.ctx.enable_accesskit();
                p.frame(Vec::new());
                assert_eq!(p.did(Vec::new()), without, "{mode:?}, {n} items, from {from}: work done and items laid out");
                p.ctx.disable_accesskit();
                p.frame(Vec::new());
            }
        }
    }
}

/// A screen reader is told how many messages there are and which ones are in view, and one more past
/// each edge. Paging through the conversation with the keys tells it of every one, in order, with its
/// words, and it is on the one at the top.
#[test]
fn paging_tells_a_screen_reader_of_every_message() {
    for mode in [Mode::Beginner, Mode::Experienced] {
        let mut p = Page::new(300, mode);
        p.ctx.enable_accesskit();
        p.keyboard_in_the_conversation();
        p.frame(vec![key(egui::Key::Home)]);
        p.rest();
        let mut told = std::collections::BTreeMap::new();
        for page in 0..200 {
            let read = p.read(Vec::new());
            let count = read.list.size_of_set().unwrap();
            let nth: Vec<_> = read.messages.iter().filter_map(|(_, n, _)| n.position_in_set()).collect();
            assert!(nth.windows(2).all(|w| w[0] < w[1]) && nth.iter().all(|n| *n < count), "{mode:?}, page {page}: in order: {nth:?} of {count}");
            assert!(read.messages.len() < 40, "{mode:?}, page {page}: only what is in view, not {}", read.messages.len());
            // The next one past each edge is there.
            let view = read.list.bounds().unwrap();
            let bounds = |at: Option<&(_, egui::accesskit::Node, _)>| at.and_then(|(_, n, _)| n.bounds()).unwrap();
            let (first, last) = (bounds(read.messages.iter().find(|m| m.1.position_in_set() == nth.first().copied())), bounds(read.messages.last()));
            assert!(nth[0] == 0 || first.y0 < view.y0, "{mode:?}, page {page}: {first:?} starts over the view {view:?}");
            assert!(nth[nth.len() - 1] + 1 == count || last.y1 > view.y1, "{mode:?}, page {page}: {last:?} ends under the view {view:?}");
            if page > 0 {
                let on = read.messages.iter().find(|(id, ..)| *id == read.focus);
                assert!(on.is_some_and(|(_, n, _)| n.label().is_some()), "{mode:?}, page {page}: the reader is on a message, and hears it");
            }
            told.extend(read.messages.into_iter().filter_map(|(_, n, words)| Some((n.position_in_set()?, words))));
            if p.app.feed_anchor.ended() {
                break;
            }
            p.frame(vec![key(egui::Key::PageDown)]);
            p.rest();
        }
        assert!(p.app.feed_anchor.ended(), "{mode:?}: paging gets to the end");
        let count = p.read(Vec::new()).list.size_of_set().unwrap();
        assert!(told.keys().copied().eq(0..count), "{mode:?}: every one of {count} was told of: {:?}", told.keys());
        let mut told = told.into_values();
        for item in p.app.state.feed.iter() {
            let said = match item {
                FeedItem::User(u) => u.text(),
                FeedItem::Agent { text, .. } => text.split_once(". ").unwrap().0,
                FeedItem::Error { message, .. } => message,
                FeedItem::Ask { request, .. } => &request.title,
                _ => continue,
            };
            assert!(told.any(|words| words.contains(said)), "{mode:?}: {said:?} comes after what is before it");
        }
    }
}

/// Tab, Shift+Tab and the arrow keys walk through the conversation as they do with all of it laid
/// out: to every place they would go to, in the same order, each brought into view; and none lays out
/// more than some of it.
#[test]
fn the_keyboard_walks_through_all_of_a_long_conversation() {
    let back = Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::SHIFT };
    for mode in [Mode::Beginner, Mode::Experienced] {
        let page = || {
            let mut p = Page::new(60, mode);
            // One run of work is open.
            let run = (p.message(20)..).find(|i| matches!(p.app.state.feed[*i], FeedItem::Step { .. })).unwrap();
            let run = p.app.state.feed.id(run).unwrap();
            p.ctx.data_mut(|d| d.insert_temp(crate::project::fold_id(p.root(), &run), true));
            p.rest();
            p
        };
        let said = |i: &FeedItem| matches!(i, FeedItem::User(_) | FeedItem::Agent { .. });
        // From its first or last message.
        for (pressed, last) in [(key(egui::Key::Tab), false), (back.clone(), true)] {
            let walk = |whole: bool| {
                let mut p = page();
                p.go_to(if last { p.app.state.feed.iter().rposition(said).unwrap() } else { 0 });
                p.measured();
                (p.walk(pressed.clone(), whole), p.size.y)
            };
            let ((all, _), (to, high)) = (walk(true), walk(false));
            // A place by its message and how far across it is: its id has the project's folder in it.
            let ids = |to: &[(usize, egui::Id, Rect)]| to.iter().map(|(item, _, at)| (*item, at.left().round() as i32)).collect::<Vec<_>>();
            assert!(all.len() > 20, "{mode:?}, {pressed:?}: {} places", all.len());
            assert_eq!(ids(&to), ids(&all), "{mode:?}, {pressed:?}: the same places in the same order");
            for (i, (_, _, at)) in to.iter().enumerate() {
                assert!(at.top() > 0.0 && at.bottom() < high, "{mode:?}, {pressed:?}, place {i}: in view, not at {at}");
            }
        }
        if mode == Mode::Beginner {
            continue;
        }
        // An arrow key from a button of each message. Egui takes any one of those that are as near, so
        // it is the message gone to that is the same.
        let mut p = page();
        let mut landed = 0;
        for i in 0..p.app.state.feed.len() {
            if !said(&p.app.state.feed[i]) {
                continue;
            }
            let button = crate::message_actions::select_id(p.root(), &p.app.state.feed.id(i).unwrap());
            for pressed in [egui::Key::ArrowDown, egui::Key::ArrowUp] {
                let to = [true, false].map(|whole| {
                    p.go_to(i);
                    p.rest();
                    p.ctx.memory_mut(|m| m.request_focus(button));
                    p.rest();
                    if whole {
                        p.app.feed_heights.forget();
                    }
                    p.frame(vec![key(pressed)]);
                    p.rest();
                    p.app.outline.focused.as_ref().and_then(|(_, id)| p.app.state.feed.position(id))
                });
                assert_eq!(to[1], to[0], "{mode:?}, {pressed:?} from {i}: the same place");
                landed += usize::from(to[0].is_some_and(|to| to != i));
            }
        }
        assert!(landed > 5, "{mode:?}: an arrow key goes to other messages: {landed}");
    }
    let mut p = Page::new(1500, Mode::Experienced);
    let long = p.app.state.feed.len();
    p.go_to(p.message(700));
    p.measured();
    for pressed in [key(egui::Key::Tab), back, key(egui::Key::ArrowDown), key(egui::Key::ArrowUp), key(egui::Key::ArrowLeft)] {
        for i in 0..6 {
            let (_, laid_out) = p.did(vec![pressed.clone()]);
            assert!(laid_out * 5 < long, "{pressed:?}, frame {i}: {laid_out} of {long} items laid out");
        }
    }
}

impl Page {
    /// Whether the line of the run of work that starts at item `first` is open, for its keyboard.
    fn fold(&self, first: usize) -> egui::Id {
        crate::project::fold_id(self.root(), &self.app.state.feed.id(first).unwrap())
    }

    /// Opens or folds that run of work, gone to first as a click on its line is made in view.
    fn set_open(&mut self, first: usize, open: bool) {
        self.go_to(first);
        self.rest();
        let fold = self.fold(first);
        self.ctx.data_mut(|d| d.insert_temp(fold, open));
        self.rest();
    }
}

/// A run of work folded while the conversation gets another width has the heights of that width when
/// it is opened again: what comes after it is where a fresh layout has it, and a jump goes there.
#[test]
fn a_folded_run_of_work_is_measured_again_when_it_opens() {
    for mode in [Mode::Beginner, Mode::Experienced] {
        for width in [NARROW, WIDE] {
            let mut p = Page::new(60, mode);
            p.widen(WIDE + NARROW - width, 0);
            let first = p.message(20) + 1;
            for i in 0..80 {
                p.app.state.feed.insert(first, FeedItem::Step { step: Step::Build, text: format!("Step {i}: {}", "many words ".repeat(20)) });
            }
            let after = p.message(first);
            p.set_open(first, true);
            p.measured();
            p.set_open(first, false);
            p.widen(width, 0);
            p.measured();
            p.set_open(first, true);
            p.go_to(after);
            p.measured();
            let (tall, there) = (crate::project::conversation_height(&p.app), p.at(after).map(|r| r.top()));
            p.app.feed_heights = Default::default();
            p.go_to(p.app.state.feed.len() - 1);
            p.measured();
            p.go_to(after);
            p.measured();
            let (fresh, exact) = (crate::project::conversation_height(&p.app), p.at(after).unwrap().top());
            assert!(there.is_some_and(|y| (y - exact).abs() < 2.0), "{mode:?}, {width} wide: the message is at {there:?}, not {exact}");
            assert!((tall - fresh).abs() < 1.0, "{mode:?}, {width} wide: {tall} tall, laid out afresh {fresh}");
        }
    }
}

/// Nothing in the conversation is laid out twice in a frame, seen or not: egui says so of an id used
/// twice. Also not the run of work the conversation ends with, open, whose line keeps the keyboard.
#[test]
fn nothing_is_laid_out_twice_in_a_frame() {
    for mode in [Mode::Beginner, Mode::Experienced] {
        let mut p = Page::new(400, mode);
        let first = p.app.state.feed.len();
        for i in 0..4 {
            p.app.state.feed.push(FeedItem::Step { step: Step::Build, text: format!("Step {i}: {}", "many words ".repeat(12)) });
            // Simple mode shows only the steps.
            if mode == Mode::Experienced {
                p.app.state.feed.push(FeedItem::Work { tools: vec![("write_file".into(), Some(true))], notes: vec!["A note. ".repeat(20)] });
            }
        }
        p.set_open(first, true);
        let line = p.fold(first);
        p.ctx.memory_mut(|m| m.request_focus(line));
        p.frame(Vec::new());
        for width in [NARROW, WIDE] {
            p.size.x = width;
            let mut measured = 0;
            for i in 0..80 {
                let out = p.frame(Vec::new());
                measured += usize::from(crate::project::measuring(&p.app));
                let twice = out.shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().contains("use of") => Some(t.galley.text().to_owned()),
                    _ => None,
                });
                assert_eq!(twice, None, "{mode:?}, {width} wide, frame {i}");
                assert_eq!(p.ctx.memory(|m| m.focused()), Some(line), "{mode:?}, {width} wide, frame {i}: the line keeps the keyboard");
            }
            assert!(measured > 1, "{mode:?}: heights were measured for {measured} frames");
        }
    }
}

/// A message gone to right after a key moved the keyboard lands where it does otherwise, also one
/// taller than the view.
#[test]
fn a_jump_right_after_a_key_lands_where_it_does_without() {
    let land = |pressed: bool| {
        let mut p = Page::new(300, Mode::Beginner);
        p.size.y = 330.0;
        p.app.state.feed.insert(100, FeedItem::User(crate::state::UserItem::Text("word ".repeat(400))));
        p.rest();
        p.measured();
        if pressed {
            p.frame(vec![key(egui::Key::Tab)]);
        }
        p.go_to(100);
        p.rest();
        p.app.feed_anchor.offset()
    };
    assert_eq!(land(true), land(false));
}

/// A key that moves the keyboard while the conversation is on its way somewhere, however far it is:
/// once all rests, what has the keyboard is in view.
#[test]
fn a_key_during_a_jump_ends_with_the_keyboard_in_view() {
    let back = Event::Key { key: egui::Key::Tab, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::SHIFT };
    for (mode, pressed) in [(Mode::Beginner, key(egui::Key::Tab)), (Mode::Experienced, back)] {
        let mut p = Page::new(400, mode);
        let cases = ["a message", "a located selection", "Jump to latest", "the find bar's match"].into_iter().flat_map(|how| [0, 4, 8].map(|n| (how, n)));
        for (how, frames) in cases {
            let case = format!("{mode:?}, {how}, {frames} frames after");
            p.go_to(p.message(60));
            p.measured();
            let ctx = p.ctx.clone();
            match how {
                "a message" => p.go_to(p.message(300)),
                "a located selection" => {
                    use craft_anything_engine::workspace::{follow_ups::AddedBy, selections};
                    let messages = [p.message(200), p.message(300)].map(|i| p.app.state.feed.id(i).unwrap().number().unwrap());
                    let saved = selections::save(&p.ws, "These", &messages, AddedBy::Person).unwrap();
                    crate::selections::locate(&mut p.app, &ctx, &p.ws, saved.id);
                }
                "the find bar's match" => {
                    crate::find::open(&mut p.app, &ctx);
                    p.app.state.keys.find.as_mut().unwrap().query = "page 25 sort".into();
                    p.frame(Vec::new());
                    crate::find::step(p.app.state.keys.find.as_mut().unwrap(), true);
                    // The keyboard is in the bar otherwise.
                    let there = crate::project::item_anchor(p.root(), &p.app.state.feed.id(p.message(60)).unwrap());
                    ctx.memory_mut(|m| m.request_focus(there));
                }
                _ => drop(ctx.data_mut(|d| d.insert_temp(egui::Id::unique(("feed-jump", p.root())), true))),
            }
            (0..=frames).for_each(|_| drop(p.frame(Vec::new())));
            p.frame(vec![pressed.clone()]);
            p.rest();
            let on = ctx.memory(|m| m.focused()).unwrap_or_else(|| panic!("{case}: something has the keyboard"));
            let at = ctx.read_response(on).unwrap_or_else(|| panic!("{case}: it is drawn"));
            assert!(at.interact_rect.height() > at.rect.height().min(40.0) - 1.0, "{case}: in view, not at {}", at.rect);
            if p.app.state.keys.find.is_some() {
                crate::find::close(&mut p.app, &ctx);
            }
        }
    }
}

/// The keyboard given back to a message that went out of view meanwhile is on it, without all of the
/// conversation being laid out to find it.
#[test]
fn the_keyboard_goes_back_to_a_message_out_of_view() {
    let mut p = Page::new(1500, Mode::Beginner);
    let long = p.app.state.feed.len();
    let id = p.app.state.feed.id(p.message(300)).unwrap();
    let select = crate::message_actions::select_id(p.root(), &id);
    p.ctx.memory_mut(|m| m.request_focus(select));
    for i in 0..5 {
        let (_, laid_out) = p.did(Vec::new());
        assert!(laid_out * 5 < long, "frame {i}: {laid_out} of {long} items laid out");
        assert_eq!(p.ctx.memory(|m| m.focused()), Some(select), "frame {i}: it has the keyboard");
    }
    assert!(p.ctx.read_response(select).is_some(), "and is there");
}

/// What a screen reader asks of the list and of a message past the edge of the view is done.
#[test]
fn a_screen_reader_scrolls_the_list_and_goes_to_a_message() {
    let mut p = Page::new(900, Mode::Experienced);
    p.ctx.enable_accesskit();
    let place = |p: &mut Page, nth: usize| {
        let read = p.read(Vec::new());
        let view = read.list.bounds().unwrap();
        let (id, node, _) = read.messages.into_iter().find(|(_, n, _)| n.position_in_set() == Some(nth)).expect("it is told of");
        let at = node.bounds().unwrap();
        (at.y0 >= view.y0 && at.y0 < view.y1, id == read.focus)
    };
    for action in [Action::ScrollIntoView, Action::Focus] {
        p.go_to(p.message(400));
        p.measured();
        // The one over the view.
        let read = p.read(Vec::new());
        let (target, node, _) = read.messages.iter().find(|(_, n, _)| n.position_in_set().is_some()).unwrap();
        let nth = node.position_in_set().unwrap();
        assert!(node.supports_action(action) && !place(&mut p, nth).0, "{action:?}: out of view");
        p.act(action, *target);
        p.rest();
        assert!(place(&mut p, nth).0, "{action:?}: in view");
        if action == Action::Focus {
            assert!(p.app.outline.focused.is_some(), "the keyboard is on it");
        }
    }
    for (action, down) in [(Action::ScrollDown, true), (Action::ScrollUp, false)] {
        let list = p.frame(Vec::new()).platform_output.accesskit_update.unwrap().nodes;
        let list = list.into_iter().find(|(_, n)| n.size_of_set().is_some() && n.supports_action(action)).expect("the list scrolls").0;
        let was = p.app.feed_anchor.offset();
        p.act(action, list);
        p.rest();
        let now = p.app.feed_anchor.offset();
        assert!(if down { now > was + 100.0 } else { now < was - 100.0 }, "{action:?}: from {was} to {now}");
    }
}

/// Prints how long frames take with a short and a long conversation, case by case.
#[test]
#[ignore = "a measurement: run it alone, with --nocapture"]
fn frame_times() {
    let only = std::env::var("FRAME_TIMES").unwrap_or_default();
    println!("{:<34} {:>7} {:>10} {:>10}", "case", "items", "median ms", "worst ms");
    for (name, mode) in [("simple", Mode::Beginner), ("advanced", Mode::Experienced)] {
        for n in [50, 4500] {
            let started = Instant::now();
            let mut p = Page::new(n, mode);
            let opened = started.elapsed().as_secs_f64() * 1000.0;
            let items = p.app.state.feed.len();
            let show = |case: &str, (median, worst): (f64, f64)| {
                if case.contains(&only) {
                    println!("{:<34} {items:>7} {median:>10.2} {worst:>10.2}", format!("{name}: {case}"));
                }
            };
            show("open and settle (71 frames)", (opened, opened));
            show("steady, overview", p.time(40, |_, _| Vec::new()));
            for tab in [SideTab::Checks, SideTab::Saved, SideTab::Outline] {
                if tab == SideTab::Outline && mode == Mode::Beginner {
                    continue;
                }
                p.app.state.side_tab = tab;
                p.rest();
                show(&format!("steady, {tab:?} tab"), p.time(40, |_, _| Vec::new()));
            }
            p.app.state.side_tab = SideTab::Overview;
            p.rest();
            p.app.headless = false;
            show(
                "window focused again",
                p.time(12, |p, i| {
                    if i > 0 {
                        p.wait();
                    }
                    vec![Event::WindowFocused(false), Event::WindowFocused(true)]
                }),
            );
            p.app.headless = true;
            p.rest();
            show(
                "side panel sliding",
                p.time(40, |p, i| {
                    if i % 20 == 0 {
                        let open = i % 40 != 0;
                        crate::panes::set_open(&mut p.app, crate::panes::Pane::Side, open);
                    }
                    Vec::new()
                }),
            );
            p.rest();
            show(
                "window resized",
                p.time(20, |p, i| {
                    p.size.x = 1280.0 - 4.0 * i as f32;
                    Vec::new()
                }),
            );
            show("after the resize", p.time(20, |_, _| Vec::new()));
            p.size.x = 1280.0;
            p.rest();
            show(
                "wheel scrolling",
                p.time(30, |_, _| {
                    let delta = Vec2::new(0.0, 60.0);
                    let (unit, phase, source) = (egui::MouseWheelUnit::Point, egui::TouchPhase::Move, egui::MouseWheelSource::Unknown);
                    vec![Event::PointerMoved(IN_FEED), Event::MouseWheel { unit, delta, phase, source, modifiers: egui::Modifiers::NONE }]
                }),
            );
            p.rest();
            p.press(IN_FEED);
            p.rest();
            show("after a click in the feed", p.time(20, |_, _| Vec::new()));
            let words = p.words();
            p.press(words);
            p.frame(Vec::new());
            show("after a click on words", p.time(20, |_, _| Vec::new()));
            p.press(egui::pos2(640.0, 5.0));
            p.rest();
            let ctx = p.ctx.clone();
            crate::find::open(&mut p.app, &ctx);
            p.app.state.keys.find.as_mut().unwrap().query = "header".into();
            p.rest();
            show("find bar open", p.time(20, |_, _| Vec::new()));
            crate::find::close(&mut p.app, &ctx);
            let mut selecting = crate::selecting::Selecting::default();
            selecting.root = p.root().to_path_buf();
            selecting.ticked = p.app.state.feed.entries().filter_map(|e| e.id.number()).take(400).collect();
            p.app.selecting = Some(selecting);
            p.rest();
            show("selecting", p.time(20, |_, _| Vec::new()));
            p.app.selecting = None;
            p.rest();
            ctx.memory_mut(|m| m.request_focus(crate::project_side::tab_focus_id(SideTab::Overview)));
            p.rest();
            show("the keyboard on a side tab", p.time(10, |_, _| Vec::new()));
            ctx.memory_mut(|m| m.stop_text_input());
            if let Some(id) = ctx.memory(|m| m.focused()) {
                ctx.memory_mut(|m| m.surrender_focus(id));
            }
            p.app.state.feed.push(FeedItem::Agent { text: "Working on it.".into(), streaming: true });
            p.rest();
            let mut more = |p: &mut Page, _: usize| {
                if let Some(FeedItem::Agent { text, .. }) = p.app.state.feed.last_mut() {
                    text.push_str(" More words.");
                }
                Vec::new()
            };
            show("a reply coming in", p.time(20, &mut more));
            if mode == Mode::Experienced {
                p.app.state.side_tab = SideTab::Outline;
                p.rest();
                show("the same, Outline tab", p.time(20, &mut more));
                p.app.state.side_tab = SideTab::Overview;
            }
            // As many checks as a build of `n` items had.
            let check = |round: usize| CheckResult::new(CheckResult::BUILD, round as u32 + 1, !round.is_multiple_of(3), "It builds and starts.");
            if let Some(ws) = p.app.workspace.as_mut() {
                ws.manifest.checks = (0..n / 45).map(check).collect();
            }
            for tab in [SideTab::Overview, SideTab::Checks] {
                p.app.state.side_tab = tab;
                p.rest();
                show(&format!("{} checks, {tab:?} tab", n / 45), p.time(20, |_, _| Vec::new()));
            }
            p.app.state.side_tab = SideTab::Overview;
            p.rest();
            ctx.enable_accesskit();
            p.frame(Vec::new());
            show("a screen reader attached", p.time(10, |_, _| Vec::new()));
        }
    }
}
