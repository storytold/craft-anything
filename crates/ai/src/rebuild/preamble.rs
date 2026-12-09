//! The standing part of a run's first prompt (#2185): what the app knows about where the build
//! stands, read from the project on disk each time a run starts, so a builder that starts fresh
//! doesn't have to rediscover the project. It holds the person's reference docs, the next step
//! the last handoff named (or, when it named none, the first plan step that isn't done), the plan's
//! progress, and where the builder may change files.
//!
//! It is added after the brief or follow-up, not before it, so the long fixed brief stays the same
//! from run to run and the part that changes comes last.

use craft_anything_engine::tools::investigation_tools::{self, Investigation, StepStatus};
use craft_anything_engine::workspace::{ReferenceDoc, Workspace};

/// One reference doc, and whether it was there when the run started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct DocNow {
    pub doc: ReferenceDoc,
    pub found: bool,
}

/// Where the next run starts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum NextStep {
    /// The last handoff's `next`.
    FromHandoff(String),
    /// The last handoff named no next step (or there's no handoff): the first plan step not done.
    FirstOpenStep { title: String, handoff_without_next: bool },
    /// A handoff without a next step and no plan step left to name.
    Unknown,
    /// No handoff and no plan yet: nothing to carry on from.
    Nothing,
}

/// What the preamble says, as typed facts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Preamble {
    pub reference_docs: Vec<DocNow>,
    pub next: NextStep,
    pub plan_done: usize,
    pub plan_total: usize,
    /// Where the builder changes files: "app/" or "the project folder".
    pub app_place: &'static str,
}

impl Preamble {
    /// The preamble for `ws` as its files are now.
    pub(super) fn read(ws: &Workspace) -> Preamble {
        Self::from_parts(ws, &investigation_tools::load_project(&ws.investigation_dir()))
    }

    pub(super) fn from_parts(ws: &Workspace, inv: &Investigation) -> Preamble {
        let reference_docs = ws.manifest.reference_docs.iter().map(|d| DocNow { doc: d.clone(), found: ws.root.join(&d.path).is_file() }).collect();
        let open = inv.plan.iter().find(|s| s.status != StepStatus::Done).map(|s| s.title.trim().to_string()).filter(|t| !t.is_empty());
        let handoff = inv.handoff.as_deref().is_some_and(|h| !h.trim().is_empty());
        let next = match (inv.next.as_deref().map(str::trim).filter(|n| !n.is_empty()), open) {
            (Some(n), _) => NextStep::FromHandoff(n.to_string()),
            (None, Some(title)) => NextStep::FirstOpenStep { title, handoff_without_next: handoff },
            (None, None) if handoff => NextStep::Unknown,
            (None, None) => NextStep::Nothing,
        };
        let plan_done = inv.plan.iter().filter(|s| s.status == StepStatus::Done).count();
        Preamble { reference_docs, next, plan_done, plan_total: inv.plan.len(), app_place: ws.app_place() }
    }

    /// Nothing to tell: no reference docs, no handoff and no plan (a new project's first run).
    pub(super) fn is_empty(&self) -> bool {
        self.reference_docs.is_empty() && self.next == NextStep::Nothing && self.plan_total == 0
    }

    /// The text added to the run's first prompt; `None` when there's nothing to tell.
    pub(super) fn text(&self) -> Option<String> {
        if self.is_empty() {
            return None;
        }
        let mut s = String::from("\n\nWhere this project stands (Craft Anything read this from the project when this run started):");
        if !self.reference_docs.is_empty() {
            s.push_str("\n- Read these first, before looking through the code; they're the person's notes on this project (paths from the project folder):");
            for d in &self.reference_docs {
                let about = if d.doc.about.is_empty() { String::new() } else { format!(": {}", d.doc.about) };
                let missing = if d.found { "" } else { " (not there when this run started)" };
                s.push_str(&format!("\n  - {}{about}{missing}", d.doc.path));
            }
        }
        match &self.next {
            NextStep::FromHandoff(n) => s.push_str(&format!("\n- Next step, from the last handoff: {n}. Start there.")),
            NextStep::FirstOpenStep { title, handoff_without_next } => {
                let why = if *handoff_without_next { "The last handoff named no next step, so start" } else { "Start" };
                s.push_str(&format!("\n- {why} with the first plan step that isn't done: \"{title}\"."));
            }
            NextStep::Unknown => s.push_str(
                "\n- The last handoff named no next step and every plan step is done: read the handoff (core_investigation_show), decide the next step and update the plan (core_plan_update) first.",
            ),
            NextStep::Nothing => {}
        }
        if self.plan_total > 0 {
            s.push_str(&format!("\n- The plan: {} of {} steps done (core_investigation_show has it).", self.plan_done, self.plan_total));
        }
        s.push_str(&format!(
            "\n- Change files only in {}; everything else here is read-only. Read files in small ranges, and don't search a library's own source when the project already shows how it's used.",
            self.app_place
        ));
        s.push_str("\n- Before you stop, call core_handoff_write with `next`: the plan step to do next and the file or function to start in. A handoff without it is refused.");
        Some(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_anything_engine::tools::investigation_tools::PlanStep;

    fn workspace(dir: &std::path::Path) -> Workspace {
        Workspace::create(dir, "Flint", "rebuild the game", craft_anything_engine::workspace::TargetRef::None).unwrap()
    }

    fn step(title: &str, status: StepStatus) -> PlanStep {
        PlanStep { title: title.into(), status, why: None }
    }

    #[test]
    fn a_new_project_gets_no_preamble() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let p = Preamble::read(&ws);
        assert_eq!(p.next, NextStep::Nothing);
        assert_eq!(p.text(), None);
    }

    #[test]
    fn a_handoff_without_a_next_step_falls_back_to_the_first_open_plan_step() {
        let dir = tempfile::tempdir().unwrap();
        let ws = workspace(dir.path());
        let plan = vec![step("Load the map", StepStatus::Done), step("Draw the HUD", StepStatus::Todo), step("Sound", StepStatus::Todo)];
        let inv = Investigation { plan: plan.clone(), handoff: Some("Did some things.".into()), next: None, ..Default::default() };
        let p = Preamble::from_parts(&ws, &inv);
        assert_eq!(p.next, NextStep::FirstOpenStep { title: "Draw the HUD".into(), handoff_without_next: true });
        assert!(p.text().unwrap().contains("The last handoff named no next step, so start with the first plan step that isn't done: \"Draw the HUD\"."));
        // No handoff yet: the plan still names where to start, without blaming a handoff.
        let p = Preamble::from_parts(&ws, &Investigation { plan, ..Default::default() });
        assert_eq!(p.next, NextStep::FirstOpenStep { title: "Draw the HUD".into(), handoff_without_next: false });
        // Every step done and no next step: the builder is told to decide one first.
        let done = Investigation { plan: vec![step("Load the map", StepStatus::Done)], handoff: Some("x".into()), ..Default::default() };
        let p = Preamble::from_parts(&ws, &done);
        assert_eq!(p.next, NextStep::Unknown);
        assert!(p.text().unwrap().contains("named no next step and every plan step is done"));
    }
}
