//! What moves on the project page is laid out once a frame: `request_discard` is for a layout that
//! changed once, and an animation that asks for it on every frame draws the whole page twice, with
//! what moves a step further in the second pass than it was measured in the first.

use crate::CraftApp;
use crate::needs_you::page_tests::{answer_all, ask, long_requests, request, with_plan};
use crate::palette::AppCommand;
use crate::state::FeedItem;
use craft_anything_engine::Mode;
use craft_anything_engine::settings::ReduceMotion;
use craft_anything_platform::sync::Mutex;
use egui::accesskit::Role;
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable as _;
use std::sync::Arc;

type App = Harness<'static, CraftApp>;
type Setup = fn(&mut CraftApp);
type Step = fn(&mut App);

/// Why each frame's first pass was thrown away, by the frame's number.
type Reasons = Arc<Mutex<Vec<(u64, Vec<String>)>>>;

/// The demo project at rest, with why each frame from then on is drawn twice.
fn page(size: (f32, f32), reduced: bool, setup: Setup) -> (App, Reasons) {
    let mut h = Harness::builder().with_size(egui::vec2(size.0, size.1)).with_step_dt(1.0 / 60.0).build_eframe(move |cc| {
        CraftApp::setup_context(&cc.egui_ctx);
        let mut a = crate::demo::app(crate::demo::engine(Mode::Beginner, true));
        crate::demo::fill_project(&mut a);
        a.settings.reduce_motion = if reduced { ReduceMotion::On } else { ReduceMotion::Off };
        setup(&mut a);
        a
    });
    h.run_steps(60);
    let reasons = Reasons::default();
    let kept = reasons.clone();
    h.ctx.on_end_pass(
        "why it is drawn twice",
        Arc::new(move |ctx| {
            let frame = ctx.cumulative_frame_nr();
            let mut kept = kept.lock().unwrap();
            if kept.last().is_none_or(|(f, _)| *f != frame) {
                kept.push((frame, ctx.output(|o| o.request_discard_reasons.iter().map(|r| r.reason.to_string()).collect())));
            }
        }),
    );
    (h, reasons)
}

/// Fails when more than two frames in a row were drawn twice.
fn assert_drawn_once(reasons: &Reasons, case: &str) {
    let frames = reasons.lock().unwrap();
    let worst = frames.split(|(_, why)| why.is_empty()).max_by_key(|run| run.len()).unwrap_or_default();
    assert!(worst.len() <= 2, "{case}: {} frames in a row were drawn twice: {worst:?}", worst.len());
}

/// Puts the keyboard on the line whose name has `words`.
fn go_to(h: &mut App, words: &str) {
    let words = words.to_string();
    h.get_by(move |n| matches!(n.role(), Role::DisclosureTriangle | Role::Button) && n.label().is_some_and(|l| l.starts_with(&words))).focus();
    h.run_steps(40);
}

