//! UI smoke tests: every screen draws, the main controls work, and nothing blocks or panics.

use craft_anything_ai::{BackendConfig, BackendKind};
use craft_anything_engine::{Mode, TargetKind};
use craft_anything_ui_egui::state::{ChatItem, FirstRunStep, RailKind, Screen};
use craft_anything_ui_egui::{CraftApp, demo};
use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT as _, Queryable};
use std::time::{Duration, Instant};

fn harness(make: impl FnOnce() -> CraftApp + 'static) -> Harness<'static, CraftApp> {
    harness_sized(egui::vec2(1280.0, 820.0), make)
}

fn harness_sized(size: egui::Vec2, make: impl FnOnce() -> CraftApp + 'static) -> Harness<'static, CraftApp> {
    Harness::builder().with_size(size).with_max_steps(32).build_eframe(move |cc| {
        CraftApp::setup_context(&cc.egui_ctx);
        make()
    })
}

/// Presses `key` with the keyboard on the conversation: it pages through it.
fn page_feed(h: &mut Harness<'static, CraftApp>, key: egui::Key) {
    h.ctx.memory_mut(|m| m.request_focus(craft_anything_ui_egui::keys::feed_id()));
    h.run_steps(1);
    h.key_press(key);
    h.run_steps(40);
}

/// Pages through the conversation, from its end up, until `there`: only what is in its view and next
/// to it is in the accessibility tree.
fn page_until(h: &mut Harness<'static, CraftApp>, what: &str, there: impl Fn(&Harness<'static, CraftApp>) -> bool) {
    if there(h) {
        return;
    }
    page_feed(h, egui::Key::End);
    for _ in 0..200 {
        if there(h) {
            return;
        }
        page_feed(h, egui::Key::PageUp);
    }
    panic!("{what} is in the conversation");
}

/// [`page_until`] what is named `label` is there.
fn page_to(h: &mut Harness<'static, CraftApp>, label: &str) {
    page_until(h, label, |h| h.query_all_by_label(label).next().is_some());
}

/// Opens the open questions' line in "Needs you" by keyboard.
fn open_the_open_questions(h: &mut Harness<'static, CraftApp>) {
    h.get_by(|n| {
        n.role() == egui::accesskit::Role::DisclosureTriangle && n.label().is_some_and(|l| l.ends_with("open question") || l.ends_with("open questions"))
    })
    .focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(8);
}

/// Opens the project bar's More menu with a click.
fn open_more(h: &mut Harness<'static, CraftApp>) {
    h.get_by_role_and_label(egui::accesskit::Role::Button, "More").click();
    h.run_steps(3);
}

/// The More menu's entries, top to bottom, as screen readers find them.
fn more_entries(h: &Harness<'static, CraftApp>) -> Vec<(String, egui::Rect)> {
    let mut entries: Vec<(String, egui::Rect)> =
        h.query_all_by_role(egui::accesskit::Role::MenuItem).filter_map(|n| n.accesskit_node().label().map(|l| (l.to_string(), n.rect()))).collect();
    entries.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
    entries
}

/// The demo project with its open approval answered, its open question settled and its suggested
/// next requests put away: nothing waits for the person and "Needs you" is empty, so the plan is
/// pinned above the prompt box whole (with something waiting, it is one line in "Needs you").
fn nothing_waiting(a: &mut CraftApp) {
    for item in a.state.feed.iter_mut() {
        if let craft_anything_ui_egui::state::FeedItem::Ask { answer: answer @ None, .. } = item {
            *answer = Some("Allowed once".into());
        }
    }
    a.facts.open_questions.clear();
    if let Some(root) = a.workspace.as_ref().map(|w| w.root.clone()) {
        craft_anything_ui_egui::try_next::put_away(a, &root);
    }
}

fn painted_draft(h: &Harness<'static, CraftApp>, draft: &str) -> (egui::Rect, egui::Rect) {
    h.output()
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == draft => Some((text.galley.rect.translate(text.pos.to_vec2()), shape.clip_rect)),
            _ => None,
        })
        .expect("the draft is painted")
}

#[test]
fn make_and_ask_show_more_of_a_long_draft_in_a_taller_window() {
    let draft = ["A line of the draft."; 60].join("\n");
    for ask in [false, true] {
        let visible_height = |height| {
            let text = draft.clone();
            let mut h = harness_sized(egui::vec2(1280.0, height), move || {
                let mut app = demo::app(demo::engine(Mode::Beginner, true));
                if ask {
                    demo::fill_ask(&mut app);
                    app.state.input = text.clone();
                } else {
                    app.state.screen = Screen::Home;
                    app.state.make.request = text.clone();
                }
                app
            });
            h.run_steps(6);
            let (text, viewport) = painted_draft(&h, &draft);
            assert!(text.height() > viewport.height(), "the long draft scrolls within the editor");
            viewport.height()
        };
        let shorter = visible_height(950.0);
        let taller = visible_height(1450.0);
        assert!(taller > shorter + 100.0, "a taller window shows more of the draft: {shorter} then {taller}, Ask={ask}");
    }
}

/// Step until `done` holds (workers run on threads), or give up after a few seconds.
fn wait(h: &mut Harness<'static, CraftApp>, done: impl Fn(&CraftApp) -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(10) {
        h.step();
        if done(h.state()) {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    false
}

/// Wait until no background job is running, then draw a frame. What a job brings in (a project's
/// facts, its pinned builds) moves the page, and a click aims at where a control was in the frame
/// before: clicked while one is still running, it can land where the button no longer is.
fn settle(h: &mut Harness<'static, CraftApp>) {
    assert!(wait(h, |app| !app.busy() && app.jobs.running().next().is_none()), "the background jobs finished");
    h.run_steps(1);
}

/// Wait for the conversation read that opening or starting a project dispatches.
fn wait_for_user(h: &mut Harness<'static, CraftApp>, text: &str) -> bool {
    wait(h, |app| app.state.feed.iter().any(|item| matches!(item, craft_anything_ui_egui::state::FeedItem::User(user) if user.text() == text)))
}

/// First run goes from the welcome to the AI step, with the window controls there throughout.
#[test]
fn first_run_walks_through_four_screens() {
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, false)));
    h.run_steps(3);
    // The window controls are there from the first screen (the native frame is off; macOS draws its own).
    if !craft_anything_ui_egui::titlebar::NATIVE_FRAME {
        h.get_by_label("Close");
    }
    h.get_by_label("I'm new to this").click();
    h.run_steps(3);
    assert_eq!(h.state().state.first_run, FirstRunStep::Brain);
    assert_eq!(h.state().settings.mode, Mode::Beginner);
    h.get_by_label("No AI for now").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("No AI for now").click();
    h.run_steps(3);
    assert_eq!(h.state().state.first_run, FirstRunStep::Purpose);
    assert!(h.state().state.backend.is_none());
    // Why we ask is read on the page, not only on hover (#71).
    h.get_by_label_contains("Saying why helps you keep to it");
    h.get_by_label("I'm learning how things work").click();
    h.run_steps(2);
    h.get_by_label("Continue").click();
    h.run_steps(3);
    assert_eq!(h.state().state.first_run, FirstRunStep::Done);
    h.get_by_label("Let's go").click();
    h.run_steps(4);
    assert!(h.state().settings.first_run_done);
    assert_eq!(h.state().state.screen, Screen::Home);
    h.get_by_label("Just look inside");
}

/// R5.3: the builds' limits are asked right after Who builds, by keyboard too, are shown as
/// chosen when the step is visited again, and become the Settings defaults the app saves.
#[test]
fn first_run_limits_step_sets_the_settings_defaults() {
    use egui::accesskit::Role;
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, false)));
    h.run_steps(3);
    h.get_by_label("I'm new to this").click();
    h.run_steps(3);
    h.get_by_label("Continue").click();
    h.run_steps(3);
    assert_eq!(h.state().state.first_run, FirstRunStep::Limits);
    let before = h.state().settings.build.clone();
    assert!(before.spending_limit_usd.is_some(), "the demo's builder is billed to an API key, and new projects start with a limit");

    // Typed into the field, as a keyboard user does (Up and Down move egui's focus instead).
    h.get_by_role_and_label(Role::SpinButton, "Command time limit").focus();
    h.run_steps(2);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::A);
    h.event(egui::Event::Text("45".into()));
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    h.get_by_role_and_label(Role::CheckBox, "Stop at a limit").click();
    h.run_steps(2);
    let chosen = h.state().settings.build.command_limit_minutes;
    assert!(chosen < before.command_limit_minutes, "the command limit was lowered by keyboard");

    h.get_by_label("Continue").click();
    h.run_steps(3);
    assert_eq!(h.state().state.first_run, FirstRunStep::Purpose);
    h.get_by_label("Back").click();
    h.run_steps(3);
    assert_eq!(h.state().state.first_run, FirstRunStep::Limits);
    h.get_by_label("No limit");
    h.get_by_label("Continue").click();
    h.run_steps(3);
    h.get_by_label("Continue").click();
    h.run_steps(3);
    h.get_by_label("Let's go").click();
    assert!(wait(&mut h, |a| a
        .engine
        .try_session()
        .is_some_and(|s| s.settings.first_run_done && s.settings.build.command_limit_minutes == chosen && s.settings.build.spending_limit_usd.is_none())));
}

/// A model server on another computer can be added from the first run's AI step, without
/// leaving for Settings.
#[test]
fn first_run_ai_step_can_add_a_server_by_its_address() {
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, false)));
    h.run_steps(3);
    h.get_by_label("I'm new to this").click();
    h.run_steps(3);
    assert_eq!(h.state().state.first_run, FirstRunStep::Brain);
    // The shared form is inline, with all of its former controls still available.
    for label in ["Look again", "Service", "Server address", "AI name", "Model", "Test"] {
        h.get_by_label(label);
    }
    h.get_by_label("Custom endpoint").click();
    h.run_steps(3);
    for label in ["Service", "Server address", "Model", "Test"] {
        h.get_by_label(label);
    }
    // The demo already has an AI, so "we didn't find one" isn't said.
    assert!(h.query_by_label("We didn't find an AI on this computer yet").is_none());
}

fn found(name: &str, kind: BackendKind, needs_key: bool) -> craft_anything_ai::Detected {
    craft_anything_ai::Detected {
        suggestion: BackendConfig { name: name.into(), kind, model: "fixture".into(), base_url: None, ssh_host: None, enabled: true },
        reason: "Controlled discovery result".into(),
        needs_key,
        reason_parts: None,
    }
}

/// #186: people thought they needed an API key. When a signed-in coding agent is found beside
/// key-based providers, the first run's AI step opens on the coding agent, says many need no key
/// (not all: Aider and Codex can run on one), and asks for no key until the person opens the providers' tab themselves.
#[test]
fn first_run_offers_a_found_coding_agent_first_and_says_it_needs_no_key() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, false));
        a.backends.clear();
        a.state.backend = None;
        a.detecting = false;
        a.detected = Some(vec![found("Fixture key provider", BackendKind::Anthropic, true), found("Fixture agent", BackendKind::AgentCli, false)]);
        a.state.first_run = FirstRunStep::Brain;
        a
    });
    h.run_steps(3);
    assert_eq!(h.state().state.detect_tab, None, "nothing was clicked: the automatic choice is under test");
    h.get_by_label("Fixture agent");
    h.get_by_label("Coding agents (1)");
    h.get_by_label("Many sign in with your own subscription, so no key is needed.");
    assert!(h.query_by_label("Fixture key provider").is_none(), "the key-based provider waits on its own tab");
    assert!(h.query_by_label("Paste your API key (kept in your system keychain)").is_none(), "no key is asked for up front");
    // The other tab is one click away, and says what it costs.
    h.get_by_label("Providers (1)").click();
    h.run_steps(3);
    h.get_by_label("Fixture key provider");
    h.get_by_label_contains("billed per use");
}

/// #186: with nothing found, the first run says a coding agent works without a key before it
/// mentions keys at all.
#[test]
fn first_run_with_nothing_found_explains_the_no_key_path() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, false));
        a.backends.clear();
        a.state.backend = None;
        a.detecting = false;
        a.detected = Some(Vec::new());
        a.state.first_run = FirstRunStep::Brain;
        a
    });
    h.run_steps(3);
    h.get_by_label("We didn't find an AI on this computer yet");
    h.get_by_label_contains("then press Look again. Many sign in with your own subscription, so no API key is needed.");
    h.get_by_label_contains("Nothing can build yet: install a coding agent such as Claude Code, Codex or Gemini CLI");
}

/// #186: Settings → AI opens what it found on the coding agents, with the same no-key line.
#[test]
fn settings_ai_opens_on_found_coding_agents_with_the_no_key_line() {
    let mut h = harness_sized(egui::vec2(1280.0, 1000.0), || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.backends.clear();
        a.detecting = false;
        a.detected = Some(vec![found("Fixture key provider", BackendKind::Openai, true), found("Fixture agent", BackendKind::AgentCli, false)]);
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a
    });
    h.run_steps(4);
    h.get_by_label("Fixture agent");
    h.get_by_label("Many sign in with your own subscription, so no key is needed.");
    assert!(h.query_by_label("Fixture key provider").is_none());
}

/// A page that scrolls tells a screen reader which scroll bar is whose: Settings, at the smallest
/// window, has a scroll bar named for it.
#[test]
fn a_scrolling_page_has_a_named_scroll_bar() {
    let mut h = harness_sized(egui::vec2(760.0, 520.0), || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a
    });
    h.run_steps(4);
    h.get_by_role_and_label(egui::accesskit::Role::ScrollBar, "Settings");
}

/// The right edge of what's shown beside the scroll bar named `name` (the nodes left of it, level
/// with it, that don't hold it), and the bar's rect at its widest.
fn content_beside_scroll_bar(h: &Harness<'static, CraftApp>, name: &str, reach: f32) -> (f32, egui::Rect) {
    use egui::accesskit::Role;
    let bar = h.get_by_role_and_label(Role::ScrollBar, name).rect();
    let right = h
        .query_all(egui_kittest::kittest::By::new())
        .filter(|n| !matches!(n.accesskit_node().role(), Role::ScrollBar | Role::Window))
        .filter_map(|n| n.accesskit_node().bounding_box())
        .map(|b| egui::Rect::from_min_max(egui::pos2(b.x0 as f32, b.y0 as f32), egui::pos2(b.x1 as f32, b.y1 as f32)))
        .filter(|r| !r.contains_rect(bar) && r.left() < bar.left() && r.left() > bar.left() - reach && r.top() < bar.bottom() && r.bottom() > bar.top())
        .map(|r| r.right())
        .fold(f32::MIN, f32::max);
    (right, bar)
}

/// A scroll bar keeps clear of what scrolls: even at its widest, under the pointer, a clear gap
/// (more than a hairline: at least the theme's small step) parts it from the Settings page's
/// controls. The side panel's bar sits by the pane's edge, with its padding between the bar and
/// the cards: more than the theme's least gap, and the bar nearer the edge than the cards.
#[test]
fn a_scroll_bar_keeps_a_gap_from_the_content_beside_it() {
    use craft_anything_ui_egui::theme::{SCROLL_GAP, space::XS as CLEAR};
    let mut h = harness_sized(egui::vec2(1280.0, 560.0), || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        a
    });
    h.run_steps(8);
    let (right, bar) = content_beside_scroll_bar(&h, "Side panel", 600.0);
    assert!(right > f32::MIN, "side panel: nothing found beside its scroll bar");
    let (gap, edge) = (bar.left() - right, h.ctx.content_rect().right() - bar.right());
    assert!(gap > SCROLL_GAP, "side panel: the cards end at {right}, only {gap} from the scroll bar {bar:?}");
    assert!((0.0..gap).contains(&edge), "side panel: the bar {bar:?} is {edge} from the pane's edge and {gap} from the cards");
    let mut h = harness_sized(egui::vec2(760.0, 520.0), || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a
    });
    h.run_steps(8);
    let (right, bar) = content_beside_scroll_bar(&h, "Settings", 600.0);
    assert!(right > f32::MIN, "Settings: nothing found beside its scroll bar");
    assert!(bar.left() - right >= CLEAR - 0.5, "Settings: content ends at {right}, {} from its scroll bar {bar:?}", bar.left() - right);
}

/// A message (such as a server that couldn't be reached) shows on the first run too.
#[test]
fn first_run_shows_messages() {
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, false)));
    h.run_steps(3);
    h.state_mut().toast("Couldn't reach the server", true);
    h.run_steps(3);
    let _ = h.get_by_label("Couldn't reach the server");
}

/// #231: at the smallest window the app allows, Purpose's footer navigation is already in
/// view, without scrolling the step, and Continue still advances the guide.
#[test]
fn first_run_continue_is_reachable_at_the_smallest_window() {
    let (w, hgt) = (760.0, 520.0);
    let mut h = harness_sized(egui::vec2(w, hgt), || demo::app(demo::engine(Mode::Beginner, false)));
    h.state_mut().state.first_run = FirstRunStep::Purpose;
    h.run_steps(3);
    let viewport = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(w, hgt));
    let back = h.get_by_label("Back").rect();
    let next = h.get_by_label("Continue").rect();
    assert!(viewport.contains_rect(back), "Back is clipped by the viewport: {back:?}");
    assert!(viewport.contains_rect(next), "Continue is clipped by the viewport: {next:?}");
    assert!(back.right() < next.left(), "Back and Continue overlap");
    h.get_by_label("Continue").click();
    h.run_steps(3);
    assert_eq!(h.state().state.first_run, FirstRunStep::Done);
}

#[test]
fn simple_title_bar_keeps_only_the_essentials() {
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(3);
    // The title bar has no mode switch in Simple mode: the only one is on Make, beside the ways in.
    let door = h.get_by_label("Make my own version").rect().center().y;
    for n in h.query_all_by_label("Advanced") {
        assert!((n.rect().center().y - door).abs() < 4.0, "the mode switch lives in Settings and on Make in Simple mode");
    }
    h.get_by_label("Settings");
    // The title bar's Clean room switch stays (Make's tiles have one too, further down).
    assert!(h.query_all_by_label("Clean room").any(|n| n.rect().bottom() < door), "the Clean room switch is in the title bar");
}

/// The app at the smallest window it allows (760 x 520) at `zoom`, in `mode`, settled on its
/// first screen: Make in Simple mode, the workbench in Advanced mode, with the sample target open.
fn smallest(mode: Mode, zoom: f32) -> Harness<'static, CraftApp> {
    let mut h = harness_sized(egui::vec2(760.0, 520.0), move || demo::app(demo::engine(mode, true)));
    h.ctx.set_zoom_factor(zoom);
    h.run_steps(6);
    let view = h.ctx.content_rect();
    assert!((view.width() - 760.0 / zoom).abs() < 1.0, "the window is {view:?} at {zoom}x");
    h
}

/// The title bar's controls and the words it shows: (name, role, rect), whole rects.
fn title_bar_parts(h: &Harness<'static, CraftApp>) -> Vec<(String, egui::accesskit::Role, egui::Rect)> {
    use egui::accesskit::Role;
    let bar = craft_anything_ui_egui::titlebar::HEIGHT;
    // A label's words are its value; a control's, its name.
    let name = |n: &egui_kittest::Node<'_>| n.accesskit_node().label().or_else(|| n.accesskit_node().value()).unwrap_or_default().to_string();
    h.query_all_by(|n| matches!(n.role(), Role::Button | Role::CheckBox | Role::ComboBox | Role::Label))
        .filter(|n| n.rect().center().y < bar && n.rect().width() > 0.5 && !name(n).is_empty())
        .map(|n| (name(&n), n.accesskit_node().role(), n.rect()))
        .collect()
}

/// Whether two rects share more than an edge.
fn overlap(a: egui::Rect, b: egui::Rect) -> bool {
    let i = a.intersect(b);
    i.width() > 0.5 && i.height() > 0.5
}

/// At the smallest window, at 100%, 150% and 200%, in Simple and Advanced mode, nothing in the
/// title bar is drawn over anything else or past the window, and the Clean room switch is there
/// and still switches.
#[test]
fn the_title_bar_fits_the_smallest_window_at_every_zoom() {
    use egui::accesskit::Role;
    for mode in [Mode::Beginner, Mode::Experienced] {
        for zoom in [1.0, 1.5, 2.0] {
            let mut h = smallest(mode, zoom);
            let case = format!("{mode:?} at {zoom}x");
            let view = h.ctx.content_rect();
            let parts = title_bar_parts(&h);
            assert!(parts.len() >= 5, "the bar's parts were found: {parts:?}, {case}");
            for (i, (name, _, rect)) in parts.iter().enumerate() {
                assert!(view.contains_rect(*rect), "{name} at {rect:?} is outside {view:?}, {case}");
                for (other, _, r) in &parts[i + 1..] {
                    assert!(!overlap(*rect, *r), "{name} {rect:?} is drawn over {other} {r:?}, {case}");
                }
            }
            // The Clean room switch, a safety control, keeps its switch: its state is said and a
            // click changes it.
            let switch = parts.iter().find(|(n, role, _)| n == "Clean room" && *role == Role::CheckBox).map(|p| p.2);
            let switch = switch.unwrap_or_else(|| panic!("the Clean room switch is in the bar, {case}"));
            assert!(switch.width() >= 24.0 && switch.height() >= 24.0, "a target of at least 24 points: {switch:?}, {case}");
            let before = h.state().settings.deep_mode;
            h.get_by_role_and_label(Role::CheckBox, "Clean room").click();
            h.run_steps(2);
            assert_ne!(h.state().settings.deep_mode, before, "the switch still switches, {case}");
        }
    }
}

/// The title bar's More menu, by click.
fn open_title_more(h: &mut Harness<'static, CraftApp>) {
    let bar = craft_anything_ui_egui::titlebar::HEIGHT;
    h.query_all_by_role_and_label(egui::accesskit::Role::Button, "More").find(|n| n.rect().center().y < bar).expect("the bar has a More button").click();
    h.run_steps(3);
    assert!(egui::Popup::is_id_open(&h.ctx, egui::Id::unique(craft_anything_ui_egui::titlebar::MORE_MENU)), "the More menu opened");
}

/// What doesn't fit the smallest window at 200% in Advanced mode is in the title bar's More menu,
/// and works there: the AI, the mode and Settings. The keyboard opens the menu and lands in it, and
/// Esc closes only the menu.
#[test]
fn what_the_title_bar_has_no_room_for_works_from_its_more_menu() {
    use egui::accesskit::Role;
    let mut h = smallest(Mode::Experienced, 2.0);
    let bar = craft_anything_ui_egui::titlebar::HEIGHT;
    let in_bar = |h: &Harness<'static, CraftApp>, label: &str| h.query_all_by_label(label).any(|n| n.rect().center().y < bar);
    assert!(!in_bar(&h, "Settings") && !in_bar(&h, "Advanced"), "Settings and the mode switch gave way");
    let more = h.query_all_by_role_and_label(Role::Button, "More").find(|n| n.rect().center().y < bar).expect("a More button").rect();
    assert!(more.width() >= 24.0 && more.height() >= 24.0, "More is a 24-point target: {more:?}");

    // The AI.
    open_title_more(&mut h);
    h.get_by_label("No AI (built-in engines only)").click();
    h.run_steps(3);
    assert!(h.state().state.backend.is_none(), "the AI was chosen from More");
    // Settings.
    open_title_more(&mut h);
    // The menu is taller than the window at 200%: it scrolls to its end.
    h.get_by_role_and_label(Role::MenuItem, "Settings").scroll_to_me();
    h.run_steps(3);
    h.get_by_role_and_label(Role::MenuItem, "Settings").click();
    h.run_steps(3);
    assert!(h.state().state.settings_open, "Settings opened from More");
    h.state_mut().state.settings_open = false;
    h.run_steps(2);

    // By keyboard, on a project's page, where Esc would otherwise go Home: Enter opens it with the
    // keyboard on its first entry; Esc closes the menu and nothing else, and gives the keyboard
    // back to More.
    let d = tempfile::tempdir().unwrap();
    let ws = craft_anything_engine::workspace::Workspace::create(d.path(), "Notes", "A notes app", craft_anything_engine::workspace::TargetRef::None).unwrap();
    h.state_mut().workspace = Some(ws);
    h.state_mut().state.screen = Screen::Project;
    h.run_steps(4);
    // What opening it reads in the background has arrived, so nothing takes the keyboard later.
    settle(&mut h);
    h.run_steps(2);
    let screen = h.state().state.screen;
    h.query_all_by_role_and_label(Role::Button, "More").find(|n| n.rect().center().y < bar).expect("More on a project's page").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let menu = egui::Id::unique(craft_anything_ui_egui::titlebar::MORE_MENU);
    assert!(egui::Popup::is_id_open(&h.ctx, menu), "Enter opened the menu");
    let focused = h.query_all_by(|n| n.is_focused()).map(|n| n.rect()).next().expect("something has the keyboard");
    // In view too: the menu was scrolled to Settings when it was last open.
    assert!(focused.center().y > bar && h.ctx.content_rect().contains_rect(focused), "the keyboard is in the menu, under the bar and in view: {focused:?}");
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(!egui::Popup::is_id_open(&h.ctx, menu), "Esc closed the menu");
    assert_eq!(h.state().state.screen, screen, "and nothing else");
    assert!(h.query_all_by(|n| n.is_focused()).any(|n| n.accesskit_node().label().as_deref() == Some("More")), "the keyboard is back on More");

    // The mode, last: Simple from More.
    open_title_more(&mut h);
    h.query_all_by_label("Simple")
        .filter(|n| n.rect().top() >= bar)
        .min_by(|a, b| a.rect().top().total_cmp(&b.rect().top()))
        .expect("Simple is in the menu")
        .click();
    h.run_steps(3);
    assert_eq!(h.state().settings.mode, Mode::Beginner, "the mode was switched from More");
}

/// At an ordinary size nothing gives way: the app's name, the AI picker with its words, the mode
/// switch with its words and the Clean room switch with its word, and no More.
#[test]
fn an_ordinary_window_shows_the_whole_title_bar() {
    use egui::accesskit::Role;
    let mut h = harness(|| demo::app(demo::engine(Mode::Experienced, true)));
    h.run_steps(4);
    let parts = title_bar_parts(&h);
    let find = |name: &str, role: Role| parts.iter().find(|(n, r, _)| n == name && *r == role).map(|p| p.2);
    assert!(find("Craft Anything", Role::Label).is_some(), "the app's name: {parts:?}");
    assert!(find("More", Role::Button).is_none(), "no More: {parts:?}");
    let ai = find("AI", Role::ComboBox).expect("the AI picker");
    let clean = find("Clean room", Role::CheckBox).expect("the Clean room switch");
    let control = find("Settings", Role::Button).expect("Settings").height();
    assert!(ai.width() > 3.0 * control, "the AI picker shows its words: {ai:?}");
    assert!(clean.width() > 2.5 * control, "the Clean room switch shows its word: {clean:?}");
    // The mode switch's segments are as wide as their words, wider than an icon's.
    for label in ["Simple", "Advanced"] {
        let seg = find(label, Role::Button).unwrap_or_else(|| panic!("{label} in the bar: {parts:?}"));
        assert!(seg.width() > control * 1.5, "{label} shows its word: {seg:?}");
    }
}

/// Make's controls and words, all of them, with their rects: whatever is in the page's column.
fn make_controls(h: &Harness<'static, CraftApp>) -> Vec<(String, egui::Rect)> {
    use egui::accesskit::Role;
    let bar = craft_anything_ui_egui::titlebar::HEIGHT;
    h.query_all_by(|n| {
        matches!(
            n.role(),
            Role::Button | Role::CheckBox | Role::ComboBox | Role::RadioButton | Role::TextInput | Role::MultilineTextInput | Role::Link | Role::Label
        )
    })
    .filter(|n| n.rect().top() >= bar)
    .map(|n| (n.accesskit_node().label().or_else(|| n.accesskit_node().value()).unwrap_or_default().to_string(), n.rect()))
    .collect()
}

/// At the smallest window at 100% and 200%, in each of Make's ways in (and a game to make, with
/// its engines to choose from), every control and line of words on the page is across the window,
/// whole (the page scrolls only up and down), and Start can be scrolled into view.
#[test]
fn make_fits_across_the_smallest_window_in_each_way_in() {
    use craft_anything_engine::workspace::TargetRef;
    let game = tempfile::tempdir().unwrap();
    // 0 makes your own version (of a website), 1 works on your project, 2 just looks inside, and
    // 3 makes your own version of a game.
    for zoom in [1.0, 2.0] {
        for (way, mode) in [(0, Mode::Beginner), (1, Mode::Beginner), (2, Mode::Beginner), (3, Mode::Beginner), (0, Mode::Experienced)] {
            let mut h = smallest(mode, zoom);
            {
                let a = h.state_mut();
                a.state.screen = Screen::Home;
                a.state.make.request = "A notes app".into();
                a.state.make.mine = way == 1;
                a.state.make.look = way == 2;
                // A website being typed, not a whole address yet: the address field and what is
                // wrong with it show too.
                a.state.make.editing_url = way == 0;
                if way == 0 {
                    a.state.make.url = "example".into();
                }
                if way == 3 {
                    a.state.make.target = TargetRef::Local { path: game.path().to_path_buf() };
                    a.state.make.game = true;
                }
            }
            h.run_steps(4);
            let case = format!("way in {way}, {mode:?} at {zoom}x");
            let view = h.ctx.content_rect();
            let controls = make_controls(&h);
            assert!(controls.iter().any(|(n, _)| n == "Just look inside"), "Make is shown: {controls:?}, {case}");
            for (name, rect) in &controls {
                assert!(rect.left() >= view.left() - 0.5 && rect.right() <= view.right() + 0.5, "{name} at {rect:?} runs past {view:?}, {case}");
            }
            if way == 2 {
                continue;
            }
            h.get_by_label("Start").scroll_to_me();
            h.run_steps(3);
            let start = h.get_by_label("Start").rect();
            assert!(view.contains_rect(start), "Start at {start:?} is out of {view:?} after scrolling to it, {case}");
        }
    }
}

/// The widest dialogs, at the smallest window at 200%: the dialog's viewport is inside the window
/// and every line of words and control in it is across the viewport, whole.
#[test]
fn the_widest_dialogs_fit_the_smallest_window_at_200_percent() {
    use craft_anything_ui_egui::state::Modal;
    for modal in [Modal::Ghidra, Modal::Assets, Modal::GamePermission, Modal::Shortcuts] {
        let mut h = smallest(Mode::Beginner, 2.0);
        // The page behind the dialog has its own controls; the dialog's are the ones it adds.
        let page = make_controls(&h);
        h.state_mut().state.modal = Some(modal.clone());
        h.run_steps(4);
        let view = h.ctx.content_rect();
        let clip = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("craft-modal-clip"))).expect("the dialog viewport was recorded");
        assert!(view.contains_rect(clip), "{modal:?}'s viewport {clip:?} runs past the window {view:?}");
        let inside = make_controls(&h).into_iter().filter(|c| !page.contains(c) && clip.x_range().contains(c.1.left() + 1.0)).collect::<Vec<_>>();
        assert!(!inside.is_empty(), "{modal:?} shows something");
        for (name, rect) in inside {
            assert!(rect.left() >= clip.left() - 0.5 && rect.right() <= clip.right() + 0.5, "{name} at {rect:?} runs past {modal:?}'s viewport {clip:?}");
        }
    }
}

/// The smallest window at 200% is too narrow for the workbench's panes side by side (its right
/// pane ran past the window): they are shown one at a time. Each pane's switch is inside the
/// window, named, says whether it is the one shown, and shows its pane, by pointer and by
/// keyboard; what the pane shows is inside the window too. Every icon on the rail, the palette's
/// and the projects' at its foot included, can be scrolled into the window; the palette's opens
/// the palette and leaves it open, by pointer and by keyboard; and a list's icon shows its list.
#[test]
fn the_workbench_shows_its_panes_one_at_a_time_in_the_smallest_window_at_200_percent() {
    use craft_anything_ui_egui::state::WorkbenchPane;
    use egui::accesskit::Role;
    let mut h = smallest(Mode::Experienced, 2.0);
    let view = h.ctx.content_rect();
    let bar = craft_anything_ui_egui::titlebar::HEIGHT;
    // What a pane shows, by a part only it has.
    let anchor = |pane: WorkbenchPane| match pane {
        WorkbenchPane::List => (Role::TextInput, None),
        WorkbenchPane::View => (Role::Button, Some("Pseudo-C")),
        WorkbenchPane::Details => (Role::Button, Some("Inspector")),
        WorkbenchPane::Console => (Role::Button, Some("Agent")),
    };
    for (i, pane) in WorkbenchPane::ALL.into_iter().enumerate() {
        let switch = h.get_by_role_and_label(Role::Button, pane.title()).rect();
        assert!(view.contains_rect(switch) && switch.top() >= bar, "{pane:?}'s switch at {switch:?} is inside {view:?}, under the title bar");
        // Every other one by pointer, the rest by keyboard.
        if i % 2 == 0 {
            h.get_by_role_and_label(Role::Button, pane.title()).click();
        } else {
            h.get_by_role_and_label(Role::Button, pane.title()).focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
        }
        h.run_steps(4);
        assert_eq!(h.state().state.workbench_pane, pane, "its switch shows {pane:?}");
        for other in WorkbenchPane::ALL {
            let said = h.get_by_role_and_label(Role::Button, other.title()).accesskit_node().toggled();
            let want = if other == pane { egui::accesskit::Toggled::True } else { egui::accesskit::Toggled::False };
            assert_eq!(said, Some(want), "{other:?}'s switch says whether it is the one shown, with {pane:?} shown");
        }
        let (role, label) = anchor(pane);
        let part = h
            .query_all_by(|n| n.role() == role && label.is_none_or(|l| n.label().as_deref() == Some(l)))
            .map(|n| n.rect())
            .find(|r| r.top() > switch.bottom())
            .unwrap_or_else(|| panic!("{pane:?} shows its {role:?} {label:?}"));
        assert!(view.contains_rect(part), "{pane:?}'s {label:?} at {part:?} is inside {view:?}");
    }
    // The rail's icons are taller than the window: each scrolls into it.
    let mut icons: Vec<String> = RailKind::ALL.iter().map(|k| k.title().to_string()).collect();
    icons.extend(["Projects and builds".to_string(), "Command palette".to_string()]);
    for label in &icons {
        h.get_by_role_and_label(Role::Button, label).scroll_to_me();
        h.run_steps(3);
        let rect = h.get_by_role_and_label(Role::Button, label).rect();
        assert!(view.contains_rect(rect) && rect.top() >= bar, "the rail's {label} at {rect:?} scrolls into {view:?}");
    }
    // The palette's icon opens the palette, which stays open, by pointer and by keyboard: the click
    // that opened it is not one outside it, nor the Enter a pick of its first row (#3288).
    let palette = "Command palette";
    for by_keys in [false, true] {
        let how = if by_keys { "Enter" } else { "a click" };
        h.get_by_role_and_label(Role::Button, palette).scroll_to_me();
        h.run_steps(3);
        if by_keys {
            h.get_by_role_and_label(Role::Button, palette).focus();
            h.run_steps(2);
            h.key_press(egui::Key::Enter);
        } else {
            h.get_by_role_and_label(Role::Button, palette).click();
        }
        h.run_steps(4);
        assert!(h.state().state.palette.open, "{how} on the palette's icon left the palette open");
        assert!(h.state().state.modal.is_none(), "{how} on the palette's icon ran none of its commands: {:?}", h.state().state.modal);
        h.key_press(egui::Key::Escape);
        h.run_steps(3);
        assert!(!h.state().state.palette.open, "Esc closes it again");
    }
    // A list's icon, by pointer, shows the list.
    h.get_by_role_and_label(Role::Button, "Details").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, RailKind::Strings.title()).scroll_to_me();
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, RailKind::Strings.title()).click();
    h.run_steps(3);
    assert_eq!(h.state().state.rail, RailKind::Strings, "the icon chose its list");
    assert_eq!(h.state().state.workbench_pane, WorkbenchPane::List, "and showed it");
}

/// In the smallest window at 100% the workbench's panes are side by side, and the centre between
/// them keeps a readable width: the list and the side panel at their usual widths squeezed it to a
/// sliver. In the side panel, narrower for it, an evidence row's operation never runs into how
/// sure it is.
#[test]
fn the_workbench_centre_keeps_its_room_in_the_smallest_window() {
    use egui::accesskit::Role;
    let mut h = harness_sized(egui::vec2(760.0, 520.0), || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_workbench(&mut a);
        a.state.right = craft_anything_ui_egui::state::RightTab::Evidence;
        a
    });
    h.run_steps(4);
    let view = h.ctx.content_rect();
    assert!(h.query_by_role_and_label(Role::Button, "List").is_none(), "side by side, no switch between the panes");
    let list = h.get_by_role_and_label(Role::Splitter, "Resize the list").rect().center().x;
    let side = h.get_by_role_and_label(Role::Splitter, "Resize the side panel").rect().center().x;
    assert!(side < view.right(), "the side panel starts inside the window, at {side}");
    assert!(side - list >= view.width() / 4.0, "the centre between the list ({list}) and the side panel ({side}) keeps a quarter of {view:?}");
    let words: Vec<(String, egui::Rect)> = h
        .query_all_by(|n| n.role() == Role::Label)
        .map(|n| (n.accesskit_node().value().unwrap_or_default().to_string(), n.rect()))
        .filter(|(_, r)| r.left() > side)
        .collect();
    assert!(words.iter().any(|(w, _)| w == "Worked it out"), "the ledger's rows are shown: {words:?}");
    for (i, (a, ra)) in words.iter().enumerate() {
        for (b, rb) in &words[i + 1..] {
            assert!(!overlap(*ra, *rb), "{a} {ra:?} is drawn over {b} {rb:?} in the side panel");
        }
    }
}

/// The console under the workbench's centre keeps to its own width, at the usual size and in the
/// smallest window: the button that hides it is beside its tabs, never over one, and its dividing
/// line, which people drag, ends where the side panel starts.
#[test]
fn the_workbench_console_keeps_to_its_own_width() {
    use egui::accesskit::Role;
    for size in [egui::vec2(1280.0, 820.0), egui::vec2(760.0, 520.0)] {
        let mut h = harness_sized(size, || {
            let mut a = demo::app(demo::engine(Mode::Experienced, true));
            demo::fill_workbench(&mut a);
            a
        });
        h.run_steps(4);
        let side = h.get_by_role_and_label(Role::Splitter, "Resize the side panel").rect();
        let line = h.get_by_role_and_label(Role::Splitter, "Resize the console").rect();
        assert!(line.right() <= side.right(), "the console's line {line:?} ends at the side panel {side:?}, {size:?}");
        let hide = h.get_by_role_and_label(Role::Button, "Hide the console").rect();
        assert!(hide.right() <= side.center().x, "the hide button {hide:?} is in the console, {size:?}");
        for tab in ["Agent", "Jobs", "Log"] {
            let r = h.get_by_role_and_label(Role::Button, tab).rect();
            assert!(!overlap(r, hide), "{tab} {r:?} is clear of the hide button {hide:?}, {size:?}");
        }
    }
}

/// In the palette no row's title is drawn over its keys or its tag: at 100% and at 200% in the
/// smallest window, for every command (the longest, and those with two-step keys, included) and
/// tool. A title cut short keeps its whole words as its name and says them in its tooltip; the keys
/// stay whole, inside the row.
#[test]
fn a_palette_rows_title_never_runs_into_its_keys() {
    use craft_anything_ui_egui::commands::COMMANDS;
    let longest = COMMANDS.iter().filter(|c| c.palette && !c.keys.is_empty()).max_by_key(|c| c.label.len()).expect("a command with keys").label;
    for (size, zoom) in [(egui::vec2(1280.0, 820.0), 1.0), (egui::vec2(760.0, 520.0), 2.0)] {
        let mut h = harness_sized(size, || demo::app(demo::engine(Mode::Experienced, true)));
        h.ctx.set_zoom_factor(zoom);
        h.run_steps(3);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(3);
        let view = h.ctx.content_rect();
        let rows = craft_anything_ui_egui::palette::rows(&h.ctx);
        let case = format!("{size:?} at {zoom}x");
        assert!(rows.iter().any(|r| r.name == longest && r.keys.is_some()), "{longest} is listed with its keys, {case}");
        assert!(rows.iter().any(|r| r.keys.is_none()), "a tool with no keys is listed, {case}");
        for row in &rows {
            assert!(!overlap(row.title, row.tag), "{}'s title {:?} is over its tag {:?}, {case}", row.name, row.title, row.tag);
            if let Some(keys) = row.keys {
                assert!(!overlap(row.title, keys), "{}'s title {:?} runs into its keys {keys:?}, {case}", row.name, row.title);
                assert!(!overlap(keys, row.tag) && keys.left() > row.title.left(), "{}'s keys {keys:?} are whole, before its tag, {case}", row.name);
            }
            assert!(row.tag.right() <= view.right(), "{}'s tag {:?} is inside {view:?}, {case}", row.name, row.tag);
        }
        if zoom > 1.0 {
            // At 200% the longest titles are cut short; such a row is still found by its whole words.
            let cut = rows.iter().find(|r| r.cut && r.keys.is_some()).unwrap_or_else(|| panic!("a title with keys is cut short, {case}"));
            assert!(h.query_by_label(&cut.name).is_some(), "{}, cut short, keeps its whole words as its name, {case}", cut.name);
        }
        // The palette ends inside the window: its list is no taller than the window leaves it.
        let hint = h.get_by_label("↑↓ to move · Enter to run · Esc to close").rect();
        assert!(view.contains_rect(hint), "the palette's hint at {hint:?} is inside {view:?}, {case}");
    }
}

/// "Extracted by" on Make: an original game in Deep mode offers the app's extractor there, among
/// the AIs reached over their API that can start (a local server needs no key; a hosted AI without
/// its key isn't offered), and picking one sets the same role as Settings → AI.
#[test]
fn make_offers_the_ai_that_takes_a_games_files_out_in_deep_mode() {
    use craft_anything_ai::{BackendConfig, BackendKind, Role};
    use craft_anything_engine::workspace::TargetRef;
    let d = tempfile::tempdir().unwrap();
    let game = d.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    let app = move |deep: bool| {
        let game = game.clone();
        move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            let local = BackendConfig {
                name: "Local model".into(),
                kind: BackendKind::OpenaiCompatible,
                model: "qwen".into(),
                base_url: Some("http://localhost:11434/v1".into()),
                ssh_host: None,
                enabled: true,
            };
            a.hub.add_backend(local, None).unwrap();
            // A hosted AI added without a key (it may still find one in the environment).
            let hosted = BackendConfig {
                name: "Hosted".into(),
                kind: BackendKind::Anthropic,
                model: "claude-opus-5-5".into(),
                base_url: None,
                ssh_host: None,
                enabled: true,
            };
            a.hub.add_backend(hosted, None).unwrap();
            a.settings.deep_mode = deep;
            a.state.make.target = TargetRef::Local { path: game };
            a.state.make.game = true;
            a.state.make.request = "Recreate this game".into();
            a
        }
    };
    // Clean room never takes anything out of the original: no such choice.
    let mut h = harness_sized(egui::vec2(1280.0, 1300.0), app(false));
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Local model")));
    h.run_steps(3);
    assert!(h.query_by_label("Extracted by").is_none(), "Clean room: nothing is taken out");

    let mut h = harness_sized(egui::vec2(1280.0, 1300.0), app(true));
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Local model")));
    // Which AIs lack a key is read with the backends, the same way `has_key` decides it.
    let missing = !h.state().hub.has_key("Hosted");
    assert_eq!(h.state().missing_key.contains("Hosted"), missing, "read with the backends");
    // Whatever this machine's environment holds: an AI without its key isn't offered.
    h.state_mut().missing_key.insert("Hosted".into());
    h.run_steps(3);
    h.get_by_label("After the study, this AI takes the game's own files out for the builder. For everything you make, like Extracts in Settings → AI.");
    // The label and the drop-down share the name, as "Built by" does: the drop-down is the second.
    h.get_all_by_label("Extracted by").last().unwrap().click();
    h.run_steps(2);
    assert!(h.query_by_label("Hosted").is_none(), "a hosted AI without its key can't start the extraction");
    h.get_by_label("Local model").click();
    assert!(wait(&mut h, |a| a.extractor.as_deref() == Some("Local model")), "the app's extractor is set");
    assert_eq!(h.state().hub.chosen(Role::Extractor).as_deref(), Some("Local model"), "the same role as Settings → AI");

    // Nothing qualifies any more (the chosen one now lacks a key too): the row stays while one is
    // chosen, so it can still be cleared from here. (An AI turned off is no longer chosen at all:
    // `chosen` skips it, so there's nothing to clear.)
    h.state_mut().missing_key.insert("Local model".into());
    h.run_steps(3);
    h.get_all_by_label("Extracted by").last().unwrap().click();
    h.run_steps(2);
    assert!(h.query_all_by_label("Local model").count() <= 1, "not offered again, only shown as the current choice");
    h.get_by_label("No separate AI").click();
    assert!(wait(&mut h, |a| a.extractor.is_none()), "cleared");
    assert_eq!(h.state().hub.chosen(Role::Extractor), None, "the role is cleared too");
}

#[test]
fn a_game_is_built_with_its_engine_and_a_missing_engine_is_got_first() {
    use craft_anything_engine::workspace::TargetRef;
    use craft_anything_engines::game::{Builder, Found, Installed, Inventory, Made};
    use craft_anything_ui_egui::state::Modal;
    let d = tempfile::tempdir().unwrap();
    let game = d.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    // Tall enough to show Start below the Clean room / Deep, engine and asset choices.
    let mut h = harness_sized(egui::vec2(1280.0, 1120.0), move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_projects(&mut a);
        a.state.make.target = TargetRef::Local { path: game };
        a.state.make.game = true;
        a.state.make.request = "Recreate this game".into();
        a.state.make.found = Some(Found { engine: Made::Unity, version: Some("2021.3.16f1".into()), clue: "unityplayer.dll".into(), note: None });
        a.game_engines = Some(Inventory {
            engines: vec![Installed { builder: Builder::Godot, version: "4.4.1".into(), program: "godot.exe".into() }],
            ..Default::default()
        });
        a
    });
    h.run_steps(3);
    h.get_by_label("Made with Unity 2021.3.16f1");
    h.get_by_label("Get Unity");
    // Unity isn't here, so Start opens the steps to get it (and starts once it's ready).
    h.get_by_label("Start").click();
    h.run_steps(4);
    assert_eq!(h.state().state.modal, Some(Modal::Engine(Builder::Unity)));
    assert!(h.state().engine_flow.start_after);
    // The first step: Unity's own installer where we can check its signature, else its website.
    h.get_by_label(if cfg!(windows) { "Download Unity Hub" } else { "Get Unity Hub" });
    h.get_by_label("Build with Godot instead");
    assert!(h.state().projects.iter().all(|p| p.manifest.request != "Recreate this game"), "nothing started yet");
}

/// Whether the fal.ai key is set up, as the app keeps it.
fn fal_key(stored: bool) -> std::collections::BTreeMap<String, bool> {
    [(craft_anything_engines::assets::fal::ID.to_string(), stored)].into()
}

#[test]
fn turning_on_generated_assets_without_a_fal_key_asks_for_one() {
    use craft_anything_engine::workspace::TargetRef;
    use craft_anything_engines::game::{Builder, Installed, Inventory};
    use craft_anything_ui_egui::state::Modal;
    let d = tempfile::tempdir().unwrap();
    let game = d.path().join("game");
    std::fs::create_dir_all(&game).unwrap();
    let mut h = harness_sized(egui::vec2(1280.0, 1000.0), move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_projects(&mut a);
        a.state.make.target = TargetRef::Local { path: game };
        a.state.make.game = true;
        a.state.make.request = "Recreate this game".into();
        a.state.make.builder = Some(Builder::Unity);
        a.game_engines = Some(Inventory {
            engines: vec![Installed { builder: Builder::Unity, version: "6000.0.23f1".into(), program: "Unity.exe".into() }],
            ..Default::default()
        });
        a.asset_keys = Some(fal_key(false));
        a
    });
    h.run_steps(3);
    assert!(!h.state().state.make.generate_assets, "off until the person turns it on");
    h.get_by_label("Generate custom pictures and models").click();
    h.run_steps(3);
    assert!(h.state().state.make.generate_assets);
    assert_eq!(h.state().state.modal, Some(Modal::Assets), "no key yet, so it's asked for");
    h.get_by_label("Your fal.ai key");
    h.get_by_label("fal.ai key");
    h.get_by_label("Not now").click();
    h.run_steps(3);
    assert_eq!(h.state().state.modal, None);
    assert!(!h.state().state.make.generate_assets, "without a key it goes back off");
    // The switch says what it costs and what happens without it, in either mode.
    for deep in [true, false] {
        h.state_mut().settings.deep_mode = deep;
        h.run_steps(2);
        h.get_by_label_contains("Off, the game is built without them.");
        assert!(h.query_by_label_contains("original game").is_none());
    }
    // With a key, turning it on asks nothing.
    h.state_mut().asset_keys = Some(fal_key(true));
    h.get_by_label("Generate custom pictures and models").click();
    h.run_steps(3);
    assert!(h.state().state.make.generate_assets && h.state().state.modal.is_none());
    // ComfyUI chosen but with no checkpoint: Settings → Builds opens, not the fal.ai key.
    h.get_by_label("Generate custom pictures and models").click();
    h.run_steps(2);
    {
        let a = &mut h.state_mut().settings.assets;
        a.image_model = Some(craft_anything_engines::assets::comfyui::ID.into());
        a.comfyui.address = "http://127.0.0.1:9".into();
    }
    h.state_mut().asset_keys = Some(fal_key(false));
    h.get_by_label("Generate custom pictures and models").click();
    h.run_steps(3);
    assert!(h.state().state.modal.is_none(), "a fal.ai key wouldn't fill in ComfyUI");
    assert!(h.state().state.settings_open && h.state().state.settings_tab == craft_anything_ui_egui::state::SettingsTab::Builds);
    h.get_by_label("Needs a ComfyUI address and checkpoint in Settings → Builds. Until then the game is built without them.");
    h.state_mut().state.settings_open = false;
    // No key, but a ComfyUI server makes the pictures: nothing is asked, and the note says so.
    h.get_by_label("Generate custom pictures and models").click();
    h.run_steps(2);
    h.state_mut().settings.assets.comfyui.checkpoint = "a.safetensors".into();
    h.get_by_label("Generate custom pictures and models").click();
    h.run_steps(3);
    assert!(h.state().state.make.generate_assets && h.state().state.modal.is_none(), "a ComfyUI server needs no key");
    h.get_by_label("No key needed; pictures are made on your server.");
    assert!(h.query_by_label_contains("Needs a fal.ai key").is_none());
}

#[test]
fn ghidra_is_looked_up_once_and_again_only_when_asked() {
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("engines");
    let remembered = std::path::PathBuf::from("/remembered/support/analyzeHeadless");
    let found = remembered.clone();
    let mut h = harness_sized(egui::vec2(1280.0, 800.0), move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        // An empty engine store, and nowhere else looked in: a lookup finds no Ghidra here.
        a.settings.engines.store_dir = Some(store);
        a.settings.engines.only_configured = true;
        use craft_anything_engines::ghidra::get::{GhidraInstall, GhidraJava, GhidraSource, GhidraState};
        a.ghidra.status = Some(craft_anything_engines::ghidra::get::GhidraStatus {
            state: GhidraState::Ready,
            install: Some(GhidraInstall { launcher: found, source: GhidraSource::UserFolder, version_hint: None }),
            java: GhidraJava::Missing,
            missing_decompiler: None,
        });
        a
    });
    h.run_steps(3);
    // What was found is kept while drawing, not looked up again (a lookup would find nothing).
    assert_eq!(h.state_mut().ghidra_found(), Some(remembered.as_path()));
    assert!(h.state_mut().ghidra_ready());
    // After a settings change or an install it is looked up again.
    h.state_mut().ghidra.status = None;
    assert_eq!(h.state_mut().ghidra_found(), None);
    assert!(!h.state_mut().ghidra_ready());
}

/// A Ghidra folder as its zip unpacks (the headless launcher in `support/`), and that launcher.
fn ghidra_folder(root: &std::path::Path) -> std::path::PathBuf {
    let exe = if cfg!(windows) { "analyzeHeadless.bat" } else { "analyzeHeadless" };
    std::fs::create_dir_all(root.join("support")).unwrap();
    std::fs::write(root.join("support").join(exe), b"").unwrap();
    root.join("support").join(exe)
}

/// A JDK folder a status lookup can judge: `bin/java`, and the `release` file its version is read from.
fn jdk(at: &std::path::Path, version: &str) -> std::path::PathBuf {
    std::fs::create_dir_all(at.join("bin")).unwrap();
    std::fs::write(at.join("bin").join(if cfg!(windows) { "java.exe" } else { "java" }), b"").unwrap();
    std::fs::write(at.join("release"), format!("JAVA_VERSION=\"{version}\"\n")).unwrap();
    at.to_path_buf()
}

/// #2890: Ghidra's public macOS downloads have no decompiler program, so a finished setup doesn't
/// say Ghidra is ready: the message, the dialog and Settings say what is left, until it is built.
#[test]
fn a_ghidra_without_its_decompiler_is_not_called_ready_until_it_is_built() {
    use craft_anything_ui_egui::state::{Modal, SettingsTab};
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("engines");
    let root = store.join("ghidra").join("ghidra_12.2_PUBLIC");
    let new = ghidra_folder(&root);
    let programs = root.join("Ghidra/Features/Decompiler/os");
    std::fs::create_dir_all(programs.join("another_system")).unwrap();
    let java = jdk(&d.path().join("jdk-25"), "25.0.1");
    let mut h = harness_sized(egui::vec2(1280.0, 1000.0), move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.settings.deep_mode = true;
        a.settings.engines.store_dir = Some(store);
        a.settings.engines.only_configured = true;
        a.settings.engines.ghidra.java_home = Some(java);
        a
    });
    h.run_steps(2);
    h.state_mut().ghidra_got(new);
    let missing = h.state_mut().ghidra_status_cached().and_then(|st| st.missing_decompiler.clone()).unwrap();
    let toasts = std::mem::take(&mut h.state_mut().state.toasts);
    assert!(toasts.iter().any(|(said, _)| said.contains(&missing.command)), "{toasts:?}");
    assert!(!toasts.iter().any(|(said, _)| said.contains("Ghidra is ready")), "{toasts:?}");

    h.state_mut().state.modal = Some(Modal::Ghidra);
    h.run_steps(3);
    assert!(h.query_by_label("Ghidra is ready").is_none());
    h.get_by_label_contains(&missing.command);
    let folder = missing.folder.display().to_string();
    h.get_by_label_contains(&folder);
    h.get_by_label("Copy the command").click();
    h.step();
    let whole = |t: &str| t.contains(&missing.command) && t.contains(&folder);
    let copied = h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if whole(t)));
    assert!(copied, "a keyboard gets the command too");

    h.state_mut().state.modal = None;
    h.state_mut().state.settings_open = true;
    h.state_mut().state.settings_tab = SettingsTab::Engines;
    h.run_steps(3);
    assert!(h.query_by_label("Installed").is_none());
    h.get_by_label_contains(&missing.command);

    let (system, exe) = match std::env::consts::OS {
        "macos" => ("mac_arm_64", "decompile"),
        "windows" => ("win_x86_64", "decompile.exe"),
        "freebsd" => ("freebsd_x86_64", "decompile"),
        _ if cfg!(target_arch = "aarch64") => ("linux_arm_64", "decompile"),
        _ => ("linux_x86_64", "decompile"),
    };
    std::fs::create_dir_all(programs.join(system)).unwrap();
    std::fs::write(programs.join(system).join(exe), b"").unwrap();
    h.get_by_label("Check again").click();
    h.run_steps(3);
    assert!(h.query_by_label_contains(&missing.command).is_none());
    h.get_by_label("Installed");
}

/// Confirming an upgrade makes the release just set up the one Deep mode uses: a Settings folder
/// still naming the kept older install would win the search otherwise. The older copy stays.
#[test]
fn confirming_an_upgrade_stops_selecting_the_kept_older_install() {
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("engines");
    let kept = d.path().join("ghidra").join("ghidra_12.1.4_PUBLIC");
    let old = ghidra_folder(&kept);
    let new = ghidra_folder(&store.join("ghidra").join("ghidra_12.2_PUBLIC"));
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.settings.deep_mode = true;
        a.settings.engines.store_dir = Some(store);
        a.settings.engines.only_configured = true;
        a.settings.engines.ghidra.install_dir = Some(kept);
        a.ghidra.upgrade = true;
        a
    });
    h.run_steps(2);
    assert_eq!(h.state_mut().ghidra_found(), Some(old.as_path()), "before the upgrade, the folder in Settings wins");
    h.state_mut().ghidra_got(new.clone());
    h.run_steps(2);
    assert_eq!(h.state().settings.engines.ghidra.install_dir, None, "the kept install is no longer selected");
    assert_eq!(h.state_mut().ghidra_found(), Some(new.as_path()), "the release just set up is found instead");
    assert!(old.is_file(), "the older install stays on disk");
}

/// The download keeps going when the dialog is closed with its own Close button, and the upgrade
/// asked for goes with it: a dialog reopened mid-download still says what it brings, and the
/// finished setup switches Deep mode to the release it set up. (Esc leaves by `dismiss`, which
/// never met the intent, so it can't stand in for the button.)
#[test]
fn closing_the_dialog_during_an_upgrade_still_switches_to_the_new_release() {
    use craft_anything_ui_egui::state::Modal;
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("engines");
    let kept = d.path().join("ghidra").join("ghidra_12.1.4_PUBLIC");
    let old = ghidra_folder(&kept);
    let new = ghidra_folder(&store.join("ghidra").join("ghidra_12.2_PUBLIC"));
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.settings.deep_mode = true;
        a.settings.engines.store_dir = Some(store);
        a.settings.engines.only_configured = true;
        a.settings.engines.ghidra.install_dir = Some(kept);
        a.ghidra.upgrade = true;
        a.state.modal = Some(Modal::Ghidra);
        a
    });
    // The download the dialog started, still running when the person closes it.
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let job = h.state_mut().jobs.spawn("Getting Ghidra", true, move |j| {
        while matches!(rx.recv_timeout(Duration::from_millis(20)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)) && !j.cancel.is_cancelled() {}
        Ok(craft_anything_ui_egui::Done::Nothing)
    });
    h.state_mut().ghidra.job = Some(job);
    h.run_steps(2);
    // The dialog's own Close button. It is drawn on top, so it is the last "Close" in the tree;
    // where the window has a Close control of its own, that one comes first.
    h.query_all_by_label("Close").last().expect("the downloading dialog has a Close button").click();
    h.run_steps(2);
    assert!(h.state().state.modal.is_none(), "closed while it downloads");
    assert_eq!(h.state().ghidra.job, Some(job), "the download goes on");
    assert!(h.state().ghidra.upgrade, "the intent stays with the running download");
    h.state_mut().ghidra_got(new.clone());
    h.run_steps(2);
    assert_eq!(h.state().settings.engines.ghidra.install_dir, None, "the kept install is no longer selected");
    assert_eq!(h.state_mut().ghidra_found(), Some(new.as_path()), "the release it brought is found instead");
    assert!(old.is_file(), "the older install stays on disk");
    drop(tx);
}

/// Leaving the upgrade dialog before any download starts drops the upgrade it asked for: a Ghidra
/// dialog opened later (the download pill's, say) would otherwise offer the upgrade again instead
/// of saying Ghidra is ready.
#[test]
fn leaving_the_upgrade_dialog_before_downloading_drops_the_intent() {
    use craft_anything_ui_egui::state::Modal;
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("engines");
    let kept = d.path().join("ghidra").join("ghidra_12.1.4_PUBLIC");
    ghidra_folder(&kept);
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.settings.deep_mode = true;
        a.settings.engines.store_dir = Some(store);
        a.settings.engines.only_configured = true;
        a.settings.engines.ghidra.install_dir = Some(kept);
        // "Get Ghidra 12.2" in Settings → Engines, on a working older install.
        a.ghidra.upgrade = true;
        a.state.modal = Some(Modal::Ghidra);
        a
    });
    h.run_steps(2);
    assert!(h.state_mut().ghidra_ready(), "the older install still works");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().state.modal.is_none());
    assert!(!h.state().ghidra.upgrade, "the upgrade asked for doesn't outlive its dialog");
    // A Ghidra dialog opened later says what is true: Ghidra is ready, with nothing to download.
    h.state_mut().state.modal = Some(Modal::Ghidra);
    h.run_steps(2);
    h.get_by_label("Ghidra is ready");
    assert!(h.query_by_label("Download and use Ghidra").is_none());
}

/// A setup that fails drops the upgrade intent once the dialog that asked for it is closed: a
/// Ghidra dialog opened later would otherwise say the older install still works, even after it has
/// stopped working. With that dialog still open the intent stays, so a retry reads right.
#[test]
fn a_failed_setup_drops_the_upgrade_intent_of_a_closed_dialog() {
    use craft_anything_ui_egui::state::Modal;
    for closed in [true, false] {
        let d = tempfile::tempdir().unwrap();
        let store = d.path().join("engines");
        let kept = d.path().join("ghidra").join("ghidra_12.1.4_PUBLIC");
        let launcher = ghidra_folder(&kept);
        let mut h = harness(move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            a.settings.deep_mode = true;
            a.settings.engines.store_dir = Some(store);
            a.settings.engines.only_configured = true;
            a.settings.engines.ghidra.install_dir = Some(kept);
            // "Get Ghidra 12.2" in Settings → Engines, on a working older install.
            a.ghidra.upgrade = true;
            a.state.modal = Some(Modal::Ghidra);
            a
        });
        // The download the dialog started. It fails once the test lets it.
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let job = h.state_mut().jobs.spawn("Getting Ghidra", true, move |_| {
            let _ = rx.recv();
            Err("The download didn't finish.".to_string())
        });
        h.state_mut().ghidra.job = Some(job);
        h.run_steps(2);
        if closed {
            h.query_all_by_label("Close").last().expect("the downloading dialog has a Close button").click();
            h.run_steps(2);
            assert!(h.state().state.modal.is_none());
        }
        assert!(h.state().ghidra.upgrade, "the intent is kept while the setup runs (dialog closed: {closed})");
        drop(tx);
        assert!(wait(&mut h, |a| a.ghidra.job.is_none()), "the failed setup is handled (dialog closed: {closed})");
        if !closed {
            assert!(h.state().ghidra.upgrade, "the open dialog keeps its upgrade intent after a failed setup");
            if craft_anything_engines::ghidra::get::can_install() {
                h.get_by_label_contains("An older Ghidra is installed");
            } else {
                h.get_by_label_contains("from its release page, then choose its folder");
            }
            continue;
        }
        assert!(!h.state().ghidra.upgrade, "the failed setup leaves no intent behind");
        // The older install stops working, and Deep mode asks about Ghidra again (as Make does):
        // the dialog says what is true, not what the cancelled upgrade asked for.
        std::fs::remove_file(&launcher).unwrap();
        h.state_mut().ghidra.status = None;
        h.state_mut().state.modal = Some(Modal::Ghidra);
        h.run_steps(2);
        assert!(h.query_all_by_label_contains("An older Ghidra is installed").next().is_none());
        h.get_by_label_contains("It isn't on this computer yet");
    }
}

/// "Get Ghidra" offered for a Java too old ends on the store copy, pointed at the Java the setup
/// brings. A Settings folder selecting an outside copy that Java can't run must stop selecting
/// it, or the app keeps refusing Ghidra and hands that folder back to the engine later.
#[test]
fn a_java_recovery_stops_selecting_the_outside_install_it_cant_run() {
    let d = tempfile::tempdir().unwrap();
    let store = d.path().join("engines");
    let outside = ghidra_folder(&d.path().join("ghidra_12.2_PUBLIC"));
    let outside_folder = outside.parent().unwrap().parent().unwrap().to_path_buf();
    let new = ghidra_folder(&store.join("ghidra").join("ghidra_12.2_PUBLIC"));
    let old = jdk(&d.path().join("jdk-21"), "21.0.5");
    // What the setup writes into the store copy's launch.properties.
    let good = jdk(&d.path().join("jdk-25"), "25.0.1");
    std::fs::write(new.parent().unwrap().join("launch.properties"), format!("JAVA_HOME_OVERRIDE={}\n", good.display())).unwrap();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.settings.deep_mode = true;
        a.settings.engines.store_dir = Some(store);
        a.settings.engines.only_configured = true;
        // "Needs a newer Java": an outside Ghidra 12.2 selected in Settings, on the Java 21 set for it.
        a.settings.engines.ghidra.install_dir = Some(outside_folder);
        a.settings.engines.ghidra.java_home = Some(old);
        a
    });
    h.run_steps(2);
    assert_eq!(h.state_mut().ghidra_found(), Some(outside.as_path()), "the folder in Settings wins");
    assert!(!h.state_mut().ghidra_ready(), "on Java 21 it can't run");
    // The setup ends on the store copy: that is the install to use now.
    h.state_mut().ghidra_got(new.clone());
    h.run_steps(2);
    assert_eq!(h.state().settings.engines.ghidra.install_dir, None, "the outside copy is no longer selected");
    assert_eq!(h.state_mut().ghidra_found(), Some(new.as_path()));
    assert!(h.state_mut().ghidra_ready(), "the store copy runs on the Java the setup pointed it at");
}

#[test]
fn deep_mode_without_ghidra_asks_to_get_it_before_using_it() {
    use craft_anything_engine::workspace::TargetRef;
    use craft_anything_engines::game::{Builder, Installed, Inventory};
    use craft_anything_ui_egui::state::Modal;
    let d = tempfile::tempdir().unwrap();
    let (store, game) = (d.path().join("engines"), d.path().join("game"));
    std::fs::create_dir_all(&game).unwrap();
    // Tall enough to show Start below the Clean room / Deep, engine and asset choices.
    let mut h = harness_sized(egui::vec2(1280.0, 1120.0), move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_projects(&mut a);
        // An empty engine store, and nowhere else looked in: no Ghidra here, whatever this
        // computer has installed otherwise (a Homebrew copy on the developer's Mac, say).
        a.settings.engines.store_dir = Some(store);
        a.settings.engines.only_configured = true;
        a.state.make.target = TargetRef::Local { path: game };
        a.state.make.game = true;
        a.state.make.request = "Recreate this game".into();
        a.state.make.builder = Some(Builder::Unity);
        a.game_engines = Some(Inventory {
            engines: vec![Installed { builder: Builder::Unity, version: "6000.0.23f1".into(), program: "Unity.exe".into() }],
            ..Default::default()
        });
        a.asset_keys = Some(fal_key(true));
        a
    });
    h.run_steps(3);
    // An app or a game offers Clean room or Deep right on the Make screen; picking Deep offers
    // Ghidra instead of quietly going without it.
    h.get_by_label("How closely may Craft Anything look at it?");
    h.get_by_label("Deep").click();
    h.run_steps(3);
    assert_eq!(h.state().state.modal, Some(Modal::Ghidra));
    h.get_by_label("Get Ghidra for Deep mode");
    if craft_anything_engines::ghidra::get::can_install() {
        h.get_by_label("Download and use Ghidra");
    }
    h.get_by_label("I have Ghidra");
    h.get_by_label("Not now").click();
    h.run_steps(3);
    assert_eq!(h.state().state.modal, None);
    assert!(h.state().settings.deep_mode && h.state_mut().ghidra_missing(), "Deep stays on, without Ghidra");
    // Starting a build of a program asks again, and the project waits for the answer.
    h.get_by_label("Start").click();
    h.run_steps(4);
    assert_eq!(h.state().state.modal, Some(Modal::Ghidra));
    assert!(h.state().ghidra.start_after.is_some(), "the build starts once Ghidra is ready");
    h.get_by_label("Build without it");
}

/// A game's chosen folder is shown like every chosen folder: cut to fit its row, never widening the
/// page, with the whole path on hover.
#[test]
fn a_long_game_folder_stays_inside_the_window() {
    let folder = format!("D:/Games/{}/Cave Game", "A folder with a very long name ".repeat(12).trim());
    let path = std::path::PathBuf::from(&folder);
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::deep(&mut a);
        a.state.screen = Screen::GameFiles;
        a.state.game.folder = Some(path);
        a
    });
    h.run_steps(4);
    let width = h.ctx.content_rect().width();
    let shown = craft_anything_ui_egui::short_path(std::path::Path::new(&folder));
    let r = h.get_by_label(&shown).rect();
    assert!(r.right() <= width, "the folder ({r:?}) stays inside the {width}px window");
    assert!(r.height() < 30.0, "it's cut to one line, not wrapped ({r:?})");
}

#[test]
fn a_long_prompt_wraps_inside_the_window_in_the_project_and_the_chat() {
    use craft_anything_ui_egui::state::{ChatItem, FeedItem, UserItem};
    // Long sentences and one very long unbroken address.
    let long = format!("{}https://example.com/{}", "Make it exactly like the original, with the same menus, weapons and maps. ".repeat(8), "a".repeat(300));
    for in_chat in [false, true] {
        let text = long.clone();
        let mut h = harness(move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            if in_chat {
                demo::fill_ask(&mut a);
                a.state.chat.push(ChatItem::User(text));
                a.state.chat.push(ChatItem::User("Make it blue".into()));
            } else {
                demo::fill_project(&mut a);
                a.state.feed.push(FeedItem::User(UserItem::Text(text)));
                a.state.feed.push(FeedItem::User(UserItem::Text("Make it blue".into())));
            }
            a
        });
        h.run_steps(4);
        let width = h.ctx.content_rect().width();
        let r = h.get_by_label(&long).rect();
        assert!(r.right() <= width && r.width() <= 560.0, "the bubble ({r:?}) stays inside the {width}px window (chat: {in_chat})");
        assert!(r.height() > 60.0, "it wraps onto several lines (chat: {in_chat})");
        let short = h.get_by_label("Make it blue").rect();
        assert!(short.width() < 160.0 && short.right() <= width, "a short message keeps a small bubble ({short:?}, chat: {in_chat})");
    }
}

#[test]
fn a_game_project_shows_its_asset_spending_and_can_raise_the_budget() {
    use craft_anything_engine::workspace::{AssetRecord, TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    ws.manifest.stack = "Unity".into();
    ws.save().unwrap();
    ws.record_asset(AssetRecord { file: "Assets/Generated/crate.glb".into(), kind: "model".into(), prompt: "a crate".into(), cost_usd: 0.51, at_ms: 0 })
        .unwrap();
    let root = ws.root.clone();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.asset_keys = Some(fal_key(true));
        a.open_workspace(ws);
        a
    });
    assert!(wait(&mut h, |a| a.facts.assets.0 == 1));
    h.get_by_label("1 · $0.51 of $5.00");
    // Generated assets are the person's choice, saved with the project through project_assets_allow.
    h.get_by_label("Generate custom pictures and models").click();
    assert!(wait(&mut h, |a| a.workspace.as_ref().is_some_and(|w| w.manifest.generate_assets)));
    assert!(Workspace::open(&root).unwrap().manifest.generate_assets);
    assert!(h.state().state.modal.is_none(), "a key is set up");
    // Through the project_assets_budget tool, by the default budget from Settings.
    h.get_by_label("Raise the budget by $5.00").click();
    assert!(wait(&mut h, |a| a.workspace.as_ref().is_some_and(|w| w.manifest.asset_budget_usd == 10.0)));
    assert_eq!(Workspace::open(&root).unwrap().manifest.asset_budget_usd, 10.0);
    h.run_steps(2);
    h.get_by_label("1 · $0.51 of $10.00");
}

/// #399, #2429: the project page shows both build limits and changes each through its tool, so
/// what the app does is what a headless caller can do.
#[test]
fn a_project_page_changes_its_build_limits_through_their_tools() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use egui::accesskit::Role;
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    let root = ws.root.clone();
    // Tall enough that the limits, under the project's actions, are in view with their lists.
    let mut h = harness_sized(egui::vec2(1280.0, 1400.0), move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.open_workspace(ws);
        a
    });
    h.run_steps(2);
    let saved = |root: &std::path::Path| Workspace::open(root).unwrap().manifest;
    // In their own dialog, from the bar's More menu.
    open_more(&mut h);
    h.get_by_label("Build limits…").click();
    h.run_steps(3);
    h.get_by_role_and_label(Role::ComboBox, "Spending limit").click();
    h.run_steps(2);
    h.get_by_label("$25.00").click();
    assert!(wait(&mut h, |a| a.workspace.as_ref().is_some_and(|w| w.manifest.build_budget() == Some(25.0))));
    assert_eq!(saved(&root).build_budget(), Some(25.0));
    h.get_by_role_and_label(Role::ComboBox, "Command time limit").click();
    h.run_steps(2);
    h.get_by_label("30 min").click();
    assert!(wait(&mut h, |a| a.workspace.as_ref().is_some_and(|w| w.manifest.command_limit_minutes.is_some())));
    assert_eq!(saved(&root).command_limit_minutes, Some(30));
}

/// R5.3: a remote builder whose agent can be asked says the limit holds it; one that can't be
/// asked keeps the old warning. The answer itself is read at the next build.
#[test]
fn a_project_page_says_which_remote_builders_the_limit_can_hold() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    for (name, model) in [("Claude Code", "claude-code"), ("Codex", "codex")] {
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
        ws.set_person(|m| m.builder = Some(name.into())).unwrap();
        let mut h = harness_sized(egui::vec2(1280.0, 1400.0), move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            a.backends = vec![BackendConfig {
                name: name.into(),
                kind: BackendKind::AgentCli,
                model: model.into(),
                base_url: None,
                ssh_host: Some("box".into()),
                enabled: true,
            }];
            a.open_workspace(ws);
            a
        });
        h.run_steps(2);
        open_more(&mut h);
        h.get_by_label("Build limits…").click();
        h.run_steps(3);
        let note = format!(
            "{name} runs on another computer over SSH. When a build starts, Craft Anything asks it what it is billed to: if it uses an API key, its reported spending counts against this limit (checked between the builder's turns, so one turn may go over; an agent that takes a budget cap also stops itself at what is left). Builds on a plan don't count."
        );
        assert!(h.query_by_label(&note).is_some(), "a remote {name} build is checked at the start");
    }
}

/// R5.3: a remote builder whose adapter cannot read billing keeps the old warning, so the page
/// never promises a limit it cannot hold.
#[test]
fn a_project_page_keeps_the_warning_for_a_remote_builder_that_cannot_be_asked() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    ws.set_person(|m| m.builder = Some("Gemini CLI".into())).unwrap();
    let mut h = harness_sized(egui::vec2(1280.0, 1400.0), move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.backends = vec![BackendConfig {
            name: "Gemini CLI".into(),
            kind: BackendKind::AgentCli,
            model: "gemini-cli".into(),
            base_url: None,
            ssh_host: Some("box".into()),
            enabled: true,
        }];
        a.open_workspace(ws);
        a
    });
    h.run_steps(2);
    open_more(&mut h);
    h.get_by_label("Build limits…").click();
    h.run_steps(3);
    assert!(
        h.query_by_label(
            "Gemini CLI runs on another computer over SSH, where Craft Anything can't ask whether it uses an API key, so this limit doesn't hold its builds."
        )
        .is_some(),
        "an adapter with no remote billing check keeps the warning"
    );
}

#[test]
fn an_engine_download_shows_in_the_title_bar_on_every_screen() {
    use craft_anything_engines::game::Builder;
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(2);
    let id = h.state_mut().jobs.spawn("Getting Godot", true, |j| {
        j.report(craft_anything_engine::Progress { fraction: Some(0.42), message: "63 of 150 MB".into() });
        std::thread::sleep(Duration::from_secs(5));
        Ok(craft_anything_ui_egui::Done::Nothing)
    });
    h.state_mut().engine_flow.job = Some((Builder::Godot, id));
    assert!(wait(&mut h, |a| a.jobs.running().any(|j| j.progress().is_some())));
    h.run_steps(2);
    h.get_by_label("Getting Godot · 42%").click();
    h.run_steps(3);
    assert_eq!(h.state().state.modal, Some(craft_anything_ui_egui::state::Modal::Engine(Builder::Godot)), "the bar opens the steps");
}

#[test]
fn a_projects_conversation_and_place_come_back_after_a_restart() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use craft_anything_ui_egui::state::{FeedItem, UserItem};
    struct Mem(std::collections::HashMap<String, String>);
    impl eframe::Storage for Mem {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_string(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();

    // One session: a conversation on the project, then the app closes.
    let opening = ws.clone();
    let mut first = harness(move || {
        let mut app = demo::app(demo::engine(Mode::Beginner, true));
        app.open_workspace(opening);
        app
    });
    assert!(wait_for_user(&mut first, "A snake game"), "the original conversation is loaded before editing it");
    first.state_mut().state.feed.push(FeedItem::User(UserItem::Text("Make it faster".into())));
    first.state_mut().state.feed.push(FeedItem::Agent { text: "Done: the snake moves faster now.".into(), streaming: true });
    // A run keeps the feed in the project folder (here, as one would have).
    let root = first.state().workspace.as_ref().unwrap().root.clone();
    let mut saved = craft_anything_ai::rebuild::feed::load_for_write(&ws);
    saved.clear();
    saved.extend(first.state().state.feed.clone());
    craft_anything_ai::rebuild::feed::save(&root, &mut saved).unwrap();
    let mut storage = Mem(Default::default());
    eframe::App::save(first.state_mut(), &mut storage);

    // The next start reopens that project with everything in it.
    let mut next = harness(move || {
        let mut app = demo::app(demo::engine(Mode::Beginner, true));
        app.load_prefs(Some(&storage));
        app
    });
    assert!(wait_for_user(&mut next, "Make it faster"), "the reopened conversation is loaded");
    assert_eq!(next.state().state.screen, Screen::Project);
    assert_eq!(next.state().workspace.as_ref().map(|w| w.manifest.name.as_str()), Some("Snake"));
    let feed = &next.state().state.feed;
    assert!(feed.iter().any(|f| matches!(f, FeedItem::User(t) if t.text() == "Make it faster")), "{feed:?}");
    assert!(
        feed.iter().any(|f| matches!(f, FeedItem::Agent { text, streaming: false } if text.starts_with("Done:"))),
        "nothing is still streaming after a restart: {feed:?}"
    );
}

#[test]
fn the_builders_checklist_is_pinned_above_the_prompt_box() {
    use craft_anything_ui_egui::state::{FeedItem, PlanStatus, PlanStep};
    let step = |text: &str, status| PlanStep { text: text.into(), doing: text.into(), status };
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        nothing_waiting(&mut a);
        a.state.feed.push(FeedItem::Plan(vec![
            step("Lay out the arena", PlanStatus::Done),
            step("Add the snake", PlanStatus::Doing),
            step("Keep score", PlanStatus::Todo),
        ]));
        a
    });
    h.run_steps(3);
    h.get_by_label("1 of 3 done");
    h.get_by_label("Add the snake");
    h.get_by_label("Keep score");
}

/// #826: a long plan scrolls instead of pushing the feed away, and the divider above it sets how
/// tall it is, with the keyboard too; a double-click goes back to the usual height.
#[test]
fn a_long_plan_scrolls_and_its_divider_sets_its_height() {
    use craft_anything_ui_egui::state::{FeedItem, PlanStatus, PlanStep};
    const DIVIDER: &str = "Drag to give the plan more or less room; double-click to reset";
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        nothing_waiting(&mut a);
        let steps = (1..=40).map(|n| PlanStep { text: format!("Step {n}"), doing: String::new(), status: PlanStatus::Todo }).collect();
        a.state.feed.push(FeedItem::Plan(steps));
        a
    });
    h.run_steps(3);
    let top = |h: &Harness<'static, CraftApp>| h.get_by_label(DIVIDER).rect().top();
    let usual = top(&h);
    assert!(usual > 820.0 / 3.0, "the feed keeps room above a long plan: the plan starts at {usual}");
    h.get_by_label(DIVIDER).focus();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(3);
    let taller = h.state().state.plan_height.expect("Up gives the plan more room");
    assert!((top(&h) - (usual - 24.0)).abs() < 1.0, "the plan grew upwards by a step: {} from {usual}", top(&h));
    // Both clicks in one frame, so they're a double-click.
    let at = h.get_by_label(DIVIDER).rect().center();
    h.hover_at(at);
    h.step();
    for pressed in [true, false, true, false] {
        h.input_mut().events.push(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    h.run_steps(3);
    assert_eq!(h.state().state.plan_height, None, "a double-click resets {taller}");
    assert!((top(&h) - usual).abs() < 1.0);
}

#[test]
fn the_sidebar_lists_projects_and_moves_between_them() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_projects(&mut a);
        a
    });
    h.run_steps(3);
    h.get_by_label("New project");
    assert!(h.query_by_label("Look inside an app").is_none(), "looking inside is on the New project screen");
    h.get_by_label("Settings");
    h.get_by_label("Snake, Ready").click();
    h.run_steps(3);
    assert_eq!(h.state().state.screen, Screen::Project);
    assert_eq!(h.state().workspace.as_ref().map(|w| w.manifest.name.as_str()), Some("Snake"));
    h.get_by_label("New project").click();
    h.run_steps(3);
    assert_eq!(h.state().state.screen, Screen::Home);
    h.get_by_label("Settings").click();
    h.run_steps(3);
    assert!(h.state().state.settings_open);
}

/// A project's row describes it with the start of its request, not a page someone pasted: a screen
/// reader would read all of it for every project.
#[test]
fn a_project_rows_description_has_only_the_start_of_a_long_request() {
    let page = (0..80).map(|i| format!("Line {i} of what was pasted")).collect::<Vec<_>>().join("\n");
    let one_line = format!("Begin {}", "word ".repeat(400));
    for request in [page, one_line] {
        let start: String = request.chars().take(10).collect();
        let long = request.clone();
        let mut h = harness(move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            demo::fill_projects(&mut a);
            for ws in &mut a.projects {
                ws.manifest.request = long.clone();
            }
            a
        });
        h.run_steps(3);
        let row = h.get_by_label("Snake, Ready");
        let said = row.accesskit_node().data().description().unwrap_or_default().to_string();
        assert!(said.contains(&start) && said.contains('…'), "how it starts, and that there is more: {said}");
        assert!(said.chars().count() < request.chars().count() / 4, "{} characters are read", said.chars().count());
    }
}

/// The sidebar's chosen row is the place you are, and only one: opening Settings, a dialog, leaves
/// it where it was, open or folded, and the Settings row says it opens a dialog.
#[test]
fn opening_settings_leaves_one_chosen_sidebar_row() {
    use egui::accesskit::{HasPopup, Role, Toggled};
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_projects(&mut a);
        a
    });
    h.run_steps(3);
    // The sidebar's rows: as wide as New project and in its column (the theme switch's halves
    // are narrower).
    let chosen = |h: &Harness<'_, CraftApp>| {
        let column = h.get_by_role_and_label(Role::Button, "New project").rect();
        let mut rows: Vec<String> = h
            .query_all_by(|n| n.role() == Role::Button && n.toggled() == Some(Toggled::True))
            .filter(|n| {
                let r = n.rect();
                (r.min.x - column.min.x).abs() < 1.0 && (r.width() - column.width()).abs() < 1.0
            })
            .map(|n| n.accesskit_node().label().unwrap_or_default())
            .collect();
        rows.sort();
        rows
    };
    // The sidebar's Settings row (the title bar has a Settings button too).
    fn settings_row<'h>(h: &'h Harness<'_, CraftApp>) -> egui_kittest::Node<'h> {
        let left = f64::from(h.get_by_role_and_label(Role::Button, "New project").rect().min.x);
        h.get_by(move |n| n.role() == Role::Button && n.label().as_deref() == Some("Settings") && n.bounding_box().is_some_and(|b| (b.x0 - left).abs() < 1.0))
    }
    let before = chosen(&h);
    assert_eq!(before, ["New project"], "the screen you are on is the one chosen row");
    settings_row(&h).click();
    h.run_steps(4);
    assert!(h.state().state.settings_open);
    assert_eq!(chosen(&h), before, "Settings, a dialog, doesn't take the chosen look");
    let settings = settings_row(&h);
    assert_eq!(settings.accesskit_node().toggled(), None, "it has no chosen state to report");
    assert_eq!(settings.accesskit_node().data().has_popup(), Some(HasPopup::Dialog), "it says it opens a dialog");
    // Folded to icons, the same.
    h.state_mut().state.sidebar_folded = true;
    h.run_steps(4);
    assert_eq!(chosen(&h), before, "folded, still the one chosen row");
}

#[test]
fn the_prompt_box_sends_on_enter_with_its_pictures() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use craft_anything_ui_egui::state::FeedItem;
    let d = tempfile::tempdir().unwrap();
    let pic = d.path().join("shot.png");
    std::fs::write(&pic, "x").unwrap();
    let ws = Workspace::create(&d.path().join("projects"), "Game", "Recreate this game", TargetRef::None).unwrap();
    let root = ws.root.clone();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    h.run_steps(3);
    h.state_mut().attach(vec![pic.clone(), d.path().join("notes.txt"), pic]);
    assert!(wait(&mut h, |a| a.state.project_attachments.len() == 1), "pictures only, once each: {:?}", h.state().state.project_attachments);
    h.get_by_label("shot.png");
    h.get_by_label("Ask for a change").focus();
    h.run_steps(2);
    h.get_by_label("Ask for a change").type_text("Make it faster");
    h.run_steps(2);
    // Shift+Enter adds a line; Enter sends.
    h.key_press_modifiers(egui::Modifiers::SHIFT, egui::Key::Enter);
    h.run_steps(2);
    h.get_by_label("Ask for a change").type_text("and louder");
    h.run_steps(2);
    assert_eq!(h.state().state.project_input, "Make it faster\nand louder");
    h.key_press(egui::Key::Enter);
    h.run_steps(1);
    // The pictures are copied on a worker; the message goes once they're in.
    assert!(wait(&mut h, |a| a.state.feed.len() > 1));
    assert!(root.join("attachments/picture-1.png").is_file(), "the picture is copied into the project");
    assert!(h.state().state.project_input.is_empty() && h.state().state.project_attachments.is_empty());
    assert!(
        h.state()
            .state
            .feed
            .iter()
            .any(|f| matches!(f, FeedItem::User(t) if t.text().starts_with("Make it faster\nand louder") && t.text().contains("1 picture attached"))),
        "{:?}",
        h.state().state.feed
    );
}

#[test]
fn an_oversized_picture_is_refused_when_attached() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let small = d.path().join("ok.png");
    std::fs::write(&small, b"png").unwrap();
    let big = d.path().join("huge.png");
    std::fs::File::create(&big).unwrap().set_len(20 * 1024 * 1024 + 1).unwrap();
    let ws = Workspace::create(&d.path().join("projects"), "Game", "Recreate this game", TargetRef::None).unwrap();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    h.run_steps(3);
    h.state_mut().attach(vec![small, big]);
    assert!(wait(&mut h, |a| a.state.toasts.iter().any(|(t, err)| *err && t.contains("20 MB"))), "{:?}", h.state().state.toasts);
    assert!(h.state().state.project_attachments.is_empty(), "the valid picture is not half-attached");
}

#[test]
fn an_oversized_picture_is_refused_in_the_make_draft() {
    let d = tempfile::tempdir().unwrap();
    let small = d.path().join("ok.png");
    std::fs::write(&small, b"png").unwrap();
    let big = d.path().join("huge.png");
    std::fs::File::create(&big).unwrap().set_len(20 * 1024 * 1024 + 1).unwrap();
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(2);
    h.state_mut().add_pictures(vec![small, big]);
    assert!(wait(&mut h, |a| a.state.toasts.iter().any(|(t, err)| *err && t.contains("20 MB"))), "{:?}", h.state().state.toasts);
    assert!(h.state().state.make.pictures.is_empty(), "the valid picture is not half-added");
}

#[test]
fn tab_completes_a_slash_command_and_keeps_focus() {
    use craft_anything_ai::rebuild::StandIns;
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let (dir, runs) = (d.path().to_path_buf(), StandIns::new());
    let mut h = harness(move || stand_in_app(dir, &runs));
    h.run_steps(2);
    h.state_mut().open_workspace(a);
    h.run_steps(2);
    h.get_by_label("Ask for a change").focus();
    h.run_steps(2);
    h.get_by_label("Ask for a change").type_text("/b");
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(3);
    assert_eq!(h.state().state.project_input, "/btw ");
    assert!(h.get_by_label("Ask for a change").is_focused(), "the box keeps focus");
}

/// #2434: Esc while typing in a project's prompt box went to the new-project screen, because egui
/// lets go of a field's focus on Esc before the app asks whether one is focused.
#[test]
fn esc_in_the_prompt_box_stays_on_the_project_with_the_draft() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(&d.path().join("projects"), "Game", "Recreate this game", TargetRef::None).unwrap();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    h.run_steps(3);
    h.get_by_label("Ask for a change").focus();
    h.run_steps(2);
    h.get_by_label("Ask for a change").type_text("Make it faster");
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().state.screen, Screen::Project, "Esc in the box stays on the project");
    assert_eq!(h.state().state.project_input, "Make it faster", "and keeps the draft");
    assert!(!h.get_by_label("Ask for a change").is_focused(), "the box let go of the keys");
    // With nothing focused, Esc goes back home as before; the draft is still there.
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().state.screen, Screen::Home);
    assert_eq!(h.state().state.project_input, "Make it faster");
}

/// Esc in a dialog's text field closes the dialog, and only the dialog.
#[test]
fn esc_in_a_dialogs_field_closes_the_dialog_and_stays_on_the_screen() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use craft_anything_ui_egui::state::Modal;
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(&d.path().join("projects"), "Game", "Recreate this game", TargetRef::None).unwrap();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a.state.modal = Some(Modal::Website);
        a
    });
    h.run_steps(3);
    assert!(h.get_by_label("Website address").is_focused(), "the dialog's field is ready to type into");
    h.get_by_label("Website address").type_text("example.com");
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert_eq!(h.state().state.modal, None, "Esc closes the dialog");
    assert_eq!(h.state().state.screen, Screen::Project, "and stays on the project");
}

#[test]
fn pictures_of_the_original_go_with_the_draft_then_into_the_project() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let pic = d.path().join("original.webp");
    std::fs::write(&pic, "x").unwrap();
    let notes = d.path().join("notes.txt");
    std::fs::write(&notes, "x").unwrap();

    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(3);
    // "Start fresh" is picked: the request box offers pictures (not for websites).
    h.get_by_label("Add pictures of the original (optional: screenshots help it look right)");
    h.state_mut().add_pictures(vec![pic.clone(), notes, pic.clone()]);
    // Their sizes are checked on a worker first (#720).
    assert!(wait(&mut h, |a| !a.state.make.pictures.is_empty()), "checked on a worker, then added");
    assert_eq!(h.state().state.make.pictures, vec![pic.clone()], "pictures only, once each");
    h.get_by_label("original.webp");
    h.get_by_label("Remove original.webp").click();
    h.run_steps(3);
    assert!(h.state().state.make.pictures.is_empty());

    // On a project's page they go straight into the project.
    let ws = Workspace::create(&d.path().join("projects"), "Game", "Recreate this game", TargetRef::None).unwrap();
    let root = ws.root.clone();
    h.state_mut().workspace = Some(ws);
    h.state_mut().state.screen = Screen::Project;
    h.run_steps(3);
    h.get_by_label("Add pictures of the original");
    h.state_mut().add_pictures(vec![pic]);
    assert!(wait(&mut h, |a| a.facts.references == 1), "copied on a worker, then counted again");
    assert!(root.join("reference/picture-1.webp").is_file());
    h.run_steps(2);
    h.get_by_label("1 picture(s) to match.");
}

#[test]
fn a_finished_game_offers_to_play_it() {
    use craft_anything_engine::workspace::{Status, TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    // What `cargo build` leaves behind (never started here: the test doesn't click).
    let debug = ws.app_dir().join("target/debug");
    std::fs::create_dir_all(&debug).unwrap();
    std::fs::write(ws.app_dir().join("Cargo.toml"), "[package]").unwrap();
    let exe = debug.join(if cfg!(windows) { "snake.exe" } else { "snake" });
    std::fs::write(&exe, "x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    ws.manifest.status = Status::Ready;
    ws.save().unwrap();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    // What was built is looked for on a worker, never while drawing.
    assert!(wait(&mut h, |a| a.facts.program));
    h.run_steps(2);
    h.get_by_label("Your game is ready");
    assert_eq!(h.get_all_by_label("Play the game").count(), 2, "in the sidebar and on the ready card");
}

#[test]
fn a_finished_build_can_be_pinned_and_opened_from_the_sidebar() {
    use craft_anything_engine::workspace::{Status, TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    // What `cargo build` leaves behind (never started here: the pin is never clicked).
    let debug = ws.app_dir().join("target/debug");
    std::fs::create_dir_all(&debug).unwrap();
    std::fs::write(ws.app_dir().join("Cargo.toml"), "[package]").unwrap();
    let exe = debug.join(if cfg!(windows) { "snake.exe" } else { "snake" });
    std::fs::write(&exe, "x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    ws.manifest.status = Status::Ready;
    ws.save().unwrap();
    let root = ws.root.clone();
    let projects = d.path().to_path_buf();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        // Pins are listed from the project folders in settings: only this test's.
        a.engine.session().settings.projects_dir = Some(projects);
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    assert!(wait(&mut h, |a| a.facts.program));
    h.run_steps(2);
    assert!(h.query_by_label("Pinned builds").is_none(), "no Pinned section before anything is pinned");
    h.get_by_label("Pin this build").click();
    // The dialog works out what a frozen copy takes; frozen is picked.
    assert!(wait(&mut h, |a| matches!(a.state.pin_draft.size, Some(Ok(_)))));
    h.run_steps(2);
    h.get_by_label("A frozen copy (recommended)");
    h.get_by_label("Pin it").click();
    assert!(wait(&mut h, |a| !a.pins.is_empty()), "the pin shows up in the sidebar");
    h.run_steps(2);
    assert!(root.join("pinned/1/app").is_dir(), "a frozen copy was made");
    h.get_by_label("Snake · pin 1");
    // The section folds away and opens again.
    h.get_by_label("Pinned builds").click();
    h.run_steps(2);
    assert!(h.query_by_label("Snake · pin 1").is_none());
    h.get_by_label("Pinned builds").click();
    h.run_steps(2);
    h.get_by_label("Snake · pin 1");
    // A folded sidebar keeps the pin as an icon, named for screen readers and on hover, and
    // nothing moves up or down.
    let (pin, refresh) = (h.get_by_label("Snake · pin 1").rect(), h.get_by_label("Look for projects again").rect());
    h.state_mut().state.sidebar_folded = true;
    h.run_steps(2);
    assert_eq!(h.get_by_label("Snake · pin 1").rect().top(), pin.top());
    let folded_refresh = h.get_by_label("Look for projects again").rect();
    assert_eq!(folded_refresh.top(), refresh.top(), "the refresh button stays, on the same line");
    // Everything is centred on the row icons; the tab that shows the sidebar again sits on its edge.
    let row = h.get_by_label("New project").rect().center().x;
    for name in ["Pinned builds", "Look for projects again"] {
        let x = h.get_by_label(name).rect().center().x;
        assert!((x - row).abs() <= 1.0, "{name} is at {x}, the rows at {row}");
    }
    let tab = h.get_by_label("Show the sidebar").rect();
    let (rows, edge) = (h.get_by_label("New project").rect().right(), craft_anything_ui_egui::sidebar::FOLDED);
    assert!(rows < tab.left() && tab.left() < edge && edge < tab.right(), "the tab {tab:?} is on the folded sidebar's edge at {edge}, past its rows at {rows}");
    // The section folds here too, as it does open.
    h.get_by_label("Pinned builds").click();
    h.run_steps(2);
    assert!(h.query_by_label("Snake · pin 1").is_none());
}

#[test]
fn the_builders_questions_can_come_to_the_person_for_one_project() {
    use craft_anything_engine::workspace::{Questions, TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    let root = ws.root.clone();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    h.run_steps(2);
    // Auto mode is on by default, so the builder decides, and the switch in the box says so.
    assert!(h.state().settings.auto_mode);
    let shown = |a: &craft_anything_ui_egui::CraftApp| a.settings.questions_in(a.workspace.as_ref().map(|w| &w.manifest));
    assert_eq!(shown(h.state()), Questions::Decide);
    assert!(chosen(&h, "Builder's questions: Decide yourself"), "and says it is chosen");
    h.get_by_label("Builder's questions: Ask me").click();
    assert!(wait(&mut h, |_| Workspace::open(&root).unwrap().manifest.questions == Some(Questions::Ask)), "saved in the project");
    h.run_steps(2);
    assert_eq!(shown(h.state()), Questions::Ask);
    assert!(h.state().settings.auto_mode, "Auto mode itself is unchanged");
}

/// The prompt box's control that opens the Approvals menu: Approvals itself, or in a row with no
/// room for it, the Options button it folds into.
fn approvals_opener(h: &Harness<'static, CraftApp>) -> egui::Rect {
    h.query_by_label("Approvals").unwrap_or_else(|| h.get_by_role_and_label(egui::accesskit::Role::Button, "Options")).rect()
}

/// Opens the Approvals menu from the prompt box's row: with a click on Approvals, or on Options and
/// then on Approvals in its menu.
fn open_approvals(h: &mut Harness<'static, CraftApp>) {
    if h.query_by_label("Approvals").is_none() {
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Options").click();
        h.run_steps(2);
    }
    h.get_by_label("Approvals").click();
    h.run_steps(2);
}

/// The Approvals tooltip has a title, how it stands and a row for each kind off Default (none with
/// all of them on it), and the button itself says the same to a screen reader.
#[test]
fn the_approvals_tooltip_has_a_row_for_each_changed_kind() {
    use craft_anything_engine::workspace::{ActionKind, Approval, TargetRef, Workspace};
    use egui::accesskit::Role;
    let changed = [
        (ActionKind::Web, Approval::Allow, "Reading the web", "Allow"),
        (ActionKind::Publish, Approval::Ask, "Pushing and publishing", "Ask"),
        (ActionKind::DeleteOutside, Approval::Refuse, "Deleting outside the project", "Refuse"),
    ];
    for n in [0, changed.len()] {
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        ws.manifest.approvals.extend(changed[..n].iter().map(|(kind, choice, ..)| (*kind, *choice)));
        let mut h = harness(move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            a.workspace = Some(ws);
            a.state.screen = Screen::Project;
            a
        });
        h.run_steps(3);
        let (state, name) =
            if n == 0 { ("Defaults".to_string(), "Approvals".to_string()) } else { (format!("{n} changed"), format!("Approvals: {n} changed")) };
        let button = h.get_by_role_and_label(Role::Button, &name);
        let said = format!("{name}\n{}", button.accesskit_node().data().description().unwrap_or_default());
        let at = button.rect();
        h.hover_at(at.center());
        h.run_steps(20);
        // A label's words are its value.
        let label = |words: &str| h.query_all_by(|x| x.role() == Role::Label && x.value().as_deref() == Some(words)).map(|x| x.rect()).next();
        let title = label("Approvals").expect("a title");
        let chip = label(&state).unwrap_or_else(|| panic!("its state, {state}"));
        assert!(chip.left() > title.right() && chip.y_range().intersects(title.y_range()), "{state} is beside the title");
        assert!(said.contains(&state), "{state}: {said}");
        for (i, (.., kind, choice)) in changed.iter().enumerate() {
            assert_eq!(label(kind).is_some(), i < n, "{n} changed: a row for {kind}");
            let Some(row) = label(kind) else { continue };
            assert!(row.top() >= title.bottom(), "{kind} is under the title");
            assert!(label(choice).is_some_and(|c| c.left() > row.right() && c.y_range().intersects(row.y_range())), "{choice} is on {kind}'s row");
            assert!(said.contains(&format!("{kind}: {choice}")), "a screen reader hears {kind}: {said}");
        }
    }
}

/// #2435: the Approvals link sat right under Send, so a click a little low opened Approvals.
/// It sits at the other end of the row, clear of Send, at the smallest window, a normal one and
/// a high zoom; the row holds still frame after frame, and the link still opens its menu.
#[test]
fn the_approvals_link_is_clear_of_send() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    // The smallest window the app allows, a normal one, and that at the highest zoom (640 points
    // wide). The smallest at 200% has its own test below.
    for (size, zoom) in [((760.0, 520.0), 1.0), ((1280.0, 820.0), 1.0), ((1280.0, 820.0), 2.0)] {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let mut h = harness_sized(egui::vec2(size.0, size.1), move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            a.workspace = Some(ws);
            a.state.screen = Screen::Project;
            a
        });
        h.ctx.set_zoom_factor(zoom);
        h.run_steps(4);
        let at = |h: &Harness<'static, CraftApp>| (h.get_by_label("Send").rect(), approvals_opener(h));
        let (send, approvals) = at(&h);
        let case = format!("{size:?} at {zoom}x: Send {send:?}, Approvals {approvals:?}");
        // Not under Send or near it: a clear gap between them across the row.
        let gap = (send.left() - approvals.right()).max(approvals.left() - send.right());
        assert!(gap >= 48.0, "Approvals is {gap} pt from Send, {case}");
        // The whole composer fits its own viewport, so its bottom row isn't clipped.
        let clip = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("project-composer-clip"))).expect("the composer viewport was recorded");
        let content = h.ctx.data(|d| d.get_temp::<f32>(egui::Id::unique("project-composer-content"))).expect("the composer content height was recorded");
        assert!(content <= clip.height() + 0.5, "composer content {content} is clipped by {clip:?}, {case}");
        assert!(clip.contains_rect(approvals), "Approvals {approvals:?} is outside the composer viewport {clip:?}, {case}");
        // The prompt box and the row under it hold still over several frames.
        for _ in 0..6 {
            h.run_steps(1);
            let (s, a) = at(&h);
            assert!((s.min - send.min).length() < 0.5 && (a.min - approvals.min).length() < 0.5, "moved to {s:?} and {a:?}, {case}");
        }
        // A click opens the menu, and so does Enter once it has the keyboard's focus.
        if zoom == 1.0 && size.0 > 1000.0 {
            h.get_by_label("Approvals").focus();
            h.run_steps(1);
            h.key_press(egui::Key::Enter);
            h.run_steps(2);
        } else {
            open_approvals(&mut h);
        }
        assert!(egui::Popup::is_id_open(&h.ctx, egui::Id::unique("project-approvals")), "the menu opened, {case}");
    }
}

/// The smallest window at the highest zoom is 380 x 260 points. The row under the project's prompt
/// box used to be drawn below it, out of reach, and a longer prompt pushed it further down.
#[test]
fn the_project_row_under_the_prompt_box_stays_reachable_at_200_percent() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    for lines in [1, 8] {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let mut h = harness_sized(egui::vec2(760.0, 520.0), move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            a.workspace = Some(ws);
            a.state.screen = Screen::Project;
            a.state.project_input = "a line of text\n".repeat(lines);
            a
        });
        h.ctx.set_zoom_factor(2.0);
        h.run_steps(6);
        let viewport = h.ctx.content_rect();
        let case = format!("{lines} line(s) at 760 x 520 and 200%");
        let feed = h.ctx.data(|d| d.get_temp::<f32>(egui::Id::unique("project-feed-height"))).expect("the feed viewport was recorded");
        let clip = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("project-composer-clip"))).expect("the composer viewport was recorded");
        assert!(feed >= 60.0, "the feed viewport is only {feed} points tall, {case}");
        // There the approvals and the switches are folded into Options, in the box's row.
        for label in ["Send", "Options"] {
            let rect = h.get_by_label(label).rect();
            if !clip.contains_rect(rect) {
                h.get_by_label(label).scroll_to_me();
                h.run_steps(3);
            }
            let rect = h.get_by_label(label).rect();
            assert!(clip.contains_rect(rect), "{label} at {rect:?} is outside the composer {clip:?}, {case}");
            assert!(viewport.contains_rect(rect), "{label} at {rect:?} is outside {viewport:?}, {case}");
        }
        open_approvals(&mut h);
        assert!(egui::Popup::is_id_open(&h.ctx, egui::Id::unique("project-approvals")), "the menu opened, {case}");
    }
}

/// A kind left on Default says what that gives it now, on its row and to a screen reader, and says
/// something else once Auto mode is switched; a kind with a choice of its own doesn't. In a usual
/// window it is beside the choice; in the smallest at 200% the menu still fits the window.
#[test]
fn a_kind_on_default_says_what_it_gets_now() {
    use craft_anything_engine::workspace::{ACTION_KINDS, ActionKind, Approval, TargetRef, Workspace};
    use egui::accesskit::Role;
    for (size, zoom) in [(egui::vec2(1280.0, 820.0), 1.0), (egui::vec2(760.0, 520.0), 2.0)] {
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        ws.manifest.approvals.insert(ActionKind::Web, Approval::Refuse);
        let mut h = harness_sized(size, move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            a.workspace = Some(ws);
            a.state.screen = Screen::Project;
            a
        });
        h.ctx.set_zoom_factor(zoom);
        h.run_steps(6);
        h.get_by_label("Send").scroll_to_me();
        h.run_steps(3);
        if let Some(options) = h.query_by_role_and_label(Role::Button, "Options") {
            options.click();
            h.run_steps(2);
        }
        h.get_by_label("Approvals: 1 changed").click();
        h.run_steps(3);
        for auto_mode in [true, false] {
            h.state_mut().settings.auto_mode = auto_mode;
            h.run_steps(3);
            let case = format!("Auto mode {auto_mode}, {size:?} at {zoom}x");
            for (approval, word) in [(Approval::Allow, "Allow"), (Approval::Ask, "Ask"), (Approval::Refuse, "Refuse")] {
                let given = ACTION_KINDS.iter().filter(|r| r.kind != ActionKind::Web && r.kind.default_in(auto_mode) == approval).count();
                assert_eq!(h.query_all_by_label(&format!("now: {word}")).count(), given, "{word}, {case}");
                let heard = h.query_all_by(|n| {
                    n.label().as_deref() == Some("Default") && n.data().description().is_some_and(|d| d.contains(&format!("Default is {word} now")))
                });
                assert_eq!(heard.count(), given, "{word} is heard, {case}");
            }
            let mode = if auto_mode { "Auto mode is on:" } else { "Auto mode is off:" };
            assert_eq!(h.query_all_by_label_contains(mode).count(), 1, "{case}");
            let row = h.get_by_label("Deleting outside the project").rect();
            let mark = h.query_all_by_label_contains("now: ").map(|n| n.rect()).find(|m| m.y_range().intersects(row.y_range()));
            assert!(mark.is_some_and(|m| m.left() > row.right()), "its mark is on its row, {case}");
            let window = egui::Rect::from_min_size(egui::Pos2::ZERO, size / zoom);
            for n in h.query_all_by_label("Refuse").chain(h.query_all_by_label_contains("now: ")) {
                assert!(n.rect().left() >= window.left() && n.rect().right() <= window.right(), "{:?} runs past the window, {case}", n.rect());
            }
        }
    }
}

#[test]
fn approvals_are_chosen_from_the_prompt_box_and_its_menu() {
    use craft_anything_engine::workspace::{ActionKind, Approval, TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
    let root = ws.root.clone();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    h.run_steps(2);
    let saved = |kind| Workspace::open(&root).unwrap().manifest.approvals.get(&kind).copied();
    let feed_before = h.state().state.feed.len();
    // /approvals changes one kind and sends nothing to the builder.
    h.state_mut().state.project_input = "/approvals push ask".into();
    h.run_steps(1);
    h.get_by_label("Send").click();
    assert!(wait(&mut h, |_| saved(ActionKind::Publish) == Some(Approval::Ask)), "saved in the project");
    assert!(h.state().state.project_input.is_empty(), "the box is cleared");
    assert_eq!(h.state().state.feed.len(), feed_before, "nothing joined the build's conversation");
    assert!(!h.state().runs.is_busy(&root), "no build started");
    // One it can't read stays in the box to be fixed.
    h.state_mut().state.project_input = "/approvals push".into();
    h.run_steps(1);
    h.get_by_label("Send").click();
    h.run_steps(2);
    assert_eq!(h.state().state.project_input, "/approvals push");
    h.state_mut().state.project_input.clear();
    // The messages those left sit over the row under the box, where a click lands.
    h.state_mut().state.toasts.clear();
    h.run_steps(2);
    // The menu in the box's row, named with the kind /approvals changed: one row per kind, and a
    // click saves it.
    h.get_by_label("Approvals: 1 changed").click();
    h.run_steps(2);
    assert!(egui::Popup::is_id_open(&h.ctx, egui::Id::unique("project-approvals")), "the menu opened");
    h.get_by_label("Reading the web");
    h.get_by_label("Pushing and publishing");
    let refuse = h.get_all_by_label("Refuse").count();
    assert_eq!(refuse, craft_anything_engine::workspace::ACTION_KINDS.len(), "a switch for every kind");
    h.get_all_by_label("Refuse").next().unwrap().click();
    assert!(wait(&mut h, |_| saved(ActionKind::Web) == Some(Approval::Refuse)), "the first row is the web");
    assert_eq!(saved(ActionKind::Publish), Some(Approval::Ask), "the other kinds keep theirs");
}

#[test]
fn an_approval_that_cant_be_saved_isnt_shown_as_chosen() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
    let file = ws.root.join("craft.json");
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    h.run_steps(2);
    // A newer Craft Anything saved it meanwhile: this one only reads it, so the choice is refused.
    let current = craft_anything_engine::workspace::MANIFEST_VERSION;
    let newer = std::fs::read_to_string(&file).unwrap().replacen(&format!("\"version\": {current}"), &format!("\"version\": {}", current + 1), 1);
    assert!(newer.contains(&format!("\"version\": {}", current + 1)));
    std::fs::write(&file, newer).unwrap();
    h.state_mut().state.project_input = "/approvals push allow".into();
    h.run_steps(1);
    h.get_by_label("Send").click();
    assert!(wait(&mut h, |a| a.state.toasts.iter().any(|(t, _)| t.starts_with("Couldn't change the approvals:"))), "says it wasn't saved");
    assert!(h.state().workspace.as_ref().unwrap().manifest.approvals.is_empty(), "the menu shows what's kept, not what was asked");
}

#[test]
fn a_question_about_the_build_is_answered_without_building() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    let root = ws.root.clone();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    h.run_steps(2);
    let feed_before = h.state().state.feed.len();
    // /btw makes it a question, whatever the switch says.
    h.state_mut().state.project_input = "/btw where are the latest files".into();
    h.run_steps(1);
    h.get_by_label("Send").click();
    h.run_steps(2);
    let asked = h.state().asked.get(&root).cloned().unwrap_or_default();
    assert_eq!(asked.len(), 1);
    assert_eq!(asked[0].after, feed_before, "it shows where it was asked");
    assert_eq!(asked[0].question, "where are the latest files");
    assert!(h.state().state.project_input.is_empty(), "the box is cleared");
    assert_eq!(h.state().state.feed.len(), feed_before, "nothing joined the build's conversation");
    assert!(!h.state().runs.is_busy(&root), "no build started");
    // This test engine has no AI layer: the card says why there's no answer.
    assert!(wait(&mut h, |a| a.asked.get(&root).is_some_and(|l| l[0].answer.is_some())));
    h.run_steps(2);
    h.get_by_label("where are the latest files");
    // It folds away and opens again.
    assert!(h.query_by_label("Show the answer").is_none());
    h.get_by_label("Hide the answer").click();
    h.run_steps(2);
    h.get_by_label("Show the answer").click();
    h.run_steps(2);
    h.get_by_label("Hide the answer");
    // The switch makes every message a question.
    h.get_by_label("Just ask").click();
    h.run_steps(2);
    assert!(h.state().state.just_ask);
    // A mistyped command stays in the box, whatever the switch says.
    h.state_mut().state.project_input = "/bwt where is the icon".into();
    h.run_steps(1);
    h.get_by_label("Send").click();
    h.run_steps(2);
    assert_eq!(h.state().state.project_input, "/bwt where is the icon");
    assert_eq!(h.state().asked[&root].len(), 1);
    assert_eq!(h.state().state.feed.len(), feed_before);
    assert!(!h.state().runs.is_busy(&root));
}

/// #1695: a project built by an agent that isn't asked questions (Codex) says so before a question
/// is sent, and the question stays in the box.
#[test]
fn a_question_the_builder_cannot_answer_is_refused_before_it_is_sent() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    ws.manifest.builder = Some("Codex".into());
    let root = ws.root.clone();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.backends =
            vec![BackendConfig { name: "Codex".into(), kind: BackendKind::AgentCli, model: "codex".into(), base_url: None, ssh_host: None, enabled: true }];
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    h.run_steps(2);
    h.state_mut().state.project_input = "/btw where are the latest files".into();
    h.run_steps(1);
    h.get_by_label("Send").click();
    h.run_steps(2);
    assert!(h.state().state.toasts.iter().any(|(t, err)| *err && t.starts_with("Codex can't be kept to only reading")), "{:?}", h.state().state.toasts);
    assert_eq!(h.state().state.project_input, "/btw where are the latest files", "it stays in the box");
    assert!(h.state().asked.get(&root).is_none_or(Vec::is_empty), "nothing was asked");

    // #3102: with an AI for chat that can answer (a local server, no key), that one is asked.
    let local = BackendConfig {
        name: "Local".into(),
        kind: BackendKind::OpenaiCompatible,
        model: "test".into(),
        base_url: Some("http://127.0.0.1:9/v1".into()),
        ssh_host: None,
        enabled: true,
    };
    h.state_mut().backends.push(local);
    h.state_mut().state.backend = Some("Local".into());
    // Not while its key is missing: the question stays in the box.
    h.state_mut().missing_key.insert("Local".into());
    h.run_steps(1);
    h.get_by_label("Send").click();
    h.run_steps(2);
    assert_eq!(h.state().state.project_input, "/btw where are the latest files", "it stays in the box");
    h.state_mut().missing_key.clear();
    h.run_steps(1);
    h.get_by_label("Send").click();
    h.run_steps(2);
    assert_eq!(h.state().state.project_input, "", "it was sent");
    assert_eq!(h.state().asked.get(&root).map(Vec::len), Some(1));
}

#[test]
fn a_long_answer_scrolls_with_the_conversation_and_comes_back_after_a_restart() {
    use craft_anything_engine::questions::{self, AskedQuestion};
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    let long = (0..120).map(|n| format!("Line {n} of a long answer.")).collect::<Vec<_>>().join("\n\n");
    questions::add(&ws, AskedQuestion::new("how does it all work".into(), long, true, "Claude".into(), None, 0)).unwrap();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.screen = Screen::Home;
        a.open_workspace(ws);
        a
    });
    h.run_steps(3);
    let bottom = h.ctx.content_rect().bottom();
    assert!(h.get_by_label("Ask for a change").rect().bottom() <= bottom, "the prompt box is on the screen");

    // Kept from before, it starts folded; the question shows and the answer doesn't.
    h.get_by_label("how does it all work");
    assert!(h.query_by_label("Hide the answer").is_none());
    h.get_by_label("Show the answer").click();
    h.run_steps(3);
    h.get_by_label("Hide the answer");
    assert!(h.get_by_label("Ask for a change").rect().bottom() <= bottom, "opening it doesn't push the prompt box off the screen");
}

#[test]
fn website_choice_stays_picked_while_the_address_is_empty() {
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(3);
    h.get_by_label("A website").click();
    // Several frames: the field used to vanish on the frame after the click.
    for _ in 0..3 {
        h.run_steps(2);
        assert!(h.state().state.make.editing_url);
        h.get_by_label("Type the website's address:");
        // A website is looked at as a visitor sees it, or read in Deep mode: asked.
        h.get_by_label("How closely may Craft Anything look at it?");
    }
    h.get_by_label("Start fresh").click();
    h.run_steps(3);
    assert!(!h.state().state.make.editing_url);
    // Nothing to look at: the choice stays in view, dimmed, and says when it applies.
    h.get_by_label("How closely may Craft Anything look at it?");
    h.get_by_label("This applies once you choose something to recreate above.");
    let deep = h.state().settings.deep_mode;
    h.get_by_label("Deep").click();
    h.run_steps(2);
    assert_eq!(h.state().settings.deep_mode, deep, "a dimmed tile changes nothing");
    assert!(h.query_by_label("Type the website's address:").is_none());
}

/// A website typed on Make can be signed in to from there (`web_site_sign_in`), one sign-in at a
/// time, and Start waits until it's over.
#[test]
fn a_website_is_signed_in_to_from_make() {
    let store = tempfile::tempdir().unwrap();
    let store_dir = store.path().to_path_buf();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        // No browser here: only the path set (not there) and an empty engine store are looked at,
        // so the sign-in fails at once, as on a computer without one, and no window opens. The
        // app hands its settings to the session, so both get them.
        let engines = &mut a.settings.engines;
        engines.only_configured = true;
        engines.store_dir = Some(store_dir);
        engines.tools.chromium = Some("/nowhere/chromium".into());
        a.engine.session().settings.engines = a.settings.engines.clone();
        a
    });
    h.run_steps(3);
    h.get_by_label("A website").click();
    h.run_steps(2);
    assert!(h.query_by_label("Sign in to this site").is_none(), "no address yet");
    h.state_mut().state.make.url = "two words.com".into();
    h.run_steps(2);
    assert!(h.query_by_label("Sign in to this site").is_none(), "not an address a sign-in can be saved for");
    h.state_mut().state.make.url = "example.com".into();
    h.state_mut().state.make.request = "Recreate this website".into();
    h.run_steps(2);
    h.get_by_label("Sign in to this site").click();
    h.run_steps(1);
    assert!(h.state().signing_in.is_some(), "the sign-in started");
    assert!(wait(&mut h, |a| a.signing_in.is_none()), "and ended");
    assert!(
        h.state().state.toasts.iter().any(|(t, err)| *err && t.starts_with("example.com: Couldn't sign in to the site.") && t.contains("chromium")),
        "{:?}",
        h.state().state.toasts
    );
    h.run_steps(2);
    h.get_by_label("Sign in to this site");

    // Not while a new project is being made: its build would study the site before the sign-in ends.
    h.state_mut().creating = Some(u64::MAX);
    h.run_steps(2);
    h.get_by_label("Sign in to this site").click();
    h.run_steps(1);
    assert!(h.state().signing_in.is_none(), "no sign-in while a project is made");
    h.state_mut().sign_in_to_site("https://example.com");
    assert!(h.state().signing_in.is_none(), "nor from elsewhere");
    h.state_mut().creating = None;

    // While a sign-in window is open: no second one, a way to stop waiting, and Start waits.
    h.state_mut().signing_in = Some(u64::MAX);
    h.run_steps(2);
    assert!(h.query_by_label("Sign in to this site").is_none());
    h.get_by_label("Stop waiting");
    h.get_by_label("Start").click();
    h.run_steps(2);
    assert!(h.state().creating.is_none(), "nothing starts before the sign-in is over");
    assert_eq!(h.state().state.screen, Screen::Home);
    // Nor from the other ways a start is reached (a builder picked, an engine got).
    h.state_mut().start_make();
    h.run_steps(1);
    assert!(h.state().creating.is_none());
    assert!(h.state().state.toasts.iter().any(|(t, _)| t == "Finish signing in to the site first."), "{:?}", h.state().state.toasts);
    // The way out stays while the address changes or another kind of original is picked.
    h.state_mut().state.make.url.clear();
    h.run_steps(2);
    h.get_by_label("Stop waiting");
    h.get_by_label("Start fresh").click();
    h.run_steps(2);
    h.get_by_label("Stop waiting");
    assert!(h.query_by_label("Sign in to this site").is_none());
}

/// Make says when a sign-in is already saved for the site and forgets it on request
/// (`web_site_sign_out`); an address found only in the request offers the same.
#[test]
fn make_says_a_sign_in_is_saved_and_forgets_it() {
    use craft_anything_engine::Session;
    use craft_anything_engine::tools::site_sign_in;
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().to_path_buf();
    let mut h = harness(move || {
        let engine = demo::engine(Mode::Beginner, true);
        {
            // Sign-ins are kept in the session's config folder: never the person's own here.
            let mut session = engine.session();
            *session = Session::isolated(&root);
            (session.settings.mode, session.settings.first_run_done, session.settings.language) = (Mode::Beginner, true, "en".into());
            // A saved sign-in for the site, as web_site_sign_in leaves it.
            let key = site_sign_in::site_key("https://example.com").unwrap();
            let saved = site_sign_in::sign_ins_dir(&session).join(&key);
            std::fs::create_dir_all(saved.join("profile/Default")).unwrap();
            std::fs::write(saved.join("sign-in.json"), serde_json::json!({"version": 1, "site": key, "saved_at": 1}).to_string()).unwrap();
            assert!(site_sign_in::saved(&session, &key).is_some(), "the fixture must look like a saved sign-in");
        }
        demo::app(engine)
    });
    h.run_steps(3);
    // Only the request names the site: nothing picked, nothing typed.
    h.state_mut().state.make.request = "Recreate https://example.com/shop with darker colours".into();
    h.run_steps(2);
    h.get_by_label("From your request: example.com/shop");
    h.get_by_label("A sign-in is saved for this site, and studies of it use it.");
    h.get_by_label("Sign in to this site");
    h.get_by_label("Forget the saved sign-in").click();
    h.run_steps(1);
    assert!(
        wait(&mut h, |a| a.state.toasts.iter().any(|(t, err)| !*err && t.starts_with("example.com/shop: ") && t.contains("Forgot the saved sign-in"))),
        "{:?}",
        h.state().state.toasts
    );
    let gone = {
        let session = h.state().engine.session();
        site_sign_in::saved(&session, &site_sign_in::site_key("https://example.com").unwrap()).is_none()
    };
    assert!(gone, "the saved sign-in was deleted");
    h.run_steps(2);
    h.get_by_label("Does the site show more once you're signed in?");
    assert!(h.query_by_label("Forget the saved sign-in").is_none(), "nothing left to forget");

    // A typed address is the one used; the request's isn't named.
    h.state_mut().state.make.url = "example.org".into();
    h.run_steps(2);
    assert!(h.query_by_label_contains("From your request:").is_none());
    h.get_by_label("Sign in to this site");
}

/// Make's Simple / Advanced switch changes the app's mode and keeps the screen and the draft (#1286).
#[test]
fn the_make_card_switches_simple_and_advanced_and_keeps_the_draft() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.make.request = "a calculator".into();
        a
    });
    h.run_steps(3);
    // Simple mode's title bar has no mode switch: Make offers it beside the ways in.
    h.get_by_label("Mode");
    h.get_by_label("Advanced").click();
    h.run_steps(3);
    assert_eq!(h.state().settings.mode, Mode::Experienced);
    assert_eq!(h.state().state.make.request, "a calculator", "the draft stays");
    assert_eq!(h.state().state.screen, Screen::Home, "Make stays in view instead of the workbench");
    h.get_by_label("What do you want to recreate?");
    // Back from the card's own switch: the title bar now has one too, higher up.
    h.query_all_by_label("Simple").max_by(|a, b| a.rect().top().total_cmp(&b.rect().top())).unwrap().click();
    h.run_steps(3);
    assert_eq!(h.state().settings.mode, Mode::Beginner);
    assert_eq!(h.state().state.make.request, "a calculator");
}

/// At the app's smallest window the Simple / Advanced switch moves under the ways in, inside the
/// window (#1286).
#[test]
fn the_make_mode_switch_stays_inside_the_narrowest_window() {
    // The app's smallest window (main.rs): the switch moves under the ways in instead of off the edge.
    let mut h = harness_sized(egui::vec2(760.0, 520.0), || demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(3);
    let door = h.get_by_label("Just look inside").rect();
    let advanced = h.get_by_label("Advanced").rect();
    assert!(advanced.right() <= 760.0, "the switch ends at {} in a 760-point window", advanced.right());
    assert!(advanced.top() >= door.bottom(), "on its own line below the ways in");

    // Review of #1286: the room the switch needs is measured (so a longer translation moves it
    // down sooner), not a fixed width. At every width it's beside the ways in or below them,
    // never over them, and inside the window.
    for width in [1600.0, 1280.0, 1100.0, 1000.0, 900.0] {
        let mut h = harness_sized(egui::vec2(width, 820.0), || demo::app(demo::engine(Mode::Beginner, true)));
        h.run_steps(3);
        let door = h.get_by_label("Just look inside").rect();
        let (simple, advanced) = (h.get_by_label("Simple").rect(), h.get_by_label("Advanced").rect());
        let mode = h.get_by_label("Mode").rect();
        for part in [simple, advanced, mode] {
            assert!(!part.intersects(door), "at {width}: {part:?} overlaps the ways in at {door:?}");
            assert!(part.left() >= 0.0 && part.right() <= width, "at {width}: {part:?} leaves the window");
        }
    }
}

/// A project in `projects` that was built before: one checked round per entry of `minutes`, each
/// run by `ran_by` (none: recorded before rounds kept it) and reporting `cost` (the coding agent's
/// own estimate) when there is one. `builder` is the one the person picked (none: Automatic).
fn built_before(
    projects: &std::path::Path,
    name: &str,
    target: craft_anything_engine::workspace::TargetRef,
    builder: Option<&str>,
    ran_by: Option<&str>,
    minutes: &[u64],
    cost: Option<f64>,
) {
    use craft_anything_engine::workspace::Workspace;
    use craft_anything_engine::workspace::rounds::{self, RoundEnd, RoundRecord, RoundUsage};
    std::fs::create_dir_all(projects).unwrap();
    let mut ws = Workspace::create(projects, name, "Make it", target).unwrap();
    ws.set_person(|m| m.builder = builder.map(str::to_string)).unwrap();
    let mut start = 1_000_000_u64;
    for m in minutes {
        let mut usage = RoundUsage::default();
        usage.add_turn(100, 100, false, cost, true);
        let ended_ms = start + m * 60_000;
        let r = RoundRecord {
            round: 0,
            started_ms: start,
            ended_ms,
            ended: RoundEnd::Checked,
            builder_worked: true,
            usage,
            files: None,
            files_not_counted: None,
            check: None,
            changes: None,
            next: Vec::new(),
            builder: ran_by.map(str::to_string),
            request_started_ms: None,
        };
        rounds::record(&ws.root, r).unwrap();
        start = ended_ms;
    }
}

/// The text of the label on screen that contains `needle`, as read aloud.
fn label_with(h: &Harness<'static, CraftApp>, needle: &str) -> Option<String> {
    h.query_by(|n| n.role() == egui::accesskit::Role::Label && n.value().is_some_and(|v| v.contains(needle))).and_then(|n| n.accesskit_node().value())
}

/// The estimate's first line under Start ("Usually …" or "Took … last time"), as read aloud.
fn estimate_line(h: &Harness<'static, CraftApp>) -> Option<String> {
    h.query_by(|n| n.role() == egui::accesskit::Role::Label && n.value().is_some_and(|l| l.starts_with("Usually ") || l.starts_with("Took ")))
        .and_then(|n| n.accesskit_node().value())
}

/// A demo app on Make whose projects folder holds earlier builds: three websites that reported a
/// cost (one the person had Claude build, recorded before rounds named their builder; one left on
/// Automatic whose rounds Claude ran; one whose rounds Codex ran), and one thing made from scratch
/// that reported none. A second AI, "Other", can be chosen to build.
fn make_with_history() -> CraftApp {
    use craft_anything_engine::workspace::TargetRef;
    let engine = demo::engine(Mode::Beginner, true);
    let projects = engine.session().settings.projects_dir();
    let site = || TargetRef::Website { url: "https://example.com".into() };
    built_before(&projects, "Bakery", site(), Some("Claude"), None, &[30, 20], Some(1.2));
    built_before(&projects, "Florist", site(), None, Some("Claude"), &[90], Some(4.0));
    built_before(&projects, "Bistro", site(), None, Some("Codex"), &[60], Some(2.0));
    built_before(&projects, "Snake", TargetRef::None, None, None, &[15], None);
    let mut a = demo::app(engine);
    a.backends.push(BackendConfig {
        name: "Other".into(),
        kind: BackendKind::Anthropic,
        model: "claude-opus-5-5".into(),
        base_url: None,
        ssh_host: None,
        enabled: true,
    });
    a.state.screen = Screen::Home;
    a.state.make.request = "A recipe box".into();
    a
}

/// Make tells roughly how long and what a build like this costs, from earlier builds on this
/// computer, names what it rests on, and changes with the kind of thing and the builder.
#[test]
fn make_estimates_a_build_from_earlier_builds_and_follows_the_choices() {
    let mut h = harness(make_with_history);
    settle(&mut h);
    // From scratch: one earlier build, which reported no price.
    let fresh = estimate_line(&h).expect("an estimate under Start");
    assert!(fresh.chars().any(|c| c.is_ascii_digit()), "{fresh}");
    assert!(label_with(&h, "Cost not known").is_some(), "no price was reported: no cost");
    assert!(label_with(&h, "from-scratch").is_some(), "it names what it rests on");

    // A website: built before, with a cost.
    h.state_mut().state.make.url = "example.com".into();
    settle(&mut h);
    let website = estimate_line(&h).expect("an estimate for a website");
    assert_ne!(website, fresh, "another kind, another estimate");
    // The agent's own figure: called an estimate, and so not also "about".
    let cost = label_with(&h, "(estimate)").expect("the websites reported a cost");
    assert!(cost.contains('$') && !cost.contains("about"), "{cost}");
    // Left on Automatic, it asks for the AI Automatic builds with (Claude): the website the person
    // had Claude build and the one Automatic built with Claude, not Codex's.
    assert!(h.state().state.make.ai.is_none(), "Make is on Automatic");
    let by_claude = label_with(&h, "earlier website build").expect("the basis");
    assert!(by_claude.contains("2 earlier") && by_claude.contains("Claude"), "Claude's two websites: {by_claude}");

    // Another builder: none of the websites was built by it, so every website build counts, and
    // no builder is named.
    h.state_mut().state.make.ai = Some("Other".into());
    settle(&mut h);
    let any_builder = label_with(&h, "earlier website build").expect("the basis");
    assert_ne!(any_builder, by_claude, "another builder, another basis");
    assert!(any_builder.contains("3 earlier"), "every website: {any_builder}");
    assert!(!any_builder.contains("Other") && !any_builder.contains("Claude") && !any_builder.contains("Codex"), "{any_builder}");
}

/// With nothing built on this computer there is no estimate, and no number pretends to be one.
#[test]
fn make_says_there_is_no_estimate_without_history() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.screen = Screen::Home;
        a.state.make.request = "A recipe box".into();
        a
    });
    settle(&mut h);
    let words = label_with(&h, "No estimate yet").expect("it says there is none");
    assert!(!words.chars().any(|c| c.is_ascii_digit()), "{words}");
    assert!(estimate_line(&h).is_none(), "no time is given");
}

/// At the smallest window and 200% the estimate sits under Start, never pushing it away; Start and
/// the limits' button stay reachable, Tab goes from Start to that button, and it opens the limits.
#[test]
fn make_keeps_start_reachable_with_the_estimate_at_200_percent() {
    let mut h = harness_sized(egui::vec2(760.0, 520.0), make_with_history);
    h.ctx.set_zoom_factor(2.0);
    h.run_steps(2);
    settle(&mut h);
    let viewport = h.ctx.content_rect();
    // Scrolled to, each is in view from top to bottom. (Across, the whole Make page is wider than
    // this window at 200%, its ways in included, which this change doesn't touch.)
    for label in ["Start", "Change limits"] {
        h.get_by_role_and_label(egui::accesskit::Role::Button, label).scroll_to_me();
        h.run_steps(3);
        let rect = h.get_by_role_and_label(egui::accesskit::Role::Button, label).rect();
        assert!(viewport.y_range().contains(rect.top()) && viewport.y_range().contains(rect.bottom()), "{label} at {rect:?} is outside {viewport:?}");
    }
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Start").scroll_to_me();
    h.run_steps(3);
    let start = h.get_by_role_and_label(egui::accesskit::Role::Button, "Start").rect();
    let built_by = h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "Built by").rect();
    assert!(!start.intersects(built_by), "Start moves under Built by rather than over it: {start:?}, {built_by:?}");
    let line = h.query_by(|n| n.role() == egui::accesskit::Role::Label && n.value().is_some_and(|l| l.starts_with("Took "))).expect("the estimate").rect();
    assert!(line.top() >= start.bottom(), "the estimate is under Start: {line:?}, {start:?}");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "Start").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(egui::accesskit::Role::Button, "Change limits").is_focused(), "Tab goes from Start to the limits");
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    let s = &h.state().state;
    assert!(s.settings_open && s.settings_tab == craft_anything_ui_egui::state::SettingsTab::Builds, "the limits a new build uses are in Settings → Builds");
}

/// Switching modes changes what is shown, not how big it is: both use the type scale's sizes.
#[test]
fn simple_and_advanced_use_the_same_text_sizes() {
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(3);
    // Every text style (Body, Small, Button, Heading, Monospace) and all of egui's spacing:
    // padding, gaps, control sizes and margins.
    let sizes = |h: &Harness<'static, CraftApp>| {
        let style = h.ctx.global_style();
        (style.text_styles.clone(), style.spacing.clone())
    };
    let simple = sizes(&h);
    let body = simple.0.get(&egui::TextStyle::Body).map(|f| f.size);
    assert_eq!(body, Some(craft_anything_ui_egui::theme::BODY), "body text is the scale's BODY");
    assert_eq!(simple.0.len(), 5, "the five text styles are all set: {:?}", simple.0.keys());
    h.state_mut().set_mode(Mode::Experienced);
    h.run_steps(3);
    assert_eq!(sizes(&h), simple, "Advanced draws text and controls at the same sizes");
    // Review of #1236: back again after the theme and the zoom changed in Advanced. The theme is
    // applied again, the zoom stays the person's, and the sizes still match.
    h.state_mut().settings.theme = "studio-light".into();
    h.ctx.set_zoom_factor(1.5);
    h.run_steps(3);
    assert_eq!(sizes(&h), simple, "another theme keeps the sizes");
    h.state_mut().set_mode(Mode::Beginner);
    h.run_steps(3);
    assert_eq!(sizes(&h), simple, "Simple again, after a theme and zoom change, draws at the same sizes");
    assert_eq!(h.ctx.zoom_factor(), 1.5, "switching modes leaves the zoom as it was");
    h.ctx.set_zoom_factor(1.0);
    h.run_steps(2);
    // Larger text is zoom's job now, and the Mode row says how.
    h.state_mut().state.settings_open = true;
    h.run_steps(3);
    h.get_by_label_contains("Text bigger or smaller: Ctrl/⌘ + and Ctrl/⌘ −. Ctrl/⌘ 0 resets it.");
}

#[test]
fn mode_switch_and_deep_toggle() {
    let store = tempfile::tempdir().unwrap();
    let empty = store.path().to_path_buf();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.settings.engines.store_dir = Some(empty);
        a.settings.engines.only_configured = true;
        a
    });
    h.run_steps(3);
    // Simple mode: the switch is in Settings (and on Make, so look from another screen).
    h.state_mut().state.screen = Screen::Ask;
    h.state_mut().state.settings_open = true;
    h.run_steps(3);
    h.get_by_label("Advanced").click();
    h.run_steps(4);
    h.state_mut().state.settings_open = false;
    h.run_steps(3);
    assert_eq!(h.state().settings.mode, Mode::Experienced);
    // The setting reaches the engine's session (it's what tools check).
    assert!(wait(&mut h, |a| a.engine.try_session().is_some_and(|s| s.settings.mode == Mode::Experienced)));
    h.state_mut().set_deep(true);
    assert!(wait(&mut h, |a| a.engine.try_session().is_some_and(|s| s.settings.deep_mode && !s.clean_room())));
    h.run_steps(2);
    // No Ghidra in the store: Deep mode offers it first. (Hover first, as a mouse does: the
    // dialog's button only takes a click once the pointer has been over it for a frame.)
    h.get_by_label("Not now").hover();
    h.run_steps(2);
    h.get_by_label("Not now").click();
    h.run_steps(3);
    assert_eq!(h.state().state.modal, None, "Not now closes it");
    h.get_by_label("Simple").click();
    h.run_steps(3);
    assert_eq!(h.state().settings.mode, Mode::Beginner);
}

#[test]
fn a_failure_with_a_log_offers_to_open_it_and_one_without_does_not() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_ask(&mut a);
        a.state.chat = vec![ChatItem::Error { message: "It failed.".into(), remediation: Some("ssh printed: no".into()), log: None }];
        a
    });
    h.run_steps(4);
    h.get_by_label_contains("ssh printed: no");
    assert!(h.query_by_label("Open log").is_none());
    h.state_mut().state.chat = vec![ChatItem::Error { message: "It failed.".into(), remediation: None, log: Some("/tmp/agent.log".into()) }];
    h.run_steps(4);
    h.get_by_label("Open log");
}

#[test]
fn ask_screen_renders_every_chat_item_and_consent_answers() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_ask(&mut a);
        a
    });
    h.run_steps(4);
    h.get_by_label("Show me the proof");
    h.get_by_label("Don't allow").click();
    h.run_steps(3);
    let answered = h.state().state.chat.iter().any(|i| matches!(i, ChatItem::Consent { answer: Some(_), .. }));
    assert!(answered);
}

#[test]
fn asking_without_ai_runs_the_built_in_engines() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::deep(&mut a);
        a.state.backend = None;
        a.state.screen = Screen::Ask;
        a
    });
    h.run_steps(3);
    h.state_mut().send("What does this program do?", true);
    // A first-look tool always exists (core_session_show at worst); its answer and the call to
    // action arrive without blocking the UI.
    assert!(wait(&mut h, |a| a.state.chat.iter().any(|i| matches!(i, ChatItem::AddBrain))));
    h.run_steps(2);
    h.get_by_label("Add a brain").click();
    h.run_steps(2);
    assert!(h.state().state.settings_open);
}

/// An AI that is turned off, picked in the titlebar: the chat says which one and that it is off. The
/// built-in engines don't answer as though none were set up — that is the test above, where the
/// backend is None.
#[test]
fn asking_an_ai_that_is_turned_off_says_so_instead_of_looking_alone() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::deep(&mut a);
        for (name, enabled) in [("On", true), ("Off", false)] {
            let config = BackendConfig {
                name: name.into(),
                kind: BackendKind::OpenaiCompatible,
                model: "m".into(),
                base_url: Some("http://127.0.0.1:9/v1".into()),
                ssh_host: None,
                enabled,
            };
            a.hub.add_backend(config, None).unwrap();
        }
        a.state.backend = Some("Off".into());
        a.state.screen = Screen::Ask;
        a
    });
    h.run_steps(3);
    h.state_mut().send("What does this program do?", true);
    h.run_steps(6);
    let (said, add) = {
        let chat = &h.state().state.chat;
        (
            chat.iter().any(|i| matches!(i, ChatItem::Error { message, .. } if message.contains("Off") && message.contains("turned off"))),
            chat.iter().any(|i| matches!(i, ChatItem::AddBrain)),
        )
    };
    assert!(said, "the chat says which AI is turned off");
    assert!(!add, "an AI is set up, so there is nothing to add");
}

fn disabled_chat_app(mode: Mode) -> CraftApp {
    let mut app = demo::app(demo::engine(mode, true));
    demo::deep(&mut app);
    for (name, enabled) in [("Chat off", false), ("Chat ready", true), ("Other off", false)] {
        app.hub
            .add_backend(
                BackendConfig {
                    name: name.into(),
                    kind: BackendKind::OpenaiCompatible,
                    model: "example-model".into(),
                    base_url: Some("http://127.0.0.1:9/v1".into()),
                    ssh_host: None,
                    enabled,
                },
                None,
            )
            .unwrap();
    }
    app.backends = app.hub.backends();
    app.state.backend = Some("Chat off".into());
    app.state.input = "Keep this question while I choose an AI".into();
    app.state.screen = if mode == Mode::Beginner { Screen::Ask } else { Screen::Workbench };
    app
}

#[test]
fn disabled_chat_recovery_can_turn_on_the_saved_ai_without_sending_the_draft() {
    for mode in [Mode::Beginner, Mode::Experienced] {
        let mut h = harness(move || disabled_chat_app(mode));
        h.run_steps(4);
        h.get_by_label("Chat off is turned off. Turn it on or choose another AI.");
        assert!(h.query_by_label("Send").is_none());
        h.get_by_label("Ask a question").click();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(h.state().state.input, "Keep this question while I choose an AI");
        assert!(h.state().state.chat.is_empty());

        h.get_by_label("Turn on").click();
        assert!(wait(&mut h, |app| app.backends.iter().any(|b| b.name == "Chat off" && b.enabled)));
        h.run_steps(3);
        assert!(h.state().hub.backends().iter().any(|b| b.name == "Chat off" && b.enabled));
        assert_eq!(h.state().state.backend.as_deref(), Some("Chat off"));
        assert_eq!(h.state().state.input, "Keep this question while I choose an AI");
        assert!(h.state().state.chat.is_empty(), "turning on does not send a model request");
        assert!(h.query_by_value("Choose another AI").is_none());
        h.get_by_label("Send");
    }
}

#[test]
fn disabled_chat_recovery_offers_enabled_choices_and_keeps_the_question() {
    let mut h = harness(|| disabled_chat_app(Mode::Beginner));
    h.run_steps(4);
    h.get_by_value("Choose another AI").click();
    h.run_steps(2);
    assert!(h.query_by_label("Other off").is_none(), "the recovery menu only offers enabled AIs");
    h.get_by_label("Chat ready").click();
    h.run_steps(3);
    assert_eq!(h.state().state.backend.as_deref(), Some("Chat ready"));
    assert_eq!(h.state().state.input, "Keep this question while I choose an AI");
    assert!(!h.state().hub.backends().iter().find(|b| b.name == "Chat off").unwrap().enabled);
    assert!(h.state().state.chat.is_empty());
    assert!(h.query_by_label("Turn on").is_none());
    h.get_by_label("Send");
}

#[test]
fn disabled_chat_recovery_can_choose_the_builtin_engines() {
    let mut h = harness(|| disabled_chat_app(Mode::Beginner));
    h.run_steps(4);
    h.get_by_value("Choose another AI").click();
    h.run_steps(2);
    h.get_by_label("No AI (built-in engines only)").click();
    h.run_steps(3);
    assert!(h.state().state.backend.is_none());
    assert_eq!(h.state().state.input, "Keep this question while I choose an AI");
    assert!(h.state().state.chat.is_empty());
    assert!(h.query_by_label("Turn on").is_none());
    h.get_by_label("Send");
}

#[test]
fn enabled_chat_and_builtin_engines_do_not_offer_recovery() {
    for selected in [Some("Chat ready".to_string()), None] {
        let mut h = harness(move || {
            let mut app = disabled_chat_app(Mode::Beginner);
            app.state.backend = selected;
            app
        });
        h.run_steps(4);
        assert!(h.query_by_value("Choose another AI").is_none());
        assert!(h.query_by_label("Turn on").is_none());
        h.get_by_label("Send");
    }
}

#[test]
fn opening_a_file_lands_on_ask_with_a_first_look() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("tiny-program");
    std::fs::write(&path, demo::sample_program()).unwrap();
    let mut h = harness(|| {
        let engine = std::sync::Arc::new(craft_anything_engine::Engine::new(craft_anything_engine::Session::new(craft_anything_engine::Settings {
            first_run_done: true,
            deep_mode: true,
            language: "en".into(),
            ..Default::default()
        })));
        demo::app(engine)
    });
    h.run_steps(2);
    h.state_mut().open_path(path.clone());
    assert!(wait(&mut h, |a| a.state.screen == Screen::Ask && a.view.active_target().is_some()));
    assert_eq!(h.state().settings.recent.first(), Some(&path));
    assert!(wait(&mut h, |a| a.state.chat.len() >= 2), "the first look arrives");
}

#[test]
fn a_picked_game_shows_what_its_made_of_and_can_be_asked_about() {
    let d = tempfile::tempdir().unwrap();
    let game = d.path().join("Game");
    let names = br#"{"names": ["Assembly-CSharp.dll", "FishNet.Runtime.dll", "UnityEngine.CoreModule.dll"]}"#;
    for (rel, bytes) in [
        ("Game.exe", &b"MZ"[..]),
        ("GameAssembly.dll", b"MZ"),
        ("Game_Data/globalgamemanagers", b"\0\0\0\0\x16\0\x002022.3.62f2\0\0junk"),
        ("Game_Data/ScriptingAssemblies.json", names),
    ] {
        let p = game.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, bytes).unwrap();
    }
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::deep(&mut a);
        a.state.screen = Screen::GameFiles;
        a
    });
    h.run_steps(2);
    craft_anything_ui_egui::game_files::folder_picked(h.state_mut(), game.clone());
    assert!(wait(&mut h, |a| a.state.game.profile.is_some()), "the game is looked at");
    h.run_steps(2);
    h.get_by_label("Unity 2022.3.62f2");
    h.get_by_label("FishNet");
    // Asking opens the game in the chat, whose first look says what it's made of.
    h.get_by_label("Ask about this game").click();
    assert!(wait(&mut h, |a| a.state.screen == Screen::Ask && a.view.active_target().is_some()));
    assert!(wait(&mut h, |a| format!("{:?}", a.state.chat).contains("FishNet (multiplayer)")), "{:?}", h.state().state.chat);
}

#[test]
fn opening_a_missing_file_is_a_calm_error() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::deep(&mut a);
        a
    });
    h.run_steps(2);
    h.state_mut().open_path(std::path::PathBuf::from("/definitely/not/here.exe"));
    assert!(wait(&mut h, |a| a.state.toasts.iter().any(|(_, err)| *err)));
}

#[test]
fn clean_room_asks_for_deep_mode_instead_of_opening_a_file() {
    use craft_anything_ui_egui::state::Modal;
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(2);
    h.state_mut().open_path(std::path::PathBuf::from("/samples/tool.exe"));
    assert!(wait(&mut h, |a| a.state.modal == Some(Modal::DeepMode)), "Clean room never opens the original");
    h.run_steps(2);
    assert!(!h.state().state.toasts.iter().any(|(_, err)| *err), "no error, a question");
    h.get_by_label("Looking inside needs Deep mode");
    // Hover first, as a mouse does: a dialog's button takes a click once the pointer was over it.
    h.get_by_label("Not now").hover();
    h.run_steps(2);
    h.get_by_label("Not now").click();
    h.run_steps(3);
    assert_eq!(h.state().state.modal, None);
    assert!(!h.state().settings.deep_mode);
    // The Game files screen asks the same before anything is picked.
    h.state_mut().state.screen = Screen::GameFiles;
    h.run_steps(3);
    assert!(h.query_by_label("Pick a game's folder").is_none());
    h.get_by_label("Turn on Deep mode").click();
    h.run_steps(3);
    assert!(h.state().settings.deep_mode);
    h.state_mut().state.modal = None;
    h.run_steps(2);
    h.get_by_label("Pick a game's folder");
}

#[test]
fn workbench_lists_fall_back_gracefully() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_workbench(&mut a);
        a
    });
    h.run_steps(4);
    h.get_by_label("percent_key_pressed");
    for kind in RailKind::ALL {
        if kind == RailKind::Targets {
            continue;
        }
        // Every rail is backed by a registered tool for every kind of target.
        for k in [None, Some(TargetKind::Managed), Some(TargetKind::Jar), Some(TargetKind::Apk), Some(TargetKind::MachO)] {
            assert!(h.state().first_tool(kind.tools(k)).is_some(), "{kind:?} for {k:?} names no registered tool");
        }
        h.state_mut().state.lists.remove(&kind);
        h.state_mut().state.rail = kind;
        h.run_steps(2);
    }
    // Every centre tab draws (built-in hex view included) and names a real tool.
    for tab in craft_anything_ui_egui::state::CenterTab::ALL {
        assert!(tab == craft_anything_ui_egui::state::CenterTab::Result || h.state().first_tool(tab.tools()).is_some(), "{tab:?}");
        h.state_mut().state.center = tab;
        h.run_steps(2);
    }
    // The Jobs tab reads "Jobs (1)" while a list is still loading, so let them finish first.
    assert!(wait(&mut h, |a| a.jobs.running().all(|j| !j.visible)), "the lists finished loading");
    for tab in ["Inspector", "Evidence", "Unknowns", "Jobs", "Log", "Agent"] {
        h.get_by_label(tab).click();
        h.run_steps(2);
    }
}

/// #547: the console's Raw tab is there only once Settings turns it on, and shows what an agent
/// was sent and sent back, with a secret in it hidden.
#[test]
fn the_raw_tab_shows_only_when_turned_on_and_hides_secrets() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_workbench(&mut a);
        a.raw.record_sent("Claude", "What does main do?");
        a.raw.record(
            "Claude",
            &[craft_anything_ai::AgentEvent::ToolStarted {
                call_id: "c1".into(),
                tool: "native_function_pseudocode".into(),
                input: serde_json::json!({"function": "main", "api_key": "plain-value-123"}),
            }],
        );
        a
    });
    h.run_steps(4);
    assert!(h.query_by_label("Raw").is_none(), "no Raw tab until it's turned on");
    h.state_mut().state.show_raw = true;
    h.run_steps(2);
    h.get_by_label("Raw").click();
    h.run_steps(3);
    assert!(h.query_by_label_contains("What does main do?").is_some(), "the message sent is shown");
    assert!(h.query_by_label_contains("native_function_pseudocode").is_some(), "the tool call is shown");
    assert!(h.query_by_label_contains("plain-value-123").is_none(), "the secret is hidden");
    // Turning it off again leaves the tab, and the console goes back to the agent.
    h.state_mut().state.show_raw = false;
    h.run_steps(2);
    assert!(h.query_by_label("Raw").is_none());
    assert_eq!(h.state().state.bottom, craft_anything_ui_egui::state::BottomTab::Agent);
}

#[test]
fn the_agent_console_status_stays_clear_of_its_tabs_when_narrow() {
    let mut h = harness_sized(egui::vec2(1000.0, 500.0), || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_workbench(&mut a);
        a
    });
    h.run_steps(4);
    let log = h.get_by_label("Log").rect();
    let row = log.y_range();
    let status: Vec<_> = h.query_all_by_label_contains("findings").map(|n| n.rect()).filter(|r| row.contains(r.center().y)).collect();
    assert!(!status.is_empty(), "the status is on the tabs' row");
    for s in status {
        assert!(log.right() <= s.left(), "the Log tab ends at {} and the status starts at {}", log.right(), s.left());
    }
}

#[test]
fn the_agent_console_keeps_its_size() {
    // The console's history and prompt box came out 17 points taller than the panel, so the panel
    // grew by that every frame until its maximum, and then the top of its tabs was cut off.
    let mut h = harness_sized(egui::vec2(1890.0, 1025.0), || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_workbench(&mut a);
        a
    });
    h.run_steps(4);
    assert!(wait(&mut h, |a| a.jobs.running().all(|j| !j.visible)), "the lists finished loading");
    h.get_by_label("Agent").click();
    h.run_steps(2);
    let top = h.get_by_label("Agent").rect().top();
    h.run_steps(10);
    assert_eq!(h.get_by_label("Agent").rect().top(), top, "the agent console grew while nothing changed");
}

#[test]
fn the_agent_console_prompt_box_starts_tall_and_grows_inside_the_window() {
    // #942: it started one line tall, too short to read what was being typed.
    let mut h = harness_sized(egui::vec2(1920.0, 1030.0), || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_workbench(&mut a);
        a
    });
    h.run_steps(4);
    assert!(wait(&mut h, |a| a.jobs.running().all(|j| !j.visible)), "the lists finished loading");
    h.get_by_label("Agent").click();
    h.run_steps(4);
    let empty = h.get_by_label("Ask a question").rect().height();
    assert!(empty >= 50.0, "room for three lines, got {empty}");
    let hint = "Enter to send · Shift+Enter for a new line";

    // Four lines fit before the compact console starts scrolling.
    h.state_mut().state.input = ["a line"; 4].join("\n");
    h.run_steps(6);
    let (field, four_lines) = painted_draft(&h, &h.state().state.input);
    let four_line_height = field.height();
    let (tabs, below) = (h.get_by_label("Agent").rect(), h.get_by_label(hint).rect());
    assert!(field.height() > empty, "it grows as lines are added: {} after {empty}", field.height());
    assert!(four_lines.contains_rect(field), "all four lines show: {field:?} inside {four_lines:?}");
    assert!(field.top() >= tabs.bottom() && field.bottom() <= below.top(), "the field stays between the tabs and send row");

    // Past what fits it scrolls, and the console settles with its tabs and send row in the window.
    h.state_mut().state.input = ["a line"; 60].join("\n");
    h.run_steps(6);
    let (field, long_draft) = painted_draft(&h, &h.state().state.input);
    assert!(field.height() > long_draft.height(), "the long draft scrolls");
    assert!(
        (four_line_height..four_line_height * 1.125).contains(&long_draft.height()),
        "four lines plus padding fit, while a fifth line needs scrolling: {four_line_height} of text, {long_draft:?}"
    );
    let (tabs, below) = (h.get_by_label("Agent").rect(), h.get_by_label(hint).rect());
    h.run_steps(20);
    assert_eq!(h.get_by_label("Agent").rect(), tabs, "the console settles");
    assert!(tabs.top() >= 0.0 && below.bottom() <= 1030.0, "the tabs and the send row stay in the window: tabs={tabs:?}, hint={below:?}");
}

#[test]
fn the_agent_console_leaves_room_for_the_code_in_a_small_window() {
    let mut h = harness_sized(egui::vec2(1000.0, 500.0), || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_workbench(&mut a);
        a
    });
    h.run_steps(4);
    assert!(wait(&mut h, |a| a.jobs.running().all(|j| !j.visible)), "the lists finished loading");
    h.get_by_label("Agent").click();
    h.run_steps(4);
    let top = h.get_by_label("Agent").rect().top();
    assert!(top > 200.0, "the console's tabs start at {top} of 500");
}

#[test]
fn the_agent_console_opens_at_its_default_size() {
    // The first frame guessed the prompt box too short; the panel grew to fit and saved that size.
    let mut h = harness_sized(egui::vec2(1920.0, 1030.0), || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_workbench(&mut a);
        a
    });
    h.run_steps(4);
    let top = h.get_by_label("Agent").rect().top();
    assert!((750.0..765.0).contains(&top), "a 280-point console's tabs start just below 750, got {top}");

    // Dragging its top edge resizes it, and it stays that size (#942).
    let edge = egui::pos2(900.0, 750.0);
    h.hover_at(edge);
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton { pos: edge, button: egui::PointerButton::Primary, pressed: true, modifiers: egui::Modifiers::NONE });
    h.step();
    let up = edge - egui::vec2(0.0, 100.0);
    h.hover_at(up);
    h.step();
    h.input_mut().events.push(egui::Event::PointerButton { pos: up, button: egui::PointerButton::Primary, pressed: false, modifiers: egui::Modifiers::NONE });
    h.run_steps(10);
    let dragged = h.get_by_label("Agent").rect().top();
    assert!((650.0..665.0).contains(&dragged), "its edge dragged up to 650, the tabs just below it, got {dragged}");
    h.run_steps(10);
    assert_eq!(h.get_by_label("Agent").rect().top(), dragged, "it stays at that size");
}

#[test]
fn command_palette_opens_and_lists_tools() {
    let mut h = harness(|| demo::app(demo::engine(Mode::Experienced, true)));
    h.run_steps(3);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(3);
    assert!(h.state().state.palette.open);
    h.get_by_label("Session status");
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(!h.state().state.palette.open);
}

/// #584: the palette's list jumped back to the top after every scroll, because the selected row
/// asked to be scrolled into view on every frame.
#[test]
fn the_command_palette_stays_where_it_was_scrolled() {
    let mut h = harness(|| demo::app(demo::engine(Mode::Experienced, true)));
    h.run_steps(3);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.run_steps(3);
    let before = h.get_by_label("Session status").rect();
    // Over the list's first rows (this one may be below what the list shows).
    h.event(egui::Event::PointerMoved(egui::pos2(before.center().x, 250.0)));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, -300.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(20);
    let after = h.get_by_label("Session status").rect();
    assert!(after.top() < before.top() - 100.0, "it scrolled and stayed scrolled: {before:?} → {after:?}");
    // The arrow keys still bring the selection back into view.
    h.key_press(egui::Key::ArrowDown);
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(20);
    assert_eq!(h.get_by_label("Session status").rect().top(), before.top());
}

/// A stand-in model server whose every answer lists an embedding model, then `qwen3:8b`. Its
/// OpenAI-style address.
fn model_server() -> String {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for mut s in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let _ = s.read(&mut buf);
            let body = r#"{"object":"list","data":[{"id":"nomic-embed-text"},{"id":"qwen3:8b"}]}"#;
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    url
}

/// A stand-in model server that answers each path in `routes` with its body and any other request
/// with 404, as a server that doesn't know the path would. Its address, ending in `/v1`.
fn routed_model_server(routes: &'static [(&'static str, &'static str)]) -> String {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}/v1", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for mut s in listener.incoming().flatten() {
            let _ = s.set_nonblocking(false);
            let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
            // The whole header, however TCP split it.
            let (mut head, mut buf) = (Vec::new(), [0u8; 1024]);
            while !head.windows(4).any(|w| w == b"\r\n\r\n") && head.len() < 16 * 1024 {
                match s.read(&mut buf) {
                    Ok(n) if n > 0 => head.extend_from_slice(buf.get(..n).unwrap_or_default()),
                    _ => break,
                }
            }
            let head = String::from_utf8_lossy(&head);
            let path = head.split_whitespace().nth(1).unwrap_or_default();
            let (status, body) = routes.iter().find(|(route, _)| *route == path).map_or(("404 Not Found", "{}"), |(_, body)| ("200 OK", *body));
            let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    url
}

/// Settings → AI on the Custom endpoint tab, with an own server typed into the form and its
/// models listed.
fn custom_form_listing(name: &str, url: &str) -> Harness<'static, CraftApp> {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a
    });
    h.run_steps(2);
    h.state_mut().state.detect_tab = Some(craft_anything_ui_egui::detect_tabs::DetectTab::Custom);
    h.state_mut().server_form = craft_anything_ui_egui::ServerForm { name: name.into(), address: url.into(), ..Default::default() };
    assert!(wait(&mut h, |a| !a.server_form.choice.models.is_empty()), "the server's models are listed");
    h.get_by_label("Add").scroll_to_me();
    h.run_steps(3);
    h
}

/// #123, #127: the model an AI uses is changed in Settings → AI from the ones it lists.
#[test]
fn an_ais_model_is_changed_in_settings() {
    let url = model_server();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        a.hub.add_server("Box", &url, Some("nomic-embed-text"), None).unwrap();
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a
    });
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Box")));
    h.run_steps(2);
    h.get_by_label("Model: nomic-embed-text");
    h.get_by_label("Change…").click();
    assert!(wait(&mut h, |a| a.model_picker.as_ref().is_some_and(|(_, m)| m.as_deref() == Some(&["nomic-embed-text".to_string(), "qwen3:8b".into()][..]))));
    h.run_steps(2);
    // An API backend shows its saved model, never Claude Code's "default" label.
    h.get_by_value("nomic-embed-text");
    assert!(h.query_by_value("Default (its own settings)").is_none());
    h.state_mut().set_model("Box", "qwen3:8b");
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Box" && b.model == "qwen3:8b")));
    h.run_steps(2);
    h.get_by_label("Model: qwen3:8b");
    assert!(h.state().model_picker.is_none(), "the picker closes once a model is chosen");
}

#[test]
fn an_api_backends_request_rate_is_set_in_settings() {
    let mut h = harness(|| {
        let mut app = demo::app(demo::engine(Mode::Experienced, true));
        app.hub
            .add_backend(
                BackendConfig {
                    name: "Local model".into(),
                    kind: BackendKind::OpenaiCompatible,
                    model: "test".into(),
                    base_url: None,
                    ssh_host: None,
                    enabled: true,
                },
                None,
            )
            .unwrap();
        app.state.settings_open = true;
        app.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        app
    });
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |app| app.backends.iter().any(|backend| backend.name == "Local model")));
    h.get_by_label("Requests per minute").focus();
    h.run_steps(2);
    h.get_by_label("Requests per minute").type_text("120");
    h.run_steps(2);
    h.get_by_label("Apply").click();
    assert!(wait(&mut h, |app| app.backend_options.get("Local model").and_then(|options| options.requests_per_minute) == Some(120)));
}

/// R5.4: an API backend's tool list is chosen in Settings → AI, beside what Auto works out to.
#[test]
fn an_api_backends_tool_list_is_chosen_in_settings() {
    let mut h = harness(|| {
        let mut app = demo::app(demo::engine(Mode::Experienced, true));
        app.hub
            .add_backend(
                BackendConfig {
                    name: "Local model".into(),
                    kind: BackendKind::OpenaiCompatible,
                    model: "test".into(),
                    base_url: None,
                    ssh_host: None,
                    enabled: true,
                },
                None,
            )
            .unwrap();
        app.state.settings_open = true;
        app.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        app
    });
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |app| app.backends.iter().any(|backend| backend.name == "Local model")));
    h.get_by_label_contains("below a 64k window");
    h.get_by_label("Builder's tools").click();
    h.run_steps(2);
    h.get_by_label("full").click();
    assert!(wait(&mut h, |app| app.backend_options.get("Local model").and_then(|options| options.tools) == Some(craft_anything_ai::ToolList::Full)));
    // The row waits for each save (#1946 review), and takes the next choice once it's done.
    assert!(wait(&mut h, |app| app.jobs.running().next().is_none()));
    h.run_steps(2);
    h.get_by_label("Builder's tools").click();
    h.run_steps(2);
    h.get_by_label("lean").click();
    assert!(wait(&mut h, |app| app.backend_options.get("Local model").and_then(|options| options.tools) == Some(craft_anything_ai::ToolList::Lean)));
}

/// #54, #98: an AI server on another computer is added by its address in Settings → AI, with a
/// model that can chat, and the form empties once it's added.
#[test]
fn an_ai_server_is_added_by_its_address() {
    let url = model_server();
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a
    });
    h.run_steps(2);
    h.state_mut().state.detect_tab = Some(craft_anything_ui_egui::detect_tabs::DetectTab::Custom);
    h.run_steps(2);
    h.get_by_label("Custom LLM endpoint");
    h.state_mut().server_form = craft_anything_ui_egui::ServerForm { name: "Studio box".into(), address: url.clone(), ..Default::default() };
    h.run_steps(1);
    h.get_by_label("Add").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Add").click();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Studio box" && b.model == "qwen3:8b")), "added with a model that can chat");
    assert!(h.state().server_form.name.is_empty(), "the form empties once it's added");
}

/// An own server that lists only an embedding model is never added with it. The list stays on
/// Automatic (nothing is picked for the person), so Add asks the server as it did before there was
/// a list, and says it has no model that can chat.
#[test]
fn a_server_with_no_chat_model_is_not_added_from_its_list() {
    let url = routed_model_server(&[("/v1/models", r#"{"object":"list","data":[{"id":"nomic-embed-text"}]}"#)]);
    let mut h = custom_form_listing("Embed box", &url);
    let form = &h.state().server_form;
    assert_eq!(form.choice.models, ["nomic-embed-text"]);
    assert!(form.choice.chosen().is_empty(), "nothing is picked from a list with no chat model: {:?}", form.choice);
    h.get_by_label("Add").click();
    assert!(
        wait(&mut h, |a| a.state.toasts.iter().any(|(text, error)| *error && text.contains("doesn't list a model that can chat"))),
        "{:?}",
        h.state().state.toasts
    );
    assert!(h.state().server_form.connecting.is_none());
    h.state_mut().refresh_backends();
    h.run_steps(3);
    assert!(h.state().backends.iter().all(|b| b.name != "Embed box"), "it wasn't added");
    assert!(h.state().hub.config().backends.iter().all(|b| b.config.name != "Embed box"), "nothing was saved");
    assert_eq!(h.state().server_form.name, "Embed box", "what was typed is kept to fix it");
}

/// An own server's list doesn't decide its model: with nothing picked, Add uses the chat model the
/// server has loaded, not the first one it lists (asking for that one could unload the other).
/// A model the person picks from the list is used as it is.
#[test]
fn an_own_server_is_added_with_its_loaded_model_unless_one_is_picked() {
    let url = routed_model_server(&[
        ("/v1/models", r#"{"object":"list","data":[{"id":"deepseek-r1:8b"},{"id":"qwen3:8b"}]}"#),
        ("/api/ps", r#"{"models":[{"name":"qwen3:8b","model":"qwen3:8b"}]}"#),
    ]);
    let mut h = custom_form_listing("Loaded box", &url);
    assert!(h.state().server_form.choice.chosen().is_empty(), "the list starts on Automatic: {:?}", h.state().server_form.choice);
    h.get_by_label("Add").click();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Loaded box")), "{:?}", h.state().state.toasts);
    assert_eq!(
        h.state().backends.iter().find(|b| b.name == "Loaded box").map(|b| b.model.as_str()),
        Some("qwen3:8b"),
        "the loaded model, not the list's first"
    );
    // Picked by the person: that model, loaded or not.
    h.state_mut().server_form = craft_anything_ui_egui::ServerForm { name: "Picked box".into(), address: url.clone(), ..Default::default() };
    assert!(wait(&mut h, |a| !a.server_form.choice.models.is_empty()));
    h.get_by_label("Model").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Model").click();
    h.run_steps(2);
    h.get_by_label("deepseek-r1:8b").click();
    h.run_steps(2);
    assert_eq!(h.state().server_form.choice.chosen(), "deepseek-r1:8b");
    h.get_by_label("Add").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Add").click();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Picked box" && b.model == "deepseek-r1:8b")), "{:?}", h.state().state.toasts);
}

/// #1434, review of #1436: a server's chat models are chosen from its model list, and a model
/// picked there goes once the address is changed, so Add can't ask another server for it. A model
/// typed by hand stays.
#[test]
fn a_model_picked_from_a_servers_list_is_chosen_there_and_goes_with_its_address() {
    let url = routed_model_server(&[("/v1/models", r#"{"object":"list","data":[{"id":"deepseek-r1:8b"},{"id":"qwen3:8b"}]}"#)]);
    let mut h = custom_form_listing("Npu", &url);
    h.get_by_label("Model").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Model").click();
    h.run_steps(3);
    h.get_by_label("qwen3:8b").click();
    h.run_steps(3);
    assert_eq!(h.state().server_form.choice.chosen(), "qwen3:8b", "the list fills the model");
    // The address is edited: the picked model was that server's, so it goes.
    h.get_by_label("Server address").focus();
    h.run_steps(1);
    h.get_by_label("Server address").type_text("x");
    h.run_steps(3);
    assert_eq!(h.state().server_form.address, format!("{url}x"));
    assert_eq!(h.state().server_form.choice.chosen(), "", "a model picked for another address goes");
    // A model typed by hand isn't touched by an address change.
    h.state_mut().server_form.choice.typed_model = "my-own-model".into();
    h.run_steps(1);
    h.get_by_label("Server address").type_text("y");
    h.run_steps(3);
    assert_eq!(h.state().server_form.choice.typed_model, "my-own-model", "a typed model stays");
}

/// #53: an agent app installed where it isn't looked for gets its program chosen in Settings → AI,
/// and goes back to being found by its usual name.
#[test]
fn an_agent_apps_program_is_set_in_settings() {
    use craft_anything_ai::{BackendConfig, BackendKind};
    let mut h = harness(|| {
        let a = demo::app(demo::engine(Mode::Experienced, true));
        let cfg =
            BackendConfig { name: "OpenCode".into(), kind: BackendKind::AgentCli, model: "opencode".into(), base_url: None, ssh_host: None, enabled: true };
        a.hub.add_backend(cfg, None).unwrap();
        a
    });
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "OpenCode")));
    h.state_mut().state.settings_open = true;
    h.state_mut().state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
    h.run_steps(2);
    h.get_by_label("Program: found automatically");
    h.state_mut().set_agent_program("OpenCode", Some("/opt/oc/opencode".into()));
    let program = |a: &CraftApp| a.backend_options.get("OpenCode").and_then(|o| o.command.clone());
    assert!(wait(&mut h, |a| program(a).as_deref() == Some("/opt/oc/opencode")));
    h.run_steps(2);
    h.get_by_label("Program: /opt/oc/opencode");
    h.get_by_label("Find it automatically").click();
    assert!(wait(&mut h, |a| program(a).is_none()));
}

/// #721: an agent whose saved program is gone says so in Settings → AI, with the program that runs
/// in its place. A program found by its usual name has no file to save, so nothing is offered.
#[test]
fn a_saved_program_that_is_gone_is_said_in_settings() {
    use craft_anything_ai::{BackendEntry, BackendOptions};
    let dir = tempfile::tempdir().unwrap();
    let gone = dir.path().join("old-build").join("agent").display().to_string();
    let mut h = harness(move || {
        let a = demo::app(demo::engine(Mode::Experienced, true));
        // cargo stands in for the agent's usual program: it's there wherever these tests run.
        let config = BackendConfig { name: "Moved".into(), kind: BackendKind::AgentCli, model: "cargo".into(), base_url: None, ssh_host: None, enabled: true };
        a.hub.add_backend_with(BackendEntry { config, options: BackendOptions { command: Some(gone), ..Default::default() } }, None).unwrap();
        a
    });
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.program_replaced.get("Moved").is_some_and(|p| p == "cargo")));
    h.state_mut().state.settings_open = true;
    h.state_mut().state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
    h.run_steps(3);
    h.get_by_label("It isn't there any more, so cargo runs in its place.");
    assert!(h.query_by_label("Use it").is_none(), "a name on PATH isn't a file to save");
}

/// Claude Code's effort is chosen in Settings → AI, from every level Claude offers.
#[test]
fn a_claude_ais_effort_is_set_in_settings() {
    use craft_anything_ai::{BackendConfig, BackendKind, Effort};
    let mut h = harness(|| {
        let a = demo::app(demo::engine(Mode::Experienced, true));
        let cfg = BackendConfig {
            name: "Claude Code".into(),
            kind: BackendKind::AgentCli,
            model: "claude-code".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        };
        a.hub.add_backend(cfg, None).unwrap();
        a
    });
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Claude Code")));
    h.state_mut().state.settings_open = true;
    h.state_mut().state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
    h.run_steps(2);
    h.get_by_label("Effort:");
    assert!(h.state().backend_options.get("Claude Code").and_then(|o| o.effort).is_none(), "the usual level until one is chosen");
    // Chosen through the dropdown itself, which shows the level in use.
    h.get_by_value("high").click();
    h.run();
    h.get_by_label("max").click();
    assert!(wait(&mut h, |a| a.backend_options.get("Claude Code").and_then(|o| o.effort) == Some(Effort::Max)));
    h.run_steps(2);
    h.get_by_value("max");
}

/// #1813: an OpenAI-compatible AI has an effort setting too, showing "default" (nothing sent)
/// until a level is chosen, and back again.
#[test]
fn an_openai_compatible_ais_effort_is_set_in_settings() {
    use craft_anything_ai::{BackendConfig, BackendKind, Effort};
    let mut h = harness(|| {
        let a = demo::app(demo::engine(Mode::Experienced, true));
        let cfg = BackendConfig {
            name: "Box".into(),
            kind: BackendKind::OpenaiCompatible,
            model: "m".into(),
            base_url: Some("http://127.0.0.1:0/v1".into()),
            ssh_host: None,
            enabled: true,
        };
        a.hub.add_backend(cfg, None).unwrap();
        a
    });
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Box")));
    h.state_mut().state.settings_open = true;
    h.state_mut().state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
    h.run_steps(2);
    h.get_by_label("Effort:");
    h.get_by_value("default").click();
    h.run();
    assert!(h.query_by_label("max").is_none(), "only OpenAI's levels");
    h.get_by_label("xhigh").click();
    assert!(wait(&mut h, |a| a.backend_options.get("Box").and_then(|o| o.effort) == Some(Effort::Xhigh)));
    h.run_steps(2);
    h.get_by_value("xhigh").click();
    h.run();
    h.get_by_label("default").click();
    assert!(wait(&mut h, |a| a.backend_options.get("Box").and_then(|o| o.effort).is_none()));
}

/// Claude Code's model can be left at "Default (its own settings)", so a model customised in the
/// person's own Claude Code config isn't overridden by a built-in default.
#[test]
fn claude_codes_model_can_be_left_to_its_own_settings() {
    use craft_anything_ai::BackendConfig;
    let mut h = harness(|| {
        let a = demo::app(demo::engine(Mode::Experienced, true));
        a.hub
            .add_backend(
                BackendConfig {
                    name: "Claude Code".into(),
                    kind: craft_anything_ai::BackendKind::AgentCli,
                    model: "claude-code".into(),
                    base_url: None,
                    ssh_host: None,
                    enabled: true,
                },
                None,
            )
            .unwrap();
        a
    });
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Claude Code")));
    h.state_mut().state.settings_open = true;
    h.state_mut().state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
    h.run_steps(2);
    // With no choice saved, the picker says the default, and no model is passed on a run.
    h.get_by_label("Model: Claude Code default");
    h.get_by_label("Change…").click();
    assert!(wait(&mut h, |a| {
        a.model_picker
            .as_ref()
            .is_some_and(|(_, m)| m.as_deref().is_some_and(|models| models.first().is_some_and(|m| m == craft_anything_ai::anthropic::CLAUDE_CODE_DEFAULT)))
    }));
    h.run_steps(2);
    // The dropdown shows the saved choice and lists "Default (its own settings)" first.
    h.get_by_value("Default (its own settings)").click();
    h.run_steps(2);
    h.get_by_label("claude-sonnet-5-5").click();
    assert!(wait(&mut h, |a| a.backend_options.get("Claude Code").and_then(|o| o.cli_model.as_deref()) == Some("claude-sonnet-5-5")));
    h.run_steps(2);
    // "Default (its own settings)" as the first choice: choosing it clears the saved model, so the
    // run passes no `--model` and the person's own Claude Code config decides.
    h.get_by_label("Change…").click();
    assert!(wait(&mut h, |a| a.model_picker.as_ref().is_some_and(|(_, m)| m.is_some())));
    h.run_steps(2);
    h.get_by_value("claude-sonnet-5-5").click();
    h.run_steps(2);
    h.get_by_label("Default (its own settings)").click();
    assert!(wait(&mut h, |a| a.backend_options.get("Claude Code").is_some_and(|o| o.cli_model.is_none())));
    h.run_steps(2);
    h.get_by_label("Model: Claude Code default");
}

/// The picker exposes only the chosen model's depths and clears an old depth when changing models.
#[test]
fn opencode_picker_offers_only_the_selected_models_thinking_depths() {
    use craft_anything_ai::{AgentModel, BackendConfig, BackendKind, Effort};
    use craft_anything_ui_egui::builders::AgentModelPicker;
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        a.hub
            .add_backend(
                BackendConfig { name: "OpenCode".into(), kind: BackendKind::AgentCli, model: "opencode".into(), base_url: None, ssh_host: None, enabled: true },
                None,
            )
            .unwrap();
        a.backends = a.hub.backends();
        a.backend_options = a.hub.options();
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a.agent_model_picker = Some(AgentModelPicker {
            request: 1,
            context: a.hub.model_context("OpenCode").unwrap(),
            model: Some("test/deep".into()),
            thinking: None,
            result: Some(Ok(vec![
                AgentModel { id: "test/deep".into(), name: "Deep".into(), thinking: Effort::ALL.into() },
                AgentModel { id: "test/small".into(), name: "Small".into(), thinking: vec![Effort::Low] },
            ])),
        });
        a
    });
    h.run_steps(3);
    h.get_all_by_label("Thinking depth").last().unwrap().click();
    h.run_steps(2);
    for label in ["Low", "Medium", "High", "Xhigh", "Max"] {
        h.get_by_label(label);
    }
    h.get_by_label("Max").click();
    h.run_steps(2);
    assert_eq!(h.state().agent_model_picker.as_ref().unwrap().thinking, Some(Effort::Max));
    h.get_by_label("OpenCode model").click();
    h.run_steps(2);
    h.get_by_label("Small · test/small").click();
    h.run_steps(2);
    assert!(h.state().agent_model_picker.as_ref().unwrap().thinking.is_none(), "a model change resets the draft depth");
    h.get_all_by_label("Thinking depth").last().unwrap().click();
    h.run_steps(2);
    h.get_by_label("Low");
    assert!(h.query_by_label("Max").is_none());
    assert!(h.query_by_label("Xhigh").is_none());
}

/// Claude Code's folder (its sign-in, so its account) is chosen in Settings → AI, and a second
/// Claude Code can be added for a second account.
#[test]
fn claude_codes_account_folder_is_set_in_settings() {
    use craft_anything_ai::{BackendConfig, BackendKind};
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        let cfg = BackendConfig {
            name: "Claude Code".into(),
            kind: BackendKind::AgentCli,
            model: "claude-code".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        };
        a.hub.add_backend(cfg, None).unwrap();
        a.detected = Some(demo::detected());
        a
    });
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Claude Code")));
    h.state_mut().state.settings_open = true;
    h.state_mut().state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
    h.run_steps(2);
    // Typed, `~/` and all, and saved on Enter.
    let field = "Claude Code folder (CLAUDE_CONFIG_DIR)";
    h.get_by_label(field).focus();
    h.run_steps(2);
    h.get_by_label(field).type_text("~/.claude-work");
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    let chosen = |a: &CraftApp| a.backend_options.get("Claude Code").and_then(|o| o.config_dir.clone());
    assert!(wait(&mut h, |a| chosen(a).as_deref() == Some("~/.claude-work")));
    h.run_steps(2);
    assert_eq!(h.get_by_label(field).value().as_deref(), Some("~/.claude-work"), "shows what's saved");
    assert!(h.state().folder_inputs.is_empty(), "nothing left being typed");
    // A relative folder is refused; the saved one stays.
    h.state_mut().set_agent_folder("Claude Code", Some("claude-work".into()));
    // Refusing a folder is background work too: an unchanged value alone does not mean the
    // refusal has finished. Do not overlap it with the next settings mutation.
    assert!(wait(&mut h, |a| a.jobs.running().next().is_none()));
    assert_eq!(chosen(h.state()).as_deref(), Some("~/.claude-work"));
    // Emptied, it's the usual folder again.
    h.state_mut().set_agent_folder("Claude Code", Some(String::new()));
    assert!(wait(&mut h, |a| chosen(a).is_none() && a.jobs.running().next().is_none()));
    // Added already, so it's offered again under the next free name, on the coding agents' tab.
    h.state_mut().state.detect_tab = Some(craft_anything_ui_egui::detect_tabs::DetectTab::Harnesses);
    h.run_steps(2);
    h.get_by_label("Add another").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Add another").click();
    assert!(
        wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Claude Code 2" && b.model == "claude-code")),
        "backends: {:?}; jobs: {:?}; toasts: {:?}",
        h.state().backends,
        h.state().jobs.list.iter().map(|j| (&j.title, &j.outcome)).collect::<Vec<_>>(),
        h.state().state.toasts
    );
}

/// Zoom keys stop at 50% and 200%, Cmd/Ctrl 0 goes back to 100%, and a zoom saved outside the
/// range comes back inside it.
#[test]
fn zoom_stays_between_half_and_double() {
    fn press(h: &mut Harness<'static, CraftApp>, key: egui::Key, times: usize) {
        for _ in 0..times {
            h.key_press_modifiers(egui::Modifiers::COMMAND, key);
            h.run_steps(2);
        }
    }
    let mut h = harness(|| demo::app(demo::engine(Mode::Experienced, true)));
    h.run_steps(2);
    press(&mut h, egui::Key::Minus, 12);
    assert_eq!(h.ctx.zoom_factor(), 0.5);
    press(&mut h, egui::Key::Equals, 20);
    assert_eq!(h.ctx.zoom_factor(), 2.0);
    press(&mut h, egui::Key::Num0, 1);
    assert_eq!(h.ctx.zoom_factor(), 1.0);
    h.ctx.set_zoom_factor(0.2);
    h.run_steps(3);
    assert_eq!(h.ctx.zoom_factor(), 0.5);
    assert_eq!(craft_anything_ui_egui::bounded_zoom(f32::NAN), 1.0);
}

#[test]
fn saved_ui_scale_and_keyboard_reset_do_not_change_native_display_scale() {
    // Physical 760×520 at a native 150%. The app independently loads a saved 150%.
    let size = egui::vec2(760.0, 520.0) / 1.5;
    let mut h = Harness::builder().with_size(size).with_pixels_per_point(1.5).with_max_steps(32).build_eframe(|cc| {
        CraftApp::setup_context(&cc.egui_ctx);
        let mut app = demo::app(demo::engine(Mode::Beginner, false));
        app.settings.ui_scale = Some(1.5);
        app.state.first_run = FirstRunStep::Brain;
        app
    });
    h.run_steps(4);
    assert_eq!(h.ctx.zoom_factor(), 1.5);
    assert_eq!(h.ctx.pixels_per_point(), 2.25);
    let viewport = h.ctx.content_rect();
    let back = h.get_by_label("Back").rect();
    let next = h.get_by_label("Continue").rect();
    assert!(viewport.contains_rect(back) && viewport.contains_rect(next));
    assert!(back.right() < next.left(), "fixed navigation fits at the combined scale");

    // A context zoom change is not run over on every frame by the saved preference.
    h.ctx.set_zoom_factor(1.4);
    h.run_steps(3);
    assert_eq!(h.ctx.zoom_factor(), 1.4);

    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Num0);
    h.run_steps(3);
    assert_eq!(h.ctx.zoom_factor(), 1.0);
    assert_eq!(h.ctx.pixels_per_point(), 1.5);
    assert_eq!(h.state().settings.ui_scale, Some(1.0));
}

#[test]
fn ui_scale_settings_have_a_keyboard_reachable_reset() {
    use egui_kittest::kittest::NodeT;

    let size = egui::vec2(760.0, 520.0) / 1.5;
    let mut h = Harness::builder().with_size(size).with_pixels_per_point(1.5).with_max_steps(32).build_eframe(|cc| {
        CraftApp::setup_context(&cc.egui_ctx);
        let mut app = demo::app(demo::engine(Mode::Beginner, true));
        app.settings.ui_scale = Some(1.5);
        app.state.settings_open = true;
        app.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::General;
        app
    });
    h.run_steps(4);
    assert_eq!(h.ctx.zoom_factor(), 1.5);
    assert_eq!(h.ctx.pixels_per_point(), 2.25);
    h.query_all_by_role(egui::accesskit::Role::Slider)
        .find(|node| node.accesskit_node().label().as_deref() == Some("UI scale"))
        .expect("named scale slider")
        .scroll_to_me();
    h.run_steps(3);
    h.query_all_by_role(egui::accesskit::Role::Slider)
        .find(|node| node.accesskit_node().label().as_deref() == Some("UI scale"))
        .expect("named scale slider")
        .focus();
    h.run_steps(1);
    h.key_press(egui::Key::ArrowLeft);
    h.run_steps(3);
    assert_eq!(h.state().settings.ui_scale, Some(1.4));
    assert_eq!(h.ctx.zoom_factor(), 1.4);

    h.query_all_by_role(egui::accesskit::Role::Slider)
        .find(|node| node.accesskit_node().label().as_deref() == Some("UI scale"))
        .expect("named scale slider")
        .focus();
    h.run_steps(1);
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(3);
    assert_eq!(h.ctx.pixels_per_point(), 2.25);

    h.get_by_label("UI scale percentage").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("UI scale percentage").focus();
    h.run_steps(2);
    let input = h.get_by_label("UI scale percentage");
    assert!(input.is_focused(), "the actual percentage editor keeps its name after entering edit mode");
    assert!(h.ctx.content_rect().contains_rect(input.rect()), "the named value fits at the narrow combined scale");
    assert!(
        h.query_all_by_role(egui::accesskit::Role::Slider).any(|node| node.accesskit_node().label().as_deref() == Some("UI scale")),
        "the track keeps its name while its percentage is edited"
    );
    input.type_text("143");
    h.run_steps(3);
    assert_eq!(h.state().settings.ui_scale, Some(1.4), "typing a percentage retains ten-point stepping");
    assert_eq!(h.ctx.zoom_factor(), 1.4);
    assert!(h.get_by_label("UI scale percentage").is_focused());

    h.key_press(egui::Key::ArrowUp);
    h.run_steps(3);
    assert_eq!(h.ctx.pixels_per_point(), 2.25, "step up returns to 150% while keeping the 150% native display scale");
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert!(h.query_by_label("UI scale percentage").is_some(), "the value has the same name after editing");

    h.get_by_label("Reset UI scale").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Reset UI scale").focus();
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(h.ctx.zoom_factor(), 1.0);
    assert_eq!(h.ctx.pixels_per_point(), 1.5);
    assert_eq!(h.state().settings.ui_scale, Some(1.0));
}

/// macOS keeps its own window buttons beside the title bar, and they don't zoom, so the bar
/// doesn't either: at 50%, 100% and 150% its controls keep their size and place on screen (zoomed
/// points times the zoom), while the body below does zoom.
#[cfg(target_os = "macos")]
#[test]
fn title_bar_keeps_its_size_when_zoomed() {
    let on_screen = |zoom: f32| {
        let mut h = harness_sized(egui::vec2(1360.0, 600.0), || demo::app(demo::engine(Mode::Experienced, true)));
        h.ctx.set_zoom_factor(zoom);
        h.run_steps(4);
        // The topmost node with the label: Settings and Advanced appear in the bar first.
        let rect = |label: &str| {
            let r = h.get_all_by_label(label).map(|n| n.rect()).min_by(|a, b| a.top().total_cmp(&b.top())).unwrap();
            egui::Rect::from_min_max(r.min * zoom, r.max * zoom)
        };
        (rect("Settings"), rect("Advanced"), rect("Filter"))
    };
    let (settings, advanced, filter) = on_screen(1.0);
    // The bar is the system title bar's height, and its controls sit centred in it.
    assert!((settings.center().y - 16.0).abs() <= 1.0, "settings button at {settings:?}");
    for zoom in [0.5, 1.5] {
        let (s, a, f) = on_screen(zoom);
        for (name, at_100, now) in [("Settings", settings, s), ("Advanced", advanced, a)] {
            let moved = (now.min - at_100.min).length().max((now.max - at_100.max).length());
            assert!(moved <= 1.0, "{name} moved {moved} pt at {zoom}x: {at_100:?} → {now:?}");
        }
        let grew = f.height() / filter.height();
        assert!((grew - zoom).abs() < 0.15, "the body should zoom: Filter grew {grew}x at {zoom}x");
    }
}

/// Review of #1234: with System chosen, what's drawn follows the system's appearance frame by
/// frame (`CraftApp::tick` reads it from each frame's input), back and forth; a chosen theme
/// stays as it is whatever the system says.
#[test]
fn the_system_theme_follows_the_systems_appearance_as_it_changes() {
    use craft_anything_ui_egui::theme::ThemeKind;
    use egui::Theme::{Dark, Light};
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(2);
    assert_eq!(h.state().settings.theme, "system", "System is the default");
    let drawn_dark = |h: &Harness<'static, CraftApp>| h.ctx.global_style().visuals.dark_mode;
    for (system, kind) in [(Light, ThemeKind::StudioLight), (Dark, ThemeKind::Studio), (Light, ThemeKind::StudioLight)] {
        h.input_mut().system_theme = Some(system);
        h.run_steps(2);
        assert_eq!(h.state().theme_kind(), kind, "System with the system {system:?}");
        assert_eq!(drawn_dark(&h), kind == ThemeKind::Studio, "drawn to match the system {system:?}");
    }
    // A chosen theme overrides the system's appearance as it changes.
    for (chosen, kind) in [("studio", ThemeKind::Studio), ("studio-light", ThemeKind::StudioLight)] {
        h.state_mut().settings.theme = chosen.into();
        for system in [Light, Dark, Light] {
            h.input_mut().system_theme = Some(system);
            h.run_steps(2);
            assert_eq!(h.state().theme_kind(), kind, "{chosen} with the system {system:?}");
            assert_eq!(drawn_dark(&h), kind == ThemeKind::Studio, "{chosen} drawn with the system {system:?}");
        }
    }
}

/// R2.14: Reduce motion's System follows what the system says (the app's seam for it, never the
/// real OS), frame by frame; On and Off hold whatever it says. Reduced, egui's own animation time
/// is zero, so nothing the app or egui animates moves.
#[test]
fn reduce_motion_follows_the_system_unless_chosen() {
    use craft_anything_engine::settings::ReduceMotion;
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(2);
    assert_eq!(h.state().settings.reduce_motion, ReduceMotion::System, "System is the default");
    let still = |h: &Harness<'static, CraftApp>| h.ctx.global_style().animation_time == 0.0;
    assert!(!still(&h), "things move while the system doesn't say");
    for system in [Some(true), Some(false), Some(true), None] {
        h.state_mut().system_reduced_motion = system;
        h.run_steps(1);
        assert_eq!(still(&h), system == Some(true), "System with the system saying {system:?}");
    }
    for (chosen, reduced) in [(ReduceMotion::On, true), (ReduceMotion::Off, false)] {
        h.state_mut().settings.reduce_motion = chosen;
        for system in [Some(true), Some(false), None] {
            h.state_mut().system_reduced_motion = system;
            h.run_steps(1);
            assert_eq!(still(&h), reduced, "{chosen:?} with the system saying {system:?}");
        }
    }
}

/// R2.14: Reduce motion is a row of Settings › General reached by Tab after UI scale, chosen with
/// the keyboard, and each choice says whether it is chosen; choosing On stills the app at once.
#[test]
fn reduce_motion_is_chosen_by_keyboard_and_says_its_state() {
    use craft_anything_engine::settings::ReduceMotion;
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a
    });
    h.run_steps(3);
    use egui_kittest::kittest::NodeT;
    let selected = |h: &Harness<'static, CraftApp>, label: &str| {
        let node = h.get_by_label(label).accesskit_node();
        assert_eq!(node.role(), egui::accesskit::Role::Button, "{label} is a button");
        // egui says a chosen segment is pressed (toggled), as for a toggle button.
        node.toggled() == Some(egui::accesskit::Toggled::True)
    };
    assert!(selected(&h, "Auto") && !selected(&h, "On") && !selected(&h, "Off"));
    h.get_by_label("Reset UI scale").scroll_to_me();
    h.run_steps(2);
    h.get_by_label("Reset UI scale").focus();
    h.run_steps(2);
    for next in ["Auto", "On"] {
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert!(h.get_by_label(next).is_focused(), "Tab reaches {next}");
    }
    h.key_press(egui::Key::Space);
    h.run_steps(2);
    assert_eq!(h.state().settings.reduce_motion, ReduceMotion::On);
    assert!(selected(&h, "On") && !selected(&h, "Auto"), "the tree says On is chosen");
    assert!(h.get_by_label("On").is_focused(), "focus stays on the choice");
    assert_eq!(h.ctx.global_style().animation_time, 0.0, "the app is still at once");
    h.key_press(egui::Key::Tab);
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert_eq!(h.state().settings.reduce_motion, ReduceMotion::Off);
    assert!(h.ctx.global_style().animation_time > 0.0, "Off lets things move again");
}

/// Settings open on General, with `notifier` for showing notifications (never the system's).
fn tell_settings(notifier: impl FnOnce() -> craft_anything_ui_egui::tell::Notifier + 'static) -> Harness<'static, CraftApp> {
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.notifier = notifier();
        a.state.settings_open = true;
        a
    });
    h.run_steps(3);
    h
}

/// A segment of "Tell me when it needs me", by its words and its row's name.
fn tell_choice(choice: &str, event: craft_anything_ui_egui::tell::Event) -> String {
    format!("{choice}, {}", event.title())
}

fn chosen(h: &Harness<'static, CraftApp>, label: &str) -> bool {
    h.get_by_role_and_label(egui::accesskit::Role::Button, label).accesskit_node().toggled() == Some(egui::accesskit::Toggled::True)
}

/// R2.14: "Tell me when it needs me" has a row for each thing it tells, each with its own choice
/// named after its row; a choice reaches the settings the tools read (`settings_show`), and it is
/// still the one chosen when Settings opens again.
#[test]
fn tell_me_when_has_a_row_per_event_and_a_choice_reaches_the_settings_tools() {
    use craft_anything_ui_egui::tell::{Event, Notifier};
    let mut h = tell_settings(|| Notifier::stand_in(None));
    for event in Event::ALL {
        for choice in ["Off", "Flash", "Notify"] {
            h.get_by_role_and_label(egui::accesskit::Role::Button, &tell_choice(choice, event));
        }
    }
    // The keyboard goes through them in the order they are shown: a row's choices, then the next row's.
    let first = tell_choice("Off", Event::NeedsAnswer);
    h.get_by_label(&first).scroll_to_me();
    h.run_steps(2);
    h.get_by_label(&first).focus();
    h.run_steps(2);
    for next in [tell_choice("Flash", Event::NeedsAnswer), tell_choice("Notify", Event::NeedsAnswer), tell_choice("Off", Event::Finished)] {
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert!(h.get_by_label(&next).is_focused(), "Tab reaches {next}");
    }
    let before = h.state().settings.tell;
    let off = tell_choice("Off", Event::Finished);
    h.get_by_label(&off).scroll_to_me();
    h.run_steps(2);
    // Hover first, as a mouse does: a control in the dialog takes a click once the pointer was on it.
    h.get_by_label(&off).hover();
    h.run_steps(2);
    h.get_by_label(&off).click();
    h.run_steps(2);
    assert!(wait(&mut h, |a| a.engine.try_session().is_some_and(|s| s.settings.tell.finished != before.finished)), "the choice reaches the session");
    let engine = h.state().engine.clone();
    let shown =
        engine.call("settings_show", serde_json::json!({}), craft_anything_engine::CallOptions::new(craft_anything_engine::Caller::Cli)).unwrap().to_json();
    assert_eq!(shown["result"]["settings"]["tell"]["finished"], serde_json::json!("off"), "settings_show reads it");
    let others = |t: &craft_anything_engine::settings::TellSettings| (t.needs_answer, t.failed, t.stuck, t.answer);
    assert_eq!(others(&h.state().settings.tell), others(&before), "only that row changed");
    h.state_mut().state.settings_open = false;
    h.run_steps(2);
    h.state_mut().state.settings_open = true;
    h.run_steps(3);
    assert!(chosen(&h, &off) && !chosen(&h, &tell_choice("Notify", Event::Finished)), "still chosen when Settings opens again");
}

/// R2.14: where the app can't show notifications, Notify isn't offered and the line under the
/// group says so; there is no test to send.
#[test]
fn tell_me_when_says_when_notifications_cant_be_shown() {
    use craft_anything_ui_egui::tell::{Event, Notifier};
    let line = |h: &Harness<'static, CraftApp>| {
        h.query_by(|n| n.role() == egui::accesskit::Role::Label && n.value().is_some_and(|v| v.contains("can't show notifications"))).is_some()
    };
    let away = tell_settings(Notifier::default);
    assert!(line(&away), "the line says notifications can't be shown");
    assert!(away.query_by_label(&tell_choice("Notify", Event::Finished)).is_none(), "Notify isn't offered");
    assert!(chosen(&away, &tell_choice("Flash", Event::Finished)), "a notification chosen shows as the flash it is here");
    assert!(away.query_by_label("Send a test notification").is_none());
    let here = tell_settings(|| Notifier::stand_in(None));
    assert!(!line(&here), "nothing said where they can be");
    here.get_by_role_and_label(egui::accesskit::Role::Button, "Send a test notification");
}

/// R2.14: Send a test notification sends one, and a failure is said in a notice read out by
/// screen readers; the line under the group then says the last one couldn't be shown.
#[test]
fn a_failed_test_notification_is_said_in_a_notice() {
    use craft_anything_ui_egui::tell::Notifier;
    let mut h = tell_settings(|| Notifier::stand_in(Some("refused")));
    let failed = |h: &Harness<'static, CraftApp>| {
        h.query_by(|n| {
            n.role() == egui::accesskit::Role::Label
                && n.value().is_some_and(|v| v.starts_with("The test notification couldn't be shown"))
                && n.live() == egui::accesskit::Live::Polite
        })
        .is_some()
    };
    assert!(!failed(&h));
    h.get_by_label("Send a test notification").scroll_to_me();
    h.run_steps(2);
    h.get_by_label("Send a test notification").hover();
    h.run_steps(2);
    h.get_by_label("Send a test notification").click();
    h.run_steps(3);
    assert_eq!(h.state().notifier.sent.len(), 1, "one notification was handed over");
    assert!(failed(&h), "the failure is said, aloud");
    assert!(
        h.query_by(|n| n.role() == egui::accesskit::Role::Label && n.value().is_some_and(|v| v.starts_with("The last notification couldn't be shown")))
            .is_some(),
        "the line under the group says so too"
    );
}

#[test]
fn settings_window_tabs_draw() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a
    });
    h.run_steps(3);
    // The window keeps its width on every tab: its close button (left of the title bar's) doesn't
    // move (#68).
    let edge = |h: &Harness<'static, CraftApp>| h.get_all_by_label("Close").map(|n| n.rect().right()).fold(f32::INFINITY, f32::min);
    let right = edge(&h);
    for tab in ["Engines", "AI", "Builds", "Plugins", "Safety", "General"] {
        h.get_by_label(tab).click();
        h.run_steps(2);
        assert_eq!(edge(&h), right, "the Settings window changed width on {tab}");
    }
    // System is the default; picking a theme keeps it, and System can be picked again.
    assert_eq!(h.state().settings.theme, "system");
    h.get_by_label("Studio Light").click();
    h.run_steps(3);
    assert_eq!(h.state().settings.theme, "studio-light");
    assert_eq!(h.state().theme_kind(), craft_anything_ui_egui::theme::ThemeKind::StudioLight);
    // Language says "System" too when none is chosen: take the one on Studio's line.
    let line = h.get_by_label("Studio").rect().center().y;
    h.query_all_by_label("System").find(|n| (n.rect().center().y - line).abs() < 4.0).expect("System beside Studio").click();
    h.run_steps(3);
    assert_eq!(h.state().settings.theme, "system");

    // At the same window size, the same tab keeps its content bounds with and without scrolling.
    // 800 tall: the Safety tab's rows are control height and fill 700 without the extra tools.
    let content_bounds = |overflow: bool| {
        let mut h = harness_sized(egui::vec2(1000.0, 800.0), move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            a.state.settings_open = true;
            a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Safety;
            a
        });
        h.run_steps(3);
        if overflow {
            h.state_mut().view.project = Some("Test project".into());
            h.state_mut().view.project_allows = (0..20).map(|n| format!("extra tool {n}")).collect();
            h.run_steps(2);
        }
        let content = h.get_by_label("Run to study").rect();
        let close_right = edge(&h);
        let scrollbars: Vec<_> = h.query_all_by_role(egui::accesskit::Role::ScrollBar).map(|node| node.rect()).collect();
        (content, close_right, scrollbars)
    };
    let (short_content, short_window_right, short_scrollbars) = content_bounds(false);
    let (long_content, long_window_right, long_scrollbars) = content_bounds(true);
    let scrollbar = long_scrollbars
        .iter()
        .copied()
        .filter(|r| r.left() < long_window_right)
        .min_by(|a, b| a.left().total_cmp(&b.left()))
        .expect("the overflowing Settings tab should show a scrollbar");
    assert!((short_window_right - long_window_right).abs() < 0.1, "the windows have different widths");
    assert!(short_scrollbars.iter().all(|r| r.left() > scrollbar.left()), "the short tab unexpectedly scrolls");
    assert_eq!(short_content, long_content, "the Settings content bounds changed when scrolling");
    assert!(
        long_content.right() <= scrollbar.left() - 14.0,
        "the content should stay at least 14 points before the scrollbar: content={long_content:?}, scrollbar={scrollbar:?}"
    );
}

#[test]
fn settings_controls_change_builds_art_and_studying() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a
    });
    h.run_steps(3);
    h.get_by_label("Builds").click();
    h.run_steps(2);
    h.get_by_label("Use as a goal").click();
    h.run_steps(2);
    assert_eq!(h.state().settings.build.picture_good_enough, Some(80.0));
    h.get_by_label("Budget for a new project");
    h.get_by_label(
        "A build stops and asks once API keys were billed this much for it. Only builds billed to an API key count. A coding agent on an API key is checked between its turns, so one turn may go over. When a build starts, Craft Anything asks an agent over SSH what it is billed to: if it uses an API key, its reported spending counts against this limit (an agent that takes a budget cap also stops itself at what is left); where Craft Anything can't ask whether it uses an API key or can't read the answer, this limit doesn't hold its builds. Each project keeps its own once created.",
    );
    h.get_by_label("Plugins").click();
    h.run_steps(2);
    h.get_by_label("No plugins yet.");
    h.get_by_label("Safety").click();
    h.run_steps(2);
    assert!(!h.state().settings.runtime_study);
    h.get_by_label("Run to study").click();
    h.run_steps(2);
    assert!(h.state().settings.runtime_study);
}

/// #2153: arguments in square brackets that aren't a list of quoted words are refused with a
/// sentence saying what's taken, and Add does nothing until they're fixed.
#[test]
fn a_plugins_bad_argument_list_is_refused_until_fixed() {
    use egui_kittest::kittest::NodeT;
    const PROBLEM: &str =
        r#"Arguments in square brackets must be a list of quoted words, like ["--port", "8080"]. Or leave out the brackets and separate them with spaces."#;
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a
    });
    h.run_steps(3);
    h.get_by_label("Plugins").click();
    h.run_steps(3);
    for (field, text) in [("Plugin id", "ls"), ("Plugin command or address", "server"), ("Plugin arguments", r#"["--stdio", "--port",]"#)] {
        h.get_by_label(field).focus();
        h.run_steps(1);
        h.get_by_label(field).type_text(text);
        h.run_steps(2);
    }
    assert_eq!(h.state().state.plugin_form.args, r#"["--stdio", "--port",]"#);
    h.get_by_label(PROBLEM);
    assert!(h.get_by_label("Add").accesskit_node().is_disabled(), "Add is off while the list is bad");
    h.get_by_label("Add").click();
    h.run_steps(3);
    assert_eq!(h.state().state.plugin_form.id, "ls", "a click on Add leaves the form as it is");
    assert_eq!(h.state().state.plugin_form.params(), None);
    // Fixed (the trailing comma gone), the message goes and the plugin's arguments are the list.
    h.state_mut().state.plugin_form.args = r#"["--stdio", "--port"]"#.into();
    h.run_steps(3);
    assert!(h.query_by_label(PROBLEM).is_none(), "the message goes once the list is fixed");
    assert!(!h.get_by_label("Add").accesskit_node().is_disabled(), "Add is on once the list is fixed");
    assert_eq!(h.state().state.plugin_form.params(), Some(serde_json::json!({"id": "ls", "command": "server", "args": ["--stdio", "--port"]})));
}

/// #2153: a plugin whose program isn't there is refused with the form kept to fix it, and Test
/// says so without adding anything. A .wasm file has no server to test.
#[test]
fn a_plugin_is_checked_and_tested_before_its_added() {
    use egui_kittest::kittest::NodeT;
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a
    });
    h.run_steps(3);
    h.get_by_label("Plugins").click();
    h.run_steps(3);
    assert!(h.get_by_label("Test").accesskit_node().is_disabled(), "nothing to test yet");
    h.state_mut().state.plugin_form.id = "docs".into();
    h.state_mut().state.plugin_form.place = "craft-anything-no-such-plugin-server".into();
    h.run_steps(2);
    h.get_by_label("Add").click();
    assert!(wait(&mut h, |a| a.state.toasts.iter().any(|(t, err)| *err && t.contains("isn't on this computer"))), "{:?}", h.state().state.toasts);
    assert_eq!(h.state().state.plugin_form.place, "craft-anything-no-such-plugin-server", "kept to be fixed");
    assert!(h.state().settings.plugins.mcp.is_empty());
    h.state_mut().state.toasts.clear();
    // The message's going moves the form; click where Test is now.
    h.run_steps(2);
    h.get_by_label("Test").click();
    assert!(wait(&mut h, |a| a.state.toasts.iter().any(|(t, err)| *err && t.starts_with("The plugin's test failed."))), "{:?}", h.state().state.toasts);
    assert!(h.state().settings.plugins.mcp.is_empty(), "a test adds nothing");
    h.state_mut().state.plugin_form.place = "/plugins/words.wasm".into();
    h.run_steps(2);
    assert!(h.get_by_label("Test").accesskit_node().is_disabled(), "a .wasm file has no server to start");
}

/// The form is emptied once its plugin is added, unless it was changed while the add ran: then
/// the new entry stays.
#[test]
fn a_plugin_typed_while_another_is_added_is_kept() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a
    });
    h.run_steps(3);
    h.get_by_label("Plugins").click();
    h.run_steps(3);
    let program = std::env::current_exe().unwrap().display().to_string();
    let add = |h: &mut Harness<'_, CraftApp>, id: &str| {
        h.state_mut().state.plugin_form.id = id.into();
        h.state_mut().state.plugin_form.place = program.clone();
        h.run_steps(2);
        h.get_by_label("Add").click();
        h.run_steps(1);
    };
    add(&mut h, "first");
    h.state_mut().state.plugin_form.id = "second".into();
    assert!(wait(&mut h, |a| a.settings.plugins.mcp.iter().any(|p| p.id == "first")), "{:?}", h.state().state.toasts);
    assert_eq!(h.state().state.plugin_form.id, "second", "the entry typed meanwhile is kept");
    add(&mut h, "third");
    assert!(wait(&mut h, |a| a.settings.plugins.mcp.iter().any(|p| p.id == "third")), "{:?}", h.state().state.toasts);
    assert!(h.state().state.plugin_form.id.is_empty(), "the added entry is cleared");
}

#[test]
fn a_website_check_lists_each_pages_likeness() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        a
    });
    h.run_steps(3);
    h.get_by_label("start page  96%");
    h.get_by_label("/about  91%").click();
    h.run_steps(2);
}

#[test]
fn a_check_shows_the_claims_that_dont_hold_and_the_rest_on_request() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        a
    });
    settle(&mut h);
    h.get_by_label("2 of 3 requirements met");
    h.get_by_label("/about doesn't scroll sideways at 390 px: it's 412 px wide");
    assert!(h.query_by_label("The start page loads every file it asks for").is_none(), "the ones that hold wait behind a click");
    // The feed is shorter while an approval waits above the prompt box: bring the line into view.
    h.get_by_label("Show the ones that are met").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Show the ones that are met").click();
    h.run_steps(3);
    h.get_by_label("The start page loads every file it asks for");
}

/// An app whose builds are stand-ins (one at a time), with an agent app as its Builder, the one
/// the queue checks for up front.
fn stand_in_app(projects: std::path::PathBuf, runs: &craft_anything_ai::rebuild::StandIns) -> CraftApp {
    use craft_anything_ai::{AiConfig, BackendConfig, BackendEntry, BackendKind, BackendOptions};
    let engine = demo::engine(Mode::Beginner, true);
    let mut cfg = AiConfig::default();
    let agent =
        BackendConfig { name: "Claude Code".into(), kind: BackendKind::AgentCli, model: "claude-code".into(), base_url: None, ssh_host: None, enabled: true };
    cfg.upsert(BackendEntry { config: agent, options: BackendOptions::default() });
    engine.session().settings.ai = cfg.to_table().unwrap();
    let mut app = demo::app(engine);
    // The hub keeps its own settings file: a role save that runs while the session is busy reads
    // it, so the AIs the session has must be there too (#2556).
    app.hub.save_config(&cfg).unwrap();
    demo::fill_projects(&mut app);
    app.settings.projects_dir = Some(projects);
    app.settings.build.parallel = 1;
    app.runs = craft_anything_ai::rebuild::RunSet::new(1).with_starter(runs.starter());
    app
}

#[test]
fn a_note_waiting_for_the_builder_can_be_taken_back_into_the_prompt_box() {
    use craft_anything_ai::rebuild::{RunEvent, StandIns};
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use craft_anything_ui_egui::state::FeedItem;
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.run_steps(2);
    h.state_mut().open_workspace(a.clone());
    h.state_mut().follow_up(Some("Add tags".into()));
    assert!(wait_for_user(&mut h, "A notes app"), "the running conversation's saved history is loaded");
    h.run_steps(2);
    // Waiting notes only join the saved conversation once the builder reads them.
    for note in ["Make them blue", "And sortable"] {
        h.state_mut().state.project_input = note.into();
        h.state_mut().send_message();
    }
    h.run_steps(3);
    let in_feed = |app: &CraftApp, text: &str| app.state.feed.iter().any(|f| matches!(f, FeedItem::User(t) if t.text() == text));
    assert!(!in_feed(h.state(), "Make them blue"));
    h.get_by_label("Make them blue");
    h.get_by_label("And sortable");
    // Taking the first back puts it in the box, before what's been typed since.
    h.state_mut().state.project_input = "draft".into();
    h.get_all_by_label("Take back: puts it in the box again").next().unwrap().click();
    h.run_steps(3);
    assert_eq!(h.state().state.project_input, "Make them blue\ndraft");
    assert!(h.query_by_label("Make them blue").is_none());
    // The builder reads the other: it joins the conversation and can't be taken back.
    assert!(runs.send(&a.root, RunEvent::Note { shown: "And sortable".into(), pictures: Vec::new() }));
    h.run_steps(2);
    assert!(in_feed(h.state(), "And sortable"));
    h.state_mut().pause();
    assert!(runs.finish(&a.root));
    h.run_steps(2);
}

/// R2.14: a build that seems stuck says so in the sidebar, in words and in its row's name, the way a
/// waiting question does, by the side panel's own measure; once the builder is heard from, or the
/// build stops, it no longer does.
#[test]
fn a_build_that_seems_stuck_says_so_in_the_sidebar() {
    use craft_anything_ai::rebuild::{RunEvent, StandIns};
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.run_steps(2);
    h.state_mut().open_workspace(a.clone());
    h.state_mut().follow_up(Some("Add tags".into()));
    assert!(wait_for_user(&mut h, "Add tags"));
    h.run_steps(3);
    let row = |h: &Harness<'static, CraftApp>| {
        h.query_all_by_role(egui::accesskit::Role::Button).filter_map(|n| n.accesskit_node().label()).find(|l| l.starts_with("Alpha, ")).unwrap_or_default()
    };
    let stuck = |h: &Harness<'static, CraftApp>| row(h) == "Alpha, May be stuck";
    assert!(!row(&h).is_empty(), "the project has a row");
    assert!(!stuck(&h), "a builder heard from a moment ago isn't stuck: {}", row(&h));
    h.state_mut().stall_after = Duration::ZERO;
    h.run_steps(2);
    assert!(stuck(&h), "said in the row's name: {}", row(&h));
    // Heard from a moment ago, by a measure longer than that: no longer stuck.
    assert!(runs.send(&a.root, RunEvent::Note { shown: "Working on it".into(), pictures: Vec::new() }));
    h.run_steps(2);
    h.state_mut().stall_after = Duration::from_secs(600);
    h.run_steps(2);
    assert!(!stuck(&h), "heard from: {}", row(&h));
    h.state_mut().stall_after = Duration::ZERO;
    h.run_steps(2);
    assert!(stuck(&h));
    assert!(runs.finish(&a.root));
    assert!(wait(&mut h, |app| !app.busy()));
    h.run_steps(3);
    assert!(!stuck(&h), "a build that stopped isn't stuck: {}", row(&h));
}

/// R2.14: a failed build is the one notice: its kind named apart from its colour, what to do under
/// the message, its log a button, and Try again inside it, under the words.
#[test]
fn a_failed_build_is_a_problem_notice_with_its_way_out() {
    use craft_anything_ai::AgentEvent;
    use craft_anything_ai::rebuild::{RunEvent, StandIns};
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.run_steps(2);
    h.state_mut().open_workspace(a.clone());
    h.state_mut().follow_up(Some("Add tags".into()));
    assert!(wait_for_user(&mut h, "A notes app"));
    h.run_steps(2);
    let (message, remediation) = ("The builder stopped.", "Sign in to the builder again.");
    let log = d.path().join("build.log");
    assert!(runs.send(&a.root, RunEvent::Agent(AgentEvent::Error { message: message.into(), remediation: Some(remediation.into()), log: Some(log.clone()) })));
    assert!(runs.send(&a.root, RunEvent::Finished { ok: false, message: message.into(), paused: false }));
    h.run_steps(3);
    let icon = h.get_by_role_and_label(egui::accesskit::Role::Image, "Problem").rect();
    let words = h.get_all_by_label(message).map(|n| n.rect()).find(|r| r.top() >= icon.top() - 4.0).expect("the message beside its icon");
    let fix = h.get_by_label(remediation).rect();
    let open_log = h.get_by_role_and_label(egui::accesskit::Role::Button, "Open log").rect();
    let again = h.get_by_label("Try again").rect();
    assert!(icon.right() <= words.left() && (icon.top() - words.top()).abs() < words.height(), "the icon leads the message's first line");
    assert!(words.bottom() <= fix.top() && fix.bottom() <= open_log.top() && open_log.bottom() <= again.top(), "what to do, the log, then Try again");
    assert!(again.left() >= words.left() - 1.0, "Try again is inside the notice, under its words");
}

/// R5.3: a failed run says beside Try again what it used, its cost only when every turn reported
/// one, and the next run counts only its own turns.
#[test]
fn a_failed_run_shows_what_it_used_beside_try_again() {
    use craft_anything_ai::AgentEvent;
    use craft_anything_ai::rebuild::{RunEvent, StandIns};
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use egui_kittest::kittest::NodeT;
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.run_steps(2);
    h.state_mut().open_workspace(a.clone());
    h.state_mut().follow_up(Some("Add tags".into()));
    assert!(wait_for_user(&mut h, "A notes app"), "the running conversation's saved history is loaded");
    h.run_steps(2);
    let turn = |cost_usd| {
        RunEvent::Agent(AgentEvent::TurnDone {
            backend: "Claude Code".into(),
            input_tokens: 9_000,
            output_tokens: 3_000,
            tokens_unknown: false,
            cost_usd,
            cost_is_estimate: true,
        })
    };
    let fail = |runs: &StandIns| {
        let message = "The builder stopped.".to_string();
        assert!(runs.send(&a.root, RunEvent::Agent(AgentEvent::Error { message: message.clone(), remediation: None, log: None })));
        assert!(runs.send(&a.root, RunEvent::Finished { ok: false, message, paused: false }));
    };
    let used = |h: &Harness<'_, CraftApp>| {
        h.query_all_by_label_contains("This run used").map(|n| n.accesskit_node().label().or_else(|| n.value()).unwrap_or_default()).collect::<Vec<_>>()
    };

    assert!(runs.send(&a.root, turn(Some(0.25))));
    assert!(runs.send(&a.root, turn(Some(0.25))));
    fail(&runs);
    h.run_steps(3);
    let shown = used(&h);
    assert!(shown.len() == 1 && shown[0].contains("24k tokens") && shown[0].contains("$0.50"), "{shown:?}");

    // Try again: one turn with no cost of its own, so tokens only, and only this run's.
    h.get_by_label("Try again").click();
    h.run_steps(2);
    assert!(used(&h).is_empty(), "nothing beside a run that is working");
    assert!(runs.send(&a.root, turn(None)));
    fail(&runs);
    h.run_steps(3);
    let shown = used(&h);
    assert!(shown.len() == 1 && shown[0].contains("12k tokens") && shown[0].contains("isn't known") && !shown[0].contains('$'), "{shown:?}");

    // A run that ended before any turn finished used nothing it can say.
    h.get_by_label("Try again").click();
    h.run_steps(2);
    fail(&runs);
    h.run_steps(3);
    assert!(used(&h).is_empty(), "{:?}", used(&h));
}

#[test]
fn up_in_the_prompt_box_takes_back_the_last_waiting_note() {
    use craft_anything_ai::rebuild::StandIns;
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.run_steps(2);
    h.state_mut().open_workspace(a.clone());
    h.state_mut().follow_up(Some("Add tags".into()));
    assert!(wait_for_user(&mut h, "A notes app"), "the running conversation's saved history is loaded");
    h.run_steps(2);
    for note in ["Make them blue", "And sortable"] {
        h.state_mut().state.project_input = note.into();
        h.state_mut().send_message();
    }
    h.run_steps(3);
    h.get_by_label("Ask for a change").focus();
    h.run_steps(2);
    // In an empty box, Up brings back the last note, as Claude Code does with a queued message.
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(3);
    assert_eq!(h.state().state.project_input, "And sortable");
    assert!(h.query_by_label("And sortable").is_none(), "it no longer waits under the conversation");
    // The cursor went to the end of the text, so Up now moves it instead of taking back another.
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(3);
    assert_eq!(h.state().state.project_input, "And sortable", "Up away from the start edits the text");
    h.state_mut().state.project_input.clear();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(3);
    assert_eq!(h.state().state.project_input, "Make them blue", "the one before comes next");
    h.state_mut().pause();
    assert!(runs.finish(&a.root));
    h.run_steps(2);
}

#[test]
fn up_and_down_in_the_prompt_box_go_through_earlier_prompts() {
    use craft_anything_ai::rebuild::StandIns;
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use craft_anything_ui_egui::state::{FeedItem, UserItem};
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let (dir, runs) = (d.path().to_path_buf(), StandIns::new());
    let mut h = harness(move || stand_in_app(dir, &runs));
    h.run_steps(2);
    h.state_mut().open_workspace(a);
    assert!(wait_for_user(&mut h, "A notes app"), "the conversation is loaded before editing its presentation");
    h.run_steps(2);
    let user = |t: &str| FeedItem::User(UserItem::Text(t.into()));
    h.state_mut().state.feed =
        vec![user("A notes app"), user("Make it blue\n(1 picture attached)"), user("Make it blue"), user("First line\nSecond line")].into();
    h.state_mut().state.project_input = String::new();
    h.get_by_label("Ask for a change").focus();
    h.run_steps(2);
    let input = |h: &Harness<'static, CraftApp>| h.state().state.project_input.clone();
    let press = |h: &mut Harness<'static, CraftApp>, key| {
        h.key_press(key);
        h.run_steps(3);
    };
    let (up, down) = (egui::Key::ArrowUp, egui::Key::ArrowDown);
    let many_lines = "First line\nSecond line";

    // Up leaves the cursor at the start, so it keeps going. The same prompt twice in a row counts
    // once, and pictures aren't part of what was typed.
    press(&mut h, up);
    assert_eq!(input(&h), many_lines);
    press(&mut h, up);
    assert_eq!(input(&h), "Make it blue");
    press(&mut h, up);
    assert_eq!(input(&h), "A notes app");
    press(&mut h, up);
    assert_eq!(input(&h), "A notes app", "the oldest stays");

    // The cursor is at the start, so Down first goes to the end; then it leaves the cursor there.
    press(&mut h, down);
    assert_eq!(input(&h), "A notes app", "Down moved the cursor to the end");
    press(&mut h, down);
    assert_eq!(input(&h), "Make it blue");
    press(&mut h, down);
    assert_eq!(input(&h), many_lines);
    press(&mut h, down);
    assert_eq!(input(&h), "", "past the newest is what was being typed");

    // A half-typed message: Up first goes to its start, and it comes back after looking around.
    h.event(egui::Event::Text("half a th".into()));
    h.run_steps(3);
    press(&mut h, up);
    assert_eq!(input(&h), "half a th", "Up moved the cursor to the start");
    press(&mut h, up);
    assert_eq!(input(&h), many_lines);
    press(&mut h, down);
    assert_eq!(input(&h), many_lines, "Down moved the cursor to the last line");
    press(&mut h, down);
    assert_eq!(input(&h), many_lines, "and to the end of it");
    press(&mut h, down);
    assert_eq!(input(&h), "half a th", "only then is it left");

    // In several lines Up goes line by line, and cycles only from the very start.
    h.event(egui::Event::Text("\nb\nc".into()));
    h.run_steps(3);
    let typed = input(&h);
    assert_eq!(typed, "half a th\nb\nc");
    press(&mut h, up);
    assert_eq!(input(&h), typed, "to the middle line");
    press(&mut h, up);
    assert_eq!(input(&h), typed, "to the first line");
    press(&mut h, up);
    assert_eq!(input(&h), typed, "to the very start");
    press(&mut h, up);
    assert_eq!(input(&h), many_lines);
    press(&mut h, down);
    press(&mut h, down);
    press(&mut h, down);
    assert_eq!(input(&h), typed, "it was kept, lines and all");

    // Editing what came back ends it: Down at the end no longer changes the prompt.
    press(&mut h, up);
    press(&mut h, up);
    press(&mut h, up);
    press(&mut h, up);
    assert_eq!(input(&h), many_lines);
    h.state_mut().state.project_input.push_str(" and bold");
    h.run_steps(2);
    press(&mut h, down);
    press(&mut h, down);
    press(&mut h, down);
    assert_eq!(input(&h), "First line\nSecond line and bold");
}

#[test]
fn the_prompt_box_is_laid_out_with_its_new_height_in_the_frame_it_grows() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(2);
    h.state_mut().open_workspace(a);
    assert!(wait_for_user(&mut h, "A notes app"), "the conversation is loaded before editing its presentation");
    h.run_steps(3);
    let field = |h: &Harness<'static, CraftApp>| h.get_by_label("Ask for a change").rect();
    let bottom = |h: &Harness<'static, CraftApp>| field(h).bottom();
    let draft_rects = |h: &Harness<'static, CraftApp>| painted_draft(h, &h.state().state.project_input);
    let send_bottom = |h: &Harness<'static, CraftApp>| h.get_by_label("Send").rect().bottom();
    let compact = field(&h);
    let before = compact.bottom();
    let before_send = send_bottom(&h);
    // Five more lines at once: the very next frame shown already has the taller box in place,
    // not one laid out with last frame's height (which pushed it off the bottom, then back).
    h.state_mut().state.project_input = "one
two
three
four
five
six"
    .into();
    h.step();
    let after = bottom(&h);
    let (draft, clip) = draft_rects(&h);
    assert!(draft.top() >= clip.top() && draft.bottom() <= clip.bottom(), "all six lines should be visible: draft {draft:?}, clip {clip:?}");
    h.run_steps(3);
    assert!((after - bottom(&h)).abs() < 0.5, "the box didn't move after the frame it grew in: {after} then {}", bottom(&h));
    assert!((after - before).abs() < 0.5, "it grows upwards, keeping its bottom edge: {before} then {after}");

    h.state_mut().state.project_input = "A long prompt wraps without hard line breaks. ".repeat(100);
    h.run_steps(3);
    let (draft, clip) = draft_rects(&h);
    assert!(draft.height() > clip.height() && clip.height() > 180.0, "soft wraps fill the box and scroll at the cap: draft {draft:?}, clip {clip:?}");
    assert!((send_bottom(&h) - before_send).abs() < 0.5, "overflow leaves Send in place");

    h.state_mut().state.project_input.clear();
    h.run_steps(3);
    assert!((field(&h).height() - compact.height()).abs() < 0.5, "clearing restores the compact box");
}

#[test]
fn a_long_draft_leaves_send_visible_below_the_plan_in_a_short_window() {
    use craft_anything_ui_egui::state::{FeedItem, PlanStatus, PlanStep};
    let mut h = harness_sized(egui::vec2(760.0, 650.0), || {
        let mut app = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut app);
        let steps = (1..=40).map(|n| PlanStep { text: format!("Step {n}"), doing: String::new(), status: PlanStatus::Todo }).collect();
        app.state.feed.push(FeedItem::Plan(steps));
        app
    });
    h.run_steps(6);
    let before = h.get_by_label("Send").rect();
    assert!(before.bottom() <= 650.0, "Send starts in the window: {before:?}");
    h.state_mut().state.project_input = ["A long draft in a short pane."; 60].join("\n");
    h.run_steps(6);
    let after = h.get_by_label("Send").rect();
    assert!(after.bottom() <= 650.0, "Send stays in the window: {after:?}");
}

/// The smallest window: a tall pinned plan gives up its room before the
/// prompt box's controls are scrolled out of sight, even with a short draft.
#[test]
fn a_tall_plan_leaves_the_project_controls_in_sight_in_the_smallest_window() {
    use craft_anything_ui_egui::state::{FeedItem, PlanStatus, PlanStep};
    let mut h = harness_sized(egui::vec2(760.0, 520.0), || {
        let mut app = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut app);
        let steps = (1..=40).map(|n| PlanStep { text: format!("Step {n}"), doing: String::new(), status: PlanStatus::Todo }).collect();
        app.state.feed.push(FeedItem::Plan(steps));
        app
    });
    h.run_steps(8);
    let clip = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("project-composer-clip"))).expect("the composer viewport was recorded");
    for label in ["Send", "Approvals", "Change it", "Just ask"] {
        let rect = h.get_by_label(label).rect();
        assert!(clip.contains_rect(rect), "{label} at {rect:?} is scrolled out of the composer {clip:?}");
    }
}

/// A plan dragged tall, then capped by a small window, shrinks with the first Down on its divider.
/// The window is a little taller than the smallest: there, under the project's bar, the capped plan
/// is already shorter than its least height and has nothing to shrink.
#[test]
fn a_capped_plan_shrinks_with_the_first_step_of_its_divider() {
    use craft_anything_ui_egui::state::{FeedItem, PlanStatus, PlanStep};
    const DIVIDER: &str = "Drag to give the plan more or less room; double-click to reset";
    let mut h = harness_sized(egui::vec2(760.0, 580.0), || {
        let mut app = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut app);
        nothing_waiting(&mut app);
        let steps = (1..=40).map(|n| PlanStep { text: format!("Step {n}"), doing: String::new(), status: PlanStatus::Todo }).collect();
        app.state.feed.push(FeedItem::Plan(steps));
        app.state.plan_height = Some(300.0);
        app
    });
    h.run_steps(8);
    let before = h.get_by_label(DIVIDER).rect().top();
    h.get_by_label(DIVIDER).focus();
    h.run_steps(2);
    // Up can't grow it here, and keeps the taller height for a bigger window.
    h.key_press(egui::Key::ArrowUp);
    h.run_steps(4);
    let kept = h.state().state.plan_height.unwrap_or_default();
    assert!(kept >= 300.0, "Up lowered the saved height to {kept}");
    h.key_press(egui::Key::ArrowDown);
    h.run_steps(4);
    let after = h.get_by_label(DIVIDER).rect().top();
    assert!(after > before + 10.0, "the plan didn't shrink: its divider stayed at {after} from {before}");
}

#[test]
fn nothing_blinks_over_the_text_while_typing() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    // Everything painted over a spot of the typed text, after the text itself.
    fn over_text(shapes: &[egui::epaint::ClippedShape], spot: egui::Rect) -> Vec<String> {
        fn flatten(s: &egui::Shape, out: &mut Vec<egui::Shape>) {
            match s {
                egui::Shape::Vec(v) => v.iter().for_each(|s| flatten(s, out)),
                s => out.push(s.clone()),
            }
        }
        let mut seen_text = false;
        let mut over = Vec::new();
        for cs in shapes {
            let mut flat = Vec::new();
            flatten(&cs.shape, &mut flat);
            for s in flat {
                if !s.visual_bounding_rect().intersects(spot) || !cs.clip_rect.intersects(spot) {
                    continue;
                }
                match &s {
                    egui::Shape::Text(t) if t.galley.text().starts_with("make") => seen_text = true,
                    // The window's own outline goes round everything.
                    egui::Shape::Rect(r) if r.fill.a() == 0 && r.rect.contains_rect(cs.clip_rect) => {}
                    _ if seen_text => over.push(format!("{s:?}").chars().take(160).collect()),
                    _ => {}
                }
            }
        }
        over
    }
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(2);
    h.state_mut().open_workspace(a);
    assert!(wait_for_user(&mut h, "A notes app"), "the conversation is loaded before editing its presentation");
    h.run_steps(3);
    h.get_by_label("Ask for a change").focus();
    h.run_steps(2);
    // The scroll area's "more below" fade showed for one frame after each keystroke, dimming
    // the whole line.
    for c in "make it blue".chars() {
        h.event(egui::Event::Text(c.to_string()));
        for _ in 0..3 {
            h.step();
            let field = h.get_by_label("Ask for a change").rect();
            let spot = egui::Rect::from_min_size(field.min + egui::vec2(2.0, 4.0), egui::vec2(16.0, 8.0));
            let over = over_text(&h.output().shapes, spot);
            assert!(over.is_empty(), "painted over the text after typing {c:?}: {over:?}");
        }
    }
    assert_eq!(h.state().state.project_input, "make it blue");
}

#[test]
fn builds_past_the_limit_wait_their_turn_on_screen() {
    use craft_anything_ai::rebuild::{RunEvent, StandIns, Step};
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use craft_anything_ui_egui::state::FeedItem;
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let b = Workspace::create(d.path(), "Beta", "A timer app", TargetRef::None).unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.run_steps(2);

    // Alpha builds; Beta waits behind it.
    h.state_mut().open_workspace(a.clone());
    h.state_mut().follow_up(Some("Add tags".into()));
    assert_eq!(runs.started(), std::slice::from_ref(&a.root));
    h.state_mut().open_workspace(b.clone());
    h.state_mut().follow_up(Some("Add a lap button".into()));
    assert_eq!(h.state().queue_position(), Some(1));
    // A message for a project waiting its turn stays in the box instead of being lost.
    h.state_mut().state.project_input = "Make it red".into();
    h.state_mut().send_message();
    assert_eq!(h.state().state.project_input, "Make it red");
    h.state_mut().state.project_input.clear();
    assert!(wait(&mut h, |app| app.projects.len() == 2), "both projects listed");
    h.run_steps(3);
    h.get_by_label("Waiting for another build to finish: this one starts next.");
    h.get_by_label("Beta, Waiting");

    // Alpha's progress stays in Alpha's conversation, not on Beta's screen.
    assert!(runs.send(&a.root, RunEvent::Step { step: Step::Build, text: "Writing the tag list".into() }));
    h.run_steps(2);
    let shows = |app: &CraftApp, text: &str| app.state.feed.iter().any(|f| matches!(f, FeedItem::Step { text: t, .. } if t == text));
    assert!(!shows(h.state(), "Writing the tag list"));
    h.state_mut().open_workspace(a.clone());
    assert!(wait(&mut h, |app| shows(app, "Writing the tag list")), "opening a building project shows its own feed");

    // Alpha finishes: Beta starts in its place.
    assert!(runs.finish(&a.root));
    h.run_steps(3);
    assert_eq!(runs.started(), [a.root.clone(), b.root.clone()]);
    h.state_mut().open_workspace(b.clone());
    assert_eq!(h.state().queue_position(), None);
    h.run_steps(2);
    assert!(h.query_by_label("Waiting for another build to finish: this one starts next.").is_none());
    h.state_mut().pause();
    assert!(runs.finish(&b.root));
    assert!(wait(&mut h, |app| !app.busy()), "the run and Beta's conversation read have finished");
}

#[test]
fn a_projects_saved_time_and_ai_use_show_beside_it_and_the_session_total_in_the_title_bar() {
    use craft_anything_engine::workspace::ProjectUsage;
    // What earlier builds saved in the project folder: shown after a restart too.
    let d = tempfile::tempdir().unwrap();
    let root = d.path().to_path_buf();
    ProjectUsage::update(&root, |u| {
        u.work_ms = 725_000;
        u.add_turn(1_180_000, 42_000, Some(3.21), true);
    })
    .unwrap();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        if let Some(ws) = a.workspace.as_mut() {
            ws.root = root.clone();
        }
        a.session_usage.add_turn(1_180_000, 42_000, Some(3.21), true);
        a
    });
    h.run_steps(3);
    h.get_by_label("Time spent");
    h.get_by_label("12m 05s");
    // A coding agent's figure is called an estimate, in the open and not only on hover.
    h.get_by_label("AI cost (estimate)");
    h.get_by_label("The coding agent's estimate at API prices, not your bill. A subscription isn't charged this.");
    h.get_by_label("1.2M");
    // The project's row and the title bar's session total. Called an estimate, neither also says
    // "about".
    h.get_by_label("$3.21");
    h.get_by_label("$3.21 (estimate)");
    assert!(h.query_all_by_label_contains("about $").next().is_none(), "an estimate is called one once, not also \"about\"");
}

/// #941: the plan's usage limits the builder reported show beside time, tokens and cost, and an
/// agent that reported none is said to.
#[test]
fn a_projects_plan_limits_show_beside_its_usage_or_say_they_were_not_reported() {
    use craft_anything_engine::workspace::{LimitStatus, LimitWindow, PlanUsage, ProjectUsage};
    for reported in [true, false] {
        let d = tempfile::tempdir().unwrap();
        let root = d.path().to_path_buf();
        let windows = [LimitWindow { window: "five_hour".into(), status: LimitStatus::Warning, used: Some(0.82), resets_at: Some(4_102_444_800) }];
        let windows: &[LimitWindow] = if reported { &windows } else { &[] };
        ProjectUsage::update(&root, |u| {
            u.work_ms = 725_000;
            u.add_turn(1_000, 100, Some(0.5), true);
            u.plan = Some(PlanUsage::record(None, "Claude Code", windows, 4_000_000_000));
        })
        .unwrap();
        let mut h = harness(move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            demo::fill_project(&mut a);
            if let Some(ws) = a.workspace.as_mut() {
                ws.root = root.clone();
            }
            a
        });
        h.run_steps(3);
        h.get_by_label("Time spent");
        if reported {
            h.get_by_label("5-hour limit");
            h.get_by_label_contains("82% used, resets in");
            // Said under the rows and on each row's hover, which egui also gives the row as its
            // accessible name, so it is found more than once.
            assert!(h.query_all_by_label_contains("Reported by Claude Code").next().is_some(), "says who reported the limits and when");
        } else {
            assert!(h.query_by_label("5-hour limit").is_none());
            h.get_by_label("Claude Code hasn't reported its plan's usage limits, so they can't be shown.");
        }
    }
}

#[test]
fn a_big_cost_doesnt_paint_over_its_caption() {
    use craft_anything_engine::workspace::ProjectUsage;
    let d = tempfile::tempdir().unwrap();
    let root = d.path().to_path_buf();
    ProjectUsage::update(&root, |u| {
        u.work_ms = 725_000;
        u.add_turn(1_180_000, 42_000, Some(13_021.36), true);
    })
    .unwrap();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        if let Some(ws) = a.workspace.as_mut() {
            ws.root = root.clone();
        }
        a
    });
    h.run_steps(3);
    let caption = h.get_by_label("AI cost (estimate)").rect();
    let value = h.get_by_label("$13021.36").rect();
    assert!(!caption.intersects(value), "{caption:?} and {value:?}");
}

/// R5.3: an unreadable usage record stops every count; the project says so and sets it aside.
#[test]
fn an_unreadable_usage_record_is_set_aside_from_the_project_and_counted_again() {
    use craft_anything_engine::workspace::{TargetRef, USAGE_FILE, USAGE_SET_ASIDE, Workspace};
    let d = tempfile::tempdir().unwrap();
    // A real project folder: the tool opens it.
    let root = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap().root;
    std::fs::write(root.join(USAGE_FILE), b"{ not json").unwrap();
    let r = root.clone();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        if let Some(ws) = a.workspace.as_mut() {
            ws.root = r.clone();
        }
        a
    });
    h.run_steps(3);
    h.get_by_label("Builds aren't counted while this record can't be read.");
    h.get_by_label("Set it aside and count again").click();
    assert!(wait(&mut h, |a| a.usage.get(&root).is_some_and(|u| !u.unreadable)));
    assert_eq!(std::fs::read(root.join(USAGE_SET_ASIDE)).unwrap(), b"{ not json");
    h.run_steps(2);
    assert!(h.query_by_label("Set it aside and count again").is_none());
    h.get_by_label("Time spent");
    assert!(h.get_all_by_label("Unknown").count() >= 2, "what came before isn't known");
}

#[test]
fn ghidras_memory_is_automatic_until_the_person_sets_it() {
    let mut h = harness_sized(egui::vec2(1280.0, 1000.0), || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Engines;
        a
    });
    h.run_steps(3);
    assert_eq!(h.state().settings.engines.ghidra.memory_gb, None);
    h.get_by_label_contains("Half of this computer's memory");
    h.get_by_label("Custom").click();
    h.run_steps(3);
    assert_eq!(h.state().settings.engines.ghidra.memory_gb, Some(16), "starts at what a 500 MB program wants");
    assert_eq!(h.get_all_by_label("Memory for Ghidra").count(), 2, "the row and its slider");
    h.get_by_label("Automatic").click();
    h.run_steps(3);
    assert_eq!(h.state().settings.engines.ghidra.memory_gb, None);
}

#[test]
fn the_front_door_makes_something_or_just_looks_inside() {
    use craft_anything_ui_egui::state::Modal;
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(3);
    h.get_by_label("What do you want to make?");
    h.get_by_label("Just look inside").click();
    h.run_steps(3);
    assert!(h.state().state.make.look);
    h.get_by_label("What do you want to look inside?");
    // Each way in reads the original, so Clean room asks for Deep mode first.
    assert!(h.query_by_label("An app or a file").is_none());
    h.get_by_label("Looking inside needs Deep mode");
    h.get_by_label("Turn on Deep mode").click();
    h.run_steps(3);
    assert!(h.state().settings.deep_mode);
    // Without Ghidra here, Deep mode offers it; not now.
    h.state_mut().state.modal = None;
    h.run_steps(2);
    h.get_by_label("An app or a file");
    h.get_by_label("A website").click();
    h.run_steps(3);
    assert_eq!(h.state().state.modal, Some(Modal::Website));
    h.state_mut().state.modal = None;
    h.run_steps(2);
    h.get_by_label("A game's files").click();
    h.run_steps(3);
    assert_eq!(h.state().state.screen, Screen::GameFiles);
    // Back on New project, it's still on "Just look inside"; switching back shows the Make steps.
    h.get_by_label("New project").click();
    h.run_steps(3);
    h.get_by_label("Make my own version").click();
    h.run_steps(3);
    h.get_by_label("What do you want to recreate?");
}

#[test]
fn new_project_does_not_shift_when_its_scrollbar_is_not_needed() {
    let mut h = harness_sized(egui::vec2(1000.0, 700.0), || demo::app(demo::engine(Mode::Beginner, true)));
    h.run_steps(3);
    let make_left = h.get_by_label("What do you want to make?").rect().left();
    assert!(
        h.query_all_by_role(egui::accesskit::Role::ScrollBar).any(|node| node.rect().left() > 200.0),
        "the overflowing Make page should show its scrollbar"
    );

    h.get_by_label("Just look inside").click();
    h.run_steps(20);
    let look_left = h.get_by_label("What do you want to look inside?").rect().left();

    assert_eq!(look_left, make_left, "removing the scrollbar must not recenter New project");
    assert!(
        h.query_all_by_role(egui::accesskit::Role::ScrollBar).all(|node| node.rect().left() <= 200.0),
        "the short Just look inside page should not show a scrollbar"
    );
}

#[test]
fn a_running_build_says_what_it_is_on_and_opens_up_into_its_activity() {
    use craft_anything_ai::rebuild::{RunEvent, RunSet, StandIns};
    use craft_anything_ai::{AgentEvent, AiConfig, BackendConfig, BackendEntry, BackendKind, BackendOptions};
    use craft_anything_engine::workspace::{Step, TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let runs = StandIns::new();
    let (dir, starter) = (d.path().to_path_buf(), runs.starter());
    let mut h = harness(move || {
        let engine = demo::engine(Mode::Beginner, true);
        let mut cfg = AiConfig::default();
        let agent = BackendConfig {
            name: "Claude Code".into(),
            kind: BackendKind::AgentCli,
            model: "claude-code".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        };
        cfg.upsert(BackendEntry { config: agent, options: BackendOptions::default() });
        engine.session().settings.ai = cfg.to_table().unwrap();
        let mut app = demo::app(engine);
        app.settings.projects_dir = Some(dir);
        app.runs = RunSet::new(1).with_starter(starter);
        app
    });
    h.run_steps(2);
    h.state_mut().open_workspace(ws.clone());
    h.state_mut().continue_build();
    assert!(wait_for_user(&mut h, "A notes app"), "the running conversation is loaded");
    h.run_steps(2);
    let tool = |id: &str, name: &str, input: serde_json::Value| RunEvent::Agent(AgentEvent::ToolStarted { call_id: id.into(), tool: name.into(), input });
    assert!(runs.send(&ws.root, RunEvent::Step { step: Step::Build, text: "Building the first version…".into() }));
    assert!(runs.send(&ws.root, tool("a", "Read", serde_json::json!({"file_path": "src/main.rs"}))));
    assert!(runs.send(
        &ws.root,
        RunEvent::Agent(AgentEvent::ToolFinished { call_id: "a".into(), tool: "Read".into(), ok: true, summary: "fn main".into(), evidence_id: None })
    ));
    h.run_steps(2);
    // Between actions it says what it did last.
    assert!(h.query_all_by_label_contains("Last: Reading src/main.rs").count() >= 1);
    let card = craft_anything_engine::inbox::Request {
        id: "1".into(),
        kind: craft_anything_engine::inbox::RequestKind::Approval,
        title: "Run `cargo test --quiet`".into(),
        detail: String::new(),
        choices: Vec::new(),
        allow_text: false,
        action: Some("Bash".into()),
        created_ms: 0,
    };
    let ask = craft_anything_ui_egui::state::FeedItem::Ask { request: card, answer: None, submission: None };
    // A request that comes before its action is recorded: the card's title says what waits.
    h.state_mut().state.feed.push(ask.clone());
    h.run_steps(2);
    assert!(h.query_all_by_label_contains("Waiting for your answer: Run `cargo test --quiet`").count() >= 1);
    h.state_mut().state.feed.pop();
    assert!(runs.send(&ws.root, tool("b", "Bash", serde_json::json!({"command": "cargo test --quiet"}))));
    h.run_steps(2);
    assert!(h.query_all_by_label_contains("Now: Running cargo test --quiet").count() >= 1);
    // While its approval card waits, the command hasn't started: it says so, not "Now: Running".
    h.state_mut().state.feed.push(ask);
    h.run_steps(2);
    assert!(h.query_all_by_label_contains("Waiting for your answer: Running cargo test --quiet").count() >= 1);
    assert_eq!(h.query_all_by_label_contains("Now: Running cargo test --quiet").count(), 0, "a held-back action isn't shown as running");
    h.state_mut().state.feed.pop();
    h.run_steps(2);
    // Folded until it's wanted, then the lines and the log.
    assert!(h.query_by_label("Open log").is_none());
    h.get_by_label("More detail").click();
    h.run_steps(3);
    h.get_by_label("Open log");
    h.get_by_label("Reading src/main.rs: fn main");
    h.get_by_label("Running cargo test --quiet");
    assert!(ws.root.join(craft_anything_engine::workspace::ACTIVITY_LOG).is_file());
    // Finished: the record stays, named for what it is now.
    assert!(runs.finish(&ws.root));
    h.run_steps(3);
    h.get_by_label("What happened in this build");
}

/// The details box at the bottom of a long feed keeps its own height (it was squeezed to about
/// three lines), long lines wrap when asked, its edge changes its height, and it opens in a
/// window of its own that goes when closed.
#[test]
fn the_build_details_box_keeps_its_height_wraps_and_opens_in_its_own_window() {
    use craft_anything_ai::rebuild::{RunEvent, RunSet, StandIns};
    use craft_anything_ai::{AgentEvent, AiConfig, BackendConfig, BackendEntry, BackendKind, BackendOptions};
    use craft_anything_engine::workspace::{Step, TargetRef, Workspace};
    use craft_anything_ui_egui::activity_box::{LINE, Look};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let runs = StandIns::new();
    let (dir, starter) = (d.path().to_path_buf(), runs.starter());
    let mut h = harness(move || {
        let engine = demo::engine(Mode::Beginner, true);
        let mut cfg = AiConfig::default();
        let agent = BackendConfig {
            name: "Claude Code".into(),
            kind: BackendKind::AgentCli,
            model: "claude-code".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        };
        cfg.upsert(BackendEntry { config: agent, options: BackendOptions::default() });
        engine.session().settings.ai = cfg.to_table().unwrap();
        let mut app = demo::app(engine);
        app.settings.projects_dir = Some(dir);
        app.runs = RunSet::new(1).with_starter(starter);
        app
    });
    h.run_steps(2);
    h.state_mut().open_workspace(ws.clone());
    h.state_mut().continue_build();
    assert!(wait_for_user(&mut h, "A notes app"), "the running conversation is loaded");
    h.run_steps(2);
    // A feed taller than the window, and more lines than the box shows.
    let said: String = (0..60).map(|i| format!("Paragraph {i} of what the builder said.\n\n")).collect();
    assert!(runs.send(&ws.root, RunEvent::Agent(AgentEvent::TextDelta { text: said })));
    for i in 0..40 {
        assert!(runs.send(&ws.root, RunEvent::Step { step: Step::Build, text: format!("Building part {i}…") }));
        let input = serde_json::json!({"command": format!("echo step-{i:02}")});
        assert!(runs.send(&ws.root, RunEvent::Agent(AgentEvent::ToolStarted { call_id: format!("c{i}"), tool: "Bash".into(), input })));
    }
    let long = format!("cargo build --release --features {}", "a-long-feature,".repeat(30));
    let input = serde_json::json!({"command": long});
    assert!(runs.send(&ws.root, RunEvent::Agent(AgentEvent::ToolStarted { call_id: "long".into(), tool: "Bash".into(), input })));
    h.run_steps(3);
    h.get_by_label("More detail").click();
    // It opens over a few frames.
    h.run_steps(12);
    // From its title to the grip under it: ten lines and the card's edges.
    let tall = h.get_by_label("Drag to change the height").rect().top() - h.get_by_label("More detail").rect().bottom();
    assert!(tall >= 10.0 * LINE, "the box is {tall} points tall at the bottom of a long feed");
    let id = egui::Id::unique(("run_details", &ws.root));
    assert_eq!(Look::of(&h.ctx, id), Look::default());

    // One line, not cut off: the box scrolls sideways.
    // The box's line, under the status row's "Now: Running…".
    let long_line = |h: &Harness<'static, CraftApp>| {
        h.query_all_by_label_contains("Running cargo build --release").map(|n| n.rect()).max_by(|a, b| a.top().total_cmp(&b.top())).unwrap()
    };
    assert!(long_line(&h).height() <= LINE + 1.0, "{:?}", long_line(&h));
    h.get_by_label("Wrap long lines").click();
    h.run_steps(3);
    assert!(Look::of(&h.ctx, id).wrap);
    assert!(long_line(&h).height() > LINE * 1.5, "wrapped: {:?}", long_line(&h));

    // The edge: arrow keys while it has focus.
    h.get_by_label("Drag to change the height").focus();
    // egui keeps the arrows for a widget from its second frame with focus.
    h.run_steps(2);
    for _ in 0..3 {
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(1);
    }
    assert_eq!(Look::of(&h.ctx, id).height, Look::default().height + 3.0 * LINE);
    // The feed keeps its bottom in view, so the taller box moves up over the next frames.
    h.run_steps(4);

    // Its own window, here inside the app (tests have one window), until it's closed.
    // The box's own button, under its pinned line: the messages above it have one each too.
    let own = |h: &Harness<'static, CraftApp>| {
        let grip = h.get_by_label("Drag to change the height").rect().top();
        h.query_all_by_label("Open in its own window").map(|n| n.rect()).filter(|r| r.top() < grip).max_by(|a, b| a.top().total_cmp(&b.top())).unwrap()
    };
    h.hover_at(own(&h).center());
    h.run_steps(1);
    let at = own(&h).center();
    h.drag_at(at);
    h.drop_at(at);
    h.run_steps(3);
    assert_eq!(h.state().activity_windows.len(), 1);
    let window = h.get_by_label("Alpha: build activity").rect();
    // The window's own Close, not the title bar's.
    h.query_all_by_label("Close").find(|n| window.contains_rect(n.rect())).unwrap().click();
    h.run_steps(3);
    assert!(h.state().activity_windows.is_empty());
    assert!(h.query_by_label("Alpha: build activity").is_none());
    // The box is still at its newest line (a button over its scroll bar sent it to the top).
    let grip = h.get_by_label("Drag to change the height").rect();
    let last = long_line(&h);
    assert!(last.bottom() <= grip.top() && last.bottom() > grip.top() - 3.0 * LINE, "{last:?} above {grip:?}");
}

#[test]
fn a_long_waiting_note_leaves_the_live_activity_and_prompt_visible() {
    use craft_anything_ai::{
        AgentEvent,
        rebuild::{RunEvent, StandIns},
    };
    use craft_anything_engine::workspace::{Step, TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let size = egui::vec2(1280.0, 600.0);
    let mut h = harness_sized(size, move || stand_in_app(dir, &r));
    h.state_mut().open_workspace(ws.clone());
    h.state_mut().follow_up(Some("Add tags".into()));
    assert!(wait_for_user(&mut h, "A notes app"), "the running conversation's saved history is loaded");
    assert!(runs.send(&ws.root, RunEvent::Step { step: Step::Build, text: "Building the first version…".into() }));
    assert!(runs.send(
        &ws.root,
        RunEvent::Agent(AgentEvent::ToolStarted { call_id: "test".into(), tool: "Bash".into(), input: serde_json::json!({"command": "cargo test --quiet"}) })
    ));
    h.run_steps(4);

    let note = "Please make the notes sortable and keep the selected tags.\n".repeat(160);
    h.state_mut().state.project_input = note.trim_end().into();
    h.state_mut().send_message();
    h.run_steps(4);

    let prompt = h.get_by_label("Ask for a change").rect();
    assert!(prompt.bottom() <= size.y, "the prompt box is on the screen");
    let activity = h.query_all_by_label_contains("Now: Running cargo test --quiet").next().expect("the live activity is shown").rect();
    assert!(activity.top() >= 0.0 && activity.bottom() < prompt.top(), "the live activity is visible above the prompt");
    let details = h.get_by_label("More detail").rect();
    assert!(details.top() >= 0.0 && details.bottom() < prompt.top(), "the activity log can be opened");
    let send = h.get_by_label("Send now").rect();
    assert!(send.top() >= 0.0 && send.bottom() < activity.top(), "the waiting note's controls are reachable");
}

#[test]
fn a_build_that_stopped_part_way_offers_to_continue() {
    use craft_anything_ai::rebuild::{RunSet, StandIns};
    use craft_anything_ai::{AiConfig, BackendConfig, BackendEntry, BackendKind, BackendOptions};
    use craft_anything_engine::workspace::{Status, TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    // Paused by the person, and one the app closed on mid-build (its status still says Building).
    let mut paused = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    paused.set_status(Status::Stopped, "Paused. Send a message to continue.").unwrap();
    let mut cut = Workspace::create(d.path(), "Beta", "A timer app", TargetRef::None).unwrap();
    cut.set_status(Status::Building, "Building the first version…").unwrap();
    let runs = StandIns::new();
    let (dir, starter) = (d.path().to_path_buf(), runs.starter());
    let mut h = harness(move || {
        let engine = demo::engine(Mode::Beginner, true);
        let mut cfg = AiConfig::default();
        let agent = BackendConfig {
            name: "Claude Code".into(),
            kind: BackendKind::AgentCli,
            model: "claude-code".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        };
        cfg.upsert(BackendEntry { config: agent, options: BackendOptions::default() });
        engine.session().settings.ai = cfg.to_table().unwrap();
        let mut app = demo::app(engine);
        app.settings.projects_dir = Some(dir);
        app.runs = RunSet::new(1).with_starter(starter);
        app
    });
    h.run_steps(2);
    h.state_mut().refresh_projects();
    assert!(wait(&mut h, |app| app.projects.len() == 2), "both projects listed");
    h.state_mut().open_workspace(paused.clone());
    assert!(wait_for_user(&mut h, "A notes app"), "the paused conversation is loaded");
    h.run_steps(3);
    // In the feed, and on the project's status pill.
    assert!(h.query_all_by_label("Paused").count() >= 1);
    // #210: "enough now". It's kept as it is and stops offering to carry on.
    h.get_by_label("It's done").click();
    assert!(
        wait(&mut h, |app| app.workspace.as_ref().is_some_and(|w| w.manifest.status == Status::Ready)
            && app.state.feed.iter().any(|item| matches!(item, craft_anything_ui_egui::state::FeedItem::Step { text, .. }
            if text == craft_anything_engine::tools::project_tools::CALLED_DONE))),
        "called done and its saved conversation is loaded"
    );
    h.run_steps(3);
    assert_eq!(Workspace::open(&paused.root).unwrap().manifest.status, Status::Ready);
    assert!(h.query_by_label("Continue").is_none(), "nothing left to carry on");
    h.get_by_label(craft_anything_engine::tools::project_tools::CALLED_DONE);
    h.state_mut().open_workspace(cut.clone());
    assert!(wait_for_user(&mut h, "A timer app"), "the interrupted conversation is loaded");
    h.run_steps(3);
    h.get_by_label("Beta, Interrupted");
    h.get_by_label("This build stopped part-way");
    h.get_by_label("Continue").click();
    h.run_steps(3);
    assert_eq!(runs.continued(), std::slice::from_ref(&cut.root), "it carries on instead of starting over");
    assert!(h.query_by_label("This build stopped part-way").is_none(), "no card while it works");
}

#[test]
fn the_builders_open_questions_wait_above_the_prompt_box() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        a
    });
    h.run_steps(3);
    // In "Needs you", and only there: the panel beside the feed no longer lists them. They are one
    // line there, which opens to the list.
    let region = h.get_by_role_and_label(egui::accesskit::Role::Group, "Needs you").rect();
    let line = h.get_by_role_and_label(egui::accesskit::Role::DisclosureTriangle, "1 open question").rect();
    assert!(region.contains_rect(line), "{line:?} is in Needs you {region:?}");
    open_the_open_questions(&mut h);
    let region = h.get_by_role_and_label(egui::accesskit::Role::Group, "Needs you").rect();
    let question = h.get_by_label("Question 1 of 1: May the original's logo and text be reused, or must they be placeholders?").rect();
    assert!(region.contains_rect(question), "{question:?} is in Needs you {region:?}");
    h.get_by_label("Answer and You decide write into your message; nothing is sent until you send it.");
}

/// Past the first five, the rest of the open questions unfold in place and fold back, by keyboard
/// or click; the disclosure says whether it is open; a long question wraps inside "Needs you" (#3104).
#[test]
fn the_open_questions_past_the_first_five_unfold_in_place() {
    use egui_kittest::kittest::NodeT;
    let long = format!("Should the {} be kept as it is?", ["sign-in page's wording and the footer's links"; 6].join(", and the "));
    let questions: Vec<String> = (1..=6).map(|i| format!("Open question number {i}?")).chain([long.clone()]).collect();
    let size = egui::vec2(1920.0, 1152.0);
    let mut h = harness_sized(size, move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        a.facts.open_questions = questions;
        a
    });
    h.run_steps(3);
    open_the_open_questions(&mut h);
    h.get_by_label("Question 5 of 7: Open question number 5?");
    assert!(h.query_by_label("Question 6 of 7: Open question number 6?").is_none(), "the sixth waits behind the disclosure");
    let more = h.get_by_label("Show 2 more");
    assert_eq!(more.accesskit_node().role(), egui::accesskit::Role::DisclosureTriangle);
    assert_eq!(more.accesskit_node().data().is_expanded(), Some(false), "it says it is folded");
    more.focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(10);
    h.get_by_label("Question 6 of 7: Open question number 6?");
    h.get_by_label(&format!("Question 7 of 7: {long}"));
    let fewer = h.get_by_label("Show fewer");
    assert_eq!(fewer.accesskit_node().data().is_expanded(), Some(true), "it says it is open");
    // The long question wraps inside "Needs you" rather than widening it (docs/pitfalls.md, #2943);
    // it is scrolled into view there first, since only what is in view is painted.
    h.get_by_label(&format!("Question 7 of 7: {long}")).scroll_to_me();
    h.run_steps(5);
    let region = h.get_by_role_and_label(egui::accesskit::Role::Group, "Needs you").rect();
    let shapes = &h.output().shapes;
    let long_text: Vec<_> = shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.text() == long)).collect();
    assert!(long_text.iter().any(|s| matches!(&s.shape, egui::Shape::Text(t) if t.galley.rows.len() > 1)), "the long question wraps");
    for s in long_text {
        let right = s.shape.visual_bounding_rect().max.x;
        assert!(right <= region.right() + 0.5, "the long question draws to x = {right}, past Needs you {region:?}");
    }
    h.get_by_label("Show fewer").click();
    h.run_steps(10);
    assert!(h.query_by_label("Question 6 of 7: Open question number 6?").is_none(), "folded again");
    // Unfolded, they stay unfolded when the window narrows and the details fold to a tab.
    h.get_by_label("Show 2 more").click();
    h.run_steps(10);
    h.set_size(egui::vec2(760.0, 820.0));
    // Sizes measured on one frame are used on the next.
    h.run_steps(5);
    h.get_by_label("Question 6 of 7: Open question number 6?");
    h.get_by_label("Show fewer");
    // The details, opened over the feed, don't list them a second time.
    h.get_by_label("Show the side panel").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(10);
    h.get_by_label("Fold the side panel");
    assert_eq!(h.query_all_by_label("Question 6 of 7: Open question number 6?").count(), 1, "listed once, in Needs you");
}

#[test]
fn saves_a_picture_from_a_unity_bundle() {
    use craft_anything_testkit::games::{unity_bundle_with, unity_serialized_file, unity_texture2d};
    use craft_anything_ui_egui::{game_files, state::Modal};
    // A game whose only pictures are in a bundle: one DXT1 texture, its pixels in the bundle's .resS.
    let dir = tempfile::tempdir().unwrap();
    let (game, out) = (dir.path().join("Game"), dir.path().join("wall.png"));
    let aa = game.join("Game_Data/StreamingAssets/aa");
    std::fs::create_dir_all(&aa).unwrap();
    let wall = unity_texture2d("2022.3.62f1", "Wall", 4, 4, 10, None, Some(("archive:/CAB-0123456789abcdef/CAB-0123456789abcdef.resS", 0, 8)));
    let red = [0x00, 0xf8, 0x1f, 0x00, 0, 0, 0, 0];
    std::fs::write(aa.join("walls.bundle"), unity_bundle_with(&unity_serialized_file("2022.3.62f1", &[(28, wall)]), &red)).unwrap();
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::deep(&mut a);
        a
    });
    h.state_mut().state.screen = Screen::GameFiles;
    game_files::folder_picked(h.state_mut(), game);
    assert!(wait(&mut h, |a| !a.state.game.looking && !a.state.game.archives.is_empty()), "the bundle is found");
    let name = h.state().state.game.archives[0]["name"].as_str().unwrap().to_string();
    h.get_by_label(&name).click();
    assert!(wait(&mut h, |a| !a.state.game.loading && !a.state.game.rows.is_empty()), "its pictures are listed");
    h.run_steps(3);
    h.get_by_label("Wall");
    h.get_by_label("Save picture").click();
    h.run_steps(3);
    assert_eq!(h.state().state.modal, Some(Modal::GamePermission), "asked before anything is taken out");
    h.get_by_label("I have permission").click();
    h.run_steps(3);
    // Headless, the save dialog doesn't open; answer it as the person would.
    game_files::save_to(h.state_mut(), out.clone());
    assert!(wait(&mut h, |_| out.exists()), "the picture is saved");
    assert!(std::fs::read(&out).unwrap().starts_with(b"\x89PNG"));
}

#[test]
fn a_new_project_can_start_in_a_folder_that_already_has_the_persons_files() {
    use craft_anything_ai::rebuild::StandIns;
    use craft_anything_engine::workspace::{ExistingFiles, Workspace};
    use craft_anything_ui_egui::state::Modal;
    let (d, mine) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(mine.path().join("index.html"), "<p>hi</p>").unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.run_steps(2);
    h.state_mut().state.make.request = "Add a contact form".into();
    craft_anything_ui_egui::folders::picked(h.state_mut(), mine.path().to_path_buf());
    h.run_steps(3);
    assert!(matches!(h.state().state.modal, Some(Modal::ExistingFiles)), "it asks what the files are");
    h.get_by_label("Don't ask again (you can change this in Settings)").click();
    h.run_steps(2);
    h.get_by_label("They're my app: edit them in place").click();
    h.run_steps(3);
    assert!(h.state().state.modal.is_none());
    assert_eq!(h.state().state.make.existing, Some(ExistingFiles::Edit));
    assert_eq!(h.state().settings.existing_files, Some(ExistingFiles::Edit), "not asked again");
    h.get_by_label("Pick another folder…");

    h.state_mut().start_make();
    assert!(wait(&mut h, |a| a.creating.is_none() && a.workspace.is_some()), "made on a worker");
    let ws = Workspace::open(mine.path()).expect("the project is in the picked folder");
    assert!(ws.manifest.app_in_root && ws.app_dir() == mine.path());
    assert_eq!(std::fs::read_to_string(mine.path().join("index.html")).unwrap(), "<p>hi</p>");
    assert_eq!(runs.started(), [mine.path().to_path_buf()]);
    assert!(h.state().settings.project_folders.contains(&mine.path().to_path_buf()), "it stays in the list");
    assert!(wait(&mut h, |app| app.projects.iter().any(|w| w.root == mine.path())), "and is listed");
    assert_eq!(std::fs::read_dir(d.path()).map(|r| r.count()).unwrap_or(0), 0, "nothing in the projects folder");

    // The next folder with files uses the remembered answer.
    let other = tempfile::tempdir().unwrap();
    std::fs::write(other.path().join("notes.md"), "ideas").unwrap();
    craft_anything_ui_egui::folders::picked(h.state_mut(), other.path().to_path_buf());
    h.run_steps(2);
    assert!(h.state().state.modal.is_none() && h.state().state.make.existing == Some(ExistingFiles::Edit));
    h.state_mut().pause();
    assert!(runs.finish(mine.path()));
    h.run_steps(2);
}

/// "Work on my project": the person's own folder, its files edited in place without a question,
/// and the project named after it. An empty folder isn't taken; a folder that's a project opens.
#[test]
fn the_front_door_works_on_a_project_the_person_already_has() {
    use craft_anything_ai::rebuild::StandIns;
    use craft_anything_engine::workspace::{ExistingFiles, TargetRef, Workspace};
    let (d, mine, empty) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    std::fs::write(mine.path().join("index.html"), "<p>hi</p>").unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.run_steps(2);
    h.state_mut().state.make.target = TargetRef::Website { url: "https://example.com".into() };
    h.get_by_label("Work on my project").click();
    h.run_steps(3);
    assert!(h.state().state.make.mine && !h.state().state.make.look);
    assert_eq!(h.state().state.make.target, TargetRef::None, "nothing to recreate");
    h.get_by_label("Work on a project you already have");
    h.state_mut().state.make.request = "Add a contact form".into();
    h.run_steps(2);
    h.get_by_label("Start").click();
    h.run_steps(2);
    assert!(h.state().creating.is_none() && h.state().workspace.is_none(), "Start waits for a folder");

    craft_anything_ui_egui::folders::picked_own(h.state_mut(), empty.path().to_path_buf());
    h.run_steps(2);
    assert!(h.state().state.make.folder.is_none(), "an empty folder has nothing to work on");
    assert!(h.state().state.toasts.iter().any(|(text, err)| *err && text.contains("empty")));

    craft_anything_ui_egui::folders::picked_own(h.state_mut(), mine.path().to_path_buf());
    h.run_steps(3);
    assert!(h.state().state.modal.is_none(), "nothing asked: they're the app");
    assert_eq!(h.state().state.make.existing, Some(ExistingFiles::Edit));
    assert_eq!(h.state().settings.existing_files, None, "the answer in Settings is left alone");
    h.get_by_label("Pick another folder…");

    // Make never edits the folder picked here, and coming back asks for it again.
    h.get_by_label("Make my own version").click();
    h.run_steps(3);
    assert!(h.state().state.make.folder.is_none() && h.state().state.make.existing.is_none());
    craft_anything_ui_egui::folders::picked_own(h.state_mut(), mine.path().to_path_buf());
    assert!(h.state().state.make.folder.is_none(), "a dialog that ends after leaving the door is dropped");
    h.get_by_label("Work on my project").click();
    h.run_steps(3);
    h.get_by_label("Choose your project's folder…");
    craft_anything_ui_egui::folders::picked_own(h.state_mut(), mine.path().to_path_buf());
    h.state_mut().state.make.request = "Link the footer to https://example.com".into();
    h.run_steps(3);
    h.get_by_label("Start").click();
    assert!(wait(&mut h, |a| a.creating.is_none() && a.workspace.is_some()), "made on a worker");
    let ws = Workspace::open(mine.path()).expect("the project is the person's folder");
    assert!(ws.manifest.app_in_root && ws.app_dir() == mine.path());
    assert_eq!(ws.manifest.target, TargetRef::None, "an address in the request isn't an original");
    assert_eq!(ws.manifest.name, mine.path().file_name().unwrap().to_string_lossy(), "named after its folder");
    assert_eq!(std::fs::read_to_string(mine.path().join("index.html")).unwrap(), "<p>hi</p>");
    assert_eq!(runs.started(), [mine.path().to_path_buf()]);
    assert_eq!(std::fs::read_dir(d.path()).map(|r| r.count()).unwrap_or(0), 0, "nothing in the projects folder");

    // Back on the door, the same folder is a project now, so it opens.
    h.state_mut().state.make.mine = true;
    craft_anything_ui_egui::folders::picked_own(h.state_mut(), mine.path().to_path_buf());
    h.run_steps(2);
    assert!(h.state().state.toasts.iter().any(|(text, err)| !*err && text.contains("already a project")));
    h.state_mut().pause();
    assert!(runs.finish(mine.path()));
    h.run_steps(2);
}

/// A Godot project's files decide its engine: Start gets Godot, never the Unity that a request
/// reading as a game would.
#[test]
fn work_on_my_project_builds_with_the_engine_its_folder_uses() {
    use craft_anything_engines::game::{Builder, Inventory};
    use craft_anything_ui_egui::state::Modal;
    let mine = tempfile::tempdir().unwrap();
    std::fs::write(mine.path().join("project.godot"), "").unwrap();
    let mut h = harness_sized(egui::vec2(1280.0, 1120.0), || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.game_engines = Some(Inventory::default());
        a
    });
    h.run_steps(3);
    h.get_by_label("Work on my project").click();
    h.run_steps(3);
    craft_anything_ui_egui::folders::picked_own(h.state_mut(), mine.path().to_path_buf());
    h.state_mut().state.make.request = "Fix my game's jump".into();
    h.run_steps(3);
    assert_eq!(h.state().state.make.folder_stack.as_deref(), Some("Godot"));
    h.get_by_label("Start").click();
    h.run_steps(4);
    assert_eq!(h.state().state.modal, Some(Modal::Engine(Builder::Godot)));
}

#[test]
fn settings_list_projects_from_more_folders_and_remove_them_from_the_list_only() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let (d, more) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let elsewhere = Workspace::create(more.path(), "Elsewhere", "A timer", TargetRef::None).unwrap();
    let dir = d.path().to_path_buf();
    let mut h = harness(move || {
        let mut app = demo::app(demo::engine(Mode::Beginner, true));
        app.settings.projects_dir = Some(dir);
        app
    });
    h.run_steps(2);
    h.state_mut().add_project_folder(more.path().to_path_buf());
    assert!(wait(&mut h, |app| app.projects.iter().any(|w| w.root == elsewhere.root)), "its projects are listed");
    h.state_mut().state.settings_open = true;
    h.run_steps(3);
    h.get_by_label("Add a folder…");
    let label = format!("Stop listing {}", more.path().display());
    h.get_by_label(&label).click();
    assert!(wait(&mut h, |app| app.projects.iter().all(|w| w.root != elsewhere.root)), "off the list");
    assert!(h.state().settings.project_folders.is_empty());
    assert!(elsewhere.root.join("craft.json").is_file(), "nothing is deleted");
}

#[test]
fn a_typed_space_stays_in_a_settings_path() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Engines;
        a
    });
    h.run_steps(3);
    h.get_all_by_label("Ghidra folder").last().unwrap().focus();
    h.run_steps(2);
    h.get_all_by_label("Ghidra folder").last().unwrap().type_text("/opt/my ");
    h.run_steps(2);
    h.get_all_by_label("Ghidra folder").last().unwrap().type_text("tools");
    h.run_steps(2);
    assert_eq!(h.state().settings.engines.ghidra.install_dir, Some(std::path::PathBuf::from("/opt/my tools")));
}

#[test]
fn a_paragraph_is_drawn_as_one_piece_of_text() {
    use craft_anything_ui_egui::state::FeedItem;
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        a.state.feed.push(FeedItem::Agent { text: "The snake moves faster now and the score is bigger.".into(), streaming: false });
        a
    });
    h.run_steps(3);
    // Not one label per word: a screen reader reads it as one sentence, and a long reply is a
    // handful of widgets instead of hundreds.
    h.get_by_label("The snake moves faster now and the score is bigger.");
}

#[test]
fn long_agent_answers_do_not_push_the_conversation_under_the_sidebar() {
    use craft_anything_ui_egui::state::FeedItem;
    fn text_rects(shape: &egui::Shape, out: &mut Vec<egui::Rect>) {
        match shape {
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| text_rects(s, out)),
            egui::Shape::Text(text) if text.galley.text().contains("file:///") || text.galley.text().contains("long_component_") => {
                out.push(shape.visual_bounding_rect());
            }
            _ => {}
        }
    }
    let long_path = format!("C:\\Example\\{}\\source.rs", "long_component_".repeat(40));
    let long_link = format!("[source.rs](file:///C:/Example/{}/source.rs)", "nested_module/".repeat(40));
    let replies = [
        long_link,
        format!("`{long_path}`"),
        format!("```text\n{long_path}\n```"),
        "servidor IPC [engine.rs](file:///C:/Users/alice/MyDrive1/Documents/Craft%20Anything/demo1/app/src/engine.rs).".to_string(),
        include_str!("fixtures/message-width.md").to_string(),
    ];
    for size in [egui::vec2(1920.0, 1032.0), egui::vec2(1280.0, 820.0)] {
        for in_chat in [false, true] {
            for (case, reply) in replies.iter().enumerate() {
                let reply = reply.clone();
                let mut h = harness_sized(size, move || {
                    let mut a = demo::app(demo::engine(Mode::Beginner, true));
                    if in_chat {
                        demo::fill_ask(&mut a);
                        a.state.chat = vec![ChatItem::Assistant { text: "Before the long answer".into(), backend: None, streaming: false }];
                    } else {
                        demo::fill_project(&mut a);
                        a.state.feed = vec![FeedItem::Agent { text: "Before the long answer".into(), streaming: false }].into();
                    }
                    a
                });
                h.run_steps(3);
                if in_chat {
                    h.state_mut().state.chat.push(ChatItem::Assistant { text: reply.clone(), backend: None, streaming: false });
                    h.state_mut().state.chat.push(ChatItem::Assistant { text: "After the long answer".into(), backend: None, streaming: false });
                } else {
                    h.state_mut().state.feed.push(FeedItem::Agent { text: reply.clone(), streaming: false });
                    h.state_mut().state.feed.push(FeedItem::Agent { text: "After the long answer".into(), streaming: false });
                }
                h.run_steps(4);
                let composer = h.get_by_label(if in_chat { "Ask a question" } else { "Ask for a change" }).rect();
                let mut long = Vec::new();
                for shape in &h.output().shapes {
                    text_rects(&shape.shape, &mut long);
                }
                assert!(!long.is_empty(), "the answer was not painted");
                let after = h.get_by_label("After the long answer").rect();
                assert!(
                    long.iter().all(|r| r.left() >= composer.left() - 2.0 && r.right() <= composer.right() + 2.0)
                        && after.left() >= composer.left() - 1.0
                        && after.right() <= composer.right() + 1.0,
                    "the answer displaced the conversation: long={long:?}, answer={after:?}, composer={composer:?}, size={size:?}, chat={in_chat}, case={case}"
                );
            }
        }
    }
}

#[test]
fn make_says_who_builds_and_a_picked_builder_stays_with_the_project() {
    use craft_anything_ai::{BackendConfig, BackendKind, rebuild::StandIns};
    use craft_anything_engine::workspace::Workspace;
    let d = tempfile::tempdir().unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || {
        let mut a = stand_in_app(dir, &r);
        // Claude Code is set up, and so is an API key.
        let cfg = |name: &str, kind, model: &str| BackendConfig { name: name.into(), kind, model: model.into(), base_url: None, ssh_host: None, enabled: true };
        a.backends = vec![cfg("Claude", BackendKind::Anthropic, "claude-opus-5-5"), cfg("Claude Code", BackendKind::AgentCli, "claude-code")];
        a
    });
    h.run_steps(3);
    // The agent app builds by default, and every AI that can build is offered by name.
    let combo = h.get_all_by_label("Built by").last().unwrap();
    assert_eq!(combo.value().as_deref(), Some("Automatic (Claude Code)"));
    let names: Vec<String> = h.state().builder_choices().into_iter().map(|c| c.name).collect();
    assert_eq!(names, ["Claude", "Claude Code"]);
    // Picked explicitly, though it's also the default: it stays with the project.
    h.state_mut().state.make.ai = Some("Claude Code".into());
    h.run_steps(2);
    assert_eq!(h.get_all_by_label("Built by").last().unwrap().value().as_deref(), Some("Claude Code"));
    h.state_mut().state.make.request = "A notes app".into();
    h.state_mut().start_make();
    assert!(wait(&mut h, |a| a.creating.is_none() && a.workspace.is_some()));
    let root = h.state().workspace.as_ref().unwrap().root.clone();
    assert_eq!(Workspace::open(&root).unwrap().manifest.builder.as_deref(), Some("Claude Code"), "the project remembers it");
    h.state_mut().pause();
    assert!(runs.finish(&root));
    h.run_steps(2);
}

#[test]
fn a_turned_off_make_choice_says_who_builds_instead() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.backends.push(BackendConfig {
            name: "Off".into(),
            kind: BackendKind::Anthropic,
            model: "test-model".into(),
            base_url: None,
            ssh_host: None,
            enabled: false,
        });
        a.state.make.ai = Some("Off".into());
        a
    });
    h.run_steps(3);
    // The stale draft goes back to Automatic, and the toast says who builds instead.
    assert!(h.state().state.make.ai.is_none());
    assert_eq!(h.get_all_by_label("Built by").last().unwrap().value().as_deref(), Some("Automatic (Claude)"));
    assert!(h.state().state.toasts.iter().any(|(t, err)| !*err && t.contains("Off") && t.contains("Claude")), "{:?}", h.state().state.toasts);
}

#[test]
fn a_turned_off_or_removed_saved_builder_says_who_builds_instead() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.backends.push(BackendConfig {
            name: "Off".into(),
            kind: BackendKind::Anthropic,
            model: "test-model".into(),
            base_url: None,
            ssh_host: None,
            enabled: false,
        });
        a
    });
    h.run_steps(2);

    // A turned-off saved builder: the default builds, and the person is told which one.
    assert_eq!(h.state_mut().builder_backend(Some("Off")).as_deref(), Some("Claude"));
    assert!(h.state().state.toasts.iter().any(|(t, err)| !*err && t.contains("Off") && t.contains("Claude")), "{:?}", h.state().state.toasts);

    // A removed one too.
    assert_eq!(h.state_mut().builder_backend(Some("Gone")).as_deref(), Some("Claude"));
    assert!(h.state().state.toasts.iter().any(|(t, err)| !*err && t.contains("Gone") && t.contains("Claude")), "{:?}", h.state().state.toasts);

    // An enabled choice, and Automatic, say nothing.
    let quiet = h.state().state.toasts.len();
    assert_eq!(h.state_mut().builder_backend(Some("Claude")).as_deref(), Some("Claude"));
    assert_eq!(h.state_mut().builder_backend(None).as_deref(), Some("Claude"));
    assert_eq!(h.state().state.toasts.len(), quiet, "no replacement notice when nothing was replaced");
}

#[test]
fn with_nothing_to_build_with_start_offers_what_was_found_instead_of_a_dead_end() {
    use craft_anything_ui_egui::state::Modal;
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.backends.clear();
        a.detected = Some(Vec::new());
        a
    });
    h.run_steps(3);
    h.get_by_label("Building needs a coding agent such as Claude Code, or an AI with an API key.");
    h.state_mut().state.make.request = "A notes app".into();
    // The fixture supplies discovery results; keep host detection out of this UI test.
    h.state_mut().detecting = true;
    h.state_mut().start_make();
    h.run_steps(2);
    assert_eq!(h.state().state.modal, Some(Modal::NeedBuilder { start: true }));
    // The simulated discovery has now found an agent.
    h.state_mut().detecting = false;
    h.state_mut().detected = Some(demo::detected());
    h.run_steps(2);
    h.get_by_label("Look again");
    h.get_by_label("Use an API key…");
    assert!(h.state().can_build(), "an agent app that was found can build: one rule for the warning and Start");
    h.get_by_label("Build with Claude Code");
}

/// #2470: at 1366 x 768 a start dialog with several detected agents was taller than the window,
/// leaving its choices and buttons below the bottom edge with no way to scroll to them.
#[test]
fn a_tall_start_dialog_scrolls_at_1366_by_768() {
    use craft_anything_ai::{BackendConfig, BackendKind, Detected};
    use craft_anything_ui_egui::state::Modal;
    let mut h = harness_sized(egui::vec2(1366.0, 768.0), || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.detected = Some(
            (0..10)
                .map(|i| Detected {
                    suggestion: BackendConfig {
                        name: format!("Agent {i}"),
                        kind: BackendKind::AgentCli,
                        model: "claude-code".into(),
                        base_url: None,
                        ssh_host: None,
                        enabled: true,
                    },
                    reason: String::new(),
                    needs_key: false,
                    reason_parts: None,
                })
                .collect(),
        );
        a.state.modal = Some(Modal::NeedBuilder { start: true });
        a
    });
    h.run_steps(5);
    h.get_by_label("Build with Agent 9").scroll_to_me();
    h.run_steps(3);
    // The dialog's own viewport, not the window: an agent clipped by the scroll area must fail.
    let viewport = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("craft-modal-clip"))).expect("the dialog viewport was recorded");
    let agent = h.get_by_label("Build with Agent 9").rect();
    assert!(viewport.contains_rect(agent), "the last agent at {agent:?} is outside the dialog viewport {viewport:?}");
    h.get_by_label("Cancel").scroll_to_me();
    h.run_steps(3);
    let viewport = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("craft-modal-clip"))).expect("the dialog viewport was recorded");
    let cancel = h.get_by_label("Cancel").rect();
    assert!(viewport.contains_rect(cancel), "Cancel at {cancel:?} is outside the dialog viewport {viewport:?}");
    h.get_by_label("Cancel").click();
    h.run_steps(2);
    assert_eq!(h.state().state.modal, None);
}

/// The engine dialog opens while its inventory is still being looked up. When the inventory
/// arrives, the same dialog must use the new room instead of the short first frame's viewport.
#[test]
fn an_engine_dialog_uses_the_room_that_arrives_with_its_inventory() {
    use craft_anything_engines::game::Builder;
    use craft_anything_ui_egui::state::Modal;
    let mut h = harness_sized(egui::vec2(1366.0, 768.0), || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.game_engines = None;
        a.state.modal = Some(Modal::Engine(Builder::Unreal));
        a
    });
    h.run_steps(3);
    assert_eq!(h.state().state.modal, Some(Modal::Engine(Builder::Unreal)));
    h.state_mut().game_engines = Some(Default::default());
    h.run_steps(4);
    h.get_by_label("Get Unreal Engine");
    assert_eq!(h.state().state.modal, Some(Modal::Engine(Builder::Unreal)), "the same dialog grew");
    let clip = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("craft-modal-clip"))).expect("the dialog viewport was recorded");
    assert!(clip.height() >= 300.0, "the grown dialog's viewport is only {} points tall", clip.height());
    let close = h.query_all_by_label("Close").max_by(|a, b| a.rect().bottom().total_cmp(&b.rect().bottom())).expect("a Close button");
    close.scroll_to_me();
    h.run_steps(3);
    let close = h.query_all_by_label("Close").max_by(|a, b| a.rect().bottom().total_cmp(&b.rect().bottom())).expect("a Close button");
    let rect = close.rect();
    assert!(clip.contains_rect(rect), "the dialog's Close at {rect:?} is outside its viewport {clip:?}");
    close.click();
    h.run_steps(2);
    assert_eq!(h.state().state.modal, None);
}

/// #259: with only the Claude desktop app installed, the dialog says that building needs Claude
/// Code apart from it, instead of only "No coding agent was found".
#[test]
fn only_the_claude_desktop_app_is_named_when_nothing_can_build() {
    use craft_anything_ai::detect::DetectHint;
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.backends.clear();
        a.detected = Some(Vec::new());
        a
    });
    h.run_steps(3);
    h.state_mut().state.make.request = "A notes app".into();
    h.state_mut().start_make();
    // The dialog looks on this computer when it opens; let that finish before standing in for it.
    assert!(wait(&mut h, |a| !a.detecting));
    h.state_mut().detected = Some(Vec::new());
    h.state_mut().detect_hints = vec![DetectHint::ClaudeDesktopWithoutCli { app: "Claude".into() }];
    h.run_steps(2);
    h.get_by_label("No coding agent was found on this computer yet.");
    h.get_by_label("The Claude desktop app is installed, but building needs Claude Code, its separate command-line tool. Install Claude Code, sign in to it once in a terminal, then look again.");

    // Agents suggested from `~/.ssh/config` aren't checked, so the hint stays (review of #781).
    use craft_anything_ai::{BackendConfig, Detected};
    let remote = |name: &str| Detected {
        suggestion: BackendConfig {
            name: name.into(),
            kind: craft_anything_ai::BackendKind::AgentCli,
            model: "claude-code".into(),
            base_url: None,
            ssh_host: Some("box".into()),
            enabled: true,
        },
        reason: "From ~/.ssh/config".into(),
        needs_key: false,
        reason_parts: None,
    };
    h.state_mut().detected = Some(vec![remote("Claude Code on box")]);
    h.run_steps(2);
    h.get_by_label("The Claude desktop app is installed, but building needs Claude Code, its separate command-line tool. Install Claude Code, sign in to it once in a terminal, then look again.");
    // An agent found on this computer can build, so the hint goes.
    let mut local = remote("Codex");
    local.suggestion.ssh_host = None;
    local.suggestion.model = "codex".into();
    h.state_mut().detected = Some(vec![remote("Claude Code on box"), local]);
    h.run_steps(2);
    assert!(h.query_by_label("The Claude desktop app is installed, but building needs Claude Code, its separate command-line tool. Install Claude Code, sign in to it once in a terminal, then look again.").is_none());
}

/// What the left-out line says, if it is on screen. It must be a polite live region wherever it is.
fn left_out_text(h: &Harness<'_, CraftApp>) -> Option<String> {
    use egui_kittest::kittest::NodeT;
    h.query_by_label_contains("Some searches didn't finish, so something may be missing:").map(|line| {
        let node = line.accesskit_node();
        assert_eq!(node.live(), egui::accesskit::Live::Polite);
        node.label().or_else(|| node.value()).unwrap_or_default()
    })
}

/// A scan that left a part out says so where that part's results would be listed, so the list isn't
/// taken for all there is. The builder dialog and the coding agents' tab name agent searches, the
/// providers' tab names servers, and a missed agent search keeps the coding agents' tab in front.
#[test]
fn a_search_that_was_left_out_is_named_beside_the_list() {
    use craft_anything_ai::Detected;
    use craft_anything_ai::detect::{LeftOut, Part, Why};
    use craft_anything_ui_egui::detect_tabs::DetectTab;
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.backends.clear();
        a.detected = Some(Vec::new());
        a
    });
    h.run_steps(3);
    h.state_mut().state.make.request = "A notes app".into();
    h.state_mut().start_make();
    // The dialog looks on this computer when it opens; let that finish before standing in for it.
    assert!(wait(&mut h, |a| !a.detecting));
    let server = LeftOut { part: Part::LocalServer { label: "A".into(), base: "http://127.0.0.1:1/v1".into() }, why: Why::TimedOut };
    let agent = LeftOut { part: Part::OpenCodeSearch, why: Why::TimedOut };
    let names_the_agent_only = |text: Option<String>| text.is_some_and(|t| t.contains("OpenCode") && !t.contains("127.0.0.1"));
    let names_the_server_only = |text: Option<String>| text.is_some_and(|t| t.contains("http://127.0.0.1:1/v1") && !t.contains("OpenCode"));
    let show = |h: &mut Harness<'_, CraftApp>, tab: Option<DetectTab>, left_out: &[&LeftOut]| {
        h.state_mut().state.detect_tab = tab;
        h.state_mut().detect_left_out = left_out.iter().map(|l| (*l).clone()).collect();
        h.run_steps(3);
        left_out_text(h)
    };

    h.state_mut().detected = Some(Vec::new());
    assert_eq!(show(&mut h, None, &[&server]), None, "a local server isn't a coding agent");
    assert!(names_the_agent_only(show(&mut h, None, &[&server, &agent])));

    // Settings → AI: each tab names its own searches.
    h.state_mut().state.modal = None;
    h.state_mut().state.settings_open = true;
    h.state_mut().state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
    assert!(names_the_agent_only(show(&mut h, None, &[&server, &agent])));
    assert!(names_the_server_only(show(&mut h, Some(DetectTab::Providers), &[&server, &agent])));
    assert_eq!(show(&mut h, Some(DetectTab::Harnesses), &[&server]), None, "the coding agents' list is complete");

    // With only a provider found, the providers' tab opens first, unless an agent may be missing.
    let provider = Detected {
        suggestion: BackendConfig {
            name: "Fixture provider".into(),
            kind: BackendKind::Openai,
            model: "m".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        },
        reason: "Fixture".into(),
        needs_key: false,
        reason_parts: None,
    };
    h.state_mut().detected = Some(vec![provider]);
    assert!(names_the_agent_only(show(&mut h, None, &[&agent])));
    assert!(names_the_server_only(show(&mut h, None, &[&server])));

    // The first-run screen follows the same rules.
    h.state_mut().state.settings_open = false;
    h.state_mut().settings.first_run_done = false;
    h.state_mut().state.first_run = FirstRunStep::Brain;
    assert!(names_the_agent_only(show(&mut h, None, &[&server, &agent])));
    assert!(names_the_server_only(show(&mut h, Some(DetectTab::Providers), &[&server, &agent])));
}

/// #140: in Settings → AI, the providers' tab says why LM Studio isn't listed when it is installed
/// with its server off, also while another model server is listed, and, while no model server is
/// listed, that one is found only while it runs.
#[test]
fn settings_say_why_no_model_server_is_listed() {
    use craft_anything_ai::Detected;
    use craft_anything_ai::detect::DetectHint;
    use craft_anything_ui_egui::detect_tabs::DetectTab;
    const HINT: &str = "LM Studio is installed, but its local server isn't running. Start the server in LM Studio, load a model, then press Detect.";
    const ONLY_WHILE_RUNNING: &str = "Model servers on this computer, such as llama.cpp, LM Studio or Ollama, are found only while they run. One on another port or computer can be added on the Custom endpoint tab.";
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.backends.clear();
        a
    });
    h.run_steps(3);
    h.state_mut().state.settings_open = true;
    h.state_mut().state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
    h.state_mut().state.detect_tab = Some(DetectTab::Providers);
    h.run_steps(3);
    // Opening Settings may look on this computer; let that finish before standing in for it.
    assert!(wait(&mut h, |a| !a.detecting));
    let found = |kind: BackendKind, base_url: Option<&str>| Detected {
        suggestion: BackendConfig { name: "Fixture".into(), kind, model: "m".into(), base_url: base_url.map(Into::into), ssh_host: None, enabled: true },
        reason: "Fixture".into(),
        needs_key: true,
        reason_parts: None,
    };
    h.state_mut().detected = Some(vec![found(BackendKind::Gemini, None)]);
    h.state_mut().detect_hints = vec![DetectHint::LmStudioServerOff];
    h.run_steps(3);
    h.get_by_label(HINT);
    h.get_by_label(ONLY_WHILE_RUNNING);
    // Another model server listed (Ollama): the hint about LM Studio stays, the general line goes.
    h.state_mut().detected = Some(vec![found(BackendKind::OpenaiCompatible, Some("http://127.0.0.1:11434/v1"))]);
    h.run_steps(3);
    h.get_by_label(HINT);
    assert!(h.query_by_label(ONLY_WHILE_RUNNING).is_none());
    // A scan without the hint: it's gone.
    h.state_mut().detect_hints.clear();
    h.run_steps(3);
    assert!(h.query_by_label(HINT).is_none());
}

/// The discovery tabs and Detect action stay separate and evenly spaced in Settings → AI.
#[test]
fn ai_discovery_controls_have_even_spacing() {
    for (width, mode, count) in [(760.0, Mode::Beginner, 0), (900.0, Mode::Experienced, 0), (1280.0, Mode::Beginner, 12), (1280.0, Mode::Experienced, 12)] {
        let mut h = harness_sized(egui::vec2(width, 1000.0), move || {
            let mut a = demo::app(demo::engine(mode, true));
            a.backends.clear();
            a.detected = Some(
                [BackendKind::Openai, BackendKind::AgentCli]
                    .into_iter()
                    .flat_map(|kind| {
                        (0..count).map(move |i| craft_anything_ai::Detected {
                            suggestion: BackendConfig {
                                name: format!("Fixture {kind:?} {i}"),
                                kind,
                                model: "fixture".into(),
                                base_url: None,
                                ssh_host: None,
                                enabled: true,
                            },
                            reason: "Controlled discovery result".into(),
                            needs_key: false,
                            reason_parts: None,
                        })
                    })
                    .collect(),
            );
            a.state.settings_open = true;
            a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
            a
        });
        h.run_steps(4);
        // Coding agents come first (#186), then providers, then Detect.
        let harnesses = h.get_by_label(&format!("Coding agents ({count})")).rect();
        let providers = h.get_by_label(&format!("Providers ({count})")).rect();
        let custom = h.get_by_label("Custom endpoint").rect();
        let detect = h.get_by_label("Detect").rect();
        assert!(
            [harnesses, providers, custom].iter().all(|tab| !tab.intersects(detect)),
            "controls overlap at {width}: {harnesses:?}, {providers:?}, {custom:?}, {detect:?}"
        );
        // The tabs are one segmented switch: its segments meet, and Detect follows the whole switch.
        let seams = [providers.left() - harnesses.right(), custom.left() - providers.right()];
        assert!(seams.iter().all(|gap| gap.abs() <= 0.5), "the switch's segments part at {width}: {seams:?}");
        if detect.top() < custom.bottom() {
            // Detect fits on the switch's row: a visible gap after it, centred on it.
            let action_gap = detect.left() - custom.right();
            assert!(action_gap > 0.0, "controls need a visible gap at {width}");
            assert!((detect.center().y - custom.center().y).abs() <= 0.5, "Detect {detect:?} is off the switch's middle {custom:?}");
        } else {
            // It wraps with them: the next row starts where the tabs do.
            // The switch sits in a tray a few points in from its row.
            assert!(
                (detect.left() - harnesses.left()).abs() <= craft_anything_ui_egui::theme::space::XS + 0.5,
                "Detect wrapped to {detect:?}, tabs start at {harnesses:?}"
            );
        }
        h.get_by_label(&format!("Providers ({count})")).click();
        h.run_steps(2);
        assert_eq!(h.state().state.detect_tab, Some(craft_anything_ui_egui::detect_tabs::DetectTab::Providers));
    }
}

/// A long reason on a card for an AI found on this computer wraps beside its Add button; it used
/// to stay on one line and run on under the button.
#[test]
fn a_found_ais_long_reason_wraps_beside_its_add_button() {
    use craft_anything_ai::Detected;
    let reason = "Found the claude command on this computer, in a folder that another account's settings also point at, so adding it here uses the same sign-in as that one.";
    let found = Detected {
        suggestion: BackendConfig {
            name: "Claude Code".into(),
            kind: BackendKind::AgentCli,
            model: "claude-code".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        },
        reason: reason.into(),
        needs_key: false,
        reason_parts: None,
    };
    let mut h = harness_sized(egui::vec2(900.0, 1000.0), move || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        a.backends.clear();
        a.detected = Some(vec![found]);
        // The fixture is the discovery result; keep host detection out of this UI test.
        a.detecting = true;
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a
    });
    h.run_steps(4);
    let text = h.get_by_label(reason).rect();
    // The card's Add is the one on the reason's lines (the address form below has one too).
    let add = h.query_all_by_label("Add").map(|n| n.rect()).find(|r| r.top() < text.bottom() && r.bottom() > text.top() - 30.0);
    let add = add.expect("the card has an Add button beside its text");
    assert!(text.right() <= add.left(), "the reason ({text:?}) ends before the Add button ({add:?})");
    assert!(text.height() > 20.0, "the reason wraps onto more than one line ({text:?})");
}

#[test]
fn an_ai_can_be_turned_off_and_removed_in_settings() {
    use craft_anything_ai::rebuild::StandIns;
    let d = tempfile::tempdir().unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || {
        let mut a = stand_in_app(dir, &r);
        a.backends = a.hub.backends();
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a
    });
    h.run_steps(3);
    h.get_by_label("Turn off").click();
    assert!(wait(&mut h, |a| a.backends.first().is_some_and(|b| !b.enabled)), "kept, but off");
    assert!(!h.state().can_build(), "an AI that's off doesn't build");
    h.run_steps(2);
    h.get_by_label("Remove Claude Code").click();
    h.run_steps(2);
    h.get_by_label("Remove it and its key").click();
    assert!(wait(&mut h, |a| a.backends.is_empty()), "removed");
}

/// A key save for a backend is still running: its Remove must not start, or the save can write
/// the key back after the backend and its key are gone.
#[test]
fn a_backend_cant_be_removed_while_its_key_is_being_saved() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        a.hub
            .add_backend(
                BackendConfig {
                    name: "OpenAI test".into(),
                    kind: BackendKind::Openai,
                    model: "gpt-test".into(),
                    base_url: None,
                    ssh_host: None,
                    enabled: true,
                },
                None,
            )
            .unwrap();
        a.backends = a.hub.backends();
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a
    });
    h.run_steps(3);
    h.get_by_label("Remove OpenAI test").click();
    h.run_steps(2);
    h.state_mut().backend_key_pending.insert("OpenAI test".into());
    h.run_steps(2);
    h.get_by_label("Remove it and its key").click();
    h.run_steps(3);
    assert!(h.state().backends.iter().any(|b| b.name == "OpenAI test"), "the backend stays while its key is being saved");
    h.state_mut().backend_key_pending.remove("OpenAI test");
    h.run_steps(2);
    h.get_by_label("Remove it and its key").click();
    assert!(wait(&mut h, |a| a.backends.iter().all(|b| b.name != "OpenAI test")), "removed once the key save finished");
}

#[test]
fn start_is_in_view_at_a_common_window_height() {
    use craft_anything_engine::workspace::TargetRef;
    for app_target in [false, true] {
        let mut h = harness_sized(egui::vec2(1280.0, 900.0), move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            if app_target {
                // An app to recreate adds the Clean room / Deep choice.
                a.state.make.target = TargetRef::Local { path: std::path::PathBuf::from("/samples/calculator") };
            }
            a
        });
        h.run_steps(3);
        let bottom = h.get_by_label("Start").rect().max.y;
        assert!(bottom <= 900.0 - 16.0, "Start ends at {bottom} px with an app picked: {app_target}");
    }
}

#[test]
fn typed_drafts_come_back_after_a_restart_and_stay_with_their_project() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    struct Mem(std::collections::HashMap<String, String>);
    impl eframe::Storage for Mem {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_string(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let b = Workspace::create(d.path(), "Beta", "A snake game", TargetRef::None).unwrap();
    let mut first = demo::app(demo::engine(Mode::Beginner, true));
    first.state.make.request = "A website for my bakery".into();
    first.open_workspace(a.clone());
    first.state.project_input = "Make the notes bold".into();
    // Another project: its own box, empty; Alpha's text waits for Alpha.
    first.open_workspace(b.clone());
    assert!(first.state.project_input.is_empty(), "one project's text doesn't follow you to the next");
    first.state.project_input = "Make it faster".into();
    first.open_workspace(a.clone());
    assert_eq!(first.state.project_input, "Make the notes bold");
    let mut storage = Mem(Default::default());
    eframe::App::save(&mut first, &mut storage);

    let mut next = demo::app(demo::engine(Mode::Beginner, true));
    next.load_prefs(Some(&storage));
    assert_eq!(next.state.make.request, "A website for my bakery", "Make's draft is kept");
    assert_eq!(next.state.project_input, "Make the notes bold", "the open project's draft is kept");
    next.open_workspace(b);
    assert_eq!(next.state.project_input, "Make it faster", "and every other project's");
}

#[test]
fn the_ask_screen_waits_only_for_its_own_answer() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.screen = Screen::Ask;
        a
    });
    h.run_steps(2);
    // A long job that isn't the conversation (a download, a build's helper).
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let other = h.state_mut().jobs.spawn("Download an engine", true, move |j| {
        while matches!(rx.recv_timeout(Duration::from_millis(20)), Err(std::sync::mpsc::RecvTimeoutError::Timeout)) && !j.cancel.is_cancelled() {}
        Ok(craft_anything_ui_egui::Done::Nothing)
    });
    h.run_steps(2);
    assert!(!h.state().answering());
    assert!(h.query_by_label("Working on your answer").is_none(), "a download isn't an answer");
    h.state_mut().stop();
    h.run_steps(2);
    assert!(h.state().jobs.running().any(|j| j.id == other), "Stop on the Ask screen leaves other jobs alone");
    drop(tx);
    assert!(wait(&mut h, |a| a.jobs.running().next().is_none()));
}

#[test]
fn closing_the_ghidra_question_means_the_project_doesnt_start_later() {
    use craft_anything_ui_egui::state::Modal;
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.ghidra.start_after = Some(Box::new(a.state.make.clone()));
        a.state.modal = Some(Modal::Ghidra);
        a
    });
    h.run_steps(2);
    h.key_press(egui::Key::Escape);
    h.run_steps(2);
    assert!(h.state().state.modal.is_none());
    assert!(h.state().ghidra.start_after.is_none(), "dismissed with nothing downloading: nothing waits for Ghidra");
}

#[test]
fn a_project_that_needs_you_says_so_in_the_sidebar() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_projects(&mut a);
        let root = a.projects.iter().find(|w| w.manifest.name == "Snake").unwrap().root.clone();
        a.asking.insert(root);
        a
    });
    h.run_steps(3);
    h.get_by_label("Snake, Needs you");
}

#[test]
fn a_paused_build_shows_where_it_stopped() {
    use craft_anything_ai::rebuild::Step;
    use craft_anything_engine::workspace::{Status, TargetRef, Workspace};
    use craft_anything_ui_egui::state::FeedItem;
    let d = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
    ws.manifest.status = Status::Stopped;
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a.state.feed = vec![
            FeedItem::Step { step: Step::Study, text: "Studying".into() },
            FeedItem::Step { step: Step::Build, text: "Building".into() },
            FeedItem::Paused,
        ]
        .into();
        a
    });
    h.run_steps(3);
    h.get_by_label("Study: Done");
    h.get_by_label("Build: Stopped here");
    assert!(h.query_by_label("Pause").is_none(), "nothing to pause");
}

#[test]
fn opening_another_target_starts_a_new_conversation() {
    use craft_anything_ui_egui::state::ChatItem;
    let d = tempfile::tempdir().unwrap();
    let other = d.path().join("notes.txt");
    std::fs::write(&other, "hello").unwrap();
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::deep(&mut a);
        a.state.chat = vec![ChatItem::User("What does the calculator's % key do?".into())];
        a
    });
    h.run_steps(3);
    h.state_mut().open_path(other);
    assert!(wait(&mut h, |a| !a.state.chat.iter().any(|c| matches!(c, ChatItem::User(t) if t.contains("calculator")))), "answers about two things don't mix");
}

#[test]
fn advanced_mode_keeps_projects_and_their_questions_in_sight() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_project(&mut a);
        a
    });
    h.run_steps(3);
    // The project's approval is on screen in Advanced mode too, with the sidebar beside it: its
    // choices once, in Needs you, and its card a row in the feed.
    assert_eq!(h.query_all_by_label("Allow once").count(), 1, "once, in Needs you");
    h.get_by_label("Workbench").click();
    h.run_steps(3);
    assert_eq!(h.state().state.screen, Screen::Workbench);
    h.get_by_label("Projects and builds").click();
    h.run_steps(3);
    assert_eq!(h.state().state.screen, Screen::Project, "back to the open project");
    assert_eq!(h.query_all_by_label("Allow once").count(), 1, "once, in Needs you");
}

#[test]
fn opening_a_same_content_copy_keeps_the_target_and_conversation() {
    let dir = tempfile::tempdir().unwrap();
    let original = dir.path().join("original.txt");
    let copy = dir.path().join("copy.txt");
    std::fs::write(&original, "the same target content").unwrap();
    std::fs::copy(&original, &copy).unwrap();
    let first = original.clone();
    let mut h = harness(move || {
        let mut app = demo::app(demo::engine(Mode::Experienced, true));
        demo::deep(&mut app);
        app.open_path(first);
        app
    });
    assert!(wait(&mut h, |a| a.view.active_target().is_some_and(|t| t.path == original)));
    h.state_mut().state.chat.push(ChatItem::User("Keep this question".into()));
    h.state_mut().open_path(copy.clone());
    assert!(wait(&mut h, |a| a.settings.recent.first() == Some(&copy)), "the second open completed");
    assert_eq!(h.state().view.active_target().unwrap().path, original);
    assert!(h.state().state.chat.iter().any(|item| matches!(item, ChatItem::User(text) if text == "Keep this question")));
}

#[test]
fn opening_the_workbench_from_a_project_opens_its_own_target() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use craft_anything_ui_egui::state::Fill;
    let d = tempfile::tempdir().unwrap();
    let other = d.path().join("other.txt");
    std::fs::write(&other, "something else that was open").unwrap();
    let path = d.path().join("notes.jar");
    std::fs::write(&path, craft_anything_testkit::java::notes_jar()).unwrap();
    // A project of its own, beside the target it was started from.
    let projects = d.path().join("projects");
    let ws = Workspace::create(&projects, "Notes", "Rebuild this app", TargetRef::Local { path: path.clone() }).unwrap();
    let first = other.clone();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::deep(&mut a);
        a.open_path(first);
        a
    });
    assert!(wait(&mut h, |a| a.view.active_target().is_some_and(|t| t.path == other)), "the other file is open");
    h.state_mut().state.rail = RailKind::Classes;
    h.state_mut().open_workspace(ws);
    h.run_steps(3);
    assert_eq!(h.state().state.screen, Screen::Project);
    settle(&mut h);
    h.get_by_label("Open in the workbench").click();
    assert!(
        wait(&mut h, |a| a.state.screen == Screen::Workbench && a.view.active_target().is_some_and(|t| t.path == path)),
        "the workbench shows the project's own target"
    );
    // Its class list comes from the jar's own tool, not the one for the file shown before.
    assert!(
        wait(&mut h, |a| matches!(a.state.lists.get(&RailKind::Classes), Some(Fill::Ready(e)) if e.operation == "java_classes_find")),
        "{:?}",
        h.state().state.lists.get(&RailKind::Classes)
    );
}

#[test]
fn the_website_dialog_is_ready_to_type_into() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.modal = Some(craft_anything_ui_egui::state::Modal::Website);
        a
    });
    h.run_steps(3);
    assert!(h.get_by_label("Website address").is_focused());
}

#[test]
fn a_project_is_renamed_duplicated_and_deleted_from_its_page() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use craft_anything_ui_egui::state::Modal;
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    let root = ws.root.clone();
    let dir = d.path().to_path_buf();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.settings.projects_dir = Some(dir);
        a.open_workspace(ws);
        a
    });
    settle(&mut h);
    open_more(&mut h);
    h.get_by_label("Rename…").click();
    h.run_steps(2);
    assert_eq!(h.state().state.modal, Some(Modal::Rename(root.clone())));
    h.state_mut().state.rename_input = "Snake II".into();
    h.run_steps(1);
    assert!(h.get_by_label("Project name").is_focused(), "ready to type");
    h.key_press(egui::Key::Enter);

    assert!(wait(&mut h, |a| a.workspace.as_ref().is_some_and(|w| w.manifest.name == "Snake II")), "renamed through project_rename");

    settle(&mut h);
    open_more(&mut h);
    h.get_by_label("Duplicate").click();
    assert!(wait(&mut h, |a| a.projects.iter().any(|w| w.manifest.name == "Snake II copy")), "the copy is listed");

    settle(&mut h);
    open_more(&mut h);
    h.get_by_label("Delete…").click();
    h.run_steps(2);
    h.get_by_label("Delete Snake II?");
    h.get_by_label("Delete it").click();
    assert!(wait(&mut h, |a| a.workspace.is_none() && a.state.screen == Screen::Home));
    assert!(!root.exists());
    assert!(wait(&mut h, |a| a.projects.len() == 1), "only the copy is left");
}

#[test]
fn messages_float_over_the_screen_and_an_error_isnt_replaced() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        a
    });
    h.run_steps(3);
    let before = h.get_by_label("Ask for a change").rect();
    h.state_mut().toast("Couldn't save the settings.", true);
    h.state_mut().toast("Opened example.com", false);
    h.run_steps(3);
    h.get_by_label("Couldn't save the settings.");
    h.get_by_label("Opened example.com");
    assert_eq!(h.get_by_label("Ask for a change").rect(), before, "the screen under the messages doesn't move");
}

/// The demo project, finished, with nothing waiting and a website to open: the bar has all it can.
fn finished_site() -> CraftApp {
    let mut a = demo::app(demo::engine(Mode::Beginner, true));
    demo::fill_project(&mut a);
    nothing_waiting(&mut a);
    a.facts.site = true;
    a
}

/// One of the bar's controls: the node with `label` on the More button's row.
fn on_bar(h: &Harness<'static, CraftApp>, label: &str) -> Option<egui::Rect> {
    let more = h.get_by_role_and_label(egui::accesskit::Role::Button, "More").rect();
    h.query_all_by_label(label).map(|n| n.rect()).find(|r| (r.center().y - more.center().y).abs() < more.height() / 2.0)
}

/// R2.14: the bar over the project's page has its name, its status, the button that shows what it
/// made and More; the side panel no longer has the status, the result button or the rare actions,
/// and the window's title bar no longer names the project a second time.
#[test]
fn the_project_bar_has_the_status_and_result_and_the_side_panel_lost_them() {
    use egui::accesskit::Role;
    let mut h = harness(finished_site);
    h.run_steps(5);
    let more = h.get_by_role_and_label(Role::Button, "More").rect();
    let name = h.get_by_role_and_label(Role::Heading, "example.com").rect();
    let status = on_bar(&h, "Ready").expect("the status is in the bar");
    let result = on_bar(&h, "Open the website").expect("the result button is in the bar");
    assert!(on_bar(&h, "example.com").is_some(), "the name is in the bar");
    assert!(
        name.right() <= status.left() && status.right() <= result.left() && result.right() <= more.left(),
        "left to right: name {name:?}, status {status:?}, result {result:?}, More {more:?}"
    );
    let side = h.get_by_label("Progress").rect();
    assert!(more.bottom() <= side.top(), "the bar is over the side panel");
    assert_eq!(h.query_all_by_label("example.com").count(), 1, "the project is named once on the page");
    // The status once, in the bar, and no second button shows the result beside the feed (the
    // finish card in the feed keeps its own).
    assert_eq!(h.query_all_by_label("Ready").count(), 1, "the status is said once");
    assert!(
        h.query_all_by_label("Open the website").filter(|n| n.rect().top() > more.bottom()).all(|n| n.rect().right() < side.left()),
        "no result button in the side panel"
    );
    for gone in
        ["Rename", "Rename…", "Duplicate", "Delete the project", "Delete…", "Build limits…", "Export a build report", "Spending limit", "Command time limit"]
    {
        assert!(h.query_by_label(gone).is_none(), "{gone} is not on the page until More is opened");
    }
}

/// The rare actions are in the More menu, delete last and apart from the rest, and the button says
/// whether its menu is open.
#[test]
fn the_more_menu_holds_the_rare_actions_with_delete_last() {
    use egui::accesskit::Role;
    let mut h = harness(finished_site);
    h.run_steps(5);
    assert_eq!(h.get_by_role_and_label(Role::Button, "More").accesskit_node().data().is_expanded(), Some(false), "it says it is closed");
    open_more(&mut h);
    assert_eq!(h.get_by_role_and_label(Role::Button, "More").accesskit_node().data().is_expanded(), Some(true), "it says it is open");
    let entries = more_entries(&h);
    let names: Vec<&str> = entries.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["Rename…", "Duplicate", "Build limits…", "Export a build report", "Delete…"], "the rare actions, delete last");
    let gap = |a: usize, b: usize| entries[b].1.top() - entries[a].1.bottom();
    assert!(gap(3, 4) > gap(0, 1), "delete is set apart from the rest: {entries:?}");
}

/// The More button is reached by Tab after the result button, opens with Enter or Space onto its
/// first entry, the arrow keys move in it, and Esc closes it, gives the keyboard back to the button
/// and leaves the page where it was.
#[test]
fn the_more_menu_works_by_keyboard_and_esc_returns_to_its_button() {
    use egui::accesskit::Role;
    let mut h = harness(finished_site);
    h.run_steps(5);
    let more = |h: &Harness<'static, CraftApp>| h.get_by_role_and_label(Role::Button, "More").accesskit_node().data().is_expanded();
    let result = on_bar(&h, "Open the website").expect("the result button is in the bar");
    h.query_all_by_label("Open the website").find(|n| n.rect() == result).expect("the bar's result button").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(2);
    assert!(h.get_by_role_and_label(Role::Button, "More").is_focused(), "Tab goes from the result button to More");
    for open_with in [egui::Key::Enter, egui::Key::Space] {
        h.key_press(open_with);
        h.run_steps(4);
        assert_eq!(more(&h), Some(true), "{open_with:?} opens the menu");
        assert!(h.get_by_role_and_label(Role::MenuItem, "Rename…").is_focused(), "{open_with:?}: the keyboard is on the first entry");
        h.key_press(egui::Key::ArrowDown);
        h.run_steps(3);
        assert!(h.get_by_role_and_label(Role::MenuItem, "Duplicate").is_focused(), "Down moves to the next entry");
        h.key_press(egui::Key::Escape);
        h.run_steps(4);
        assert!(h.query_all_by_role(Role::MenuItem).next().is_none(), "Esc closes the menu");
        assert_eq!(more(&h), Some(false));
        assert!(h.get_by_role_and_label(Role::Button, "More").is_focused(), "and gives the keyboard back to More");
        assert_eq!(h.state().state.screen, Screen::Project, "Esc in the menu doesn't leave the page");
    }
}

/// In the smallest window, and at 200% there, the bar's parts stay in order inside the window: the
/// name is cut short (and named whole) before a button loses its words.
#[test]
fn a_narrow_window_cuts_the_project_name_before_the_bar_s_buttons() {
    use egui::accesskit::Role;
    let long = "A project with a name much longer than any window has room for".to_string();
    let named = long.clone();
    let mut h = harness_sized(egui::vec2(760.0, 520.0), move || {
        let mut a = finished_site();
        if let Some(ws) = a.workspace.as_mut() {
            ws.manifest.name = named;
        }
        a
    });
    for zoom in [1.0, 2.0] {
        h.ctx.set_zoom_factor(zoom);
        h.run_steps(6);
        let width = h.ctx.content_rect().width();
        let name = h.get_by_role_and_label(Role::Heading, &long).rect();
        let status = on_bar(&h, "Ready").expect("the status is in the bar");
        let result = on_bar(&h, "Open the website").expect("the result button is in the bar");
        let more = h.get_by_role_and_label(Role::Button, "More").rect();
        assert!(
            name.right() <= status.left() + 0.5 && status.right() <= result.left() + 0.5 && result.right() <= more.left() + 0.5 && more.right() <= width + 0.5,
            "at {zoom}x nothing overlaps or runs out of the window ({width}): {name:?} {status:?} {result:?} {more:?}"
        );
        let shapes = &h.output().shapes;
        let painted = |text: &str| {
            shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == text => Some(t.galley.clone()),
                _ => None,
            })
        };
        assert!(painted(&long).expect("the name is painted").elided, "at {zoom}x the name is cut short");
        assert!(painted("Open the website").is_some(), "at {zoom}x the result button keeps its words");
        if zoom == 1.0 {
            assert!(painted("More").is_some(), "with room for a short name, More keeps its word");
        }
    }
}

/// Each entry of the More menu runs its command: the palette's command of the same name does the
/// same, through the project's tools. Away from a project there is nothing for them to act on.
#[test]
fn the_more_menu_and_the_palette_run_the_same_project_commands() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use craft_anything_ui_egui::state::Modal;
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
    let root = ws.root.clone();
    let dir = d.path().to_path_buf();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.settings.projects_dir = Some(dir);
        a.open_workspace(ws);
        a
    });
    settle(&mut h);
    let palette = |h: &mut Harness<'static, CraftApp>, command: &str| {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(2);
        h.state_mut().state.palette.query = command.into();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
    };
    for (entry, command, asks) in [
        ("Rename…", "Rename this project…", Modal::Rename(root.clone())),
        ("Build limits…", "This project's build limits…", Modal::Limits(root.clone())),
        ("Delete…", "Delete this project…", Modal::Delete(root.clone())),
    ] {
        open_more(&mut h);
        h.get_by_label(entry).click();
        h.run_steps(3);
        assert_eq!(h.state().state.modal, Some(asks.clone()), "{entry} asks first");
        h.state_mut().state.modal = None;
        h.run_steps(2);
        palette(&mut h, command);
        assert_eq!(h.state().state.modal, Some(asks), "{command} does what {entry} does");
        h.state_mut().state.modal = None;
        h.run_steps(2);
    }
    // Duplicate goes through project_duplicate from either.
    open_more(&mut h);
    h.get_by_label("Duplicate").click();
    assert!(wait(&mut h, |a| a.projects.iter().filter(|w| w.manifest.name.starts_with("Snake copy")).count() == 1), "the menu's copy is listed");
    settle(&mut h);
    palette(&mut h, "Duplicate this project");
    assert!(wait(&mut h, |a| a.projects.iter().filter(|w| w.manifest.name.starts_with("Snake copy")).count() == 2), "the palette's copy too");
    // The build report goes through project_report_export from either, into the project's folder.
    let report = root.join(craft_anything_engine::workspace::rounds::REPORT_FILE);
    settle(&mut h);
    open_more(&mut h);
    h.get_by_label("Export a build report").click();
    assert!(wait(&mut h, |_| report.is_file()), "the menu writes the report");
    std::fs::remove_file(&report).unwrap();
    settle(&mut h);
    palette(&mut h, "Export this project's build report");
    assert!(wait(&mut h, |_| report.is_file()), "the palette writes it too");
    // Home: no project's page is open, so nothing is renamed or asked.
    h.state_mut().state.screen = Screen::Home;
    h.run_steps(2);
    palette(&mut h, "Rename this project…");
    assert_eq!(h.state().state.modal, None, "nothing to rename away from a project's page");
}

#[test]
fn a_narrow_window_folds_the_sidebar_and_the_project_details() {
    let mut h = harness_sized(egui::vec2(760.0, 820.0), || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        a
    });
    h.run_steps(3);
    // Folded to icons: the names are still there for screen readers and on hover.
    let new = h.get_by_label("New project").rect();
    assert!(new.width() <= 60.0, "the sidebar is folded: {new:?}");
    h.get_by_label("Show the side panel");
    assert!(h.query_by_label("Open folder").is_none(), "folded away until opened");
    let send = h.get_by_label("Send").rect();
    assert!(send.max.x <= 760.0 && send.max.y <= 820.0, "the prompt box fits: {send:?}");
}

/// #74: a graphics driver can crash while the first frames are presented, so the start's mark is
/// cleared only after frames were shown; the callback runs once, keeps frames coming until then,
/// and also runs when the window is closed before that.
#[test]
fn the_first_frames_callback_runs_once_after_frames_were_shown() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};
    let calls = Arc::new(AtomicUsize::new(0));
    let seen = calls.clone();
    let mut h = harness(move || {
        let mut app = demo::app(demo::engine(Mode::Beginner, false));
        app.after_first_frames(move || {
            seen.fetch_add(1, Ordering::SeqCst);
        });
        app
    });
    h.run_steps(8);
    assert_eq!(calls.load(Ordering::SeqCst), 1, "once the frames were shown, and only once");
    h.run_steps(8);
    assert_eq!(calls.load(Ordering::SeqCst), 1);
}

/// #666: a builder's words with a long decompiled line (a Deep-mode dump, with literal `\n`
/// sequences) stay inside the window instead of running off the feed to the left.
#[test]
fn a_long_line_in_the_builders_words_stays_in_the_window() {
    use craft_anything_ui_egui::state::FeedItem;
    let dump = "local_10b0 = (undefined8 *)0x1;\\n ".repeat(40);
    let text = format!("Decompiled:\n```c\n{dump}\n```\nDone.");
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        a.state.feed.push(FeedItem::Agent { text, streaming: false });
        a
    });
    h.run_steps(3);
    let r = h.get_by_label_contains("local_10b0").rect();
    eprintln!("RECT {r:?}");
    assert!(r.min.x >= 0.0 && r.max.x <= 1280.0, "the builder's line leaves the window: {r:?}");
}

/// #666: in Experienced mode, the tool-work rows (their status notes) wrap inside the window too.
#[test]
fn a_long_status_note_in_the_work_rows_stays_in_the_window() {
    use craft_anything_ui_egui::state::FeedItem;
    let note = "local_10b0 = 0;\\n ".repeat(30);
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_project(&mut a);
        a.state.feed.push(FeedItem::Work { tools: vec![("ghidra_decompile".into(), Some(true))], notes: vec![format!("first {note}")] });
        a.state.feed.push(FeedItem::Work { tools: Vec::new(), notes: vec![format!("header {note}")] });
        a
    });
    h.run_steps(3);
    // The finished work is one line until it's opened.
    h.get_by_label("1 action").click();
    h.run();
    let r = h.get_by_label_contains("first local_10b0").rect();
    eprintln!("RECT {r:?}");
    assert!(r.min.x >= 0.0 && r.max.x <= 1280.0, "the note leaves the window: {r:?}");
    for n in h.get_all_by_label_contains("header local_10b0") {
        let r = n.rect();
        eprintln!("HEADER {r:?}");
        assert!(r.min.x >= 0.0 && r.max.x <= 1280.0, "the header leaves the window: {r:?}");
    }
}

/// The project prompt box's own controls in its bottom row, by name, with the paperclip and Send.
const ROW_CONTROLS: [&str; 7] = [
    "Attach pictures or videos (or drop them here; paste pictures)",
    "Approvals",
    "Change it",
    "Just ask",
    "Builder's questions: Ask me",
    "Builder's questions: Decide yourself",
    "Send",
];

/// #983: in a longer language or a narrow window the two switches never went over each other. They
/// are icons in the prompt box's bottom row now, side by side with Approvals and Send and never
/// over any of them, or, with too little room, folded into one Options button; nothing of them is
/// left under the box. The /btw hint, once beside them, is the "Just ask" tooltip.
#[test]
fn the_switches_in_the_prompt_box_never_overlap() {
    let d = tempfile::tempdir().unwrap();
    let ws = craft_anything_engine::workspace::Workspace::create(d.path(), "Notes", "A notes app", craft_anything_engine::workspace::TargetRef::None).unwrap();
    for (mode, width) in [(Mode::Experienced, 1600.0), (Mode::Beginner, 1600.0), (Mode::Beginner, 1000.0), (Mode::Beginner, 700.0), (Mode::Beginner, 560.0)] {
        let ws = ws.clone();
        let mut h = harness_sized(egui::vec2(width, 800.0), move || {
            let mut a = demo::app(demo::engine(mode, true));
            a.workspace = Some(ws);
            a.state.screen = Screen::Project;
            a
        });
        h.run_steps(3);
        let rects: Vec<(&str, egui::Rect)> = ROW_CONTROLS.iter().filter_map(|l| h.query_by_label(l).map(|n| (*l, n.rect()))).collect();
        let folded = h.query_by_role_and_label(egui::accesskit::Role::Button, "Options").map(|n| n.rect());
        assert!(rects.len() == ROW_CONTROLS.len() || folded.is_some(), "at {width} each control or Options is there: {rects:?}");
        let mut all = rects.clone();
        all.extend(folded.map(|r| ("Options", r)));
        for (i, (a, ra)) in all.iter().enumerate() {
            assert!(ra.left() >= 0.0 && ra.right() <= width, "at {width} {a} stays in the window: {ra:?}");
            for (b, rb) in &all[i + 1..] {
                assert!(!overlap(*ra, *rb), "at {width} {a} {ra:?} is over {b} {rb:?}");
            }
        }
        // Nothing of the old row under the box: its words are in tooltips and names now.
        for gone in ["Builder's questions:", "or start with /btw to just ask"] {
            assert!(h.query_by_label(gone).is_none(), "at {width} \"{gone}\" is still shown");
        }
        let send = h.get_by_label("Send").rect();
        for (name, r) in &all {
            assert!(
                r.bottom() <= send.bottom() + 0.5 && r.top() >= h.get_by_label("Ask for a change").rect().bottom(),
                "at {width} {name} {r:?} is outside the box's row, Send {send:?}"
            );
        }
    }
}

/// The approvals menu and the two switches sit in the prompt box's bottom row, between the
/// paperclip and Send: each is reached by its name, says which side is chosen, and changes the same
/// state as before (the switch, `project_questions_set`, the approvals menu).
#[test]
fn the_prompt_box_row_holds_approvals_and_both_switches() {
    use craft_anything_engine::workspace::{Questions, TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
    let root = ws.root.clone();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    h.run_steps(3);
    let (clip, send, editor) = (h.get_by_label(ROW_CONTROLS[0]).rect(), h.get_by_label("Send").rect(), h.get_by_label("Ask for a change").rect());
    for name in &ROW_CONTROLS[1..6] {
        let r = h.get_by_label(name).rect();
        // In the row: under the text, on Send's line, between the paperclip and Send.
        assert!(r.top() >= editor.bottom() && r.center().y > send.top() && r.center().y < send.bottom(), "{name} {r:?} is off Send's row {send:?}");
        assert!(r.left() >= clip.right() && r.right() <= send.left(), "{name} {r:?} is not between the paperclip {clip:?} and Send {send:?}");
    }
    assert!(chosen(&h, "Change it") && !chosen(&h, "Just ask"));
    h.get_by_label("Just ask").click();
    h.run_steps(2);
    assert!(h.state().state.just_ask, "Just ask is chosen");
    assert!(chosen(&h, "Just ask") && !chosen(&h, "Change it"), "and says so");
    h.get_by_label("Change it").click();
    h.run_steps(2);
    assert!(!h.state().state.just_ask);
    h.get_by_label("Builder's questions: Ask me").click();
    assert!(wait(&mut h, |_| Workspace::open(&root).unwrap().manifest.questions == Some(Questions::Ask)), "saved in the project");
    h.run_steps(2);
    assert!(chosen(&h, "Builder's questions: Ask me"));
    // Approvals says when a kind is off Default without being opened.
    open_approvals(&mut h);
    assert!(egui::Popup::is_id_open(&h.ctx, egui::Id::unique("project-approvals")));
    h.get_all_by_label("Refuse").next().unwrap().click();
    assert!(wait(&mut h, |a| a.workspace.as_ref().is_some_and(|w| !w.manifest.approvals.is_empty())), "saved");
    h.run_steps(2);
    h.get_by_label("Approvals: 1 changed");
}

/// The keyboard meets the row's controls in the order they are seen: the text, the paperclip,
/// Approvals, the two switches, then Send.
#[test]
fn tab_goes_through_the_prompt_box_row_in_order() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a.state.project_input = "Make the header blue".into();
        a
    });
    h.run_steps(3);
    h.get_by_label("Ask for a change").focus();
    h.run_steps(2);
    for name in ROW_CONTROLS {
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        let focused = h.query_all_by(|n| n.is_focused()).find_map(|n| n.accesskit_node().label());
        assert_eq!(focused.as_deref(), Some(name), "Tab reaches {name} next");
    }
}

/// In the smallest window at 200% the approvals and the switches fold into one Options button in
/// the row; its menu has the same three controls, with their words, and changes the same state.
#[test]
fn the_prompt_box_options_fold_into_one_menu_at_200_percent() {
    use craft_anything_engine::workspace::{Questions, TargetRef, Workspace};
    use egui::accesskit::Role;
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
    let root = ws.root.clone();
    let mut h = harness_sized(egui::vec2(760.0, 520.0), move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.workspace = Some(ws);
        a.state.screen = Screen::Project;
        a
    });
    h.ctx.set_zoom_factor(2.0);
    h.run_steps(6);
    for name in &ROW_CONTROLS[1..6] {
        assert!(h.query_by_label(name).is_none(), "{name} is folded away");
    }
    h.get_by_label("Send").scroll_to_me();
    h.run_steps(3);
    let (options, send) = (h.get_by_role_and_label(Role::Button, "Options").rect(), h.get_by_label("Send").rect());
    assert!(
        options.center().y > send.top() && options.center().y < send.bottom() && options.right() < send.left(),
        "Options {options:?} is in Send's row {send:?}"
    );
    let open_options = |h: &mut Harness<'static, CraftApp>| {
        h.get_by_role_and_label(Role::Button, "Options").click();
        h.run_steps(2);
        assert!(egui::Popup::is_id_open(&h.ctx, egui::Id::unique("project-prompt-options")), "the Options menu opened");
    };
    open_options(&mut h);
    h.get_by_label("Just ask").click();
    h.run_steps(2);
    assert!(h.state().state.just_ask, "Just ask from the menu");
    h.get_by_label("Ask me").click();
    assert!(wait(&mut h, |_| Workspace::open(&root).unwrap().manifest.questions == Some(Questions::Ask)), "saved in the project");
    h.run_steps(2);
    if !egui::Popup::is_id_open(&h.ctx, egui::Id::unique("project-prompt-options")) {
        open_options(&mut h);
    }
    h.get_by_label("Approvals").click();
    h.run_steps(2);
    assert!(egui::Popup::is_id_open(&h.ctx, egui::Id::unique("project-approvals")), "Approvals opens in its place");
    assert!(h.get_by_role_and_label(Role::Button, "Options").is_focused(), "with the keyboard back on Options");
}

#[test]
fn a_very_long_app_file_name_keeps_start_inside_the_window() {
    use craft_anything_engine::workspace::TargetRef;
    let name = format!("{}.apk", "com.example.some-very-long-apkmirror-name-".repeat(5));
    let path = std::path::PathBuf::from(name);
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_projects(&mut a);
        a.state.make.target = TargetRef::Local { path };
        a.state.make.game = false;
        a
    });
    h.run_steps(4);
    let content = h.ctx.content_rect();
    let start = h.get_by_label("Start").rect();
    assert!(start.left() >= 0.0 && start.right() <= content.right(), "Start ({start:?}) stays inside the window ({content:?})");
}

/// Choosing who extracts right before Start (#1290's review): quick choices are saved in the order
/// they were made, and the build waits until they're saved, so it uses the latest.
#[test]
fn a_start_waits_for_the_ai_choices_being_saved() {
    use craft_anything_ai::rebuild::StandIns;
    use craft_anything_ai::{BackendConfig, BackendKind, Role};
    let d = tempfile::tempdir().unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || {
        let a = stand_in_app(dir, &r);
        for name in ["Local one", "Local two"] {
            let local = BackendConfig {
                name: name.into(),
                kind: BackendKind::OpenaiCompatible,
                model: "qwen".into(),
                base_url: Some("http://localhost:11434/v1".into()),
                ssh_host: None,
                enabled: true,
            };
            a.hub.add_backend(local, None).unwrap();
        }
        a
    });
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Local two")));
    {
        let a = h.state_mut();
        a.set_role(Role::Extractor, Some("Local one".into()));
        a.set_role(Role::Extractor, Some("Local two".into()));
        a.state.make.request = "A notes app".into();
        a.start_make();
        assert!(a.roles_saving(), "the choices are still being saved");
        assert!(a.creating.is_none(), "Start waits for them");
    }
    assert!(wait(&mut h, |a| !a.roles_saving()), "saved");
    assert_eq!(h.state().hub.chosen(Role::Extractor).as_deref(), Some("Local two"), "the latest choice wins");
    assert_eq!(h.state().extractor.as_deref(), Some("Local two"));
    assert!(wait(&mut h, |_| !runs.started().is_empty()), "the waiting Start built once they were saved");
}

/// A choice that can't be saved keeps a waiting Start from building with the old one.
#[test]
fn a_start_waiting_for_an_ai_choice_that_fails_to_save_does_not_build() {
    use craft_anything_ai::Role;
    use craft_anything_ai::rebuild::StandIns;
    let d = tempfile::tempdir().unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.run_steps(2);
    {
        let a = h.state_mut();
        a.set_role(Role::Extractor, Some("No such AI".into()));
        a.state.make.request = "A notes app".into();
        a.start_make();
    }
    assert!(wait(&mut h, |a| !a.roles_saving()), "the save ended");
    h.run_steps(5);
    assert!(h.state().creating.is_none() && runs.started().is_empty(), "no build after a failed save");
    assert!(h.state().state.toasts.iter().any(|(_, error)| *error), "the failure is shown");
}

/// A batch of role choices that saves one and then fails on the next shows what was saved
/// (#1290's review): the builder chosen in it is shown, not the one from before.
#[test]
fn a_role_save_that_fails_part_way_shows_what_was_saved() {
    use craft_anything_ai::Role;
    use craft_anything_ai::rebuild::StandIns;
    let d = tempfile::tempdir().unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Claude Code")));
    assert_eq!(h.state().builder, None);
    assert!(wait(&mut h, |a| !a.roles_saving()), "no earlier role save is still running");
    {
        let a = h.state_mut();
        // The first choice is being saved; the next two wait for it and go out together.
        a.set_role(Role::Extractor, None);
        a.set_role(Role::Builder, Some("Claude Code".into()));
        a.set_role(Role::Extractor, Some("No such AI".into()));
    }
    assert!(wait(&mut h, |a| !a.roles_saving()), "the saves ended");
    assert_eq!(h.state().hub.chosen(Role::Builder).as_deref(), Some("Claude Code"), "saved before the failure");
    assert!(wait(&mut h, |a| a.builder.as_deref() == Some("Claude Code")), "and shown");
}

/// #2556: a role save that starts while the engine session is busy reads the hub's settings
/// file. The file must hold the same AIs as the session, or the save drops the builder.
#[test]
fn a_role_save_while_the_session_is_busy_keeps_the_builder() {
    use craft_anything_ai::Role;
    use craft_anything_ai::rebuild::StandIns;
    let d = tempfile::tempdir().unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.state_mut().refresh_backends();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Claude Code")));
    // Hold the session while the role saves start: their config read falls back to the hub's
    // settings file, as it does when a frame holds the session.
    let engine = h.state().engine.clone();
    let held = engine.session();
    assert!(h.state().hub.config().get("Claude Code").is_some(), "the hub's file has the AIs the session has");
    {
        let a = h.state_mut();
        a.set_role(Role::Extractor, None);
        a.set_role(Role::Builder, Some("Claude Code".into()));
        a.set_role(Role::Extractor, Some("No such AI".into()));
    }
    drop(held);
    assert!(wait(&mut h, |a| !a.roles_saving()), "the saves ended");
    assert_eq!(h.state().hub.chosen(Role::Builder).as_deref(), Some("Claude Code"), "the builder survives the busy fallback");
}

fn ai_settings() -> egui_kittest::Harness<'static, CraftApp> {
    ai_settings_in(Mode::Experienced)
}

fn ai_settings_in(mode: Mode) -> egui_kittest::Harness<'static, CraftApp> {
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(mode, true));
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a.state.backend = Some("Claude".into());
        a
    });
    h.run_steps(3);
    h
}

/// The "Chat AI" chip sits in the row's header, level with the remove button at its end.
#[test]
fn an_ais_status_chip_is_level_with_the_header_button() {
    let h = ai_settings();
    let chip = h.get_by_label("Chat AI").rect();
    let remove = h.get_by_label("Remove Claude").rect();
    assert!((chip.center().y - remove.center().y).abs() < 0.5, "chip {chip:?} vs button {remove:?}");
}

/// The "Chat AI" chip is as tall as the buttons beside it, and as tall as the "Use for chat" button it
/// replaces, so a row doesn't shrink when its AI is picked; in both modes.
#[test]
fn an_ais_status_chip_is_as_tall_as_its_buttons() {
    for mode in [Mode::Experienced, Mode::Beginner] {
        let h = ai_settings_in(mode);
        let chip = h.get_by_label("Chat AI").rect();
        let button = h.get_all_by_label("Build with this").next().expect("a button in the chip's row").rect();
        assert_eq!(chip.height(), button.height(), "{mode:?}: chip {chip:?} vs button {button:?}");
        // The same row before the AI is picked shows Use for chat in the chip's place.
        let mut before = harness(move || {
            let mut a = demo::app(demo::engine(mode, true));
            a.state.settings_open = true;
            a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
            a.state.backend = None;
            a
        });
        before.run_steps(3);
        let used = before.get_all_by_label("Use for chat").next().expect("a chat action is available").rect();
        assert_eq!(chip.height(), used.height(), "{mode:?}: chip {chip:?} vs Use {used:?}");
    }
}

/// A key field and the Save on its row: other key fields have a Save of their own.
fn key_field_and_save(h: &Harness<'static, CraftApp>, label: &str) -> (egui::Rect, egui::Rect) {
    let field = h.get_by_label(label).rect();
    let dy = |r: &egui::Rect| (r.center().y - field.center().y).abs();
    let save = h.get_all_by_label("Save").map(|n| n.rect()).min_by(|a, b| dy(a).total_cmp(&dy(b))).expect("a Save button");
    (field, save)
}

/// Remove sits on an AI's header row, above its buttons, so it never wraps onto a line of its own;
/// the fal.ai key field is as tall as its Save button.
#[test]
fn remove_sits_by_the_name_and_the_key_field_matches_save() {
    let h = ai_settings();
    let (remove, first) = (h.get_by_label("Remove Claude").rect(), h.get_all_by_label("Build with this").next().expect("a button").rect());
    assert!(remove.bottom() <= first.top(), "Remove {remove:?} is above the buttons {first:?}");
    let (field, save) = key_field_and_save(&h, "fal.ai key");
    assert!((field.top() - save.top()).abs() < 0.5 && (field.bottom() - save.bottom()).abs() < 0.5, "field {field:?} vs Save {save:?}");
}

/// The open AI's key field in Settings is a control tall, like the Save beside it.
#[test]
fn an_apis_key_field_matches_its_save() {
    let h = ai_settings();
    let name = h.state().state.backend.clone().expect("an AI is open");
    let (field, save) = key_field_and_save(&h, &format!("{name} key"));
    assert!((field.top() - save.top()).abs() < 0.5 && (field.bottom() - save.bottom()).abs() < 0.5, "field {field:?} vs Save {save:?}");
}

/// The row says what kind of AI it is in words.
#[test]
fn an_ais_row_names_its_kind() {
    let h = ai_settings();
    let _ = h.get_by_label_contains("Anthropic API");
}

/// On the Custom endpoint tab, Test and Add are the same height, and the status line keeps its
/// place whether or not it has anything to say.
#[test]
fn the_custom_form_keeps_its_buttons_level_and_its_status_line_put() {
    let mut h = ai_settings();
    h.state_mut().state.detect_tab = Some(craft_anything_ui_egui::detect_tabs::DetectTab::Custom);
    h.run_steps(3);
    let (add, test) = (h.get_by_label("Add").rect(), h.get_all_by_label("Test").last().expect("the form Test button").rect());
    assert_eq!(add.height(), test.height(), "Add {add:?} vs Test {test:?}");
    assert_eq!(add.top(), test.top());
    // Every control in the form has one left edge and one right edge, and Add ends there too.
    // The form is drawn after the AI cards, whose billing line can also read "API key".
    let edges = |h: &Harness<'static, CraftApp>| {
        ["Service", "AI name", "Server address", "API key", "Model"].map(|l| {
            let r = h.get_all_by_label(l).last().expect("the form field").rect();
            (l, r.left(), r.right())
        })
    };
    let fields = edges(&h);
    for (l, left, right) in fields {
        assert!((left - fields[0].1).abs() < 0.5, "{l} starts at {left}, Service at {}", fields[0].1);
        assert!((right - fields[0].2).abs() < 0.5, "{l} ends at {right}, Service at {}", fields[0].2);
    }
    assert!((add.right() - fields[0].2).abs() < 0.5, "Add ends at {}, the fields at {}", add.right(), fields[0].2);
    let _ = h.get_by_label("Service");
    h.state_mut().server_form.address = "http://127.0.0.1:9/v1".into();
    h.run_steps(3);
    let after = h.get_by_label("Add").rect();
    assert_eq!(add.top(), after.top(), "typing an address moved the buttons");
}

/// Another service in the form drops the last one's model list and pick, so Add can't save a model
/// from one server with another's address.
#[test]
fn a_new_service_in_the_custom_form_drops_the_old_models() {
    let mut h = ai_settings();
    h.state_mut().state.detect_tab = Some(craft_anything_ui_egui::detect_tabs::DetectTab::Custom);
    h.state_mut().server_form.choice.models = vec!["qwen3:8b".into()];
    h.state_mut().server_form.choice.picked = "qwen3:8b".into();
    h.run_steps(3);
    h.get_by_label("Add").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Service").click();
    h.run_steps(2);
    h.get_by_label("OpenRouter").click();
    h.run_steps(2);
    let form = &h.state().server_form;
    assert_eq!(craft_anything_ai::providers::services()[form.service].name, "OpenRouter");
    assert!(form.choice.models.iter().all(|m| m != "qwen3:8b") && form.choice.picked != "qwen3:8b", "{:?}", form.choice);
}

/// A key typed for one service is dropped when another is picked, so it is never sent to the new one.
#[test]
fn a_new_service_in_the_custom_form_drops_the_typed_key() {
    let mut h = ai_settings();
    h.state_mut().state.detect_tab = Some(craft_anything_ui_egui::detect_tabs::DetectTab::Custom);
    h.state_mut().server_form.key = "sk-test-0000".into();
    h.run_steps(3);
    h.get_by_label("Add").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Service").click();
    h.run_steps(2);
    h.get_by_label("OpenRouter").click();
    h.run_steps(2);
    assert!(h.state().server_form.key.is_empty());
}

/// Test needs a web address, not a name: an unnamed server can be tried before it is added.
#[test]
fn an_unnamed_server_in_the_custom_form_can_be_tested() {
    let mut h = ai_settings();
    h.state_mut().state.detect_tab = Some(craft_anything_ui_egui::detect_tabs::DetectTab::Custom);
    h.state_mut().server_form.address = "not an address".into();
    h.run_steps(3);
    h.get_all_by_label("Test").last().expect("the form Test button").click_accesskit();
    h.run_steps(2);
    assert!(h.state().server_form.test.is_none(), "no web address, no test");
    h.state_mut().server_form.address = "http://127.0.0.1:9/v1".into();
    h.run_steps(2);
    h.get_all_by_label("Test").last().expect("the form Test button").click_accesskit();
    h.run_steps(2);
    assert!(h.state().server_form.test.is_some(), "a test started with no name");
}

/// First run's key card: the key field starts under the AI's name, not centred in the card, and
/// ends where Connect does.
#[test]
fn first_run_key_field_lines_up_with_its_card() {
    let mut h = harness_sized(egui::vec2(1100.0, 780.0), || {
        let mut a = demo::app(demo::engine(Mode::Beginner, false));
        a.state.first_run = FirstRunStep::Brain;
        a.detected = Some(demo::detected());
        a.state.backend = Some("Claude Code".into());
        a.backends.clear();
        a
    });
    h.run_steps(3);
    // A coding agent is among what was found, so the list opens on it (#186): open Providers.
    h.get_by_label_contains("Providers (").click();
    h.run_steps(3);
    let (field, name, connect) = (h.get_by_label("OpenRouter key").rect(), h.get_by_label("OpenRouter").rect(), h.get_by_label("Connect").rect());
    assert!((field.left() - name.left()).abs() < 1.0, "the field {field:?} starts under the name {name:?}");
    assert!((field.right() - connect.right()).abs() < 1.0, "the field {field:?} ends where Connect {connect:?} does");
}

/// A key card lists the models its key offers once a key is pasted, and Connect uses the one chosen.
#[test]
fn a_key_card_picks_a_model() {
    let url = model_server();
    let card = craft_anything_ai::Detected {
        suggestion: craft_anything_ai::BackendConfig {
            name: "Keyed".into(),
            kind: craft_anything_ai::BackendKind::OpenaiCompatible,
            model: "nomic-embed-text".into(),
            base_url: Some(url),
            ssh_host: None,
            enabled: true,
        },
        reason: "Paste your key".into(),
        needs_key: true,
        reason_parts: None,
    };
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a.detected = Some(vec![card]);
        a
    });
    h.run_steps(3);
    assert!(h.query_by_label("2 models found").is_none(), "nothing to list without a key");
    h.state_mut().key_inputs.insert("Keyed".into(), "sk-test-12345678".into());
    let start = Instant::now();
    while h.query_by_label("2 models found").is_none() && start.elapsed() < Duration::from_secs(10) {
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = h.get_by_label("2 models found");
    let (combo, connect) = (h.get_by_label("Model").rect(), h.get_by_label("Add").rect());
    assert!((combo.center().y - connect.center().y).abs() < 1.0, "the picker {combo:?} and the button {connect:?} share a centre");
    h.get_by_label("Model").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Model").click();
    h.run_steps(2);
    h.get_by_label("qwen3:8b").click();
    h.run_steps(2);
    h.get_by_label("Add").click();
    assert!(wait(&mut h, |a| a.backends.iter().any(|b| b.name == "Keyed" && b.model == "qwen3:8b")), "Connect uses the chosen model");
}

/// A row's buttons wrap, and every line of them starts where the first one does.
#[test]
fn an_ais_buttons_wrap_to_the_column_they_start_in() {
    let mut h = harness_sized(egui::vec2(360.0, 900.0), || {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Ai;
        a.backends.retain(|backend| backend.name == "Claude");
        assert_eq!(a.backends.len(), 1, "the fixture needs one saved API backend");
        a.state.backend = Some("Claude".into());
        a.builder = None;
        a.extractor = None;
        a
    });
    h.run_steps(3);
    let first = h.get_by_label("Build with this").rect();
    // Only the four actions in the wrapping row; the remove button is in the header.
    let mut tops: Vec<_> = ["Build with this", "Extract with this", "Turn off", "Test"]
        .into_iter()
        .map(|label| {
            let rect = h.get_by_label(label).rect();
            (rect.top(), rect.left())
        })
        .collect();
    tops.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut lines: Vec<(f32, f32)> = Vec::new();
    for (top, left) in tops {
        if !lines.iter().any(|(t, _)| (t - top).abs() < 4.0) {
            lines.push((top, left));
        }
    }
    assert!(lines.len() >= 2, "the row didn't wrap, so this checks nothing: {lines:?}");
    for (top, left) in &lines {
        assert!((left - first.left()).abs() < 0.5, "the line at {top} starts at {left}, the first at {}", first.left());
    }
}

/// The form's caption sits at the form's left edge on the first run too, not centred over it.
#[test]
fn the_first_run_form_caption_is_left_aligned() {
    let mut h = harness(|| demo::app(demo::engine(Mode::Beginner, false)));
    h.run_steps(3);
    h.get_by_label("I'm new to this").click();
    h.run_steps(3);
    h.get_by_label("Custom endpoint").click();
    h.run_steps(3);
    let caption = h.get_by_label("Custom LLM endpoint").rect();
    let field = h.get_by_label("Server address").rect();
    let service = h.get_by_label("Service").rect();
    assert!(caption.left() < service.left() - 40.0, "caption {caption:?} vs fields {service:?}");
    assert!((service.left() - field.left()).abs() < 0.5 && (service.right() - field.right()).abs() < 0.5);
}

/// A stand-in ComfyUI server: its version and card, and two checkpoints. Its address.
fn comfy_server() -> String {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        use std::io::{Read, Write};
        for mut s in listener.incoming().flatten() {
            let mut buf = [0u8; 4096];
            let n = s.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).to_string();
            let body = if head.starts_with("GET /system_stats") {
                r#"{"system":{"comfyui_version":"0.3.10"},"devices":[{"name":"cuda:0 NVIDIA GeForce RTX 3060 : cudaMallocAsync"}]}"#
            } else {
                r#"{"CheckpointLoaderSimple":{"input":{"required":{"ckpt_name":[["flux.safetensors","sdxl.safetensors"],{}]}}}}"#
            };
            let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
        }
    });
    url
}

/// A number box on Builds is as tall as the buttons, drop-downs and fields beside it, and every
/// one of them is the same width, so the column lines up.
#[test]
fn a_number_box_is_a_control_tall_and_one_width() {
    for mode in [Mode::Beginner, Mode::Experienced] {
        let mut h = harness(move || {
            let mut a = demo::app(demo::engine(mode, true));
            a.state.settings_open = true;
            a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Builds;
            a
        });
        h.run_steps(3);
        let boxes: Vec<egui::Rect> = h.query_all_by_role(egui::accesskit::Role::SpinButton).map(|n| n.rect()).collect();
        assert!(boxes.len() >= 2, "{mode:?}: the Builds tab has number boxes");
        let control = craft_anything_ui_egui::theme::ControlSize::Medium.height();
        for b in &boxes {
            assert_eq!(b.height(), control, "{mode:?}: number box {b:?} vs a control {control}");
            assert_eq!(b.width(), boxes[0].width(), "{mode:?}: number box {b:?} vs {:?}", boxes[0]);
        }
    }
}

/// Choosing ComfyUI for pictures shows its address, checkpoint and workflow, lined up with each
/// other, and connects only when Test is pressed, which then lists the server's checkpoints.
#[test]
fn picking_comfyui_shows_its_settings_lined_up_and_tests_the_server() {
    let url = comfy_server();
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a.state.settings_tab = craft_anything_ui_egui::state::SettingsTab::Builds;
        a
    });
    h.run_steps(3);
    assert!(h.query_by_label("ComfyUI address").is_none(), "only when ComfyUI is the picture model");
    let seq = h.state().model_seq;
    h.state_mut().settings.assets.image_model = Some("comfyui".into());
    h.state_mut().settings.assets.comfyui.address = url;
    h.run_steps(3);
    h.get_by_label("ComfyUI address").scroll_to_me();
    h.run_steps(3);
    let now = h.input_mut().time.unwrap_or_default();
    h.input_mut().time = Some(now + 2.0);
    h.run_steps(3);
    assert_eq!(h.state().model_seq, seq, "opening or editing Settings alone starts no connection check");
    assert!(h.state().comfy_form.choice.models.is_empty(), "no checkpoint list before Test");
    h.get_by_label("Model").scroll_to_me();
    h.run_steps(3);
    let edges = ["ComfyUI address", "Model", "ComfyUI workflow"].map(|l| {
        let r = h.get_by_label(l).rect();
        (l, r.left(), r.right())
    });
    for (l, left, right) in edges {
        assert!((left - edges[0].1).abs() < 0.5, "{l} starts at {left}, the address at {}", edges[0].1);
        assert!((right - edges[0].2).abs() < 0.5, "{l} ends at {right}, the address at {}", edges[0].2);
    }
    let _ = h.get_by_label("No key needed; pictures are made on your server.");
    h.get_by_label("Test").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("Test").click();
    let start = Instant::now();
    while h.query_by_label("ComfyUI 0.3.10 · NVIDIA GeForce RTX 3060 · 2 checkpoints").is_none() && start.elapsed() < Duration::from_secs(10) {
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = h.get_by_label("ComfyUI 0.3.10 · NVIDIA GeForce RTX 3060 · 2 checkpoints");
    assert_eq!(h.state().comfy_form.choice.models.len(), 2, "Test fills the checkpoint picker");
    assert_eq!(h.state().settings.assets.comfyui.checkpoint, "flux.safetensors", "the first checkpoint is chosen and kept");
}

/// #1300: the app's version can be seen on every system, under Settings → About at the bottom of
/// the tab list (only macOS has an About in its menu bar).
#[test]
fn settings_about_shows_the_apps_version() {
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.settings_open = true;
        a
    });
    h.run_steps(3);
    let safety = h.get_by_label("Safety").rect();
    let about = h.get_by_label("About").rect();
    assert!(about.top() > safety.bottom() + 40.0, "About sits apart at the bottom of the list");
    h.get_by_label("About").click();
    h.run_steps(3);
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    h.get_by_label(&version);
    // A button copies it, so a keyboard can too (selectable labels aren't in egui's Tab order).
    h.get_by_label("Copy the version").click();
    h.step();
    let copied = h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if *t == version));
    assert!(copied, "the button copies the version");

    // The keyboard path: Tab from the About tab reaches the button, and Enter or Space copies.
    // `key_press` queues the key's press and release, and `step` runs a frame for each, so the
    // press is sent alone to read the frame it lands in.
    h.get_by_label("About").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Tab);
    h.run_steps(2);
    assert!(h.get_by_label("Copy the version").is_focused(), "Tab reaches the copy button");
    for key in [egui::Key::Enter, egui::Key::Space] {
        let event = |pressed| egui::Event::Key { key, pressed, modifiers: egui::Modifiers::NONE, repeat: false, physical_key: None };
        h.event(event(true));
        h.step();
        let copied = h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if *t == version));
        assert!(copied, "{key:?} on the button copies the version");
        h.event(event(false));
        h.step();
    }
}

/// A workspace member's build lands in the workspace's `target/`, outside the app: the Project
/// screen finds it by reading the files (no process is started for it), so Play and "Pin this
/// build" show. Another project's program of the same name there doesn't count.
#[test]
fn a_workspace_members_build_shows_play_on_the_project_screen() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(&d.path().join("projects"), "Snake", "A snake game in Rust", TargetRef::None).unwrap();
    std::fs::write(ws.root.join("Cargo.toml"), "[workspace]\nmembers = [\"app\"]\nresolver = \"2\"\n").unwrap();
    let app = ws.app_dir();
    std::fs::create_dir_all(app.join("src")).unwrap();
    std::fs::write(app.join("Cargo.toml"), "[package]\nname = \"snake\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    std::fs::write(app.join("src/main.rs"), "fn main() {}\n").unwrap();
    let exe = if cfg!(windows) { "snake.exe" } else { "snake" };
    let program = ws.root.join("target/debug").join(exe);
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(&program, "x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let record = |source: &std::path::Path| {
        let source = std::path::absolute(source).unwrap();
        std::fs::write(program.with_extension("d"), format!("{}: {}\n", program.display(), source.display())).unwrap();
    };
    let other = d.path().join("other/src/main.rs");
    std::fs::create_dir_all(other.parent().unwrap()).unwrap();
    std::fs::write(&other, "fn main() {}\n").unwrap();
    record(&other);
    let (decoy_ws, root) = (ws.clone(), ws.root.clone());
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.open_workspace(decoy_ws);
        a
    });
    assert!(wait(&mut h, |a| a.facts.root == root), "the project is read");
    assert!(!h.state().facts.program, "another project's program of that name isn't this one's");

    record(&app.join("src/main.rs"));
    let mut h = harness(move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.open_workspace(ws);
        a
    });
    assert!(wait(&mut h, |a| a.facts.program), "the member's build is found");
    h.run_steps(2);
    h.get_by_label("Pin this build");
}

/// The Project screen looks where the session's given environment says Cargo builds
/// (`CARGO_TARGET_DIR` here), not where this test process's environment does.
#[test]
fn the_project_screen_looks_where_the_sessions_cargo_environment_says() {
    use craft_anything_engine::outputs::CargoEnv;
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let ws = Workspace::create(&d.path().join("projects"), "Snake", "A snake game in Rust", TargetRef::None).unwrap();
    let app = ws.app_dir();
    std::fs::create_dir_all(app.join("src")).unwrap();
    std::fs::write(app.join("Cargo.toml"), "[package]\nname = \"snake\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
    std::fs::write(app.join("src/main.rs"), "fn main() {}\n").unwrap();
    let shared = d.path().join("shared");
    let exe = if cfg!(windows) { "snake.exe" } else { "snake" };
    let program = shared.join("debug").join(exe);
    std::fs::create_dir_all(program.parent().unwrap()).unwrap();
    std::fs::write(&program, "x").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let source = std::path::absolute(app.join("src/main.rs")).unwrap();
    std::fs::write(program.with_extension("d"), format!("{}: {}\n", program.display(), source.display())).unwrap();
    let opened = |env: CargoEnv| {
        let (ws, root) = (ws.clone(), ws.root.clone());
        let mut h = harness(move || {
            let engine = demo::engine(Mode::Beginner, true);
            engine.session().cargo_env = Some(env);
            let mut a = demo::app(engine);
            a.open_workspace(ws);
            a
        });
        assert!(wait(&mut h, |a| a.facts.root == root), "the project is read");
        h
    };
    assert!(!opened(CargoEnv::default()).state().facts.program, "nothing names the shared folder");
    let mut h = opened(CargoEnv { target_dir: Some(shared.into()), ..CargoEnv::default() });
    assert!(wait(&mut h, |a| a.facts.program), "the build the given CARGO_TARGET_DIR holds is found");
}

/// #57: what a study saved can be browsed by kind without running anything again, by keyboard: the
/// kinds are buttons that say which one is showing, a record is picked with Enter, and "Ask about
/// this" puts the keyboard in the agent's box with that record attached to the next message.
#[test]
fn saved_findings_are_browsed_and_asked_about_by_keyboard() {
    use craft_anything_ui_egui::state::Fill;
    use egui_kittest::kittest::NodeT;
    let mut h = harness(|| {
        let mut a = demo::app(demo::engine(Mode::Experienced, true));
        demo::fill_workbench(&mut a);
        a.state.rail = RailKind::Saved;
        a
    });
    h.run_steps(4);
    assert!(wait(&mut h, |a| matches!(a.state.lists.get(&RailKind::Saved), Some(Fill::Value(_)))), "the saved findings were read");
    h.run_steps(2);
    // A kind's button reads its name, then how many records it holds.
    let label = |h: &Harness<'static, CraftApp>, kind: &str| {
        let Some(Fill::Value(v)) = h.state().state.lists.get(&RailKind::Saved) else { panic!("no saved findings") };
        let g = v["groups"].as_array().unwrap().iter().find(|g| g["title"] == kind).expect("the kind");
        format!("{kind} {}", g["count"])
    };
    let selected =
        |h: &Harness<'static, CraftApp>, kind: &str| h.get_by_label(&label(h, kind)).accesskit_node().toggled().map(|t| t == egui::accesskit::Toggled::True);
    assert_eq!(selected(&h, "Functions"), Some(true), "the first kind shows first");
    assert_eq!(selected(&h, "Decompiled"), Some(false));

    // Tab from the first kind to Decompiled (Strings, Imports, Call graph come between), then Enter.
    h.get_by_label(&label(&h, "Functions")).focus();
    h.run_steps(2);
    for _ in 0..4 {
        h.key_press(egui::Key::Tab);
        h.run_steps(1);
    }
    assert!(h.get_by_label(&label(&h, "Decompiled")).is_focused(), "Tab reaches the kinds in order");
    h.key_press(egui::Key::Enter);
    assert!(wait(&mut h, |a| a.state.saved_group == craft_anything_engine::tools::evidence_groups::Group::Decompiled
        && matches!(a.state.lists.get(&RailKind::Saved), Some(Fill::Value(v)) if v["group"] == "decompiled")));
    h.run_steps(2);
    assert_eq!(selected(&h, "Decompiled"), Some(true), "the kind showing is reported as on (egui reports a selected state as toggled)");
    assert_eq!(selected(&h, "Functions"), Some(false));
    assert!(h.get_by_label(&label(&h, "Decompiled")).is_focused(), "focus stays on the kind after it loads");

    // Past the last kind (Other) is the demo's saved pseudo-C record; Enter shows it.
    h.key_press(egui::Key::Tab);
    h.run_steps(1);
    h.key_press(egui::Key::Tab);
    h.run_steps(2);
    let record = demo::percent_evidence().expect("the demo's pseudo-C record");
    // The summary also shows in the Pseudo-C view; the row is the one with a selected state.
    fn rows(h: &Harness<'static, CraftApp>, label: &str) -> Vec<(bool, bool)> {
        h.query_all_by_label(label).filter_map(|n| n.accesskit_node().toggled().map(|t| (n.is_focused(), t == egui::accesskit::Toggled::True))).collect()
    }
    assert_eq!(rows(&h, &record.summary), vec![(true, false)], "Tab reaches the one row for the record, not yet selected");
    h.key_press(egui::Key::Enter);
    h.run_steps(3);
    assert_eq!(h.state().state.selected_evidence.as_deref(), Some(record.id.as_str()));
    assert_eq!(rows(&h, &record.summary), vec![(true, true)], "the picked record is reported as on, and keeps focus");

    // The Inspector offers to ask about it; Enter on it attaches the record and moves the keyboard.
    h.get_by_label("Ask about this").focus();
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(4);
    let attached = h.state().state.chat_attachment.clone().expect("the record is attached");
    assert_eq!(attached.evidence_id, record.id);
    assert_eq!(attached.operation, "native_function_pseudocode");
    assert!(h.get_by_label("Ask a question").is_focused(), "the keyboard is in the agent's box");
    h.get_by_label_contains("Attached:");
    h.get_by_label("Remove the attachment");

    // Sent, the message shows what it was about; without an AI nothing more is sent anywhere.
    h.state_mut().state.backend = None;
    h.get_by_label("Ask a question").type_text("What calls this?");
    h.run_steps(1);
    h.key_press(egui::Key::Enter);
    h.run_steps(2);
    assert!(h.state().state.chat_attachment.is_none(), "an attachment goes with one message");
    assert!(
        h.state().state.chat.iter().any(|i| matches!(i, ChatItem::User(t) if t.starts_with("What calls this?") && t.contains("Attached:"))),
        "the message shows its attachment"
    );
}

// ---- The readable feed (R2.14) -----------------------------------------------------------------

/// The demo project's feed in `mode`, with `more` done to the app, settled.
fn readable_feed(mode: Mode, size: egui::Vec2, more: impl FnOnce(&mut CraftApp) + 'static) -> Harness<'static, CraftApp> {
    let mut h = harness_sized(size, move || {
        let mut a = demo::app(demo::engine(mode, true));
        demo::fill_project(&mut a);
        more(&mut a);
        a
    });
    h.run();
    h
}

fn expanded(h: &Harness<'static, CraftApp>, label: &str) -> Option<bool> {
    use egui_kittest::kittest::NodeT;
    // The message it is in has its words as a name while a screen reader is on it.
    h.get_by(|n| n.role() != egui::accesskit::Role::Article && n.label().as_deref() == Some(label)).accesskit_node().data().is_expanded()
}

/// A builder's message of 40 numbered lines.
fn long_words(tag: &str) -> String {
    (1..=40).map(|i| format!("{tag} line {i}.")).collect::<Vec<_>>().join("\n")
}

/// The work between two of the builder's messages is one line; Enter opens it in place and Space
/// folds it, the tree says which, and the keyboard's focus stays on the line and moves on with Tab.
#[test]
fn finished_work_between_messages_is_one_line_that_opens_and_folds_by_keyboard() {
    let mut h = readable_feed(Mode::Beginner, egui::vec2(1280.0, 820.0), |_| {});
    let step = "Photographing the page and reading its layout…";
    page_to(&mut h, "3 steps");
    assert!(h.query_by_label(step).is_none(), "the steps are folded into their line");
    assert_eq!(expanded(&h, "3 steps"), Some(false));
    h.get_by_label("3 steps").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(expanded(&h, "3 steps"), Some(true), "Enter opens it");
    h.get_by_label(step);
    assert!(h.get_by_label("3 steps").is_focused(), "focus stays on the line");
    h.key_press(egui::Key::Space);
    h.run();
    assert_eq!(expanded(&h, "3 steps"), Some(false), "Space folds it again");
    assert!(h.query_by_label(step).is_none());
    assert!(h.get_by_label("3 steps").is_focused(), "focus stays on the line");
    h.key_press(egui::Key::Tab);
    h.run();
    assert!(!h.get_by_label("3 steps").is_focused(), "Tab moves on: no trap");
}

/// A finished message longer than the fold height is cut above its last line, with Show more;
/// Show less brings the cut back. A message still arriving is never cut.
#[test]
fn a_long_message_is_cut_with_show_more_and_one_still_arriving_is_not() {
    use craft_anything_ui_egui::state::FeedItem;
    use egui_kittest::kittest::NodeT;
    for streaming in [false, true] {
        let tag = if streaming { "Arriving" } else { "Finished" };
        let text = long_words(tag);
        let mut h = readable_feed(Mode::Beginner, egui::vec2(1280.0, 820.0), |_| {});
        h.state_mut().state.feed.push(FeedItem::Agent { text, streaming });
        // One still arriving has dots that never come to rest, so this counts frames.
        h.run_steps(30);
        let last = format!("{tag} line 40.");
        if streaming {
            h.get_by_label(&last);
            assert!(h.query_by_label("Show more").is_none(), "a message still arriving isn't cut");
            continue;
        }
        let more = h.get_by_label("Show more");
        assert_eq!(more.accesskit_node().data().is_expanded(), Some(false));
        assert!(more.rect().top() < h.get_by_label(&last).rect().bottom(), "the message is cut above its last line");
        more.click();
        h.run();
        assert_eq!(expanded(&h, "Show less"), Some(true));
        assert!(h.get_by_label("Show less").rect().top() >= h.get_by_label(&last).rect().bottom() - 0.5, "the whole message shows above Show less");
        h.get_by_label("Show less").click();
        h.run();
        assert!(h.get_by_label("Show more").rect().top() < h.get_by_label(&last).rect().bottom(), "cut again");
    }
}

/// An opened run and a message shown whole stay so when an item before them goes and a new one
/// arrives: they're kept by the items' ids, not their places.
#[test]
fn an_open_run_and_a_whole_message_stay_so_when_earlier_items_go_and_new_ones_arrive() {
    use craft_anything_ui_egui::state::FeedItem;
    let mut h = readable_feed(Mode::Beginner, egui::vec2(1280.0, 820.0), |a| a.state.feed.push(FeedItem::Agent { text: long_words("Kept"), streaming: false }));
    // Scrolled out of view at the top, so reached by the keyboard.
    page_to(&mut h, "3 steps");
    h.get_by_role_and_label(egui::accesskit::Role::Button, "3 steps").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    assert_eq!(expanded(&h, "3 steps"), Some(true), "the run opened");
    page_to(&mut h, "Show more");
    h.get_by_label("Show more").focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run();
    page_to(&mut h, "Show less");
    assert_eq!(expanded(&h, "Show less"), Some(true), "the message opened");
    let feed = &mut h.state_mut().state.feed;
    feed.remove(0);
    feed.push(FeedItem::Agent { text: "One more thing.".into(), streaming: false });
    h.run();
    page_to(&mut h, "One more thing.");
    page_to(&mut h, "Show less");
    assert_eq!(expanded(&h, "Show less"), Some(true), "the message is still whole");
    page_to(&mut h, "3 steps");
    assert_eq!(expanded(&h, "3 steps"), Some(true), "the run is still open");
}

/// The person's messages and the builder's are told apart by a mark and a name in the tree, not
/// by colour alone: each mark is a picture named for what the speaker is, beside a different name.
#[test]
fn the_person_and_the_builder_have_different_names_and_marks() {
    use egui::accesskit::Role;
    let mut h = readable_feed(Mode::Beginner, egui::vec2(1280.0, 820.0), |_| {});
    page_to(&mut h, "Person");
    let person = h.get_by_role_and_label(Role::Image, "Person").rect();
    let builder = h.get_by_role_and_label(Role::Image, "Builder").rect();
    let beside = |mark: egui::Rect, name: &str| {
        h.query_all_by_label(name)
            .map(|n| n.rect())
            .find(|r| (r.center().y - mark.center().y).abs() < mark.height())
            .unwrap_or_else(|| panic!("{name} beside its mark"))
    };
    let you = beside(person, "You");
    let builder_name = beside(builder, "Claude Code");
    assert!(you.center().x > builder_name.center().x, "the person's messages sit on the trailing side");
}

/// The feed's new parts fit the smallest window and 200% zoom, in both modes and both themes:
/// inside the window across, and none over another.
#[test]
fn the_readable_feed_fits_the_smallest_window_and_200_percent_in_both_modes_and_themes() {
    use craft_anything_ui_egui::state::FeedItem;
    use egui::accesskit::Role;
    for mode in [Mode::Beginner, Mode::Experienced] {
        for light in [false, true] {
            for (size, zoom) in [(egui::vec2(760.0, 520.0), 1.0), (egui::vec2(760.0, 520.0), 2.0), (egui::vec2(1280.0, 820.0), 2.0)] {
                let mut h = harness_sized(size, move || {
                    let mut a = demo::app(demo::engine(mode, true));
                    demo::fill_project(&mut a);
                    a.state.feed.push(FeedItem::Agent { text: long_words("Fits"), streaming: false });
                    if light {
                        a.settings.theme = "studio-light".into();
                    }
                    a
                });
                h.ctx.set_zoom_factor(zoom);
                h.run();
                let case = format!("{mode:?}, light {light}, {size:?} at {zoom}x");
                let screen = h.ctx.content_rect();
                // Not all of them are in view at once: the ones that are, page by page.
                let mut seen = [false; 5];
                page_feed(&mut h, egui::Key::End);
                for _ in 0..200 {
                    let rects = [
                        h.query_by_role_and_label(Role::Button, "3 steps").map(|n| n.rect()),
                        h.query_by_role_and_label(Role::Image, "Person").map(|n| n.rect()),
                        h.query_by_label("You").map(|n| n.rect()),
                        h.query_by_role_and_label(Role::Image, "Builder").map(|n| n.rect()),
                        h.query_by_label("Show more").map(|n| n.rect()),
                    ];
                    for (i, r) in rects.iter().enumerate().filter_map(|(i, r)| Some((i, (*r)?))) {
                        seen[i] = true;
                        assert!(r.left() >= screen.left() - 0.5 && r.right() <= screen.right() + 0.5, "part {i} at {r:?} leaves {screen:?}, {case}");
                        for (j, other) in rects.iter().enumerate().skip(i + 1).filter_map(|(j, r)| Some((j, (*r)?))) {
                            assert!(!r.shrink(0.5).intersects(other.shrink(0.5)), "parts {i} {r:?} and {j} {other:?} overlap, {case}");
                        }
                    }
                    if seen == [true; 5] {
                        break;
                    }
                    page_feed(&mut h, egui::Key::PageUp);
                }
                assert_eq!(seen, [true; 5], "every part was in view, {case}");
            }
        }
    }
}

/// Every piece of text painted this frame: its words, where, and how faded.
fn texts(h: &Harness<'static, CraftApp>) -> Vec<(String, egui::Pos2, f32)> {
    h.output()
        .shapes
        .iter()
        .filter_map(|s| match &s.shape {
            egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos, t.opacity_factor)),
            _ => None,
        })
        .collect()
}

/// A short project conversation with motion reduced or allowed, left for Home and opened again:
/// the harness holds the frame that opens it.
fn opened_feed(reduce: bool) -> Harness<'static, CraftApp> {
    use craft_anything_engine::settings::ReduceMotion;
    use craft_anything_ui_egui::state::{FeedItem, UserItem};
    let mut h = harness_sized(egui::vec2(1280.0, 820.0), move || {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        a.settings.reduce_motion = if reduce { ReduceMotion::On } else { ReduceMotion::Off };
        a.state.feed = vec![
            FeedItem::User(UserItem::Text("Make a clock".into())),
            FeedItem::Agent { text: "A clock with hands.".into(), streaming: false },
            FeedItem::Agent { text: "It ticks each second.".into(), streaming: false },
        ]
        .into();
        a
    });
    h.state_mut().state.screen = Screen::Home;
    h.step();
    h.state_mut().state.screen = Screen::Project;
    h.step();
    h
}

/// The feed fades in as it opens and every new item fades in once; nothing is laid out anywhere
/// but where it ends up, and with Reduce motion the first frame is already the last.
#[test]
fn the_feed_fades_in_without_moving_and_reduce_motion_shows_it_at_once() {
    let words = ["Make a clock", "A clock with hands.", "It ticks each second."];
    let feed_text = |all: &[(String, egui::Pos2, f32)]| all.iter().filter(|(s, ..)| words.contains(&s.as_str())).cloned().collect::<Vec<_>>();
    let place = |all: &[(String, egui::Pos2, f32)]| all.iter().map(|(s, p, _)| (s.clone(), *p)).collect::<Vec<_>>();

    let mut still = opened_feed(true);
    let first = feed_text(&texts(&still));
    assert_eq!(first.len(), words.len(), "the reduced first frame paints every message: {first:?}");
    assert!(first.iter().all(|(.., o)| *o >= 1.0), "nothing fades with Reduce motion: {first:?}");
    still.run();
    let settled = feed_text(&texts(&still));
    assert_eq!(place(&first), place(&settled), "the reduced first frame is the settled one");

    let mut moving = opened_feed(false);
    let opening = feed_text(&texts(&moving));
    assert!(opening.iter().any(|(.., o)| *o < 1.0) || opening.len() < words.len(), "the feed fades in as it opens: {opening:?}");
    moving.run();
    let landed = feed_text(&texts(&moving));
    assert!(landed.iter().all(|(.., o)| *o >= 1.0), "the fade ends: {landed:?}");
    assert_eq!(place(&landed), place(&settled), "with motion the feed lands where it is without");

    // A new item fades in once; the ones already there stay as they are.
    moving.state_mut().state.feed.push(craft_anything_ui_egui::state::FeedItem::Agent { text: "Now it chimes.".into(), streaming: false });
    moving.step();
    let all = texts(&moving);
    assert!(feed_text(&all).iter().all(|(.., o)| *o >= 1.0), "the earlier messages don't fade again: {all:?}");
    assert!(all.iter().filter(|(s, ..)| s == "Now it chimes.").all(|(.., o)| *o < 1.0), "the new message fades in");
    moving.run();
    assert!(texts(&moving).iter().filter(|(s, ..)| s == "Now it chimes.").all(|(.., o)| *o >= 1.0), "and its fade ends");
}

/// Scrolled back up a long conversation, "Jump to latest" shows; used from the keyboard it brings
/// the end into view, goes, and leaves the keyboard in the prompt box.
#[test]
fn jump_to_latest_shows_away_from_the_end_and_takes_the_keyboard_to_the_prompt_box() {
    use craft_anything_ui_egui::state::FeedItem;
    let mut h = readable_feed(Mode::Beginner, egui::vec2(1280.0, 820.0), |a| {
        a.state.feed = (0..40).map(|i| FeedItem::Agent { text: format!("Answer number {i}."), streaming: false }).collect::<Vec<_>>().into();
    });
    let window = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1280.0, 820.0));
    assert!(h.query_by_label("Jump to latest").is_none(), "at the end there's nothing to jump to");
    let last = h.get_by_label("Answer number 39.").rect();
    h.event(egui::Event::PointerMoved(egui::pos2(last.center().x, 300.0)));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 4000.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
    h.run_steps(8);
    assert!(!window.contains_rect(h.get_by_label("Answer number 39.").rect()), "scrolled away from the end");
    let jump = h.get_by_label("Jump to latest");
    assert!(window.contains_rect(jump.rect()), "the button is in the window");
    jump.focus();
    h.run();
    h.key_press(egui::Key::Enter);
    h.run_steps(8);
    assert!(window.contains_rect(h.get_by_label("Answer number 39.").rect()), "the end is in view");
    assert!(h.query_by_label("Jump to latest").is_none(), "the button went");
    assert!(h.get_by_label("Ask for a change").is_focused(), "the keyboard is in the prompt box");
}

/// In the smallest window at 200% "Jump to latest" covers no message's words or actions, wherever
/// the conversation is scrolled to; it stays a whole control clear of the prompt box, and the
/// keyboard uses it.
#[test]
fn jump_to_latest_covers_no_message_in_the_smallest_window_at_200_percent() {
    use craft_anything_ui_egui::state::{FeedItem, UserItem};
    use egui::accesskit::Role;
    let mut h = readable_feed(Mode::Beginner, egui::vec2(760.0, 520.0), |a| {
        nothing_waiting(a);
        a.state.feed = (0..12)
            .flat_map(|i| {
                [
                    FeedItem::User(UserItem::Text(format!("Request {i}, long enough to go on to a second line."))),
                    FeedItem::Agent { text: format!("Answer {i}, which also goes on to a second line of the page."), streaming: false },
                ]
            })
            .collect::<Vec<_>>()
            .into();
    });
    h.ctx.set_zoom_factor(2.0);
    h.run_steps(12);
    let mut seen = 0;
    for step in 0..12 {
        let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
        h.event(egui::Event::PointerMoved(feed.center()));
        h.event(egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, if step == 0 { 300.0 } else { 17.0 }),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(12);
        let window = h.ctx.content_rect();
        let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
        let jump = h.get_by_role_and_label(Role::Button, "Jump to latest").rect();
        assert!(window.contains_rect(jump) && jump.height() >= 24.0 - 0.5, "step {step}: {jump:?} is a whole control in {window:?}");
        let prompt = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("project-composer-clip"))).expect("the prompt box was drawn");
        assert!(jump.bottom() <= prompt.top(), "step {step}: {jump:?} is clear of the prompt box {prompt:?}");
        let words = h.query_all_by(|n| {
            n.role() == Role::Label && n.value().or_else(|| n.label()).is_some_and(|l| l.contains(", long enough") || l.contains(", which also"))
        });
        for (what, r) in
            words.map(|n| ("words", n.rect())).chain(h.query_all_by_role_and_label(Role::Button, "Copy the message").map(|n| ("actions", n.rect())))
        {
            // What of it shows.
            let shown = r.intersect(feed);
            if shown.is_positive() {
                seen += 1;
                assert!(!jump.shrink(0.5).intersects(shown), "step {step}: {jump:?} covers {what} at {shown:?}");
            }
        }
    }
    assert!(seen > 12, "messages were in view: {seen}");
    h.get_by_label("Jump to latest").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(12);
    assert!(h.query_by_label("Jump to latest").is_none(), "used from the keyboard, it went to the end");
}

/// On a project's page the prompt box's keyboard hint is on the middle line of the controls beside
/// it and of Send, at 100% and 200%.
#[test]
fn a_projects_prompt_hint_is_level_with_the_controls_beside_it() {
    use egui::accesskit::Role;
    let mut h = readable_feed(Mode::Beginner, egui::vec2(2560.0, 1640.0), nothing_waiting);
    for zoom in [1.0, 2.0] {
        h.ctx.set_zoom_factor(zoom);
        h.run_steps(8);
        let hint = h.get_by_label("Enter to send · Shift+Enter for a new line").rect().center().y;
        let beside = h.get_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with("Approvals"))).rect().center().y;
        let send = h.get_by_label("Send").rect().center().y;
        assert!((hint - send).abs() < 1.0 && (hint - beside).abs() < 1.0, "{zoom}x: the hint at {hint}, Send at {send}, Approvals at {beside}");
    }
}

/// The prompt box is whole in the smallest window, its row with Send in it, at every zoom and
/// whatever is in it or over it: the conversation gives up its height first.
#[test]
fn the_prompt_box_is_whole_in_the_smallest_window_at_every_zoom() {
    use craft_anything_ui_egui::state::{FeedItem, PlanStatus, PlanStep, UserItem};
    use egui::accesskit::Role;
    const PICTURE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.craft-anything.png");
    let long = "A draft of several lines.\n".repeat(12);
    let picture = || vec![std::path::PathBuf::from(PICTURE)];
    // The same picture under other names, and a video, which adds a line of words.
    let many = || (0..5).map(|i| std::path::PathBuf::from(format!("shot-{i}.png"))).chain(picture()).chain(["clip.mp4".into()]).collect::<Vec<_>>();
    for zoom in [2.0, 1.5, 1.0] {
        for (state, draft, files, back, plan) in [
            ("nothing in it", "", vec![], false, false),
            ("scrolled back", "", vec![], true, false),
            ("a long draft", long.as_str(), vec![], true, false),
            ("a picture", "", picture(), true, false),
            ("many files and a long draft", long.as_str(), many(), true, false),
            ("a plan", "", vec![], true, true),
            ("a plan, a picture and a long draft", long.as_str(), picture(), true, true),
        ] {
            let mut h = readable_feed(Mode::Beginner, egui::vec2(760.0, 520.0), move |a| {
                nothing_waiting(a);
                a.state.feed = (0..20).map(|i| FeedItem::User(UserItem::Text(format!("Request {i}, with words that go on to a second line.")))).collect();
                if plan {
                    let steps = (1..=9).map(|n| PlanStep { text: format!("Step {n}"), doing: String::new(), status: PlanStatus::Todo }).collect();
                    a.state.feed.push(FeedItem::Plan(steps));
                }
            });
            h.ctx.set_zoom_factor(zoom);
            h.run_steps(8);
            h.state_mut().state.project_input = draft.into();
            h.state_mut().state.project_attachments = files.clone();
            h.run_steps(8);
            if files.iter().any(|f| f.to_str() == Some(PICTURE)) {
                // Read in the background, its name shows as a chip until its tile does.
                let started = Instant::now();
                while h.query_by_role_and_label(Role::Image, "ai.storyteller.craft-anything.png").is_none() {
                    assert!(started.elapsed() < Duration::from_secs(20), "the picture's tile shows, {state} at {zoom}x");
                    std::thread::sleep(Duration::from_millis(10));
                    h.run_steps(1);
                }
                h.run_steps(8);
            }
            if back {
                let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
                h.event(egui::Event::PointerMoved(feed.center()));
                h.event(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, 600.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::NONE,
                });
                h.run_steps(12);
            }
            let window = h.ctx.content_rect();
            let clip = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("project-composer-clip"))).expect("the prompt box was drawn");
            let content = h.ctx.data(|d| d.get_temp::<f32>(egui::Id::unique("project-composer-content"))).expect("and measured");
            assert!(window.contains_rect(clip) && content <= clip.height() + 0.5, "{state} at {zoom}x: {content} high in {clip:?}, in {window:?}");
            let send = h.get_by_label("Send").rect();
            assert!(clip.contains_rect(send), "{state} at {zoom}x: Send at {send:?} is outside {clip:?}");
            if !files.is_empty() {
                // What is attached has a row of its own: the first of it, over the text.
                let first = format!("Remove {}", files[0].file_name().unwrap().to_string_lossy());
                let first = h.get_by_label(&first).rect();
                assert!(clip.contains_rect(first) && first.bottom() <= send.top(), "{state} at {zoom}x: {first:?} shows in {clip:?}");
                // A long draft is scrolled, so where its text starts isn't where it shows.
                if draft.is_empty() {
                    let text = h.get_by_role_and_label(Role::MultilineTextInput, "Ask for a change").rect();
                    assert!(first.bottom() <= text.top(), "{state} at {zoom}x: {first:?} is clear of the text {text:?}");
                }
            }
            let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
            assert!(feed.height() >= 20.0, "{state} at {zoom}x: a line of the conversation shows: {feed:?}");
            if state == "scrolled back" {
                h.get_by_label("Jump to latest");
            }
        }
    }
}

// ---- The panes: folded and resized from their edges (R2.14) -----------------------------------

use craft_anything_ui_egui::panes::{self, Pane};

/// Steps after a pane is folded, shown or opened: more than its slide takes.
const SETTLE: usize = 10;

/// A project's page with its side panel, in a window of `size`. Its frames are closer together
/// than the other tests', so two clicks a frame apart are a double-click.
fn pane_harness(size: egui::Vec2) -> Harness<'static, CraftApp> {
    pane_harness_at(size, 1.0, 0.05)
}

/// [`pane_harness`] on a display scaled by `scale`, with its frames `dt` seconds apart; `size` is
/// in points.
fn pane_harness_at(size: egui::Vec2, scale: f32, dt: f32) -> Harness<'static, CraftApp> {
    let mut h = Harness::builder().with_size(size).with_pixels_per_point(scale).with_max_steps(32).with_step_dt(dt).build_eframe(|cc| {
        CraftApp::setup_context(&cc.egui_ctx);
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        demo::fill_project(&mut a);
        demo::fill_projects(&mut a);
        a
    });
    h.run_steps(6);
    h
}

/// Presses at `from`, moves to `to` a few steps at a time, and lets go there.
fn drag(h: &mut Harness<'static, CraftApp>, from: egui::Pos2, to: egui::Pos2) {
    let button = |pos, pressed| egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
    h.event(egui::Event::PointerMoved(from));
    h.run_steps(1);
    h.event(button(from, true));
    h.run_steps(1);
    for i in 1..=4 {
        h.event(egui::Event::PointerMoved(from + (to - from) * (i as f32 / 4.0)));
        h.run_steps(1);
    }
    h.event(button(to, false));
    h.run_steps(2);
}

/// A splitter's place, and its value: the pane's width as screen readers hear it.
fn splitter(h: &Harness<'static, CraftApp>, label: &str) -> (egui::Rect, f64) {
    let node = h.get_by_role_and_label(egui::accesskit::Role::Splitter, label);
    (node.rect(), node.accesskit_node().numeric_value().expect("the splitter says its width"))
}

#[test]
fn dragging_a_pane_s_edge_resizes_it_within_its_limits_and_the_feed_keeps_its_room() {
    let mut h = pane_harness(egui::vec2(1280.0, 820.0));
    // Grabbed above the tab that sits on the middle of each edge.
    let grab = |r: egui::Rect| egui::pos2(r.center().x, r.top() + 60.0);
    let (side, before) = splitter(&h, "Side panel width");
    let (bar, _) = splitter(&h, "Sidebar width");
    // Dragged far into the feed: as wide as it goes, and the page between the panes keeps its least.
    drag(&mut h, grab(side), egui::pos2(bar.center().x + 20.0, grab(side).y));
    let (side, wide) = splitter(&h, "Side panel width");
    assert!(wide > before, "dragging the edge into the feed widened the panel: {before} then {wide}");
    assert!(wide <= f64::from(panes::SIDE.max));
    assert!(side.center().x - bar.center().x >= panes::SIDE.page_min - 1.0, "the page between the panes is {}", side.center().x - bar.center().x);
    assert_eq!(f64::from(h.state().state.side_width), wide, "the width it has is the one kept");
    // Dragged far out to the window's edge: never narrower than its least.
    drag(&mut h, grab(side), egui::pos2(1270.0, grab(side).y));
    let (_, narrow) = splitter(&h, "Side panel width");
    assert!(narrow < wide && narrow >= f64::from(panes::SIDE.min), "{narrow} is inside the limits");
    // A double-click gives it its usual width back.
    let strip = h.get_by_role_and_label(egui::accesskit::Role::Splitter, "Side panel width");
    strip.click();
    strip.click();
    h.run_steps(2);
    assert_eq!(splitter(&h, "Side panel width").1, f64::from(panes::SIDE.default), "back to its usual width");
    // The sidebar's edge too, inside its own limits.
    let (side, _) = splitter(&h, "Side panel width");
    drag(&mut h, grab(bar), egui::pos2(side.center().x, grab(bar).y));
    let (_, sidebar) = splitter(&h, "Sidebar width");
    assert!(sidebar > f64::from(panes::SIDEBAR.default) && sidebar <= f64::from(panes::SIDEBAR.max), "the sidebar is {sidebar} wide");
}

#[test]
fn folding_a_pane_leaves_its_tab_and_showing_it_again_gives_back_its_width() {
    let mut h = pane_harness(egui::vec2(1280.0, 820.0));
    let window = h.ctx.content_rect();
    h.state_mut().state.side_width = 400.0;
    h.run_steps(2);
    let tab = h.get_by_label("Fold the side panel");
    assert_eq!(tab.accesskit_node().data().is_expanded(), Some(true), "the tab says the panel is open");
    tab.click();
    h.run_steps(SETTLE);
    assert!(h.query_by_label("Open folder").is_none(), "the panel's contents are folded away");
    assert!(h.query_by_role_and_label(egui::accesskit::Role::Splitter, "Side panel width").is_none(), "nothing to resize while folded");
    let tab = h.get_by_label("Show the side panel");
    assert_eq!(tab.accesskit_node().data().is_expanded(), Some(false), "the tab says the panel is folded");
    assert!(window.contains_rect(tab.rect()) && tab.rect().right() >= window.right() - 1.0, "the tab is left at the window's edge: {:?}", tab.rect());
    assert!(h.state().state.side_folded, "kept folded");
    tab.click();
    h.run_steps(SETTLE);
    h.get_by_label("Open folder");
    assert_eq!(splitter(&h, "Side panel width").1, 400.0, "the width it had before");

    // The sidebar folds to its icons and back to its width, the same way.
    h.state_mut().state.sidebar_width = 320.0;
    h.run_steps(2);
    h.get_by_label("Fold the sidebar").click();
    h.run_steps(SETTLE);
    assert!(h.get_by_label("New project").rect().width() <= 60.0, "folded to icons");
    h.get_by_label("Show the sidebar").click();
    h.run_steps(SETTLE);
    assert_eq!(splitter(&h, "Sidebar width").1, 320.0, "the width it had before");
    // Both tabs are at one height.
    let (a, b) = (h.get_by_label("Fold the sidebar").rect(), h.get_by_label("Fold the side panel").rect());
    assert!((a.center().y - b.center().y).abs() < 1.0, "the tabs are at {} and {}", a.center().y, b.center().y);
}

#[test]
fn pane_widths_and_folds_come_back_after_a_restart() {
    struct Saved(Option<String>);
    impl eframe::Storage for Saved {
        fn get_string(&self, key: &str) -> Option<String> {
            (key == craft_anything_ui_egui::PREFS_KEY).then(|| self.0.clone()).flatten()
        }
        fn set_string(&mut self, key: &str, value: String) {
            if key == craft_anything_ui_egui::PREFS_KEY {
                self.0 = Some(value);
            }
        }
        fn remove_string(&mut self, _: &str) {
            self.0 = None;
        }
        fn flush(&mut self) {}
    }
    let mut first = demo::app(demo::engine(Mode::Beginner, true));
    first.state.sidebar_width = 333.0;
    first.state.side_width = 444.0;
    first.state.side_folded = true;
    first.state.sidebar_folded = true;
    let mut storage = Saved(None);
    eframe::App::save(&mut first, &mut storage);
    let mut next = demo::app(demo::engine(Mode::Beginner, true));
    assert_ne!(next.state.side_width, 444.0, "a new start begins at the usual widths");
    next.load_prefs(Some(&storage));
    let s = &next.state;
    assert_eq!((s.sidebar_width, s.side_width, s.sidebar_folded, s.side_folded), (333.0, 444.0, true, true), "kept across the restart");
    // A width saved out of its limits (by hand, or an older version) comes back inside them.
    let mut prefs = next.prefs();
    prefs.side_width = Some(5000.0);
    storage.0 = Some(serde_json::to_string(&prefs).unwrap());
    next.load_prefs(Some(&storage));
    assert!(next.state.side_width <= panes::SIDE.max);
}

#[test]
fn the_keyboard_folds_shows_and_resizes_the_panes() {
    let mut h = pane_harness(egui::vec2(1280.0, 820.0));
    h.get_by_label("Fold the side panel").focus();
    h.run_steps(2);
    h.key_press(egui::Key::Enter);
    h.run_steps(SETTLE);
    assert!(h.state().state.side_folded, "Enter folded it");
    assert!(h.get_by_label("Show the side panel").is_focused(), "the keyboard stays on the tab");
    h.key_press(egui::Key::Space);
    h.run_steps(SETTLE);
    assert!(!h.state().state.side_folded, "Space showed it again");
    // Left moves the side panel's edge left (wider); Right moves it back.
    let before = splitter(&h, "Side panel width").1;
    h.get_by_role_and_label(egui::accesskit::Role::Splitter, "Side panel width").focus();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowLeft);
    h.run_steps(1);
    h.key_press(egui::Key::ArrowLeft);
    h.run_steps(2);
    let wider = splitter(&h, "Side panel width").1;
    assert!(wider > before, "Left widened it: {before} then {wider}");
    assert!(h.get_by_role_and_label(egui::accesskit::Role::Splitter, "Side panel width").is_focused(), "the arrows didn't move the keyboard away");
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    assert!(splitter(&h, "Side panel width").1 < wider, "Right narrowed it");
    // The sidebar's grows to the right.
    let before = splitter(&h, "Sidebar width").1;
    h.get_by_role_and_label(egui::accesskit::Role::Splitter, "Sidebar width").focus();
    h.run_steps(2);
    h.key_press(egui::Key::ArrowRight);
    h.run_steps(2);
    assert!(splitter(&h, "Sidebar width").1 > before, "Right widened the sidebar");
}

#[test]
fn a_narrow_window_opens_the_side_panel_over_the_feed_and_escape_closes_it() {
    let mut h = pane_harness(egui::vec2(760.0, 820.0));
    // Not poured into the feed: folded, with its tab at the window's edge.
    assert!(h.query_by_label("Open folder").is_none() && h.query_by_label("Project details").is_none(), "the details aren't in the feed");
    let send = h.get_by_label("Send").rect();
    h.get_by_label("Show the side panel").click();
    h.run_steps(SETTLE);
    let folder = h.get_by_label("Open folder").rect();
    assert!(folder.left() < send.right(), "it is over the feed: {folder:?}, Send {send:?}");
    assert_eq!(h.get_by_label("Send").rect(), send, "the feed under it didn't move or shrink");
    assert!(h.get_by_label("Fold the side panel").is_focused(), "the keyboard went into it, to its tab");
    assert!(!h.state().state.side_folded, "opening it over the feed isn't a choice kept for wide windows");
    h.key_press(egui::Key::Escape);
    h.run_steps(SETTLE);
    assert!(h.query_by_label("Open folder").is_none(), "Escape closed it");
    assert_eq!(h.state().state.screen, Screen::Project, "and only it: the page stays");
    assert!(h.get_by_label("Show the side panel").is_focused(), "the keyboard is back on its tab");
    // A click on the feed beside it closes it too, and goes no further.
    h.get_by_label("Show the side panel").click();
    h.run_steps(SETTLE);
    h.get_by_label("Open folder");
    let at = egui::pos2(120.0, 300.0);
    h.event(egui::Event::PointerMoved(at));
    h.run_steps(1);
    for pressed in [true, false] {
        h.event(egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE });
    }
    h.run_steps(SETTLE);
    assert!(h.query_by_label("Open folder").is_none(), "a click on the page closed it");
    // The sidebar opens over the page from its icons the same way.
    h.get_by_label("Show the sidebar").click();
    h.run_steps(SETTLE);
    assert!(h.get_by_label("New project").rect().width() > 100.0, "the sidebar is open at its width, over the page");
    assert_eq!(h.get_by_label("Send").rect(), send, "the page under it didn't move");
    h.key_press(egui::Key::Escape);
    h.run_steps(SETTLE);
    assert!(h.get_by_label("New project").rect().width() <= 60.0, "back to its icons");
}

/// A pane open over the page goes with the page: on another screen, or on another project, nothing
/// is dimmed and Escape isn't spent on a panel that isn't there.
#[test]
fn a_pane_over_the_page_closes_when_the_page_changes() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    let d = tempfile::tempdir().unwrap();
    let other = Workspace::create(d.path(), "Other", "A notes app", TargetRef::None).unwrap();
    for to_project in [false, true] {
        let mut h = pane_harness(egui::vec2(760.0, 820.0));
        h.get_by_label("Show the side panel").click();
        h.run_steps(SETTLE);
        assert_eq!(h.state().state.panes.over, Some(Pane::Side));
        if to_project {
            h.state_mut().open_workspace(other.clone());
        } else {
            h.state_mut().state.screen = Screen::Home;
        }
        h.run_steps(SETTLE);
        assert_eq!(h.state().state.panes.over, None);
        h.state_mut().state.screen = Screen::Project;
        h.run_steps(SETTLE);
        assert!(h.query_by_label("Open folder").is_none(), "and doesn't come back by itself");
        // On another project the keyboard stays on the tab it was on; away from one the tab is gone.
        assert!(to_project || !h.get_by_label("Show the side panel").is_focused(), "nor take the keyboard");
    }
}

/// A dialog's keys and commands never put a second dialog in the place of an open one, which would
/// drop what was typed in it and what waits on it.
#[test]
fn a_command_that_opens_a_dialog_leaves_the_open_one() {
    use craft_anything_ui_egui::state::Modal;
    let mut h = pane_harness(egui::vec2(1280.0, 820.0));
    h.state_mut().state.modal = Some(Modal::Ghidra);
    h.run_steps(2);
    for query in ["Keyboard shortcuts", "Rename the project"] {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(2);
        h.state_mut().state.palette.query = query.into();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(SETTLE);
        assert_eq!(h.state().state.modal, Some(Modal::Ghidra), "{query}");
    }
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
    h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::S);
    h.run_steps(SETTLE);
    assert_eq!(h.state().state.modal, Some(Modal::Ghidra), "nor by its keys");
    assert!(h.state().state.toasts.iter().any(|(t, _)| t.contains("Close the open dialog first")), "it says why");
}

#[test]
fn the_palette_folds_and_shows_the_panes_as_their_tabs_do() {
    let palette = |h: &mut Harness<'static, CraftApp>, command: &str| {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(2);
        h.state_mut().state.palette.query = command.into();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(SETTLE);
    };
    let mut h = pane_harness(egui::vec2(1280.0, 820.0));
    palette(&mut h, "Fold the side panel");
    assert!(h.state().state.side_folded && h.query_by_label("Open folder").is_none(), "folded, as its tab folds it");
    h.get_by_label("Show the side panel");
    palette(&mut h, "Show the side panel");
    assert!(!h.state().state.side_folded);
    h.get_by_label("Open folder");
    palette(&mut h, "Fold the sidebar");
    assert!(h.state().state.sidebar_folded && h.get_by_label("New project").rect().width() <= 60.0);
    palette(&mut h, "Show the sidebar");
    assert!(!h.state().state.sidebar_folded && h.get_by_label("New project").rect().width() > 100.0);
    // In a narrow window, Show opens it over the feed, with the keyboard in it.
    h.set_size(egui::vec2(760.0, 820.0));
    h.run_steps(SETTLE);
    palette(&mut h, "Show the side panel");
    h.get_by_label("Open folder");
    assert!(h.get_by_label("Fold the side panel").is_focused());
    palette(&mut h, "Fold the side panel");
    assert!(h.query_by_label("Open folder").is_none());
    // Away from a project there is no side panel to show, and it says so.
    h.state_mut().state.screen = Screen::Home;
    h.run_steps(2);
    palette(&mut h, "Show the side panel");
    assert!(h.state().state.toasts.iter().any(|(t, error)| *error && t.contains("Open a project first")), "{:?}", h.state().state.toasts);
}

#[test]
fn the_sidebar_s_theme_switch_picks_light_or_dark_and_says_which() {
    use egui::accesskit::Role;
    let mut h = pane_harness(egui::vec2(1280.0, 820.0));
    // egui gives a chosen segment to screen readers as pressed.
    let selected = |h: &Harness<'static, CraftApp>, label: &str| {
        h.get_by_role_and_label(Role::Button, label).accesskit_node().toggled().map(|t| t == egui::accesskit::Toggled::True)
    };
    // Following the system, which says nothing here: dark, and the switch says so.
    assert_eq!((selected(&h, "Light"), selected(&h, "Dark")), (Some(false), Some(true)));
    // Picking the theme shown already makes it a choice instead of following the system.
    h.get_by_role_and_label(Role::Button, "Dark").click();
    h.run_steps(2);
    assert_eq!(h.state().settings.theme, craft_anything_ui_egui::theme::ThemeKind::Studio.id(), "Dark is chosen explicitly");
    h.get_by_role_and_label(Role::Button, "Light").click();
    h.run_steps(SETTLE);
    assert_eq!(h.state().theme_kind(), craft_anything_ui_egui::theme::ThemeKind::StudioLight);
    assert_eq!((selected(&h, "Light"), selected(&h, "Dark")), (Some(true), Some(false)), "Light is the one selected now");
    // Settings is its own row, not beside the switch.
    let (light, settings) = (h.get_by_role_and_label(Role::Button, "Light").rect(), h.get_by_label("Settings").rect());
    assert!(!light.intersects(settings));
    // Folded to icons, it is one button that flips the theme.
    h.state_mut().state.sidebar_folded = true;
    h.run_steps(SETTLE);
    h.get_by_label("Switch to the dark theme").click();
    h.run_steps(SETTLE);
    assert_eq!(h.state().theme_kind(), craft_anything_ui_egui::theme::ThemeKind::Studio);
    h.get_by_label("Switch to the light theme");
}

#[test]
fn the_panes_and_their_tabs_fit_the_smallest_window_and_200_percent() {
    for (size, zoom) in [((760.0, 520.0), 1.0), ((760.0, 520.0), 2.0), ((1280.0, 820.0), 2.0), ((1280.0, 820.0), 1.0)] {
        let mut h = pane_harness(egui::vec2(size.0, size.1));
        h.ctx.set_zoom_factor(zoom);
        h.run_steps(SETTLE);
        let window = h.ctx.content_rect();
        let case = format!("{size:?} at {zoom}x");
        let rect = |h: &Harness<'static, CraftApp>, label: &str| h.get_by_label(label).rect();
        let tab = |h: &Harness<'static, CraftApp>, pane| rect(h, &pane_tab_label(h.state(), pane));
        let (bar, side) = (tab(&h, Pane::Sidebar), tab(&h, Pane::Side));
        for (name, r) in [("the sidebar's tab", bar), ("the side panel's tab", side), ("Settings", rect(&h, "Settings")), ("Send", rect(&h, "Send"))] {
            assert!(window.contains_rect(r), "{name} at {r:?} is outside {window:?}, {case}");
        }
        assert!(!bar.intersects(side), "the tabs overlap, {case}");
        for label in ["Send", "Ask for a change", "Settings"] {
            // The control, not a scroll bar named after it (the prompt box's text scrolls at 200%).
            let r = h.get_by(|n| n.label().as_deref() == Some(label) && n.role() != egui::accesskit::Role::ScrollBar).rect();
            assert!(!r.intersects(bar) && !r.intersects(side), "a tab covers {label} {r:?}, {case}");
        }
        // Opened over the page where there's no room beside it, the side panel fits the window.
        if h.state().state.panes.narrow(Pane::Side) {
            panes::set_open(h.state_mut(), Pane::Side, true);
            h.run_steps(SETTLE);
            let folder = rect(&h, "Open folder");
            assert!(folder.left() >= window.left() && folder.right() <= window.right(), "Open folder at {folder:?} is cut off, {case}");
            let tab = rect(&h, "Fold the side panel");
            assert!(window.contains_rect(tab) && !tab.intersects(folder), "its tab {tab:?}, {case}");
        }
    }
}

/// What a pane's tab says now.
fn pane_tab_label(app: &CraftApp, pane: Pane) -> String {
    pane.handle_label(panes::is_open(app, pane))
}

#[test]
fn each_pane_s_tab_is_a_target_at_least_24_points_across_open_or_folded() {
    let mut h = pane_harness(egui::vec2(1280.0, 820.0));
    for fold in [false, true] {
        h.state_mut().state.sidebar_folded = fold;
        h.state_mut().state.side_folded = fold;
        h.run_steps(SETTLE);
        for pane in [Pane::Sidebar, Pane::Side] {
            let tab = h.get_by_label(&pane_tab_label(h.state(), pane)).rect();
            assert!(tab.width() >= 24.0 && tab.height() >= 24.0, "{pane:?}'s tab, folded {fold}, is {:?}", tab.size());
        }
    }
}

/// On a display at 150% a window is rarely a whole number of points wide or high. The tabs stay on
/// egui's grid there, on every frame, beside the page and over it: a debug build writes "Unaligned"
/// over what isn't.
#[test]
fn the_panes_tabs_stay_on_egui_s_grid_at_a_fractional_scale() {
    use egui::emath::GuiRounding as _;
    const SCALE: f32 = 1.5;
    // In pixels, with room for the panes beside the page and without.
    for (w, h) in [(1921.0, 1231.0), (1920.0, 1033.0), (1141.0, 1030.0)] {
        // Frames close enough to see a slide on its way.
        let mut app = pane_harness_at(egui::vec2(w, h) / SCALE, SCALE, 0.02);
        for pane in [Pane::Sidebar, Pane::Side] {
            panes::set_open(app.state_mut(), pane, false);
        }
        app.run_steps(SETTLE * 3);
        for (pane, open) in [(Pane::Side, true), (Pane::Side, false), (Pane::Sidebar, true), (Pane::Sidebar, false)] {
            panes::set_open(app.state_mut(), pane, open);
            let mut places = Vec::new();
            for frame in 0..SETTLE * 3 {
                app.run_steps(1);
                let case = format!("{w}x{h} pixels, {pane:?} open {open}, frame {frame}");
                let marks = painted(&app, "Unaligned");
                assert!(marks.is_empty(), "egui marks {marks:?}, {case}");
                for tab in [Pane::Sidebar, Pane::Side] {
                    let rect = app.ctx.read_response(egui::Id::unique(("pane-handle", tab))).expect("the tab is drawn").rect;
                    assert_eq!(rect, rect.round_ui(), "{tab:?}'s tab is off the grid, {case}");
                    if tab == pane {
                        places.push(rect.left());
                    }
                }
            }
            places.dedup();
            assert!(places.len() > 2, "{pane:?} open {open} was seen on its way, {w}x{h}: {places:?}");
        }
    }
}

#[test]
fn folding_a_pane_from_the_palette_is_said_without_moving_the_keyboard() {
    let mut h = pane_harness(egui::vec2(1280.0, 820.0));
    let said = |h: &Harness<'static, CraftApp>, words: &str| {
        let node = h.get_by_label(words);
        assert_eq!(node.accesskit_node().live(), egui::accesskit::Live::Polite, "{words} is said through a live region");
    };
    for (command, words) in [("Fold the side panel", "Side panel folded"), ("Show the side panel", "Side panel shown"), ("Fold the sidebar", "Sidebar folded")]
    {
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(2);
        h.state_mut().state.palette.query = command.into();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(SETTLE);
        said(&h, words);
    }
}

// ---- R2.14: Advanced mode's project page keeps the same lines and gaps as Simple mode's --------

/// [`pane_harness`] in Advanced mode, at `zoom`.
fn advanced_project(size: egui::Vec2, zoom: f32) -> Harness<'static, CraftApp> {
    let mut h = pane_harness(size);
    h.state_mut().settings.mode = Mode::Experienced;
    h.ctx.set_zoom_factor(zoom);
    h.run_steps(SETTLE);
    h
}

/// Where the words `text` are painted, whole, with the clip they are painted in.
fn painted(h: &Harness<'static, CraftApp>, text: &str) -> Vec<(egui::Rect, egui::Rect)> {
    let one = |s: &egui::epaint::ClippedShape| match &s.shape {
        egui::Shape::Text(t) if t.galley.text() == text => Some((t.galley.rect.translate(t.pos.to_vec2()), s.clip_rect)),
        _ => None,
    };
    h.output().shapes.iter().filter_map(one).collect()
}

#[test]
fn the_title_bar_s_controls_share_a_line_and_keep_their_gap_in_advanced_mode() {
    use egui::accesskit::Role;
    let (gap, bar) = (craft_anything_ui_egui::theme::space::SM, craft_anything_ui_egui::titlebar::HEIGHT);
    for (size, zoom) in [((1280.0, 820.0), 1.0), ((1000.0, 700.0), 1.0), ((760.0, 520.0), 1.0), ((760.0, 520.0), 2.0)] {
        let h = advanced_project(egui::vec2(size.0, size.1), zoom);
        let case = format!("{size:?} at {zoom}x");
        let mut controls: Vec<_> = title_bar_parts(&h)
            .into_iter()
            .filter(|(name, role, rect)| *role != Role::Label && name != "Home" && rect.top() >= 0.0 && rect.bottom() <= bar)
            .collect();
        controls.sort_by(|a, b| a.2.left().total_cmp(&b.2.left()));
        assert!(controls.len() >= 6, "the bar's controls were found: {controls:?}, {case}");
        let middle = controls[0].2.center().y;
        for (name, _, rect) in &controls {
            assert!((rect.center().y - middle).abs() < 1.0, "{name} at {rect:?} is off the line at {middle}, {case}");
        }
        // Clean room comes first; those beside it are as tall (the mode switch's halves lie in its track).
        for (name, _, rect) in controls.iter().filter(|(name, _, _)| ["AI", "Settings", "Help", "More"].contains(&name.as_str())) {
            assert!((rect.height() - controls[0].2.height()).abs() < 0.5, "{name} at {rect:?} isn't as tall as {:?}, {case}", controls[0]);
        }
        for pair in controls.windows(2) {
            let (left, right) = (&pair[0], &pair[1]);
            // The mode switch's two halves, and the window's own buttons, touch.
            let joined = (left.0 == "Simple" && right.0 == "Advanced") || ["Minimise", "Maximise", "Restore"].contains(&left.0.as_str());
            assert!(joined || right.2.left() - left.2.right() >= gap - 0.5, "{} is crowded by {}: {pair:?}, {case}", left.0, right.0);
        }
    }
}

/// The four tabs' words keep room either side of them, however narrow the panel, and are never cut.
#[test]
fn the_side_panel_s_four_tabs_are_never_crowded_or_cut() {
    use craft_anything_ui_egui::theme::space;
    use egui::accesskit::Role;
    // At its usual width the panel has room for every word.
    for (size, zoom, width, pad) in [
        ((1280.0, 820.0), 1.0, panes::SIDE.default, Some(space::SM)),
        ((1280.0, 820.0), 1.0, panes::SIDE.max, Some(space::SM)),
        ((1280.0, 820.0), 1.0, panes::SIDE.min, None),
        ((760.0, 520.0), 2.0, panes::SIDE.default, None),
    ] {
        let mut h = advanced_project(egui::vec2(size.0, size.1), zoom);
        h.state_mut().state.side_width = width;
        panes::set_open(h.state_mut(), Pane::Side, true);
        h.run_steps(SETTLE * 2);
        let case = format!("{size:?} at {zoom}x, {width} wide");
        let list = h.get_by_role(Role::TabList).rect();
        for name in ["Overview", "Checks", "Outline", "Saved"] {
            let tab = h.get_by_role_and_label(Role::Tab, name).rect();
            assert!(list.contains_rect(tab), "{name}'s tab {tab:?} is outside the tabs {list:?}, {case}");
            let words = painted(&h, name).into_iter().find(|(words, _)| tab.intersects(*words));
            assert!(words.is_some() || pad.is_none(), "{name} lost its word, {case}");
            if let Some((words, clip)) = words {
                let least = pad.unwrap_or(space::XS) - 0.5;
                let (before, after) = (words.left() - tab.left(), tab.right() - words.right());
                assert!(before >= least && after >= least, "{name} is crowded: {before} before it and {after} after, {case}");
                assert!(clip.x_range().contains(words.left()) && clip.x_range().contains(words.right()), "{name} is cut, {case}");
            }
        }
    }
}

/// A message, a step and the tool calls in an opened run of work all start their words in one line.
#[test]
fn work_in_the_feed_starts_in_line_with_the_messages() {
    use craft_anything_ui_egui::state::{FeedItem, UserItem};
    let mut h = advanced_project(egui::vec2(1280.0, 820.0), 1.0);
    h.state_mut().state.feed = vec![
        FeedItem::User(UserItem::Text("A notes app".into())),
        FeedItem::Agent { text: "The list is in place.".into(), streaming: false },
        FeedItem::Step { step: craft_anything_ai::rebuild::Step::Build, text: "Adding tags".into() },
        FeedItem::Agent { text: "Tags are in too.".into(), streaming: false },
        FeedItem::Work { tools: vec![("write".into(), Some(true)), ("bash".into(), Some(true))], notes: Vec::new() },
        FeedItem::Agent { text: "Done.".into(), streaming: false },
    ]
    .into();
    h.run_steps(SETTLE);
    h.get_by_label("2 actions").click();
    h.run_steps(SETTLE * 2);
    let left = |text: &str| painted(&h, text).first().unwrap_or_else(|| panic!("{text} is shown")).0.left();
    let line = left("The list is in place.");
    for text in ["Adding tags", "Worked through 2 steps"] {
        assert!((left(text) - line).abs() < 1.0, "{text} starts at {}, the messages at {line}", left(text));
    }
}

/// In the smallest window at 200% the rows over the projects leave them no room of their own:
/// every row, pinned builds and the last project included, is still reached by keyboard, from
/// above and from below, and is then in view over the theme switch.
#[test]
fn the_projects_are_reached_in_the_smallest_window_at_200_percent_in_advanced_mode() {
    use craft_anything_engine::pins::{Pin, PinMode};
    let mut h = advanced_project(egui::vec2(760.0, 520.0), 2.0);
    let last = format!("{}, ", h.state().projects.last().expect("the demo has projects").manifest.name);
    let pin = |id: u32| craft_anything_ui_egui::pins::PinRow {
        project: "/projects/snake".into(),
        project_name: "Snake".into(),
        pin: Pin {
            version: 1,
            id,
            name: format!("Snake · pin {id}"),
            mode: PinMode::Frozen,
            created_ms: 1,
            round: None,
            bytes: 0,
            shared_bytes: 0,
            copied_shared_bytes: 0,
            program: None,
            site: false,
        },
        running: false,
    };
    h.state_mut().pins = (1..=4).map(pin).collect();
    h.run_steps(SETTLE);
    let focused = |h: &mut Harness<'static, CraftApp>, name: &str| {
        let row = |h: &Harness<'static, CraftApp>, focus: bool| {
            let row = h.get_by(|n| n.label().is_some_and(|l| l.starts_with(name)));
            if focus {
                row.focus();
            }
            row.rect()
        };
        row(h, true);
        h.run_steps(SETTLE);
        row(h, false)
    };
    let under = h.get_by(|n| n.label().is_some_and(|l| l.starts_with("Switch to the"))).rect();
    let bar = craft_anything_ui_egui::titlebar::HEIGHT;
    for name in ["Pinned builds", "Snake · pin 1", "Snake · pin 4", "Look for projects again", &last] {
        for from in ["New project", &last] {
            focused(&mut h, from);
            let row = focused(&mut h, name);
            assert!(row.top() >= bar && row.bottom() <= under.top(), "{name} at {row:?}, from {from}, isn't in view between {bar} and {under:?}");
        }
    }
}

// ---- R2.14: the side panel as Overview and Checks ---------------------------------------------

mod side_tabs {
    use super::*;
    use craft_anything_engine::workspace::rounds::{self, ChangeItem, ChangeList, FileChanges, ListVerdict, RoundCheck, RoundEnd, RoundRecord, RoundUsage};
    use craft_anything_engine::workspace::{CheckResult, Claim, TargetRef, Workspace};
    use egui::accesskit::Role;

    /// A website project with three checks (70%, 84%, 93%) and, with `records`, three rounds: the
    /// first's list checked with two files it doesn't name, the second stopped with a problem
    /// before its check, the third's list unverified. With `pictures`, the second check's two
    /// pictures are kept; `original` says whether the original's is.
    pub(super) fn project(records: bool, pictures: bool, original: bool) -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "Site", "Recreate this website", TargetRef::Website { url: "https://example.com".into() }).unwrap();
        let check = |round: u32, s: f64, claims: Vec<Claim>| CheckResult {
            similarity: Some(s),
            at_ms: 1,
            claims,
            ..CheckResult::new(CheckResult::WEB_VISUAL, round, true, "compared")
        };
        ws.manifest.checks = vec![
            check(1, 70.4, vec![Claim::new("The start page loads every file it asks for", true, "")]),
            check(2, 84.2, vec![Claim::new("The start page loads every file it asks for", true, "")]),
            check(
                3,
                93.1,
                vec![
                    Claim::new("The start page loads every file it asks for", true, ""),
                    Claim::new("/about doesn't scroll sideways at 390 px", false, "it's 412 px wide"),
                ],
            ),
        ];
        ws.manifest.number_checks();
        ws.save().unwrap();
        if records {
            let record = |ended, files: Option<FileChanges>, check: Option<u32>, changes| RoundRecord {
                round: 0,
                started_ms: 1,
                ended_ms: 2,
                ended,
                builder_worked: true,
                usage: RoundUsage::default(),
                files,
                files_not_counted: None,
                check: check.map(|round| RoundCheck { round, reused: false, results: Vec::new() }),
                changes,
                next: Vec::new(),
                builder: None,
                request_started_ms: None,
            };
            let item = |text: &str, matched| ChangeItem { text: text.into(), files: vec!["src".into()], matched };
            let checked =
                ChangeList { items: vec![item("The menu opens on a tap.", Some(true))], verdict: ListVerdict::Checked, uncovered_files: 2, cut: false };
            let unverified =
                ChangeList { items: vec![item("Made the footer darker.", Some(false))], verdict: ListVerdict::Unverified, uncovered_files: 0, cut: false };
            let files = FileChanges { added: 1, modified: 3, lines_added: 120, lines_removed: 8, ..FileChanges::default() };
            rounds::record(&ws.root, record(RoundEnd::Checked, Some(files), Some(1), Some(checked))).unwrap();
            rounds::record(&ws.root, record(RoundEnd::Failed { why: "npm couldn't install react.".into() }, None, None, None)).unwrap();
            rounds::record(&ws.root, record(RoundEnd::Checked, Some(FileChanges::default()), Some(3), Some(unverified))).unwrap();
        }
        if pictures {
            use craft_anything_engine::tools::web_common::{Image, encode_png};
            let width = craft_anything_engine::settings::BuildSettings::default().widths()[0];
            let png = |rgb: [u8; 3]| encode_png(&Image { width: 64, height: 48, rgba: [rgb[0], rgb[1], rgb[2], 255].repeat(64 * 48) }).unwrap();
            let shot = format!("screenshot-{width}.png");
            let built = ws.checks_dir().join("round-3");
            std::fs::create_dir_all(&built).unwrap();
            std::fs::write(built.join(&shot), png([40, 90, 200])).unwrap();
            if original {
                std::fs::create_dir_all(ws.capture_dir()).unwrap();
                std::fs::write(ws.capture_dir().join(&shot), png([200, 90, 40])).unwrap();
            }
        }
        (d, ws)
    }

    pub(super) fn side_harness(ws: Workspace, size: egui::Vec2) -> Harness<'static, CraftApp> {
        let mut h = harness_sized(size, move || {
            let mut a = demo::app(demo::engine(Mode::Beginner, true));
            a.workspace = Some(ws);
            a.state.screen = Screen::Project;
            a
        });
        h.run_steps(4);
        h
    }

    /// The node a screen reader names `name`: by its name, or a label's words.
    fn named<'a>(h: &'a Harness<'static, CraftApp>, name: &'a str) -> egui_kittest::Node<'a> {
        h.get_by(|n| n.role() != Role::TextRun && (n.label().as_deref() == Some(name) || (n.label().is_none() && n.value().as_deref() == Some(name))))
    }

    fn said(n: &egui_kittest::kittest::AccessKitNode<'_>) -> String {
        n.label().or_else(|| n.value()).unwrap_or_default()
    }

    fn selected(h: &Harness<'static, CraftApp>, label: &str) -> bool {
        h.get_by_role_and_label(Role::Tab, label).accesskit_node().is_selected() == Some(true)
    }

    fn checks_tab(h: &mut Harness<'static, CraftApp>) {
        h.get_by_role_and_label(Role::Tab, "Checks").click();
        h.run_steps(4);
    }

    #[test]
    fn the_side_panel_has_overview_and_checks_tabs_that_switch_by_mouse_and_keyboard() {
        let (_d, ws) = project(true, false, false);
        let mut h = side_harness(ws.clone(), egui::vec2(1280.0, 820.0));
        assert!(h.query_by_role(Role::TabList).is_some(), "the tabs are a tab list");
        assert!(selected(&h, "Overview") && !selected(&h, "Checks"));
        h.get_by_label("Time spent");
        checks_tab(&mut h);
        assert!(selected(&h, "Checks") && !selected(&h, "Overview"));
        assert!(h.query_by_label("Time spent").is_none(), "the Overview's tiles went with it");
        // The keyboard: Left from Checks goes to Overview, picks it, and the keyboard goes with it.
        h.get_by_role_and_label(Role::Tab, "Checks").focus();
        h.run_steps(2);
        h.key_press(egui::Key::ArrowLeft);
        h.run_steps(3);
        assert!(selected(&h, "Overview"));
        assert!(h.get_by_role_and_label(Role::Tab, "Overview").is_focused(), "the keyboard moved to the tab it picked");
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(3);
        assert!(selected(&h, "Checks") && h.get_by_role_and_label(Role::Tab, "Checks").is_focused());
        // Kept for the session: the project opened again shows the same tab.
        h.state_mut().open_workspace(ws);
        h.run_steps(4);
        assert!(selected(&h, "Checks"));
    }

    #[test]
    fn the_overview_shows_rounds_files_time_and_cost_and_a_dash_for_a_cost_not_reported() {
        use craft_anything_engine::workspace::ProjectUsage;
        let (_d, ws) = project(true, false, false);
        ProjectUsage::update(&ws.root, |u| {
            u.work_ms = 725_000;
            u.add_turn(1_000, 100, None, false);
        })
        .unwrap();
        let h = side_harness(ws, egui::vec2(1280.0, 820.0));
        for label in ["Rounds", "Files changed", "Time spent", "AI cost"] {
            h.get_by_label(label);
        }
        h.get_by_label("3");
        h.get_by_label("12m 05s");
        // The last round the builder worked in changed no files: none, not an earlier round's four.
        h.get_by_label("0");
        h.get_by_label("—");
    }

    #[test]
    fn the_likeness_history_has_a_point_per_check_and_says_its_values_and_change() {
        let (_d, ws) = project(false, false, false);
        let h = side_harness(ws, egui::vec2(1280.0, 820.0));
        named(&h, "Likeness: 93%");
        let chart = h.get_by_role_and_label(Role::Image, "Likeness at each check");
        let values = chart.accesskit_node().value().unwrap_or_default().to_string();
        assert_eq!(values.matches("check ").count(), 3, "one point per check: {values}");
        for v in ["70%", "84%", "93%"] {
            assert!(values.contains(v), "{v} in {values}");
        }
        h.get_by_label("Up 9 since the check before");
    }

    #[test]
    fn a_new_project_says_no_check_yet_and_shows_no_empty_tiles() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Snake", "A snake game", TargetRef::None).unwrap();
        let mut h = side_harness(ws, egui::vec2(1280.0, 820.0));
        h.get_by_label("No check yet");
        assert!(h.query_by_label("Rounds").is_none());
        h.get_by_label("Rounds, files, time and cost show here once the first build starts.");
        checks_tab(&mut h);
        h.get_by_label("No checks yet");
    }

    #[test]
    fn the_stall_warning_shows_only_past_its_threshold_while_it_builds() {
        use craft_anything_ai::rebuild::StandIns;
        let d = tempfile::tempdir().unwrap();
        let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
        let runs = StandIns::new();
        let (dir, r) = (d.path().to_path_buf(), runs.clone());
        let mut h = harness(move || stand_in_app(dir, &r));
        h.run_steps(2);
        h.state_mut().open_workspace(a.clone());
        h.state_mut().follow_up(Some("Add tags".into()));
        assert!(wait_for_user(&mut h, "Add tags"));
        h.run_steps(3);
        let warned = |h: &Harness<'static, CraftApp>| h.query_all_by_label_contains("Nothing heard from the builder").next().is_some();
        assert!(!warned(&h), "a builder heard from a moment ago isn't stuck");
        h.state_mut().stall_after = Duration::ZERO;
        h.run_steps(2);
        let node = h.get_by(|n| said(n).starts_with("Nothing heard from the builder"));
        assert_eq!(node.accesskit_node().live(), egui::accesskit::Live::Polite, "said aloud, away from the keyboard");
        assert!(runs.finish(&a.root));
        assert!(wait(&mut h, |app| !app.busy()));
        h.run_steps(3);
        assert!(!warned(&h), "nothing to warn about once it stopped");
    }

    #[test]
    fn checks_list_rounds_newest_first_the_newest_open_with_what_each_says_changed() {
        let (_d, ws) = project(true, false, false);
        let mut h = side_harness(ws, egui::vec2(1280.0, 1000.0));
        checks_tab(&mut h);
        let rounds: Vec<(String, Option<bool>, f32)> = h
            .query_all_by_role(Role::Button)
            .filter_map(|n| {
                n.accesskit_node().label().filter(|l| l.starts_with("Round ")).map(|l| (l, n.accesskit_node().data().is_expanded(), n.rect().top()))
            })
            .collect();
        let mut by_place = rounds.clone();
        by_place.sort_by(|a, b| a.2.total_cmp(&b.2));
        let names: Vec<&str> = by_place.iter().map(|r| r.0.split(',').next().unwrap_or_default()).collect();
        assert_eq!(names, ["Round 3", "Round 2", "Round 1"], "newest first");
        assert_eq!(by_place.iter().map(|r| r.1).collect::<Vec<_>>(), [Some(true), Some(false), Some(false)], "only the newest is open");
        // The newest: its list claims a change no file backs, said plainly.
        h.get_by_label("Unverified: the builder lists changes, but no file changed in this round.");
        // An item no file backs is unconfirmed, not failed: it isn't said (or marked) the way a
        // requirement that isn't met is.
        let unconfirmed = said(&named(&h, "Made the footer darker. (Not confirmed by the files that changed)").accesskit_node());
        let unmet = said(&h.get_by(|n| n.role() != Role::TextRun && said(n).starts_with("/about doesn't scroll sideways")).accesskit_node());
        assert!(unconfirmed.contains("Not confirmed"), "{unconfirmed}");
        assert!(unmet.contains("Not met") && !unmet.contains("Not confirmed") && !unconfirmed.contains("Not met"), "{unmet} / {unconfirmed}");
        // The one that stopped says why; the first counts the files its list doesn't name.
        for round in ["Round 2", "Round 1"] {
            h.get_by(|n| n.role() == Role::Button && said(n).starts_with(round)).click();
            h.run_steps(3);
        }
        h.get_by_label("Stopped with a problem: npm couldn't install react.");
        h.get_by_label("2 other files changed that no item names.");
        named(&h, "The menu opens on a tap. (Its files changed)");
        h.get_by_label("4 files, 120 lines added, 8 removed");
        // Requirements: counted, the unmet one listed.
        h.get_by_label("1 not met");
        named(&h, "/about doesn't scroll sideways at 390 px: it's 412 px wide (Not met)");
    }

    #[test]
    fn a_round_says_which_pictures_are_missing_instead_of_showing_a_blank() {
        for (pictures, original, said) in [
            (false, false, "The pictures from this check aren't kept."),
            (true, false, "No picture of the original was found for this check, so there's nothing to compare."),
        ] {
            let (_d, ws) = project(true, pictures, original);
            let mut h = side_harness(ws, egui::vec2(1280.0, 1000.0));
            checks_tab(&mut h);
            assert!(wait(&mut h, |a| a.jobs.running().next().is_none()));
            h.run_steps(3);
            h.get_by_label(said);
            assert!(h.query_by_role(Role::Slider).is_none(), "nothing to swipe between");
        }
    }

    #[test]
    fn the_swipe_divider_moves_by_keyboard_and_says_its_value() {
        let (_d, ws) = project(true, true, true);
        let mut h = side_harness(ws, egui::vec2(1280.0, 1000.0));
        checks_tab(&mut h);
        let name = "Swipe between the original and your version";
        assert!(wait(&mut h, |a| a.jobs.running().next().is_none()));
        h.run_steps(3);
        let value = |h: &Harness<'static, CraftApp>| h.get_by_role_and_label(Role::Slider, name).accesskit_node().numeric_value();
        let start = value(&h).expect("the divider says where it is");
        h.get_by_role_and_label(Role::Slider, name).focus();
        h.run_steps(2);
        h.key_press(egui::Key::ArrowRight);
        h.run_steps(2);
        let right = value(&h).unwrap_or_default();
        assert!(right > start, "Right shows more of the original: {start} then {right}");
        assert!(h.get_by_role_and_label(Role::Slider, name).is_focused(), "the arrows didn't move the keyboard away");
        h.key_press(egui::Key::ArrowLeft);
        h.key_press(egui::Key::ArrowLeft);
        h.run_steps(2);
        assert!(value(&h).unwrap_or_default() < start, "Left shows more of your version");
        h.key_press(egui::Key::End);
        h.run_steps(2);
        assert!(value(&h).unwrap_or_default() > right, "End: all of the original");
    }

    #[test]
    fn an_older_project_with_checks_but_no_rounds_shows_its_checks_and_says_the_rest_comes_later() {
        let (_d, ws) = project(false, false, false);
        let mut h = side_harness(ws, egui::vec2(1280.0, 1000.0));
        h.get_by_label("Rounds");
        h.get_by_label("3");
        checks_tab(&mut h);
        h.get_by_label("What changed in each round is recorded from the next build.");
        let mut rounds: Vec<(f32, String)> =
            h.query_all_by_role(Role::Button).map(|n| (n.rect().top(), said(&n.accesskit_node()))).filter(|(_, l)| l.starts_with("Round ")).collect();
        rounds.sort_by(|a, b| a.0.total_cmp(&b.0));
        assert!(rounds.first().is_some_and(|r| r.1.starts_with("Round 3")), "{rounds:?}");
        assert!(h.query_by_label("The builder gave no list of what it changed.").is_none(), "nothing is said about lists that were never recorded");
    }

    #[test]
    fn the_side_panel_fits_at_its_narrowest_over_the_feed_and_at_200_percent() {
        use craft_anything_engine::workspace::ProjectUsage;
        use craft_anything_ui_egui::panes::{self, Pane};
        let (mut bars, mut tokens_checked) = (0, 0);
        for (size, zoom, width) in [
            ((1280.0, 820.0), 1.0, 260.0),
            ((1280.0, 820.0), 1.0, 300.0),
            ((760.0, 520.0), 1.0, 260.0),
            ((1280.0, 820.0), 2.0, 260.0),
            ((1280.0, 820.0), 1.0, 520.0),
        ] {
            let (_d, ws) = project(true, false, false);
            // Tokens to show: their number is the panel's rightmost text.
            ProjectUsage::update(&ws.root, |u| {
                u.work_ms = 725_000;
                u.add_turn(1_180_000, 42_000, Some(3.21), true);
            })
            .unwrap();
            let mut h = side_harness(ws, egui::vec2(size.0, size.1));
            h.state_mut().state.side_width = width;
            h.ctx.set_zoom_factor(zoom);
            h.run_steps(SETTLE);
            if h.state().state.panes.narrow(Pane::Side) {
                panes::set_open(h.state_mut(), Pane::Side, true);
                h.run_steps(SETTLE);
            }
            let case = format!("{size:?} at {zoom}x, panel {width}");
            // The tab row spans the panel's content: everything else stays inside it.
            let panel = h.get_by_role(Role::TabList).rect();
            assert!(panel.right() <= h.ctx.content_rect().right() + 0.5, "the panel is cut off, {case}");
            let rect = |label: &str| named(&h, label).rect();
            for label in ["Rounds", "Files changed", "Time spent", "AI cost (estimate)", "Likeness: 93%"] {
                let r = rect(label);
                assert!(r.left() >= panel.left() - 0.5 && r.right() <= panel.right() + 0.5, "{label} at {r:?} is cut off by {panel:?}, {case}");
            }
            let tab = |label: &str| h.get_by_role_and_label(Role::Tab, label).rect();
            assert!(tab("Overview").right() <= tab("Checks").left() + 0.5, "the tabs side by side, apart, {case}");
            let (rounds, files, time) = (rect("Rounds"), rect("Files changed"), rect("Time spent"));
            assert!(rounds.right() <= files.left() && rounds.bottom() <= time.top(), "the tiles are two by two without overlapping, {case}");
            // The panel's own scroll bar (the one just right of its content) runs clear of it: the
            // content's right edge, which the right-hand tiles' borders reach, and the token count.
            let bar =
                h.query_all_by_role(Role::ScrollBar).map(|n| n.rect()).filter(|r| r.left() > panel.center().x).min_by(|a, b| a.left().total_cmp(&b.left()));
            if let Some(bar) = bar {
                bars += 1;
                assert!(panel.right() < bar.left(), "the content at {panel:?} runs under the scroll bar at {bar:?}, {case}");
                // Scrolled out of sight in a short window, it isn't drawn there at all.
                if let Some(tokens) = h.query_by(|n| n.role() == Role::Label && n.value().as_deref() == Some("1.2M")).map(|n| n.rect()) {
                    tokens_checked += 1;
                    assert!(tokens.right() < bar.left(), "the token count at {tokens:?} runs under the scroll bar at {bar:?}, {case}");
                }
            }
        }
        assert!(bars > 0 && tokens_checked > 0, "at its narrowest the panel scrolls, so its bar was checked");
    }
}

/// The builder's change list ends its reply; it is the round's record, never words in the feed,
/// half written while the reply streams or once the reply is saved.
#[test]
fn the_builders_change_list_never_shows_in_the_feed_while_it_streams_or_once_saved() {
    use craft_anything_ai::AgentEvent;
    use craft_anything_ai::rebuild::{RunEvent, StandIns};
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use craft_anything_ui_egui::state::FeedItem;
    let d = tempfile::tempdir().unwrap();
    let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
    let runs = StandIns::new();
    let (dir, r) = (d.path().to_path_buf(), runs.clone());
    let mut h = harness(move || stand_in_app(dir, &r));
    h.run_steps(2);
    h.state_mut().open_workspace(a.clone());
    h.state_mut().follow_up(Some("Make the header blue".into()));
    assert!(wait_for_user(&mut h, "Make the header blue"));
    let say = |h: &mut Harness<'static, CraftApp>, text: &str| {
        assert!(runs.send(&a.root, RunEvent::Agent(AgentEvent::TextDelta { text: text.into() })));
        h.run_steps(3);
    };
    let leaked = |h: &Harness<'static, CraftApp>| {
        h.query_all_by_label_contains("[chan").next().is_some() || h.query_all_by_label_contains("Made the header blue.").next().is_some()
    };
    say(&mut h, "I made the header blue.\n\n[chan");
    h.get_by_label_contains("I made the header blue.");
    assert!(!leaked(&h), "half of the opening line");
    say(&mut h, "ges]\n- Made the header blue. | files: src/header.css\n");
    assert!(!leaked(&h), "the list, before it closes");
    say(&mut h, "[/changes]\n");
    assert!(!leaked(&h), "the whole list");
    // Then the next requests it proposes: hidden the same way, half written or whole.
    let next_leaked = |h: &Harness<'static, CraftApp>| ["[ne", "Add a footer"].iter().any(|words| h.query_all_by_label_contains(words).next().is_some());
    say(&mut h, "\n[ne");
    assert!(!leaked(&h) && !next_leaked(&h), "half of the next requests' opening line");
    say(&mut h, "xt]\n- Add a footer\n");
    assert!(!next_leaked(&h), "the next requests, before they close");
    say(&mut h, "[/next]\n");
    assert!(!next_leaked(&h), "the whole block of next requests");
    assert!(runs.finish(&a.root));
    assert!(wait(&mut h, |app| !app.busy()));
    h.run_steps(3);
    assert!(!leaked(&h), "after the run");
    let words =
        |items: &[FeedItem]| items.iter().filter_map(|i| if let FeedItem::Agent { text, .. } = i { Some(text.clone()) } else { None }).collect::<Vec<_>>();
    assert_eq!(words(h.state().state.feed.as_slice()), ["I made the header blue."]);
    let saved = craft_anything_engine::feed::load(&Workspace::open(&a.root).unwrap());
    assert_eq!(words(saved.as_slice()), ["I made the header blue."], "the saved conversation keeps the words, not the list");
}

// ---- R2.14: the keyboard ---------------------------------------------------------------------

mod keyboard {
    use super::*;
    use craft_anything_ui_egui::commands::{self, COMMANDS};
    use craft_anything_ui_egui::palette::AppCommand;
    use egui::accesskit::{Live, Role};
    use egui::{Event, Key, Modifiers};

    fn key(key: Key, pressed: bool, modifiers: Modifiers) -> Event {
        Event::Key { key, physical_key: None, pressed, repeat: false, modifiers }
    }

    /// Holds the palette's modifier, presses its key and then `second` (each followed by the text
    /// it would type), each event a frame; with `release`, lets the modifier go at the end.
    fn chord(h: &mut Harness<'static, CraftApp>, second: Option<Key>, release: bool) {
        let m = Modifiers::COMMAND;
        h.event(Event::ModifiersChanged(m));
        h.event(key(Key::K, true, m));
        h.event(Event::Text("k".into()));
        h.event(key(Key::K, false, m));
        if let Some(second) = second {
            h.event(key(second, true, m));
            h.event(Event::Text(second.name().to_lowercase()));
            h.event(key(second, false, m));
        }
        if release {
            h.event(Event::ModifiersChanged(Modifiers::NONE));
        }
        h.step();
        h.run_steps(SETTLE);
    }

    /// What the app said last through a polite live region.
    fn said(h: &Harness<'static, CraftApp>) -> Vec<String> {
        h.query_all_by(|n| n.live() == Live::Polite).filter_map(|n| n.accesskit_node().label().or_else(|| n.accesskit_node().value())).collect()
    }

    fn focused(h: &Harness<'static, CraftApp>) -> Option<String> {
        h.query_all_by(|n| n.is_focused()).find_map(|n| n.accesskit_node().label())
    }

    fn keys_of(h: &Harness<'static, CraftApp>, c: AppCommand) -> String {
        commands::keys(&h.ctx, c).unwrap_or_default()
    }

    /// The palette's row gives the keys the dispatcher runs: pressing them does what the row does.
    #[test]
    fn the_palette_shows_the_keys_that_run_each_command() {
        let mut h = pane_harness(egui::vec2(1280.0, 820.0));
        h.key_press_modifiers(Modifiers::COMMAND, Key::K);
        h.run_steps(2);
        h.state_mut().state.palette.query = "Fold the side panel".into();
        h.run_steps(2);
        // The palette's row (selected), not the pane's own tab.
        let shown = h
            .query_all_by_role_and_label(Role::Button, "Fold the side panel")
            .find(|n| n.accesskit_node().toggled() == Some(egui::accesskit::Toggled::True))
            .and_then(|n| n.accesskit_node().data().keyboard_shortcut().map(str::to_string));
        let (k, p) = (
            h.ctx.format_shortcut(&egui::KeyboardShortcut::new(Modifiers::COMMAND, Key::K)),
            h.ctx.format_shortcut(&egui::KeyboardShortcut::new(Modifiers::COMMAND, Key::P)),
        );
        assert_eq!(shown, Some(format!("{k}, {p}")), "the row gives the keys");
        h.key_press(Key::Escape);
        h.run_steps(2);
        assert!(!h.state().state.side_folded);
        chord(&mut h, Some(Key::P), true);
        assert!(h.state().state.side_folded, "and those keys fold it");
        assert!(!h.state().state.palette.open, "the palette the first key opened closed again");
    }

    /// With the modifier held, the second key runs its command, types nothing into the prompt box
    /// that has the keyboard, and gives the keyboard back to it.
    #[test]
    fn a_two_step_shortcut_runs_with_the_modifier_held_and_types_nothing() {
        let mut h = pane_harness(egui::vec2(1280.0, 820.0));
        h.get_by_label("Ask for a change").focus();
        h.run_steps(2);
        h.get_by_label("Ask for a change").type_text("hi");
        h.run_steps(2);
        chord(&mut h, Some(Key::B), false);
        assert!(h.state().state.sidebar_folded, "Ctrl+K, Ctrl+B folds the sidebar");
        assert_eq!(h.state().state.project_input, "hi", "neither key typed");
        assert!(h.get_by_label("Ask for a change").is_focused(), "the keyboard is back in the prompt box, not {:?}", focused(&h));
        // Still holding the modifier, again: it shows the sidebar.
        h.event(key(Key::K, true, Modifiers::COMMAND));
        h.event(key(Key::B, true, Modifiers::COMMAND));
        h.event(Event::ModifiersChanged(Modifiers::NONE));
        h.step();
        h.run_steps(SETTLE);
        assert!(!h.state().state.sidebar_folded);
        assert_eq!(h.state().state.project_input, "hi");
    }

    /// While the second key is waited for, a hint says so (and screen readers hear it); Esc, an
    /// unknown key or the wait running out cancels it, typing nothing.
    #[test]
    fn a_waiting_shortcut_says_so_and_cancels_on_esc_an_unknown_key_or_the_wait() {
        let mut h = pane_harness(egui::vec2(1280.0, 820.0));
        let waiting = |h: &Harness<'static, CraftApp>| h.query_by_label("Waiting for a second key…").is_some();
        let palette = |h: &Harness<'static, CraftApp>| h.ctx.memory(|m| m.area_rect(egui::Id::unique("palette"))).expect("the palette is shown");
        // The palette's own rows: its buttons that say whether they're the one selected.
        let rows = |h: &Harness<'static, CraftApp>| {
            let inside = palette(h);
            h.query_all_by_role(Role::Button)
                .filter(|n| n.accesskit_node().toggled().is_some() && inside.contains_rect(n.rect()))
                .map(|n| n.rect())
                .collect::<Vec<_>>()
        };
        chord(&mut h, None, false);
        assert!(h.state().state.palette.open && waiting(&h), "the palette is open and the hint is shown");
        assert!(said(&h).iter().any(|s| s.contains("Waiting for a second key")), "{:?}", said(&h));
        let hint = h.get_by_label("Waiting for a second key…").rect();
        assert!(palette(&h).contains_rect(hint), "the hint is in the palette: {hint:?} in {:?}", palette(&h));
        assert!(rows(&h).iter().all(|r| !r.intersects(hint)), "no row of the palette under the hint");
        assert!(!hint.intersects(h.get_by_label("Ask for a change").rect()), "the hint is clear of the prompt box");
        // Esc: cancelled; the palette stays with its list back, its query empty.
        h.event(key(Key::Escape, true, Modifiers::COMMAND));
        h.step();
        h.run_steps(2);
        assert!(!waiting(&h) && h.state().state.palette.open && h.state().state.palette.query.is_empty());
        assert!(!rows(&h).is_empty(), "the palette's list is back");
        assert!(said(&h).iter().any(|s| s == "Shortcut cancelled."));
        // The palette's key again, held: the palette closes as before, and the wait shows in a box
        // of its own, clear of the prompt box.
        chord(&mut h, None, false);
        assert!(!h.state().state.palette.open && waiting(&h));
        let hint = h.get_by_label("Waiting for a second key…").rect();
        assert!(!hint.intersects(h.get_by_label("Ask for a change").rect()), "the box is clear of the prompt box");
        h.event(key(Key::Escape, true, Modifiers::COMMAND));
        h.event(Event::ModifiersChanged(Modifiers::NONE));
        h.step();
        h.run_steps(2);
        assert!(!h.state().state.palette.open && !waiting(&h));
        // An unknown second key cancels too, and types nothing anywhere.
        chord(&mut h, Some(Key::Q), true);
        assert!(!waiting(&h) && h.state().state.palette.query.is_empty() && h.state().state.project_input.is_empty());
        h.key_press(Key::Escape);
        h.run_steps(2);
        // Held with nothing after it, it gives up once the wait is over (frames of the harness's clock).
        chord(&mut h, None, false);
        assert!(waiting(&h));
        let frames = (craft_anything_ui_egui::keys::CHORD_WAIT / 0.05).ceil() as usize + 2;
        h.run_steps(frames);
        assert!(!waiting(&h), "the wait ran out");
        assert!(h.state().state.palette.open, "the palette it opened stays");
    }

    /// Pressed and let go, the palette's key opens the palette as it always has, and typing goes
    /// into its search.
    #[test]
    fn letting_go_of_the_modifier_leaves_the_palette_open_to_type_in() {
        let mut h = pane_harness(egui::vec2(1280.0, 820.0));
        chord(&mut h, None, true);
        assert!(h.state().state.palette.open && h.query_by_label("Waiting for a second key…").is_none());
        h.event(key(Key::B, true, Modifiers::NONE));
        h.event(Event::Text("b".into()));
        h.step();
        h.run_steps(2);
        assert_eq!(h.state().state.palette.query, "b", "the key types into the palette");
        assert!(!h.state().state.sidebar_folded);
    }

    /// F6 moves the keyboard through the page's parts in order and round, Shift+F6 back, skipping
    /// a folded pane; each part is said as it's reached.
    #[test]
    fn f6_moves_the_keyboard_between_the_panes_in_order_skipping_folded_ones() {
        let mut h = pane_harness(egui::vec2(1280.0, 820.0));
        let f6 = |h: &mut Harness<'static, CraftApp>, back: bool| {
            if back {
                h.key_press_modifiers(Modifiers::SHIFT, Key::F6);
            } else {
                h.key_press(Key::F6);
            }
            h.run_steps(4);
            let said = said(h);
            let part =
                ["Sidebar", "Conversation", "Needs you", "Prompt box", "Side panel"].into_iter().find(|p| said.iter().any(|s| s == p)).unwrap_or_default();
            (part.to_string(), focused(h))
        };
        let mut seen = Vec::new();
        for _ in 0..6 {
            let (part, focus) = f6(&mut h, false);
            assert!(focus.is_some(), "the keyboard is on something in {part}");
            seen.push(part);
        }
        assert_eq!(seen, ["Sidebar", "Conversation", "Needs you", "Prompt box", "Side panel", "Sidebar"]);
        assert_eq!(f6(&mut h, true).0, "Side panel", "Shift+F6 goes back round");
        assert_eq!(f6(&mut h, true).0, "Prompt box");
        assert!(h.get_by_label("Ask for a change").is_focused(), "the real keyboard focus moved");
        h.state_mut().state.side_folded = true;
        h.run_steps(SETTLE);
        assert_eq!(f6(&mut h, false).0, "Sidebar", "the folded side panel is passed by");
    }

    /// Typing with nothing focused on a project's page goes into the prompt box, once; not over the
    /// palette, a dialog or the find bar.
    #[test]
    fn typing_with_nothing_focused_goes_to_the_prompt_box() {
        let mut h = pane_harness(egui::vec2(1280.0, 820.0));
        let unfocus = |h: &mut Harness<'static, CraftApp>| {
            h.ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
            h.run_steps(2);
        };
        unfocus(&mut h);
        h.event(Event::Text("h".into()));
        h.step();
        h.run_steps(2);
        assert_eq!(h.state().state.project_input, "h", "the first letter lands, once");
        assert!(h.get_by_label("Ask for a change").is_focused());
        h.event(Event::Text("i".into()));
        h.step();
        assert_eq!(h.state().state.project_input, "hi");
        // With Ctrl held it's not typing.
        unfocus(&mut h);
        h.event_modifiers(Event::Text("x".into()), Modifiers::COMMAND);
        h.step();
        h.run_steps(2);
        assert_eq!(h.state().state.project_input, "hi");
        // Over a dialog, the find bar or the palette, the prompt box doesn't take it.
        h.state_mut().state.modal = Some(craft_anything_ui_egui::state::Modal::Shortcuts);
        h.run_steps(2);
        unfocus(&mut h);
        h.event(Event::Text("x".into()));
        h.step();
        h.run_steps(2);
        assert_eq!(h.state().state.project_input, "hi", "not over a dialog");
        h.state_mut().state.modal = None;
        h.key_press_modifiers(Modifiers::COMMAND, Key::F);
        h.run_steps(2);
        unfocus(&mut h);
        h.event(Event::Text("x".into()));
        h.step();
        h.run_steps(2);
        assert_eq!(h.state().state.project_input, "hi", "not with the find bar open");
        h.key_press(Key::Escape);
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::COMMAND, Key::K);
        h.run_steps(2);
        unfocus(&mut h);
        h.event(Event::Text("x".into()));
        h.step();
        h.run_steps(2);
        assert_eq!(h.state().state.project_input, "hi", "not with the palette open");
    }

    /// The find bar finds words in a folded run of steps, opens it to show them, moves between the
    /// matches and says where it is; Esc gives the keyboard back.
    #[test]
    fn find_in_the_conversation_finds_folded_work_and_moves_between_matches() {
        let mut h = pane_harness(egui::vec2(1280.0, 820.0));
        let step = "Photographing the page and reading its layout…";
        assert!(h.query_by_label(step).is_none(), "the steps start folded");
        h.get_by_label("Ask for a change").focus();
        h.run_steps(2);
        h.key_press_modifiers(Modifiers::COMMAND, Key::F);
        h.run_steps(2);
        let field = |h: &Harness<'static, CraftApp>| h.get_by_role_and_label(Role::TextInput, "Find in the conversation").is_focused();
        assert!(field(&h), "the field has the keyboard");
        h.get_by_role_and_label(Role::TextInput, "Find in the conversation").type_text("LAYOUT");
        h.run_steps(SETTLE * 2);
        let n = craft_anything_ui_egui::find::hits(&h.state().state.feed, "layout", false).len();
        assert!(n >= 2, "the demo's words have more than one match: {n}");
        let count = |h: &Harness<'static, CraftApp>, at: usize| {
            let words = format!("{at} of {n}");
            h.get_by_label(&words).accesskit_node().live() == Live::Polite
        };
        assert!(count(&h, 1), "the count is said");
        let feed = h.get_by_label("Conversation").rect();
        let row = h.get_by_label(step).rect();
        assert!(feed.contains_rect(row), "the folded step is open and in view: {row:?} in {feed:?}");
        h.key_press(Key::Enter);
        h.run_steps(SETTLE);
        assert!(count(&h, 2) && field(&h), "Enter goes to the next match; the field keeps the keyboard");
        h.key_press_modifiers(Modifiers::SHIFT, Key::Enter);
        h.run_steps(SETTLE);
        assert!(count(&h, 1), "Shift+Enter to the one before");
        h.key_press(Key::Escape);
        h.run_steps(3);
        assert!(h.query_by_role_and_label(Role::TextInput, "Find in the conversation").is_none(), "Esc closes it");
        assert!(h.get_by_label("Ask for a change").is_focused(), "and the keyboard goes back where it was");
        assert_eq!(h.state().state.screen, Screen::Project);
    }

    /// Ctrl+Enter sends from the prompt box as Enter does.
    #[test]
    fn ctrl_enter_sends_as_enter_does() {
        let mut h = pane_harness(egui::vec2(1280.0, 820.0));
        let before = h.state().state.feed.len();
        h.get_by_label("Ask for a change").focus();
        h.run_steps(2);
        h.get_by_label("Ask for a change").type_text("Make it blue");
        h.run_steps(2);
        assert_eq!(h.state().state.project_input, "Make it blue");
        h.key_press_modifiers(Modifiers::COMMAND, Key::Enter);
        h.run_steps(3);
        assert!(h.state().state.project_input.is_empty(), "sent: {:?}", h.state().state.project_input);
        assert!(h.state().state.feed.len() > before || h.state().busy(), "the message went");
    }

    /// The shortcuts list has every command, with its keys.
    #[test]
    fn the_keyboard_shortcuts_list_shows_every_command_and_its_keys() {
        let mut h = pane_harness(egui::vec2(1280.0, 820.0));
        chord(&mut h, Some(Key::S), true);
        assert_eq!(h.state().state.modal, Some(craft_anything_ui_egui::state::Modal::Shortcuts));
        for c in COMMANDS {
            assert!(h.query_all_by_label(c.label).next().is_some(), "{} is listed", c.label);
            if !c.keys.is_empty() {
                let keys = c.keys[0].format(&h.ctx);
                assert!(h.query_all_by_label(&keys).next().is_some(), "{}'s keys {keys} are listed", c.label);
            }
        }
    }

    /// A pane's tab and the side panel's tabs give their keys in their tooltips.
    #[test]
    fn tooltips_give_the_keys() {
        let mut h = pane_harness(egui::vec2(1280.0, 820.0));
        for (role, name, command) in [(Role::Button, "Fold the side panel", AppCommand::FoldSidePanel), (Role::Tab, "Checks", AppCommand::SideChecks)] {
            let keys = keys_of(&h, command);
            let control = h.get_by_role_and_label(role, name);
            assert_eq!(control.accesskit_node().data().keyboard_shortcut(), Some(keys.as_str()), "{name}");
            let control = control.rect();
            h.hover_at(control.center());
            h.run_steps(SETTLE * 3);
            // Its name and, beside it, its keys.
            let label = |words: &str| h.query_all_by(|n| n.role() == Role::Label && n.value().as_deref() == Some(words)).map(|n| n.rect()).next();
            let (title, caps) = (label(name), label(&keys));
            let (Some(title), Some(caps)) = (title, caps) else { panic!("{name}'s tooltip shows its name and {keys}: {title:?}, {caps:?}") };
            assert!(caps.left() > title.right() && caps.y_range().intersects(title.y_range()), "{keys} at {caps:?} is beside {name} at {title:?}");
        }
    }
}

// ---- R2.14: suggested next requests -----------------------------------------------------------

mod try_next {
    use super::*;
    use craft_anything_engine::CancelToken;
    use craft_anything_engine::workspace::Workspace;
    use craft_anything_engine::workspace::rounds::{self, OpenRound, RoundEnd};
    use egui::accesskit::Role;

    /// The request for the requirement the side panel's project leaves unmet, worded as the app words it.
    const FIX: &str = "Make this true: /about doesn't scroll sideways at 390 px (now: it's 412 px wide)";
    const DARK: &str = "Add a dark theme";
    const FORM: &str = "Add a contact form";

    /// The side panel's project, its last check with one requirement unmet, and one more round in
    /// which the builder proposed `next`.
    fn project(next: &[&str]) -> (tempfile::TempDir, Workspace) {
        let (d, ws) = super::side_tabs::project(true, false, false);
        new_round(&ws, next);
        (d, ws)
    }

    fn new_round(ws: &Workspace, next: &[&str]) {
        let mut r = OpenRound::check_only().finish(ws, RoundEnd::Checked, None, &CancelToken::default());
        r.next = next.iter().map(|s| s.to_string()).collect();
        rounds::record(&ws.root, r).unwrap();
    }

    fn harness_for(ws: &Workspace, size: egui::Vec2) -> Harness<'static, CraftApp> {
        let mut h = super::side_tabs::side_harness(ws.clone(), size);
        h.run_steps(SETTLE);
        h
    }

    fn chip(h: &Harness<'static, CraftApp>, name: &str) -> Option<egui::Rect> {
        h.query_by_role_and_label(Role::Button, name).map(|n| n.rect())
    }

    fn region(h: &Harness<'static, CraftApp>) -> egui::Rect {
        h.get_by_role_and_label(Role::Group, "Needs you").rect()
    }

    /// After a finished build they sit in "Needs you", a fix for the unmet requirement first, each
    /// a target of at least 24 points; pressing one writes it into the prompt box and gives the box
    /// the keyboard, and sends nothing.
    #[test]
    fn a_suggestion_fills_the_prompt_box_and_takes_the_keyboard_there_without_sending() {
        let (_d, ws) = project(&[DARK, FORM]);
        let mut h = harness_for(&ws, egui::vec2(1280.0, 820.0));
        h.get_by_label("Try next");
        let region = region(&h);
        let (fix, dark) = (chip(&h, FIX).unwrap(), chip(&h, DARK).unwrap());
        for r in [fix, dark] {
            assert!(region.contains_rect(r), "{r:?} is in Needs you {region:?}");
            assert!(r.width() >= 24.0 && r.height() >= 24.0, "{r:?} is a target of 24 points");
        }
        assert!(fix.left() < dark.left() || fix.top() < dark.top(), "the unmet requirement before the builder's proposal");
        let items = h.state().state.feed.len();
        h.get_by_role_and_label(Role::Button, DARK).click();
        h.run_steps(SETTLE);
        assert_eq!(h.state().state.project_input, DARK, "written into the prompt box");
        assert!(h.get_by_label("Ask for a change").is_focused(), "the keyboard is there, to change it and send");
        assert_eq!(h.state().state.feed.len(), items, "nothing was sent");
        assert!(!h.state().busy(), "no build started");
        assert!(chip(&h, FIX).is_none(), "with words in the box, they stand aside");
    }

    /// Typing in the box puts them away until a newer round, even once the box is empty again;
    /// so does sending.
    #[test]
    fn typing_or_sending_puts_them_away_until_a_newer_round() {
        let (_d, ws) = project(&[DARK]);
        let mut h = harness_for(&ws, egui::vec2(1280.0, 820.0));
        assert!(chip(&h, DARK).is_some());
        h.get_by_label("Ask for a change").type_text("M");
        h.run_steps(SETTLE);
        h.state_mut().state.project_input.clear();
        h.run_steps(SETTLE);
        assert!(chip(&h, DARK).is_none(), "typed over: put away for this round");
        // A newer round brings them back.
        new_round(&ws, &[FORM]);
        h.state_mut().rounds.remove(&ws.root);
        h.run_steps(SETTLE);
        assert!(chip(&h, FORM).is_some(), "the newer round's");
        // A question about the build is sent without building; sending it puts them away too.
        h.state_mut().state.just_ask = true;
        h.state_mut().state.project_input = "Where are the files?".into();
        h.run_steps(2);
        h.get_by_label("Ask for a change").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(SETTLE);
        h.state_mut().state.just_ask = false;
        h.state_mut().state.project_input.clear();
        h.run_steps(SETTLE);
        assert!(chip(&h, FORM).is_none(), "sent something: put away");
    }

    /// The close button puts them away, for this project, until a newer round.
    #[test]
    fn the_close_button_puts_them_away_until_a_newer_round() {
        let (_d, ws) = project(&[DARK]);
        let mut h = harness_for(&ws, egui::vec2(1280.0, 820.0));
        h.get_by_role_and_label(Role::Button, "Hide these suggestions").click();
        h.run_steps(SETTLE);
        assert!(chip(&h, DARK).is_none() && chip(&h, FIX).is_none());
        assert!(h.state().state.try_next_put_away.contains_key(&ws.root), "kept with the app's own state, per project");
        new_round(&ws, &[FORM]);
        h.state_mut().rounds.remove(&ws.root);
        h.run_steps(SETTLE);
        assert!(chip(&h, FORM).is_some());
    }

    /// A question or approval waiting on the person comes first: the suggestions stay hidden while
    /// one waits, and while a build runs.
    #[test]
    fn they_wait_while_something_needs_the_person_or_a_build_runs() {
        use craft_anything_ai::rebuild::{RunOptions, RunSet, StandIns};
        let (_d, ws) = project(&[DARK]);
        let mut h = harness_for(&ws, egui::vec2(1280.0, 820.0));
        assert!(chip(&h, DARK).is_some());
        let question = craft_anything_engine::inbox::Request {
            id: "q1".into(),
            kind: craft_anything_engine::inbox::RequestKind::Question,
            title: "Which colour should the header be?".into(),
            detail: String::new(),
            choices: vec!["Blue".into(), "Green".into()],
            allow_text: false,
            action: None,
            created_ms: 0,
        };
        h.state_mut().state.feed.push(craft_anything_ui_egui::state::FeedItem::Ask { request: question, answer: None, submission: None });
        h.run_steps(SETTLE);
        assert!(h.query_all_by_label("Blue").count() >= 1, "the question waits in Needs you");
        assert!(chip(&h, DARK).is_none() && h.query_by_label("Try next").is_none(), "hidden while it waits");
        h.state_mut().state.feed.pop();
        h.run_steps(SETTLE);
        assert!(chip(&h, DARK).is_some(), "back once nothing waits");
        let runs = StandIns::new();
        h.state_mut().runs = RunSet::new(1).with_starter(runs.starter());
        let hub = h.state().hub.clone();
        h.state_mut().runs.start(&hub, ws.clone(), RunOptions::default()).unwrap();
        h.run_steps(SETTLE);
        assert!(chip(&h, DARK).is_none(), "hidden while a build runs");
    }

    /// "Go to what needs you" (F6 lands there too) puts the keyboard on the first suggestion; Tab
    /// goes on to the next in the order they are shown.
    #[test]
    fn the_keyboard_reaches_them_in_the_order_they_are_shown() {
        let (_d, ws) = project(&[DARK]);
        let mut h = harness_for(&ws, egui::vec2(1280.0, 820.0));
        h.state_mut().state.focus_needs_you = true;
        h.run_steps(SETTLE);
        let focused = |h: &Harness<'static, CraftApp>| h.query_all_by(|n| n.is_focused()).find_map(|n| n.accesskit_node().label());
        assert_eq!(focused(&h).as_deref(), Some(FIX), "the first one");
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert_eq!(focused(&h).as_deref(), Some(DARK), "then the next");
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert_eq!(focused(&h).as_deref(), Some("Hide these suggestions"), "then the close button");
    }

    /// In the smallest window and at 200%, a long suggestion is cut inside "Needs you", which keeps
    /// to its share of the pane, and Send stays in the window under it.
    #[test]
    fn a_long_suggestion_fits_the_smallest_window_and_200_percent() {
        let long = "Make every page of the site load faster on slow phone connections and keep its pictures sharp";
        for (size, zoom) in [((760.0, 520.0), 1.0), ((760.0, 520.0), 2.0), ((1280.0, 820.0), 2.0)] {
            let (_d, ws) = project(&[long, DARK]);
            let mut h = harness_for(&ws, egui::vec2(size.0, size.1));
            h.ctx.set_zoom_factor(zoom);
            h.run_steps(SETTLE);
            let case = format!("{size:?} at {zoom}x");
            let window = h.ctx.content_rect();
            let region = region(&h);
            assert!(region.height() <= needs_you_share() * window.height() + 0.5, "Needs you {region:?} is past its share, {case}");
            let send = h.get_by_label("Send").rect();
            assert!(window.contains_rect(send), "Send {send:?} is outside {window:?}, {case}");
            assert!(send.top() >= region.bottom() - 0.5, "Send {send:?} is under Needs you {region:?}, {case}");
            let dark = chip(&h, DARK).unwrap_or_else(|| panic!("the short one, {case}"));
            let chip = chip(&h, long).unwrap_or_else(|| panic!("the long one is named in full, {case}"));
            assert!(chip.left() >= region.left() - 0.5 && chip.right() <= region.right() + 0.5, "{chip:?} is wider than Needs you {region:?}, {case}");
            // The close button stays at the end of the first line, whatever the chips do: on the
            // line of "Try next", right of every chip, and as far in from the box's right edge as
            // a wrapped line starts from its left one (the long chip starts a line of its own).
            let close = h.get_by_role_and_label(Role::Button, "Hide these suggestions").rect();
            let label = h.get_by_label("Try next").rect();
            assert!(chip.top() > label.bottom(), "the long chip {chip:?} starts a line of its own under {label:?}, {case}");
            assert!(close.top() <= label.center().y && label.center().y <= close.bottom(), "close {close:?} is on the first line with {label:?}, {case}");
            assert!(close.left() >= chip.right().max(dark.right()) - 0.5, "close {close:?} is right of every chip, {case}");
            // Where the region is too small and scrolls, its scroll bar takes the edge.
            let bar = h.ctx.global_style().spacing.scroll.allocated_width();
            let (inset_left, inset_right) = (chip.left() - region.left(), region.right() - close.right());
            assert!(
                inset_right >= inset_left - 1.0 && inset_right <= inset_left + bar + 1.0,
                "close {close:?} sits at the box's inner right edge: {inset_right} in from the right, a line starts {inset_left} in, {case}"
            );
        }
    }

    /// Requests queued before the app opened wait: nothing starts by itself, "Needs you" says so in
    /// one line, "Queued (2)", that the keyboard reaches first, and the suggestions stand aside.
    /// Opened, each is its first line with Edit and Remove; Edit puts it back only into an empty
    /// box, and takes it off the list.
    #[test]
    fn queued_requests_wait_after_opening_and_are_edited_or_removed_from_the_list() {
        use craft_anything_engine::workspace::follow_ups;
        const SEARCH: &str = "Add a search box\nIt finds pages by their titles.";
        let (_d, ws) = project(&[DARK]);
        follow_ups::add(&ws.root, SEARCH).unwrap();
        follow_ups::add(&ws.root, FORM).unwrap();
        let texts = || follow_ups::list(&ws.root).unwrap().into_iter().map(|f| f.text).collect::<Vec<_>>();
        let mut h = harness_for(&ws, egui::vec2(1280.0, 820.0));
        assert!(!h.state().busy(), "nothing started by itself");
        h.get_by_label("Held: nothing starts by itself after Craft Anything opens.");
        assert!(h.query_by_label("Try next").is_none() && chip(&h, DARK).is_none(), "the person already said what comes next");
        h.state_mut().state.focus_needs_you = true;
        h.run_steps(SETTLE);
        let line = h.get_by(|n| n.role() == Role::DisclosureTriangle && n.label().as_deref() == Some("Queued (2)"));
        assert!(line.is_focused(), "the keyboard goes to the line");
        assert!(region(&h).contains_rect(line.rect()));
        h.key_press(egui::Key::Enter);
        h.run_steps(SETTLE);
        // Named in full, shown cut to its first line.
        let row = h.get_by(|n| n.role() == Role::Label && n.label().as_deref() == Some(SEARCH));
        // Screen readers name plain text by its value, so the whole request must be there too.
        assert_eq!(row.accesskit_node().value().as_deref(), Some(SEARCH));
        assert!(row.children().any(|run| run.accesskit_node().value().as_deref() == Some("Add a search box …")), "shown cut");
        let row = row.rect();
        assert!(row.height() < 2.0 * h.get_by_label(FORM).rect().height(), "the first line only: {row:?}");
        let edit_off = |h: &Harness<'static, CraftApp>| h.get_by_role_and_label(Role::Button, &format!("Edit: {FORM}")).accesskit_node().is_disabled();
        h.state_mut().state.project_input = "Half typed".into();
        h.run_steps(2);
        assert!(edit_off(&h), "Edit waits for an empty box, so nothing in it is lost");
        h.state_mut().state.project_input.clear();
        h.run_steps(2);
        assert!(!edit_off(&h));
        h.get_by_role_and_label(Role::Button, &format!("Edit: {FORM}")).click();
        assert!(wait(&mut h, |_| texts().len() == 1), "taken off the list");
        settle(&mut h);
        h.run_steps(SETTLE);
        assert_eq!(h.state().state.project_input, FORM, "back in the box");
        assert!(h.get_by_label("Ask for a change").is_focused(), "with the keyboard");
        assert_eq!(texts(), [SEARCH], "and off the list");
        // Said through the live region, away from the keyboard.
        let said = |h: &Harness<'static, CraftApp>, words: &str| {
            h.query_by(|n| (n.label().as_deref() == Some(words) || n.value().as_deref() == Some(words)) && n.live() == egui::accesskit::Live::Polite)
                .is_some_and(|n| !n.is_focused())
        };
        assert!(said(&h, "Back in the prompt box, off the queue."), "Edit is announced");
        h.get_by_role_and_label(Role::Button, "Remove: Add a search box").click();
        assert!(wait(&mut h, |_| texts().is_empty()), "taken off the list");
        settle(&mut h);
        h.run_steps(SETTLE);
        assert!(texts().is_empty(), "removed");
        assert!(said(&h, "Removed from the queue."), "Remove is announced");
        assert!(h.query_by_label("Queued (1)").is_none() && h.query_by_label("Queued (0)").is_none(), "the line goes with the last one");
        assert!(!h.state().busy(), "nothing started");
    }

    /// The longest list, open, keeps "Needs you" to its share in the smallest window and at 200%,
    /// each row inside it, and Send in the window under it.
    #[test]
    fn a_full_queue_fits_the_smallest_window_and_200_percent() {
        use craft_anything_engine::workspace::follow_ups;
        let long = "Make every page of the site load faster on slow phone connections and keep its pictures sharp";
        let is_remove = |n: &egui_kittest::Node<'_>| n.accesskit_node().label().is_some_and(|l| l.starts_with("Remove: "));
        for (size, zoom) in [((760.0, 520.0), 1.0), ((760.0, 520.0), 2.0), ((1280.0, 820.0), 2.0)] {
            let (_d, ws) = project(&[DARK]);
            for _ in 0..follow_ups::MAX_FOLLOW_UPS {
                follow_ups::add(&ws.root, long).unwrap();
            }
            let mut h = harness_for(&ws, egui::vec2(size.0, size.1));
            h.ctx.set_zoom_factor(zoom);
            h.run_steps(SETTLE);
            let case = format!("{size:?} at {zoom}x");
            h.get_by(|n| n.role() == Role::DisclosureTriangle && n.label().is_some_and(|l| l.starts_with("Queued ("))).click();
            h.run_steps(SETTLE);
            let window = h.ctx.content_rect();
            let region = region(&h);
            assert!(region.height() <= needs_you_share() * window.height() + 0.5, "Needs you {region:?} is past its share, {case}");
            let send = h.get_by_label("Send").rect();
            assert!(window.contains_rect(send), "Send {send:?} is outside {window:?}, {case}");
            assert!(send.top() >= region.bottom() - 0.5, "Send {send:?} is under Needs you {region:?}, {case}");
            assert_eq!(h.get_all_by_role(Role::Button).filter(is_remove).count(), follow_ups::MAX_FOLLOW_UPS, "every one has its Remove, {case}");
            let first = h.get_all_by_role(Role::Button).find(is_remove).unwrap().rect();
            assert!(first.left() >= region.left() - 0.5 && first.right() <= region.right() + 0.5, "{first:?} is inside Needs you {region:?}, {case}");
            assert!(first.height() >= 24.0 - 0.5, "{first:?} is a target of 24 points, {case}");
            // Its line shows whole, and each button does once the keyboard is on it.
            let line = h.get_by(|n| n.role() == Role::DisclosureTriangle && n.label().is_some_and(|l| l.starts_with("Queued ("))).rect();
            assert!(region.contains_rect(line), "the line {line:?} is whole in {region:?}, {case}");
            for button in ["Send now", "Edit: ", "Remove: "] {
                let find = |h: &Harness<'static, CraftApp>, act: &dyn Fn(egui_kittest::Node<'_>)| {
                    act(h.get_all_by_role(Role::Button).find(|n| n.accesskit_node().label().is_some_and(|l| l.starts_with(button))).expect("the button"));
                };
                find(&h, &|n| n.focus());
                h.run_steps(SETTLE);
                let region = self::region(&h);
                find(&h, &|n| assert!(region.contains_rect(n.rect()), "{button} {:?} is whole in {region:?}, {case}", n.rect()));
            }
        }
    }

    fn needs_you_share() -> f32 {
        craft_anything_ui_egui::needs_you::SHARE
    }
}

/// Make's sample requests (R2.14): the ideas under the prompt box with "Start fresh", greeting
/// someone who has made nothing yet. Pressing one writes its request and moves the keyboard; it
/// starts nothing.
mod samples {
    use super::*;
    use craft_anything_engine::workspace::TargetRef;
    use craft_anything_ui_egui::samples::SAMPLES;
    use egui::accesskit::Role;

    /// Make on Home, "Start fresh", before the project list has been read.
    fn newcomer() -> CraftApp {
        let mut a = demo::app(demo::engine(Mode::Beginner, true));
        a.state.screen = Screen::Home;
        a
    }

    /// Make with the project list read, and empty.
    fn nothing_made() -> CraftApp {
        let mut a = newcomer();
        a.projects_listed = true;
        a
    }

    /// The sample chips on screen, in the order a screen reader finds them, with where each is.
    fn chips(h: &Harness<'static, CraftApp>) -> Vec<(String, egui::Rect)> {
        h.query_all_by_role(Role::Button)
            .filter_map(|n| n.accesskit_node().label().filter(|l| SAMPLES.iter().any(|s| l.starts_with(s.title))).map(|l| (l.to_string(), n.rect())))
            .collect()
    }

    fn chip<'a>(h: &'a Harness<'static, CraftApp>, i: usize) -> egui_kittest::Node<'a> {
        let title = SAMPLES[i].title;
        h.get_by(move |n| n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with(title)))
    }

    fn said(h: &Harness<'static, CraftApp>) -> Option<String> {
        h.query_by(|n| n.live() == egui::accesskit::Live::Polite && n.label().or_else(|| n.value()).is_some_and(|l| l.starts_with("Request written")))
            .and_then(|n| n.accesskit_node().label().map(|l| l.to_string()).or_else(|| n.accesskit_node().value().map(|v| v.to_string())))
    }

    fn start<'a>(h: &'a Harness<'static, CraftApp>) -> egui_kittest::Node<'a> {
        h.get_by_role_and_label(Role::Button, "Start")
    }

    fn prompt_focused(h: &Harness<'static, CraftApp>) -> bool {
        h.query_all_by_label("Say what you want").any(|n| n.is_focused())
    }

    const GREETING: &str = "New here? Try one:";

    /// The samples are Make's ideas under the prompt box. While the project list is being read the
    /// row is the plain "Ideas:" one; read and empty, it greets a newcomer, with Start where it
    /// was, on the first screen; once a project exists it's the plain row again.
    #[test]
    fn the_ideas_greet_a_newcomer_once_the_list_is_read() {
        let mut h = harness_sized(egui::vec2(1440.0, 900.0), newcomer);
        h.run_steps(3);
        assert_eq!(chips(&h).len(), SAMPLES.len(), "the samples are the ideas");
        assert!(label_with(&h, "Ideas:").is_some() && label_with(&h, GREETING).is_none(), "no greeting while the list is still being read");
        let start_before = start(&h).rect();

        h.state_mut().refresh_projects();
        assert!(wait(&mut h, |a| a.projects_listed), "the list is read");
        h.run_steps(3);
        assert!(label_with(&h, GREETING).is_some() && label_with(&h, "Ideas:").is_none(), "nothing made: the row greets a newcomer");
        let shown = chips(&h);
        assert_eq!(shown.len(), SAMPLES.len(), "every sample: {shown:?}");
        let viewport = h.ctx.content_rect();
        let box_bottom = h.query_all_by_label("Say what you want").map(|n| n.rect().bottom()).fold(f32::MIN, f32::max);
        let start_now = start(&h).rect();
        for (s, (name, rect)) in SAMPLES.iter().zip(&shown) {
            assert!(name.starts_with(s.title) && name.contains(s.blurb), "named by its title, then its line: {name}");
            assert!(rect.height() >= 24.0 && rect.width() >= 24.0, "{name}: a target at least 24 points");
            assert!(viewport.contains_rect(*rect), "{name}: on the first screen");
            assert!(rect.top() >= box_bottom && rect.bottom() <= start_now.top(), "{name}: between the prompt box and Start");
        }
        assert!((start_now.top() - start_before.top()).abs() < 1.0, "Start stays where it was: {start_before:?} then {start_now:?}");
        assert!(viewport.contains_rect(start_now), "Start is on the first screen");
        // Tab goes through them in the order they're read.
        chip(&h, 0).focus();
        h.run_steps(2);
        for i in 1..SAMPLES.len() {
            h.key_press(egui::Key::Tab);
            h.run_steps(2);
            assert!(chip(&h, i).is_focused(), "Tab reaches {}", SAMPLES[i].title);
            let (prev, now) = (shown[i - 1].1, shown[i].1);
            assert!(now.top() > prev.top() || (now.top() == prev.top() && now.left() > prev.left()), "{} comes after the one before it", SAMPLES[i].title);
        }

        // One project made: the plain row again, with the same samples.
        let projects = h.state().engine.session().settings.projects_dir();
        std::fs::create_dir_all(&projects).unwrap();
        craft_anything_engine::workspace::Workspace::create(&projects, "Snake", "A snake game", TargetRef::None).unwrap();
        h.state_mut().refresh_projects();
        assert!(wait(&mut h, |a| !a.projects.is_empty()), "the project is listed");
        h.run_steps(3);
        assert!(label_with(&h, "Ideas:").is_some() && label_with(&h, GREETING).is_none(), "something made: no greeting");
        assert_eq!(chips(&h).len(), SAMPLES.len(), "the samples are still the ideas");
    }

    /// Pressed from the keyboard, a sample writes its request whole into the prompt box and puts
    /// the keyboard there, says so, and leaves Start to the person: the Enter that pressed it
    /// starts nothing.
    #[test]
    fn a_sample_fills_make_and_starts_nothing() {
        let mut h = harness(nothing_made);
        h.run_steps(3);
        let i = SAMPLES.len() - 1;
        chip(&h, i).focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
        let a = h.state();
        assert_eq!(a.state.make.request, SAMPLES[i].request, "the request is written");
        assert_eq!(craft_anything_ui_egui::make::resolve_target(&a.state.make), TargetRef::None, "still Start fresh");
        assert!(a.creating.is_none() && a.workspace.is_none() && a.jobs.running().next().is_none(), "no build begins");
        assert_eq!(a.state.screen, Screen::Home, "still on Make");
        assert!(prompt_focused(&h), "the keyboard is in the prompt box");
        assert!(said(&h).is_some(), "a live region says the request was written");
        assert!(!start(&h).accesskit_node().is_disabled() && !start(&h).is_focused(), "Start is ready, and left for the person");
        assert!(chips(&h).is_empty(), "the box holds words now: the ideas step aside");
        let (text, viewport) = painted_draft(&h, SAMPLES[i].request);
        assert!(text.height() <= viewport.height() + 0.5, "the whole request is in view in the box: {text:?} in {viewport:?}");
        // Changed by the person, it isn't the sample's any more.
        h.state_mut().state.make.request.push_str(" Use big buttons.");
        h.run_steps(2);
        assert!(said(&h).is_none(), "nothing is said about words the person changed");
    }

    /// Words the person typed are never replaced: with the box holding them no sample is offered,
    /// and the palette's command takes the keyboard to the box instead.
    #[test]
    fn typed_words_are_never_replaced_by_a_sample() {
        let typed = "A recipe box for my family";
        let mut h = harness(move || {
            let mut a = nothing_made();
            a.state.make.request = typed.into();
            a
        });
        h.run_steps(3);
        assert!(chips(&h).is_empty(), "no samples over typed words");
        run_try_sample(&mut h);
        assert!(chips(&h).is_empty(), "the command offers none over typed words either");
        assert_eq!(h.state().state.make.request, typed, "the words are kept");
        assert!(prompt_focused(&h), "the keyboard goes to the words");
    }

    fn run_try_sample(h: &mut Harness<'static, CraftApp>) {
        h.state_mut().state.palette.open = true;
        h.state_mut().state.palette.query = "Try a sample request".into();
        h.run_steps(3);
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
    }

    /// The palette's "Try a sample request…" reaches them from anywhere: Make, on "Start fresh",
    /// with the keyboard on the first sample and it in view.
    #[test]
    fn the_palette_puts_the_keyboard_on_the_first_sample() {
        let mut h = harness(|| {
            let mut a = nothing_made();
            demo::fill_projects(&mut a);
            a.state.make.request.clear();
            // "A website" picked, its address not typed yet.
            a.state.make.url.clear();
            a.state.make.editing_url = true;
            a
        });
        h.run_steps(3);
        assert!(chips(&h).is_empty(), "\"A website\" picked: its own ideas, not the samples");
        h.state_mut().state.make.look = true;
        h.run_steps(2);
        run_try_sample(&mut h);
        let a = h.state();
        assert!(!a.state.make.look && !a.state.make.mine && a.state.screen == Screen::Home, "Make my own version");
        assert!(a.state.make.url.is_empty() && !a.state.make.editing_url, "Start fresh");
        assert_eq!(chips(&h).len(), SAMPLES.len(), "the samples are there");
        assert!(chip(&h, 0).is_focused(), "the keyboard is on the first");
        assert!(h.ctx.content_rect().contains_rect(chip(&h, 0).rect()), "and it is in view");
    }

    /// In the smallest window, at 100% and 200%, every sample can be brought fully into view and
    /// Start scrolled to, and the greeting moves Start no further down than the plain row does.
    #[test]
    fn the_samples_and_start_stay_reachable_at_the_smallest_window() {
        for zoom in [1.0, 2.0] {
            let mut starts = Vec::new();
            for listed in [false, true] {
                let mut h = harness_sized(egui::vec2(760.0, 520.0), move || if listed { nothing_made() } else { newcomer() });
                h.ctx.set_zoom_factor(zoom);
                h.run_steps(3);
                assert_eq!(chips(&h).len(), SAMPLES.len());
                starts.push(start(&h).rect());
                let viewport = h.ctx.content_rect();
                for (i, sample) in SAMPLES.iter().enumerate() {
                    chip(&h, i).scroll_to_me();
                    h.run_steps(3);
                    let r = chip(&h, i).rect();
                    assert!(viewport.contains_rect(r), "{} at {r:?} is outside {viewport:?} at {zoom}x", sample.title);
                }
                start(&h).scroll_to_me();
                h.run_steps(3);
                let r = start(&h).rect();
                assert!(viewport.y_range().contains(r.top()) && viewport.y_range().contains(r.bottom()), "Start at {r:?} is outside {viewport:?} at {zoom}x");
            }
            // (Make's card is taller than this window, so Start is below the first screen either way.)
            assert!(starts[1].top() <= starts[0].top() + 1.0, "the greeting doesn't push Start down at {zoom}x: {starts:?}");
        }
    }
}

/// Requests queued for after the build (R2.14, `crate::follow_ups`): "Queue for after" beside Send
/// while a build runs, the first one started when the build ends ready with nothing waiting, and
/// held, with "Send now", when it doesn't.
mod queued_follow_ups {
    use super::*;
    use craft_anything_ai::rebuild::{RunEvent, StandIns};
    use craft_anything_engine::workspace::follow_ups;
    use craft_anything_engine::workspace::{Status, TargetRef, Workspace};
    use craft_anything_ui_egui::state::FeedItem;
    use egui::accesskit::Role;

    const QUEUE: &str = "Queue for after";
    const NEXT: &str = "Add a dark theme";

    /// The stand-in app with project Alpha open and building "Add tags".
    fn building() -> (tempfile::TempDir, Workspace, StandIns, Harness<'static, CraftApp>) {
        let d = tempfile::tempdir().unwrap();
        let a = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
        let runs = StandIns::new();
        let (dir, r) = (d.path().to_path_buf(), runs.clone());
        let mut h = harness(move || stand_in_app(dir, &r));
        h.run_steps(2);
        h.state_mut().open_workspace(a.clone());
        h.state_mut().follow_up(Some("Add tags".into()));
        assert!(wait_for_user(&mut h, "Add tags"));
        h.run_steps(3);
        (d, a, runs, h)
    }

    /// Types `text` and presses "Queue for after", then waits for the list to be saved.
    fn queue(h: &mut Harness<'static, CraftApp>, ws: &Workspace, text: &str) {
        h.state_mut().state.project_input = text.into();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, QUEUE).click();
        h.run_steps(1);
        assert!(wait(h, |app| !app.follow_ups.changing(&ws.root)), "the list was saved");
        h.run_steps(2);
    }

    /// The build ends; `ready`: it left the project ready.
    fn end(runs: &StandIns, ws: &Workspace, ok: bool, paused: bool, ready: bool) {
        if ready {
            let mut w = Workspace::open(&ws.root).unwrap();
            w.manifest.status = Status::Ready;
            w.save().unwrap();
        }
        assert!(runs.send(&ws.root, RunEvent::Finished { ok, message: "Done.".into(), paused }));
    }

    fn texts(ws: &Workspace) -> Vec<String> {
        follow_ups::list(&ws.root).unwrap().into_iter().map(|f| f.text).collect()
    }

    /// `words` were said through a live region, away from the keyboard.
    fn said(h: &Harness<'static, CraftApp>, words: &str) {
        let node = h.query_by(|n| (n.label().as_deref() == Some(words) || n.value().as_deref() == Some(words)) && n.live() == egui::accesskit::Live::Polite);
        let live: Vec<_> =
            h.query_all_by(|n| n.live() == egui::accesskit::Live::Polite).map(|n| (n.accesskit_node().label(), n.accesskit_node().value())).collect();
        assert!(node.is_some_and(|n| !n.is_focused()), "{words} wasn't said; the live regions say {live:?}");
    }

    fn focused(h: &Harness<'static, CraftApp>) -> Option<String> {
        h.query_all_by(|n| n.is_focused()).find_map(|n| n.accesskit_node().label())
    }

    /// Queued while it builds: the box empties and keeps the keyboard, the request is saved in the
    /// project and shown in "Needs you"; when the build ends ready it starts, once, as the next
    /// request, and leaves the list. The button is there only while a build runs, after Pause and
    /// before Send in the keyboard's order as on screen, and off with pictures attached.
    #[test]
    fn a_request_queued_while_building_starts_once_when_the_build_ends_ready() {
        let (_d, ws, runs, mut h) = building();
        let queue_button = h.get_by_role_and_label(Role::Button, QUEUE).rect();
        let send = h.get_by_label("Send").rect();
        assert!(queue_button.right() <= send.left() + 0.5, "{queue_button:?} is before Send {send:?}");
        // With nothing typed it is off, as there is nothing to queue, and Tab passes it by.
        assert!(h.get_by_role_and_label(Role::Button, QUEUE).accesskit_node().is_disabled());
        h.state_mut().state.project_input = NEXT.into();
        h.run_steps(2);
        h.get_by_role_and_label(Role::Button, "Pause").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert_eq!(focused(&h).as_deref(), Some(QUEUE), "Tab goes from Pause to it");
        h.key_press(egui::Key::Tab);
        h.run_steps(2);
        assert_eq!(focused(&h).as_deref(), Some("Send"), "then to Send");
        let button = h.get_by_label("Send").accesskit_node();
        assert!(button.data().keyboard_shortcut().is_some_and(|k| k.contains("Enter")), "its key is its shortcut, not in its name too");
        h.state_mut().state.project_attachments = vec![std::path::PathBuf::from("shot.png")];
        h.run_steps(2);
        assert!(h.get_by_role_and_label(Role::Button, QUEUE).accesskit_node().is_disabled(), "pictures can't be queued");
        h.state_mut().state.project_attachments.clear();
        queue(&mut h, &ws, NEXT);
        assert!(h.state().state.project_input.is_empty(), "the box is emptied");
        assert!(h.get_by_label("Ask for a change").is_focused(), "and keeps the keyboard");
        said(&h, "Queued. It runs when this build finishes.");
        assert_eq!(texts(&ws), [NEXT], "saved in the project");
        h.get_by_label("Queued (1)");
        assert_eq!(runs.started().len(), 1, "it doesn't reach the running build");
        end(&runs, &ws, true, false, true);
        assert!(wait(&mut h, |_| runs.started().len() == 2), "it starts when the build ends ready");
        assert!(wait(&mut h, |app| !app.follow_ups.changing(&ws.root)));
        h.run_steps(SETTLE);
        assert_eq!(runs.started().len(), 2, "once");
        assert!(texts(&ws).is_empty(), "and leaves the list");
        assert!(h.state().state.feed.iter().any(|f| matches!(f, FeedItem::User(u) if u.text() == NEXT)), "as the next request");
        said(&h, &format!("Your queued request started: {NEXT}"));
        end(&runs, &ws, true, false, true);
        assert!(wait(&mut h, |app| !app.busy()));
        h.run_steps(SETTLE);
        assert_eq!(runs.started().len(), 2, "nothing more was queued");
        assert!(h.query_by_role_and_label(Role::Button, QUEUE).is_none(), "no build runs: it is gone");
    }

    /// A request an AI added is a suggestion: a build that ends ready doesn't start it, before or
    /// after the person's own; "Needs you" says who added it, and "Send now" on it starts it.
    #[test]
    fn a_request_an_ai_added_starts_only_when_the_person_sends_it() {
        const THEIRS: &str = "Rewrite it all";
        let (_d, ws, runs, mut h) = building();
        follow_ups::add_by(&ws.root, THEIRS, follow_ups::AddedBy::Agent).unwrap();
        queue(&mut h, &ws, NEXT);
        end(&runs, &ws, true, false, true);
        assert!(wait(&mut h, |_| runs.started().len() == 2), "the person's own starts");
        assert!(wait(&mut h, |app| !app.follow_ups.changing(&ws.root)));
        assert_eq!(texts(&ws), [THEIRS], "past the suggestion, which stays");
        let send = format!("Send now: {THEIRS}");
        assert!(h.query_by_role_and_label(Role::Button, &send).is_none(), "not while a build runs");
        end(&runs, &ws, true, false, true);
        assert!(wait(&mut h, |app| !app.busy()));
        settle(&mut h);
        h.run_steps(SETTLE);
        assert_eq!(runs.started().len(), 2, "the suggestion doesn't start by itself");
        h.get_by_label("Queued (1), suggested by an AI: 1");
        h.get_by_label(&format!("Suggested by an AI: {THEIRS}"));
        h.get_by_role_and_label(Role::Button, &send).click();
        assert!(wait(&mut h, |_| runs.started().len() == 3), "Send now starts it");
        assert!(wait(&mut h, |app| !app.follow_ups.changing(&ws.root)));
        assert!(texts(&ws).is_empty());
    }

    /// With a request queued, a build that ends ready isn't told as done while the queued one
    /// starts: the end of the last queued run is told, once. A build that ends with a problem is
    /// told at once, queued request or not.
    #[test]
    fn work_is_told_done_only_after_the_queued_request_runs() {
        use craft_anything_engine::settings::TellBy;
        use craft_anything_ui_egui::tell::Notifier;
        for ok in [true, false] {
            let (_d, ws, runs, mut h) = building();
            h.state_mut().notifier = Notifier::stand_in(None);
            h.state_mut().settings.tell.finished = TellBy::Notify;
            h.state_mut().settings.tell.failed = TellBy::Notify;
            // The person is away: the window is behind others.
            h.input_mut().viewports.entry(egui::ViewportId::ROOT).or_default().focused = Some(false);
            h.run_steps(2);
            queue(&mut h, &ws, NEXT);
            end(&runs, &ws, ok, false, true);
            if !ok {
                assert!(wait(&mut h, |app| !app.busy()));
                h.run_steps(SETTLE);
                assert_eq!(h.state().notifier.sent.len(), 1, "a problem is told at once");
                assert_eq!(texts(&ws), [NEXT], "and the request waits");
                continue;
            }
            assert!(wait(&mut h, |_| runs.started().len() == 2), "the queued request starts");
            assert!(wait(&mut h, |app| !app.follow_ups.changing(&ws.root)));
            h.run_steps(SETTLE);
            assert!(h.state().notifier.sent.is_empty() && h.state().notifier.flashes == 0, "not told done while the queued request runs");
            end(&runs, &ws, true, false, true);
            assert!(wait(&mut h, |app| !app.busy()));
            h.run_steps(SETTLE);
            assert_eq!(h.state().notifier.sent.len(), 1, "the last run's end is told, once");
        }
    }

    /// While it builds, Pause and "Queue for after" join Send at the end of the prompt box's row:
    /// the approvals and the switches (or the Options button they fold into) are never over them,
    /// in a normal window, the smallest one, and that at 200%.
    #[test]
    fn the_prompt_box_row_leaves_pause_queue_and_send_clear_while_building() {
        let (_d, _ws, _runs, mut h) = building();
        h.state_mut().state.project_input = NEXT.into();
        for (size, zoom) in [((1280.0, 820.0), 1.0), ((760.0, 520.0), 1.0), ((760.0, 520.0), 2.0)] {
            h.set_size(egui::vec2(size.0, size.1));
            h.ctx.set_zoom_factor(zoom);
            h.run_steps(6);
            h.get_by_label("Send").scroll_to_me();
            h.run_steps(3);
            let case = format!("{size:?} at {zoom}x");
            // "Queue for after" keeps only its icon in a narrow row, its words leading its name.
            let queue = h.get_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with(QUEUE)));
            let end: Vec<egui::Rect> = [h.get_by_role_and_label(Role::Button, "Pause"), queue, h.get_by_label("Send")].iter().map(|n| n.rect()).collect();
            let ours: Vec<(&str, egui::Rect)> = super::ROW_CONTROLS[..6]
                .iter()
                .copied()
                .chain(["Options"])
                .filter_map(|l| h.query_by_role_and_label(Role::Button, l).map(|n| (l, n.rect())))
                .collect();
            assert!(ours.len() >= 2, "the paperclip and at least Options are there, {case}: {ours:?}");
            let window = h.ctx.content_rect();
            assert!(end.iter().all(|e| window.contains_rect(*e)), "Pause, Queue and Send {end:?} stay in the window, {case}");
            for (name, r) in &ours {
                assert!(window.contains_rect(*r), "{name} {r:?} leaves the window, {case}");
                for e in &end {
                    assert!(!super::overlap(*r, *e), "{name} {r:?} is over {e:?}, {case}");
                }
            }
        }
    }

    /// After a problem, a pause, or with a question waiting, the request stays on the list and
    /// "Needs you" says why, with "Send now", which starts it.
    #[test]
    fn a_queued_request_waits_after_a_problem_a_pause_or_a_question() {
        for (case, ok, paused, why) in [
            ("problem", false, false, "Held: the build stopped before it was ready."),
            ("pause", true, true, "Held: the build was paused."),
            ("question", true, false, "Held: something needs you first."),
        ] {
            let (_d, ws, runs, mut h) = building();
            queue(&mut h, &ws, NEXT);
            if case == "question" {
                let question = craft_anything_engine::inbox::Request {
                    id: "q1".into(),
                    kind: craft_anything_engine::inbox::RequestKind::Question,
                    title: "Which colour should the header be?".into(),
                    detail: String::new(),
                    choices: vec!["Blue".into(), "Green".into()],
                    allow_text: false,
                    action: None,
                    created_ms: 0,
                };
                h.state_mut().state.feed.push(FeedItem::Ask { request: question, answer: None, submission: None });
            }
            end(&runs, &ws, ok, paused, true);
            assert!(wait(&mut h, |app| !app.busy()), "{case}");
            settle(&mut h);
            h.run_steps(SETTLE);
            assert_eq!(runs.started().len(), 1, "nothing started after a {case}");
            assert_eq!(texts(&ws), [NEXT], "still queued after a {case}");
            h.get_by_label(why);
            if case == "problem" {
                h.get_by_role_and_label(Role::Button, "Send now").click();
                assert!(wait(&mut h, |_| runs.started().len() == 2), "Send now starts it");
                assert!(wait(&mut h, |app| !app.follow_ups.changing(&ws.root)));
                h.run_steps(SETTLE);
                assert!(texts(&ws).is_empty(), "and it leaves the list");
                assert!(h.query_by_role_and_label(Role::Button, "Send now").is_none());
            }
        }
    }
}

/// Advanced mode's outline of the conversation and its starred messages (R2.14).
mod outline_and_stars {
    use super::*;
    use craft_anything_engine::feed;
    use craft_anything_engine::workspace::stars;
    use craft_anything_engine::workspace::{CheckResult, TargetRef, Workspace};
    use craft_anything_ui_egui::state::{FeedItem, SideTab, UserItem};
    use egui::accesskit::{Role, Toggled};
    use egui::{Event, Key, Modifiers};

    /// Pairs of a request and its reply after the first exchange, so the conversation is longer
    /// than the window.
    const PAIRS: usize = 20;

    /// A project whose saved conversation is a request, work, a reply, a check, a problem, and
    /// [`PAIRS`] more requests and replies.
    fn project() -> (tempfile::TempDir, Workspace) {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let mut items = vec![
            FeedItem::User(UserItem::Text("Make a notes app".into())),
            FeedItem::Step { step: craft_anything_ai::rebuild::Step::Build, text: "Building".into() },
            FeedItem::Work { tools: vec![("write".into(), Some(true)), ("bash".into(), Some(true))], notes: Vec::new() },
            FeedItem::Agent { text: "Starting with the list.".into(), streaming: false },
            FeedItem::Check(CheckResult::new(CheckResult::WEB_VISUAL, 1, true, "compared")),
            FeedItem::Error { message: "npm couldn't install react.".into(), remediation: None, log: None },
        ];
        for i in 0..PAIRS {
            items.push(FeedItem::User(UserItem::Text(format!("Request {i}"))));
            items.push(FeedItem::Agent { text: format!("Reply {i}."), streaming: false });
        }
        let mut f = feed::load_for_write(&ws);
        f.clear();
        f.extend(items);
        feed::save(&ws.root, &mut f).unwrap();
        (d, ws)
    }

    /// The app in `mode` with `ws` open and its conversation read.
    fn open(ws: &Workspace, mode: Mode, size: egui::Vec2) -> Harness<'static, CraftApp> {
        let mut h = harness_sized(size, move || demo::app(demo::engine(mode, true)));
        h.run_steps(2);
        h.state_mut().open_workspace(ws.clone());
        assert!(wait_for_user(&mut h, "Make a notes app"));
        h.run_steps(SETTLE);
        h
    }

    fn outline_tab(h: &mut Harness<'static, CraftApp>) {
        h.get_by_role_and_label(Role::Tab, "Outline").click();
        h.run_steps(SETTLE);
    }

    /// The outline's rows drawn, top to bottom, by what they say.
    fn rows(h: &Harness<'static, CraftApp>) -> Vec<String> {
        let mut rows: Vec<(String, egui::Rect)> =
            h.query_all_by_role(Role::ListItem).filter_map(|n| n.accesskit_node().label().map(|l| (l.to_string(), n.rect()))).collect();
        rows.sort_by(|a, b| a.1.top().total_cmp(&b.1.top()));
        rows.into_iter().map(|(l, _)| l).collect()
    }

    /// The outline's count: how many rows it keeps, of how many.
    fn count(h: &Harness<'static, CraftApp>) -> (usize, usize) {
        let said =
            h.query_all_by(|n| n.role() == Role::Label).filter_map(|n| n.accesskit_node().value().or_else(|| n.accesskit_node().label())).find_map(|s| {
                let (a, b) = s.split_once(" of ")?;
                Some((a.parse().ok()?, b.parse().ok()?))
            });
        said.expect("the outline says how many rows it keeps")
    }

    fn chip(h: &mut Harness<'static, CraftApp>, name: &str) {
        h.get_by_role_and_label(Role::Button, name).click();
        h.run_steps(SETTLE);
    }

    /// The star button over the message that says `words`: the one level with it.
    fn star_of<'a>(h: &'a Harness<'static, CraftApp>, words: &str) -> egui_kittest::Node<'a> {
        let at = h.get_by(|n| n.role() != Role::TextRun && (n.value().as_deref() == Some(words) || n.label().as_deref() == Some(words))).rect();
        h.query_all_by_role_and_label(Role::Button, "Star")
            .min_by(|a, b| (a.rect().top() - at.top()).abs().total_cmp(&(b.rect().top() - at.top()).abs()))
            .expect("the message has a star button")
    }

    fn starred_ids(ws: &Workspace) -> Vec<u64> {
        stars::read(&ws.root).unwrap().into_iter().map(|s| s.id).collect()
    }

    /// Simple mode has no Outline tab, and Show the outline says it is Advanced mode's instead of
    /// doing nothing. Its messages can be starred, and the Saved tab lists them.
    #[test]
    fn simple_mode_has_no_outline_tab_but_has_stars_and_their_tab() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Beginner, egui::vec2(1280.0, 820.0));
        assert!(h.query_by_role_and_label(Role::Tab, "Overview").is_some(), "the side panel is there");
        assert!(h.query_by_role_and_label(Role::Tab, "Outline").is_none(), "no Outline tab");
        assert!(tab_words(&h, &["Overview", "Checks", "Saved"]).iter().all(Option::is_some), "the tabs keep their words");
        assert!(h.query_all_by_role_and_label(Role::Button, "Star").next().is_some(), "its messages can be starred");
        // Ctrl+K, Ctrl+3.
        let m = Modifiers::COMMAND;
        h.event(Event::ModifiersChanged(m));
        for (k, text) in [(Key::K, "k"), (Key::Num3, "3")] {
            h.event(Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: m });
            h.event(Event::Text(text.into()));
            h.event(Event::Key { key: k, physical_key: None, pressed: false, repeat: false, modifiers: m });
        }
        h.event(Event::ModifiersChanged(Modifiers::NONE));
        h.run_steps(SETTLE);
        assert_ne!(h.state().state.side_tab, SideTab::Outline);
        assert!(
            h.query_by(|n| n.role() != Role::TextRun && n.label().or_else(|| n.value()).is_some_and(|s| s.starts_with("The outline is part of Advanced mode")))
                .is_some(),
            "the command says the outline is Advanced mode's"
        );
    }

    /// Where `word` is painted inside `rect`, if it is.
    fn painted_in(h: &Harness<'static, CraftApp>, word: &str, rect: egui::Rect) -> Option<egui::Rect> {
        h.output().shapes.iter().find_map(|shape| match &shape.shape {
            egui::Shape::Text(text) if text.galley.text() == word => Some(text.galley.rect.translate(text.pos.to_vec2())).filter(|r| rect.contains(r.center())),
            _ => None,
        })
    }

    /// The tabs' words, each where it is painted inside its tab, or `None` where none is.
    fn tab_words(h: &Harness<'static, CraftApp>, names: &[&str]) -> Vec<Option<(egui::Rect, egui::Rect)>> {
        names
            .iter()
            .map(|name| {
                let tab = h.get_by_role_and_label(Role::Tab, name).rect();
                painted_in(h, name, tab).map(|word| (word, tab))
            })
            .collect()
    }

    /// Advanced mode has the outline's tab too, which fits beside the others at the panel's
    /// narrowest and at 200%, and the outline's filters fit in the panel too. At the panel's usual
    /// width the tabs keep their words; however narrow, all take the same form and nothing spills.
    #[test]
    fn the_outline_tab_fits_the_narrowest_panel() {
        use craft_anything_ui_egui::panes::{self, Pane};
        let (_d, ws) = project();
        let names = ["Overview", "Checks", "Outline", "Saved"];
        for (size, zoom, width) in
            [((1280.0, 820.0), 1.0, None), ((1280.0, 820.0), 1.0, Some(260.0)), ((760.0, 520.0), 1.0, Some(260.0)), ((1280.0, 820.0), 2.0, Some(260.0))]
        {
            let mut h = open(&ws, Mode::Experienced, egui::vec2(size.0, size.1));
            if let Some(width) = width {
                h.state_mut().state.side_width = width;
            }
            h.ctx.set_zoom_factor(zoom);
            h.run_steps(SETTLE);
            if h.state().state.panes.narrow(Pane::Side) {
                panes::set_open(h.state_mut(), Pane::Side, true);
                h.run_steps(SETTLE);
            }
            let case = format!("{size:?} at {zoom}x, panel {width:?}");
            let words = tab_words(&h, &names);
            assert!(words.iter().all(Option::is_some) || words.iter().all(Option::is_none), "the tabs mix forms, {case}: {words:?}");
            for (word, tab) in words.iter().flatten() {
                assert!(word.left() >= tab.left() - 0.5 && word.right() <= tab.right() + 0.5, "a word at {word:?} spills out of its tab {tab:?}, {case}");
            }
            if width.is_none() {
                assert!(words.iter().all(Option::is_some), "at the panel's usual width the tabs show their words, {case}");
            }
            let list = h.get_by_role(Role::TabList).rect();
            assert!(list.right() <= h.ctx.content_rect().right() + 0.5, "the tabs are cut off, {case}");
            let tab = |label: &str| h.get_by_role_and_label(Role::Tab, label).rect();
            assert!(names.windows(2).all(|two| tab(two[0]).right() <= tab(two[1]).left() + 0.5), "side by side, {case}");
            assert!(tab("Saved").right() <= list.right() + 0.5, "the last tab is inside the row, {case}");
            outline_tab(&mut h);
            for name in ["You", "Checks", "Problems", "Needs you", "Starred"] {
                let r = h.get_by_role_and_label(Role::Button, name).rect();
                assert!(r.left() >= list.left() - 0.5 && r.right() <= list.right() + 0.5, "the {name} filter at {r:?} is outside {list:?}, {case}");
            }
        }
    }

    /// The rows follow the conversation, oldest first, the work between the first request and
    /// its reply as one row; choosing the first brings its message into view and gives it the
    /// keyboard, and its row is then the current one.
    #[test]
    fn rows_follow_the_feed_and_choosing_one_brings_its_item_into_view_with_the_keyboard() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Experienced, egui::vec2(1280.0, 820.0));
        outline_tab(&mut h);
        let rows = rows(&h);
        let starts = ["You: Make a notes app", "Work: ", "", "Check ", "Problem: npm couldn't install react.", "You: Request 0"];
        assert!(rows.len() > starts.len(), "{rows:?}");
        for (row, start) in rows.iter().zip(starts) {
            assert!(row.starts_with(start), "{row} should start with {start}: {rows:?}");
        }
        assert!(rows[2].contains("Starting with the list."), "the reply after the work: {rows:?}");
        let list = h.get_by_role_and_label(Role::List, "Outline").rect();
        assert!(h.query_all_by_role(Role::ListItem).all(|n| list.contains_rect(n.rect())), "the rows are in a list named Outline");
        let (shown, total) = count(&h);
        assert_eq!(shown, total, "no filter keeps every row");
        assert_eq!(total, 5 + 2 * PAIRS, "one row per message, check and problem, and one for the work");
        // The conversation shows its newest end: the first message is above the view.
        let prompt = h.get_by_label("Ask for a change").rect();
        let first = |h: &Harness<'static, CraftApp>| h.get_by(|n| n.role() != Role::TextRun && n.value().as_deref() == Some("Make a notes app")).rect();
        assert!(
            h.query_by(|n| n.role() != Role::TextRun && n.value().as_deref() == Some("Make a notes app")).is_none(),
            "the first message starts out of view"
        );
        let row = |h: &Harness<'static, CraftApp>, start: &str| {
            let start = start.to_string();
            h.get_by(move |n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with(&start))).rect()
        };
        let focused = |h: &Harness<'static, CraftApp>| {
            h.query_all_by(|n| n.is_focused()).find_map(|n| n.accesskit_node().label().map(|l| (l.to_string(), n.accesskit_node().role())))
        };
        assert!(
            h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with("You: Make a notes app"))).accesskit_node().is_selected()
                != Some(true)
        );
        h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with("You: Make a notes app"))).click();
        h.run_steps(SETTLE);
        let r = first(&h);
        assert!(r.top() >= 0.0 && r.bottom() <= prompt.top(), "the first message at {r:?} came into view above {prompt:?}");
        let now = focused(&h);
        assert_eq!(now.as_ref().map(|(_, r)| *r), Some(Role::Article), "the keyboard is on the item: {now:?}");
        assert!(now.is_some_and(|(l, _)| l.starts_with("You: Make a notes app")), "and it is the one chosen");
        let current = h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with("You: Make a notes app")));
        assert!(current.accesskit_node().is_selected() == Some(true), "its row is the current one");
        // The keyboard in the list: Down moves to the next row, End to the last, Enter chooses it.
        h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with("You: Make a notes app"))).focus();
        h.run_steps(2);
        h.key_press(Key::ArrowDown);
        h.run_steps(3);
        assert!(focused(&h).is_some_and(|(l, r)| r == Role::ListItem && l.starts_with("Work: ")), "Down: {:?}", focused(&h));
        assert!(row(&h, "Work: ").top() > row(&h, "You: Make a notes app").top());
        h.key_press(Key::End);
        h.run_steps(3);
        let last = format!("Reply {}.", PAIRS - 1);
        assert!(focused(&h).is_some_and(|(l, r)| r == Role::ListItem && l.contains(&last)), "End: {:?}", focused(&h));
        h.key_press(Key::Enter);
        h.run_steps(SETTLE);
        assert!(focused(&h).is_some_and(|(l, r)| r == Role::Article && l.contains(&last)), "Enter: {:?}", focused(&h));
    }

    /// Each filter narrows the outline and the count agrees; with nothing kept it says so and
    /// offers Clear filters, which brings every row back.
    #[test]
    fn filters_narrow_the_outline_and_an_empty_result_offers_clear_filters() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Experienced, egui::vec2(1280.0, 820.0));
        outline_tab(&mut h);
        let (_, total) = count(&h);
        chip(&mut h, "Problems");
        assert!(h.get_by_role_and_label(Role::Button, "Problems").accesskit_node().toggled() == Some(Toggled::True), "the filter says it is on");
        assert_eq!((count(&h), rows(&h).len()), ((1, total), 1), "Problems keeps the problem");
        assert!(rows(&h)[0].starts_with("Problem:"));
        chip(&mut h, "Checks");
        assert_eq!((count(&h).0, rows(&h).len()), (2, 2), "kinds add up");
        chip(&mut h, "Problems");
        chip(&mut h, "Checks");
        chip(&mut h, "You");
        let (you, _) = count(&h);
        assert!(you < total && you > 1, "You keeps the person's messages: {you} of {total}");
        assert!(rows(&h).iter().all(|r| r.starts_with("You: ")), "{:?}", rows(&h));
        chip(&mut h, "Starred");
        assert_eq!(count(&h).0, 0, "nothing is starred");
        h.get_by_label("Nothing in this conversation matches these filters.");
        h.get_by_role_and_label(Role::Button, "Clear filters").click();
        h.run_steps(SETTLE);
        assert_eq!(count(&h), (total, total), "every row is back");
    }

    /// A message starred in the feed is marked there and in the outline, Starred keeps it, and
    /// it is still starred when the project is opened again; unstarring takes it off.
    #[test]
    fn a_star_from_the_feed_shows_in_the_outline_survives_reopening_and_comes_off() {
        let (_d, ws) = project();
        let last = format!("Reply {}.", PAIRS - 1);
        {
            let mut h = open(&ws, Mode::Experienced, egui::vec2(1280.0, 820.0));
            outline_tab(&mut h);
            star_of(&h, &last).click();
            assert!(wait(&mut h, |_| starred_ids(&ws).len() == 1), "the star was saved in the project");
            h.run_steps(SETTLE);
            let said = |n: &egui_kittest::kittest::AccessKitNode<'_>| n.label().or_else(|| n.value()).as_deref() == Some("Starred.");
            assert!(h.query_by(|n| n.live() == egui::accesskit::Live::Polite && said(n)).is_some(), "it is said, away from the keyboard");
            chip(&mut h, "Starred");
            let rows = rows(&h);
            assert!(rows.len() == 1 && rows[0].contains(&last) && rows[0].ends_with(", starred"), "{rows:?}");
            let on = h.query_all_by_role_and_label(Role::Button, "Star").filter(|n| n.accesskit_node().toggled() == Some(Toggled::True)).count();
            assert_eq!(on, 1, "the feed marks the starred message");
        }
        let mut h = open(&ws, Mode::Experienced, egui::vec2(1280.0, 820.0));
        outline_tab(&mut h);
        chip(&mut h, "Starred");
        assert!(rows(&h).first().is_some_and(|r| r.contains(&last)), "still starred after opening again: {:?}", rows(&h));
        h.query_all_by_role_and_label(Role::Button, "Star").find(|n| n.accesskit_node().toggled() == Some(Toggled::True)).expect("its star").click();
        assert!(wait(&mut h, |_| starred_ids(&ws).is_empty()), "the star came off");
        h.run_steps(SETTLE);
        assert_eq!(count(&h).0, 0, "Starred keeps nothing now");
    }

    /// Star or unstar this message acts on the message the keyboard is in.
    #[test]
    fn the_star_command_acts_on_the_focused_message() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Experienced, egui::vec2(1280.0, 820.0));
        let words = format!("Request {}", PAIRS - 1);
        star_of(&h, &words).focus();
        h.run_steps(2);
        let m = Modifiers::COMMAND;
        h.event(Event::ModifiersChanged(m));
        for (k, text) in [(Key::K, "k"), (Key::D, "d")] {
            h.event(Event::Key { key: k, physical_key: None, pressed: true, repeat: false, modifiers: m });
            h.event(Event::Text(text.into()));
            h.event(Event::Key { key: k, physical_key: None, pressed: false, repeat: false, modifiers: m });
        }
        h.event(Event::ModifiersChanged(Modifiers::NONE));
        h.run_steps(SETTLE);
        assert!(wait(&mut h, |_| starred_ids(&ws).len() == 1), "the command starred a message");
        let saved = feed::load(&ws);
        let starred = saved.entries().find(|e| e.id.number() == Some(starred_ids(&ws)[0])).map(|e| e.item.clone());
        assert!(matches!(starred, Some(FeedItem::User(u)) if u.text() == words), "the one the keyboard was in");
    }

    const ACTIONS: [&str; 4] = ["Copy the message", "Open in its own window", "Select this message", "Star"];

    /// Where the message that says `words` is, in the conversation.
    fn message(h: &Harness<'static, CraftApp>, words: &str) -> egui::Rect {
        let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
        h.query_all_by(|n| n.role() == Role::Label && (n.value().as_deref() == Some(words) || n.label().as_deref() == Some(words)))
            .map(|n| n.rect())
            .find(|r| feed.contains(r.center()))
            .expect("the message is in the conversation")
    }

    /// A message's own `action` button: the one level with it, in the conversation.
    fn action<'a>(h: &'a Harness<'static, CraftApp>, words: &str, action: &'a str) -> egui_kittest::Node<'a> {
        let at = message(h, words);
        let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
        h.query_all_by_role_and_label(Role::Button, action)
            .filter(move |n| feed.contains(n.rect().center()))
            .min_by(|a, b| (a.rect().top() - at.top()).abs().total_cmp(&(b.rect().top() - at.top()).abs()))
            .expect("the message has the action")
    }

    /// Whether anything is painted inside `rect`.
    fn painted(h: &Harness<'static, CraftApp>, rect: egui::Rect) -> bool {
        h.output().shapes.iter().any(|s| {
            let r = s.shape.visual_bounding_rect();
            r.is_positive() && rect.expand(1.0).contains_rect(r)
        })
    }

    fn saved_tab(h: &mut Harness<'static, CraftApp>) {
        h.get_by_role_and_label(Role::Tab, "Saved").click();
        h.run_steps(SETTLE);
    }

    fn row_starting(h: &Harness<'static, CraftApp>, start: &str) -> egui::Rect {
        h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with(start))).rect()
    }

    /// In Simple mode too, Tab goes through every action of the person's and the builder's
    /// messages. They show under the pointer or with the keyboard in them, together, and showing
    /// them moves nothing.
    #[test]
    fn a_messages_actions_are_reached_by_tab_and_show_under_the_pointer_in_simple_mode() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Beginner, egui::vec2(1280.0, 820.0));
        for words in [format!("Request {}", PAIRS - 1), format!("Reply {}.", PAIRS - 1)] {
            h.hover_at(egui::pos2(2.0, 2.0));
            h.ctx.memory_mut(|m| m.stop_text_input());
            h.run_steps(SETTLE);
            let shown = |h: &Harness<'static, CraftApp>| ACTIONS.map(|a| painted(h, action(h, &words, a).rect()));
            assert_eq!(shown(&h), [false; 4], "{words}: at rest");
            let at = message(&h, &words);
            h.hover_at(at.center());
            h.run_steps(3);
            assert_eq!(shown(&h), [true; 4], "{words}: under the pointer");
            assert_eq!(message(&h, &words), at, "{words}: nothing moved");
            h.hover_at(egui::pos2(2.0, 2.0));
            action(&h, &words, ACTIONS[0]).focus();
            h.run_steps(3);
            for (i, a) in ACTIONS.iter().enumerate() {
                if i > 0 {
                    h.key_press(Key::Tab);
                    h.run_steps(2);
                }
                assert!(action(&h, &words, a).is_focused(), "{words}: Tab reaches {a}");
                assert_eq!(shown(&h), [true; 4], "{words}: with the keyboard on {a}");
            }
        }
    }

    /// Starred messages are listed under Saved in the conversation's order; taking a star off
    /// there takes its row away and the keyboard goes to the row that is left, then to the tab.
    #[test]
    fn starring_from_a_message_lists_it_under_starred_and_unstarring_removes_it() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Beginner, egui::vec2(1280.0, 820.0));
        saved_tab(&mut h);
        h.get_by_label("No starred messages yet.");
        let (request, reply) = (format!("Request {}", PAIRS - 1), format!("Reply {}.", PAIRS - 1));
        for (i, words) in [&reply, &request].into_iter().enumerate() {
            star_of(&h, words).click();
            assert!(wait(&mut h, |_| starred_ids(&ws).len() == i + 1), "{words} is starred");
            h.run_steps(SETTLE);
        }
        let listed = rows(&h);
        assert!(listed.len() == 2 && listed[0].contains(&request) && listed[1].contains(&reply), "in the conversation's order: {listed:?}");
        for (i, left) in [1, 0].into_iter().enumerate() {
            let row = h.get_all_by_role(Role::ListItem).next().unwrap().rect();
            h.get_all_by_role_and_label(Role::Button, "Star").find(|n| row.contains_rect(n.rect())).expect("the row's star").click();
            assert!(wait(&mut h, |_| starred_ids(&ws).len() == left), "star {i} came off");
            h.run_steps(SETTLE);
            assert_eq!(rows(&h).len(), left);
            let focused = h.query_all_by(|n| n.is_focused()).map(|n| n.accesskit_node().role()).next();
            assert_eq!(focused, Some(if left > 0 { Role::ListItem } else { Role::Tab }), "the keyboard has somewhere to be, {left} left");
        }
        h.get_by_label("No starred messages yet.");
    }

    /// Choosing a starred row under Saved brings its message into view and moves the keyboard to it.
    #[test]
    fn choosing_a_starred_row_goes_to_its_message_with_the_keyboard() {
        let (_d, ws) = project();
        let first = feed::load(&ws).entries().next().and_then(|e| e.id.number()).unwrap();
        stars::add(&ws, first).unwrap();
        let mut h = open(&ws, Mode::Beginner, egui::vec2(1280.0, 820.0));
        saved_tab(&mut h);
        let at = row_starting(&h, "You: Make a notes app").center_bottom() - egui::vec2(0.0, 6.0);
        h.hover_at(at);
        h.drag_at(at);
        h.drop_at(at);
        h.run_steps(SETTLE);
        let now = h.get_by(|n| n.is_focused());
        let now = now.accesskit_node();
        assert_eq!(now.role(), Role::Article, "the keyboard is on the message");
        assert!(now.label().is_some_and(|l| l.starts_with("You: Make a notes app")));
        assert!(message(&h, "Make a notes app").is_positive(), "and it is in view");
    }

    const SHOW: &str = "Show in the conversation";
    /// A saved selection's button that shows its messages, and the one that ticks them again.
    const LOCATE: &str = "Show these messages in the conversation";
    const CHANGE: &str = "Select its messages again, to change the selection";

    /// The keyboard is on the first message, which is in view and under no window.
    fn at_the_first_message(h: &Harness<'static, CraftApp>, case: &str) {
        let now: Vec<_> = h.query_all_by(|n| n.is_focused()).map(|n| (n.accesskit_node().role(), n.accesskit_node().label().unwrap_or_default())).collect();
        assert!(matches!(&now[..], [(Role::Article, l)] if l.starts_with("You: Make a notes app")), "{case}: the keyboard is on the message, not {now:?}");
        let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
        let at = message(h, "Make a notes app");
        assert!(feed.contains_rect(at), "{case}: the message at {at:?} is in view in {feed:?}");
        assert!(h.query_by_label("Close this window").is_none(), "{case}: no window lies over it");
    }

    /// A starred row's button goes to its message as choosing the row does, also where the side
    /// panel is open over the conversation: the panel makes way and doesn't keep the keyboard.
    #[test]
    fn a_starred_rows_button_shows_its_message_in_the_conversation() {
        use craft_anything_ui_egui::panes::{self, Pane};
        let (_d, ws) = project();
        stars::add(&ws, number(&ws, "Make a notes app")).unwrap();
        for size in [ROOMY, egui::vec2(760.0, 520.0)] {
            let mut h = open(&ws, Mode::Beginner, size);
            if h.state().state.panes.narrow(Pane::Side) {
                panes::set_open(h.state_mut(), Pane::Side, true);
                h.run_steps(SETTLE);
            }
            saved_tab(&mut h);
            h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with("You: Make a notes app"))).focus();
            h.run_steps(2);
            press(&mut h, Key::Tab);
            assert!(h.get_by_role_and_label(Role::Button, SHOW).is_focused(), "{size:?}: Tab reaches it from the row");
            press(&mut h, Key::Enter);
            at_the_first_message(&h, &format!("{size:?}"));
        }
    }

    /// A single message's window and each message in a selection's go to it in the conversation,
    /// which the window, drawn over it here, then doesn't cover.
    #[test]
    fn a_message_windows_button_shows_its_message_in_the_conversation() {
        use craft_anything_ui_egui::message_window;
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        let id = h.state().state.feed.entries().next().map(|e| e.id).unwrap();
        let ctx = h.ctx.clone();
        message_window::open(h.state_mut(), &ctx, &id);
        h.run_steps(SETTLE);
        // Its Copy, the button before.
        let show = h.get_by_role_and_label(Role::Button, SHOW).rect();
        h.query_all_by_role_and_label(Role::Button, "Copy the message").find(|n| n.rect().y_range() == show.y_range()).expect("the window's Copy").focus();
        h.run_steps(2);
        press(&mut h, Key::Tab);
        assert!(h.get_by_role_and_label(Role::Button, SHOW).is_focused(), "Tab reaches it");
        press(&mut h, Key::Enter);
        at_the_first_message(&h, "one message");

        selections::save(&ws, "Beginnings", &[number(&ws, "Make a notes app")], AddedBy::Person).unwrap();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        saved_tab(&mut h);
        h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with("Beginnings"))).focus();
        h.run_steps(2);
        press(&mut h, Key::Enter);
        click(&mut h, SHOW);
        at_the_first_message(&h, "a selection");
    }

    /// What can't be shown keeps its button, off, and its name says why: a message that is gone or
    /// whose project isn't open, and a selection with none of its messages left.
    #[test]
    fn showing_a_message_that_is_not_there_is_off_and_says_why() {
        use craft_anything_ui_egui::message_window;
        let (_d, ws) = project();
        let (_other, other) = project();
        selections::save(&ws, "Beginnings", &[number(&ws, "Make a notes app")], AddedBy::Person).unwrap();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        saved_tab(&mut h);
        let id = h.state().state.feed.entries().next().map(|e| e.id).unwrap();
        let ctx = h.ctx.clone();
        message_window::open(h.state_mut(), &ctx, &id);
        h.run_steps(SETTLE);
        let off = |h: &Harness<'static, CraftApp>, starts: &str| {
            let all: Vec<_> =
                h.query_all_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with(starts))).map(|n| n.accesskit_node()).collect();
            assert_eq!(all.len(), 1, "one button starts with {starts}");
            all[0].is_disabled()
        };
        assert!(!off(&h, CHANGE) && !h.get_by_role_and_label(Role::Button, SHOW).accesskit_node().is_disabled());
        h.state_mut().state.feed.clear();
        h.run_steps(2);
        assert!(off(&h, "Show in the conversation: This message is no longer in the conversation."));
        for name in [LOCATE, CHANGE] {
            assert!(off(&h, &format!("{name}: Its messages are no longer in the conversation.")));
        }
        h.state_mut().open_workspace(other);
        h.run_steps(SETTLE);
        assert!(off(&h, "Show in the conversation: Notes isn't open."));
    }

    /// At the panel's narrowest and at 200% a starred row's buttons, who said it and when don't
    /// touch, and when is whole: the name is what is cut.
    #[test]
    fn a_starred_rows_words_and_buttons_stay_apart_at_the_narrowest() {
        use craft_anything_ui_egui::panes::{self, Pane};
        let (_d, ws) = project();
        stars::add(&ws, number(&ws, "Starting with the list.")).unwrap();
        for (size, zoom) in [(ROOMY, 1.0), (egui::vec2(760.0, 520.0), 1.0), (ROOMY, 2.0), (egui::vec2(760.0, 520.0), 2.0)] {
            let mut h = open(&ws, Mode::Beginner, size);
            h.state_mut().backends[0].name = "A builder whose name is long".into();
            h.state_mut().state.side_width = panes::SIDE.min;
            h.ctx.set_zoom_factor(zoom);
            h.run_steps(SETTLE);
            if h.state().state.panes.narrow(Pane::Side) {
                panes::set_open(h.state_mut(), Pane::Side, true);
                h.run_steps(SETTLE);
            }
            saved_tab(&mut h);
            let case = format!("{size:?} at {zoom}x");
            let row = h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.contains("Starting with the list."))).rect();
            // On one line: a pane open over the conversation can have a message's own under the row.
            let line = h.get_by_role_and_label(Role::Button, SHOW).rect().y_range();
            let button = |name: &str| {
                let there = |r: &egui::Rect| row.contains_rect(*r) && r.y_range() == line;
                h.query_all_by_role_and_label(Role::Button, name).map(|n| n.rect()).find(there).expect("the button")
            };
            let buttons = [SHOW, "Open in its own window", "Star"].map(button);
            assert!(buttons.windows(2).all(|two| two[0].right() <= two[1].left() + 0.5), "{case}: {buttons:?}");
            // The words on the buttons' line: the name, then when.
            let mut words: Vec<(egui::Rect, String, bool)> = h
                .output()
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.galley.rect.translate(t.pos.to_vec2()), t.galley.text().to_string(), t.galley.elided)),
                    _ => None,
                })
                .filter(|(r, ..)| row.contains_rect(*r) && buttons[0].y_range().contains(r.center().y))
                .collect();
            words.sort_by(|a, b| a.0.left().total_cmp(&b.0.left()));
            let [(name, _, name_cut), (when, said, cut)] = &words[..] else { panic!("{case}: {words:?}") };
            assert!(said == "just now" && !cut && *name_cut, "{case}: when is whole and the name is cut: {words:?}");
            assert!(name.width() > 24.0, "{case}: something of the name shows: {words:?}");
            assert!(name.right() <= when.left() && when.right() <= buttons[0].left(), "{case}: {words:?} by {buttons:?}");
        }
    }

    /// A message's own window has all of it, also what the conversation folds away; opening it
    /// again keeps one window; Esc closes it and the keyboard goes back. When the message is gone,
    /// the window says so instead of showing other words.
    #[test]
    fn a_message_opens_whole_in_one_window_of_its_own_and_esc_closes_it() {
        const LAST: &str = "The very last line of a long answer.";
        const START: &str = "It starts here.";
        let (_d, ws) = project();
        let mut f = feed::load_for_write(&ws);
        let middle: String = (0..40).map(|i| format!("Line {i} of it.\n\n")).collect();
        f.push(FeedItem::Agent { text: format!("{START}\n\n{middle}{LAST}"), streaming: false });
        f.push(FeedItem::User(UserItem::Text("Try again".into())));
        feed::save(&ws.root, &mut f).unwrap();
        let mut h = open(&ws, Mode::Beginner, egui::vec2(1280.0, 820.0));
        let id = feed::load(&ws).entries().rfind(|e| matches!(e.item, FeedItem::Agent { .. })).map(|e| e.id).unwrap();
        let root = ws.root.clone();
        h.state_mut().outline.goto = Some((root, id));
        h.run_steps(SETTLE);
        let whole = |h: &Harness<'static, CraftApp>| {
            let (mut starts, mut ends) = (0, 0);
            for n in h.query_all_by(|n| n.role() == Role::Label) {
                let said = n.accesskit_node().value().or_else(|| n.accesskit_node().label()).unwrap_or_default();
                starts += usize::from(said.contains(START));
                ends += usize::from(said.contains(LAST));
            }
            (starts, ends)
        };
        let before = whole(&h);
        for time in ["opened", "opened again"] {
            action(&h, START, "Open in its own window").focus();
            h.run_steps(2);
            h.key_press(Key::Enter);
            h.run_steps(SETTLE);
            assert_eq!(h.state().message_windows.len(), 1, "{time}: one window");
            let title = h.query_all_by_label_contains(" · Notes").count();
            assert_eq!(title, 1, "{time}: titled with who said it and the project");
            let close = h.get_by_label("Close this window").rect();
            assert!(h.ctx.content_rect().contains_rect(close), "{time}: its close button is in view");
            assert!(whole(&h).0 > before.0, "{time}: it shows the message");
            // Its end, scrolled to with the keyboard's bar.
            assert!(whole(&h).1 > before.1, "{time}: and all of it, before {before:?}, now {:?}", whole(&h));
        }
        h.key_press(Key::Escape);
        h.run_steps(SETTLE);
        assert!(h.state().message_windows.is_empty(), "Esc closes it");
        assert!(action(&h, START, "Open in its own window").is_focused(), "the keyboard is back where it was");
        h.key_press(Key::Enter);
        h.run_steps(SETTLE);
        h.state_mut().state.feed.clear();
        h.run_steps(2);
        h.get_by_label("This message is no longer in the conversation.");
        assert_eq!(whole(&h), (0, 0), "no stale words");
    }

    /// The commands act on the message the keyboard is in, and say so when it is in none.
    #[test]
    fn copy_and_open_are_commands_that_act_on_the_focused_message() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Beginner, egui::vec2(1280.0, 820.0));
        fn run(h: &mut Harness<'static, CraftApp>, command: &str) -> bool {
            let m = Modifiers::COMMAND;
            h.event(Event::ModifiersChanged(m));
            for pressed in [true, false] {
                h.event(Event::Key { key: Key::K, physical_key: None, pressed, repeat: false, modifiers: m });
            }
            h.event(Event::ModifiersChanged(Modifiers::NONE));
            h.run_steps(4);
            assert!(h.state().state.palette.open);
            h.state_mut().state.palette.query = command.into();
            h.run_steps(3);
            // Straight into the frame: a key press is two frames, and only the last one's output is kept.
            h.input_mut().events.push(Event::Key { key: Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Modifiers::NONE });
            let mut copied = false;
            for _ in 0..4 {
                h.run_steps(1);
                copied |=
                    h.output().platform_output.commands.iter().any(|c| matches!(c, egui::OutputCommand::CopyText(t) if *t == format!("Reply {}.", PAIRS - 1)));
            }
            copied
        }
        assert!(!run(&mut h, "Copy this message"));
        assert!(h.query_by_label_contains("Move the keyboard to a message first").is_some(), "in none, it says how");
        let words = format!("Reply {}.", PAIRS - 1);
        star_of(&h, &words).focus();
        h.run_steps(2);
        assert!(run(&mut h, "Copy this message"), "its words are copied");
        star_of(&h, &words).focus();
        h.run_steps(2);
        run(&mut h, "Open this message in its own window");
        assert_eq!(h.state().message_windows.len(), 1);
        h.get_by_label_contains(" · Notes");
    }

    /// In the smallest window and at 200% a message's actions stay clear of its words, of each
    /// other and of the feed's edges: beside it, or on the line over it.
    #[test]
    fn a_messages_actions_never_cover_its_words() {
        let long = "word ".repeat(60);
        let long = long.trim();
        for (size, zoom) in [((1280.0, 820.0), 1.0), ((760.0, 520.0), 1.0), ((1280.0, 820.0), 2.0), ((760.0, 520.0), 2.0)] {
            for mine in [true, false] {
                let (_d, ws) = project();
                let mut f = feed::load_for_write(&ws);
                f.push(if mine { FeedItem::User(UserItem::Text(long.into())) } else { FeedItem::Agent { text: long.into(), streaming: false } });
                feed::save(&ws.root, &mut f).unwrap();
                let mut h = open(&ws, Mode::Beginner, egui::vec2(size.0, size.1));
                h.ctx.set_zoom_factor(zoom);
                h.run_steps(SETTLE);
                let case = format!("{size:?} at {zoom}x, {}", if mine { "the person's" } else { "the builder's" });
                let words = h
                    .query_all_by(|n| n.role() == Role::Label && (n.value().as_deref() == Some(long) || n.label().as_deref() == Some(long)))
                    .map(|n| n.rect())
                    .max_by(|a, b| a.bottom().total_cmp(&b.bottom()))
                    .expect("the message");
                let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
                let buttons = ACTIONS.map(|a| {
                    h.query_all_by_role_and_label(Role::Button, a)
                        .map(|n| n.rect())
                        .min_by(|a, b| (a.top() - words.top()).abs().total_cmp(&(b.top() - words.top()).abs()))
                        .expect("the action")
                });
                for (a, b) in ACTIONS.iter().zip(buttons) {
                    assert!(!b.shrink(0.5).intersects(words), "{case}: {a} at {b:?} covers {words:?}");
                    assert!(b.left() >= feed.left() - 0.5 && b.right() <= feed.right() + 0.5, "{case}: {a} at {b:?} is outside {feed:?}");
                }
                assert!(buttons.windows(2).all(|two| two[0].right() <= two[1].left() + 0.5), "{case}: the actions overlap: {buttons:?}");
            }
        }
    }

    // ---- selecting messages, and saved selections ---------------------------------------------

    use craft_anything_engine::workspace::follow_ups::AddedBy;
    use craft_anything_engine::workspace::selections;

    const ROOMY: egui::Vec2 = egui::vec2(1280.0, 820.0);

    /// The saved number of the message that says `words`.
    fn number(ws: &Workspace, words: &str) -> u64 {
        let f = feed::load(ws);
        let said = |i: &FeedItem| match i {
            FeedItem::User(u) => u.text() == words,
            FeedItem::Agent { text, .. } => text == words,
            _ => false,
        };
        f.entries().find(|e| said(e.item)).and_then(|e| e.id.number()).expect("the message was saved")
    }

    /// The checkbox of the message that says `words`.
    fn tick<'a>(h: &'a Harness<'static, CraftApp>, words: &'a str) -> egui_kittest::Node<'a> {
        h.get_by(move |n| n.role() == Role::CheckBox && n.label().is_some_and(|l| l.strip_prefix("Select: ") == Some(words)))
    }

    fn checked(h: &Harness<'static, CraftApp>, words: &str) -> bool {
        tick(h, words).accesskit_node().toggled() == Some(Toggled::True)
    }

    /// The numbers ticked, in order.
    fn ticked(h: &Harness<'static, CraftApp>) -> Option<Vec<u64>> {
        let mut n: Vec<u64> = h.state().selecting.as_ref()?.ticked.iter().copied().collect();
        n.sort_unstable();
        Some(n)
    }

    /// Whether the bar says `n` are selected.
    fn bar_says(h: &Harness<'static, CraftApp>, n: usize) -> bool {
        let words = format!("{n} selected");
        h.query_by(|node| {
            node.role() == Role::Label && node.live() == egui::accesskit::Live::Off && node.value().or_else(|| node.label()).as_deref() == Some(&words)
        })
        .is_some()
    }

    fn press(h: &mut Harness<'static, CraftApp>, key: Key) {
        h.key_press(key);
        h.run_steps(SETTLE);
    }

    /// Start selecting with the message that says `words`, from its Select button.
    fn select(h: &mut Harness<'static, CraftApp>, words: &str) {
        action(h, words, "Select this message").click();
        h.run_steps(SETTLE);
    }

    fn click(h: &mut Harness<'static, CraftApp>, name: &str) {
        h.get_by_role_and_label(Role::Button, name).click();
        h.run_steps(SETTLE);
    }

    /// The person's bubble around `words`, brought into view.
    fn bubble(h: &mut Harness<'static, CraftApp>, words: &str) -> egui::Rect {
        page_until(h, words, |h| h.query_by(|n| n.role() == Role::Label && n.value().as_deref() == Some(words)).is_some());
        h.get_by(|n| n.role() == Role::Label && n.value().as_deref() == Some(words)).scroll_to_me();
        h.run_steps(SETTLE);
        let shapes = &h.output().shapes;
        let text = shapes.iter().find_map(|s| match &s.shape {
            egui::Shape::Text(t) if t.galley.text() == words => Some(t.galley.rect.translate(t.pos.to_vec2())),
            _ => None,
        });
        let text = text.expect("the message is painted");
        let around = shapes.iter().filter_map(|s| match &s.shape {
            egui::Shape::Rect(r) if r.fill.a() > 0 && r.rect.contains_rect(text) => Some(r.rect),
            _ => None,
        });
        around.min_by(|a, b| a.area().total_cmp(&b.area())).expect("its bubble")
    }

    /// While messages are selected every checkbox is on one vertical, left of every message and
    /// level with its first line, however wide the message is and whoever said it; what can't be
    /// selected has none and makes room too. The person's bubbles keep their right edge.
    #[test]
    fn the_checkboxes_are_one_column_left_of_every_message() {
        let (_d, ws) = project();
        let long = "word ".repeat(60).trim().to_string();
        let mut f = feed::load_for_write(&ws);
        f.push(FeedItem::User(UserItem::Text(long.clone())));
        f.push(FeedItem::Error { message: "npm couldn't install lodash.".into(), remediation: None, log: None });
        f.push(FeedItem::Agent { text: format!("Reply {long}"), streaming: false });
        f.push(FeedItem::User(UserItem::Text("Try again".into())));
        feed::save(&ws.root, &mut f).unwrap();
        for (size, zoom) in [(ROOMY, 1.0), (egui::vec2(760.0, 520.0), 1.0), (egui::vec2(760.0, 520.0), 2.0)] {
            let case = format!("{size:?} at {zoom}x");
            let mut h = open(&ws, Mode::Beginner, size);
            h.ctx.set_zoom_factor(zoom);
            h.run_steps(SETTLE);
            let before = [long.as_str(), "Try again"].map(|w| bubble(&mut h, w));
            let error = |h: &mut Harness<'static, CraftApp>| {
                page_to(h, "npm couldn't install lodash.");
                h.get_by_label("npm couldn't install lodash.").rect().left()
            };
            let error_before = error(&mut h);
            bubble(&mut h, "Try again");
            action(&h, "Try again", "Select this message").focus();
            h.run_steps(2);
            press(&mut h, Key::Enter);
            let after = [long.as_str(), "Try again"].map(|w| bubble(&mut h, w));
            for (b, a) in before.iter().zip(&after) {
                assert!((b.right() - a.right()).abs() < 0.5, "{case}: a bubble's right edge went from {b:?} to {a:?}");
            }
            let named = |n: &egui_kittest::kittest::AccessKitNode<'_>| n.role() == Role::CheckBox && n.label().is_some_and(|l| l.starts_with("Select: "));
            // Of every message, page by page to the first one.
            let mut boxes = std::collections::BTreeMap::new();
            page_feed(&mut h, Key::End);
            for _ in 0..200 {
                let here: Vec<_> = h.query_all_by(named).map(|n| (n.accesskit_node().label().unwrap_or_default(), n.rect())).collect();
                let labels: std::collections::BTreeSet<_> = here.iter().map(|(label, _)| label).collect();
                assert_eq!(labels.len(), here.len(), "{case}: no message has two: {here:?}");
                boxes.extend(here);
                if boxes.contains_key("Select: Make a notes app") {
                    break;
                }
                page_feed(&mut h, Key::PageUp);
            }
            assert_eq!(boxes.len(), 2 * PAIRS + 5, "{case}: one for each message, and for nothing else");
            let boxes: Vec<egui::Rect> = boxes.into_values().collect();
            let left = boxes[0].left();
            assert!(boxes.iter().all(|r| (r.left() - left).abs() < 0.1), "{case}: {boxes:?}");
            let column = boxes[0].right();
            assert!(after.iter().all(|r| r.left() >= column), "{case}: {after:?} are right of {column}");
            let error = error(&mut h);
            assert!(error > error_before && error >= column, "{case}: what has no checkbox makes room too");
            let reply = format!("Reply {long}");
            let named = |h: &Harness<'static, CraftApp>, start: &str| {
                h.get_by(|n| n.role() == Role::CheckBox && n.label().is_some_and(|l| l.starts_with(start))).rect()
            };
            for (words, name) in [(long.as_str(), "Select: word"), (reply.as_str(), "Select: Reply word"), ("Try again", "Select: Try again")] {
                let says = |n: &egui_kittest::kittest::AccessKitNode<'_>| n.role() == Role::Label && n.value().or_else(|| n.label()).as_deref() == Some(words);
                page_until(&mut h, name, |h| h.query_by(says).is_some());
                let (said, check) = (h.get_by(says).rect(), named(&h, name));
                assert!(said.left() >= column, "{case}: {name}: {said:?} is right of {column}");
                assert!(
                    check.center().y > said.top() && check.center().y < said.top() + check.height(),
                    "{case}: {name} at {check:?} is level with the first line of {said:?}"
                );
            }
        }
    }

    /// A ticked message has a highlight over its whole row, right of the checkboxes: around who
    /// said it and its words, clear of its neighbours', as wide for a short message as for a long
    /// one. An unticked one has none, and ticking moves nothing.
    #[test]
    fn a_ticked_message_has_a_highlight_across_its_row() {
        let (_d, ws) = project();
        let (request, reply) = (format!("Request {}", PAIRS - 1), format!("Reply {}.", PAIRS - 1));
        // The accent wash that reaches from the conversation's left edge around `words`.
        let highlight = |h: &Harness<'static, CraftApp>, words: &str| {
            let (said, left) = (message(h, words), message(h, &reply).left());
            let wash = craft_anything_ui_egui::theme::Tokens::get(&h.ctx).accent_soft;
            h.output().shapes.iter().find_map(|s| match &s.shape {
                egui::Shape::Rect(r) if r.fill == wash && r.rect.contains_rect(said) && r.rect.left() <= left => Some(r.rect),
                _ => None,
            })
        };
        for (mode, size) in [(Mode::Beginner, ROOMY), (Mode::Experienced, ROOMY), (Mode::Beginner, egui::vec2(760.0, 520.0))] {
            let case = format!("{mode:?}, {size:?}");
            let mut h = open(&ws, mode, size);
            assert_eq!(highlight(&h, &request), None, "{case}: not selecting");
            let mut selecting = craft_anything_ui_egui::selecting::Selecting::default();
            selecting.root = h.state().workspace.as_ref().unwrap().root.clone();
            selecting.ticked.insert(number(&ws, &request));
            h.state_mut().selecting = Some(selecting);
            h.run_steps(SETTLE);
            assert_eq!(highlight(&h, &reply), None, "{case}: the reply isn't ticked");
            let unticked = message(&h, &reply);
            tick(&h, &reply).focus();
            h.run_steps(2);
            press(&mut h, Key::Space);
            assert_eq!(message(&h, &reply), unticked, "{case}: ticking moves nothing");
            let column = tick(&h, &reply).rect().right();
            let [mine, builders] = [&request, &reply].map(|w| highlight(&h, w).unwrap_or_else(|| panic!("{case}: {w} is ticked and has no highlight")));
            for r in [mine, builders] {
                assert!(r.left() >= column, "{case}: {r:?} is right of the checkboxes, that end at {column}");
            }
            assert_eq!(mine.x_range(), builders.x_range(), "{case}: as wide for both");
            assert!(mine.bottom() < builders.top(), "{case}: {mine:?} is clear of {builders:?}");
            let who = h.query_all_by_role_and_label(Role::Image, "Person").map(|n| n.rect()).max_by(|a, b| a.top().total_cmp(&b.top()));
            assert!(who.is_some_and(|r| mine.contains_rect(r)), "{case}: {mine:?} is around the speaker at {who:?}");
            assert!(bubble(&mut h, &request).width() < mine.width() / 2.0, "{case}: the bubble is still its own");
            press(&mut h, Key::Space);
            assert_eq!(highlight(&h, &reply), None, "{case}: unticked again");
        }
    }

    /// The column slides in when selecting starts and out when it ends, over more than one frame,
    /// and is there at once with Reduce motion; the message pressed stays at its height throughout,
    /// though the longer ones over it wrap differently.
    #[test]
    fn the_checkboxes_slide_in_and_out_and_reduce_motion_shows_them_at_once() {
        use craft_anything_engine::settings::ReduceMotion;
        let (_d, ws) = project();
        let mut f = feed::load_for_write(&ws);
        for n in 50..90 {
            f.push(FeedItem::Agent { text: format!("Long {n} {}", "word ".repeat(n)), streaming: false });
        }
        f.push(FeedItem::User(UserItem::Text("Try again".into())));
        f.push(FeedItem::Agent { text: "Trying again.".into(), streaming: false });
        feed::save(&ws.root, &mut f).unwrap();
        for reduce in [false, true] {
            let mut h = Harness::builder().with_size(ROOMY).with_step_dt(0.02).build_eframe(move |cc| {
                CraftApp::setup_context(&cc.egui_ctx);
                let mut app = demo::app(demo::engine(Mode::Beginner, true));
                app.settings.reduce_motion = if reduce { ReduceMotion::On } else { ReduceMotion::Off };
                app
            });
            h.run_steps(2);
            h.state_mut().open_workspace(ws.clone());
            assert!(wait_for_user(&mut h, "Make a notes app"));
            h.run_steps(60);
            let at = message(&h, "Try again").top();
            // The builder's words' left edge on each frame from here on, until nothing moves.
            let slide = |h: &mut Harness<'static, CraftApp>| {
                let mut lefts = vec![message(h, "Trying again.").left()];
                for _ in 0..40 {
                    h.step();
                    let now = message(h, "Try again").top();
                    assert!((now - at).abs() < 1.0, "reduced {reduce}: the message pressed went from {at} to {now}");
                    lefts.push(message(h, "Trying again.").left());
                }
                lefts.dedup();
                lefts
            };
            action(&h, "Try again", "Select this message").click();
            let coming = slide(&mut h);
            assert!(checked(&h, "Try again"));
            h.key_press(Key::Escape);
            let mut going = slide(&mut h);
            assert_eq!(ticked(&h), None);
            going.reverse();
            for (way, lefts) in [("in", &coming), ("out", &going)] {
                assert!(lefts.is_sorted() && lefts.len() >= 2, "{way}, reduced {reduce}: {lefts:?}");
                assert_eq!(lefts.len() == 2, reduce, "{way}: at once only with Reduce motion: {lefts:?}");
            }
            assert_eq!(coming.first(), going.first(), "back where it was");
        }
    }

    /// A message's Select button puts a checkbox on every saved message, its own ticked, left of the
    /// messages, which stay at their height. Space ticks and unticks, Tab goes to the next
    /// message's, the bar keeps count, and Esc stops with the keyboard back on the message.
    #[test]
    fn selecting_starts_from_a_message_and_the_keyboard_does_all_of_it() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        let (request, reply) = (format!("Request {}", PAIRS - 1), format!("Reply {}.", PAIRS - 1));
        let places = |h: &Harness<'static, CraftApp>| [message(h, &request), message(h, &reply)];
        let before = places(&h);
        select(&mut h, &request);
        let [mine, builders] = places(&h);
        assert_eq!(mine, before[0], "the person's message keeps its place, at the right");
        assert_eq!(builders.top(), before[1].top(), "the builder's keeps its height");
        for (words, said) in [(&request, mine), (&reply, builders)] {
            let check = tick(&h, words).rect();
            assert!(check.right() <= said.left() && said.y_range().contains(check.center().y), "{words} at {said:?} has its checkbox at {check:?}");
        }
        assert!(h.query_by_role_and_label(Role::Button, "Select this message").is_none(), "the checkboxes have the place of Select");
        assert!(checked(&h, &request) && !checked(&h, &reply), "only the message pressed is ticked");
        assert!(painted(&h, tick(&h, &reply).rect().expand(2.0)), "a checkbox shows without the pointer over it");
        assert!(bar_says(&h, 1));
        let said = |h: &Harness<'static, CraftApp>, words: &str| {
            h.query_by(|n| n.live() == egui::accesskit::Live::Polite && n.label().or_else(|| n.value()).is_some_and(|s| s.contains(words))).is_some()
        };
        assert!(said(&h, "Selecting messages: 1 selected"), "starting is said");
        tick(&h, &request).focus();
        h.run_steps(2);
        press(&mut h, Key::Tab);
        assert!(tick(&h, &reply).is_focused(), "Tab goes to the next message's checkbox");
        press(&mut h, Key::Space);
        assert!(checked(&h, &reply) && bar_says(&h, 2), "Space ticks it");
        assert!(said(&h, "2 selected"), "the count is said");
        press(&mut h, Key::Space);
        assert!(!checked(&h, &reply) && bar_says(&h, 1), "and unticks it");
        press(&mut h, Key::Escape);
        assert_eq!(ticked(&h), None, "Esc stops");
        assert!(said(&h, "Stopped selecting"), "stopping is said");
        assert!(action(&h, &reply, "Select this message").is_focused(), "the keyboard is on the message it was in");
        assert_eq!(places(&h), before, "still nothing moved");
    }

    /// Shift+click ticks every message from the last one pressed to this one; what is between them
    /// and isn't a message isn't counted.
    #[test]
    fn shift_click_selects_the_messages_between() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        select(&mut h, &format!("Reply {}.", PAIRS - 3));
        let last = format!("Request {}", PAIRS - 1);
        h.event(Event::ModifiersChanged(Modifiers::SHIFT));
        tick(&h, &last).click_modifiers(Modifiers::SHIFT);
        h.run_steps(2);
        h.event(Event::ModifiersChanged(Modifiers::NONE));
        h.run_steps(SETTLE);
        let between = [format!("Reply {}.", PAIRS - 3), format!("Request {}", PAIRS - 2), format!("Reply {}.", PAIRS - 2), last];
        assert_eq!(ticked(&h), Some(between.iter().map(|w| number(&ws, w)).collect()));
        assert!(bar_says(&h, between.len()));
    }

    /// Another project's page stops selecting: the numbers ticked are this conversation's.
    #[test]
    fn selecting_stops_on_another_projects_page() {
        let (_d, ws) = project();
        let (_other, other) = project();
        let reply = format!("Reply {}.", PAIRS - 1);
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        select(&mut h, &reply);
        h.state_mut().open_workspace(other);
        h.run_steps(SETTLE);
        assert_eq!(ticked(&h), None);
    }

    /// Messages that aren't next to each other are saved under the name asked for, listed under
    /// Saved, and open in one window with only them, in order, the ones between counted. Esc in the
    /// name's dialog goes back to the messages, still ticked.
    #[test]
    fn messages_apart_are_saved_listed_and_open_in_order_with_what_is_between_marked() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        let (first, second) = (format!("Request {}", PAIRS - 3), format!("Reply {}.", PAIRS - 1));
        // Picked last to first: the conversation's order is kept, not the picking's.
        select(&mut h, &second);
        tick(&h, &first).click();
        h.run_steps(SETTLE);
        click(&mut h, "Save selection…");
        assert_eq!(h.state().state.rename_input, first, "the first message's words are offered");
        assert!(h.get_by_role_and_label(Role::TextInput, "Selection name").is_focused());
        press(&mut h, Key::Escape);
        assert!(h.state().state.modal.is_none() && ticked(&h).is_some_and(|t| t.len() == 2), "Esc only backs out of the name");
        assert!(h.get_by_role_and_label(Role::Button, "Save selection…").is_focused(), "to the button that asked");
        click(&mut h, "Save selection…");
        h.state_mut().state.rename_input = "Kept apart".into();
        h.run_steps(2);
        press(&mut h, Key::Enter);
        assert!(wait(&mut h, |_| selections::read(&ws.root).is_ok_and(|s| s.len() == 1)), "it was saved");
        h.run_steps(SETTLE);
        let saved = selections::read(&ws.root).unwrap().remove(0);
        assert_eq!((saved.name.as_str(), saved.messages), ("Kept apart", vec![number(&ws, &first), number(&ws, &second)]));
        assert_eq!(ticked(&h), None, "saving is the end of selecting");
        saved_tab(&mut h);
        let row = h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with("Kept apart, 2 messages")));
        row.focus();
        h.run_steps(2);
        let before: Vec<_> = h.query_all_by(|n| n.role() == Role::Label).map(|n| n.accesskit_node().id()).collect();
        press(&mut h, Key::Enter);
        assert_eq!(h.state().message_windows.len(), 1);
        h.get_by_label("Kept apart · Notes");
        // What is new on the screen: the conversation behind the window has these words too.
        let mut words: Vec<(f32, String)> = h
            .query_all_by(|n| n.role() == Role::Label && !before.contains(&n.id()))
            .filter_map(|n| Some((n.rect().top(), n.accesskit_node().value().or_else(|| n.accesskit_node().label())?)))
            .filter(|(_, w)| w.starts_with("Request ") || w.starts_with("Reply ") || w.contains("not in this selection"))
            .collect();
        words.sort_by(|a, b| a.0.total_cmp(&b.0));
        let words: Vec<String> = words.into_iter().map(|(_, w)| w).collect();
        // Between them: the first's reply, the next pair and the last request.
        assert_eq!(words, [first, "4 messages not in this selection".into(), second]);
    }

    /// Presses and lets go of the pointer at `pos`, once it has been there a frame.
    fn press_at(h: &mut Harness<'static, CraftApp>, pos: egui::Pos2, modifiers: Modifiers) {
        h.event(Event::ModifiersChanged(modifiers));
        h.event(Event::PointerMoved(pos));
        h.run_steps(2);
        for pressed in [true, false] {
            h.event(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers });
            h.run_steps(1);
        }
        h.event(Event::ModifiersChanged(Modifiers::NONE));
        h.run_steps(SETTLE);
    }

    /// Turns the wheel over the conversation by `by` points; more than 0 goes up.
    fn scroll(h: &mut Harness<'static, CraftApp>, by: f32) {
        let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
        h.event(Event::PointerMoved(feed.center()));
        h.event(Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, by),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: Modifiers::NONE,
        });
        h.run_steps(SETTLE);
    }

    /// Whether some text is selected in the conversation.
    fn text_selected(h: &Harness<'static, CraftApp>) -> bool {
        h.ctx.plugin_opt::<egui::text_selection::LabelSelectionState>().is_some_and(|p| p.lock().has_selection())
    }

    /// While messages are selected a click anywhere on one does what its checkbox does: on its
    /// words, in its bubble, on who said it, in the empty room beside it. With Shift it ticks the
    /// messages between, and selects no text. Before selecting starts, a click ticks nothing.
    #[test]
    fn a_click_anywhere_on_a_message_ticks_it_as_its_checkbox_does() {
        let (_d, ws) = project();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        let (request, reply) = (format!("Request {}", PAIRS - 1), format!("Reply {}.", PAIRS - 1));
        let at = message(&h, &reply).center();
        press_at(&mut h, at, Modifiers::NONE);
        assert_eq!(ticked(&h), None, "not selecting: a click is only a click");
        select(&mut h, &reply);
        let words = message(&h, &request);
        let bubble = bubble(&mut h, &request);
        let left = message(&h, &reply).left();
        let who = h.query_all_by_role_and_label(Role::Image, "Person").map(|n| n.rect()).max_by(|a, b| a.top().total_cmp(&b.top())).unwrap();
        let places = [
            ("its words", &request, words.center()),
            ("the edge of its bubble", &request, bubble.left_center() + egui::vec2(4.0, 0.0)),
            ("the empty room left of its bubble", &request, egui::pos2(left + 60.0, words.center().y)),
            ("who said it", &request, who.center()),
            ("the builder's words", &reply, message(&h, &reply).center()),
            ("the empty room right of the builder's words", &reply, egui::pos2(words.center().x - 200.0, message(&h, &reply).center().y)),
        ];
        for (place, which, at) in places {
            let before = checked(&h, which);
            press_at(&mut h, at, Modifiers::NONE);
            assert_eq!(checked(&h, which), !before, "{place}, at {at:?}: ticks or unticks it");
            press_at(&mut h, at, Modifiers::NONE);
            assert_eq!(checked(&h, which), before, "{place}: and back");
        }
        // From the last one clicked to this one, by its words.
        let [last, from] = [message(&h, &reply), message(&h, &format!("Reply {}.", PAIRS - 3))].map(|r| r.center());
        press_at(&mut h, last, Modifiers::NONE);
        press_at(&mut h, last, Modifiers::NONE);
        press_at(&mut h, from, Modifiers::SHIFT);
        assert_eq!(ticked(&h).map(|t| t.len()), Some(5), "the messages between are ticked");
        assert!(!text_selected(&h), "and no text is selected across them");
    }

    /// Selecting messages leaves what is on a message as it was: a drag over its words selects them,
    /// its own buttons do what they do, and neither ticks it. The pointer shows where a click
    /// ticks: a hand and a tint across the row, and neither over a button.
    #[test]
    fn what_is_on_a_message_keeps_its_own_click_while_selecting() {
        let (_d, ws) = project();
        let mut f = feed::load_for_write(&ws);
        let long: String = (0..40).map(|i| format!("Line {i} of it.\n\n")).collect();
        f.push(FeedItem::Agent { text: long, streaming: false });
        f.push(FeedItem::User(UserItem::Text("Try again".into())));
        feed::save(&ws.root, &mut f).unwrap();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        select(&mut h, "Try again");
        let one = ticked(&h);
        assert_eq!(one.as_ref().map(Vec::len), Some(1));

        let copy = action(&h, "Try again", "Copy the message").rect().center();
        press_at(&mut h, copy, Modifiers::NONE);
        assert_eq!(ticked(&h), one, "Copy only copies");
        assert_ne!(h.output().platform_output.cursor_icon, egui::CursorIcon::Text);
        let more = h.get_by_role_and_label(Role::Button, "Show more").rect().center();
        press_at(&mut h, more, Modifiers::NONE);
        assert_eq!(ticked(&h), one, "Show more only shows more");
        assert!(h.query_by_role_and_label(Role::Button, "Show less").is_some(), "and does show more");

        bubble(&mut h, "Try again");
        // How many fills lie across its row: the page's, a ticked message's, and the pointer's.
        let fills = |h: &Harness<'static, CraftApp>| {
            let said = message(h, "Try again");
            let across = |r: &egui::epaint::RectShape| r.fill.a() > 0 && r.rect.contains_rect(said) && r.rect.width() > said.width() * 3.0;
            h.output().shapes.iter().filter(|s| matches!(&s.shape, egui::Shape::Rect(r) if across(r))).count()
        };
        h.hover_at(egui::pos2(2.0, 2.0));
        h.run_steps(SETTLE);
        let apart = fills(&h);
        let words = message(&h, "Try again");
        h.hover_at(words.center());
        h.run_steps(SETTLE);
        assert_eq!(h.output().platform_output.cursor_icon, egui::CursorIcon::PointingHand, "a click ticks it");
        assert!(fills(&h) > apart, "and its row shows it");
        h.hover_at(egui::pos2(2.0, 2.0));
        h.run_steps(SETTLE);
        assert_eq!(fills(&h), apart, "only under the pointer");

        let ends = [words.left_center() + egui::vec2(2.0, 0.0), words.right_center() - egui::vec2(2.0, 0.0)];
        h.hover_at(ends[0]);
        h.run_steps(1);
        h.event(Event::PointerButton { pos: ends[0], button: egui::PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
        h.run_steps(1);
        h.event(Event::PointerMoved(ends[0].lerp(ends[1], 0.5)));
        h.run_steps(1);
        h.event(Event::PointerMoved(ends[1]));
        h.run_steps(1);
        h.event(Event::PointerButton { pos: ends[1], button: egui::PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
        h.run_steps(SETTLE);
        assert_eq!(ticked(&h), one, "a drag over the words isn't a click");
        assert!(text_selected(&h), "it selects them");
    }

    /// The rows with the wash and the bar of a located message, top to bottom: the wash across the
    /// row, and whether a bar is on its left edge.
    fn located(h: &Harness<'static, CraftApp>) -> Vec<(egui::Rect, bool)> {
        let t = craft_anything_ui_egui::theme::Tokens::get(&h.ctx);
        let filled = |colour: egui::Color32| {
            let rect = move |s: &egui::epaint::ClippedShape| match &s.shape {
                egui::Shape::Rect(r) if r.fill == colour => Some(r.rect),
                _ => None,
            };
            h.output().shapes.iter().filter_map(rect).collect::<Vec<_>>()
        };
        let bars = filled(t.located);
        let mut rows: Vec<_> =
            filled(t.located_soft).into_iter().map(|r| (r, bars.iter().any(|b| r.contains_rect(*b) && b.right() < r.left() + r.width() * 0.05))).collect();
        rows.sort_by(|a, b| a.0.top().total_cmp(&b.0.top()));
        rows
    }

    /// A saved selection's Show brings its messages into view, the first with the keyboard, and
    /// highlights them and no others, ticking nothing. It is said, the highlight stays while the
    /// conversation is scrolled, and a click there or Esc ends it, still on the project's page.
    #[test]
    fn showing_a_saved_selection_highlights_its_messages_and_ticks_nothing() {
        let (_d, ws) = project();
        let picked = ["Make a notes app", "Request 0"];
        selections::save(&ws, "Beginnings", &picked.map(|w| number(&ws, w)), AddedBy::Person).unwrap();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        saved_tab(&mut h);
        assert_eq!(located(&h), [], "nothing is highlighted before");
        for end in ["a click", "Esc"] {
            click(&mut h, LOCATE);
            assert_eq!(ticked(&h), None, "{end}: nothing is ticked");
            let checkbox = |n: &egui_kittest::kittest::AccessKitNode<'_>| n.role() == Role::CheckBox && n.label().is_some_and(|l| l.starts_with("Select: "));
            assert!(h.query_by(checkbox).is_none(), "{end}: messages aren't being selected");
            at_the_first_message(&h, end);
            let rows = located(&h);
            assert_eq!(rows.len(), picked.len(), "{end}: each of its messages, and no other: {rows:?}");
            for (words, (row, bar)) in picked.iter().zip(&rows) {
                assert!(row.contains_rect(message(&h, words)), "{end}: {words} is highlighted, at {row:?}");
                assert!(bar, "{end}: not by colour alone");
            }
            let said = |n: &egui_kittest::kittest::AccessKitNode<'_>| {
                n.live() == egui::accesskit::Live::Polite && n.label().or_else(|| n.value()).as_deref() == Some("Showing 2 messages from Beginnings")
            };
            assert!(h.query_by(said).is_some(), "{end}: it is said");
            scroll(&mut h, -30.0);
            assert!(!located(&h).is_empty(), "{end}: it stays while the conversation is scrolled");
            match end {
                "Esc" => press(&mut h, Key::Escape),
                _ => {
                    let at = message(&h, "Request 0").center();
                    press_at(&mut h, at, Modifiers::NONE);
                }
            }
            assert_eq!(located(&h), [], "{end} ends it");
            assert_eq!(h.state().state.screen, Screen::Project, "{end}: and nothing else");
        }
    }

    /// Shown while other messages are being selected, a saved selection's are highlighted and the
    /// ticks stay. One that is both has the wash of a ticked message and the bar of a located one.
    #[test]
    fn showing_a_saved_selection_leaves_the_ticks_alone() {
        let (_d, ws) = project();
        selections::save(&ws, "Beginnings", &["Make a notes app", "Request 0"].map(|w| number(&ws, w)), AddedBy::Person).unwrap();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        saved_tab(&mut h);
        select(&mut h, &format!("Reply {}.", PAIRS - 1));
        scroll(&mut h, 5000.0);
        tick(&h, "Request 0").click();
        h.run_steps(SETTLE);
        let before = ticked(&h);
        assert_eq!(before.as_ref().map(Vec::len), Some(2));
        click(&mut h, LOCATE);
        assert_eq!(ticked(&h), before);
        let rows = located(&h);
        assert!(rows.len() == 1 && rows[0].0.contains_rect(message(&h, "Make a notes app")), "one wash only on the one that is both: {rows:?}");
        let both = message(&h, "Request 0");
        let bar = craft_anything_ui_egui::theme::Tokens::get(&h.ctx).located;
        let marked = h.output().shapes.iter().any(|s| matches!(&s.shape, egui::Shape::Rect(r) if r.fill == bar && r.rect.y_range().contains(both.center().y)));
        assert!(marked, "and it still has the bar");
    }

    /// A window lays its messages out as the conversation does: the person's in the same bubble at
    /// the right, the builder's on the page from the left, several messages or one.
    #[test]
    fn a_message_window_lays_messages_out_as_the_conversation_does() {
        use craft_anything_ui_egui::message_window;
        let (_d, ws) = project();
        let (request, reply) = (format!("Request {}", PAIRS - 1), format!("Reply {}.", PAIRS - 1));
        selections::save(&ws, "Both", &[number(&ws, &request), number(&ws, &reply)], AddedBy::Person).unwrap();
        for several in [true, false] {
            let mut h = open(&ws, Mode::Beginner, ROOMY);
            saved_tab(&mut h);
            // Out of the conversation's view, so what is painted is the window's.
            scroll(&mut h, 5000.0);
            let feed_width = h.get_by_role_and_label(Role::Group, "Conversation").rect().width();
            let place = |h: &Harness<'static, CraftApp>, words: &str| {
                let found = h.output().shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text() == words => Some(t.galley.rect.translate(t.pos.to_vec2())),
                    _ => None,
                });
                found.filter(|r| r.is_positive())
            };
            let bubble_of = |h: &Harness<'static, CraftApp>, words: egui::Rect| {
                // A window's frame comes with its shadow.
                let parts = h.output().shapes.iter().flat_map(|s| if let egui::Shape::Vec(all) = &s.shape { &all[..] } else { std::slice::from_ref(&s.shape) });
                let bubbles = parts.filter_map(|s| match s {
                    egui::Shape::Rect(r) if r.rect.contains_rect(words) && r.fill.a() > 0 => Some((r.rect, r.fill)),
                    _ => None,
                });
                bubbles.min_by(|a, b| a.0.area().total_cmp(&b.0.area())).expect("something is behind the words")
            };
            // The first request's bubble, in the conversation.
            let (_, blue) = bubble_of(&h, place(&h, "Make a notes app").expect("the conversation's first message"));
            if several {
                h.get_by(|n| n.role() == Role::ListItem && n.label().is_some_and(|l| l.starts_with("Both"))).focus();
                h.run_steps(2);
                press(&mut h, Key::Enter);
            } else {
                let id = h.state().state.feed.entries().find(|e| e.id.number() == Some(number(&ws, &request))).map(|e| e.id).unwrap();
                let ctx = h.ctx.clone();
                message_window::open(h.state_mut(), &ctx, &id);
                h.run_steps(SETTLE);
            }
            let mine = place(&h, &request).expect("the person's message is in the window");
            let page = bubble_of(&h, mine.union(h.get_by_label("Close this window").rect())).0;
            assert!(page.width() < feed_width, "several {several}: {page:?} is the window, not what is under it");
            let (bubble, fill) = bubble_of(&h, mine);
            assert_eq!(fill, blue, "several {several}: the conversation's bubble");
            assert!(bubble.width() < page.width() / 2.0 && bubble.left() > page.center().x, "several {several}: {bubble:?} is at the right of {page:?}");
            if several {
                let builders = place(&h, &reply).expect("the builder's message is in the window");
                assert!(builders.left() < page.left() + page.width() * 0.1, "{builders:?} starts at the left of {page:?}");
                assert_ne!(bubble_of(&h, builders).1, blue, "and has no bubble");
                // Each message's own buttons, clear of its words.
                let buttons: Vec<_> = h.query_all_by_role_and_label(Role::Button, SHOW).map(|n| n.rect()).filter(|r| page.contains_rect(*r)).collect();
                assert_eq!(buttons.len(), 2, "one for each message: {buttons:?}");
                assert!(buttons.iter().all(|r| !r.intersects(bubble) && !r.intersects(builders)), "{buttons:?}, {bubble:?}, {builders:?}");
            }
        }
    }

    /// "Select its messages again" ticks exactly a selection's messages and brings the first into
    /// view; saving then changes that selection, and "Save as new" keeps it and adds one.
    #[test]
    fn a_saved_selection_is_ticked_again_changed_and_saved_over_or_beside() {
        let (_d, ws) = project();
        let picked: Vec<u64> = ["Make a notes app", "Reply 1."].map(|w| number(&ws, w)).to_vec();
        selections::save(&ws, "Beginnings", &picked, AddedBy::Person).unwrap();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        saved_tab(&mut h);
        click(&mut h, CHANGE);
        assert_eq!(ticked(&h).as_ref(), Some(&picked), "exactly its messages");
        let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
        assert!(feed.contains_rect(message(&h, "Make a notes app")), "the first is in view");
        for (button, kept, all) in [("Update", 3, 1), ("Save as new", 2, 2)] {
            if ticked(&h).is_none() {
                click(&mut h, CHANGE);
            }
            tick(&h, "Starting with the list.").click();
            h.run_steps(SETTLE);
            click(&mut h, "Save selection…");
            assert_eq!(h.state().state.rename_input, "Beginnings", "its own name is offered");
            click(&mut h, button);
            assert!(wait(&mut h, |app| app.selecting.is_none()), "{button}: saved");
            h.run_steps(SETTLE);
            let saved = selections::read(&ws.root).unwrap();
            assert_eq!((saved.len(), saved.last().unwrap().messages.len()), (all, kept), "{button}");
            assert_eq!(saved[0].messages.len(), 3, "{button}: the first one keeps what Update gave it");
        }
    }

    /// A selection renamed while its messages are being changed keeps its new name when they are
    /// saved over it.
    #[test]
    fn a_selection_renamed_while_it_is_changed_keeps_its_new_name() {
        let (_d, ws) = project();
        let was = selections::save(&ws, "Before", &[number(&ws, "Make a notes app")], AddedBy::Person).unwrap();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        saved_tab(&mut h);
        click(&mut h, CHANGE);
        click(&mut h, "Rename this selection…");
        h.state_mut().state.rename_input = "After".into();
        h.run_steps(2);
        press(&mut h, Key::Enter);
        assert!(wait(&mut h, |_| selections::read(&ws.root).unwrap()[0].name == "After"));
        h.run_steps(SETTLE);
        assert!(h.query_by_label("from After").is_some(), "the bar has its new name");
        tick(&h, "Starting with the list.").click();
        h.run_steps(SETTLE);
        click(&mut h, "Save selection…");
        assert_eq!(h.state().state.rename_input, "After", "and so has the dialog");
        click(&mut h, "Update");
        assert!(wait(&mut h, |app| app.selecting.is_none()), "saved");
        let now = selections::read(&ws.root).unwrap();
        assert_eq!((now.len(), now[0].id, now[0].name.as_str()), (1, was.id, "After"));
        assert!(now[0].messages.len() > was.messages.len());
    }

    /// The button named `button` in the row of the selection named `name`.
    fn row_button<'a>(h: &'a Harness<'static, CraftApp>, name: &str, button: &'a str) -> egui_kittest::Node<'a> {
        let row = row_starting(h, name);
        h.query_all_by_role_and_label(Role::Button, button).find(|n| row.contains_rect(n.rect())).expect("the row has the button")
    }

    /// Showing a selection to change it doesn't take the place of ticks that aren't saved: it says
    /// to save or cancel them. Once they are gone, or when none was changed, it does.
    #[test]
    fn showing_a_selection_keeps_ticks_that_are_not_saved() {
        let (_d, ws) = project();
        let (a, b) = (number(&ws, "Make a notes app"), number(&ws, "Starting with the list."));
        selections::save(&ws, "Alpha", &[a], AddedBy::Person).unwrap();
        selections::save(&ws, "Beta", &[b], AddedBy::Person).unwrap();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        saved_tab(&mut h);
        let show = |h: &mut Harness<'static, CraftApp>, name: &str| {
            row_button(h, name, CHANGE).click();
            h.run_steps(SETTLE);
        };
        let last = format!("Reply {}.", PAIRS - 1);
        select(&mut h, &last);
        show(&mut h, "Alpha");
        assert_eq!(ticked(&h), Some(vec![number(&ws, &last)]), "what was ticked still is");
        assert!(h.query_by_label_contains("Save or cancel the messages").is_some(), "it says why");
        click(&mut h, "Cancel");
        show(&mut h, "Alpha");
        assert_eq!(ticked(&h), Some(vec![a]));
        show(&mut h, "Beta");
        assert_eq!(ticked(&h), Some(vec![b]), "nothing was changed in the first, so nothing is lost");
        tick(&h, "Request 0").click();
        h.run_steps(SETTLE);
        let changed = Some(vec![b, number(&ws, "Request 0")]);
        assert_eq!(ticked(&h), changed);
        show(&mut h, "Alpha");
        assert_eq!(ticked(&h), changed, "changed, and not saved");
    }

    /// What the CLI or an agent stars, saves or changes while the project is open shows when the
    /// Saved tab is opened, and a selection shown to be changed has the messages it has by then.
    #[test]
    fn the_saved_tab_follows_changes_made_outside_the_app() {
        let (_d, ws) = project();
        let (a, b) = (number(&ws, "Make a notes app"), number(&ws, "Starting with the list."));
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        saved_tab(&mut h);
        assert!(h.query_by_label_contains("None saved yet.").is_some());
        h.get_by_role_and_label(Role::Tab, "Overview").click();
        h.run_steps(SETTLE);
        let saved = selections::save(&ws, "Outside", &[a], AddedBy::Agent).unwrap();
        stars::add(&ws, b).unwrap();
        saved_tab(&mut h);
        row_starting(&h, "Outside, 1 message");
        assert!(h.query_by_label_contains("No starred messages yet.").is_none(), "the star shows too");
        selections::edit(&ws, saved.id, None, Some(&[a, b]), AddedBy::Agent).unwrap();
        click(&mut h, CHANGE);
        assert_eq!(ticked(&h), Some(vec![a, b]), "as it is now, not as it was listed");
    }

    /// Saved from the keyboard, the keyboard goes to the message it was last in. When the save
    /// fails it goes back to the button that asked, once that can be pressed again.
    #[test]
    fn the_keyboard_has_a_place_after_a_save_and_after_one_that_failed() {
        let (_d, ws) = project();
        let reply = format!("Reply {}.", PAIRS - 1);
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        action(&h, &reply, "Select this message").focus();
        h.run_steps(2);
        press(&mut h, Key::Enter);
        let save = |h: &mut Harness<'static, CraftApp>| {
            h.get_by_role_and_label(Role::Button, "Save selection…").focus();
            h.run_steps(2);
            press(h, Key::Enter);
            // Held, so the save is on its way while the next frames are drawn.
            let lock = std::fs::File::create(ws.root.join("inbox/selections.lock")).unwrap();
            lock.lock().unwrap();
            press(h, Key::Enter);
            assert!(h.state().state.modal.is_none());
            lock
        };
        let file = ws.root.join(selections::SELECTIONS_FILE);
        let lock = save(&mut h);
        std::fs::write(&file, "{").unwrap();
        drop(lock);
        assert!(wait(&mut h, |app| app.state.toasts.iter().any(|(t, error)| *error && t.starts_with("The selection wasn't saved."))));
        h.run_steps(SETTLE);
        assert_eq!(ticked(&h).map(|t| t.len()), Some(1), "still ticked");
        assert!(h.get_by_role_and_label(Role::Button, "Save selection…").is_focused(), "back to the button that asked");
        std::fs::remove_file(&file).unwrap();
        drop(save(&mut h));
        assert!(wait(&mut h, |app| app.selecting.is_none()), "saved");
        h.run_steps(SETTLE);
        assert!(action(&h, &reply, "Select this message").is_focused(), "to the message it was last in");
    }

    /// Saved with the pointer alone, nothing had the keyboard to give it back to: it goes to the
    /// prompt box, not to the conversation as a whole, whose focus ring is a frame around the page.
    #[test]
    fn a_save_with_the_pointer_leaves_no_frame_around_the_conversation() {
        let (_d, ws) = project();
        for size in [ROOMY, egui::vec2(760.0, 520.0)] {
            let mut h = open(&ws, Mode::Beginner, size);
            select(&mut h, &format!("Reply {}.", PAIRS - 1));
            click(&mut h, "Save selection…");
            click(&mut h, "Save");
            assert!(wait(&mut h, |app| app.selecting.is_none()), "saved");
            let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
            // Also while the checkboxes slide out.
            for _ in 0..SETTLE {
                h.step();
                let framed = h.output().shapes.iter().any(|s| match &s.shape {
                    egui::Shape::Rect(r) => !r.stroke.is_empty() && feed.expand(4.0).contains_rect(r.rect) && r.rect.width() > feed.width() * 0.8,
                    _ => false,
                });
                assert!(!framed, "{size:?}: a frame around the conversation");
            }
            let now: Vec<_> = h.query_all_by(|n| n.is_focused()).map(|n| (n.accesskit_node().role(), n.accesskit_node().label().unwrap_or_default())).collect();
            assert!(matches!(&now[..], [(_, name)] if name == "Ask for a change"), "{size:?}: the keyboard is in the prompt box, not {now:?}");
        }
    }

    /// However a selection's Rename and Remove dialogs are closed, the keyboard goes back to the
    /// row's button that opened them.
    #[test]
    fn closing_a_selections_dialog_gives_the_keyboard_back_to_its_button() {
        let (_d, ws) = project();
        selections::save(&ws, "Kept", &[number(&ws, "Reply 1.")], AddedBy::Person).unwrap();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        saved_tab(&mut h);
        for (button, keep) in [("Rename this selection…", "Cancel"), ("Remove this selection…", "Keep it")] {
            for way in ["Esc", "a click outside", keep] {
                h.get_by_role_and_label(Role::Button, button).focus();
                h.run_steps(2);
                press(&mut h, Key::Enter);
                assert!(h.state().state.modal.is_some(), "{button}: it opened");
                match way {
                    "Esc" => press(&mut h, Key::Escape),
                    "a click outside" => {
                        let pos = h.ctx.content_rect().center_bottom() - egui::vec2(0.0, 40.0);
                        h.event(Event::PointerMoved(pos));
                        h.run_steps(1);
                        for pressed in [true, false] {
                            h.event(Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, modifiers: Modifiers::NONE });
                            h.run_steps(1);
                        }
                        h.run_steps(SETTLE);
                    }
                    name => click(&mut h, name),
                }
                assert!(h.state().state.modal.is_none(), "{button}: {way} closed it");
                assert!(h.get_by_role_and_label(Role::Button, button).is_focused(), "{button}: {way}");
            }
        }
    }

    /// Renaming and removing from the Saved tab: removing asks first, and keeping it changes nothing.
    #[test]
    fn a_selection_is_renamed_and_removed_from_the_saved_tab_after_asking() {
        let (_d, ws) = project();
        selections::save(&ws, "Before", &[number(&ws, "Reply 1.")], AddedBy::Person).unwrap();
        let mut h = open(&ws, Mode::Beginner, ROOMY);
        saved_tab(&mut h);
        let names = || selections::read(&ws.root).unwrap().into_iter().map(|s| s.name).collect::<Vec<_>>();
        click(&mut h, "Rename this selection…");
        h.state_mut().state.rename_input = "After".into();
        h.run_steps(2);
        press(&mut h, Key::Enter);
        assert!(wait(&mut h, |_| names() == ["After"]));
        h.run_steps(SETTLE);
        click(&mut h, "Remove this selection…");
        assert_eq!(names(), ["After"], "it asks first");
        click(&mut h, "Keep it");
        assert_eq!(names(), ["After"]);
        click(&mut h, "Remove this selection…");
        click(&mut h, "Remove the selection");
        assert!(wait(&mut h, |_| names().is_empty()));
        h.run_steps(SETTLE);
        assert!(h.query_by_label_contains("None saved yet.").is_some(), "the tab says how to save one");
    }

    /// The bar stays inside the page, over the conversation and the prompt box, and its buttons
    /// apart, in the smallest window and at 200%.
    #[test]
    fn the_selection_bar_fits_the_smallest_window_and_200_percent() {
        let (_d, ws) = project();
        for (size, zoom) in [((1280.0, 820.0), 1.0), ((760.0, 520.0), 1.0), ((760.0, 520.0), 2.0)] {
            let mut h = open(&ws, Mode::Beginner, egui::vec2(size.0, size.1));
            h.ctx.set_zoom_factor(zoom);
            h.run_steps(SETTLE);
            action(&h, &format!("Reply {}.", PAIRS - 1), "Select this message").focus();
            h.run_steps(SETTLE);
            press(&mut h, Key::Enter);
            let case = format!("{size:?} at {zoom}x");
            assert!(bar_says(&h, 1), "{case}");
            let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
            let window = h.ctx.content_rect();
            // The one by Cancel: a message has its own to copy it and to open it.
            let bar = h.get_by_role_and_label(Role::Button, "Cancel").rect().center().y;
            let button = |names: &[&str]| {
                h.query_all_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| names.contains(&l.as_str())) && !n.is_disabled())
                    .map(|n| n.rect())
                    .min_by(|a, b| (a.center().y - bar).abs().total_cmp(&(b.center().y - bar).abs()))
                    .unwrap_or_else(|| panic!("{case}: {names:?}"))
            };
            let copy = ["Copy", "Copy the selected messages"];
            let all = [button(&["Save selection…"]), button(&copy), button(&["Open in its own window"]), button(&["Cancel"])];
            for r in all {
                assert!(window.contains_rect(r) && r.bottom() <= feed.top() + 0.5, "{case}: {r:?} is over the conversation {feed:?} in {window:?}");
            }
            assert!(all.windows(2).all(|two| two[0].right() <= two[1].left() + 0.5), "{case}: the buttons overlap: {all:?}");
        }
    }
}

/// At 200% a project's conversation and prompt box fit the page between the panes. In the smallest
/// window and at 1440 x 900, both too narrow for the side panel beside the page, it is folded to
/// its tab, and nothing of the conversation, what needs the person or the prompt box is under that
/// tab or past the window: their words, controls (the prompt box's Send included) and scroll bars
/// stay clear of where the tab takes a click. They ran under it, by
/// their scroll bars' room and by a check card's title that didn't wrap, and while a build ran the
/// prompt box's row (Pause, "Queue for after" and Send) did too. Checked while a project builds
/// and with the demo project's cards.
#[test]
fn a_project_page_fits_between_the_panes_at_200_percent() {
    use craft_anything_engine::workspace::{TargetRef, Workspace};
    use egui::accesskit::Role;
    fn check(h: &mut Harness<'static, CraftApp>, case: &str) {
        h.get_by_label("Send").scroll_to_me();
        h.run_steps(3);
        let view = h.ctx.content_rect();
        let target = h
            .query_by_role_and_label(Role::Button, "Show the side panel")
            .unwrap_or_else(|| panic!("{case}: the side panel is folded to its tab, \"Show the side panel\""))
            .rect();
        assert!(view.contains_rect(target), "{case}: the side panel is folded to its tab, at {target:?}");
        let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
        // Everything on the page under its bar: the conversation, "Needs you" and the prompt box.
        let parts: Vec<(Role, String, egui::Rect)> = h
            .query_all_by(|n| n.bounding_box().is_some())
            .map(|n| (n.accesskit_node().role(), n.accesskit_node().label().or(n.accesskit_node().value()).unwrap_or_default().to_string(), n.rect()))
            .filter(|(_, _, r)| r.top() >= feed.top() - 0.5 && r.left() >= feed.left() - 0.5 && r.width() > 0.0 && *r != target)
            .collect();
        for wanted in ["Project feed", "Send", "Ask for a change"] {
            assert!(parts.iter().any(|(_, name, _)| name == wanted), "{case}: {wanted} is on the page: {parts:?}");
        }
        for (role, name, r) in &parts {
            assert!(
                r.right() <= target.left() + 0.5 && r.right() <= view.right(),
                "{case}: {role:?} {name} at {r:?} runs under the side panel's tab {target:?}"
            );
        }
    }
    for size in [(760.0, 520.0), (1440.0, 900.0)] {
        // Building, in Simple mode: Pause and "Queue for after" join Send in the prompt box's row.
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
        let runs = craft_anything_ai::rebuild::StandIns::new();
        let (dir, r) = (d.path().to_path_buf(), runs.clone());
        let mut h = harness_sized(egui::vec2(size.0, size.1), move || stand_in_app(dir, &r));
        h.run_steps(2);
        h.state_mut().open_workspace(ws);
        h.state_mut().follow_up(Some("Add tags".into()));
        assert!(wait_for_user(&mut h, "Add tags"));
        h.state_mut().state.project_input = "Make the header blue".into();
        h.ctx.set_zoom_factor(2.0);
        h.run_steps(8);
        assert!((h.ctx.content_rect().width() - size.0 / 2.0).abs() < 1.0, "the window is {:?} at 2x", h.ctx.content_rect());
        check(&mut h, &format!("building, {size:?} at 2x"));
        // The demo project in Advanced mode: its work, its check and its question as cards.
        let mut h = harness_sized(egui::vec2(size.0, size.1), || {
            let mut a = demo::app(demo::engine(Mode::Experienced, true));
            demo::fill_project(&mut a);
            a
        });
        h.ctx.set_zoom_factor(2.0);
        h.run_steps(8);
        check(&mut h, &format!("the demo project, {size:?} at 2x"));
    }
}

/// The side panel's tab and the project feed's scroll bar never share a point, at rest or with the
/// bar widened under the pointer: beside the open panel, with it folded, in the smallest window and
/// at 200%, in both themes. Dragging the bar level with the tab scrolls the feed and leaves the
/// panel as it was; the bar ran a few points under the tab's target, which folded it.
#[test]
fn the_side_panels_tab_and_the_feeds_scroll_bar_keep_apart() {
    use craft_anything_ui_egui::state::FeedItem;
    use egui::accesskit::Role;
    for (size, zoom, folded) in
        [((1280.0, 820.0), 1.0, false), ((1280.0, 820.0), 1.0, true), ((760.0, 520.0), 1.0, true), ((760.0, 520.0), 2.0, true), ((1280.0, 820.0), 2.0, true)]
    {
        for light in [false, true] {
            let case = format!("{size:?} at {zoom}x, folded {folded}, light {light}");
            let mut h = harness_sized(egui::vec2(size.0, size.1), move || {
                let mut a = demo::app(demo::engine(Mode::Beginner, true));
                demo::fill_project(&mut a);
                // Nothing waits, so the feed is tall enough to reach the tab's height.
                a.state.feed.retain(|i| !matches!(i, FeedItem::Ask { answer: None, .. }));
                a.facts.open_questions.clear();
                a.state.side_folded = folded;
                if light {
                    a.settings.theme = "studio-light".into();
                }
                a
            });
            h.ctx.set_zoom_factor(zoom);
            h.run_steps(SETTLE);
            let label = pane_tab_label(h.state(), Pane::Side);
            assert_eq!(label.starts_with("Show"), folded, "{case}: {label}");
            let tab = h.get_by_role_and_label(Role::Button, &label).rect();
            let bar = |h: &Harness<'static, CraftApp>| h.get_by_role_and_label(Role::ScrollBar, "Project feed").rect();
            let at_rest = bar(&h);
            assert!(at_rest.right() <= tab.left(), "{case}: the bar {at_rest:?} runs under the tab {tab:?}");
            // The smallest window at 200% can leave the feed too short to drag its bar.
            if at_rest.height() < 48.0 {
                assert!(zoom > 1.0, "{case}: the feed is {at_rest:?}");
                continue;
            }
            // As near the tab as the bar goes, and level with it where the feed is tall enough.
            let at = egui::pos2(at_rest.right() - 1.0, tab.center().y.clamp(at_rest.top() + 4.0, at_rest.bottom() - 4.0));
            h.hover_at(at);
            h.run_steps(SETTLE);
            let wide = bar(&h);
            assert!(wide.right() <= tab.left(), "{case}: the widened bar {wide:?} runs under the tab {tab:?}");
            // Where the feed's words are.
            let scrolled = |h: &Harness<'static, CraftApp>| -> Vec<egui::Pos2> {
                let feed = h.get_by_role_and_label(Role::Group, "Conversation").rect();
                h.query_all_by(|n| n.role() == Role::Label && n.bounding_box().is_some())
                    .map(|n| n.rect())
                    .filter(|r| feed.intersects(*r))
                    .map(|r| r.min)
                    .collect()
            };
            let before = scrolled(&h);
            let up = at - egui::vec2(0.0, 40.0);
            h.drag_at(at);
            h.run_steps(2);
            h.hover_at(up);
            h.run_steps(2);
            h.drop_at(up);
            h.run_steps(SETTLE);
            assert_ne!(scrolled(&h), before, "{case}: dragging the bar scrolls the feed");
            assert_eq!(pane_tab_label(h.state(), Pane::Side), label, "{case}: the panel stays as it was");
        }
    }
}

/// More records of one kind than a page holds are all reached, by keyboard or a screen reader's
/// press, and stay reached while a study saves more; with fewer records the newest are shown again.
#[test]
fn older_saved_findings_are_reached_a_page_at_a_time() {
    use craft_anything_engine::evidence::{Environment, EvidenceBuilder, Subject};
    use craft_anything_engine::tools::evidence_groups::Group;
    use craft_anything_ui_egui::state::Fill;
    const OPERATION: &str = "native_library_calls_list";
    fn record(engine: &craft_anything_engine::Engine, n: usize) {
        let e = EvidenceBuilder::new(OPERATION, Subject::default(), Environment::builtin(false))
            .summary(format!("Calls {n}"))
            .result(serde_json::json!({ "n": n }));
        engine.session().record(e.build().unwrap()).unwrap();
    }
    let mut h = harness(|| {
        let engine = demo::engine(Mode::Experienced, true);
        for n in 0..1_001 {
            record(&engine, n);
        }
        let mut a = demo::app(engine);
        a.state.rail = RailKind::Saved;
        a.state.saved_group = Group::Imports;
        a
    });
    let page_at = |h: &mut Harness<'static, CraftApp>, offset: u64, total: u64| {
        let there = |a: &CraftApp| matches!(a.state.lists.get(&RailKind::Saved), Some(Fill::Value(v)) if v["offset"] == offset && v["total"] == total);
        assert!(wait(h, there), "the page {offset} records in, of {total}");
        h.run_steps(2);
    };
    let ids = |h: &Harness<'static, CraftApp>| -> Vec<String> {
        let Some(Fill::Value(v)) = h.state().state.lists.get(&RailKind::Saved) else { panic!("the list isn't read") };
        v["records"].as_array().unwrap().iter().map(|r| r["evidence_id"].as_str().unwrap().to_string()).collect()
    };
    let press = |h: &mut Harness<'static, CraftApp>, link: &str| {
        h.get_by_label(link).scroll_to_me();
        h.get_by_label(link).focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
    };
    page_at(&mut h, 0, 1_001);
    let mut reached = ids(&h);
    press(&mut h, "… 501 older");
    page_at(&mut h, 500, 1_001);
    assert!(h.get_by_label("… 500 newer").is_focused(), "the keyboard is on the page it turned to");
    let top = h.get_by_label("… 500 newer").rect();
    reached.extend(ids(&h));
    // A screen reader presses a link while the keyboard is somewhere else.
    h.get_by_label("… 1 older").scroll_to_me();
    h.get_by_label("Reload").focus();
    h.run_steps(2);
    h.get_by_label("… 1 older").click_accesskit();
    page_at(&mut h, 1_000, 1_001);
    assert!(h.get_by_label("… 1000 newer").is_focused(), "and so is a screen reader");
    reached.extend(ids(&h));
    assert!(h.query_by_label_contains(" older").is_none(), "nothing is older than the last page");
    let saved: Vec<String> = h.state().engine.session().ledger().filter(|e| e.operation == OPERATION).map(|e| e.id.clone()).collect();
    assert_eq!(reached, saved, "every record once, newest first");

    // A study saves one more: the page in front of the person stays.
    record(&h.state().engine, 1_001);
    h.state_mut().mark_dirty();
    page_at(&mut h, 1_000, 1_002);
    press(&mut h, "… 1000 newer");
    page_at(&mut h, 500, 1_002);
    let newer = h.get_by_label("… 500 newer");
    assert!(newer.is_focused() && newer.rect() == top, "back on a page left at its end, its start is in view");
    newer.click();
    page_at(&mut h, 0, 1_002);
    h.get_by_label("… 502 older").scroll_to_me();
    h.run_steps(3);
    h.get_by_label("… 502 older").click();
    page_at(&mut h, 500, 1_002);
    assert_eq!(h.get_by_label("… 500 newer").rect(), top, "with the mouse too");

    // Reload, pressed before the older page has come, asks for that page again.
    let engine = h.state().engine.clone();
    let busy = engine.session();
    h.state_mut().load_saved(1_000);
    h.run_steps(2);
    h.get_by_label("Reload").click();
    h.run_steps(2);
    drop(busy);
    page_at(&mut h, 1_000, 1_002);

    engine.session().clear_ledger();
    record(&engine, 0);
    h.state_mut().mark_dirty();
    page_at(&mut h, 0, 1);
    assert_eq!(ids(&h).len(), 1);
}
