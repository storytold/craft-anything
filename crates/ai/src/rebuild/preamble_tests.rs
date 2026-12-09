//! #2185 through a whole run: the first prompt a builder is sent ends with where the project
//! stands, read from disk, and a builder's handoff without a next step is refused, the refusal
//! reaching the builder in its next request.

use super::*;
use crate::agent::tests::{Scripted, turn};
use crate::agent::{ApiConversation, EngineHost, LoopConfig, ModelSlot};
use crate::model::{Block, Msg, StopReason};
use craft_anything_engine::tools::investigation_tools::{Investigation, PlanStep, StepStatus};
use craft_anything_engine::workspace::ReferenceDoc;

struct Never;

struct NeverCheck;

impl Check for NeverCheck {
    fn id(&self) -> &'static str {
        "never"
    }
    fn run(&self, cx: &mut CheckCx) -> Result<CheckResult, ToolError> {
        Ok(CheckResult::new(self.id(), cx.round, false, "No build yet."))
    }
}

impl TargetKind for Never {
    fn id(&self) -> &'static str {
        "never-preamble"
    }
    fn words(&self) -> KindWords {
        KindWords { button: "Build it", icon: "code", ready: "It's ready", change_hint: "Ask for a change" }
    }
    fn detect(&self, _cx: &DetectCx) -> Option<u32> {
        Some(1000)
    }
    fn default_stack(&self, _cx: &DetectCx) -> &'static str {
        "Scripted stack"
    }
    fn goal(&self) -> &'static str {
        "a scripted app"
    }
    fn checks(&self, _ws: &Workspace) -> Vec<Box<dyn Check>> {
        vec![Box::new(NeverCheck)]
    }
}

/// A project already under way: a plan, a handoff whose next step is "step 2", and two reference
/// docs, one of which is there.
fn project_under_way(dir: &Path) -> Workspace {
    std::fs::write(dir.join("CODE_MAP.md"), "# Code map").unwrap();
    let mut ws = Workspace::create(dir, "Flint", "Build an app", TargetRef::None).unwrap();
    ws.manifest.stack = "Scripted stack".into();
    ws.save().unwrap();
    ws.set_person(|m| {
        m.reference_docs = vec![
            ReferenceDoc { path: "../CODE_MAP.md".into(), about: "where each part of the code is".into() },
            ReferenceDoc { path: "../ROADMAP.md".into(), about: "what's left".into() },
        ]
    })
    .unwrap();
    let inv = Investigation {
        revision: 3,
        plan: vec![
            PlanStep { title: "Load the map".into(), status: StepStatus::Done, why: None },
            PlanStep { title: "Draw the HUD".into(), status: StepStatus::Todo, why: None },
        ],
        handoff: Some("The map loads.".into()),
        next: Some("step 2, the HUD: start in app/src/hud.rs draw_hud".into()),
        ..Default::default()
    };
    Project::create(&ws.investigation_dir(), "Flint", Purpose::default()).unwrap();
    let state = ws.investigation_dir().join("investigation");
    std::fs::create_dir_all(&state).unwrap();
    std::fs::write(state.join("state.json"), serde_json::to_vec(&inv).unwrap()).unwrap();
    ws
}

/// One run with a scripted API builder; returns every request the model was sent.
fn run_scripted(ws: &mut Workspace, turns: Vec<Result<crate::model::TurnResult, ToolError>>) -> Vec<Vec<Msg>> {
    let mut worker = check_worker(ws, false);
    let seen = Arc::default();
    let model = Scripted { turns: turns.into(), seen: Arc::clone(&seen) };
    let slot =
        ModelSlot { name: "Scripted".into(), model: Box::new(model), local: false, effort: None, max_turns: 10, context_tokens: 0, tools: Default::default() };
    let api = ApiConversation::start(Arc::new(EngineHost(worker.engine.clone())), vec![slot], LoopConfig::default()).unwrap();
    let entry = crate::BackendEntry {
        config: crate::BackendConfig {
            name: "Scripted".into(),
            kind: BackendKind::OpenaiCompatible,
            model: "scripted".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        },
        options: Default::default(),
    };
    let mut kinds = KindRegistry::built_in();
    kinds.register(Arc::new(Never));
    let opts = RunOptions { message: Some("Carry on with the HUD".into()), kinds, max_rounds: 1, ..RunOptions::default() };
    let _ = worker.run(ws, entry, Some(api), None, super::super::KeptHistory::default(), &opts);
    seen.lock().unwrap().clone()
}

fn text(msgs: &[Msg]) -> String {
    msgs.iter().map(Msg::text).collect::<Vec<_>>().join("\n")
}

#[test]
fn the_first_prompt_a_builder_is_sent_ends_with_where_the_project_stands() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = project_under_way(dir.path());
    let done = || turn(vec![Block::Text { text: "Done for now.".into() }], StopReason::EndTurn);
    let requests = run_scripted(&mut ws, (0..6).map(|_| done()).collect());
    let first = text(requests.first().expect("the builder was asked"));
    let standing = first.find("Where this project stands").unwrap_or_else(|| panic!("no preamble: {first}"));
    // It comes after the brief, so the brief stays the same from run to run.
    assert!(first.find("Rules:").is_some_and(|rules| rules < standing), "{first}");
    let preamble = &first[standing..];
    assert!(preamble.contains("../CODE_MAP.md: where each part of the code is"), "{preamble}");
    assert!(preamble.contains("../ROADMAP.md: what's left (not there when this run started)"), "{preamble}");
    assert!(preamble.contains("Next step, from the last handoff: step 2, the HUD: start in app/src/hud.rs draw_hud."), "{preamble}");
    assert!(preamble.contains("1 of 2 steps done") && preamble.contains("Change files only in app/"), "{preamble}");
    assert!(preamble.contains("core_handoff_write with `next`"), "{preamble}");
}

#[test]
fn a_builders_handoff_without_a_next_step_is_refused_and_the_builder_is_told() {
    let dir = tempfile::tempdir().unwrap();
    let mut ws = project_under_way(dir.path());
    let call = |id: &str, input: Value| turn(vec![Block::ToolUse { id: id.into(), name: "core_handoff_write".into(), input }], StopReason::ToolUse);
    let mut turns = vec![
        call("h1", json!({"text": "Drew half the HUD."})),
        call("h2", json!({"text": "Drew half the HUD.", "next": "step 2, the HUD: finish app/src/hud.rs draw_ammo"})),
    ];
    turns.extend((0..6).map(|_| turn(vec![Block::Text { text: "Done for now.".into() }], StopReason::EndTurn)));
    let requests = run_scripted(&mut ws, turns);
    // The result the builder gets back for its first handoff is the refusal, in its next request.
    let results: Vec<String> = requests
        .get(1)
        .expect("a request after the first handoff")
        .iter()
        .flat_map(|m| &m.blocks)
        .filter_map(|b| match b {
            Block::ToolResult { tool_use_id, content, .. } if tool_use_id == "h1" => Some(content.clone()),
            _ => None,
        })
        .collect();
    assert!(results.iter().any(|r| r.contains("This handoff has no `next`")), "{results:?}");
    // The refused handoff changed nothing; the one with a next step replaced the old one.
    let inv = craft_anything_engine::tools::investigation_tools::load_project(&ws.investigation_dir());
    assert_eq!(inv.handoff.as_deref(), Some("Drew half the HUD."));
    assert_eq!(inv.next.as_deref(), Some("step 2, the HUD: finish app/src/hud.rs draw_ammo"));
}