/// Presses Enter: one frame, so the first one of what it starts is seen.
fn enter(h: &mut App) {
    h.event(egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
}

fn run(h: &mut App, command: AppCommand) {
    let ctx = h.ctx.clone();
    crate::palette::run_app_command(h.state_mut(), &ctx, command);
}

fn questions(a: &mut CraftApp, n: usize) {
    answer_all(a);
    a.facts.open_questions = (1..=n).map(|i| format!("Topic {i}?")).collect();
}

/// An approval with more to it than its command, asked at `at`.
fn file_change(a: &mut CraftApp, at: u64) {
    let [(_, detail, action), ..] = long_requests();
    let mut r = request("file", "Write a file", "", at);
    (r.detail, r.action) = (detail, action.map(Into::into));
    a.facts.open_questions.clear();
    a.state.feed.push(ask(r));
}

/// Whatever opens or folds in "Needs you", the page is laid out once a frame on the way there: the
/// prompt box stays where it is, the region's upper edge goes one way to its new place, and the end
/// of the conversation keeps its distance to it.
#[test]
fn what_opens_in_needs_you_moves_the_page_without_drawing_it_twice() {
    // The case, its page, the line it presses, and whether that is open already.
    let cases: [(&str, Setup, &str, bool); 11] = [
        ("one question", |a| questions(a, 1), "1 open question", false),
        ("three questions", |a| questions(a, 3), "3 open questions", false),
        ("more questions than fit", |a| questions(a, 7), "7 open questions", false),
        ("three questions fold", |a| questions(a, 3), "3 open questions", true),
        ("more questions than fit fold", |a| questions(a, 7), "7 open questions", true),
        ("a question under an approval", |_| {}, "1 open question", false),
        ("a second approval", |a| file_change(a, u64::MAX), "Change a file outside the project? ", false),
        ("the first approval folds", |a| file_change(a, u64::MAX), "Run a command? ", false),
        (
            "an approval's Details",
            |a| {
                answer_all(a);
                file_change(a, 1);
            },
            "Details: ",
            false,
        ),
        ("the plan's line", with_plan, "Plan: ", false),
        ("the plan's line folds", with_plan, "Plan: ", true),
    ];
    for size in [(1280.0, 820.0), (760.0, 520.0)] {
        for reduced in [false, true] {
            for (name, setup, line, fold) in cases {
                let case = format!("{name}, {size:?}, reduced {reduced}");
                let (mut h, reasons) = page(size, reduced, setup);
                // On a line of the region, not on the request's row in the conversation.
                go_to(&mut h, line);
                if fold {
                    enter(&mut h);
                    h.run_steps(60);
                }
                let places = |h: &App| {
                    let region = h.get_by_role_and_label(Role::Group, "Needs you").rect();
                    let prompt = h.ctx.data(|d| d.get_temp::<egui::Rect>(egui::Id::unique("project-composer-clip"))).unwrap();
                    let end = h
                        .query_all_by(|n| {
                            n.label().or_else(|| n.value()).is_some_and(|l| l.contains("waiting for your answer below") || l.starts_with("You answered"))
                        })
                        .map(|n| n.rect().bottom())
                        .fold(f32::NEG_INFINITY, f32::max);
                    (region, prompt, end)
                };
                reasons.lock().unwrap().clear();
                let mut shown = vec![places(&h)];
                enter(&mut h);
                for _ in 0..60 {
                    h.step();
                    shown.push(places(&h));
                }
                assert_drawn_once(&reasons, &case);
                let (first, last) = (shown[0], shown[60]);
                let way = (last.0.top() - first.0.top()).signum();
                for (i, pair) in shown.windows(2).enumerate() {
                    let [(was, prompt_was, _), (region, prompt, end)] = pair else { continue };
                    let still = |a: f32, b: f32| (a - b).abs() <= 1.0;
                    assert!(
                        still(prompt.top(), prompt_was.top()) && still(prompt.bottom(), prompt_was.bottom()),
                        "{case}: the prompt box jumps in frame {i}: {prompt_was:?} to {prompt:?}"
                    );
                    assert!(still(region.bottom(), was.bottom()), "{case}: the region's lower edge jumps in frame {i}: {was:?} to {region:?}");
                    assert!(
                        (region.top() - was.top()) * way >= -1.0,
                        "{case}: the region turns back in frame {i}: {was:?} to {region:?}, from {first:?} to {last:?}"
                    );
                    assert!(
                        still(region.top() - end, first.0.top() - first.2),
                        "{case}: the conversation's end is {end} over {region:?} in frame {i}, and was {} over {:?}",
                        first.2,
                        first.0
                    );
                }
                let on_the_way = shown.iter().filter(|(r, ..)| (r.top() - first.0.top()).abs() > 1.0 && (r.top() - last.0.top()).abs() > 1.0).count();
                if reduced {
                    assert_eq!(on_the_way, 0, "{case}: it is there at once");
                } else if (last.0.top() - first.0.top()).abs() > 30.0 {
                    assert!(on_the_way > 2, "{case}: it eases there: {shown:?}");
                }
            }
        }
    }
}

/// Turns the wheel up a little with the pointer `at`.
fn wheel_up(h: &mut App, at: egui::Pos2) {
    h.event(egui::Event::PointerMoved(at));
    h.event(egui::Event::MouseWheel {
        unit: egui::MouseWheelUnit::Point,
        delta: egui::vec2(0.0, 60.0),
        phase: egui::TouchPhase::Move,
        source: egui::MouseWheelSource::Unknown,
        modifiers: egui::Modifiers::NONE,
    });
}

/// What opens in "Needs you" is kept in view only while it opens: folded again before it was open,
/// the region stays where the person scrolls it.
#[test]
fn what_was_opened_and_folded_at_once_does_not_hold_the_region() {
    let later: Setup = |a| file_change(a, u64::MAX);
    let mut held = Vec::new();
    for (line, setup) in [("Change a file outside the project? ", later), ("Plan: ", with_plan)] {
        let (mut h, _) = page((760.0, 520.0), false, setup);
        go_to(&mut h, line);
        for _ in 0..2 {
            enter(&mut h);
            h.run_steps(3);
        }
        h.run_steps(60);
        let head = |h: &App| h.get_by(|n| n.role() == Role::DisclosureTriangle && n.label().is_some_and(|l| l.starts_with(line))).rect().top();
        let before = head(&h);
        let region = h.get_by_role_and_label(Role::Group, "Needs you").rect();
        wheel_up(&mut h, region.center());
        h.run_steps(60);
        if head(&h) < before + 10.0 {
            held.push((line, before, head(&h)));
        }
    }
    assert!(held.is_empty(), "the wheel scrolls the region and it stays there: {held:?}");
}

/// Scrolled up from its end while "Needs you" opens or folds under it, the conversation goes where
/// the person sends it, not back to its end.
#[test]
fn a_scroll_away_from_the_end_wins_over_needs_you_opening() {
    for fold in [false, true] {
        for wheel in [false, true] {
            let case = format!("fold {fold}, wheel {wheel}");
            let (mut h, _) = page((1280.0, 820.0), false, |a| questions(a, 3));
            go_to(&mut h, "3 open questions");
            if fold {
                enter(&mut h);
                h.run_steps(60);
            }
            assert!(h.state().feed_anchor.ended(), "{case}: it starts at its end");
            enter(&mut h);
            h.run_steps(2);
            if wheel {
                wheel_up(&mut h, egui::pos2(600.0, 250.0));
            } else {
                h.ctx.memory_mut(|m| m.request_focus(crate::keys::feed_id()));
                h.event(egui::Event::Key { key: egui::Key::PageUp, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
            }
            h.run_steps(60);
            assert!(!h.state().feed_anchor.ended(), "{case}: it is scrolled away from its end");
        }
    }
}

/// The other things that move on the project page: panes, the column of checkboxes, a run of work,
/// a prompt box growing, and "Needs you" arriving.
#[test]
fn what_moves_on_the_project_page_is_drawn_once_a_frame() {
    fn nothing(_: &mut App) {}
    fn work(h: &mut App) {
        // What is out of view isn't in the accessibility tree: page up to it.
        while h.query_all_by(|n| n.role() == Role::Button && n.label().is_some_and(|l| l.starts_with("3 steps"))).next().is_none() {
            assert!(h.state().feed_anchor.offset() > 0.0, "the run of work is in the conversation");
            h.ctx.memory_mut(|m| m.request_focus(crate::keys::feed_id()));
            h.event(egui::Event::Key { key: egui::Key::PageUp, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE });
            h.run_steps(40);
        }
        go_to(h, "3 steps");
        enter(h);
    }
    let cases: [(&str, Step, Step); 12] = [
        ("the sidebar folds", nothing, |h| run(h, AppCommand::FoldSidebar)),
        ("the sidebar shows", |h| run(h, AppCommand::FoldSidebar), |h| run(h, AppCommand::ShowSidebar)),
        ("the side panel folds", nothing, |h| run(h, AppCommand::FoldSidePanel)),
        ("the side panel shows", |h| run(h, AppCommand::FoldSidePanel), |h| run(h, AppCommand::ShowSidePanel)),
        ("the checkboxes come", nothing, |h| run(h, AppCommand::SelectMessages)),
        ("the checkboxes go", |h| run(h, AppCommand::SelectMessages), |h| run(h, AppCommand::SelectMessages)),
        ("a run of work opens", nothing, work),
        ("a run of work folds", work, work),
        ("the prompt box grows", nothing, |h| h.state_mut().state.project_input = "a\nb\nc\nd".into()),
        ("a question arrives", nothing, |h| h.state_mut().facts.open_questions = vec!["Topic?".into()]),
        ("an approval arrives", nothing, |h| h.state_mut().state.feed.push(ask(request("new", "Run a command: `npm test`", "npm test", 99)))),
        ("a long message arrives", nothing, |h| {
            h.state_mut().state.feed.push(FeedItem::Agent { text: (1..=40).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n"), streaming: false });
        }),
    ];
    for size in [(1280.0, 820.0), (760.0, 520.0)] {
        for (name, before, start) in cases {
            let (mut h, reasons) = page(size, false, answer_all);
            before(&mut h);
            h.run_steps(60);
            reasons.lock().unwrap().clear();
            start(&mut h);
            h.run_steps(60);
            assert_drawn_once(&reasons, &format!("{name}, {size:?}"));
        }
    }
}
