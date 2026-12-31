//! The Project screen: one thing being made. Left: what it is, the four steps, checks and
//! actions (preview, folder, details). Right: a plain-words activity feed with question and
//! approval cards, and a box to ask for changes. Technical detail (each tool the agent used)
//! stays folded away in Simple mode.

use crate::feed_layout::{self, Keys, LastDrawn, Places, Spot};
use crate::i18n::{tr, trf};
use crate::icons::Meaning;
use crate::make::{self, resolve_target};
use crate::notice::Notice;
use crate::state::{Feed, FeedItem, MakeDraft, Modal, PlanStatus, PlanStep, Screen, UserItem};
use crate::theme::{self, Tokens};
use crate::tooltip::{CutLabel, Hover as _};
use crate::widgets::NamedScroll as _;
use crate::{CraftApp, Done, chat, feed_view, icons, message_actions, prompt_box, widgets};
use craft_anything_ai::AgentEvent;
use craft_anything_ai::rebuild::activity::{Action, ActivityNow};
use craft_anything_ai::rebuild::feed::{self, FeedId, apply};
use craft_anything_ai::rebuild::{self, AppKind, KindRegistry, KindWords, Note, RebuildRun, RunEvent, RunOptions, Started, Step, Stopped, TargetKind};
use craft_anything_engine::inbox::{Answer, Inbox, Request, RequestKind};
use craft_anything_engine::outputs::CargoEnv;
use craft_anything_engine::tools::project_tools::{BUILD_BUDGET_TOOL, COMMAND_LIMIT_TOOL, USAGE_RESET_TOOL};
use craft_anything_engine::workspace::{CheckResult, Status, TargetRef, Workspace, suggest_name};
use egui::{Color32, RichText, Ui, Vec2};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A run that reported its end, until it is seen to have stopped.
pub(crate) struct Ending {
    root: PathBuf,
    ok: bool,
    paused: bool,
    /// Which run this was, to tell whether another has taken its place.
    run: Option<std::time::Instant>,
    set_aside: bool,
}

#[derive(Default)]
pub(crate) struct ConversationJobs {
    reading: Option<ConversationRead>,
    answers: std::collections::BTreeMap<(PathBuf, String), u64>,
    /// A queued request is not in the run's feed until a new run adopts it. Keep its display
    /// across reads and a failed queued start, whose saved request remains available to retry.
    queued: std::collections::BTreeMap<PathBuf, QueuedUser>,
    language: Option<String>,
    /// A finished run's saved feed already includes these, but usage and completion still
    /// belong to the next poll. Synthetic queued-start failures never enter this list.
    bookkeeping: Vec<(PathBuf, RunEvent)>,
}

struct QueuedUser {
    before: Option<std::time::Instant>,
    user: UserItem,
}

struct ConversationRead {
    job: Option<u64>,
    root: PathBuf,
    /// Distinguish a newly started run from a finished one retained by RunSet.
    run: Option<std::time::Instant>,
    from_run: bool,
    /// Existing projected history stays visible during a refresh. Only later local additions
    /// belong after the replacement snapshot.
    retained_items: usize,
    retried: bool,
    /// Events after the live snapshot belong after it, even if its receipt read is slow.
    events: Vec<RunEvent>,
}

fn delivery_notice(notice: feed::DeliveryNotice<'_>) -> String {
    match notice {
        feed::DeliveryNotice::Unconfirmed { question, reply } => {
            trf("Your reply to ‘{question}’ is saved, but its delivery isn't confirmed: {reply}", &[("question", question), ("reply", reply)])
        }
        feed::DeliveryNotice::Retry => tr("Retry these words while the question is still waiting. If it has ended, keep them for your next message."),
        feed::DeliveryNotice::ReadFailed { reason } => trf("Delivery status couldn't be confirmed: {reason}", &[("reason", reason)]),
    }
}

// ---- controller -------------------------------------------------------------------------------

impl CraftApp {
    /// Read the project list from disk. A write this app started to the open project is waited
    /// out first, so the list can't show the file from before it.
    pub fn refresh_projects(&mut self) {
        let locations = self.settings.project_locations();
        let active = self.workspace.clone().map(Box::new);
        self.projects_read = self.projects_read.wrapping_add(1);
        if !self.workspace_writes.is_empty() {
            // A tool is writing the open project's files. A read now could see the file from
            // before that write, so it starts when the last write finishes (in `handle_done`).
            return;
        }
        let read = self.projects_read;
        self.jobs.spawn("Read projects", false, move |_| Ok(Done::Projects { projects: Workspace::list_in(&locations), active, read }));
    }

    /// The open project is building or waiting its turn.
    pub(crate) fn running(&self) -> bool {
        self.workspace.as_ref().is_some_and(|ws| self.runs.is_busy(&ws.root))
    }

    /// The open project's run, working or finished.
    pub(crate) fn open_run(&self) -> Option<&RebuildRun> {
        self.workspace.as_ref().and_then(|ws| self.runs.get(&ws.root))
    }

    /// Fold the open project's plan card (#504). Only between runs: the saved conversation keeps
    /// the steps, and a later run's checklist shows again.
    fn fold_plan(&mut self) {
        let Some(ws) = &self.workspace else { return };
        match craft_anything_engine::feed::dismiss_plan_saved(ws) {
            Ok(_) => {
                craft_anything_engine::feed::dismiss_plan(&mut self.state.feed);
            }
            Err(e) => self.toast(e.message, true),
        }
    }

    /// The open project's place in the queue (1 starts next).
    pub fn queue_position(&self) -> Option<usize> {
        self.workspace.as_ref().and_then(|ws| self.runs.position(&ws.root))
    }

    /// Start a new project from the Home prompt.
    pub fn start_make(&mut self) {
        self.start_draft(self.state.make.clone());
    }

    /// Start a new project from `draft` (Make's, or one that waited for Ghidra).
    pub(crate) fn start_draft(&mut self, draft: MakeDraft) {
        let request = draft.request.trim().to_string();
        if request.is_empty() {
            return;
        }
        // A study started now would open the site signed out, or find its sign-in busy.
        if self.signing_in.is_some() {
            return self.toast(tr("Finish signing in to the site first."), true);
        }
        // Who builds and who extracts are read when the build starts: a choice still being
        // saved goes first, and the build starts once it is (not if it fails).
        if self.roles_saving() {
            self.start_after_roles = Some(draft);
            return;
        }
        let Some(backend) = self.builder_backend(draft.ai.as_deref()) else { return self.need_builder(true) };
        // Make's pictures are still being checked: start once they are in.
        if self.pending_make_checks > 0 {
            // Retain this draft. Editing Make while the checks run cancels the deferred Start (the
            // draft no longer matches); navigating away does not.
            self.start_after_pictures = Some(draft);
            return;
        }
        // Games are built with an engine, unless the request names another way to build; one that
        // isn't here yet is got first, then this starts.
        let game = make::is_game(&self.kinds, &draft);
        let engine = if game { crate::engine_ui::chosen(&self.kinds, &draft) } else { None };
        if let Some(b) = engine
            && !self.game_engines.as_ref().is_some_and(|i| i.ready(b))
        {
            self.engine_flow.start_after = true;
            self.state.modal = Some(Modal::Engine(b));
            return;
        }
        let target = resolve_target(&draft);
        // Deep mode reads a program's code with Ghidra: got first when it isn't here (asked once).
        if matches!(target, TargetRef::Local { .. }) && !draft.skip_ghidra && self.ghidra_missing() {
            self.ghidra.start_after = Some(Box::new(draft));
            self.state.modal = Some(Modal::Ghidra);
            return;
        }
        if self.creating.is_some() {
            return;
        }
        // The person's own project keeps its folder's name; anything else is named for what's made.
        let own = draft.folder.as_deref().and_then(Path::file_name).filter(|_| draft.mine);
        let name = own.map_or_else(|| suggest_name(&request, &target), |n| n.to_string_lossy().into_owned());
        let (projects_dir, budget, generate) = (self.settings.projects_dir(), self.settings.assets.budget(), game && draft.generate_assets);
        let build_budget = self.settings.build.spending_limit();
        // The folder, its records and copies of the pictures are written on a worker (a slow or
        // network drive must not freeze the window); `created` starts the build.
        self.creating = Some(self.jobs.spawn(tr("Create the project"), false, move |_| {
            let attached = draft.folder.as_deref().is_some_and(rebuild::project::has_project);
            // A new project starts with the stack, asset budget, build spending limit and builder
            // from Make, in its first save; a folder that already held one keeps what the person
            // set there.
            let fields = rebuild::project::NewProjectFields {
                stack: engine.map(|b| b.stack()),
                budget,
                build_budget,
                generate_assets: generate,
                builder: draft.ai.as_deref(),
            };
            let fill = |m: &mut craft_anything_engine::workspace::Manifest| fields.fill(m);
            let created = match &draft.folder {
                Some(folder) if attached => Workspace::open(folder),
                Some(folder) => Workspace::create_at_with(folder, &name, &request, target, draft.existing, fill),
                None => Workspace::create_with(&projects_dir, &name, &request, target, fill),
            };
            let ws = created.map_err(|e| e.for_people())?;
            let pictures = ws.add_references(&draft.pictures).err().map(|e| e.message);
            let feed = if attached { feed::for_display_with(&ws, delivery_notice) } else { Feed::new() };
            Ok(Done::Created { ws: Box::new(ws), request, backend, pictures, attached, feed })
        }));
    }

    /// A project from [`Self::start_make`] was made: its build starts.
    pub(crate) fn created(&mut self, ws: Workspace, request: String, backend: String, pictures: Option<String>, attached: bool, saved_feed: Feed) {
        self.conversation_jobs.reading = None;
        if let Some(e) = pictures {
            self.toast(format!("{} {}", tr("Couldn't add the pictures:"), e), true);
        }
        // A project in a folder of its own stays in the list.
        self.remember_project(&ws.root);
        self.projects.retain(|p| p.root != ws.root);
        self.projects.insert(0, ws.clone());
        let root = ws.root.clone();
        let message = rebuild::project::attached_request(attached, &request);
        // A project already building keeps its live conversation; the request stays in Make for
        // the person to send later, because a second start can't run beside it.
        if self.runs.is_running(&root) || self.runs.position(&root).is_some() {
            self.read_conversation(&ws);
            self.start_run(ws, Some(backend), message, None, Vec::new());
            return;
        }
        // An attached project uses the builder it saved; a new one uses the one Make was started with.
        let backend = if attached {
            let Some(saved) = self.builder_backend(ws.manifest.builder.as_deref()) else { return self.need_builder(false) };
            saved
        } else {
            backend
        };
        if attached {
            // The project already has a conversation: keep it, and append the request. The run
            // records the request in the feed when it starts; the app only reads the feed.
            self.state.feed = saved_feed;
            self.workspace = Some(ws.clone());
            self.read_conversation(&ws);
            self.state.feed.push(FeedItem::User(UserItem::Text(request.clone())));
        } else {
            // As the project's rebuilt history shows it, with the same shown-only id.
            self.state.feed = Feed::with_request(request.clone());
        }
        self.start_run(ws, Some(backend), message.clone(), message, Vec::new());
        // Keep an edited draft; clear it only once this request is running or queued.
        if self.state.make.request.trim() == request && (self.runs.is_running(&root) || self.runs.position(&root).is_some()) {
            self.state.make = MakeDraft::default();
        }
    }

    pub(crate) fn run_options(&self, backend: Option<String>, message: Option<String>, shown: Option<String>, pictures: Vec<PathBuf>) -> RunOptions {
        let build = &self.settings.build;
        // Each event repaints the window, so a build needs no timer to show its progress.
        let wake = self.jobs.repaint_ctx().cloned().map_or_else(Default::default, |ctx| rebuild::Wake::new(move || ctx.request_repaint()));
        RunOptions {
            wake,
            backend,
            message,
            shown,
            shown_pictures: pictures,
            beginner: self.beginner(),
            kinds: self.kinds.clone(),
            max_rounds: build.max_rounds,
            good_enough: build.good_enough,
            clean_room: Some(!self.settings.deep_mode),
            ..RunOptions::default()
        }
    }

    /// Whether an update is installing. It closes the app, so no build starts meanwhile: each one
    /// waits in the queue (`RunSet::set_held`), and starts if the update fails.
    pub(crate) fn installing_update(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        return self.updates.installing();
        #[cfg(target_arch = "wasm32")]
        false
    }

    /// Start a run, or queue it when as many as Settings allows are already building.
    pub(crate) fn launch(&mut self, ws: Workspace, opts: RunOptions) -> Result<Started, craft_anything_engine::evidence::ToolError> {
        self.runs.set_limit(self.settings.build.parallel);
        self.runs.set_held(self.installing_update());
        // Cleared even when the start fails, so an error card never shows an earlier run's use,
        // but not for a second start of a project already building, which is turned down.
        if !self.runs.is_running(&ws.root) && self.runs.position(&ws.root).is_none() {
            self.clear_last_run(&ws.root);
        }
        self.runs.start(&self.hub, ws, opts)
    }

    /// Forget the last run's line here too, not only in usage.json, so a refused start cannot
    /// show it before the next usage read.
    fn clear_last_run(&mut self, root: &Path) {
        self.last_run.remove(root);
        self.usage_attempt.remove(root);
        if let Some(clock) = self.usage.get_mut(root) {
            clock.saved.last_run = None;
        }
    }

    /// `shown`: the person's message as the feed shows it (already in the app's feed), and the
    /// pictures attached to it (their copies in the project).
    fn start_run(&mut self, ws: Workspace, backend: Option<String>, message: Option<String>, shown: Option<String>, pictures: Vec<PathBuf>) {
        let opts = self.run_options(backend, message, shown, pictures);
        self.start_run_with(ws, opts);
    }

    /// Start a run the person asked for: their project comes on screen, and a refused start is a
    /// card in its feed.
    fn start_run_with(&mut self, ws: Workspace, opts: RunOptions) {
        self.preview = None;
        self.state.screen = Screen::Project;
        if let Err(e) = self.begin_run(ws, opts) {
            self.show_start_refused(e);
        }
    }

    /// The open project's start was refused, on a card in its feed.
    fn show_start_refused(&mut self, e: craft_anything_engine::evidence::ToolError) {
        if let Some(ws) = &self.workspace {
            self.start_refused.insert(ws.root.clone());
        }
        // Only shown: this start never ran, so nothing saves it.
        let end = self.state.feed.len();
        self.state.feed.show(end, "start-refused", FeedItem::Error { message: e.message, remediation: e.remediation, log: None });
    }

    /// Start one of the open project's queued requests (`crate::follow_ups`) as its next request.
    /// Its words join the feed only if the start is accepted; if not, why is said in a notice and
    /// the caller keeps the request. One that starts by itself (`automatic`) opens no dialog and
    /// leaves the screen as it is: the person may be typing somewhere else.
    pub(crate) fn start_queued(&mut self, text: &str, automatic: bool) -> bool {
        let Some(ws) = self.workspace.clone() else { return false };
        let ws = Workspace::open(&ws.root).unwrap_or(ws);
        let Some(backend) = self.builder_backend(ws.manifest.builder.as_deref()) else {
            if automatic {
                self.toast(no_builder(), true);
            } else {
                self.need_builder(false);
            }
            return false;
        };
        let opts = self.run_options(Some(backend), Some(text.to_string()), Some(text.to_string()), Vec::new());
        let at = self.state.feed.len();
        self.state.feed.push(FeedItem::User(UserItem::new(text.to_string(), Vec::new())));
        match self.begin_run(ws, opts) {
            Ok(()) => true,
            Err(e) => {
                self.state.feed.remove(at);
                self.toast(e.for_people(), true);
                false
            }
        }
    }

    /// Start a run on the open project, or queue it, and show which. The screen stays as it is.
    fn begin_run(&mut self, ws: Workspace, opts: RunOptions) -> Result<(), craft_anything_engine::evidence::ToolError> {
        let started = self.launch(ws.clone(), opts);
        let began = started.is_ok();
        let refused = match started {
            Ok(Started::Running) => {
                self.start_refused.remove(&ws.root);
                self.conversation_jobs.queued.remove(&ws.root);
                Ok(())
            }
            Ok(Started::Queued { .. }) => {
                self.start_refused.remove(&ws.root);
                self.remember_queued_user(&ws.root);
                if self.installing_update() {
                    self.toast(tr("An update is installing, so this build waits until it's done."), false);
                } else {
                    self.toast(tr("Another build is working, so this one waits its turn."), false);
                }
                Ok(())
            }
            Err(e) => Err(e),
        };
        self.workspace = Some(ws);
        if self.conversation_jobs.reading.is_some()
            && began
            && let Some(ws) = self.workspace.clone()
        {
            // The accepted run or queue now owns the local message. Its next snapshot or
            // queued overlay supplies that row, so retire the previous unsaved boundary.
            self.conversation_jobs.reading = None;
            self.read_conversation(&ws);
        }
        self.refresh_projects();
        refused
    }

    /// Show a project: a building one's conversation comes from its run, any other's from what
    /// was saved. Other projects keep building meanwhile.
    pub fn open_workspace(&mut self, ws: Workspace) {
        self.open_workspace_mode(ws, true);
    }

    /// Open a workspace, optionally remembering its folder in `settings.project_folders`.
    /// Startup restoration passes `remember = false` so `last_project` never silently re-adds an
    /// unlisted folder (#2340).
    pub(crate) fn open_workspace_mode(&mut self, ws: Workspace, remember: bool) {
        let root = ws.root.clone();
        let same = self.workspace.as_ref().is_some_and(|w| w.root == ws.root);
        // Events so far go to the project they belong to before the screen changes. Do this
        // before dropping a finished run's live tally below, so a pending bookkeeping TurnDone
        // is counted in session usage and in the complete run tally first.
        self.poll_run();
        if !same {
            // Its conversation is read from disk, so a local start refusal shown before (which
            // isn't saved in the feed) is no longer the card on screen.
            self.start_refused.remove(&ws.root);
            // What was typed here stays with this project; the next one's comes back.
            let typed = (std::mem::take(&mut self.state.project_input), std::mem::take(&mut self.state.project_attachments));
            if let Some(old) = &self.workspace
                && (!typed.0.trim().is_empty() || !typed.1.is_empty())
            {
                self.state.unsent.insert(old.root.clone(), typed);
            }
            (self.state.project_input, self.state.project_attachments) = self.state.unsent.remove(&ws.root).unwrap_or_default();
            self.preview = None;
            self.read_conversation(&ws);
            self.load_asked(&ws);
            // Another window, the CLI or an agent may have changed what waits for after its build,
            // its stars or its saved selections.
            self.follow_ups.forget(&ws.root);
            self.stars.forget(&ws.root);
            self.selections.forget(&ws.root);
        }
        // Keep what the early poll refreshed for this project; a different project takes the
        // sidebar's workspace.
        let ws = if same { self.workspace.clone().unwrap_or(ws) } else { ws };
        self.workspace = Some(ws.clone());
        // A stopped run's remaining events can be queued by the first poll or the conversation
        // read above. Drain them before deciding the live tally is finished, then recheck whether
        // a run still owns this project.
        while !self.conversation_jobs.bookkeeping.is_empty() {
            self.poll_run();
        }
        // Reopening reads the usage saved since this app last showed the project. A run this app
        // owns keeps its live clock and tally; an older saved read must not replace them.
        let owned = self.runs.is_running(&root) || self.runs.position(&root).is_some();
        let clock = self.usage.entry(root.clone()).or_insert_with(|| crate::usage::ProjectClock::load(&root));
        if !owned {
            // Rounds another app or the CLI recorded since are read when the panel next draws.
            self.rounds.remove(&root);
            // Read the saved record first, then keep a live tally only when it belongs to that
            // same saved attempt and has at least its turns. A delayed event from an older
            // attempt carries its old attempt id, so a newer external save wins; an unsaved turn
            // from the same attempt keeps the live tally.
            clock.since = None;
            clock.read(&root);
            let saved_attempt = clock.saved.last_run_attempt();
            let saved_turns = clock.saved.last_run.as_ref().map_or(0, |run| run.turns);
            let keep_live = match (self.last_run.get(&root), saved_attempt) {
                (Some(live), Some(saved)) => live.attempt() == Some(saved) && live.turns() >= saved_turns,
                _ => false,
            };
            if !keep_live {
                self.last_run.remove(&root);
            }
        }
        if remember {
            if !self.projects.iter().any(|p| p.root == ws.root) {
                self.projects.insert(0, ws);
            }
            self.remember_project(&root);
        } else if self.settings.lists_project(&root) && !self.projects.iter().any(|p| p.root == ws.root) {
            self.projects.insert(0, ws);
        }
        self.refresh_side_panel();
        self.state.screen = Screen::Project;
        // A Send pressed before its picture checks finished, on a project they left: send now.
        if !self.pending_attach_checks.contains_key(&root) && self.send_after_checks.remove(&root) {
            self.send_message();
        }
    }

    /// Ask for a change (or continue after a pause or error).
    pub fn follow_up(&mut self, text: Option<String>) {
        if self.running() {
            return;
        }
        if let Some(t) = &text {
            self.state.feed.push(FeedItem::User(UserItem::Text(t.clone())));
        }
        let shown = text.clone();
        self.resume(text, shown, Vec::new());
    }

    /// Carry on where the open project's last run stopped (paused, or the app or the computer
    /// closed): the builder picks up its own session instead of starting over.
    pub fn continue_build(&mut self) {
        if self.running() {
            return;
        }
        let Some(ws) = self.workspace.clone() else { return };
        let Some(backend) = self.builder_backend(ws.manifest.builder.as_deref()) else { return self.need_builder(false) };
        let ws = Workspace::open(&ws.root).unwrap_or(ws);
        let opts = RunOptions { continuing: true, ..self.run_options(Some(backend), None, None, Vec::new()) };
        self.start_run_with(ws, opts);
    }

    pub fn pause(&mut self) {
        let Some(root) = self.workspace.as_ref().map(|w| w.root.clone()) else { return };
        match self.runs.stop(&root) {
            Stopped::Unqueued => {
                self.conversation_jobs.queued.remove(&root);
                apply(&mut self.state.feed, &RunEvent::Finished { ok: false, message: "Paused.".into(), paused: true });
                // It never ran, so no end of it comes: what is queued after it waits as after a pause.
                self.after_build(&root, false, true);
            }
            Stopped::Stopping => {
                self.pausing.insert(root);
            }
            Stopped::Nothing => {}
        }
    }

    /// Answer a question or approval card. `shown` is what the feed says was answered.
    pub fn answer_request(&mut self, id: &str, answer: Answer, shown: String) {
        let Some(ws) = self.workspace.clone() else { return };
        let key = (ws.root.clone(), id.to_string());
        if self.conversation_jobs.answers.contains_key(&key) {
            return;
        }
        let every_new_project = answer.choice.as_deref() == Some(rebuild::limits::START_EVERY);
        let sender = self.open_run().filter(|run| run.is_running()).map(RebuildRun::answer_sender);
        let id = id.to_string();
        let job = self.jobs.spawn(tr("Send the answer"), false, move |_| {
            let result = match sender {
                Some(sender) => sender.answer_as(&id, &answer, &shown),
                None => Inbox::new(ws.inbox_dir()).answer_recorded(&ws, &id, &answer, &shown),
            };
            Ok(Done::ProjectAnswer { root: ws.root, id, shown, result, every_new_project })
        });
        self.conversation_jobs.answers.insert(key, job);
    }

    /// Receipt reads run on a worker. A live snapshot is attempted during polling so its
    /// events still reach usage, attention and completion handling on the same frame.
    pub(crate) fn read_conversation(&mut self, ws: &Workspace) {
        self.conversation_jobs.language = Some(crate::i18n::language());
        self.remember_queued_user(&ws.root);
        let run = self.runs.get_mut(&ws.root);
        let from_run = run.as_ref().is_some_and(|run| run.is_running());
        let started = run.as_ref().map(|run| run.started());
        if let Some(run) = run
            && !from_run
        {
            self.conversation_jobs.bookkeeping.extend(run.poll().into_iter().map(|event| (ws.root.clone(), event)));
        }
        if !self.workspace.as_ref().is_some_and(|open| open.root == ws.root) {
            self.state.feed.clear();
            if let Some(queued) = self.conversation_jobs.queued.get(&ws.root) {
                // Only shown until its run starts and saves it.
                self.state.feed.show(0, "queued", FeedItem::User(queued.user.clone()));
            }
        }
        // A replacement read (for example, after a language change) still owes the local
        // rows added after the original snapshot began. A different run owns its own feed.
        let previous = self.conversation_jobs.reading.take().filter(|read| read.root == ws.root && read.run == started);
        let retained_items = previous.as_ref().map_or(self.state.feed.len(), |read| read.retained_items.min(self.state.feed.len()));
        // Disk reads cannot include synthetic events from a failed queued start. A fresh
        // live snapshot does include its writer's events and must not replay them again.
        let events = previous.filter(|read| !read.from_run && !from_run).map_or_else(Vec::new, |read| read.events);
        self.conversation_jobs.reading =
            Some(ConversationRead { job: None, root: ws.root.clone(), run: started, from_run, retained_items, retried: false, events });
        if !from_run {
            self.read_conversation_from(ws.clone(), None);
        }
    }

    fn remember_queued_user(&mut self, root: &Path) {
        let before = self.runs.get(root).map(RebuildRun::started);
        if let Some(user) = self.runs.queued_user(root) {
            self.conversation_jobs.queued.insert(root.to_path_buf(), QueuedUser { before, user });
        } else if self.conversation_jobs.queued.get(root).is_some_and(|queued| queued.before != before) {
            self.conversation_jobs.queued.remove(root);
        }
    }

    fn read_conversation_from(&mut self, ws: Workspace, live: Option<Feed>) {
        let from_run = live.is_some();
        let job = self.jobs.spawn(tr("Read the conversation"), false, move |_| {
            let items = match live {
                Some(mut items) => {
                    feed::project_deliveries_with(&ws.root, &mut items, delivery_notice);
                    items
                }
                None => feed::for_display_with(&ws, delivery_notice),
            };
            Ok(Done::ProjectFeed { root: ws.root, items })
        });
        if let Some(read) = self.conversation_jobs.reading.as_mut() {
            read.job = Some(job);
            read.from_run = from_run;
            // An awaited snapshot already contains events polled while its writer was busy.
            if from_run {
                read.events.clear();
            }
        }
    }

    pub(crate) fn conversation_read(&mut self, job: u64, root: PathBuf, mut items: Feed) {
        if !self.conversation_jobs.reading.as_ref().is_some_and(|read| read.job == Some(job) && read.root == root) {
            return;
        }
        let Some(read) = self.conversation_jobs.reading.take() else { return };
        if !self.workspace.as_ref().is_some_and(|ws| ws.root == root) {
            return;
        }
        if let Some(queued) = self.conversation_jobs.queued.get(&root) {
            let end = items.len();
            items.show(end, "queued", FeedItem::User(queued.user.clone()));
        }
        for event in read.events {
            apply(&mut items, &event);
        }
        // A failed start may have added an error while the worker read the existing feed.
        // The history already on screen is replaced, not appended for a second time.
        // They keep their ids where the new read doesn't use them.
        items.append(self.state.feed.split_off(read.retained_items));
        self.state.feed = items;
        crate::selecting::conversation_replaced(self);
        if !self.state.feed.iter().any(|item| matches!(item, FeedItem::Ask { answer: None, .. })) {
            self.asking.remove(&root);
        }
    }

    pub(crate) fn conversation_job_failed(&mut self, job: u64) {
        self.conversation_jobs.answers.retain(|_, pending| *pending != job);
        if self.conversation_jobs.reading.as_ref().is_some_and(|read| read.job == Some(job))
            && let Some(mut read) = self.conversation_jobs.reading.take()
            && let Some(ws) = self.workspace.clone().filter(|ws| ws.root == read.root)
        {
            if !read.retried {
                // A failed thread start or receipt projection must not leave an opened
                // project's history hidden. Retry on a worker once, retaining what is shown.
                read.retried = true;
                read.job = None;
                let from_run = read.from_run;
                self.conversation_jobs.reading = Some(read);
                if !from_run {
                    self.read_conversation_from(ws, None);
                }
                return;
            }
            for event in read.events {
                apply(&mut self.state.feed, &event);
            }
        }
    }

    pub(crate) fn answer_written(
        &mut self,
        job: u64,
        root: PathBuf,
        id: String,
        shown: String,
        result: Result<String, craft_anything_engine::evidence::ToolError>,
        every_new_project: bool,
    ) {
        let key = (root.clone(), id.clone());
        if self.conversation_jobs.answers.get(&key) != Some(&job) {
            return;
        }
        self.conversation_jobs.answers.remove(&key);
        // "Start, and use these for every new project", once the card took it: the run saves it
        // too, but the app saves its own copy of the settings over config.toml. A refused answer
        // (the card had ended) leaves the card owed, and the setting as it was.
        if every_new_project && result.is_ok() {
            self.settings.build.limits_before_first_build = false;
            self.settings_changed();
        }
        if let Err(error) = &result {
            self.toast(error.for_people(), true);
        }
        let Some(ws) = self.workspace.clone().filter(|ws| ws.root == root) else { return };
        if result.is_ok() && self.state.answers.get(&id).is_some_and(|text| text.trim() == shown) {
            self.state.answers.remove(&id);
        }
        // A publication error can follow a successful save. Read its actual delivery state
        // instead of marking the row answered merely because its text is already on disk.
        self.read_conversation(&ws);
    }

    /// Every run's events: the open project's go to the screen (each run keeps its own
    /// project's feed). Queued runs start as others finish.
    pub fn poll_run(&mut self) {
        let language = crate::i18n::language();
        if self.conversation_jobs.language.as_ref().is_some_and(|previous| previous != &language)
            && let Some(ws) = self.workspace.clone()
        {
            self.read_conversation(&ws);
        }
        self.conversation_jobs.language = Some(language);
        self.runs.set_limit(self.settings.build.parallel);
        self.runs.set_held(self.installing_update());
        let mut events = std::mem::take(&mut self.conversation_jobs.bookkeeping);
        let already_displayed = events.len();
        events.extend(self.runs.poll(&self.hub));
        crate::raw_view::record_runs(&mut self.raw, events.get(already_displayed..).unwrap_or_default());
        self.conversation_jobs.queued.retain(|root, queued| self.runs.get(root).map(RebuildRun::started) == queued.before);
        let open = self.workspace.as_ref().map(|w| w.root.clone());
        let mut refreshed = None;
        if let Some(ws) = self.workspace.clone()
            && let Some(read) = self.conversation_jobs.reading.as_mut().filter(|read| read.root == ws.root)
        {
            let run = self.runs.get(&ws.root).map(RebuildRun::started);
            // A queued run can start and finish before the next frame. Its identity, rather
            // than its running flag, tells us to replace the older saved-feed read. A failed
            // queued start retains the old identity, so its synthetic error is still shown.
            if read.run != run {
                read.run = run;
                read.job = None;
                read.from_run = run.is_some();
                read.events.clear();
                self.state.feed.clear();
                read.retained_items = 0;
            }
            if read.job.is_none() {
                if read.from_run {
                    if let Some((items, pending)) = self.runs.get_mut(&ws.root).and_then(RebuildRun::try_snapshot) {
                        events.extend(pending.into_iter().map(|event| (ws.root.clone(), event)));
                        refreshed = Some(ws.root.clone());
                        self.read_conversation_from(ws, Some(items));
                    } else if let Some(ctx) = self.jobs.repaint_ctx() {
                        // A writer may be waiting on a slow disk or another process. Keep
                        // drawing and retry later without waiting on its in-memory mutex.
                        ctx.request_repaint_after(std::time::Duration::from_millis(20));
                    }
                } else {
                    self.read_conversation_from(ws, None);
                }
            }
        }
        if events.is_empty() && self.ending.is_empty() {
            return;
        }
        for (index, (root, e)) in events.iter().enumerate() {
            if open.as_ref() == Some(root) {
                if index >= already_displayed && refreshed.as_ref() != Some(root) {
                    if let Some(read) = self.conversation_jobs.reading.as_mut().filter(|read| &read.root == root) {
                        read.events.push(e.clone());
                    } else {
                        apply(&mut self.state.feed, e);
                    }
                }
                if matches!(e, RunEvent::Agent(AgentEvent::ToolFinished { .. } | AgentEvent::TurnDone { .. })) {
                    self.view_dirty = true;
                }
            }
            // The run saved this stage's status as it said it. The project is read again from disk
            // only when the run ends, so until then it would show the status the run before left,
            // a Ready while the builder works (#3096).
            if let RunEvent::Step { step, .. } = e {
                let status = status_at(*step);
                for w in self.workspace.iter_mut().chain(self.projects.iter_mut()).filter(|w| &w.root == root) {
                    w.manifest.status = status;
                }
            }
            // The run saves its usage at each agent turn and when it ends; read it again then.
            if matches!(e, RunEvent::Ask(_)) {
                self.asking.insert(root.clone());
                self.notices.push(crate::tell::Told::project(crate::tell::Event::NeedsAnswer, root));
            }
            // A usage save beside the run doesn't belong to a feed item; a real run event means
            // the project has a run of its own, so a previous local start refusal is no longer
            // what the last card is about.
            if !matches!(e, RunEvent::UsageSaved { .. } | RunEvent::TurnUsage { .. }) {
                self.start_refused.remove(root);
            }
            // A round is recorded just before its check's results are sent, and a round that
            // failed or was paused before the run says it finished: read the rounds again then.
            if matches!(e, RunEvent::Checked(_) | RunEvent::Finished { .. }) {
                self.rounds.remove(root);
            }
            let clock = self.usage.entry(root.clone()).or_default();
            match e {
                RunEvent::Finished { ok, paused, .. } => {
                    self.ending.push(Ending {
                        root: root.clone(),
                        ok: *ok,
                        paused: *paused,
                        run: self.runs.get(root).map(RebuildRun::started),
                        set_aside: index < already_displayed,
                    });
                    self.asking.remove(root);
                    clock.saved_again(root, false);
                }
                RunEvent::Agent(AgentEvent::TurnDone { input_tokens, output_tokens, tokens_unknown, cost_usd, cost_is_estimate, .. }) => {
                    clock.saved_again(root, true);
                    // Only the TurnUsage that came with this turn can say which saved attempt it
                    // belongs to. Take it so a later turn whose save was lost can't reuse it;
                    // falling back to the saved record would tie an older attempt's turn to a
                    // newer one, so the saved tally wins on reopen when no event named it.
                    let attempt = self.usage_attempt.remove(root);
                    self.session_usage.tokens_incomplete |= *tokens_unknown;
                    self.session_usage.add_turn(*input_tokens, *output_tokens, *cost_usd, *cost_is_estimate);
                    self.last_run.entry(root.clone()).or_default().add_turn_at(
                        *input_tokens,
                        *output_tokens,
                        *tokens_unknown,
                        *cost_usd,
                        *cost_is_estimate,
                        attempt,
                    );
                }
                RunEvent::TurnUsage { attempt } => {
                    match attempt {
                        Some(attempt) => {
                            self.usage_attempt.insert(root.clone(), *attempt);
                        }
                        // No saved run tally: nothing a later TurnDone can belong to.
                        None => {
                            self.usage_attempt.remove(root);
                        }
                    }
                }
                // A periodic or final save is not a turn's result: it can't identify a TurnDone.
                RunEvent::UsageSaved { .. } => {}
                // A run's first event is its first step: the clock starts there.
                _ if !clock.working() => clock.saved_again(root, true),
                _ => {}
            }
        }
        if events.iter().any(|(root, _)| open.as_ref() == Some(root)) {
            self.refresh_side_panel();
        }
        // A run reports its end a moment before it is seen to have stopped, and until then the
        // next one can't start: what follows the end waits for that.
        let mut finished = Vec::new();
        for end in std::mem::take(&mut self.ending) {
            // An end set aside is of a run that had stopped: one working there now took its place.
            let working = self.runs.is_running(&end.root);
            let replaced = self.runs.get(&end.root).map(RebuildRun::started) != end.run || (end.set_aside && working);
            if working && !replaced {
                self.ending.push(end);
            } else {
                finished.push((end, replaced));
            }
        }
        if finished.is_empty() {
            return;
        }
        self.refresh_projects();
        // The builder may have starred messages or saved selections.
        finished.iter().for_each(|(end, _)| crate::selections::read_again(self, &end.root));
        // Projects whose queued request is being taken off the list to start now: the work isn't
        // done, so their end isn't told; the queued run's own end is (or this one's, if it doesn't
        // start: `follow_ups`).
        let mut next_starting = Vec::new();
        for (Ending { root, ok, paused, .. }, replaced) in &finished {
            // The drafts and notes there now are the newer run's.
            if *replaced {
                continue;
            }
            let root = root.clone();
            // Every note of a finished run was read or goes next: none can be taken back now.
            self.drafts.retain(|_, d| d.root != root);
            // Notes the builder didn't get to (it finished, or "Send now" stopped it) go next.
            let left = self.runs.get(&root).map(RebuildRun::take_notes).unwrap_or_default();
            let join = |part: fn(&Note) -> &str| left.iter().map(part).collect::<Vec<_>>().join("\n\n");
            let (message, shown) = (join(|n| &n.text), join(|n| &n.shown));
            let pictures: Vec<PathBuf> = left.iter().flat_map(|n| n.pictures.clone()).collect();
            let carried_notes = left.iter().map(rebuild::notes::Carried::from).collect();
            if open.as_ref() == Some(&root) {
                if let Some(ws) = self.workspace.as_mut() {
                    let _ = ws.reload();
                }
                if !left.is_empty() {
                    if matches!(self.state.feed.last(), Some(FeedItem::Paused)) {
                        self.state.feed.pop();
                        if let Some(read) = self.conversation_jobs.reading.as_mut().filter(|read| read.root == root) {
                            read.retained_items = read.retained_items.min(self.state.feed.len());
                        }
                    }
                    self.state.feed.push(FeedItem::User(UserItem::new(shown.clone(), pictures.clone())));
                    self.resume_with_notes(message, shown, pictures, carried_notes);
                }
            } else if !left.is_empty() {
                // Another project's notes start its next run in the background.
                let Ok(ws) = Workspace::open(&root) else { continue };
                let Some(backend) = self.builder_backend(ws.manifest.builder.as_deref()) else { continue };
                let opts = RunOptions { carried_notes, ..self.run_options(Some(backend), Some(message), Some(shown), pictures) };
                if let Err(e) = self.launch(ws, opts) {
                    self.toast(e.message, true);
                }
            }
            // With no note going next, a request lined up for after the build may start now
            // (`crate::follow_ups`); a note's run comes first, and the queue waits for it.
            if left.is_empty() && self.after_build(&root, *ok, *paused) {
                next_starting.push(root);
            }
        }
        // Said only once nothing more is coming: a note left for the builder starts another run,
        // and so does a queued request. A build that didn't end ready never starts one, so a
        // problem is told at once.
        for (Ending { root, ok, paused, run, .. }, replaced) in finished {
            // Not one the person paused: they're here.
            let again = self.runs.get(&root).map(RebuildRun::started) != run;
            let queued_next = ok && next_starting.contains(&root);
            if !paused && !replaced && !again && !queued_next && self.runs.position(&root).is_none() {
                let event = if ok { crate::tell::Event::Finished } else { crate::tell::Event::Failed };
                self.notices.push(crate::tell::Told::project(event, &root));
            }
        }
    }

    pub fn preview_url(&self) -> Option<String> {
        self.open_run().and_then(RebuildRun::preview_url).or_else(|| self.preview.clone())
    }

    /// Open the built website in the browser (starting a local preview with project_preview if
    /// needed).
    pub fn open_preview(&mut self, ctx: &egui::Context) {
        if let Some(url) = self.preview_url() {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        } else if let Some(ws) = &self.workspace {
            let root = ws.root.clone();
            self.act("project_preview", serde_json::json!({"project": root}), tr("Preview the website"));
        }
    }

    /// Pictures of the original: straight into the open project, else kept with the draft until
    /// Start. The size check runs on a worker.
    pub fn add_pictures(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        if self.state.screen == Screen::Project
            && let Some(ws) = self.workspace.clone()
        {
            self.check_pictures(files, PictureTarget::Project(ws.root));
            return;
        }
        self.check_pictures(files, PictureTarget::Make);
    }

    /// Read picture sizes off the UI thread, then apply the result on it.
    fn check_pictures(&mut self, files: Vec<PathBuf>, target: PictureTarget) {
        match &target {
            PictureTarget::Attach(Some(root)) => *self.pending_attach_checks.entry(root.clone()).or_default() += 1,
            PictureTarget::Attach(None) => {}
            PictureTarget::Make => self.pending_make_checks += 1,
            PictureTarget::Project(_) => {}
        }
        // Only a message takes videos; pictures of the original are pictures only.
        let videos = matches!(target, PictureTarget::Attach(_));
        self.jobs.spawn(tr("Add pictures"), false, move |_| {
            let refused = oversized_name(&files, videos);
            Ok(Done::PicturesChecked { files, refused, target })
        });
    }

    /// Add pictures and videos that already passed the worker check to the project prompt box.
    fn attach_checked(&mut self, files: Vec<PathBuf>) {
        let list = &mut self.state.project_attachments;
        for f in files {
            if craft_anything_engine::workspace::is_attachment(&f) && !list.contains(&f) {
                list.push(f);
            }
        }
    }

    /// Keep checked pictures with a project the person switched away from, so their saved Send
    /// can use them when they come back.
    fn keep_attachments(&mut self, root: &Path, files: Vec<PathBuf>) {
        let saved = self.state.unsent.entry(root.to_path_buf()).or_default();
        for f in files {
            if !saved.1.contains(&f) {
                saved.1.push(f);
            }
        }
    }

    /// Add pictures that already passed the worker check to Make's draft.
    fn add_pictures_checked(&mut self, files: Vec<PathBuf>) {
        let d = &mut self.state.make.pictures;
        for f in files {
            if craft_anything_engine::workspace::is_picture(&f) && !d.contains(&f) {
                d.push(f);
            }
        }
    }

    /// Show the same refusal paste uses, or a video's own limit.
    fn show_picture_refused(&mut self, name: &str) {
        if craft_anything_engine::workspace::is_video(Path::new(name)) {
            self.toast(trf("{name} can't be attached: a message takes videos up to 100 MB.", &[("name", name)]), true);
        } else {
            self.toast(trf("{name} can't be attached: a message takes pictures up to 20 MB.", &[("name", name)]), true);
        }
    }

    /// The worker checked the pictures: refuse them, attach them, keep them for Make, or copy
    /// them into the project that is still open.
    pub(crate) fn pictures_checked(&mut self, files: Vec<PathBuf>, refused: Option<String>, target: PictureTarget) {
        if let Some(name) = refused {
            self.show_picture_refused(&name);
            self.picture_check_finished(&target, true);
            return;
        }
        match &target {
            PictureTarget::Attach(root) => {
                let showing = root.as_ref().is_none_or(|r| self.workspace.as_ref().is_some_and(|w| &w.root == r));
                if showing {
                    self.attach_checked(files);
                } else if let Some(root) = root {
                    self.keep_attachments(root, files);
                }
            }
            PictureTarget::Make => {
                if let Some(draft) = self.start_after_pictures.as_mut() {
                    for f in &files {
                        if craft_anything_engine::workspace::is_picture(f) && !draft.pictures.contains(f) {
                            draft.pictures.push(f.clone());
                        }
                    }
                }
                self.add_pictures_checked(files);
            }
            PictureTarget::Project(root) => {
                let showing = self.state.screen == Screen::Project;
                let ws = self.workspace.clone().filter(|w| &w.root == root);
                if let Some(ws) = ws.filter(|_| showing) {
                    self.jobs.spawn(tr("Add pictures"), false, move |_| Ok(Done::PicturesAdded(ws.add_references(&files).map_err(|e| e.message))));
                } else {
                    self.toast(tr("The pasted picture wasn't attached: another screen was opened meanwhile."), true);
                }
            }
        }
        self.picture_check_finished(&target, false);
    }

    /// One worker check finished: clear its wait, then send or start if that was the last check for
    /// the destination the person is waiting on.
    fn picture_check_finished(&mut self, target: &PictureTarget, refused: bool) {
        if let PictureTarget::Attach(Some(root)) = target {
            if let Some(left) = self.pending_attach_checks.get_mut(root) {
                *left = left.saturating_sub(1);
                if *left == 0 {
                    self.pending_attach_checks.remove(root);
                }
            }
            if refused {
                self.send_after_checks.remove(root);
            } else if !self.pending_attach_checks.contains_key(root)
                && self.send_after_checks.contains(root)
                && self.workspace.as_ref().is_some_and(|w| &w.root == root)
            {
                self.send_after_checks.remove(root);
                self.send_message();
            }
        }
        if !matches!(target, PictureTarget::Make) {
            return;
        }
        self.pending_make_checks = self.pending_make_checks.saturating_sub(1);
        if refused {
            self.start_after_pictures = None;
            return;
        }
        if self.pending_make_checks == 0
            && let Some(draft) = self.start_after_pictures.take()
            && draft == self.state.make
        {
            self.start_draft(draft);
        }
    }

    pub(crate) fn pictures_added(&mut self, added: Result<usize, String>) {
        match added {
            Ok(0) => self.toast(tr("Those aren't pictures we can use (PNG, JPEG, WebP or GIF, up to 20 MB)."), true),
            Ok(n) => self.toast(trf("Added {n} picture(s). The builder uses them from your next change.", &[("n", &n.to_string())]), false),
            Err(e) => self.toast(format!("{} {}", tr("Couldn't add the pictures:"), e), true),
        }
        self.refresh_side_panel();
    }

    /// Start a program this project built, in its own window (only ever on the person's click).
    /// Choose what the builder's questions get in this project. Shown at once; saved by the tool.
    pub fn set_questions(&mut self, root: &Path, mode: craft_anything_engine::workspace::Questions) {
        if let Some(ws) = self.workspace.as_mut().filter(|w| w.root == root) {
            ws.manifest.questions = Some(mode);
        }
        self.act("project_questions_set", serde_json::json!({"project": root, "mode": mode}), tr("Choose what the builder's questions get"));
    }

    /// Start the finished game or app (project_play: its own window, no console behind it).
    pub fn play(&mut self, ws: &Workspace) {
        self.act("project_play", serde_json::json!({"project": ws.root}), tr("Start it"));
    }

    pub fn thumb_ready(&mut self, path: PathBuf, image: Option<egui::TextureHandle>) {
        self.thumbs.insert(path, image.map_or(Thumb::Missing, Thumb::Ready));
    }

    /// A screenshot thumbnail (the top of the page), read and decoded on a worker the first time.
    /// Kept for the open project only (see `tick`).
    pub(crate) fn thumb(&mut self, ctx: &egui::Context, path: &Path) -> Thumb {
        if let Some(t) = self.thumbs.get(path) {
            return t.clone();
        }
        self.thumbs.insert(path.to_path_buf(), Thumb::Loading);
        let (p, ctx) = (path.to_path_buf(), ctx.clone());
        self.jobs.spawn("Load a screenshot", false, move |_| {
            use craft_anything_engine::tools::web_common::{crop, decode_png, resize};
            let image = std::fs::read(&p).ok().and_then(|b| decode_png(&b).ok()).map(|img| {
                let top = crop(&img, img.width, img.height.min(THUMB_TOP));
                // Shown at most half the feed wide: twice that is sharp on a high-density screen.
                let top = if top.width > THUMB_WIDTH { resize(&top, THUMB_WIDTH, (top.height * THUMB_WIDTH / top.width).max(1)) } else { top };
                let ci = egui::ColorImage::from_rgba_unmultiplied([top.width as usize, top.height as usize], &top.rgba);
                ctx.load_texture(p.display().to_string(), ci, egui::TextureOptions::LINEAR)
            });
            Ok(Done::Thumb { path: p, image })
        });
        Thumb::Loading
    }
}

impl CraftApp {
    /// A small picture of each file in `files` for its chip in a prompt box, decoded on a worker
    /// the first time it's asked for (`None` until then, or if it can't be read). Pictures no
    /// prompt box holds any more are forgotten.
    pub fn previews(&mut self, ctx: &egui::Context, files: &[PathBuf]) -> Vec<Option<egui::TextureHandle>> {
        let (attached, make) = (&self.state.project_attachments, &self.state.make.pictures);
        self.previews.retain(|p, _| attached.contains(p) || make.contains(p) || files.contains(p));
        files.iter().map(|p| self.preview(ctx, p)).collect()
    }

    fn preview(&mut self, ctx: &egui::Context, path: &Path) -> Option<egui::TextureHandle> {
        if let Some(t) = self.previews.get(path) {
            return if let Thumb::Ready(t) = t { Some(t.clone()) } else { None };
        }
        // A video has no picture to show (nothing here decodes video): its chip shows its name.
        if !craft_anything_engine::workspace::is_picture(path) {
            self.previews.insert(path.to_path_buf(), Thumb::Missing);
            return None;
        }
        self.previews.insert(path.to_path_buf(), Thumb::Loading);
        let (p, ctx) = (path.to_path_buf(), ctx.clone());
        self.jobs.spawn(tr("Load a picture"), false, move |_| {
            use craft_anything_engine::tools::web_common::{decode_picture, resize};
            // The same size limit as attaching: a larger file wouldn't be sent anyway.
            let small = std::fs::metadata(&p).is_ok_and(|m| m.len() <= 20 * 1024 * 1024);
            let image =
                small.then(|| std::fs::read(&p).ok()).flatten().and_then(|b| decode_picture(&b).ok()).filter(|i| i.width > 0 && i.height > 0).map(|img| {
                    let longest = img.width.max(img.height);
                    // In u64: a picture's own sizes can be anything up to the decode budget.
                    let scaled = |side: u32| u32::try_from(u64::from(side) * u64::from(PREVIEW_PIXELS) / u64::from(longest)).unwrap_or(PREVIEW_PIXELS).max(1);
                    let img = if longest > PREVIEW_PIXELS { resize(&img, scaled(img.width), scaled(img.height)) } else { img };
                    let ci = egui::ColorImage::from_rgba_unmultiplied([img.width as usize, img.height as usize], &img.rgba);
                    ctx.load_texture(format!("preview:{}", p.display()), ci, egui::TextureOptions::LINEAR)
                });
            Ok(Done::Preview { path: p, image })
        });
        None
    }

    pub fn preview_ready(&mut self, path: PathBuf, image: Option<egui::TextureHandle>) {
        // Removed from the box while it was decoded: nothing shows it.
        if self.previews.contains_key(&path) {
            self.previews.insert(path, image.map_or(Thumb::Missing, Thumb::Ready));
        }
    }
}

/// The longest side of an attachment's picture as decoded (twice its hover size in points, so
/// it's sharp on a high-density screen).
const PREVIEW_PIXELS: u32 = 720;

/// How much of a page's screenshot a thumbnail shows (from the top), and its widest, in pixels.
const THUMB_TOP: u32 = 1800;
const THUMB_WIDTH: u32 = 720;

/// A screenshot thumbnail: being read, ready, or not there (no file, or not a PNG we can read).
#[derive(Clone)]
pub enum Thumb {
    Loading,
    Ready(egui::TextureHandle),
    Missing,
}

/// How a step of the plan is shown. A step a run left open is "Stopped here" between runs (#504);
/// while a run works it is still to do, not where that run stopped (#3096).
pub(crate) fn plan_status_shown(status: PlanStatus, working: bool) -> PlanStatus {
    if working && status == PlanStatus::Stopped { PlanStatus::Todo } else { status }
}

/// The open project's checklist, if the builder made one and the person hasn't folded it (#504).
fn plan(app: &mut CraftApp) -> Option<&[PlanStep]> {
    app.known.update(&app.state.feed);
    app.known.plan(&app.state.feed)
}

/// How tall the plan's steps get before they scroll, unless the person dragged the divider above
/// the plan to another height (#826), and the least they can be dragged to.
const PLAN_HEIGHT: f32 = 240.0;
const PLAN_MIN: f32 = 48.0;
/// Where the height the plan's steps were shown at is kept between frames.
const PLAN_SHOWN: &str = "plan-steps-shown";

/// The divider between the feed and the plan. Dragging it (or Up and Down while it has focus)
/// sets how tall the plan's steps are, kept across restarts; a double-click goes back to the usual
/// height. `shown` is the height the steps had on the last frame.
fn plan_divider(ui: &mut Ui, t: &Tokens, height: &mut Option<f32>, shown: f32) {
    let hint = tr("Drag to give the plan more or less room; double-click to reset");
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 10.0), egui::Sense::click_and_drag());
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Splitter, true, &hint));
    let resp = resp.on_hover_cursor(egui::CursorIcon::ResizeVertical).tip(&hint);
    let active = resp.hovered() || resp.dragged() || resp.has_focus();
    ui.painter().rect_filled(egui::Rect::from_center_size(rect.center(), Vec2::new(36.0, 3.0)), 2.0, if active { t.text_faint } else { t.card_border });
    widgets::focus_ring(ui, &resp, rect);
    let mut by = -resp.drag_delta().y;
    if resp.has_focus() {
        ui.memory_mut(|m| m.set_focus_lock_filter(resp.id, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
        by += ui.input(|i| f32::from(i8::from(i.key_pressed(egui::Key::ArrowUp)) - i8::from(i.key_pressed(egui::Key::ArrowDown)))) * 24.0;
    }
    if resp.double_clicked() {
        *height = None;
    } else if by != 0.0 {
        let most = (ui.ctx().content_rect().height() * 0.6).max(PLAN_MIN);
        // Shrinking starts from the height shown, since a small window may cap a taller saved
        // one (#2597); growing keeps that saved height for when the window grows.
        let from = height.unwrap_or(shown);
        let from = if by < 0.0 { from.min(shown) } else { from };
        *height = Some((from + by).clamp(PLAN_MIN, most));
    }
}

/// The builder's checklist, pinned above the prompt box: what's done, what it's on now, what's
/// next, and while it works how long it has been at it. Shown while it works, and afterwards only
/// if something was left undone. `fold` offers a control to fold it away (between runs); the
/// returned flag says the person pressed it. Its steps scroll past `height`; the height they
/// were shown at is kept under `shown_id` for the divider above.
fn checklist(ui: &mut Ui, steps: &[PlanStep], t: &Tokens, began: Option<std::time::Instant>, fold: bool, height: f32, shown_id: egui::Id) -> bool {
    let done = steps.iter().filter(|s| s.status == PlanStatus::Done).count();
    let mut folded = false;
    widgets::card(t).inner_margin(theme::pad::ROW).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            widgets::caption(ui, "Plan");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if fold && icons::button(ui, Meaning::Fold.icon(), theme::ControlSize::Small, false, &tr("Fold the plan")).clicked() {
                    folded = true;
                }
                if let Some(b) = began {
                    ui.label(RichText::new(crate::usage::duration_words(b.elapsed())).font(theme::mono(theme::CODE)).color(t.text_faint));
                    ui.add(crate::widgets::Spinner::new().size(theme::icon::XS).color(t.accent));
                    ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
                }
                ui.label(
                    RichText::new(trf("{done} of {all} done", &[("done", &done.to_string()), ("all", &steps.len().to_string())]))
                        .font(theme::mono(theme::CODE))
                        .color(t.text_faint),
                );
            });
        });
        ui.add_space(theme::space::SM);
        let list = egui::ScrollArea::vertical()
            .named(tr("Plan"))
            .id_salt("plan-steps")
            .max_height(height)
            .min_scrolled_height(height)
            .auto_shrink([false, true])
            .show(ui, |ui| plan_steps(ui, steps, t, began.is_some()));
        ui.data_mut(|d| d.insert_temp(shown_id, list.inner_rect.height()));
    });
    folded
}

/// The plan's steps, one row each: done, doing, to do, or where a run stopped. `working`: the
/// build is running, so a stopped step reads as to do.
pub(crate) fn plan_steps(ui: &mut Ui, steps: &[PlanStep], t: &Tokens, working: bool) {
    for s in steps {
        let status = plan_status_shown(s.status, working);
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), egui::Sense::hover());
            match status {
                PlanStatus::Done => {
                    ui.painter().circle_filled(r.center(), 7.0, t.success);
                    icons::paint(ui, r.shrink(4.0), crate::icons::Meaning::Chosen.icon(), theme::icon::XS, t.canvas);
                }
                PlanStatus::Doing => {
                    ui.painter().circle_stroke(r.center(), 6.5, egui::Stroke::new(1.5, t.accent));
                    ui.painter().circle_filled(r.center(), 3.0, t.accent);
                }
                PlanStatus::Todo => {
                    ui.painter().circle_stroke(r.center(), 6.5, egui::Stroke::new(1.0, t.field_border));
                }
                // #504: a run ended with this step open.
                PlanStatus::Stopped => {
                    ui.painter().circle_stroke(r.center(), 6.5, egui::Stroke::new(1.5, t.warning));
                    ui.painter().circle_filled(r.center(), 3.0, t.warning);
                }
            }
            let text = RichText::new(&s.text).size(theme::BODY);
            let text = match status {
                PlanStatus::Done => text.color(t.text_faint).strikethrough(),
                PlanStatus::Doing => text.color(t.text).strong(),
                PlanStatus::Todo => text.color(t.text_dim),
                PlanStatus::Stopped => text.color(t.text_dim),
            };
            let resp = ui.add(egui::Label::new(text).wrap());
            if status == PlanStatus::Stopped {
                // Sighted users get the warning marker above; screen readers
                // get the status through the accessible label and the text.
                let name = format!("{}: {}", s.text, tr("Stopped here"));
                resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, &name));
                ui.label(RichText::new(tr("Stopped here")).size(theme::SMALL).color(t.warning));
            }
        });
    }
}

/// What the Project screen shows from the project's files, read on a worker when the project
/// opens and as its run reports (at most once a second), never while drawing: a slow or offline
/// drive must not freeze the window.
#[derive(Debug, Clone, Default)]
pub struct Facts {
    pub root: PathBuf,
    /// A built website to open.
    pub site: bool,
    /// A built program to start.
    pub program: bool,
    /// Pictures of the original to match.
    pub references: usize,
    /// An API builder's conversation is kept, also from a turn that ended before any reply.
    pub transcript: bool,
    /// Generated assets: how many, what they cost.
    pub assets: (usize, f64),
    /// The builder's open questions, most important first.
    pub open_questions: Vec<String>,
}

impl Facts {
    pub fn read(ws: &Workspace, godot: Option<&Path>, cargo: &CargoEnv) -> Facts {
        let dir = ws.app_dir();
        let a = ws.assets();
        Facts {
            root: ws.root.clone(),
            site: rebuild::site_dir(&dir).is_some(),
            program: craft_anything_engine::outputs::launch_in(&dir, godot, cargo).is_some(),
            references: ws.references().len(),
            transcript: ws.transcript_path().is_file(),
            // Summed from +0.0: an empty f64 `sum()` is -0.0, shown as "$-0.00".
            // A failed generation that may have been charged has a cost but no file.
            assets: (a.iter().filter(|x| !x.file.is_empty()).count(), a.iter().fold(0.0, |s, x| s + x.cost_usd)),
            open_questions: craft_anything_ai::rebuild::self_check::open_questions(ws).into_iter().map(|u| u.question).collect(),
        }
    }
}

/// Reading [`Facts`]: whether it's wanted again, the read under way, and when the last began.
#[derive(Debug, Default)]
pub struct FactsReader {
    wanted: bool,
    job: Option<u64>,
    at: Option<std::time::Instant>,
}

impl CraftApp {
    /// Read the open project's [`Facts`] again soon (on a worker).
    pub fn refresh_side_panel(&mut self) {
        self.facts_reader.wanted = true;
    }

    /// Start a wanted read when none is under way and the last began a second ago or more.
    pub(crate) fn read_facts(&mut self, ctx: &egui::Context) {
        const EVERY: std::time::Duration = std::time::Duration::from_secs(1);
        let r = &mut self.facts_reader;
        let Some(ws) = self.workspace.clone().filter(|_| r.wanted && r.job.is_none()) else { return };
        if let Some(wait) = r.at.map(|at| EVERY.saturating_sub(at.elapsed())).filter(|w| !w.is_zero()) {
            ctx.request_repaint_after(wait);
            return;
        }
        let godot = self.game_engines.as_ref().and_then(|i| i.best(craft_anything_engines::game::Builder::Godot)).map(|i| i.program.clone());
        let cargo = self.cargo_env.clone();
        r.wanted = false;
        r.at = Some(std::time::Instant::now());
        r.job = Some(self.jobs.spawn("Read the project", false, move |_| Ok(Done::Facts(Facts::read(&ws, godot.as_deref(), &cargo)))));
    }

    pub(crate) fn facts_read(&mut self, job: u64, facts: Option<Facts>) {
        if self.facts_reader.job == Some(job) {
            self.facts_reader.job = None;
        }
        if let Some(f) = facts.filter(|f| self.workspace.as_ref().is_some_and(|w| w.root == f.root)) {
            self.facts = f;
        }
    }

    /// What "Raise the budget" adds: the default budget from Settings (or $5 when that is 0).
    pub(crate) fn asset_budget_step(&self) -> f64 {
        let b = self.settings.assets.budget();
        if b > 0.0 { b } else { craft_anything_engine::workspace::ASSET_BUDGET_USD }
    }

    /// Give the open project another [`Self::asset_budget_step`] for generated assets, through
    /// the project_assets_budget tool.
    fn raise_asset_budget(&mut self) {
        let step = self.asset_budget_step();
        let Some(ws) = self.workspace.as_mut() else { return };
        // The builder's tools may have changed the manifest; start from what's on disk.
        let _ = ws.reload();
        let params = serde_json::json!({"project": ws.root, "budget_usd": (ws.manifest.asset_budget_usd + step).min(10_000.0)});
        self.act("project_assets_budget", params, tr("Raise the asset budget"));
    }

    /// Set a project's unreadable usage record aside so its builds are counted again, through the
    /// project_usage_reset tool.
    pub(crate) fn reset_usage(&mut self, root: &Path) {
        self.act(USAGE_RESET_TOOL, serde_json::json!({"project": root}), tr("Count the usage again"));
    }

    /// After project_usage_reset: read the new record, or say why it wasn't set aside.
    pub(crate) fn usage_reset(&mut self, result: Result<serde_json::Value, craft_anything_engine::evidence::ToolError>) {
        match result {
            Ok(v) => {
                if let Some(root) = v["project"].as_str().map(PathBuf::from)
                    && let Some(clock) = self.usage.get_mut(&root)
                {
                    // Only the record is read again: a running build's clock goes on from its start.
                    clock.read(&root);
                }
                self.toast(tr("Set aside as usage.unreadable.json. Builds are counted again from now."), false);
            }
            Err(e) => {
                let why = tr("Couldn't set the usage record aside.");
                self.toast(format!("{why} {}", e.for_people()), true);
            }
        }
    }

    /// After project_assets_budget, project_assets_allow, project_build_budget or
    /// project_command_limit: show the project's new settings.
    pub(crate) fn assets_changed(&mut self) {
        if let Some(ws) = self.workspace.as_mut() {
            let _ = ws.reload();
        }
        self.refresh_side_panel();
    }

    /// Set the open project's build spending limit (`None`: no limit), through the
    /// project_build_budget tool. Its control waits until this is saved.
    fn set_build_budget(&mut self, root: &Path, limit: Option<f64>) {
        let params = match limit {
            Some(usd) => serde_json::json!({"project": root, "budget_usd": usd}),
            None => serde_json::json!({"project": root, "no_limit": true}),
        };
        let job = self.act(BUILD_BUDGET_TOOL, params, tr("Set a project's build spending limit"));
        self.limit_jobs.insert(BUILD_BUDGET_TOOL, job);
    }

    /// Set the open project's own command time limit (`None`: the one in Settings), through the
    /// project_command_limit tool. Its control waits until this is saved.
    fn set_command_limit(&mut self, root: &Path, minutes: Option<u32>) {
        let params = match minutes {
            Some(m) => serde_json::json!({"project": root, "minutes": m}),
            None => serde_json::json!({"project": root, "from_settings": true}),
        };
        let job = self.act(COMMAND_LIMIT_TOOL, params, tr("Set a project's command time limit"));
        self.limit_jobs.insert(COMMAND_LIMIT_TOOL, job);
    }
}

/// The spending limits offered on the project page; another amount is set with the CLI.
const SPENDING_CHOICES: [f64; 5] = [5.0, 10.0, 25.0, 50.0, 100.0];
/// The command time limits offered on the project page, in minutes.
const COMMAND_CHOICES: [u32; 7] = [10, 20, 30, 60, 120, 240, 480];

/// "45 min", "2 h", "1 h 30 min".
fn minutes_words(minutes: u64) -> String {
    let (h, m) = (minutes / 60, minutes % 60);
    match (h, m) {
        (0, m) => trf("{n} min", &[("n", &m.to_string())]),
        (h, 0) => trf("{n} h", &[("n", &h.to_string())]),
        (h, m) => format!("{} {}", trf("{n} h", &[("n", &h.to_string())]), trf("{n} min", &[("n", &m.to_string())])),
    }
}

/// A limit's name and its drop-down, the drop-down named by its label: beside it when both fit,
/// else under it. `choices` are the texts its list shows. While a change to it is being saved
/// (`saving`) it can't be opened, so the last choice is the one saved.
fn limit_choice(ui: &mut Ui, label: &str, id: &str, selected: String, choices: &[String], saving: bool, add: impl FnOnce(&mut Ui)) {
    let t = Tokens::get(ui.ctx());
    let name = RichText::new(tr(label)).color(t.text);
    // As wide as its longest choice, so picking another doesn't move it, and never past the card:
    // one that ran past it widened the project's side panel, and the feed was drawn over the
    // panel's left edge (#2943). egui doesn't move a drop-down under its name by itself.
    let spacing = ui.spacing();
    let chrome = 2.0 * spacing.button_padding.x + spacing.icon_width + spacing.icon_spacing;
    let widest = choices.iter().chain([&selected]).map(|c| widgets::label_galley(ui, c, widgets::CONTROL_TEXT, t.text).size().x).fold(0.0_f32, f32::max);
    let width = (widest + chrome).ceil();
    let name_width =
        egui::WidgetText::from(name.clone()).into_galley(ui, Some(egui::TextWrapMode::Extend), f32::INFINITY, egui::FontSelection::Default).size().x;
    let beside = name_width + spacing.item_spacing.x + width <= ui.available_width();
    let row = |ui: &mut Ui| {
        let name = ui.label(name);
        let r = ui.add_enabled_ui(!saving, |ui| widgets::combo(ui, widgets::dropdown(id), width, selected, add).response).inner;
        r.labelled_by(name.id).off_tip(tr("Saving the last change…"));
    };
    if beside {
        widgets::control_line(ui, row);
    } else {
        ui.vertical(row);
    }
}

/// What the command time limit doesn't reach on `builder`'s builds, if anything: its own shell
/// commands, unless we run or limit them. The ones it runs through our tools keep it (#2973).
pub(crate) fn command_limit_note(builder: &craft_anything_ai::BackendConfig) -> Option<String> {
    use craft_anything_ai::cli_agents::grants;
    if grants::shell_limit(builder).by_us() {
        return None;
    }
    // Each text stays a literal in its own `trf` call, so the translation check finds it.
    let name = [("builder", builder.name.as_str())];
    Some(if grants::has_tool_server(builder) {
        trf(
            "Craft Anything doesn't set the time limit of {builder}'s own commands, so this limit reaches only the ones it runs through Craft Anything. A command that runs long is named in the build's feed.",
            &name,
        )
    } else {
        trf(
            "Craft Anything doesn't run {builder}'s commands or set their time limit, so this limit doesn't reach them. A command that runs long is named in the build's feed.",
            &name,
        )
    })
}

/// A plain note under a limit.
fn limit_note(ui: &mut Ui, text: String) -> egui::Response {
    let t = Tokens::get(ui.ctx());
    ui.add(egui::Label::new(RichText::new(text).color(t.text_dim).size(theme::CAPTION).line_height(Some(theme::leading(theme::CAPTION)))).wrap())
}

/// The dialog with the build limits of the project in `root` (the More menu's "Build limits…").
pub(crate) fn limits_modal(app: &mut CraftApp, ui: &mut Ui, root: &Path, close: &mut bool) {
    let Some(ws) = app.workspace.clone().filter(|w| w.root == root) else {
        *close = true;
        return;
    };
    ui.label(theme::heading(tr("Build limits"), theme::SECTION));
    ui.add_space(theme::space::MD);
    limits_card(app, ui, &ws);
    ui.add_space(theme::space::LG);
    if widgets::primary(ui, "Done").clicked() {
        *close = true;
    }
}

/// The project's two build limits (#399, #2429), each with a way to change it through its tool:
/// what builds billed to an API key may spend and what they were billed so far, and how long one
/// of the builder's commands may run. Each says when the chosen builder isn't held by it.
fn limits_card(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    let m = &ws.manifest;
    let builder = app.resolve_builder(m.builder.as_deref()).and_then(|name| app.backends.iter().find(|b| b.name == name).cloned());
    // The spending limit, and what API keys were billed so far.
    let limit = m.build_budget();
    let shown = limit.map_or_else(|| tr("No limit"), |usd| format!("${usd:.2}"));
    let amounts = SPENDING_CHOICES.map(|usd| format!("${usd:.2}"));
    let choices: Vec<String> = std::iter::once(tr("No limit")).chain(amounts.iter().cloned()).collect();
    let mut pick_budget = None;
    let saving = app.limit_jobs.contains_key(BUILD_BUDGET_TOOL);
    limit_choice(ui, "Spending limit", "project-build-budget", shown, &choices, saving, |ui| {
        if widgets::menu_item(ui, limit.is_none(), choices[0].clone()).clicked() && limit.is_some() {
            pick_budget = Some(None);
        }
        for (usd, words) in SPENDING_CHOICES.into_iter().zip(&amounts) {
            let on = limit.is_some_and(|l| (l - usd).abs() < 0.005);
            if widgets::menu_item(ui, on, words.clone()).clicked() && !on {
                pick_budget = Some(Some(usd));
            }
        }
    });
    // An unreadable usage record is never shown as nothing billed, and one counted again since it
    // was set aside is a lower bound.
    match app.usage.get(&ws.root) {
        Some(c) if c.unreadable => {
            limit_note(ui, tr("What API keys were billed isn't known: the usage record can't be read."));
        }
        Some(c) => {
            let r = limit_note(ui, trf("Billed to API keys so far: {amount}", &[("amount", &c.api_billed_words())]));
            if c.saved.restarted {
                r.tip(c.tip("Every build of this project."));
            }
        }
        None => {}
    }
    // Only what Craft Anything's own builder is billed on a key counts (the check's own rule).
    let not_counted = |b: &craft_anything_ai::BackendConfig| match craft_anything_ai::billing_of(b) {
        craft_anything_ai::Billing::ApiKey => None,
        // Over SSH, the limit holds only when the agent's own check can say what it is billed to
        // (R5.3); the wording says which of the two cases this builder is.
        craft_anything_ai::Billing::AgentSignIn if b.ssh_host.as_deref().is_some_and(|h| !h.trim().is_empty()) => {
            let checked = craft_anything_ai::cli_agents::adapter_for(&b.model).remote_billing_check();
            Some(trf(
                if checked {
                    "{builder} runs on another computer over SSH. When a build starts, Craft Anything asks it what it is billed to: if it uses an API key, its reported spending counts against this limit (checked between the builder's turns, so one turn may go over; an agent that takes a budget cap also stops itself at what is left). Builds on a plan don't count."
                } else {
                    "{builder} runs on another computer over SSH, where Craft Anything can't ask whether it uses an API key, so this limit doesn't hold its builds."
                },
                &[("builder", &b.name)],
            ))
        }
        craft_anything_ai::Billing::AgentSignIn => Some(trf(
            "If {builder} uses an API key, the spending it reports counts against this limit. It is checked between the builder's turns, so one turn may go over the limit; Claude Code also stops itself at what is left. Builds on a plan don't count.",
            &[("builder", &b.name)],
        )),
        craft_anything_ai::Billing::OwnServer => {
            Some(trf("{builder} runs on a server of your own, so its builds aren't billed and don't count against this limit.", &[("builder", &b.name)]))
        }
        craft_anything_ai::Billing::Subscription => {
            Some(trf("{builder} isn't billed to an API key, so its builds don't count against this limit.", &[("builder", &b.name)]))
        }
    };
    if let Some(words) = builder.as_ref().and_then(not_counted) {
        limit_note(ui, words);
    }
    ui.add_space(theme::space::SM);
    // The command time limit in effect: the project's own, or the one in Settings.
    let settings_minutes = app.settings.build.command_limit().as_secs() / 60;
    let own = m.command_limit_minutes;
    let in_effect = app.settings.build.command_limit_for(m).as_secs() / 60;
    let shown = match own {
        Some(_) => minutes_words(in_effect),
        None => trf("{time}, from Settings", &[("time", &minutes_words(in_effect))]),
    };
    let times = COMMAND_CHOICES.map(|minutes| minutes_words(u64::from(minutes)));
    let choices: Vec<String> =
        std::iter::once(trf("From Settings ({time})", &[("time", &minutes_words(settings_minutes))])).chain(times.iter().cloned()).collect();
    let mut pick_minutes = None;
    let saving = app.limit_jobs.contains_key(COMMAND_LIMIT_TOOL);
    limit_choice(ui, "Command time limit", "project-command-limit", shown, &choices, saving, |ui| {
        if widgets::menu_item(ui, own.is_none(), choices[0].clone()).clicked() && own.is_some() {
            pick_minutes = Some(None);
        }
        for (minutes, words) in COMMAND_CHOICES.into_iter().zip(&times) {
            let on = own == Some(minutes);
            if widgets::menu_item(ui, on, words.clone()).clicked() && !on {
                pick_minutes = Some(Some(minutes));
            }
        }
    });
    if let Some(note) = builder.as_ref().and_then(command_limit_note) {
        limit_note(ui, note);
    }
    if let Some(b) = builder
        .as_ref()
        .filter(|b| matches!(craft_anything_ai::cli_agents::grants::shell_limit(b), craft_anything_ai::cli_agents::grants::ShellLimit::SetByUs(_)))
    {
        limit_note(
            ui,
            trf("A build {builder} is already running keeps the limit it started with; a change here applies from the next build.", &[("builder", &b.name)]),
        );
    }
    if let Some(limit) = pick_budget {
        app.set_build_budget(&ws.root, limit);
    }
    if let Some(minutes) = pick_minutes {
        app.set_command_limit(&ws.root, minutes);
    }
}

/// A game project's generated-assets switch, and "7 · $2.10 of $5.00" once it's on or assets were made.
fn asset_line(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    let t = Tokens::get(ui.ctx());
    if craft_anything_engines::game::Builder::from_stack(&ws.manifest.stack).is_none() {
        return;
    }
    widgets::caption(ui, "Generated assets");
    ui.add_space(theme::space::SM);
    crate::engine_ui::assets_toggle(app, ui, ws.manifest.generate_assets);
    let (n, spent) = app.facts.assets;
    if !ws.manifest.generate_assets && n == 0 && spent <= 0.0 {
        return;
    }
    ui.add_space(theme::space::SM);
    let budget = ws.manifest.asset_budget_usd;
    let amount = trf("{n} · ${spent} of ${budget}", &[("n", &n.to_string()), ("spent", &format!("{spent:.2}")), ("budget", &format!("{budget:.2}"))]);
    ui.label(RichText::new(amount).font(theme::mono(theme::CODE)).color(if spent >= budget { t.warning } else { t.text_dim }));
    let step = craft_anything_engines::assets::usd(app.asset_budget_step());
    if widgets::link(ui, &trf("Raise the budget by {amount}", &[("amount", &step)])).clicked() {
        app.raise_asset_budget();
    }
}

/// Which step is current, from the feed and the project's status, and whether it's being worked
/// on now (a paused or interrupted build shows where it stopped, not nothing).
pub(crate) fn current_step(app: &CraftApp, ws: &Workspace) -> Option<(Step, bool)> {
    let running = app.running();
    // A run that is going isn't done, whatever the one before it saved (#3096).
    if ws.manifest.status == Status::Ready && !running {
        return Some((Step::Done, false));
    }
    // Asking for a new conversation adds a line, and the build is still where it was.
    let last = app.state.feed.iter().rev().find_map(|i| match i {
        FeedItem::Step { step, .. } if !is_fresh_conversation_note(i) => Some(*step),
        _ => None,
    })?;
    // Before its first step, the last one in the feed is where the run before it ended.
    if running && last == Step::Done {
        return None;
    }
    Some((last, running))
}

/// The status a run saves as it says it is at `step` (`Worker::step`; Ready before Done).
fn status_at(step: Step) -> Status {
    match step {
        Step::Study => Status::Inspecting,
        Step::Build => Status::Building,
        Step::Check => Status::Checking,
        Step::Done => Status::Ready,
    }
}

// ---- screen -----------------------------------------------------------------------------------

/// A page shorter than this has a slimmer bar over it: the smallest window's is 480 points under
/// the title bar, 220 at 200%.
const SHORT_PAGE: f32 = 500.0;
/// The least the feed keeps when a tall composer needs the room: a few lines, still scrollable.
const MIN_FEED_HEIGHT: f32 = 80.0;

/// [`MIN_FEED_HEIGHT`], or half of a pane `available` high when that is less.
fn least_feed(available: f32) -> f32 {
    MIN_FEED_HEIGHT.min(available * 0.5)
}

/// About the least the plan takes pinned over the prompt box: its heading, a step and its margins.
const LEAST_PLAN: f32 = 72.0;
/// Asks the project's prompt box to take the keyboard on its next frame.
const FOCUS_PROMPT: &str = "project-focus-prompt";
/// How far down the composer the prompt box ends, measured each frame.
const PROMPT_BOX_BOTTOM: &str = "project-prompt-box-bottom";

/// Gives the project's prompt box the keyboard. Asked before the box is drawn, it takes it in the
/// same frame (and reads that frame's typing); asked after, on the next.
pub(crate) fn focus_prompt(ctx: &egui::Context) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::unique(FOCUS_PROMPT), true));
}

/// How far one press of an arrow key scrolls the conversation while it has the keyboard.
const FEED_STEP: f32 = 48.0;

pub fn show(app: &mut CraftApp, ui: &mut Ui) {
    let Some(ws) = app.workspace.clone() else {
        app.state.screen = Screen::Home;
        return;
    };
    crate::find::update(app);
    // What its builds took and used, saved in the project: loaded when it is first shown and
    // refreshed when it is reopened by `open_workspace_mode`. A run this app owns keeps the live
    // clock and tally; a stale saved read must not replace them.
    app.usage.entry(ws.root.clone()).or_insert_with(|| crate::usage::ProjectClock::load(&ws.root));
    let t = Tokens::get(ui.ctx());
    // The whole page, the bar included: what a side panel open over it dims.
    let page = ui.max_rect();
    // Its name, status, result and rare actions, over the side panel and the feed alike. On a short
    // page it is slimmer, so "Needs you" and the prompt box keep the height they need.
    let (bar_size, bar_pad) = if ui.available_height() < SHORT_PAGE {
        (theme::ControlSize::Small, egui::Margin::symmetric(theme::space::LG as i8, theme::space::XS as i8))
    } else {
        (theme::ControlSize::Medium, theme::pad::BAR)
    };
    egui::Panel::top("project-bar").frame(egui::Frame::new().fill(t.canvas).inner_margin(bar_pad)).show(ui, |ui| {
        // While messages are being selected, what to do with them, in the same room: nothing on
        // the page moves, and the bar stays in view without covering anything.
        crate::guard_ui(ui, "project bar", |ui| {
            if crate::selecting::on(app) { crate::selecting::bar(app, ui, bar_size) } else { crate::project_bar::show(app, ui, &ws, bar_size) }
        })
    });
    // The project's details sit on the right, where there's room for them beside a readable
    // feed; in a narrow window they are folded, and open over the feed (`panes`).
    crate::panes::side(app, ui, page, |app, ui| side(app, ui, &ws));
    let waiting = app.open_run().filter(|r| r.is_running()).map(RebuildRun::waiting).unwrap_or_default();
    let roomy = crate::panes::clear_of_tabs(chat::PANE_MARGIN);
    // While a pane slides the page has the width it will have, and the pane covers or uncovers its
    // right end: what is on it is laid out once, not on every frame.
    let page_to_be = app.state.panes.page_to_be();
    // What needs the person sits between the feed and the composer, at most its share of the
    // pane, and gives way to the composer before the feed does (it scrolls inside itself).
    app.known.update(&app.state.feed);
    let pending = app.known.pending.clone();
    // The builder's open questions, this project's only.
    let unknowns: Vec<String> = if app.facts.root == ws.root { app.facts.open_questions.clone() } else { Vec::new() };
    // What "Answer", "You decide" or a suggested next request wrote on the frame before goes
    // after what's in the prompt box, and the keyboard goes there; nothing is sent until the
    // person sends it.
    if let Some(words) = ui.data_mut(|d| d.remove_temp::<Option<String>>(egui::Id::unique(("needs-you-draft", &ws.root)))).flatten() {
        let input = &mut app.state.project_input;
        if !input.trim().is_empty() {
            input.push_str("\n\n");
        }
        input.push_str(&words);
        ui.data_mut(|d| d.insert_temp(egui::Id::unique(FOCUS_PROMPT), true));
    }
    // A queued request's Edit, pressed on the frame before: its words come back into the box.
    if let Some(id) = ui.data_mut(|d| d.remove_temp::<Option<u32>>(egui::Id::unique(("needs-you-edit", &ws.root)))).flatten() {
        app.edit_follow_up(id);
        ui.data_mut(|d| d.insert_temp(egui::Id::unique(FOCUS_PROMPT), true));
    }
    // After a build, with nothing waiting and the prompt box empty: what to ask for next.
    let suggestions = crate::try_next::shown(app, &ws, !pending.is_empty());
    // What the person lined up for after the build (`crate::follow_ups`).
    let (queued, queued_error) = match crate::follow_ups::read(app, &ws.root) {
        Ok(list) => (list, None),
        Err(why) => (Vec::new(), Some(why)),
    };
    let queued_shown = !queued.is_empty() || queued_error.is_some();
    let needs_you = !pending.is_empty() || !unknowns.is_empty() || !suggestions.is_empty() || queued_shown;
    let running = app.running();
    let steps: Option<Vec<PlanStep>> = plan(app).filter(|p| running || p.iter().any(|s| s.status != PlanStatus::Done)).map(<[PlanStep]>::to_vec);
    // The smallest window at 200% has no height for the prompt box as it usually is with what
    // waits and what answers it, or with a few lines of the feed: the page's margins and the box
    // give way then. With no height for a request even so, the feed keeps its whole card
    // (`needs_you::Need`).
    let slim = egui::Margin { top: theme::space::XXS as i8, bottom: theme::space::XXS as i8, ..roomy };
    // Tight, the gap between two items is gap enough over the prompt box.
    let gap_over_prompt = |tight: bool| if tight { 0.0 } else { chat::COMPOSER_GAP };
    let region_need = if pending.is_empty() {
        crate::needs_you::quiet_need(ui.ctx(), &ws.root, &unknowns, &queued, crate::follow_ups::held(app, &ws.root).is_some())
    } else {
        crate::needs_you::need(ui.ctx(), &ws.root, &pending, column(app, page_to_be.unwrap_or(ui.available_width()) - roomy.sum().x, roomy.right).0)
    };
    let page_height = ui.available_height();
    // With no request waiting the plan stays pinned over the prompt box, unless it is tight.
    let pinned_plan = if pending.is_empty() && steps.is_some() { LEAST_PLAN } else { 0.0 };
    let most_for_region = |ctx: &egui::Context, tight: bool| {
        let (margin, plan) = if tight { (slim, 0.0) } else { (roomy, pinned_plan) };
        (page_height - margin.sum().y - gap_over_prompt(tight) - theme::space::SM - least_composer(ctx, tight) - plan).max(0.0)
    };
    // With no region to make room for, the page is tight where the prompt box as it usually is would
    // leave the feed less than it keeps at the least.
    let usual_most = most_for_region(ui.ctx(), false);
    let region_fits = needs_you && usual_most.max(most_for_region(ui.ctx(), true)) >= region_need.tight;
    let tight = usual_most < if region_fits { region_need.tight } else { least_feed((page_height - roomy.sum().y).max(0.0)) };
    let region_most = most_for_region(ui.ctx(), tight);
    // The region is also where a tight page's plan is.
    let has_region = needs_you || (tight && steps.is_some());
    let (margin, composer_gap) = (if tight { slim } else { roomy }, gap_over_prompt(tight));
    egui::CentralPanel::default().frame(egui::Frame::new().fill(t.canvas).inner_margin(margin)).show(ui, |ui| {
        let (width, right) = (ui.available_width(), ui.max_rect().right());
        let to_be = page_to_be.map_or(width, |w| (w - margin.sum().x).max(0.0));
        let max_w = column(app, to_be, margin.right).0;
        // It starts where a column in the room there is now would, so it goes there with the pane.
        let pad = column(app, width, margin.right).1;
        let width = width.max(to_be);
        // What is past the room there is now isn't shown: the panel cuts it there.
        ui.set_max_width(width);
        // The feed gets what the prompt box leaves; the box grows with its text, so its height
        // is measured each frame and used on the next. It keeps a few lines even when a tall
        // composer needs the room, and the composer scrolls instead.
        let comp_id = ui.scope_id().with("project-composer-h");
        let text_id = comp_id.with("text-height");
        let comp_h = ui.data(|d| d.get_temp::<f32>(comp_id)).unwrap_or(110.0);
        let text_h = ui.data(|d| d.get_temp::<f32>(text_id)).unwrap_or_default();
        let available = ui.available_height().max(0.0);
        let min_feed = least_feed(available);
        let room_for_feed_and_composer = available - composer_gap - ui.spacing().item_spacing.y;
        // A pinned plan's steps get what's left after everything else, so in a small window they
        // scroll instead of pushing the prompt box's controls out of sight.
        let plan_shown = ui.data(|d| d.get_temp::<f32>(egui::Id::unique(PLAN_SHOWN))).unwrap_or(PLAN_HEIGHT);
        // The region's height is measured each frame, like the composer's, and the feed gets the rest.
        let region_id = egui::Id::unique(("needs-you-height", &ws.root));
        // The prompt box itself (and what's above it in the composer) is never squeezed; the rows
        // under it scroll in the composer as before. Measured on the frame before, like `comp_h`.
        let comp_must = ui.data(|d| d.get_temp::<f32>(egui::Id::unique(PROMPT_BOX_BOTTOM))).unwrap_or(comp_h).min(comp_h);
        // The region sits one item gap under the feed's last item (the gap the feed's content ends
        // with) and takes the composer's gap below it, so nothing is extra.
        let region_gap = 0.0;
        let region_cap = if !has_region {
            0.0
        } else {
            let share = crate::needs_you::SHARE * available;
            // With room for everything, what the feed can spare; in a small window, at least the
            // region's floor, taken from the feed, but never from the prompt box.
            let spare = room_for_feed_and_composer - comp_h - min_feed - region_gap;
            let most = if pending.is_empty() && !tight { (room_for_feed_and_composer - comp_must - region_gap).max(0.0) } else { region_most };
            let cap = spare.max(crate::needs_you::floor().min(most)).min(share).min(most);
            // What waits is never shown without what answers it: past its share if need be, or
            // not here at all.
            if !pending.is_empty() && most < region_need.tight {
                0.0
            } else {
                // With no request waiting, a tight page keeps a line of the feed too.
                let least = if pending.is_empty() && tight { region_need.tight } else { region_need.usual };
                cap.max(least.min(most))
            }
        };
        // "Go to what needs you": the keyboard goes to the region's first entry, never to a choice.
        // With no room for the region a request's whole card is in the feed, so it goes there; the
        // rest has no other place, so what to do is said. Nothing is left asked for later.
        if std::mem::take(&mut app.state.focus_needs_you) {
            if !needs_you {
                app.toast(tr("Nothing needs you right now."), false);
            } else if region_cap > 0.0 {
                crate::needs_you::ask_focus(ui.ctx(), &ws.root, &app.state.feed, &unknowns, queued_shown, !suggestions.is_empty());
            } else if let Some(first) = pending.first() {
                app.outline.goto = Some((ws.root.clone(), first.id.clone()));
            } else {
                app.toast(tr("There's no room here for what needs you. Make the window taller or zoom out to see it."), true);
            }
        }
        // Pinned plans, picture tiles and controls share the same height as the draft. Use
        // their measured height so a draft cannot grow into space they already occupy, nor into
        // what a waiting request needs to be answered.
        let kept = if pending.is_empty() && !tight { 0.0 } else { region_need.usual.min(region_cap) };
        let text_limit = room_for_feed_and_composer - min_feed - kept - (comp_h - text_h);
        // While something in it opens or folds it goes to its new height a step a frame, and the
        // feed gives way as it goes: one layout for each step, known before the feed is drawn.
        let region_slide = region_id.with("slide");
        let mut region_moves = false;
        let region_h = match ui.data(|d| d.get_temp::<f32>(region_id)) {
            _ if !has_region => 0.0,
            None => region_cap,
            Some(to) => {
                let h = crate::motion::size(ui.ctx(), region_slide, to, crate::motion::Motion::Fold);
                region_moves = h != to;
                (if h == to { h } else { egui::emath::GuiRounding::round_ui(h) }).min(region_cap)
            }
        } + region_gap;
        // The plan is one line there while a request waits, or while there's no height for it over
        // the prompt box; else it stays pinned.
        let plan_in_region = (!pending.is_empty() || tight) && region_cap > 0.0;
        let limits =
            Room { pane: available, text: text_limit, plan: (room_for_feed_and_composer - min_feed - (comp_h - plan_shown)).max(0.0), plan_in_region, tight };
        // The feed keeps its few lines unless the prompt box and what needs the person need them.
        let feed_floor = min_feed.min(room_for_feed_and_composer - comp_must - region_h).max(0.0);
        let feed_h = (room_for_feed_and_composer - comp_h - region_h).max(feed_floor);
        // The requests "Needs you" shows this frame: their items in the feed are one compact row
        // each, so their choices are on screen once. With no room for the region (a pane the
        // prompt box alone fills), the feed keeps their whole cards.
        let in_region: Vec<String> = if region_cap > 0.0 { pending.iter().map(|p| p.request.id.clone()).collect() } else { Vec::new() };
        ui.data_mut(|d| d.insert_temp(egui::Id::unique(("needs-you-in-region", &ws.root)), in_region));
        let mut rest = Vec2::new(width, feed_h);
        // The find bar, while it's open, over the conversation: its own row, covering none of it.
        if app.state.keys.find.is_some() {
            let used = crate::find::bar(app, ui, egui::Rect::from_min_size(ui.cursor().min, rest));
            let taken = (used + theme::space::XS).min(rest.y - MIN_FEED_HEIGHT).max(0.0);
            ui.add_space(taken);
            rest.y -= taken;
        }
        // "Jump to latest" was used on the frame before: scroll to the end, where the feed
        // sticks again.
        let jump_id = egui::Id::unique(("feed-jump", &ws.root));
        let jump = ui.data_mut(|d| d.remove_temp::<bool>(jump_id)).unwrap_or(false);
        // On a short page the button would cover much of what little shows: it takes a row of its
        // own under the feed, the gap over the prompt box where that is free, while it shows.
        let region_shows = has_region && region_cap > 0.0;
        let jump_gap = if region_shows { 0.0 } else { composer_gap + ui.spacing().item_spacing.y };
        let jump_row = (theme::ControlSize::Small.height() + theme::space::XS * 2.0 - jump_gap).max(0.0);
        let short_page = page_height < SHORT_PAGE;
        let jump_shown_id = jump_id.with("shown");
        let jump_shown = ui.data(|d| d.get_temp::<bool>(jump_shown_id)).unwrap_or(false);
        let jump_taken = if short_page && jump_shown { jump_row.min(rest.y) } else { 0.0 };
        rest.y -= jump_taken;
        // The conversation as a whole is a place for the keyboard (F6 lands on it): from there the
        // arrow keys, Page Up and Page Down, Home and End scroll it, and Tab goes into it.
        let feed_rect = egui::Rect::from_min_size(ui.cursor().min, rest);
        let feed_pane = ui.interact(feed_rect, crate::keys::feed_id(), egui::Sense::focusable_noninteractive());
        let conversation = tr("Conversation");
        feed_pane.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Group, true, &conversation));
        // At 200% in the smallest window what waits for an answer can leave it no height: the keys
        // still go through it, for a screen reader.
        let page = (rest.y * PAGE).max(FEED_STEP);
        let scroll_by = if feed_pane.has_focus() {
            ui.memory_mut(|m| m.set_focus_lock_filter(feed_pane.id, egui::EventFilter { vertical_arrows: true, ..Default::default() }));
            ui.input(|i| {
                let lines = f32::from(i8::from(i.key_pressed(egui::Key::ArrowUp)) - i8::from(i.key_pressed(egui::Key::ArrowDown)));
                let pages = f32::from(i8::from(i.key_pressed(egui::Key::PageUp)) - i8::from(i.key_pressed(egui::Key::PageDown)));
                let ends = f32::from(i8::from(i.key_pressed(egui::Key::Home)) - i8::from(i.key_pressed(egui::Key::End)));
                // Home and End: further than any conversation is long; the scroll stops at its end.
                lines * FEED_STEP + pages * page + ends * 1.0e7
            })
        } else {
            0.0
        };
        // The checkboxes of messages being selected take their room from the conversation's left.
        let checks = crate::selecting::column(app, ui.ctx(), &ws.root);
        let left = checks.width();
        let frame = ui.ctx().cumulative_frame_nr();
        let now = ui.input(|i| i.time);
        // What a screen reader asks of the list and of its messages (`tell_list`, `Pass::tell`); a
        // message that is to come into view egui scrolls to.
        let list = list_id(&ws.root);
        let (turned, gone_to) = ui.input(|i| {
            let asks = |id: egui::Id, action| f32::from(u8::from(i.has_accesskit_action_request(id, action)));
            let turned = asks(list, egui::accesskit::Action::ScrollUp) - asks(list, egui::accesskit::Action::ScrollDown);
            let to = app.feed_heights.last.nodes.iter().find(|(node, ..)| i.has_accesskit_action_request(*node, egui::accesskit::Action::Focus));
            (turned, to.map(|(_, id, _)| id.clone()))
        });
        let scroll_by = scroll_by + turned * page;
        if let Some(id) = gone_to {
            app.outline.goto = Some((ws.root.clone(), id));
        }
        let paged = feed_pane.has_focus() && (app.feed_anchor.paged || scroll_by != 0.0);
        app.feed_anchor.paged = paged;
        // What a key may go to over the view is laid out then, and may be taller than it was.
        let keys = app.feed_heights.stale.is_some() && keyboard_moves(ui, max_w).is_some();
        let in_feed = |i: &egui::InputState| i.pointer.latest_pos().is_some_and(|p| feed_rect.contains(p));
        // The person scrolls, or takes hold of it: it isn't on its way to anything any more.
        if scroll_by != 0.0 || ui.input(|i| in_feed(i) && (i.smooth_scroll_delta().y != 0.0 || i.pointer.any_pressed())) {
            app.feed_anchor.aim = None;
            app.feed_heights.last.keyboard.leave();
        }
        if jump {
            app.feed_heights.last.keyboard.leave();
            app.feed_anchor.aim(Target::End, now);
        }
        let jump = app.feed_anchor.aim.as_ref().is_some_and(|aim| aim.at == Target::End);
        if scroll_by != 0.0 {
            app.feed_anchor.easing = now + SCROLL_EASES;
        }
        if checks.moving() {
            app.feed_anchor.slid = Some(frame);
        }
        let hold = app.feed_anchor.begin(ui.ctx(), &ws.root, [left, max_w], keys) && app.outline.goto.is_none();
        // Wrapped to another width its messages change height, and only once they are laid out is it
        // known where they go. A width that changes once is drawn again, so what takes clicks is
        // right too; one that goes on changing (the window's edge is dragged) would be drawn twice
        // on each change, so what is just out of view is painted too, to be moved into view. The
        // checkboxes take so little that few of their frames wrap anything anew: only what comes
        // right after a page drawn twice is painted so.
        let anchor = &app.feed_anchor;
        let overdraw = (anchor.reflows(frame) && anchor.keeps_changing && !checks.moving()) || anchor.redrawn.is_some_and(|last| frame <= last + 1);
        // They slide, or did just now: the heights around the view are measured right after.
        let slides = checks.moving() || anchor.slid.is_some_and(|last| frame <= last + 2);
        // One message can be many times as tall as a low view, and change by more than that.
        let shown: f32 = anchor.spans.iter().filter(|s| s.max > anchor.offset && s.min < anchor.offset + anchor.view).map(|s| s.span()).sum();
        let layer = ui.layer_id();
        // It keeps to its end, unless the person or something they chose goes elsewhere.
        let mut keeps_end = !hold && app.feed_anchor.ended && app.outline.goto.is_none() && !jump && scroll_by <= 0.0 && app.feed_anchor.aim.is_none();
        let feed_area = ui.allocate_ui_with_layout(rest, egui::Layout::top_down(egui::Align::Min), |ui| {
            ui.set_min_height(rest.y);
            let scrolls = scroll_by > 0.0 || ui.input(|i| in_feed(i) && (i.smooth_scroll_delta().y > 0.0 || (i.any_touches() && i.pointer.delta().y > 0.0)));
            if scrolls {
                app.feed_anchor.leave(now);
            }
            let grown = app.feed_anchor.grown();
            let elsewhere = app.outline.goto.is_some() || app.feed_anchor.aim.is_some();
            let end = if app.feed_anchor.scroll_to.is_none() && !elsewhere { app.feed_anchor.end_in(rest.y, now) } else { None };
            keeps_end &= !scrolls && !app.feed_anchor.leaves(now);
            let area = egui::ScrollArea::vertical()
                .named(tr("Project feed"))
                .min_scrolled_height(0.0)
                .max_height(rest.y)
                .auto_shrink([false, false])
                .stick_to_bottom(!hold && !app.feed_anchor.leaves(now));
            // Both of what is to be scrolled to go by what is there now.
            let to = app.feed_anchor.scroll_to.take().map(|y| grown.unwrap_or(y));
            match to.or(end).or(grown) {
                Some(y) => area.vertical_scroll_offset(y),
                None => area,
            }
            .show_viewport(ui, |ui, viewport| {
                if scroll_by != 0.0 {
                    ui.scroll_with_delta(Vec2::new(0.0, scroll_by));
                }
                let clip = ui.clip_rect();
                let first = next_shape(ui.ctx(), layer);
                // What a screen reader is told of moves a frame after the shapes. In the short slide
                // of the checkboxes it is told right on each frame, drawn twice if it has to be.
                let told = slides && has_reader(ui);
                let spare = if overdraw && !told { rest.y.max(shown) } else { 0.0 };
                ui.set_clip_rect(clip.expand2(Vec2::new(0.0, spare)));
                ui.horizontal(|ui| {
                    ui.add_space(pad + left);
                    ui.vertical(|ui| {
                        ui.set_width((max_w - left).max(1.0));
                        feed(app, ui, &ws, &waiting, FeedRoom { full: max_w, checks: &checks, view: clip });
                        if jump {
                            ui.scroll_to_cursor(Some(egui::Align::BOTTOM));
                        }
                    });
                });
                Painted { offset: viewport.top(), clip, spare, shapes: first..next_shape(ui.ctx(), layer) }
            })
        });
        if paged && has_reader(ui) {
            // The keyboard stays on the conversation, which the keys go on scrolling: a screen reader
            // is on the message at the top once it is there.
            let top = app.outline.top.as_ref().and_then(|(_, i)| app.state.feed.id(*i));
            if app.feed_anchor.eases(now) {
                crate::motion::next_frame(ui.ctx());
            } else {
                app.feed_anchor.reads.clone_from(&top);
            }
            let node = |id: &FeedId| app.feed_heights.last.nodes.iter().find(|(_, at, _)| at == id);
            if let Some((node, _, name)) = app.feed_anchor.reads.as_ref().and_then(node).or_else(|| top.as_ref().and_then(node)) {
                if let Some(name) = name {
                    ui.ctx().accesskit_node_builder(*node, |node| node.set_label(name.as_str()));
                }
                ui.ctx().set_accesskit_focus(*node);
            }
        }
        let mut view = feed_area.inner.inner_rect;
        view.max.x = view.max.x.min(right);
        // Narrower messages can be taller. The one the person is at stays where it is, or the
        // conversation at its end, and what is around it gives way before this frame is shown.
        let painted = &feed_area.inner.inner;
        let moved = app.feed_anchor.take_moved();
        let most = (feed_area.inner.content_size.y - view.height()).max(0.0);
        app.feed_anchor.tall = feed_area.inner.content_size.y;
        // As the scroll area names the bar of its second direction.
        app.feed_anchor.bar = Some(feed_area.inner.id.with(1_usize));
        // Painted where its end was: the scroll area says it is at its end, but only the next frame
        // would show it there.
        let late = keeps_end && app.feed_anchor.rewraps(frame) && (most - painted.offset).abs() > 0.1;
        let measuring = app.feed_heights.stale.is_some() || app.feed_anchor.grown != [0.0; 2];
        let back = app.feed_anchor.scrolled(feed_area.inner.state.clamped_offset().y, most, measuring, now);
        if feed_area.inner.state.velocity().y != 0.0 {
            // Flicked, it goes on by itself.
            app.feed_anchor.easing = now + SCROLL_EASES;
        }
        let to = if hold && moved.abs() > 0.1 {
            Some(((painted.offset + moved).clamp(0.0, most), "the conversation changed width"))
        } else {
            (late || back).then_some((most, "the conversation goes back to its end"))
        };
        // Where it is now, which the scroll area knows on the next frame.
        let offset = to.map_or(feed_area.inner.state.clamped_offset().y, |(to, _)| to);
        if let Some((to, why)) = to {
            app.feed_anchor.send(to, most);
            // As the scroll area places its content, on whole pixels.
            let top = |offset: f32| egui::emath::GuiRounding::round_to_pixels(view.top() - offset, ui.pixels_per_point());
            let by = top(to) - top(painted.offset);
            if by.abs() <= painted.spare {
                painted.shift(ui.ctx(), layer, by);
                // What takes clicks and keys goes there on the next frame.
                crate::motion::next_frame(ui.ctx());
            } else {
                painted.shift(ui.ctx(), layer, 0.0);
                app.feed_anchor.redrawn = Some(frame);
                ui.ctx().request_discard(why);
            }
        } else if painted.spare > 0.0 {
            painted.shift(ui.ctx(), layer, 0.0);
            // What was painted out of view takes clicks there until a frame without it.
            crate::motion::next_frame(ui.ctx());
        }
        // A click in the conversation is done with what was located there; scrolling isn't.
        if ui.rect_contains_pointer(view) && ui.input(|i| i.pointer.primary_clicked()) {
            crate::selections::forget_located(app);
        }
        crate::widgets::focus_ring(ui, &feed_pane, view.shrink(1.0));
        crate::keys::region(app, crate::keys::Region::Feed, view);
        let below = feed_area.inner.content_size.y - offset - view.height();
        ui.add_space(jump_taken);
        // With no height for its row and two lines of the feed, the feed keeps the lines; End with
        // the keyboard in it goes to its end.
        let fits = !short_page || view.height() + jump_taken >= jump_row + theme::leading(theme::BODY) * 2.0;
        let away = below > view.height() * feed_view::JUMP_AWAY && fits;
        if away != jump_shown {
            ui.data_mut(|d| d.insert_temp(jump_shown_id, away));
            ui.ctx().request_discard("Jump to latest came or went");
        }
        if away {
            let place = if short_page {
                // In the middle of its row; the button sits one `SM` inside what it is given.
                let row = egui::Rect::from_x_y_ranges(view.x_range(), view.bottom()..=view.bottom() + jump_row + jump_gap);
                egui::Rect::from_center_size(row.center(), Vec2::new(row.width(), theme::ControlSize::Small.height())).expand(theme::space::SM)
            } else {
                view
            };
            let used = feed_view::jump_button(ui, place, jump_id.with("button"));
            if used.clicked() {
                ui.data_mut(|d| d.insert_temp(jump_id, true));
                // The button goes once the end is in view; the keyboard goes on in the prompt box.
                if used.has_focus() {
                    ui.data_mut(|d| d.insert_temp(egui::Id::unique(FOCUS_PROMPT), true));
                }
            }
        }
        if region_shows {
            // The feed's content already ends with an item's gap: no second one before the region.
            ui.add_space(-ui.spacing().item_spacing.y);
        } else {
            ui.add_space(composer_gap);
        }
        // Said whether or not the region shows, so its last words are heard when it goes.
        crate::needs_you::announce(ui, &ws.root, &pending);
        if !region_shows {
            crate::needs_you::gone(ui.ctx(), &ws.root);
            ui.data_mut(|d| d.remove::<f32>(region_id));
        } else {
            let answers = &app.conversation_jobs.answers;
            let root = ws.root.clone();
            let sending = |id: &str| answers.contains_key(&(root.clone(), id.to_string()));
            let held = crate::follow_ups::held(app, &ws.root).map(crate::follow_ups::Held::words);
            let box_full = !app.state.project_input.trim().is_empty() || !app.state.project_attachments.is_empty();
            let changing = app.follow_ups.changing(&ws.root);
            let registry = app.engine.registry();
            let effects = |id: &str| registry.get(id).map(|s| s.effects);
            let drafts = &mut app.state.answers;
            let region_drawn = ui.horizontal_top(|ui| {
                ui.add_space(pad);
                ui.vertical(|ui| {
                    ui.set_width(max_w);
                    crate::needs_you::region(
                        ui,
                        crate::needs_you::Region {
                            root: &ws.root,
                            pending: &pending,
                            open_questions: &unknowns,
                            suggestions: &suggestions,
                            queued: queued_shown.then(|| crate::needs_you::Queued { items: &queued, held, box_full, changing, error: queued_error.as_deref() }),
                            plan: steps.as_deref().filter(|_| plan_in_region).map(|steps| crate::needs_you::Plan { steps, running }),
                            max_height: region_cap,
                            height: region_h - region_gap,
                            sending: &sending,
                            effects: &effects,
                            drafts,
                        },
                    )
                })
                .inner
            });
            crate::keys::region(app, crate::keys::Region::NeedsYou, region_drawn.response.rect);
            let out = region_drawn.inner;
            let before = ui.data(|d| d.get_temp::<f32>(region_id));
            if before.is_none_or(|h| (h - out.height).abs() > 0.5) {
                ui.data_mut(|d| d.insert_temp(region_id, out.height));
                if before.is_none() || out.arriving {
                    crate::motion::place(ui.ctx(), region_slide, out.height);
                }
                // Drawn again once, to set out with what opens in it; sent elsewhere on its way it
                // turns there on the next frame.
                if region_moves {
                    crate::motion::next_frame(ui.ctx());
                } else {
                    ui.ctx().request_discard("what needs the person changed height");
                }
            }
            ui.add_space(composer_gap);
            if let Some((id, answer, shown)) = out.answer {
                app.answer_request(&id, answer, shown);
            }
            if out.fold_plan {
                app.fold_plan();
            }
            if out.put_away {
                crate::try_next::put_away(app, &ws.root);
            }
            // Like "Answer": on the next frame, so the Enter that pressed Edit doesn't send it.
            if let Some(id) = out.queued.edit {
                ui.data_mut(|d| d.insert_temp(egui::Id::unique(("needs-you-edit", &ws.root)), Some(id)));
            }
            if let Some(id) = out.queued.remove {
                app.remove_follow_up(id);
            }
            if let Some(id) = out.queued.send_now {
                app.send_follow_up_now(id);
            }
            // "Answer" and "You decide" write into the prompt box on the next frame: the prompt
            // box is drawn after this, and would take the Enter that pressed the button as its own.
            if let Some(words) = out.draft {
                ui.data_mut(|d| d.insert_temp(egui::Id::unique(("needs-you-draft", &ws.root)), Some(words)));
            }
        }
        let room = ui.available_height().max(0.0);
        let r = egui::ScrollArea::vertical()
            .named(tr("Your request"))
            .id_salt("project-composer")
            .min_scrolled_height(0.0)
            .max_height(room)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(pad);
                    ui.vertical(|ui| composer(app, ui, max_w, &t, waiting.last(), &limits)).inner
                })
                .inner
            });
        if (text_h - r.inner).abs() > 0.5 {
            ui.ctx().request_discard("the project draft changed height");
        }
        chat::remember_composer_height(ui, comp_id, comp_h, r.content_size.y);
        crate::keys::region(app, crate::keys::Region::Prompt, r.inner_rect);
        // The layout regressions check the composer's own viewport, not only the window.
        ui.data_mut(|d| {
            d.insert_temp(text_id, r.inner);
            d.insert_temp(egui::Id::unique("project-feed-height"), feed_area.inner.inner_rect.height());
            d.insert_temp(egui::Id::unique("project-composer-clip"), r.inner_rect);
            d.insert_temp(egui::Id::unique("project-composer-content"), r.content_size.y);
        });
    });
}

fn side(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    crate::project_side::show(app, ui, ws);
}

/// Where the project came from and what it is built with, and everything else there is to do with
/// it, quieter, under the side panel's Overview.
pub(crate) fn side_details(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    let t = Tokens::get(ui.ctx());
    let m = &ws.manifest;
    // Its name, how it stands and what it made are in the bar over the page (`project_bar`);
    // here, where it came from and what it is built with.
    if !matches!(m.target, TargetRef::None) {
        widgets::caption(ui, "From");
        ui.add(CutLabel::new(RichText::new(m.target.label()).color(t.text_dim)));
        ui.add_space(theme::space::SM);
    }
    if !m.stack.is_empty() && !app.beginner() {
        widgets::caption(ui, "Built with");
        ui.label(RichText::new(&m.stack).color(t.text_dim));
        ui.add_space(theme::space::SM);
    }
    ui.add_space(theme::space::SM);
    if craft_anything_engines::game::Builder::from_stack(&m.stack).is_some() {
        widgets::card(&t).inner_margin(theme::pad::ROW).show(ui, |ui| {
            ui.set_width(ui.available_width());
            asset_line(app, ui, ws);
        });
        ui.add_space(theme::space::LG);
    }
    // Everything else there is to do with it: one list, one row each.
    widgets::card(&t).inner_margin(theme::pad::TIGHT).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = theme::space::XXS;
        // Pictures of the original: the look the builder matches (websites are photographed for it).
        if !matches!(m.target, TargetRef::Website { .. }) {
            let n = app.facts.references;
            let note = if n == 0 { tr("None yet. Screenshots help it look right.") } else { trf("{n} picture(s) to match.", &[("n", &n.to_string())]) };
            if widgets::action_row(ui, "paperclip", "Add pictures of the original", false)
                .tip(tr("Screenshots of how it should look. The builder opens each one and matches it."))
                .clicked()
            {
                app.pick(crate::Pick::Pictures);
            }
            // Under its row, in line with the row's words.
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                ui.add_space(widgets::action_row_words());
                ui.add(egui::Label::new(RichText::new(note).color(t.text_faint).size(theme::CAPTION).line_height(Some(theme::leading(theme::CAPTION)))).wrap());
            });
            ui.add_space(theme::space::XS);
        }
        if widgets::action_row(ui, "folder-open", "Open folder", false).clicked() {
            open_folder(app, ws);
        }
        // Not mid-build, so a website's copy isn't taken half-made; only a build there is to pin
        // (a preview still being served isn't one).
        if !app.running()
            && (app.facts.site || app.facts.program)
            && widgets::action_row(ui, "pin", "Pin this build", false).tip(tr("Keep this version in the sidebar to open any time.")).clicked()
        {
            app.ask_pin(&ws.root);
        }
        if !app.beginner() && widgets::action_row(ui, "microscope", "Open in the workbench", false).tip(tr("The full toolset, evidence and logs.")).clicked() {
            app.state.screen = Screen::Workbench;
            // The workbench shows the target that's open, so open the project's own one first, unless
            // it already is (#1107). A website keeps what's open: it isn't looked inside like this,
            // and nor is anything in Clean room.
            match &ws.manifest.target {
                TargetRef::Local { path } if app.settings.deep_mode && app.view.active_target().is_none_or(|t| t.path != *path) => {
                    app.open_path_with(path.clone(), false);
                }
                _ => app.ensure_rail_loaded(),
            }
        }
    });
    // Renaming, duplicating, the build limits and deleting are rare: they are in the bar's More
    // menu, not here.
    ui.add_space(theme::space::LG);
}

/// Whether the builder's next turn can start a new conversation (#2436): a long one is sent again
/// on every turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FreshConversation {
    /// The builder hasn't worked on the project yet: there is no conversation to leave.
    None,
    /// It builds, or waits to.
    Busy,
    Ready,
    /// The next turn starts a new one already.
    Asked,
}

pub(crate) fn fresh_conversation(app: &CraftApp, ws: &Workspace) -> FreshConversation {
    let m = &ws.manifest;
    if m.agent_session.is_none() && m.last_reply.is_empty() && !app.facts.transcript {
        FreshConversation::None
    } else if app.runs.is_busy(&ws.root) {
        FreshConversation::Busy
    } else if m.fresh_conversation {
        FreshConversation::Asked
    } else {
        FreshConversation::Ready
    }
}

/// Asks for the open project's new builder conversation, or says why there is none to start.
pub(crate) fn start_fresh_conversation(app: &mut CraftApp, root: &std::path::Path) {
    let Some(state) = app.workspace.as_ref().filter(|w| w.root == root).map(|w| fresh_conversation(app, w)) else { return };
    match state {
        FreshConversation::None => app.toast(tr("The builder hasn't worked on this project yet, so its first turn starts a new conversation anyway."), false),
        FreshConversation::Busy => app.toast(tr("Pause the build first."), true),
        FreshConversation::Asked => app.toast(tr("The builder's next turn starts a new conversation."), false),
        FreshConversation::Ready => {
            app.act(craft_anything_ai::rebuild::tools::FRESH_CONVERSATION_TOOL, serde_json::json!({"project": root}), tr("Start a new builder conversation"));
        }
    }
}

/// How to see what was made: open the built site, or start the built program.
pub(crate) enum Outcome {
    Site,
    /// A program to start (a Godot project opens in Godot).
    Program,
}

pub(crate) fn outcome(app: &CraftApp) -> Option<Outcome> {
    if app.preview_url().is_some() || app.facts.site {
        return Some(Outcome::Site);
    }
    // Not mid-build: a running program locks its file, so the next build couldn't replace it.
    (!app.running() && app.facts.program).then_some(Outcome::Program)
}

/// The words for what was made, from its kind, so a game never gets website examples.
fn outcome_words(kinds: &KindRegistry, ws: &Workspace) -> KindWords {
    let m = &ws.manifest;
    kinds.detect(&m.request, &m.target, &m.stack).map_or_else(|| AppKind.words(), |k| k.words())
}

/// The button that shows the result ("Play the game"); a program starts only on this click. The
/// project bar's is the primary one; the feed's "ready" card keeps a secondary one as its record,
/// so only one primary action shows on screen.
pub(crate) fn outcome_button(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, size: theme::ControlSize, kind: widgets::ButtonKind) {
    let Some(o) = outcome(app) else { return };
    if ui.add(outcome_widget(app, ws, size, kind)).clicked() {
        match o {
            Outcome::Site => app.open_preview(&ui.ctx().clone()),
            Outcome::Program => app.play(ws),
        }
    }
}

fn outcome_widget(app: &CraftApp, ws: &Workspace, size: theme::ControlSize, kind: widgets::ButtonKind) -> widgets::Button<'static> {
    let w = outcome_words(&app.kinds, ws);
    widgets::Button::new(kind, w.button).icon(Some(w.icon)).size(size)
}

/// How wide [`outcome_button`] is drawn, or nothing when there is nothing to show yet.
pub(crate) fn outcome_width(app: &CraftApp, ui: &Ui, ws: &Workspace, size: theme::ControlSize) -> f32 {
    outcome(app).map_or(0.0, |_| outcome_widget(app, ws, size, widgets::ButtonKind::Primary).width(ui))
}

/// Show a folder in the system file manager (a `file://` URL would open the browser instead).
fn open_folder(app: &mut CraftApp, ws: &Workspace) {
    app.act("project_open_folder", serde_json::json!({"project": ws.root}), tr("Open the folder"));
}

/// The project's tokens and plan limits, quietly under the Overview's tiles, and the way to set an
/// unreadable usage record aside; true when the person asked to.
pub(crate) fn usage_details(app: &CraftApp, ui: &mut Ui, ws: &Workspace) -> bool {
    let t = Tokens::get(ui.ctx());
    let mut reset_usage = false;
    let Some(u) = app.usage.get(&ws.root).filter(|u| u.shown()) else { return false };
    let tip = || u.tip("Every build of this project.").title(tr("Tokens"));
    let faint = |ui: &mut Ui, text: &str| {
        ui.add(egui::Label::new(RichText::new(text).color(t.text_faint).size(theme::CAPTION).line_height(Some(theme::leading(theme::CAPTION)))).wrap())
    };
    // Said outright, not only on hover: on a subscription this isn't what they pay.
    if let Some(note) = u.cost().and_then(|c| c.note) {
        faint(ui, &tr(note));
    }
    if let Some(usage) = u.tokens() {
        widgets::stat_row(ui, "Tokens", &usage).tip(tip());
    }
    // The plan's limits as the builder last reported them (#941), from memory like the rest.
    let now_s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    match u.limits(now_s) {
        Some(crate::usage::PlanLimits::Rows { rows, reported }) => {
            for row in &rows {
                let shown = widgets::stat_row(ui, &row.label, &row.value);
                if let Some(when) = &reported {
                    shown.tip(when);
                }
            }
            if let Some(when) = &reported {
                faint(ui, when);
            }
        }
        Some(crate::usage::PlanLimits::NotReported(words)) => {
            faint(ui, &words);
        }
        None => {}
    }
    // Said where it can be fixed: until then no run adds to the record.
    if u.unreadable {
        faint(ui, &tr("Builds aren't counted while this record can't be read."));
        reset_usage = widgets::link(ui, &tr("Set it aside and count again")).tip(tr(
            "Moves usage.json aside as usage.unreadable.json in the project folder and starts a new record. Builds from now on are counted; earlier ones aren't included.",
        )).clicked();
    }
    if u.working() {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
    reset_usage
}

/// The conversation as it was just painted.
struct Painted {
    /// How far it was scrolled.
    offset: f32,
    /// Its view, and how much was painted above it and below it too.
    clip: egui::Rect,
    spare: f32,
    /// Its shapes in its layer.
    shapes: std::ops::Range<usize>,
}

impl Painted {
    /// Moves what was painted down by `by`, and cuts it at the view.
    fn shift(&self, ctx: &egui::Context, layer: egui::LayerId, by: f32) {
        let by = Vec2::new(0.0, by);
        ctx.graphics_mut(|g| {
            let list = g.entry(layer);
            for i in self.shapes.clone() {
                list.mutate_shape(egui::layers::ShapeIdx(i), |s| {
                    s.clip_rect = s.clip_rect.translate(by).intersect(self.clip);
                    if s.clip_rect.is_positive() {
                        s.shape.translate(by);
                    } else {
                        s.shape = egui::Shape::Noop;
                    }
                });
            }
        });
    }
}

/// Where the next shape painted in `layer` goes in its list.
fn next_shape(ctx: &egui::Context, layer: egui::LayerId) -> usize {
    ctx.graphics(|g| g.get(layer).map_or(0, |list| list.next_idx().0))
}

/// How the conversation's usual width is shared.
#[derive(Clone, Copy)]
struct FeedRoom<'a> {
    /// What of it is in view: while its width changes more is painted.
    view: egui::Rect,
    /// The usual width: what the messages have when none are being selected.
    full: f32,
    /// The column of checkboxes on the left, which takes its room from it.
    checks: &'a crate::selecting::Column,
}

/// The project's conversation and what follows it.
fn feed(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, waiting: &[Note], room: FeedRoom<'_>) {
    let t = Tokens::get(ui.ctx());
    if reading_conversation(app, &ws.root) {
        widgets::working_since(ui, "Reading the conversation", None, None, None);
    }
    let mut answers: Vec<(String, Answer, String)> = Vec::new();
    let mut retry = false;
    // Lent out while it's drawn (the cards need the app), not copied every frame; a part that
    // fails to draw still gives it back.
    let items = std::mem::take(&mut app.state.feed);
    let drawn = crate::guard("feed", || draw_items(app, ui, ws, &items, room, &mut answers, &mut retry));
    app.state.feed = items;
    if drawn.is_none() {
        Notice::danger(&tr("Part of this screen hit a bug and was skipped. Your work is safe.")).show(ui);
    }
    if can_continue(app, ws) {
        continue_card(app, ui, ws);
    }
    // The finish line: a big, plain prompt to try what was made.
    if !app.running() && matches!(ws.manifest.status, Status::Ready) && outcome(app).is_some() {
        let w = outcome_words(&app.kinds, ws);
        widgets::card(&t).inner_margin(theme::pad::CARD).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(44.0), egui::Sense::hover());
                ui.painter().rect_filled(rect, t.radius, t.accent_soft);
                icons::paint(ui, rect, w.icon, theme::icon::XL, t.accent_ink);
                ui.vertical(|ui| {
                    ui.label(theme::heading(tr(w.ready), theme::CARD));
                    ui.label(RichText::new(tr("Try it out, then ask below for any changes.")).color(t.text_dim));
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    outcome_button(app, ui, ws, theme::ControlSize::Large, widgets::ButtonKind::Secondary);
                });
            });
        });
        ui.add_space(theme::space::MD);
    }
    // Waiting notes scroll with the conversation. The live activity comes after them so it
    // stays visible when the feed follows the latest work.
    waiting_notes(app, ui, waiting, &t);
    app.known.update(&app.state.feed);
    let (items, known) = (&app.state.feed, &app.known);
    // With a plan pinned below, it shows the work and the clock; one progress display, not two.
    let pinned = known.plan(items).is_some();
    let status_row =
        app.running() && !pinned && !matches!(items.last(), Some(FeedItem::Agent { streaming: true, .. }) | Some(FeedItem::Ask { answer: None, .. }));
    if status_row {
        // What it's on (the latest step) and how much it has done since, so progress is visible
        // even in Simple mode where the tool-by-tool work is hidden.
        // The builder's own words for the step it's on, else the workflow's stage.
        let doing = known.plan(items).and_then(|p| p.iter().find(|s| s.status == PlanStatus::Doing)).map(|s| s.doing.as_str());
        let title = doing.or_else(|| {
            known.step.and_then(|s| match items.get(s) {
                Some(FeedItem::Step { text, .. }) => Some(text.as_str()),
                _ => None,
            })
        });
        let done = known.done_since;
        // The action under way: the command or file it's on, not only how many went before.
        let now = app.open_run().map(RebuildRun::activity_now);
        let detail =
            [now.as_ref().and_then(|n| now_words(app, n)), (done > 0).then(|| crate::i18n::trf("{n} actions done so far", &[("n", &done.to_string())]))]
                .into_iter()
                .flatten()
                .collect::<Vec<_>>()
                .join("  ·  ");
        let (began, quiet) = app.open_run().map_or((None, None), |r| (Some(r.started()), Some(r.quiet_for())));
        widgets::working_since(ui, title.unwrap_or("Working on it"), (!detail.is_empty()).then_some(detail.as_str()), began, quiet);
    }
    run_details(app, ui, status_row);
    for (id, a, shown) in answers {
        app.answer_request(&id, a, shown);
    }
    if retry {
        app.follow_up(None);
    }
}

/// How much of a command or a path fits on the status line; the details have the rest.
const NOW_LENGTH: usize = 90;

/// "Now: Running cargo test (42s)", or what finished last between actions.
fn now_words(app: &CraftApp, now: &ActivityNow) -> Option<String> {
    let short = |w: String| match w.char_indices().nth(NOW_LENGTH) {
        Some((end, _)) => format!("{}…", w.get(..end).unwrap_or_default()),
        None => w,
    };
    let words = |a: &Action| {
        let registry = app.engine.registry();
        short(a.words_with(|tool| registry.canonical(tool).and_then(|id| registry.get(id)).map(|s| s.title.to_string())))
    };
    // A card waiting for the person holds the action back: it hasn't started. A request can
    // come before its action is recorded; the card's own title says what it waits on then.
    if let Some(request) = app.known.asked(&app.state.feed) {
        let what = now.current.as_ref().map_or_else(|| short(request.title.clone()), |(a, _)| words(a));
        return Some(trf("Waiting for your answer: {what}", &[("what", &what)]));
    }
    match (&now.current, &now.last) {
        (Some((a, took)), _) => {
            let line = trf("Now: {what} ({time})", &[("what", &words(a)), ("time", &crate::usage::duration_words(*took))]);
            Some(if now.others > 0 { trf("{line}, and {n} more", &[("line", &line), ("n", &now.others.to_string())]) } else { line })
        }
        (None, Some(a)) => Some(trf("Last: {what}", &[("what", &words(a))])),
        (None, None) => None,
    }
}

/// The run's activity, folded away until it's wanted: its latest lines as they arrive, and the
/// whole log to open. Inside the feed's scroll area, so it can never push the prompt box away.
/// `status_row`: the row above already says what it's on.
fn run_details(app: &mut CraftApp, ui: &mut Ui, status_row: bool) {
    let t = Tokens::get(ui.ctx());
    let running = app.running();
    let Some(ws) = app.workspace.as_ref() else { return };
    let (root, name) = (ws.root.clone(), ws.manifest.name.clone());
    let Some(run) = app.open_run() else { return };
    let count = run.activity_len();
    if count == 0 {
        return;
    }
    let title = if !running {
        tr("What happened in this build")
    } else if status_row {
        tr("More detail")
    } else {
        now_words(app, &run.activity_now()).unwrap_or_else(|| tr("More detail"))
    };
    let log = run.activity_log();
    let mut open_log = false;
    let mut pop_out = false;
    // In line with the folded work above it.
    let indent = std::mem::replace(&mut ui.spacing_mut().indent, feed_view::GUTTER);
    egui::CollapsingHeader::new(RichText::new(title).color(t.text_dim).size(theme::CAPTION)).id_salt("run_details").icon(feed_view::gutter_arrow).show(
        ui,
        |ui| {
            // Each project's box keeps its own height and wrapping.
            pop_out = crate::activity_box::inline(ui, run, egui::Id::unique(("run_details", &root)));
            ui.horizontal(|ui| {
                ui.label(RichText::new(tr("A command's output shows here when it finishes.")).color(t.text_faint).size(theme::CAPTION));
                open_log = widgets::open_log_button(ui, &log);
            });
        },
    );
    ui.spacing_mut().indent = indent;
    if running {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs(1));
    }
    if open_log {
        app.open_log(&log);
    }
    if pop_out {
        crate::activity_box::pop_out(app, root, name);
    }
}

/// Whether the project at `root` is having its conversation read, so an item not in it yet may
/// still come.
pub(crate) fn reading_conversation(app: &CraftApp, root: &Path) -> bool {
    app.conversation_jobs.reading.as_ref().is_some_and(|read| read.root == root)
}

/// How tall each item of a conversation was last drawn, while what decides that (the project, the
/// column's width, the scale, the font, the mode and the language) stays the same.
///
/// While the column of checkboxes slides in or out, or the window's edge is dragged, the width
/// changes on every frame, and while a pane slides, once. What is out of view then keeps the height
/// it had, so a long conversation isn't laid out again and again, nor before the first frame of a
/// slide; once the width stays, every height is measured again, a few on each frame.
#[derive(Default)]
pub(crate) struct FeedHeights {
    /// The project, then the width, the usual width (`message_actions::beside` goes by it), the
    /// scale and the font, then the mode and the language.
    key: Option<(PathBuf, [u32; 4], bool, String)>,
    /// The width changed while these were drawn, so they aren't of one width.
    mixed: bool,
    /// By the item's id (`false`), or for the line a run of work folds into, by the run's first
    /// item's id (`true`), with its [`size_mark`] then, so a height stays with its item when items
    /// before it go (a folded checklist replaced).
    heights: HashMap<(FeedId, bool), (SizeMark, f32)>,
    /// Where each part of the conversation is, so the ones out of view are stepped over at once.
    places: Places,
    /// The width changed and stays now: only these parts (none yet when it is empty) were measured
    /// since, from what is in view outwards ([`measure_again`]). A few more are on each frame: all of a
    /// long conversation at once would hold up the frame a slide ends on.
    stale: Option<std::ops::Range<usize>>,
    /// The frame that was last done on: once a frame, however often it is drawn.
    remeasured: Option<u64>,
    /// What was drawn last: the item the keyboard is in is needed though it is out of view.
    last: LastDrawn,
}

impl FeedHeights {
    /// Lays every item out on the next frame, as if none had been drawn.
    #[cfg(test)]
    pub(crate) fn forget(&mut self) {
        *self = FeedHeights { last: std::mem::take(&mut self.last), ..Default::default() };
    }

    /// Whether some heights may be those of another width.
    fn unsettled(&self, anchor: &FeedAnchor) -> bool {
        self.stale.is_some() || self.mixed || anchor.changed.is_some()
    }
}

/// About how many items of the conversation out of view are measured again on a frame once its width
/// has changed, as many as are drawn in a high window.
const REMEASURED: usize = 64;

/// The item that keeps its place in the view while the column of checkboxes or a pane slides in or
/// out, or the window changes width: a narrower conversation can be taller, over that item too. It
/// is the message the person is at: the one pressed, with the keyboard or under the pointer, else
/// the first in view; none at the conversation's end, which stays in view by itself.
#[derive(Default)]
pub(crate) struct FeedAnchor {
    root: PathBuf,
    /// The room the column of checkboxes took when the conversation was last drawn, and the usual
    /// width it had then.
    room: [f32; 2],
    /// When that last changed, until it has kept still since ([`crate::motion::keeps_still`]); and
    /// whether it was still changing then from a time before.
    changed: Option<crate::motion::Moment>,
    keeps_changing: bool,
    /// The last frame on which a key had some out of view measured after such changes, and the last one
    /// drawn again to show the conversation in its place.
    measured: Option<u64>,
    redrawn: Option<u64>,
    /// The last frame the column of checkboxes was sliding on.
    slid: Option<u64>,
    /// The item, and how far down the conversation its top was.
    at: Option<(FeedId, f32)>,
    /// It is only the first in view, not one the person is at.
    by_view: bool,
    /// The width is changing, or was when the conversation was last drawn: the item is kept.
    holding: bool,
    /// How far down the item has gone since the conversation was drawn before.
    moved: f32,
    /// Where the conversation is to be scrolled to for that, the next time it is drawn.
    scroll_to: Option<f32>,
    /// How far it was scrolled when it was last drawn, or is sent to; and whether that was its end.
    offset: f32,
    ended: bool,
    /// It was at its end when its width began to change, and nobody has scrolled it since: it goes
    /// back there, or a build's next words would come in out of view.
    follow: bool,
    /// How tall all of it was when it was last drawn, and the height it had to show in.
    tall: f32,
    view: f32,
    /// By how much what is over its view, and all of it, got taller since ([`FeedAnchor::grew`]).
    grown: [f32; 2],
    /// From where to where in the conversation each item drawn then was.
    spans: Vec<egui::Rangef>,
    /// Until when the person's last scroll up is easing, in the context's time.
    leaving: f64,
    /// Until when a scroll in it may be easing, whatever asked for it. Setting how far it is
    /// scrolled would end that where it is, so nothing else moves it before then.
    easing: f64,
    /// What it is on its way to: its end, or anything while its heights aren't those of its width.
    aim: Option<Aim>,
    /// The person scrolls it with the keys, the keyboard on it; and the message a screen reader is on
    /// then.
    paged: bool,
    reads: Option<FeedId>,
    /// Its scroll bar.
    bar: Option<egui::Id>,
}

/// How much of the view Page Up and Page Down scroll.
const PAGE: f32 = 0.9;

/// What the conversation is on its way to, asked for again on each frame until it is there: what it
/// goes past is laid out as it comes into view, and moves what is under it.
#[derive(Clone, Debug)]
struct Aim {
    at: Target,
    since: f64,
    /// On how many frames in a row it moved no more.
    still: u32,
}

#[derive(Clone, Debug, PartialEq)]
enum Target {
    /// An item the outline or a link went to.
    Item(FeedId),
    /// The item with the find bar's match.
    Match(FeedId),
    /// "Jump to latest".
    End,
}

/// How long a scroll by key or wheel can ease on, in seconds: egui's longest.
pub(crate) const SCROLL_EASES: f64 = 0.3;

/// For how long at least, in seconds, and for how many frames without a move the conversation is on
/// its way to something ([`Aim`]); and for how long at most, should it never come to rest.
const AIM_LEAST: f64 = 0.1;
const AIM_STILL: u32 = 3;
const AIM_MOST: f64 = 2.0;

impl FeedAnchor {
    /// Before the conversation of `root` is drawn in `room` (see [`FeedAnchor::room`]): whether an
    /// item keeps its place. `more`: something out of view may be measured with it on this frame.
    fn begin(&mut self, ctx: &egui::Context, root: &Path, room: [f32; 2], more: bool) -> bool {
        if self.root != root {
            *self = FeedAnchor { root: root.to_path_buf(), room, ..Default::default() };
        }
        // A drag gives a new width only on the frames the pointer moved before, so one frame
        // without is no end of it.
        self.changed = self.changed.filter(|last| !crate::motion::keeps_still(ctx, *last));
        if self.room != room {
            let now = crate::motion::moment(ctx);
            if !self.reflows(now.frame) {
                self.keeps_changing = self.changed.is_some();
            }
            self.changed = Some(now);
        }
        if self.room != room || more {
            self.follow |= self.ended && !self.holding;
            self.holding = true;
        }
        self.room = room;
        if self.eases(ctx.input(|i| i.time)) {
            // It goes somewhere else, and what is in view there is kept from then on.
            self.holding = false;
        }
        self.holding && self.at.is_some()
    }

    /// Whether a scroll in it is on its way, which nothing else is to end.
    fn eases(&self, now: f64) -> bool {
        self.aim.is_some() || now < self.easing
    }

    /// It is to go to `at`, and stays on its way until it is there or the person scrolls.
    fn aim(&mut self, at: Target, now: f64) {
        self.follow = false;
        if self.aim.as_ref().is_none_or(|aim| aim.at != at) {
            self.aim = Some(Aim { at, since: now, still: 0 });
        }
    }

    /// A key moved the keyboard in the conversation, drawn scrolled to `offset`: it is on its way
    /// to nothing else any more.
    fn yields(&mut self, offset: f32) {
        if self.aim.take().is_some_and(|aim| aim.at == Target::End) {
            (self.scroll_to, self.easing) = (Some(offset), 0.0);
        }
    }

    /// The conversation was drawn scrolled to `offset`: whether it got where it was to go.
    fn arrives(&mut self, offset: f32, now: f64) {
        let Some(aim) = &mut self.aim else { return };
        aim.still = if (offset - self.offset).abs() < 0.1 { aim.still + 1 } else { 0 };
        // A scroll starts so slowly that its first frames can look like none.
        let there = now - aim.since >= AIM_LEAST && (aim.still >= AIM_STILL || (aim.at == Target::End && self.ended));
        if there || now - aim.since >= AIM_MOST {
            (self.aim, self.easing) = (None, 0.0);
        }
    }

    /// Its scroll bar, when that is on the page.
    pub(crate) fn bar(&self, ctx: &egui::Context) -> Option<egui::Response> {
        self.bar.and_then(|id| ctx.read_response(id))
    }

    /// Whether its room changed on this `frame`, in this pass or an earlier one.
    fn reflows(&self, frame: u64) -> bool {
        self.changed.is_some_and(|last| last.frame == frame)
    }

    /// Whether its messages can get other heights on this `frame` because its room changed, then or
    /// a moment before.
    fn rewraps(&self, frame: u64) -> bool {
        self.changed.is_some() || self.measured == Some(frame)
    }

    /// Items out of view turned out taller than they were taken to be, each by so much; the first
    /// in view is `top`. The next frame has them so, and shows what this one did.
    fn grew(&mut self, top: usize, taller: &[(usize, f32)], items: &Feed) {
        let over = |i: usize| taller.iter().filter(|(at, _)| *at < i).map(|(_, by)| by).sum::<f32>();
        let [above, all] = self.grown;
        self.grown = [above + over(top), all + over(usize::MAX)];
        if let Some((id, y)) = &mut self.at
            && let Some(i) = items.position(id)
        {
            *y += over(i);
        }
    }

    /// Where the conversation is to be scrolled to for that, if it was so since it was last drawn.
    fn grown(&mut self) -> Option<f32> {
        let [above, all] = std::mem::take(&mut self.grown);
        self.tall += all;
        let above = if self.follow { all } else { above };
        (above != 0.0).then(|| {
            let end = (self.tall - self.view).max(0.0);
            self.offset = if self.follow { end } else { (self.offset + above).clamp(0.0, end) };
            self.offset
        })
    }

    /// Before the conversation is drawn `view` high: where its end is then, if it was at its end and
    /// the height changed. A scroll area that keeps to its end goes there a frame late, and the end
    /// would trail what moves under it ("Needs you" as something in it opens or folds).
    fn end_in(&mut self, view: f32, now: f64) -> Option<f32> {
        let changed = self.view != view;
        self.view = view;
        let keep = changed && self.ended && !self.leaves(now) && !self.holding && self.tall > 0.0;
        keep.then(|| {
            // What is said meanwhile is followed too.
            self.follow = true;
            self.offset = (self.tall - view).max(0.0);
            self.offset
        })
    }

    /// The person scrolls it up on this frame, which wins over keeping it at its end. The scroll
    /// eases, so it is still there on the first frames.
    fn leave(&mut self, now: f64) {
        (self.leaving, self.follow) = (now + SCROLL_EASES, false);
    }

    /// The person's scroll up from its end is on its way: nothing holds the conversation there, also
    /// when the end comes up to meet it.
    fn leaves(&self, now: f64) -> bool {
        now < self.leaving
    }

    #[cfg(test)]
    pub(crate) fn ended(&self) -> bool {
        self.ended
    }

    #[cfg(test)]
    pub(crate) fn offset(&self) -> f32 {
        self.offset
    }

    /// Scrolls the conversation to `y`, of at most `most`, the next time it is drawn.
    fn send(&mut self, y: f32, most: f32) {
        (self.offset, self.scroll_to, self.ended) = (y, Some(y), most - y < 0.5);
    }

    /// The conversation was drawn with the item, if it is there still, `now` far down; `moving`:
    /// its width isn't at its last yet. False once another item can be noted.
    fn drawn(&mut self, now: Option<f32>, moving: bool) -> bool {
        if !self.holding {
            return false;
        }
        self.moved = 0.0;
        self.at = self.at.take().zip(now).map(|((id, before), now)| {
            self.moved = now - before;
            (id, now)
        });
        // Once more after the last change, to see that nothing moves any more.
        self.holding = moving || self.moved != 0.0;
        self.holding
    }

    fn take_moved(&mut self) -> f32 {
        std::mem::take(&mut self.moved)
    }

    /// The conversation was drawn scrolled to `offset`, of at most `most`. True when it is to go to
    /// its end again: it was there when its width began to change, which is over now. `measuring`:
    /// not all of its heights are those of its width yet.
    fn scrolled(&mut self, offset: f32, most: f32, measuring: bool, now: f64) -> bool {
        // Left alone it is where it was, or at its end when it got shorter than that.
        let left_alone = (offset - self.offset.min(most)).abs() < 0.1;
        self.ended = most - offset < 0.5;
        self.arrives(offset, now);
        self.offset = offset;
        self.follow &= left_alone || self.ended;
        if self.holding {
            return false;
        }
        if self.ended && self.by_view {
            self.at = None;
        }
        if measuring {
            // Each frame sets how far it is scrolled, so it doesn't keep to its end by itself. What
            // came in on this frame comes into view on the next, as it does then.
            self.follow = (self.follow || self.ended) && !self.leaves(now) && !self.eases(now);
            if self.follow && offset < most {
                self.send(most, most);
            }
            return false;
        }
        // Exactly there: only then does the scroll area keep to the end by itself.
        self.follow &= offset < most;
        self.follow
    }
}

/// An item's kind, two of its lengths, and how it is shown (cut or whole, under a name or not).
type SizeMark = (std::mem::Discriminant<FeedItem>, usize, usize, u8);

/// What tells an item from another that may take its place or a later state of itself, for the
/// kinds that can be skipped out of view. The rarer kinds ask or load something. `shown`: how the
/// view shows it, which changes its height as much as its words do.
// shortcut: lengths, not the words; another item of the same kind and length keeps the old height until it's in view.
fn size_mark(item: &FeedItem, shown: u8) -> Option<SizeMark> {
    let (a, b) = match item {
        FeedItem::User(u) => (u.text().len(), 0),
        FeedItem::Step { text, .. } | FeedItem::Agent { text, streaming: false } => (text.len(), 0),
        FeedItem::Work { tools, notes } => (tools.len() + notes.len(), tools.iter().filter(|(_, d)| *d == Some(false)).count()),
        FeedItem::Paused => (0, 0),
        _ => return None,
    };
    Some((std::mem::discriminant(item), a, b, shown))
}

/// The line left by asking for a new builder conversation: nothing has run since what's above it.
pub(crate) fn is_fresh_conversation_note(item: &FeedItem) -> bool {
    matches!(item, FeedItem::Step { text, .. } if text == craft_anything_engine::workspace::FRESH_CONVERSATION_NOTE)
}

/// The key pressed this frame that may move the keyboard, in a conversation `wide`: the last one, as
/// egui takes it. In a text field the arrow keys move its cursor.
pub(crate) fn keyboard_moves(ui: &Ui, wide: f32) -> Option<Keys> {
    let in_text = ui.ctx().text_edit_focused();
    // Egui weighs a place's distance by how straight it is ahead, and takes none more than 45 degrees
    // off. So one `wide` up or down is that way wherever across it is, and is taken before one three
    // times as far.
    let far = 3.0 * wide;
    ui.input(|i| {
        i.events.iter().rev().find_map(|e| match e {
            egui::Event::Key { key: egui::Key::Tab, pressed: true, .. } => Some(Keys::Tab),
            egui::Event::Key { key: egui::Key::ArrowUp | egui::Key::ArrowDown | egui::Key::ArrowLeft | egui::Key::ArrowRight, pressed: true, .. } => {
                (!in_text).then_some(Keys::Arrow { far })
            }
            _ => None,
        })
    })
}

/// How far past the edges of its view a list is laid out, so the message next to the last one in
/// view is there for a screen reader, and for the keyboard, to go to: further than the gap between
/// two.
pub(crate) const BESIDE_VIEW: f32 = 4.0 * chat::MESSAGE_GAP;

/// Whether an item shows something in the conversation.
pub(crate) fn shows(item: &FeedItem, advanced: bool) -> bool {
    !matches!(item, FeedItem::Plan(_) | FeedItem::PlanDismissed) && (advanced || !matches!(item, FeedItem::Work { .. }))
}

/// Whether a screen reader, or something else that asks for it, is told what the window shows.
pub(crate) fn has_reader(ui: &Ui) -> bool {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |_| ()).is_some()
}

/// The Try again line: the live tally when this app saw the run, else the one saved with the
/// project's usage so it survives a restart.
fn last_run_words(app: &CraftApp, root: &Path) -> Option<String> {
    if app.start_refused.contains(root) {
        return None;
    }
    app.last_run
        .get(root)
        .and_then(crate::usage::RunTally::words)
        .or_else(|| app.usage.get(root).and_then(|clock| clock.saved.last_run.as_ref()).map(crate::usage::RunTally::from_saved).and_then(|tally| tally.words()))
}

/// Each item of the feed, in order, with the work between messages folded into one line each.
/// Answers and "Try again" are collected, to act on afterwards.
fn draw_items(
    app: &mut CraftApp,
    ui: &mut Ui,
    ws: &Workspace,
    items: &Feed,
    FeedRoom { view, full, checks }: FeedRoom<'_>,
    answers: &mut Vec<(String, Answer, String)>,
    retry: &mut bool,
) {
    let ctx = &ui.ctx().clone();
    let top = ui.cursor().min.y;
    let advanced = !app.beginner();
    // Questions about the build, among the items they were asked after.
    let mut next_asked = 0;
    let mut questions_up_to = |app: &mut CraftApp, ui: &mut Ui, end: usize| {
        let before = next_asked;
        while let Some(a) = app.asked.get_mut(&ws.root).and_then(|l| l.get_mut(next_asked)).filter(|a| a.after <= end) {
            ui.push_id(("asked", next_asked), |ui| crate::just_ask::card(ui, a, !advanced));
            next_asked += 1;
        }
        // How many of the page's own ids they took.
        (next_asked - before) as u64
    };
    let width = ui.available_width();
    let sizes = [width, full, ui.ctx().pixels_per_point(), ui.text_style_height(&egui::TextStyle::Body)].map(f32::to_bits);
    let key = (ws.root.clone(), sizes, advanced, crate::i18n::language());
    let mut heights = std::mem::take(&mut app.feed_heights);
    let frame = ctx.cumulative_frame_nr();
    let changing = app.feed_anchor.changed.is_some();
    let moving = checks.moving() || app.state.panes.page_to_be().is_some() || changing;
    if changing {
        // Once it keeps still every height is measured again.
        crate::motion::next_frame(ctx);
    }
    if heights.last.root != ws.root {
        heights.last = LastDrawn::of(&ws.root);
    }
    if heights.mixed || heights.key.as_ref() != Some(&key) {
        let same_but_width = heights
            .key
            .as_ref()
            .is_some_and(|(root, [_, _, rest @ ..], mode, language)| (root, &rest[..], mode, language) == (&key.0, &key.1[2..], &key.2, &key.3));
        if moving && same_but_width {
            (heights.mixed, heights.stale) = (true, None);
        } else if same_but_width {
            (heights.mixed, heights.stale) = (false, Some(0..0));
            heights.key = Some(key);
        } else {
            heights = FeedHeights { key: Some(key), last: heights.last, ..Default::default() };
        }
    }
    // A question is drawn before the item it was asked after, so no run of work goes across one.
    let breaks: Vec<usize> = app.asked.get(&ws.root).map(|l| l.iter().map(|a| a.after).collect()).unwrap_or_default();
    heights.places.update(items, advanced, &breaks, app.running());
    // What follows a change was at another place, or not there, when it was measured.
    let known = heights.places.known();
    heights.stale = heights.stale.take().map(|s| s.start.min(known)..s.end.min(known));
    if heights.heights.len() > 2 * items.len() + REMEASURED {
        // Only the items still in the conversation keep a height.
        let here: std::collections::HashSet<FeedId> = items.entries().map(|e| e.id).collect();
        heights.heights.retain(|(id, _), _| here.contains(id));
    }
    // When each item came, for its fade; kept per project.
    let arrivals_id = egui::Id::unique(("feed-arrivals", &ws.root));
    let mut arrivals = ctx.data_mut(|d| d.remove_temp::<feed_view::Arrivals>(arrivals_id)).unwrap_or_default();
    arrivals.begin(ctx, items);
    let in_region = ctx.data(|d| d.get_temp::<Vec<String>>(egui::Id::unique(("needs-you-in-region", &ws.root)))).unwrap_or_default();
    let (find, found, reveal) = crate::find::targets(app);
    // The item the outline chose, to bring into view and give the keyboard; one gone is dropped.
    let goto = app.outline.goto.as_ref().filter(|(r, _)| *r == ws.root).map(|(_, id)| items.position(id));
    if goto == Some(None) {
        app.outline.goto = None;
    }
    let goto = goto.flatten();
    // What it is still on its way to is asked for again: it isn't where it was then.
    let (again, matched) = match app.feed_anchor.aim.as_ref().map(|aim| &aim.at) {
        Some(Target::Item(id)) => (items.position(id), false),
        Some(Target::Match(id)) => (None, find.is_some_and(|i| items.id(i).as_ref() == Some(id))),
        Some(Target::End) | None => (None, false),
    };
    let reveal = reveal || matched;
    let stars = crate::stars::of(app, &ws.root);
    // What is needed though it is out of view, and what is gone through to find its place.
    let focused = feed_layout::focused(ui, &heights.last, items);
    let held = app.feed_anchor.at.as_ref().filter(|_| app.feed_anchor.holding).and_then(|(id, _)| items.position(id));
    let mut needs = feed_layout::Needs { items: focused.iter().copied().chain(held).map(|i| i..i + 1).collect() };
    let keys = keyboard_moves(ui, full);
    if let Some(keys) = keys {
        // The buttons of a message; while messages are selected, the checkbox of one that has it.
        let takes = |i: usize| match items.get(i) {
            Some(item @ (FeedItem::User(_) | FeedItem::Agent { .. })) => {
                let said = message_actions::words(item).is_some_and(|w| !w.trim().is_empty());
                said && (!checks.on || items.id(i).is_some_and(|id| message_actions::is_kept(item, &id)))
            }
            Some(FeedItem::Work { .. }) => advanced,
            _ => false,
        };
        let open = |run: usize| items.id(run).is_some_and(|id| ctx.data(|d| d.get_temp(fold_id(&ws.root, &id))).unwrap_or(false));
        needs.items.extend(heights.places.reach(keys, &focused, takes, open));
        if heights.stale.is_some() {
            app.feed_anchor.measured = Some(frame);
        }
    }
    let mut gone_to = needs.items.clone();
    gone_to.extend(goto.or(again).map(|i| i..i + 1));
    gone_to.extend(find.filter(|_| reveal).map(|i| i..i + 1));
    let stops = heights.places.stops(&gone_to);
    let layer = ui.layer_id();
    let mut pass = Pass {
        goto: goto.or(again),
        focus: goto.is_some(),
        went: false,
        fresh: HashMap::new(),
        again: false,
        list: tell_list(ui, list_id(&ws.root), heights.places.shown()),
        nth: None,
        nodes: Vec::new(),
        stars,
        checks,
        beside: message_actions::beside(full),
        left: ui.cursor().min.x,
        located: crate::selections::located(app, ctx, &ws.root),
        view,
        top: None,
        drawn: Vec::new(),
        pressed: None,
        find,
        found,
        reveal,
        revealed: false,
        moving_run: false,
        in_region,
        t: Tokens::get(ctx),
        advanced,
        width,
        needs,
        heights: std::mem::take(&mut heights.heights),
        ids: 0,
        restless: false,
        answers,
        retry,
        builder: app.resolve_builder(ws.manifest.builder.as_deref()).unwrap_or_else(|| tr("The builder")),
        named: false,
        arrivals,
    };
    if let Some(list) = pass.list {
        // The scroll bar's part, for assistive technology (`show` does what is asked).
        ctx.accesskit_node_builder(list, |node| {
            node.add_action(egui::accesskit::Action::ScrollUp);
            node.add_action(egui::accesskit::Action::ScrollDown);
        });
    }
    let mut places = std::mem::take(&mut heights.places);
    let mut at = 0;
    while at < places.parts.len() {
        let y = ui.cursor().min.y;
        if let Some(jump) = places.jump(at, y, ui.clip_rect().y_range().expand(BESIDE_VIEW), &stops) {
            ui.add_space(jump.height);
            ui.skip_ahead_auto_ids(jump.ids as usize);
            pass.named = places.parts.get(jump.to - 1).is_some_and(|p| p.named);
            at = jump.to;
            continue;
        }
        let Some(part) = places.parts.get(at).cloned() else { break };
        #[cfg(test)]
        crate::frame_time_tests::count(crate::frame_time_tests::Work::Walk);
        let asked = questions_up_to(app, ui, part.items().start);
        let lead = ui.cursor().min.y - y;
        (pass.ids, pass.restless, pass.nth) = (asked, false, Some(part.nth));
        pass.part(app, ui, ws, items, part);
        places.walked(at, feed_layout::Walked { height: ui.cursor().min.y - y, lead, ids: pass.ids, named: pass.named, restless: pass.restless });
        at += 1;
    }
    heights.places = places;
    heights.last.items = pass.drawn.iter().filter_map(|(i, r)| Some((Spot::new(items.id(*i)?, *i), *r))).collect();
    let now = ctx.input(|i| i.time);
    let unsettled = heights.unsettled(&app.feed_anchor);
    if pass.went {
        app.outline.goto = None;
        if unsettled && let Some(id) = goto.and_then(|i| items.id(i)) {
            app.feed_anchor.aim(Target::Item(id), now);
        }
    }
    if pass.revealed
        && unsettled
        && let Some(id) = find.and_then(|i| items.id(i))
    {
        app.feed_anchor.aim(Target::Match(id), now);
    }
    app.outline.top = pass.top.map(|i| (ws.root.clone(), i));
    app.feed_anchor.spans = pass.drawn.iter().map(|(_, r)| egui::Rangef::new(r.top() - top, r.bottom() - top)).collect();
    heights.last.nodes = std::mem::take(&mut pass.nodes);
    if let Some((widget, id)) = note_focused_item(app, ctx, ws, items, &pass.drawn, layer, view) {
        heights.last.keyboard_in(widget, id);
    }
    // What a key or a screen reader moved the keyboard to comes into view, unless something chosen
    // since goes elsewhere. While the conversation is on its way somewhere the key is the later
    // wish: a scroll to a message, where the keyboard went too, runs out first, one to the end stops.
    let keyboard = &mut heights.last.keyboard;
    let to = keyboard.moved_to(ui, keys.is_some()).filter(|on| item_at(items, &pass.drawn, on.rect.center()).is_some()).map(|on| on.id);
    if (pass.went && goto.is_some()) || (pass.revealed && !matched) {
        keyboard.leave();
    } else {
        if to.is_some() {
            app.feed_anchor.yields(view.top() - top);
        }
        let scrolls = app.feed_anchor.eases(now) && !keyboard.eases(now);
        keyboard.bring_into_view(ui, to, view, scrolls);
    }
    let place = |id: &FeedId| pass.drawn.iter().find(|(drawn, _)| items.id(*drawn).as_ref() == Some(id)).map(|(_, r)| r.top() - top);
    let kept = app.feed_anchor.at.as_ref().and_then(|(id, _)| place(id));
    if !app.feed_anchor.drawn(kept, moving) {
        let near = item_near(app, ui, items, &pass.drawn, view, pass.pressed.as_ref().map(|(id, _)| id));
        app.feed_anchor.by_view = near.is_none();
        let id = near.or_else(|| items.id(pass.top?));
        app.feed_anchor.at = id.and_then(|id| place(&id).map(|y| (id, y)));
    }
    match pass.pressed.take() {
        Some((id, Pressed::Star(on))) => app.set_star(&id, on),
        Some((id, Pressed::Window)) => crate::message_window::open_from(app, ctx, ws, &id),
        Some((id, Pressed::Select { range })) => crate::selecting::pressed(app, ctx, ws, items, &id, range),
        None => {}
    }
    if pass.revealed
        && let Some(f) = app.state.keys.find.as_mut()
    {
        f.reveal = false;
    }
    questions_up_to(app, ui, usize::MAX);
    // Whatever asked for a scroll: a key, a jump, a new answer. Measuring waits until it is over.
    if ctx.viewport(|v| v.this_pass.scroll_target[1].is_some() || v.this_pass.scroll_delta.0.y != 0.0) {
        app.feed_anchor.easing = now + SCROLL_EASES;
    }
    // While its scroll bar is held, the pointer's place on the bar says how far it is scrolled, as a
    // share of all of its height: with other heights the conversation would run on under a pointer
    // that is still. Letting go draws a frame, which measures on.
    let held = app.feed_anchor.bar(ctx).is_some_and(|bar| bar.is_pointer_button_down_on());
    if heights.stale.is_some() && !held {
        crate::motion::next_frame(ctx);
    }
    if heights.stale.is_some() && !held && heights.remeasured != Some(frame) && !app.feed_anchor.eases(now) {
        heights.remeasured = Some(frame);
        measure_again(app, ui, ws, items, &mut pass, &mut heights);
    } else {
        // The id that takes, so what comes after the conversation has the same ones.
        ui.skip_ahead_auto_ids(1);
    }
    heights.heights = pass.heights;
    ctx.data_mut(|d| d.insert_temp(arrivals_id, pass.arrivals));
    app.feed_heights = heights;
}

/// Lays some of the parts still at the heights of another width out again, where nobody sees them,
/// after the conversation was drawn: they have their new heights from the next frame on, which
/// scrolls as much further, so nothing in view moves.
fn measure_again(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, items: &Feed, pass: &mut Pass, heights: &mut FeedHeights) {
    let count = heights.places.parts.len();
    // With none of them in view, what is there comes after the last (the Continue card).
    let top = pass.top.unwrap_or(items.len());
    let from = heights.places.part_of(top);
    // Gone somewhere else since, it starts there anew.
    let mut done = heights.stale.take().filter(|done| !done.is_empty() && (done.start..=done.end).contains(&from)).unwrap_or(from..from);
    // Out of what is painted; its state (what is folded) is the conversation's.
    let far = egui::pos2(ui.cursor().min.x, ui.clip_rect().bottom() + 1000.0);
    let room = egui::UiBuilder::new().scope_id(ui.scope_id()).max_rect(egui::Rect::from_min_size(far, Vec2::new(pass.width, 1.0))).invisible();
    let mut out = ui.new_child(room);
    // Nothing is brought into view from there, and what is drawn isn't laid out a second time: it
    // would take the place, and the keyboard, of what the person sees.
    (pass.again, pass.goto, pass.reveal) = (true, None, false);
    let seen: std::collections::HashSet<usize> = pass.drawn.iter().map(|(i, _)| *i).collect();
    let (mut measured, mut taller) = (Vec::new(), Vec::new());
    let (mut laid_out, mut up) = (0, true);
    while laid_out < REMEASURED && (done.start > 0 || done.end < count) {
        up = if up { done.end >= count } else { done.start > 0 };
        let at = if up { done.start - 1 } else { done.end };
        done = done.start.min(at)..done.end.max(at + 1);
        let Some(part) = heights.places.parts.get(at).cloned() else { break };
        let of_part = part.items();
        laid_out += of_part.len();
        let run = matches!(part.block, feed_view::Block::Run(_));
        if !run && seen.contains(&of_part.start) {
            continue;
        }
        let keys = |i: usize| items.id(i).map(|id| [(id.clone(), true), (id, false)]).into_iter().flatten();
        let height = |pass: &Pass, key: &(FeedId, bool)| pass.heights.get(key).map(|(_, h)| *h);
        let before: Vec<_> =
            of_part.clone().filter(|_| run).flat_map(|i| keys(i).map(move |key| (i, key))).filter_map(|(i, key)| Some((i, height(pass, &key)?, key))).collect();
        pass.named = at.checked_sub(1).and_then(|before| heights.places.parts.get(before)).is_some_and(|p| p.named);
        pass.restless = false;
        let y = out.cursor().min.y;
        pass.part(app, &mut out, ws, items, part);
        measured.push(feed_layout::Measured { part: at, height: out.cursor().min.y - y, restless: pass.restless });
        if run {
            // Some of a long run open over the view's top can be in view.
            taller.extend(before.into_iter().filter_map(|(i, was, key)| Some((i, height(pass, &key)? - was))));
        }
    }
    measured.sort_by_key(|m| m.part);
    let by = heights.places.measured(&measured);
    let whole = measured.iter().zip(by).filter_map(|(m, by)| match heights.places.parts.get(m.part)?.block {
        feed_view::Block::Item(i) => Some((i, by)),
        feed_view::Block::Run(_) => None,
    });
    taller.extend(whole);
    app.feed_anchor.grew(top, &taller, items);
    heights.stale = Some(done).filter(|done| done.start > 0 || done.end < count);
}

/// Keep which of the feed's items the keyboard is in, for "Star or unstar this message": the one
/// holding the focused widget; returned with that widget. Kept while the palette or a shortcut's
/// second key is open over it; dropped once the keyboard is somewhere else.
fn note_focused_item(
    app: &mut CraftApp,
    ctx: &egui::Context,
    ws: &Workspace,
    items: &Feed,
    drawn: &[(usize, egui::Rect)],
    layer: egui::LayerId,
    view: egui::Rect,
) -> Option<(egui::Id, FeedId)> {
    let focused = ctx.memory(|m| m.focused())?;
    // Only a widget in the feed's own layer and in its view: a popup over the feed (a shortcut's
    // second key waiting, a menu) or the prompt box's row under it isn't in a message there.
    let at = ctx.read_response(focused).map(|r| (r.layer_id, r.rect.center())).filter(|(l, p)| *l == layer && view.contains(*p)).map(|(_, p)| p);
    let item = at.and_then(|p| item_at(items, drawn, p));
    match &item {
        Some(id) => app.outline.focused = Some((ws.root.clone(), id.clone())),
        None if !app.state.palette.open && app.state.keys.chord.is_none() => app.outline.focused = None,
        None => {}
    }
    item.map(|id| (focused, id))
}

/// The item drawn at `p`, or beside it where its checkbox is.
fn item_at(items: &Feed, drawn: &[(usize, egui::Rect)], p: egui::Pos2) -> Option<FeedId> {
    let reach = |r: &egui::Rect| egui::Rect::from_min_max(r.min - Vec2::new(crate::selecting::Column::WIDTH, 0.0), r.max);
    drawn.iter().find(|(_, r)| reach(r).contains(p)).and_then(|(i, _)| items.id(*i))
}

/// The item in view that the person is at: the one `pressed`, else the one the keyboard is in, else
/// the one under the pointer, else the one the keyboard was in before the palette or the prompt box
/// took it.
fn item_near(app: &CraftApp, ui: &Ui, items: &Feed, drawn: &[(usize, egui::Rect)], view: egui::Rect, pressed: Option<&FeedId>) -> Option<FeedId> {
    let ctx = ui.ctx();
    let in_view = |id: &&FeedId| {
        let at = drawn.iter().find(|(drawn, _)| items.id(*drawn).as_ref() == Some(*id));
        at.is_some_and(|(_, r)| view.y_range().intersects(r.y_range()))
    };
    if let Some(id) = pressed.filter(in_view) {
        return Some(id.clone());
    }
    let keyboard = app.outline.focused.as_ref().map(|(_, id)| id).filter(in_view);
    let there_now = ctx.memory(|m| m.focused().is_some()) && !ctx.text_edit_focused();
    let pointer = || ctx.pointer_hover_pos().filter(|_| ui.rect_contains_pointer(view)).and_then(|p| item_at(items, drawn, p));
    keyboard.filter(|_| there_now).cloned().or_else(pointer).or_else(|| keyboard.cloned())
}

/// The id of a feed item's own place for the keyboard, which it has only while the outline sends
/// the keyboard to it and until the keyboard leaves it.
pub(crate) fn item_anchor(root: &Path, id: &FeedId) -> egui::Id {
    egui::Id::unique(("feed-item-anchor", root, id))
}

/// The id of the line a run of work folds into, by the run's first item, and of whether it is open.
pub(crate) fn fold_id(root: &Path, first: &FeedId) -> egui::Id {
    egui::Id::unique(("feed-work", root, first))
}

/// The list the messages of `root`'s conversation are in, for a screen reader.
fn list_id(root: &Path) -> egui::Id {
    egui::Id::unique(("feed-list", root))
}

/// Tells a screen reader of a list `id` of messages, `count` in all. Only the ones in view, and those
/// next to them, are in it at a time, each with its place among all of them ([`tell_message`]);
/// scrolling, or going to the last one, brings the next. `None` with no screen reader.
pub(crate) fn tell_list(ui: &Ui, id: egui::Id, count: usize) -> Option<egui::Id> {
    if !has_reader(ui) {
        return None;
    }
    ui.ctx().register_accesskit_parent(id, ui.unique_id());
    ui.ctx().accesskit_node_builder(id, |node| {
        node.set_role(egui::accesskit::Role::List);
        node.set_label(tr("Messages"));
        node.set_size_of_set(count);
        node.set_bounds(accesskit_rect(ui.clip_rect()));
        id
    })
}

/// What a message is drawn in, keyed by `key`: for a screen reader one of `list`. It is an article, as
/// in a feed, and not a row: it has words and buttons of its own to go through, which would be read
/// twice if it had a name too.
pub(crate) fn message_ui(key: impl std::hash::Hash + std::fmt::Debug, list: Option<egui::Id>) -> egui::UiBuilder {
    let builder = egui::UiBuilder::new().id_salt(key);
    match list {
        Some(list) => builder.accessibility_parent(list).accessibility_role(egui::accesskit::Role::Article),
        None => builder,
    }
}

/// Tells a screen reader that what is drawn in `ui` ([`message_ui`]) is the `nth` message, from 1, of
/// its list. Returns what it is told as. Egui brings it into view when asked to.
pub(crate) fn tell_message(ui: &Ui, nth: Option<usize>) -> egui::Id {
    let id = ui.unique_id();
    ui.ctx().accesskit_node_builder(id, |node| {
        if let Some(nth) = nth {
            // Accesskit counts from 0.
            node.set_position_in_set(nth.saturating_sub(1));
        }
        node.add_action(egui::accesskit::Action::ScrollIntoView);
    });
    id
}

/// Tells a screen reader where `id` is.
pub(crate) fn tell_place(ui: &Ui, id: egui::Id, rect: egui::Rect) {
    ui.ctx().accesskit_node_builder(id, |node| node.set_bounds(accesskit_rect(rect)));
}

fn accesskit_rect(r: egui::Rect) -> egui::accesskit::Rect {
    egui::accesskit::Rect { x0: r.min.x.into(), y0: r.min.y.into(), x1: r.max.x.into(), y1: r.max.y.into() }
}

#[cfg(test)]
thread_local! {
    /// How many feed items were laid out on this thread, to see that folded work isn't.
    static ITEMS_LAID_OUT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// How many feed items this thread has laid out so far.
#[cfg(test)]
pub(crate) fn items_laid_out() -> usize {
    ITEMS_LAID_OUT.with(std::cell::Cell::get)
}

/// How tall the open conversation is taken to be.
#[cfg(test)]
pub(crate) fn conversation_height(app: &CraftApp) -> f64 {
    app.feed_heights.places.height().expect("all of it was gone through")
}

/// The items drawn on the last frame, and where.
#[cfg(test)]
pub(crate) fn drawn_items(app: &CraftApp) -> Vec<(usize, egui::Rect)> {
    app.feed_heights.last.items.iter().map(|(spot, r)| (spot.at(), *r)).collect()
}

/// Whether some of the conversation still has the heights of another width.
#[cfg(test)]
pub(crate) fn measuring(app: &CraftApp) -> bool {
    app.feed_heights.stale.is_some()
}

/// What a press on a message's actions asks of the app (`crate::message_actions`).
enum Pressed {
    /// Star it, or (`false`) take its star off.
    Star(bool),
    /// Open it in its own window.
    Window,
    /// Select it, or, when messages are being selected, tick it or not; with `range`, every message
    /// from the last one ticked to it.
    Select { range: bool },
}

/// One frame's drawing of the feed.
struct Pass<'a> {
    /// The item the outline chose (`crate::outline`), to bring into view and give the keyboard;
    /// it was, this frame.
    goto: Option<usize>,
    went: bool,
    /// The keyboard goes to it: not when it is only still on its way into view ([`Aim`]).
    focus: bool,
    /// How tall each part laid out this frame is, by its key: none is laid out a second time, also
    /// not while the rest are measured, out of view (`again`, [`measure_again`]). It would take the
    /// place, and the keyboard, of the one the person sees.
    fresh: HashMap<(FeedId, bool), f32>,
    again: bool,
    /// For a screen reader, the list the messages are in ([`tell_list`]), which of them the part
    /// being drawn is, from 1, and what each one drawn is told as.
    list: Option<egui::Id>,
    nth: Option<usize>,
    nodes: Vec<(egui::Id, FeedId, Option<String>)>,
    /// The starred messages' numbers.
    stars: Arc<std::collections::HashSet<u64>>,
    /// The column of checkboxes on the left (`crate::selecting`), and where the messages start.
    checks: &'a crate::selecting::Column,
    left: f32,
    /// The numbers of the messages a saved selection's Show brought here, and how far in their
    /// highlight is (`crate::selections`).
    located: (Arc<std::collections::HashSet<u64>>, f32),
    /// What of the feed is in view.
    view: egui::Rect,
    /// A message's actions are beside it, not over it: by the conversation's usual width, so they
    /// don't change places as the checkboxes come.
    beside: bool,
    /// The first item that reaches below the top of the view: the outline's current row.
    top: Option<usize>,
    /// The items drawn this frame, where they are.
    drawn: Vec<(usize, egui::Rect)>,
    /// A message's action pressed that the app does once the feed is drawn.
    pressed: Option<(FeedId, Pressed)>,
    /// The item of the find bar's match shown (`crate::find`), every item with a match (sorted),
    /// and whether the match shown is still to be brought into view; it was, this frame.
    find: Option<usize>,
    found: Arc<Vec<usize>>,
    reveal: bool,
    revealed: bool,
    /// The items being drawn are in a run of work still opening or folding.
    moving_run: bool,
    /// The waiting requests "Needs you" shows (by request id): each is one compact row here.
    in_region: Vec<String>,
    t: Tokens,
    advanced: bool,
    width: f32,
    /// The items needed though they are out of view: what [`feed_layout::needs`] says, the one that
    /// keeps its place while the width changes, by which the others are placed, and the ones
    /// measured again.
    needs: feed_layout::Needs,
    /// The heights known from the frames before.
    heights: HashMap<(FeedId, bool), (SizeMark, f32)>,
    /// How many of the page's own ids the part being drawn took, and whether it is on its way to
    /// another height.
    ids: u64,
    restless: bool,
    answers: &'a mut Vec<(String, Answer, String)>,
    retry: &'a mut bool,
    /// The builder's name, as the person chose it.
    builder: String,
    /// The builder has been named since the person last spoke.
    named: bool,
    arrivals: feed_view::Arrivals,
}

impl Pass<'_> {
    fn part(&mut self, app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, items: &Feed, part: feed_layout::Part) {
        match part.block {
            feed_view::Block::Item(i) => self.item(app, ui, ws, items, i),
            feed_view::Block::Run(run) => self.run(app, ui, ws, items, run, part.summary.unwrap_or_default()),
        }
    }

    /// Tells a screen reader that what is drawn in `ui` is the message `id` of the list, or a line of
    /// folded work; `name`: what to call it when the reader is put on it.
    fn tell(&mut self, ui: &Ui, id: &FeedId, name: impl FnOnce() -> Option<String>) {
        if self.list.is_none() || self.again {
            return;
        }
        // What is in an open run of work isn't counted.
        let node = tell_message(ui, self.nth);
        ui.ctx().accesskit_node_builder(node, |node| node.add_action(egui::accesskit::Action::Focus));
        self.nodes.push((node, id.clone(), name()));
    }

    /// Where the one last told of is, once it is drawn.
    fn told(&self, ui: &Ui, rect: egui::Rect) {
        if let Some((node, ..)) = self.nodes.last().filter(|_| !self.again) {
            tell_place(ui, *node, rect);
        }
    }

    /// How far in the part keyed `key`, about to be drawn at the cursor, has faded.
    fn fade(&mut self, ui: &Ui, key: &(FeedId, bool)) -> f32 {
        let in_view = ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, Vec2::new(self.width, 1.0)));
        self.arrivals.shown(ui.ctx(), key, in_view)
    }

    /// Note item `i`, drawn or skipped from `y0` down to the cursor, as the one at the top of the
    /// view if it is the first to show more than a sliver below the view's top (the gap after it
    /// isn't counted).
    fn mark_top(&mut self, ui: &Ui, i: usize, y0: f32) {
        let y1 = ui.cursor().min.y - chat::MESSAGE_GAP;
        if self.top.is_none() && y1 > y0 && y1 > self.view.top() + theme::ControlSize::Small.height() {
            self.top = Some(i);
        }
    }

    /// Take the room of item `i` when it's out of view and its height is known, without drawing it;
    /// false when it has to be drawn. Either way it takes one of the page's own ids.
    fn skip(&mut self, ui: &mut Ui, i: usize, key: &(FeedId, bool), mark: Option<SizeMark>) -> bool {
        self.ids += 1;
        let size = if self.again {
            let Some(h) = self.fresh.get(key) else { return false };
            Vec2::new(self.width, *h)
        } else {
            let known = self.heights.get(key).filter(|(m, _)| !self.needs.has(i) && mark == Some(*m));
            let Some(size) = known.map(|(_, h)| Vec2::new(self.width, *h)) else { return false };
            if ui.is_rect_visible(egui::Rect::from_min_size(ui.cursor().min, size).expand2(Vec2::new(0.0, BESIDE_VIEW))) {
                return false;
            }
            size
        };
        // One id, as drawing it takes.
        ui.allocate_space(size);
        ui.add_space(chat::MESSAGE_GAP);
        true
    }

    /// The part keyed `key` was laid out, `height` tall.
    fn laid_out(&mut self, key: &(FeedId, bool), height: f32) {
        let before = self.fresh.insert(key.clone(), height);
        debug_assert!(before.is_none(), "{key:?} is laid out twice in a frame");
    }

    /// The line a run of finished work folds into, and under it, while it's open, the run's items
    /// as they are drawn on their own. Opening and folding ease the height; Reduce motion makes
    /// it instant.
    fn run(&mut self, app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, items: &Feed, run: std::ops::Range<usize>, summary: feed_view::Summary) {
        let Some(first) = items.id(run.start) else { return };
        let ctx = ui.ctx().clone();
        // Keyed on the run's first item, so it stays with the run when items before it go.
        let fold = fold_id(&ws.root, &first);
        // The find bar's match is in it: it opens to show it.
        if self.reveal && self.find.is_some_and(|i| run.contains(&i)) {
            ctx.data_mut(|d| d.insert_temp(fold, true));
        }
        // The outline chose this work: its line comes into view and takes the keyboard.
        let goto = !self.went && self.goto.is_some_and(|i| run.contains(&i));
        let y0 = ui.cursor().min.y;
        let open = ctx.data(|d| d.get_temp::<bool>(fold)).unwrap_or(false);
        let key = (first.clone(), true);
        let timed = summary.span.is_some_and(|d| d.as_secs() >= 1);
        // The builder's answer starts with its work: its name goes over the line.
        let named = !std::mem::replace(&mut self.named, true);
        let mark = Some((
            std::mem::discriminant(&items[run.start]),
            run.len(),
            summary.actions + summary.failed + summary.notes,
            u8::from(timed) | (u8::from(named) << 1),
        ));
        if !self.skip(ui, run.start, &key, mark.filter(|_| !goto)) {
            let shown = self.fade(ui, &key);
            let parts = feed_view::parts(&summary);
            let drawn = ui.scope_builder(message_ui(("feed run", &first), self.list), |ui| {
                self.tell(ui, &first, || Some(parts.iter().map(|p| p.text.as_str()).collect::<Vec<_>>().join(", ")));
                ui.multiply_opacity(shown);
                if named {
                    feed_view::speaker(ui, feed_view::Speaker::Builder(&self.builder), None, 0.0);
                }
                feed_view::work_row(ui, fold, &parts, open)
            });
            self.told(ui, drawn.response.rect);
            let row = &drawn.inner;
            if row.clicked() {
                ctx.data_mut(|d| d.insert_temp(fold, !open));
            }
            if goto {
                ui.scroll_to_rect(drawn.response.rect.expand2(Vec2::new(0.0, theme::space::LG)), Some(egui::Align::Min));
                if self.focus {
                    row.request_focus();
                }
                self.went = true;
            }
            self.drawn.push((run.start, drawn.response.rect));
            let height = drawn.response.rect.height();
            self.laid_out(&key, height);
            if let Some(m) = mark {
                self.heights.insert(key, (m, height));
            }
            ui.add_space(chat::MESSAGE_GAP);
        }
        self.mark_top(ui, run.start, y0);
        self.nth = None;
        let open = ctx.data(|d| d.get_temp::<bool>(fold)).unwrap_or(false);
        let openness = crate::motion::ease(&ctx, fold.with("openness"), open, crate::motion::Motion::Fold);
        self.restless |= openness != f32::from(u8::from(open));
        if openness <= 0.0 {
            if self.again {
                // Every height is that of the width there is now, but for these: they aren't laid out.
                for id in run.filter_map(|i| items.id(i)) {
                    self.heights.remove(&(id, false));
                }
            }
            return;
        }
        // The open run's height, where an opening one stops and a folding one starts.
        let full = fold.with("full");
        let top = ui.cursor().min;
        if openness >= 1.0 {
            for i in run {
                self.item(app, ui, ws, items, i);
            }
            ctx.data_mut(|d| d.insert_temp(full, ui.cursor().min.y - top.y));
            return;
        }
        // Moving: the items as they will be, cut at the height reached so far.
        let reached = ctx.data(|d| d.get_temp::<f32>(full)).unwrap_or(0.0) * openness;
        let mut body = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(egui::Rect::from_min_size(top, Vec2::new(self.width, f32::INFINITY)))
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        body.set_clip_rect(ui.clip_rect().intersect(egui::Rect::from_min_size(top, Vec2::new(self.width, reached))));
        self.moving_run = true;
        // Its items take their ids from the part under the line, not from the page.
        let ids = self.ids;
        for i in run {
            self.item(app, &mut body, ws, items, i);
        }
        self.ids = ids + 1 + u64::from(reached > 0.0);
        self.moving_run = false;
        ctx.data_mut(|d| d.insert_temp(full, body.min_rect().height()));
        if reached > 0.0 {
            ui.advance_cursor_after_rect(egui::Rect::from_min_size(top, Vec2::new(self.width, reached)));
        }
    }

    /// One item: the person's message under their name, the builder's words on the page (under
    /// its name at the start of its answer), a step, a card.
    fn item(&mut self, app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, items: &Feed, i: usize) {
        let y0 = ui.cursor().min.y;
        self.item_at(app, ui, ws, items, i);
        self.mark_top(ui, i, y0);
    }

    fn item_at(&mut self, app: &mut CraftApp, ui: &mut Ui, ws: &Workspace, items: &Feed, i: usize) {
        let (Some(item), Some(id)) = (items.get(i), items.id(i)) else { return };
        // Nothing is drawn for these here (the plan is pinned or in "Needs you"; Simple mode hides
        // the tool-by-tool work), so they take no gap either: else the feed ends in an empty band.
        if !shows(item, self.advanced) {
            return;
        }
        let named = match item {
            FeedItem::User(_) => {
                self.named = false;
                false
            }
            FeedItem::Agent { .. } => !std::mem::replace(&mut self.named, true),
            _ => false,
        };
        let prose = egui::Id::unique(("feed-prose", &ws.root, &id));
        let target = self.find == Some(i);
        // The find bar's match may be past where a long message is cut: it is shown whole.
        if target && self.reveal && matches!(item, FeedItem::Agent { .. }) {
            ui.data_mut(|d| d.insert_temp(prose.with("open"), true));
        }
        let open = ui.data(|d| d.get_temp::<bool>(prose.with("open"))).unwrap_or(false);
        let shown = u8::from(open) | (u8::from(named) << 1);
        let key = (id.clone(), false);
        // The outline chose this item: it comes into view and takes the keyboard.
        let goto = !self.went && self.goto == Some(i);
        // The last item may still be growing; the match to bring into view is drawn.
        let draw = (target && self.reveal) || goto || i + 1 == items.len();
        if self.skip(ui, i, &key, size_mark(item, shown).filter(|_| !draw)) {
            return;
        }
        // A message's actions: beside it, or in a narrow column on the line over it. A saved
        // message can be starred and opened in its own window; any can be copied.
        let star = message_actions::is_kept(item, &id).then(|| id.number().is_some_and(|n| self.stars.contains(&n)));
        let starred = star == Some(true);
        let beside = self.beside;
        let selecting = self.checks.on;
        let actions_id = message_actions::row_id(&ws.root, &id);
        let mut action = None;
        // Only what can be selected has a checkbox.
        let check = star.is_some() && (selecting || self.checks.open > 0.0);
        let ticked = check && id.number().is_some_and(|n| self.checks.ticked.contains(&n));
        let (checks, left) = (self.checks, self.left);
        let mut toggled = false;
        // Behind its whole row: that a click there ticks it, while messages are being selected, and
        // the highlight of a ticked one, as far in as its checkbox, or of a located one. A cut
        // message fades into them, not into the page.
        let located = if star.is_some() && id.number().is_some_and(|n| self.located.0.contains(&n)) { self.located.1 } else { 0.0 };
        let hover_id = actions_id.with("row-hover");
        let pointed = check && selecting && ui.data(|d| d.get_temp::<bool>(hover_id)).unwrap_or(false);
        let hover = if check { crate::motion::ease(ui.ctx(), hover_id, pointed, crate::motion::Motion::Hover) } else { 0.0 };
        let found = self.found.binary_search(&i).is_ok();
        let washes = row_washes(&self.t, hover, if ticked { self.checks.open } else { 0.0 }, located, found);
        let under = washes.map(|wash| (wash != egui::Color32::TRANSPARENT).then(|| (ui.painter().add(egui::Shape::Noop), wash)));
        let page = washes.into_iter().fold(self.t.canvas, egui::Color32::blend);
        // Behind the item: a mark on one holding a find match, stronger on the match shown.
        let backdrop = found.then(|| ui.painter().add(egui::Shape::Noop));
        #[cfg(test)]
        ITEMS_LAID_OUT.with(|n| n.set(n.get() + 1));
        let t = self.t;
        let advanced = self.advanced;
        let mut moving = false;
        // Keyed by the item's id, so what egui keeps for it (a folded section) stays with it
        // when items before it go.
        let faded = self.fade(ui, &key);
        let builder = self.builder.clone();
        let drawn = ui.scope_builder(message_ui(("feed item", &id), self.list), |ui| {
            self.tell(ui, &id, || match item {
                FeedItem::Step { text, .. } => Some(text.clone()),
                _ => crate::outline::item_name(item, &builder),
            });
            ui.multiply_opacity(faded);
            // The message's checkbox, level with its first line, whose middle is at `y`. Drawn as
            // the message is, so Tab meets them in the conversation's order.
            let mut checkbox = |ui: &mut Ui, y: f32, words: &str| {
                if check {
                    toggled = selection_checkbox(ui, checks, egui::pos2(left, y), message_actions::select_id(&ws.root, &id), ticked, words);
                }
            };
            match item {
                FeedItem::User(_) | FeedItem::Agent { .. } => {
                    let look = feed_view::Look {
                        id: prose,
                        builder: &self.builder,
                        named,
                        when: None,
                        actions: message_actions::width(),
                        beside,
                        whole: false,
                        glossary: !advanced,
                        page,
                    };
                    moving = feed_view::message(ui, item, &look, |ui, around| {
                        checkbox(ui, around.line, around.words);
                        action = message_actions::row(ui, actions_id, around.over, around.at, star, selecting);
                    });
                }
                FeedItem::Step { text, .. } => chat::activity_row(ui, RichText::new(text).color(t.text_dim).size(theme::SMALL)),
                FeedItem::Paused => chat::activity_row(ui, RichText::new(tr("Paused.")).color(t.text_dim).size(theme::SMALL)),
                // Tool-by-tool work is for Advanced mode; Simple mode shows the plain-words story.
                FeedItem::Work { tools, notes } if advanced => work(ui, tools, notes, advanced, &t),
                FeedItem::Work { .. } => {}
                // Pinned above the prompt box instead (see `checklist`).
                FeedItem::Plan(_) | FeedItem::PlanDismissed => {}
                // Waiting, and answered in "Needs you": one row, which takes the keyboard there.
                FeedItem::Ask { request, answer: None, .. } if self.in_region.contains(&request.id) => {
                    let approval = request.kind == RequestKind::Approval;
                    let title = if approval {
                        let registry = app.engine.registry();
                        crate::needs_you::title(request, crate::needs_you::Asked::of(request, |id| registry.get(id).map(|s| s.effects)))
                    } else {
                        request.title.clone()
                    };
                    if crate::needs_you::feed_row(ui, &title, approval).clicked() {
                        crate::needs_you::focus_entry(ui.ctx(), &ws.root, id.clone());
                    }
                }
                FeedItem::Ask { request, answer, .. } => {
                    if let Some(a) = ask_card(app, ui, request, answer.as_deref()) {
                        self.answers.push(a);
                    }
                }
                FeedItem::Check(c) => {
                    let ctx = ui.ctx().clone();
                    // Its pictures make it taller once they are read.
                    self.restless |= check_card(app, ui, &ctx, ws, c);
                }
                FeedItem::Error { message, remediation, log } => {
                    // Asking for a new conversation (#2436) adds a line, and the build still failed.
                    let last = items.iter().skip(i + 1).all(is_fresh_conversation_note);
                    let shown = crate::notice::failure(ui, message, remediation.as_deref(), log.as_deref(), |ui| {
                        // A pause or a stop part-way gets the Continue card below instead.
                        if last && !app.running() && !can_continue(app, ws) {
                            ui.add_space(theme::space::SM);
                            ui.horizontal_wrapped(|ui| {
                                if widgets::primary_icon(ui, Some(Meaning::Retry.icon()), "Try again", true).clicked() {
                                    *self.retry = true;
                                }
                                done_button(app, ui, ws);
                                // A fix that names a command to run (sign in, install…) offers to copy it.
                                if let Some(cmd) = remediation.as_deref().and_then(command_in)
                                    && widgets::secondary(ui, Some(Meaning::Copy.icon()), "Copy the command").tip(cmd).clicked()
                                {
                                    ui.ctx().copy_text(cmd.to_string());
                                }
                            });
                            if let Some(words) = last_run_words(app, &ws.root) {
                                ui.add(egui::Label::new(RichText::new(words).color(t.text_dim).size(theme::SMALL)).wrap());
                            }
                        }
                    });
                    if shown.action
                        && let Some(l) = log
                    {
                        app.open_log(l);
                    }
                }
            }
        });
        self.told(ui, drawn.response.rect);
        // A message folding or unfolding is between heights: neither is the one to remember.
        self.restless |= moving;
        self.laid_out(&key, drawn.response.rect.height());
        match size_mark(item, shown).filter(|_| !moving) {
            Some(m) => self.heights.insert(key, (m, drawn.response.rect.height())),
            None => self.heights.remove(&key),
        };
        let rect = drawn.response.rect;
        self.drawn.push((i, rect));
        // The conversation's whole width, however narrow the message is; the checkbox left of a ticked
        // one says that it is. The gap to the next row stays clear.
        let row = egui::Rect::from_x_y_ranges(left..=left + self.width, rect.y_range()).expand(theme::space::XS);
        for (idx, wash) in under.into_iter().flatten() {
            ui.painter().set(idx, egui::epaint::RectShape::filled(row, t.r_lg(), wash));
        }
        if located > 0.0 {
            // A bar inside its left edge, so a located message isn't told by a tint alone, nor lost
            // where it is ticked too. Short of the row's round corners.
            let bar = egui::Rect::from_min_size(row.left_top(), Vec2::new(LOCATED_BAR, row.height())).shrink2(Vec2::new(0.0, theme::space::SM));
            ui.painter().rect_filled(bar, LOCATED_BAR / 2.0, t.located.gamma_multiply(located));
        }
        if check && selecting {
            // The room its checkbox has beside it counts as the message too.
            let reach = egui::Rect::from_min_max(row.min - Vec2::new(crate::selecting::Column::WIDTH, 0.0), row.max).intersect(self.view);
            let (over, clicked) = row_pointer(ui, reach, actions_id);
            if over {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if over != pointed {
                // Shown on the next frame, under what is drawn there.
                ui.data_mut(|d| d.insert_temp(hover_id, over));
                crate::motion::next_frame(ui.ctx());
            }
            if clicked && !toggled {
                toggled = true;
                // A click on words puts egui's text cursor there: a later Shift+click would select
                // the text from there to it. A second click still selects its word.
                if ui
                    .input(|i| !i.pointer.button_double_clicked(egui::PointerButton::Primary) && !i.pointer.button_triple_clicked(egui::PointerButton::Primary))
                    && let Some(text) = ui.ctx().plugin_opt::<egui::text_selection::LabelSelectionState>()
                {
                    text.lock().clear_selection();
                }
            }
        }
        if toggled {
            self.pressed = Some((id.clone(), Pressed::Select { range: ui.input(|i| i.modifiers.shift) }));
        }
        match action {
            Some(message_actions::Action::Copy) => {
                if let Some(words) = message_actions::words(item) {
                    ui.ctx().copy_text(words.into_owned());
                }
            }
            Some(message_actions::Action::Window) => self.pressed = Some((id.clone(), Pressed::Window)),
            Some(message_actions::Action::Select) => self.pressed = Some((id.clone(), Pressed::Select { range: ui.input(|i| i.modifiers.shift) })),
            Some(message_actions::Action::Star) => self.pressed = Some((id.clone(), Pressed::Star(!starred))),
            None => {}
        }
        // The item's own place for the keyboard, which the outline sends it to: there only while
        // it is being sent there or has the keyboard, so Tab doesn't stop on every message.
        let anchor = item_anchor(&ws.root, &id);
        if goto || ui.memory(|m| m.has_focus(anchor)) {
            let resp = ui.interact(rect, anchor, egui::Sense::FOCUSABLE);
            let name = crate::outline::item_name(item, &self.builder).unwrap_or_else(|| tr("Work"));
            let name = if starred { trf("{what}, starred", &[("what", &name)]) } else { name };
            resp.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Article, true, &name));
            widgets::focus_ring(ui, &resp, rect.expand(theme::space::XXS));
            if goto {
                // A little of what comes before shows above it, clear of the view's edge.
                ui.scroll_to_rect(rect.expand2(Vec2::new(0.0, theme::space::LG)), Some(egui::Align::Min));
                if self.focus {
                    resp.request_focus();
                }
                self.went = true;
            }
        }
        if let Some(idx) = backdrop {
            let rect = drawn.response.rect.expand2(Vec2::new(theme::space::XS, theme::space::XXS));
            let fill = match_fill(&t, target, ticked || located > 0.0);
            let shape: egui::Shape = if target {
                egui::epaint::RectShape::new(rect, t.radius_sm, fill, egui::Stroke::new(1.5, t.accent_ink), egui::StrokeKind::Outside).into()
            } else {
                // A bar down its left edge, so a match isn't told by a tint alone, nor lost where
                // the message is ticked.
                let bar = egui::Rect::from_x_y_ranges(rect.left() - theme::space::XXS..=rect.left(), rect.y_range());
                vec![
                    egui::epaint::RectShape::filled(rect, t.radius_sm, fill).into(),
                    egui::epaint::RectShape::filled(bar, theme::space::XXS / 2.0, t.accent_ink).into(),
                ]
                .into()
            };
            ui.painter().set(idx, shape);
        }
        // Brought into view once it is drawn at its full height.
        if target && self.reveal && !moving && !self.moving_run {
            ui.scroll_to_rect(drawn.response.rect, Some(egui::Align::Center));
            self.revealed = true;
        }
        ui.add_space(chat::MESSAGE_GAP);
    }
}

/// How wide the bar on a located message is.
const LOCATED_BAR: f32 = 3.0;

/// What is under a message's whole row, one over the other: that it is `hover`ed while a press on it
/// ticks it, and the wash of a `ticked` one or a `located` one, each as far in as said. Only one
/// wash, or its quieter words wouldn't read: a message that is both has the bar of a located one.
pub(crate) fn row_washes(t: &Tokens, hover: f32, ticked: f32, located: f32, found: bool) -> [egui::Color32; 2] {
    let wash = if ticked > 0.0 { t.accent_soft.gamma_multiply(ticked) } else { t.located_soft.gamma_multiply(located) };
    // Weaker under another wash (`found`: that of a find match), or the words on both wouldn't read.
    let strength = if ticked > 0.0 || located > 0.0 || found { 0.03 } else { 0.07 };
    [t.text.gamma_multiply(strength * hover), wash]
}

/// What the pointer does on a message's `row` while messages are being selected: whether it points
/// at it, and whether it clicked it. Its words and the room around them count, also the words
/// that can be selected by dragging over them; the controls on it (`actions`, and whatever takes
/// the keyboard: Show more, the checkbox) keep their own click.
fn row_pointer(ui: &Ui, row: egui::Rect, actions: egui::Id) -> (bool, bool) {
    if !ui.rect_contains_pointer(row) || ui.input(|i| i.pointer.is_decidedly_dragging()) {
        return (false, false);
    }
    let ctx = ui.ctx();
    let control =
        |id: egui::Id| message_actions::is_one(actions, id) || ctx.read_response(id).is_some_and(|r| r.sense.senses_click() && r.sense.is_focusable());
    let (clicked, under) = ctx.interaction_snapshot(|s| (s.clicked, s.contains_pointer.iter().copied().collect::<Vec<_>>()));
    (!under.into_iter().any(control), ui.input(|i| i.pointer.primary_clicked()) && !clicked.is_some_and(control))
}

/// What a message holding a find match is filled with; `shown`: the match the find bar is on. One
/// with a wash across its row already (`washed`: ticked or located) gets no other: its quieter words
/// wouldn't read.
pub(crate) fn match_fill(t: &Tokens, shown: bool, washed: bool) -> egui::Color32 {
    match (washed, shown) {
        (true, _) => egui::Color32::TRANSPARENT,
        (false, true) => t.accent_soft,
        (false, false) => t.accent_soft.gamma_multiply(0.45),
    }
}

/// A message's checkbox in the column `checks`, before the messages that start at `at`, its middle
/// level with `at`: all of them on one vertical, however wide a message is. True when it was
/// pressed. Once messages aren't being selected any more it is only a picture that goes.
fn selection_checkbox(ui: &mut Ui, checks: &crate::selecting::Column, at: egui::Pos2, id: egui::Id, ticked: bool, words: &str) -> bool {
    let side = theme::ControlSize::Small.height();
    let rect = egui::Rect::from_min_size(egui::pos2(at.x - crate::selecting::Column::GAP - side, at.y - side / 2.0), Vec2::splat(side));
    // A child that takes no room.
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(rect));
    ui.multiply_opacity(checks.open);
    if checks.on {
        return message_actions::checkbox(&mut ui, rect, id, ticked, words).clicked();
    }
    message_actions::paint_checkbox(&ui, rect, ticked, 0.0);
    false
}

fn work(ui: &mut Ui, tools: &[(String, Option<bool>)], notes: &[String], advanced: bool, t: &Tokens) {
    let running = tools.iter().any(|(_, d)| d.is_none());
    let failed = tools.iter().filter(|(_, d)| *d == Some(false)).count();
    let title = if tools.is_empty() {
        one_line(notes.last().map(String::as_str).unwrap_or_default())
    } else {
        let n = tools.len().to_string();
        if running { trf("Working… ({n} steps so far)", &[("n", &n)]) } else { trf("Worked through {n} steps", &[("n", &n)]) }
    };
    // The notes in the body wrap inside the window (#666). A collapsing header's title never wraps
    // (egui lays it out on one line), so with no tool the title is the note's first line only.
    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
    // Its arrow under the run's own, its words in line with the messages'.
    ui.spacing_mut().indent = feed_view::GUTTER;
    egui::CollapsingHeader::new(RichText::new(title).color(t.text_dim).size(theme::CAPTION)).default_open(advanced).icon(feed_view::gutter_arrow).show(
        ui,
        |ui| {
            // One list: its lines sit close together, no taller than their words.
            ui.spacing_mut().interact_size.y = theme::leading(theme::CODE);
            ui.spacing_mut().item_spacing.y = theme::space::XS;
            for (tool, done) in tools {
                ui.horizontal(|ui| {
                    let (icon, col) = match done {
                        None => ("loader", t.text_faint),
                        Some(true) => (crate::icons::Meaning::Passed.icon(), t.success),
                        Some(false) => (crate::icons::Meaning::Failed.icon(), t.warning),
                    };
                    icons::show(ui, icon, theme::icon::XS, col);
                    ui.label(RichText::new(tool.replace('_', " ")).font(theme::mono(theme::CODE)).color(t.text_dim));
                });
            }
            for n in notes {
                ui.label(RichText::new(n).italics().color(t.text_faint).size(theme::CAPTION));
            }
            if failed > 0 {
                ui.label(
                    RichText::new(trf("{n} step(s) didn't work and were retried or skipped.", &[("n", &failed.to_string())]))
                        .color(t.text_faint)
                        .size(theme::CAPTION),
                );
            }
        },
    );
}

/// A note's first line, cut to a length a header title can show on one line (#666).
fn one_line(text: &str) -> String {
    const MAX: usize = 90;
    let first = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    if first.chars().count() <= MAX {
        first.to_string()
    } else {
        let cut: String = first.chars().take(MAX).collect();
        format!("{}…", cut.trim_end())
    }
}

/// A question or approval card. Returns the person's answer when they give one.
/// The project's last run stopped part-way without pausing (the app or the computer closed while
/// it worked): its saved status still says it's working, but nothing is.
pub fn interrupted(app: &CraftApp, ws: &Workspace) -> bool {
    !app.runs.is_busy(&ws.root) && matches!(ws.manifest.status, Status::Inspecting | Status::Building | Status::Checking)
}

/// The build can carry on where it stopped: it was paused, or interrupted.
pub fn can_continue(app: &CraftApp, ws: &Workspace) -> bool {
    interrupted(app, ws) || (!app.runs.is_busy(&ws.root) && ws.manifest.status == Status::Stopped)
}

/// "Paused" or "This build stopped part-way", with one Continue button: like a question card,
/// at the end of the feed.
fn continue_card(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    let t = Tokens::get(ui.ctx());
    let (title, body) = if interrupted(app, ws) {
        (
            "This build stopped part-way",
            "Craft Anything or the computer closed while it was working. Everything so far is kept; Continue picks up where it stopped.",
        )
    } else {
        ("Paused", "Everything so far is kept. Continue picks up where it stopped.")
    };
    let mut go = false;
    egui::Frame::new().fill(t.card).stroke(egui::Stroke::new(1.5, t.accent)).corner_radius(t.r_lg()).inner_margin(theme::pad::CARD).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            icons::show(ui, "history", theme::icon::LG, t.accent);
            ui.add(egui::Label::new(RichText::new(tr(title)).font(theme::semibold(theme::BODY))).wrap());
        });
        ui.add(egui::Label::new(RichText::new(tr(body)).color(t.text_dim)).wrap());
        ui.add_space(theme::space::SM);
        ui.horizontal(|ui| {
            go = widgets::primary_icon(ui, Some(crate::icons::Meaning::Continue.icon()), "Continue", true).clicked();
            done_button(app, ui, ws);
        });
    });
    ui.add_space(chat::MESSAGE_GAP);
    if go {
        app.continue_build();
    }
}

/// "It's done": the person is happy with the build as it is, so it stops offering to carry on
/// (#210). Shown only when nothing is running.
fn done_button(app: &mut CraftApp, ui: &mut Ui, ws: &Workspace) {
    if widgets::secondary(ui, Some(crate::icons::Meaning::Chosen.icon()), "It's done")
        .tip(tr("Keep the build as it is and stop offering to carry on."))
        .clicked()
    {
        app.act("project_build_finish", serde_json::json!({"project": ws.root}), tr("Call the build done"));
    }
}

fn ask_card(app: &mut CraftApp, ui: &mut Ui, r: &Request, answered: Option<&str>) -> Option<(String, Answer, String)> {
    let t = Tokens::get(ui.ctx());
    let approval = r.kind == RequestKind::Approval;
    let border = if approval { t.warning } else { t.accent };
    let mut out = None;
    egui::Frame::new().fill(t.card).stroke(egui::Stroke::new(1.5, border)).corner_radius(t.r_lg()).inner_margin(theme::pad::CARD).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            icons::show(ui, if approval { crate::icons::Meaning::Approval.icon() } else { crate::icons::Meaning::Question.icon() }, theme::icon::LG, border);
            ui.add(egui::Label::new(RichText::new(crate::needs_you::heading(r)).font(theme::semibold(theme::BODY))).wrap());
        });
        if !r.detail.is_empty() {
            if approval {
                egui::CollapsingHeader::new(RichText::new(tr("Details")).color(t.text_faint).size(theme::CAPTION))
                    .id_salt(("detail", &r.id))
                    .icon(widgets::disclosure_icon)
                    .show(ui, |ui| {
                        ui.label(RichText::new(&r.detail).font(theme::mono(theme::CODE)).color(t.text_dim));
                    });
            } else {
                ui.add(egui::Label::new(RichText::new(&r.detail).color(t.text_dim)).wrap());
            }
        }
        ui.add_space(theme::space::SM);
        if let Some(a) = answered {
            ui.label(RichText::new(trf("You answered: {a}", &[("a", a)])).color(t.text_faint));
            return;
        }
        if app.workspace.as_ref().is_some_and(|ws| app.conversation_jobs.answers.contains_key(&(ws.root.clone(), r.id.clone()))) {
            ui.label(tr("Sending your answer…"));
            ui.disable();
        }
        if approval {
            ui.label(
                RichText::new(tr("This is outside what the builder may do on its own. Nothing happens until you say so."))
                    .color(t.text_faint)
                    .size(theme::CAPTION),
            );
            ui.add_space(theme::space::XS);
            // The same choices, and answers, as in "Needs you" above the prompt box.
            out = crate::needs_you::choices(ui, r);
            return;
        }
        // The same answers as in "Needs you", which shows them while the question waits.
        out = crate::needs_you::question_controls(ui, r, app.state.answers.entry(r.id.clone()).or_default());
    });
    out
}

/// The command a fix tells the person to run: the first `quoted` span that reads like one
/// (fixes quote commands, in any language they're written in).
pub fn command_in(remediation: &str) -> Option<&str> {
    let mut parts = remediation.split('`');
    parts.next()?;
    let cmd = parts.next()?.trim();
    // An unclosed quote isn't one, nor is a single word like `app/`.
    (parts.next().is_some() && cmd.contains(' ') && !cmd.contains('\n')).then_some(cmd)
}

/// What the build must do, each on its own: how many hold, every one that doesn't (with why), what
/// couldn't be compared, and the ones that hold behind "Show the ones that are met".
fn claims_list(ui: &mut Ui, c: &CheckResult, t: &Tokens) {
    if c.claims.is_empty() && c.unknowns.is_empty() {
        return;
    }
    ui.add_space(theme::space::SM);
    if !c.claims.is_empty() {
        let held = c.claims.iter().filter(|x| x.passed).count();
        let line = trf("{held} of {n} requirements met", &[("held", &held.to_string()), ("n", &c.claims.len().to_string())]);
        ui.label(RichText::new(line).color(t.text_dim).size(theme::SMALL));
    }
    let row = |ui: &mut Ui, icon: &str, colour: Color32, text: String| {
        ui.horizontal_wrapped(|ui| {
            icons::show(ui, icon, theme::icon::SM, colour);
            ui.add(egui::Label::new(RichText::new(text).size(theme::SMALL).line_height(Some(theme::leading(theme::SMALL))).color(colour)).wrap());
        });
    };
    for claim in c.claims.iter().filter(|x| !x.passed) {
        let text = if claim.detail.is_empty() { claim.title.clone() } else { format!("{}: {}", claim.title, claim.detail) };
        row(ui, crate::icons::Meaning::Warning.icon(), t.warning, text);
    }
    for u in &c.unknowns {
        row(ui, crate::icons::Meaning::Info.icon(), t.text_dim, trf("Not compared yet: {what}", &[("what", u)]));
    }
    if c.claims.iter().any(|x| x.passed) {
        egui::CollapsingHeader::new(RichText::new(tr("Show the ones that are met")).size(theme::SMALL))
            .id_salt(("claims", c.round))
            .icon(widgets::disclosure_icon)
            .show(ui, |ui| {
                for claim in c.claims.iter().filter(|x| x.passed) {
                    row(ui, crate::icons::Meaning::Passed.icon(), t.text_dim, claim.title.clone());
                }
            });
    }
}

/// A check card's title: its own number among the build's checks (a round runs several checks,
/// so the round alone gave two cards the same title, #2814), and how alike when compared.
pub(crate) fn check_title(c: &CheckResult) -> String {
    let n = c.shown_number().to_string();
    match c.similarity {
        Some(s) => trf("Check {n}: about {s}% like the original", &[("n", &n), ("s", &format!("{s:.0}"))]),
        None => trf("Check {n}", &[("n", &n)]),
    }
}

/// A check as a card. True while its pictures are still being read.
fn check_card(app: &mut CraftApp, ui: &mut Ui, ctx: &egui::Context, ws: &Workspace, c: &CheckResult) -> bool {
    let t = Tokens::get(ui.ctx());
    let mut reading = false;
    widgets::card(&t).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            icons::show(ui, "scan-search", theme::icon::LG, t.accent_ink);
            let title = check_title(c);
            // Wrapped: on one line it was wider than a narrow feed (the smallest window at 200%).
            ui.add(egui::Label::new(RichText::new(title).font(theme::semibold(theme::BODY))).wrap());
        });
        // The per-width measurements are for Advanced mode; a failed check's reason always shows.
        if !app.beginner() || c.similarity.is_none() {
            ui.add(egui::Label::new(RichText::new(&c.note).color(t.text_dim).size(theme::CAPTION).line_height(Some(theme::leading(theme::CAPTION)))).wrap());
        }
        claims_list(ui, c, &t);
        // Several pages: each one's likeness; clicking one shows its pictures below.
        let picked_id = egui::Id::unique(("check-page", c.round));
        let mut picked: usize = ui.data(|d| d.get_temp(picked_id)).unwrap_or(0);
        if c.pages.len() > 1 {
            picked = picked.min(c.pages.len() - 1);
            ui.add_space(theme::space::SM);
            for (i, p) in c.pages.iter().enumerate() {
                let text = format!("{}  {:.0}%", if p.dir.is_empty() { tr("start page") } else { p.name.clone() }, p.similarity);
                let colour = if p.similarity >= app.settings.build.good_enough { t.text_dim } else { t.warning };
                if ui.selectable_label(i == picked, RichText::new(text).font(theme::mono(theme::CODE)).color(colour)).clicked() {
                    picked = i;
                    ui.data_mut(|d| d.insert_temp(picked_id, i));
                }
            }
        }
        let dir = c.pages.get(picked).map(|p| p.dir.as_str()).unwrap_or("");
        let shot = format!("screenshot-{}.png", app.settings.build.widths().first().copied().unwrap_or(1440));
        let (orig, built) = (ws.capture_dir().join(dir).join(&shot), ws.checks_dir().join(format!("round-{}", c.round)).join(dir).join(&shot));
        // Both pictures, read on a worker; nothing when either isn't there.
        let shots = c.similarity.map(|_| [("Original", app.thumb(ctx, &orig)), ("Your version", app.thumb(ctx, &built))]);
        reading = shots.as_ref().is_some_and(|s| s.iter().any(|(_, t)| matches!(t, Thumb::Loading)));
        if let Some(shots) = shots.filter(|s| !s.iter().any(|(_, t)| matches!(t, Thumb::Missing))) {
            ui.add_space(theme::space::SM);
            let w = (ui.available_width() - 12.0) / 2.0;
            ui.horizontal(|ui| {
                for (label, thumb) in shots {
                    ui.vertical(|ui| {
                        ui.set_width(w);
                        widgets::caption(ui, label);
                        match thumb {
                            Thumb::Ready(tex) => {
                                let size = tex.size_vec2();
                                let h = (w * size.y / size.x.max(1.0)).min(320.0);
                                let uv = egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, (h / (w * size.y / size.x.max(1.0))).min(1.0)));
                                ui.add(egui::Image::new(&tex).uv(uv).fit_to_exact_size(Vec2::new(w, h)).corner_radius(t.r()));
                            }
                            Thumb::Loading | Thumb::Missing => {
                                ui.allocate_exact_size(Vec2::new(w, 120.0), egui::Sense::hover());
                            }
                        }
                    });
                }
            });
        }
    });
    reading
}

/// Notes waiting for the builder's next step: each can be taken back, or all sent now.
fn waiting_notes(app: &mut CraftApp, ui: &mut Ui, waiting: &[Note], t: &Tokens) {
    let mut take_back = None;
    for (i, note) in waiting.iter().enumerate() {
        ui.push_id(("waiting-note", note.id), |ui| {
            chat::user_bubble(ui, &note.shown, false);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icons::button(ui, Meaning::TakeBack.icon(), theme::ControlSize::Small, false, "Take back: puts it in the box again").clicked() {
                    take_back = Some(note.id);
                }
                // Said once, under the last note.
                if i + 1 == waiting.len() {
                    if widgets::link_sized(ui, "Send now", theme::SMALL).tip(tr("Stops the current step and sends your notes straight away.")).clicked() {
                        app.pause();
                    }
                    let line = if waiting.len() == 1 {
                        tr("Waiting: the builder reads it at its next step. Up arrow to edit.")
                    } else {
                        tr("Waiting: the builder reads these at its next step. Up arrow to edit the last.")
                    };
                    ui.label(RichText::new(line).color(t.text_dim).size(theme::SMALL));
                }
            });
        });
        ui.add_space(theme::space::XS);
    }
    if let Some(id) = take_back {
        app.unsend(id);
    }
}

/// The heights the composer has to fit in: the pane's, and the most its draft and its pinned
/// plan's steps may take.
struct Room {
    pane: f32,
    text: f32,
    plan: f32,
    /// Something needs the person: the plan is a line in that region instead.
    plan_in_region: bool,
    /// What needs the person takes the height the prompt box usually has: one row of text and
    /// slim padding.
    tight: bool,
}

/// Where [`least_composer`] is kept, for the prompt box as it usually is and at its tightest.
fn least_composer_key(tight: bool) -> egui::Id {
    egui::Id::unique(("project-composer-least", tight))
}

/// The height the composer needs at the least beside a waiting request: with as many rows of text
/// as an empty prompt box, and no plan over it (the region has it). Measured as it was last drawn;
/// before it was drawn `tight`, a row and the padding less than usual.
fn least_composer(ctx: &egui::Context, tight: bool) -> f32 {
    let kept = |tight| ctx.data(|d| d.get_temp::<f32>(least_composer_key(tight)));
    let usual = kept(false).unwrap_or(110.0);
    if tight { kept(true).unwrap_or(usual - theme::leading(theme::BODY) - theme::space::XL) } else { usual }
}

/// The conversation's column in a page `width` wide between its margins (`right` the one by the
/// side panel): how wide it is, and how far in it starts. The feed and the prompt box scroll, and
/// a scroll area keeps `SCROLL_ROOM` beside its content for its bar: a column as wide as the page
/// puts the bar in the page's right margin. Beside the side panel the margin holds it clear of
/// where the panel's tab takes clicks; with the panel folded, its tab reaches further into the
/// margin and the bar ran under it (the smallest window), so the column leaves what the margin
/// can't. In a wide page it is centred.
fn column(app: &CraftApp, width: f32, right: i8) -> (f32, f32) {
    let bar_room = (theme::SCROLL_ROOM - (f32::from(right) - crate::panes::side_tab_reach(app))).max(0.0);
    let max_w = (width - bar_room).clamp(0.0, 720.0);
    (max_w, ((width - max_w) / 2.0).min(width - bar_room - max_w).max(0.0))
}

fn composer(app: &mut CraftApp, ui: &mut Ui, width: f32, t: &Tokens, last_waiting: Option<&Note>, room: &Room) -> f32 {
    let start = ui.cursor().min.y;
    let running = app.running();
    app.known.update(&app.state.feed);
    if let Some(steps) = app.known.plan(&app.state.feed).filter(|p| !room.plan_in_region && (running || p.iter().any(|s| s.status != PlanStatus::Done))) {
        let began = app.open_run().filter(|_| running).map(RebuildRun::started);
        let mut fold = false;
        let shown_id = egui::Id::unique(PLAN_SHOWN);
        let mut height = app.state.plan_height;
        ui.allocate_ui(Vec2::new(width, 0.0), |ui| {
            let shown = ui.data(|d| d.get_temp::<f32>(shown_id)).unwrap_or(PLAN_HEIGHT);
            plan_divider(ui, t, &mut height, shown);
            fold = checklist(ui, steps, t, began, !running, height.unwrap_or(PLAN_HEIGHT).min(room.plan), shown_id);
        });
        app.state.plan_height = height;
        if fold {
            app.fold_plan();
        }
        ui.add_space(theme::space::SM);
    }
    let under_plan = ui.cursor().min.y;
    if let Some(n) = app.queue_position() {
        let line = if n == 1 {
            tr("Waiting for another build to finish: this one starts next.")
        } else {
            trf("Waiting for other builds to finish: {n} in line.", &[("n", &n.to_string())])
        };
        ui.allocate_ui(Vec2::new(width, 0.0), |ui| Notice::info(&line).show(ui));
        ui.add_space(theme::space::XS);
    }
    // Ghidra's analysis goes on after Pause, so nothing is lost: this is the way to stop it (#948).
    if let Some(root) = app.workspace.as_ref().map(|w| w.root.clone()).filter(|r| craft_anything_engine::tools::deep::analysing_for(r)) {
        let words = tr("Ghidra is analysing the original. Pausing doesn't stop it, so nothing is lost.");
        let tip = tr(
            "Ghidra stays off for this project until your next request, which starts it again from the beginning. Until then, decompiling uses the built-in engine.",
        );
        let shown =
            ui.allocate_ui(Vec2::new(width, 0.0), |ui| Notice::info(&words).action(Some(Meaning::Stop.icon()), "Stop the analysis").tip(&tip).show(ui)).inner;
        if shown.action {
            app.act("engines_analysis_stop", serde_json::json!({"project": root}), tr("Stop the analysis"));
        }
        ui.add_space(theme::space::XS);
    }
    // Pause was pressed and the build hasn't stopped yet: the button says so until it does.
    let open_root = app.workspace.as_ref().map(|w| w.root.clone());
    if !running && let Some(root) = &open_root {
        app.pausing.remove(root);
    }
    let pausing = running && open_root.is_some_and(|r| app.pausing.contains(&r));
    let rows = if room.tight { 1 } else { 2 };
    let hint = if room.tight {
        // One line has no room for an example.
        if app.state.just_ask { tr("Ask about the build") } else { tr("Ask for a change") }
    } else if app.state.just_ask {
        cannot_answer(app).unwrap_or_else(|| tr("Ask about the build, e.g. \"where are the latest files?\" Nothing changes and no build starts."))
    } else if running {
        tr("Add more info. The builder reads it at its next step.")
    } else {
        tr(app
            .workspace
            .as_ref()
            .map(|ws| outcome_words(&app.kinds, ws).change_hint)
            .unwrap_or("Ask for a change, e.g. \"make the header blue\" or \"add a contact form\""))
    };
    ui.allocate_ui(Vec2::new(width, 0.0), |ui| {
        if ui.data_mut(|d| d.remove_temp::<bool>(egui::Id::unique(FOCUS_PROMPT))).unwrap_or(false) {
            // The same id the prompt box gives its editor, made in the same place.
            let editor = ui.make_persistent_id(("prompt-box", "Ask for a change"));
            ui.memory_mut(|m| m.request_focus(editor));
        }
        let previews = app.previews(ui.ctx(), &app.state.project_attachments.clone());
        let history = || {
            let asked = app.workspace.as_ref().and_then(|w| app.asked.get(&w.root)).map_or(&[][..], Vec::as_slice);
            crate::just_ask::prompts(&app.state.feed, asked)
        };
        // Looked up here so the check of shown strings (`cargo xtask i18n-coverage`) sees it;
        // the paperclip button looks it up again, which leaves a translated tooltip as it is.
        let attach_tip = tr("Attach pictures or videos (or drop them here; paste pictures)");
        let typed_before = app.state.project_input.clone();
        // While a build runs, what is typed can also wait for after it (`crate::follow_ups`).
        let queue = running.then(|| crate::follow_ups::cannot_queue(app));
        // The approvals menu and the two switches sit in the box's bottom row; what they pick is
        // applied below, once the box has let go of what is typed.
        let mut options = app.workspace.as_ref().map(|ws| crate::prompt_options::ProjectOptions {
            approvals: ws.manifest.approvals.clone(),
            auto_mode: app.settings.auto_mode,
            just_ask: app.state.just_ask,
            questions: app.settings.questions_in(Some(&ws.manifest)),
            picked: crate::prompt_options::Picked::default(),
        });
        let out = prompt_box::show_with(
            ui,
            &mut app.state.project_input,
            &app.state.project_attachments,
            prompt_box::PromptBox {
                name: "Ask for a change",
                hint,
                min_rows: rows,
                viewport_height: if room.tight { prompt_box::ViewportHeight::Tight } else { prompt_box::ViewportHeight::Pane(room.pane) },
                text_height_limit: Some(room.text),
                attach: Some(&attach_tip),
                previews: &previews,
                // The one way to pause (Continue picks up where it stopped).
                stop_button: running.then_some("Pause"),
                stopping: pausing,
                send: true,
                queue,
                recall: last_waiting.is_some(),
                history: Some(&history),
                font_size: theme::BODY,
            },
            options.as_mut().map(|o| o as &mut dyn prompt_box::RowExtras),
        );
        if let (Some(picked), Some(root)) = (options.map(|o| o.picked), app.workspace.as_ref().map(|w| w.root.clone())) {
            if let Some((kind, choice)) = picked.approval {
                app.set_approval(&root, kind, choice);
            }
            if let Some(just_ask) = picked.just_ask {
                app.state.just_ask = just_ask;
            }
            if let Some(mode) = picked.questions {
                app.set_questions(&root, mode);
            }
        }
        // Typing in the box, or sending anything, puts the suggested next requests away until a
        // newer round (`crate::try_next`).
        let sent_something = out.send && (!typed_before.trim().is_empty() || !app.state.project_attachments.is_empty());
        if (sent_something || app.state.project_input != typed_before)
            && let Some(root) = app.workspace.as_ref().map(|w| w.root.clone())
        {
            crate::try_next::put_away(app, &root);
        }
        // How far down the composer the prompt box ends: the part that is never squeezed.
        let bottom = ui.min_rect().bottom() - start;
        let least = ui.min_rect().bottom() - under_plan - out.text_height + out.text_height.min(out.least_text_height);
        let least_id = least_composer_key(room.tight);
        let before = ui.data(|d| d.get_temp::<f32>(least_id));
        ui.data_mut(|d| {
            d.insert_temp(egui::Id::unique(PROMPT_BOX_BOTTOM), bottom);
            d.insert_temp(least_id, least);
            // Something over the box's text went (a picture, a notice): how tall it usually is was
            // measured with it, and would keep the page tight for nothing.
            if room.tight && before.is_some_and(|b| least < b - 0.5) {
                d.remove::<f32>(least_composer_key(false));
            }
        });
        if before.is_none_or(|b| (b - least).abs() > 0.5) {
            ui.ctx().request_discard("the least the prompt box needs changed");
        }
        // Like the x on a note: the last one waiting comes back into the box to be edited.
        if out.recall
            && let Some(note) = last_waiting
        {
            app.unsend(note.id);
        }
        if let Some(i) = out.remove {
            app.state.project_attachments.remove(i);
        }
        // A past prompt brought back with Up (or the draft with Down) holds its own pictures.
        if let Some(pictures) = out.restore {
            app.state.project_attachments = pictures;
        }
        if out.attach {
            app.pick(crate::Pick::Attach);
        }
        if out.paste {
            app.paste_pictures(true);
        }
        if out.stop {
            app.pause();
        }
        // The box empties and keeps the keyboard, for the next thing to type.
        if out.queue {
            app.queue_follow_up();
            ui.data_mut(|d| d.insert_temp(egui::Id::unique(FOCUS_PROMPT), true));
            ui.ctx().request_repaint();
        }
        if out.send {
            // /approvals changes a choice and sends nothing.
            match crate::approvals::command_in(&app.state.project_input) {
                Some(Ok((kind, choice))) => {
                    app.state.project_input.clear();
                    if let Some(root) = app.workspace.as_ref().map(|w| w.root.clone()) {
                        app.set_approval(&root, kind, choice);
                    }
                }
                Some(Err(why)) => app.toast(why, true),
                None => send_or_ask(app),
            }
        }
        out.text_height
    })
    .inner
}

/// Send what's in the prompt box: a question (the switch, or /btw) is answered without building.
fn send_or_ask(app: &mut CraftApp) {
    match crate::just_ask::question_in(&app.state.project_input, app.state.just_ask) {
        Ok(Some(q)) => {
            // It stays in the box: the project's builder can't answer it (#1695).
            if let Some(why) = cannot_answer(app) {
                return app.toast(why, true);
            }
            app.state.project_input.clear();
            app.ask_about_build(q);
        }
        Ok(None) => app.send_message(),
        // It stays in the box to be fixed.
        Err(why) => app.toast(why, true),
    }
}

/// The open project's builder, when it's an agent that can't be held to reading.
fn builder_refuses(app: &CraftApp) -> Option<&craft_anything_ai::BackendConfig> {
    rebuild::question::cannot_answer(&app.backends, app.workspace.as_ref()?.manifest.builder.as_deref(), app.builder.as_deref())
}

/// The AI picked for chat, when it answers questions about the open project because the builder
/// can't (#3102). One whose key isn't saved can't.
pub(crate) fn chat_ai_answers(app: &CraftApp) -> Option<String> {
    builder_refuses(app)?;
    let chat = app.state.backend.as_deref()?;
    app.backends.iter().find(|b| b.enabled && b.name == chat && !app.missing_key.contains(&b.name) && rebuild::question::answers(b)).map(|b| b.name.clone())
}

/// Why a question about the open project won't be answered: its builder is an agent that can't be
/// held to reading, and nor can the AI picked for chat. Said before it's sent, not after (#1695).
fn cannot_answer(app: &CraftApp) -> Option<String> {
    let b = builder_refuses(app)?;
    if chat_ai_answers(app).is_some() {
        return None;
    }
    Some(trf(
        "{name} can't be kept to only reading, so it isn't asked questions. Ask with Claude Code, or with an AI that has an API key.",
        &[("name", &b.name)],
    ))
}

/// A picture being pasted into a project's prompt box: its job, and whether Send was pressed
/// meanwhile (the message then goes once the picture is in, with it).
pub struct PendingPaste {
    pub job: u64,
    pub root: PathBuf,
    pub send: bool,
    /// The pasted picture was actually attached (false when it was refused, e.g. over 20 MB).
    pub attached: bool,
}

/// Where pictures that passed the worker check go.
pub enum PictureTarget {
    /// `Some(root)`: only attach while that project is still open.
    Attach(Option<PathBuf>),
    Make,
    Project(PathBuf),
}

/// The first picture over 20 MB (or, with `videos`, video over 100 MB), by display name. Reads
/// file sizes, so run it on a worker.
fn oversized_name(files: &[PathBuf], videos: bool) -> Option<String> {
    use craft_anything_engine::workspace::{attachment_too_large, picture_too_large};
    files
        .iter()
        .find(|f| if videos { attachment_too_large(f) } else { picture_too_large(f) })
        .map(|f| f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| f.display().to_string()))
}

/// What was typed for a note while its project's builder worked.
pub struct Draft {
    pub root: PathBuf,
    pub text: String,
    pub attachments: Vec<PathBuf>,
}

impl CraftApp {
    /// Pictures and videos for the next message on the open project (once each). The size check
    /// runs on a worker.
    pub fn attach(&mut self, files: Vec<PathBuf>) {
        if !files.is_empty() {
            let root = self.workspace.as_ref().map(|w| w.root.clone());
            self.check_pictures(files, PictureTarget::Attach(root));
        }
    }

    /// Put saved attachments back without checking their size again; sending checks it.
    fn restore_attachments(&mut self, files: Vec<PathBuf>) {
        for f in files {
            if !self.state.project_attachments.contains(&f) {
                self.state.project_attachments.push(f);
            }
        }
    }

    /// Pictures pasted with Ctrl+V: attached to the project's next message (`attach`), else added
    /// as pictures of the original on Make. The clipboard is read on a worker; one with no
    /// picture says so.
    pub fn paste_pictures(&mut self, attach: bool) {
        // Tests never read the person's clipboard.
        if self.headless {
            return;
        }
        // One at a time: a second paste would take the first one's place as the paste a message
        // waits for, and the first picture would turn up in the next message.
        if self.pasting().is_some() {
            return;
        }
        // Where it goes is decided now: another project may be open by the time it's read.
        let project = if attach {
            match &self.workspace {
                Some(ws) => Some(ws.root.clone()),
                None => return,
            }
        } else {
            None
        };
        // Pastes still attached somewhere are kept when old ones are cleared out.
        let mut keep: Vec<PathBuf> = self.state.project_attachments.iter().chain(&self.state.make.pictures).cloned().collect();
        keep.extend(self.state.unsent.values().flat_map(|(_, files)| files.iter().cloned()));
        keep.extend(self.drafts.values().flat_map(|d| d.attachments.iter().cloned()));
        #[cfg(not(target_arch = "wasm32"))]
        {
            let root = project.clone();
            let job = self.jobs.spawn(tr("Paste pictures"), false, move |_| {
                let files = crate::paste::read_pictures(&craft_anything_engine::workspace::pasted_dir(), &keep)?;
                if files.is_empty() {
                    return Err(tr("There's no picture on the clipboard to paste."));
                }
                let refused = oversized_name(&files, false);
                Ok(Done::Pasted { project, files, refused })
            });
            // A message sent before the picture is in waits for it (`send_message`).
            if let Some(root) = root {
                self.pending_paste = Some(PendingPaste { job, root, send: false, attached: false });
            }
        }
    }

    /// The paste into a project's prompt box that is still being read, if one is.
    pub(crate) fn pasting(&self) -> Option<&PendingPaste> {
        self.pending_paste.as_ref().filter(|p| self.jobs.running().any(|j| j.id == p.job))
    }

    /// A job finished: when it was the paste a message is waiting for and the picture was attached,
    /// the message goes now, with it. If the paste failed or its picture was refused, what was
    /// typed stays in the box to send again.
    pub(crate) fn paste_done(&mut self, job: u64, ok: bool) {
        let Some(p) = self.pending_paste.take_if(|p| p.job == job) else { return };
        if p.send && ok && p.attached && self.state.screen == Screen::Project && self.workspace.as_ref().is_some_and(|w| w.root == p.root) {
            self.send_message();
        }
    }

    /// Pasted pictures were read: attached to the project they were pasted in while its screen is
    /// still showing, or added to Make's pictures while Make is still showing.
    pub(crate) fn pasted(&mut self, project: Option<PathBuf>, files: Vec<PathBuf>, refused: Option<String>) {
        let showing = |root: &PathBuf| self.state.screen == Screen::Project && self.workspace.as_ref().is_some_and(|w| &w.root == root);
        match project {
            Some(root) if showing(&root) => {
                let attached = match refused {
                    Some(name) => {
                        self.show_picture_refused(&name);
                        false
                    }
                    None => {
                        self.attach_checked(files);
                        true
                    }
                };
                if let Some(p) = self.pending_paste.as_mut() {
                    p.attached = attached;
                }
            }
            None if self.state.screen == Screen::Home => match refused {
                Some(name) => self.show_picture_refused(&name),
                None => self.add_pictures_checked(files),
            },
            _ => self.toast(tr("The pasted picture wasn't attached: another screen was opened meanwhile."), true),
        }
    }

    /// Send what's in the project's prompt box: a follow-up, or a note while it's working.
    pub fn send_message(&mut self) {
        let Some(ws) = self.workspace.clone() else { return };
        let text = self.state.project_input.trim().to_string();
        if text.is_empty() {
            return;
        }
        // Before anything is taken from the box: a project waiting its turn keeps what was typed.
        if self.queue_position().is_some() {
            return self.toast(tr("This project is waiting its turn. Send your message once it starts."), true);
        }
        // Attached pictures are still being checked: send this project's text once they finish.
        if self.pending_attach_checks.get(&ws.root).is_some_and(|left| *left > 0) {
            self.send_after_checks.insert(ws.root.clone());
            return;
        }
        // A picture still being pasted goes with the message: it's sent once the picture is in.
        if self.pasting().is_some_and(|p| p.root == ws.root) {
            if let Some(p) = self.pending_paste.as_mut() {
                p.send = true;
            }
            return;
        }
        self.state.project_input.clear();
        let attachments = std::mem::take(&mut self.state.project_attachments);
        if attachments.is_empty() {
            return self.deliver(ws.root, text, attachments, Ok(Vec::new()));
        }
        // Pictures are copied into the project on a worker, then the message goes.
        self.jobs.spawn(tr("Attach pictures"), false, move |_| {
            let files = ws.add_attachments(&attachments).map_err(|e| e.message);
            Ok(Done::Attached { root: ws.root, text, attachments, files })
        });
    }

    /// Send a message once its pictures are in the project (`files`: their copies there); if they
    /// couldn't be copied, it goes back in the box.
    pub(crate) fn deliver(&mut self, root: PathBuf, text: String, attachments: Vec<PathBuf>, files: Result<Vec<PathBuf>, String>) {
        let Some(ws) = self.workspace.clone().filter(|w| w.root == root) else {
            return self.toast(tr("Your message wasn't sent: another project was opened while its pictures were copied."), true);
        };
        let files = match files {
            Ok(f) => f,
            Err(e) => {
                self.state.project_input = text;
                self.state.project_attachments = attachments;
                return self.toast(format!("{} {}", tr("Couldn't attach the pictures:"), e), true);
            }
        };
        let message = craft_anything_engine::workspace::with_attachments(&text, &files, &ws.root);
        let shown = [text.clone(), prompt_box::attached_line(&files)].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
        match self.open_run() {
            Some(run) if run.is_running() => {
                // It joins the feed when the builder reads it; until then it can be taken back.
                let id = run.add_note(message, shown, files.clone());
                self.drafts.insert(id, Draft { root: ws.root.clone(), text, attachments });
            }
            _ => {
                self.state.feed.push(FeedItem::User(UserItem::new(shown.clone(), files.clone())));
                self.resume(Some(message), Some(shown), files);
            }
        }
    }

    /// Take back a note the builder hasn't read yet: what was typed (and its pictures) goes back
    /// in the prompt box, before anything typed since.
    pub fn unsend(&mut self, id: u64) {
        let Some(note) = self.open_run().and_then(|r| r.unsend(id)) else { return };
        let (text, attachments) = self.drafts.remove(&id).map_or((note.shown, Vec::new()), |d| (d.text, d.attachments));
        let input = &mut self.state.project_input;
        *input = if input.trim().is_empty() { text } else { format!("{text}\n{input}") };
        // These were saved with the note, so put them back as they were. Size is checked again
        // only when the message is sent.
        self.restore_attachments(attachments);
    }

    /// Start another run on the open project: with a message (already shown in the app's feed;
    /// `shown` puts it in the saved one, with `pictures`), or none to try again.
    fn resume(&mut self, message: Option<String>, shown: Option<String>, pictures: Vec<PathBuf>) {
        let Some(ws) = self.workspace.clone() else { return };
        let ws = Workspace::open(&ws.root).unwrap_or(ws);
        let Some(backend) = self.builder_backend(ws.manifest.builder.as_deref()) else { return self.need_builder(false) };
        let opts = self.run_options(Some(backend), message, shown, pictures);
        self.start_run_with(ws, opts);
    }

    /// Start the open project's next run with the notes its builder didn't get to (already in the
    /// feed). It starts by itself, so it opens no dialog and leaves the screen as it is.
    fn resume_with_notes(&mut self, message: String, shown: String, pictures: Vec<PathBuf>, carried_notes: Vec<rebuild::notes::Carried>) {
        let Some(ws) = self.workspace.clone() else { return };
        let ws = Workspace::open(&ws.root).unwrap_or(ws);
        let Some(backend) = self.builder_backend(ws.manifest.builder.as_deref()) else { return self.toast(no_builder(), true) };
        let opts = RunOptions { carried_notes, ..self.run_options(Some(backend), Some(message), Some(shown), pictures) };
        if let Err(e) = self.begin_run(ws, opts) {
            self.toast(e.for_people(), true);
            self.show_start_refused(e);
        }
    }
}

/// Why a start nobody pressed didn't happen, where one they pressed opens "Set up a builder".
pub(crate) fn no_builder() -> String {
    tr("It couldn't start: no builder is set up on this computer. Set one up in Settings.")
}

#[cfg(test)]
mod tests {
    use super::*;
    use craft_anything_ai::AgentEvent;

    #[test]
    fn the_command_limit_note_says_it_reaches_commands_run_through_our_tools() {
        let agent = |id: &str| craft_anything_ai::BackendConfig {
            name: "Fixture builder".to_owned(),
            kind: craft_anything_ai::BackendKind::AgentCli,
            model: id.to_owned(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        };
        assert!(command_limit_note(&agent("claude-code")).is_none(), "a builder we hold to the limit has no note");
        let with_tools = command_limit_note(&agent("codex")).expect("Codex's own shell isn't limited by us");
        let without = command_limit_note(&agent("gemini-cli")).expect("nor is Gemini CLI's");
        assert!(with_tools.contains("through Craft Anything"), "Codex's build_command_run commands keep the limit (#2973): {with_tools}");
        assert!(!without.contains("through Craft Anything"), "a builder without our tools has no such commands: {without}");
    }

    fn settle_conversation(app: &mut CraftApp) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while (app.conversation_jobs.reading.is_some() || !app.conversation_jobs.answers.is_empty()) && std::time::Instant::now() < deadline {
            app.take_finished_jobs();
            app.poll_run();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.conversation_jobs.reading.is_none(), "the conversation read finished");
        assert!(app.conversation_jobs.answers.is_empty(), "the answer write finished");
    }

    fn wait_for_job(app: &mut CraftApp, job: u64) -> crate::jobs::Finished<Done> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        loop {
            let mut answer = None;
            for done in app.jobs.poll() {
                if done.job == job {
                    answer = Some(done);
                } else {
                    app.handle_done(done);
                }
            }
            if let Some(done) = answer {
                return done;
            }
            assert!(std::time::Instant::now() < deadline, "the selected worker finished");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn app_with_runs(runs: &rebuild::StandIns) -> CraftApp {
        use craft_anything_ai::{AiConfig, BackendConfig, BackendEntry, BackendKind};
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let backend =
            BackendConfig { name: "Agent".into(), kind: BackendKind::AgentCli, model: "claude-code".into(), base_url: None, ssh_host: None, enabled: true };
        let mut cfg = AiConfig::default();
        cfg.upsert(BackendEntry { config: backend.clone(), options: Default::default() });
        app.hub.save_config(&cfg).unwrap();
        app.backends = vec![backend];
        app.settings.build.parallel = 1;
        app.runs = rebuild::RunSet::new(1).with_starter(runs.starter());
        app
    }

    /// Let workers finish and the runs report, without waiting on a deadline.
    fn settle(app: &mut CraftApp) {
        for _ in 0..50 {
            app.take_finished_jobs();
            app.poll_run();
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A project in `dir` whose build ended ready, with `queued` lined up after it.
    fn ready_with_queued(dir: &Path, name: &str, queued: &[&str]) -> Workspace {
        let mut ws = Workspace::create(dir, name, "A notes app", TargetRef::None).unwrap();
        ws.set_status(Status::Ready, "Ready.").unwrap();
        for text in queued {
            craft_anything_engine::workspace::follow_ups::add(&ws.root, text).unwrap();
        }
        ws
    }

    /// Damages `ws`'s list, so no change to it can be saved.
    fn damage_queue(ws: &Workspace) {
        std::fs::create_dir_all(ws.inbox_dir()).unwrap();
        std::fs::write(ws.root.join(craft_anything_engine::workspace::follow_ups::FOLLOW_UPS_FILE), "{").unwrap();
    }

    /// A queued request that starts by itself never moves the person off what they are doing: the
    /// screen stays, and with nothing to build with no dialog opens. One that didn't start is held
    /// on the list and leaves no message in the feed, however often it is tried.
    #[test]
    fn a_queued_request_starting_by_itself_leaves_the_screen_and_a_refused_one_no_message() {
        use craft_anything_engine::workspace::follow_ups;
        const NEXT: &str = "Add a dark theme";
        let d = tempfile::tempdir().unwrap();
        let ws = ready_with_queued(d.path(), "Alpha", &[NEXT]);
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.open_workspace(ws.clone());
        settle_conversation(&mut app);
        let sent = |app: &CraftApp| app.state.feed.iter().filter(|f| matches!(f, FeedItem::User(u) if u.text() == NEXT)).count();
        app.state.screen = Screen::Home;
        let builders = std::mem::take(&mut app.backends);
        app.after_build(&ws.root, true, false);
        settle(&mut app);
        assert!(app.state.screen == Screen::Home && app.state.modal.is_none(), "nothing opens over what they do");
        assert_eq!(crate::follow_ups::held(&app, &ws.root), Some(crate::follow_ups::Held::StartFailed));
        assert_eq!(follow_ups::list(&ws.root).unwrap().len(), 1, "it waits");
        let id = follow_ups::list(&ws.root).unwrap()[0].id;
        app.send_follow_up_now(id);
        settle(&mut app);
        assert!(app.state.modal.is_some(), "pressed, it says what is missing");
        assert_eq!((runs.started().len(), sent(&app)), (0, 0), "no message for a request that didn't start");
        app.state.modal = None;
        app.backends = builders;
        // A builder that is set up but doesn't start, each time the build ends.
        app.runs = rebuild::RunSet::new(1).with_starter(rebuild::StandIns::new().failing("Alpha").starter());
        for _ in 0..2 {
            app.after_build(&ws.root, true, false);
            settle(&mut app);
            assert_eq!((sent(&app), follow_ups::list(&ws.root).unwrap().len()), (0, 1), "refused by the start itself, it only waits");
            assert!(app.state.modal.is_none() && app.state.screen == Screen::Home);
        }
        app.runs = rebuild::RunSet::new(1).with_starter(runs.starter());
        app.after_build(&ws.root, true, false);
        settle(&mut app);
        assert_eq!((runs.started().len(), sent(&app)), (1, 1), "it starts, and is in the feed");
        assert!(app.state.screen == Screen::Home, "and the screen stays");
    }

    /// Words that couldn't be queued go back to the prompt box of the project they were typed in,
    /// also when another is open by then; words whose Edit failed leave that box, since they are
    /// still queued.
    #[test]
    fn a_failed_queue_change_keeps_the_words_with_their_own_project() {
        const NEXT: &str = "Add a dark theme";
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (ready_with_queued(d.path(), "Alpha", &[]), ready_with_queued(d.path(), "Beta", &[]));
        let mut app = app_with_runs(&rebuild::StandIns::new());
        let waiting = |app: &CraftApp| app.state.unsent.get(&a.root).map(|(text, _)| text.clone()).unwrap_or_default();
        app.open_workspace(a.clone());
        settle_conversation(&mut app);
        app.resume(Some("Make notes".into()), Some("Make notes".into()), Vec::new());
        damage_queue(&a);
        app.state.project_input = NEXT.into();
        app.queue_follow_up();
        app.open_workspace(b.clone());
        settle(&mut app);
        assert_eq!(waiting(&app), NEXT, "kept for its project");
        assert!(app.state.project_input.is_empty(), "not in the open one's box");
        app.runs.stop_all();

        std::fs::remove_file(a.root.join(craft_anything_engine::workspace::follow_ups::FOLLOW_UPS_FILE)).unwrap();
        let queued = craft_anything_engine::workspace::follow_ups::add(&a.root, NEXT).unwrap();
        app.open_workspace(a.clone());
        app.state.project_input.clear();
        crate::follow_ups::read(&mut app, &a.root).unwrap();
        damage_queue(&a);
        app.edit_follow_up(queued.id);
        app.open_workspace(b);
        assert_eq!(waiting(&app), NEXT);
        settle(&mut app);
        assert_eq!(waiting(&app), "", "still queued, so not in the box as well");
    }

    /// Stars another program changed show when the project is opened again, and one failed read
    /// doesn't stop starring until the app restarts.
    #[test]
    fn stars_are_read_again_on_opening_and_after_a_failed_read() {
        use craft_anything_engine::feed;
        use craft_anything_engine::workspace::stars;
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (ready_with_queued(d.path(), "Alpha", &[]), ready_with_queued(d.path(), "Beta", &[]));
        let mut saved = feed::load_for_write(&a);
        saved.push(FeedItem::User(UserItem::Text("Make it blue".into())));
        feed::save(&a.root, &mut saved).unwrap();
        let id = saved.id(saved.len() - 1).unwrap();
        let mut app = app_with_runs(&rebuild::StandIns::new());
        app.open_workspace(a.clone());
        settle_conversation(&mut app);
        assert!(crate::stars::of(&mut app, &a.root).is_empty());
        stars::add(&a, id.number().unwrap()).unwrap();
        app.open_workspace(b);
        app.open_workspace(a.clone());
        assert_eq!(crate::stars::of(&mut app, &a.root).len(), 1, "read again on opening");

        let file = a.root.join(stars::STARS_FILE);
        let whole = std::fs::read(&file).unwrap();
        std::fs::write(&file, "{").unwrap();
        app.stars.forget(&a.root);
        assert!(crate::stars::unreadable(&mut app, &a.root).is_some());
        std::fs::write(&file, whole).unwrap();
        app.set_star(&id, false);
        settle(&mut app);
        assert!(stars::read(&a.root).unwrap().is_empty(), "tried again, not refused");
    }

    /// What the builder starred and saved as a selection while its project was open is known once
    /// its build ends.
    #[test]
    fn stars_and_selections_are_read_again_when_the_build_ends() {
        use craft_anything_engine::workspace::{selections, stars};
        let (_d, ws, n) = crate::message_window::tests::project();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.open_workspace(ws.clone());
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        settle_conversation(&mut app);
        assert!(crate::stars::of(&mut app, &ws.root).is_empty() && crate::selections::of(&mut app, &ws.root).unwrap().is_empty());
        stars::add(&ws, n[0]).unwrap();
        selections::save(&ws, "The builder's", &n, craft_anything_engine::workspace::follow_ups::AddedBy::Agent).unwrap();
        runs.finish(&ws.root);
        app.poll_run();
        assert_eq!((crate::stars::of(&mut app, &ws.root).len(), crate::selections::of(&mut app, &ws.root).unwrap().len()), (1, 1));
        app.runs.stop_all();
    }

    /// A question saved in the project holds its queue also while its conversation is still being
    /// read, when the feed can't show it yet.
    #[test]
    fn a_question_on_disk_holds_the_queue_before_the_conversation_is_read() {
        let d = tempfile::tempdir().unwrap();
        let ws = ready_with_queued(d.path(), "Alpha", &["Add a dark theme"]);
        let mut app = app_with_runs(&rebuild::StandIns::new());
        app.open_workspace(ws.clone());
        settle_conversation(&mut app);
        let question = craft_anything_engine::inbox::Request {
            id: "q1".into(),
            kind: craft_anything_engine::inbox::RequestKind::Question,
            title: "Which colour should the header be?".into(),
            detail: String::new(),
            choices: vec!["Blue".into()],
            allow_text: false,
            action: None,
            created_ms: 0,
        };
        std::fs::write(ws.inbox_dir().join("q1.request.json"), serde_json::to_vec(&question).unwrap()).unwrap();
        assert!(!app.after_build(&ws.root, true, false));
        assert_eq!(
            crate::follow_ups::held(&app, &ws.root),
            Some(crate::follow_ups::Held::Hold(craft_anything_engine::workspace::follow_ups::Hold::NeedsPerson))
        );
    }

    /// Pausing a run that was only waiting for a free build slot holds the queue as a pause does.
    #[test]
    fn pausing_a_run_that_waits_its_turn_says_the_queue_is_paused() {
        let d = tempfile::tempdir().unwrap();
        let (a, b) = (ready_with_queued(d.path(), "Alpha", &["Add a dark theme"]), ready_with_queued(d.path(), "Beta", &[]));
        let mut app = app_with_runs(&rebuild::StandIns::new());
        for ws in [b, a.clone()] {
            app.open_workspace(ws);
            settle_conversation(&mut app);
            app.resume(Some("Make notes".into()), Some("Make notes".into()), Vec::new());
        }
        assert!(app.queue_position().is_some(), "Alpha waits for Beta");
        app.pause();
        assert_eq!(crate::follow_ups::held(&app, &a.root), Some(crate::follow_ups::Held::Hold(craft_anything_engine::workspace::follow_ups::Hold::Paused)));
        app.runs.stop_all();
    }

    #[test]
    fn asking_for_a_new_conversation_leaves_progress_where_the_build_stopped() {
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
        ws.set_status(Status::Checking, "Checking…").unwrap();
        let mut app = app_with_runs(&rebuild::StandIns::new());
        let note = craft_anything_engine::workspace::FRESH_CONVERSATION_NOTE;
        app.state.feed = vec![FeedItem::Step { step: Step::Check, text: "Checking…".into() }, FeedItem::Step { step: Step::Build, text: note.into() }].into();
        assert_eq!(current_step(&app, &ws), Some((Step::Check, false)));
    }

    /// #3096: a follow-up to a project whose last build was Ready shows the run that is going: its
    /// status, its stage and its plan, not the Ready, all-done stages and "Stopped here" the last
    /// run left.
    #[test]
    fn a_follow_up_to_a_ready_project_shows_the_run_that_is_going() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
        let root = ws.root.clone();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.open_workspace(ws.clone());
        settle_conversation(&mut app);
        // The last build: a plan it left open, then Ready, as a real run saves and says it.
        app.resume(Some("Make notes".into()), Some("Make notes".into()), Vec::new());
        let todos = serde_json::json!({"todos": [
            {"content": "Write the list", "activeForm": "Writing the list", "status": "in_progress"},
            {"content": "Add search", "activeForm": "Adding search", "status": "pending"},
        ]});
        let todo_write = RunEvent::Agent(AgentEvent::ToolStarted { call_id: "p".into(), tool: "TodoWrite".into(), input: todos });
        assert!(runs.send(&root, todo_write));
        Workspace::open(&root).unwrap().set_status(Status::Ready, "Ready.").unwrap();
        assert!(runs.send(&root, RunEvent::Step { step: Step::Done, text: "Ready.".into() }));
        assert!(runs.send(&root, RunEvent::Finished { ok: true, message: "Ready.".into(), paused: false }));
        settle(&mut app);
        let shown = app.workspace.clone().unwrap();
        assert_eq!(shown.manifest.status, Status::Ready);
        assert_eq!(current_step(&app, &shown), Some((Step::Done, false)), "a finished build is Ready");

        // A follow-up: its builder works while the saved status is still the last run's Ready.
        app.resume(Some("Make it blue".into()), Some("Make it blue".into()), Vec::new());
        assert!(app.running());
        let shown = app.workspace.clone().unwrap();
        assert_ne!(current_step(&app, &shown).map(|(s, _)| s), Some(Step::Done), "before its first step, the run isn't Ready");
        Workspace::open(&root).unwrap().set_status(Status::Building, "Getting the builder ready…").unwrap();
        assert!(runs.send(&root, RunEvent::Step { step: Step::Build, text: "Getting the builder ready…".into() }));
        settle(&mut app);
        assert!(app.running(), "the builder is still working");
        let shown = app.workspace.clone().unwrap();
        let t = Tokens::get(&egui::Context::default());
        assert_eq!(make::status_shown(&app, &shown, &t).0, "Building", "the status follows the run, not the last one's Ready");
        assert_eq!(current_step(&app, &shown), Some((Step::Build, true)), "Build is the stage now, and Ready isn't done");
        let listed = app.projects.iter().find(|w| w.root == root).cloned().unwrap();
        assert_eq!(make::status_shown(&app, &listed, &t).0, "Building", "the project list says so too");
        let steps = plan(&mut app).unwrap();
        assert!(steps.iter().any(|s| s.status == PlanStatus::Stopped), "the last run's plan is still the one in the feed");
        assert!(steps.iter().all(|s| plan_status_shown(s.status, true) != PlanStatus::Stopped), "while a run works, no step of the plan says it stopped there");
        assert_eq!(plan_status_shown(PlanStatus::Stopped, false), PlanStatus::Stopped, "between runs it still does (#504)");
        runs.send(&root, RunEvent::Finished { ok: true, message: "Stopped".into(), paused: true });
        app.runs.stop_all();
    }

    /// The build limits keep to the width they are given (once the side panel's, now the Build
    /// limits dialog's): a command time limit taken from Settings is long, and beside its label it
    /// pushed the panel under the feed.
    #[test]
    fn the_side_panels_limits_stay_within_its_width() {
        use egui_kittest::kittest::Queryable;
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let mut initialized = false;
        let mut h = egui_kittest::Harness::builder().with_size(egui::vec2(crate::panes::SIDE.default, 600.0)).build_ui_state(
            move |ui, app: &mut CraftApp| {
                if initialized {
                    // As wide as the panel is inside its margins. Compared with that number: egui
                    // widens a Ui's own limit to whatever overflows it.
                    let width = crate::panes::SIDE.default - theme::pad::ROOMY.sum().x;
                    ui.set_max_width(width);
                    // In its card, as the panel shows it.
                    let t = Tokens::get(ui.ctx());
                    widgets::card(&t).inner_margin(theme::pad::ROW).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        limits_card(app, ui, &ws);
                    });
                    // An action longer than the panel, as some languages make them.
                    widgets::card(&t).inner_margin(theme::pad::TIGHT).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let row = widgets::action_row(ui, "paperclip", "Aggiungi tutte le immagini dell'originale che hai", false);
                        assert!(row.rect.height() > theme::ControlSize::Medium.height(), "the whole label shows, on two lines");
                    });
                    assert!(ui.min_rect().width() <= width + 0.5, "{} wider than {width}", ui.min_rect().width());
                } else {
                    CraftApp::setup_context(ui.ctx());
                    ui.ctx().request_repaint();
                    initialized = true;
                }
            },
            app,
        );
        h.run();
        h.get_by_label("Command time limit");
    }

    /// Two quick choices could be saved in either order, so a limit's control can't be opened
    /// again until its change is saved and shown: the last choice is the one kept.
    #[test]
    fn a_limits_control_waits_for_its_change_to_be_saved() {
        use egui::accesskit::Role;
        use egui_kittest::kittest::{NodeT, Queryable};
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(ws.clone());
        app.set_command_limit(&ws.root, Some(480));
        let job = app.limit_jobs[COMMAND_LIMIT_TOOL];
        let shown = ws.clone();
        let mut initialized = false;
        let mut h = egui_kittest::Harness::builder().build_ui_state(
            move |ui, app: &mut CraftApp| {
                if initialized {
                    limits_card(app, ui, &shown);
                } else {
                    // The app's fonts and theme before the first frame that draws text.
                    CraftApp::setup_context(ui.ctx());
                    ui.ctx().request_repaint();
                    initialized = true;
                }
            },
            app,
        );
        h.run();
        let control = |h: &egui_kittest::Harness<'_, CraftApp>, label: &str| h.get_by_role_and_label(Role::ComboBox, label).accesskit_node().is_disabled();
        assert!(control(&h, "Command time limit"), "held while its change is saved");
        assert!(!control(&h, "Spending limit"), "the other limit isn't");
        let done = wait_for_job(h.state_mut(), job);
        h.state_mut().handle_done(done);
        h.run();
        assert!(!control(&h, "Command time limit"), "free again once saved");
        assert_eq!(h.state().workspace.as_ref().and_then(|w| w.manifest.command_limit_minutes), Some(480), "and the saved value is shown");
    }

    /// A projects refresh that began before a build was called done must not put its older
    /// Stopped snapshot back over the saved Ready status.
    #[test]
    fn a_stale_projects_refresh_does_not_undo_a_build_finish() {
        use craft_anything_engine::{CallOptions, Caller};

        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        ws.set_status(Status::Stopped, "Paused.").unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let params = serde_json::json!({"project": ws.root});
        app.open_workspace(ws.clone());
        let stale_active = Some(Box::new(app.workspace.clone().unwrap()));
        let result = app.engine.call("project_build_finish", params.clone(), CallOptions::new(Caller::Cli)).unwrap().to_json()["result"].clone();
        app.acted(0, "project_build_finish", &params, Ok(result));
        assert_eq!(app.workspace.as_ref().unwrap().manifest.status, Status::Ready);

        let stale_project = ws.clone();
        app.handle_done(crate::jobs::Finished {
            job: 99,
            result: Ok(crate::Done::Projects { projects: vec![stale_project], active: stale_active, read: app.projects_read }),
        });
        assert_eq!(app.workspace.as_ref().unwrap().manifest.status, Status::Ready, "the stale refresh must not undo the finish");
    }

    #[test]
    fn calling_a_build_done_during_loading_displays_the_saved_completion_once() {
        use craft_anything_engine::{CallOptions, Caller};
        for snapshot_after_save in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let mut ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
            ws.set_status(Status::Stopped, "Paused.").unwrap();
            let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
            let params = serde_json::json!({"project": ws.root});
            let finish =
                |app: &CraftApp| app.engine.call("project_build_finish", params.clone(), CallOptions::new(Caller::Cli)).unwrap().to_json()["result"].clone();
            let result = snapshot_after_save.then(|| finish(&app));
            app.open_workspace(ws.clone());
            let job = app.conversation_jobs.reading.as_ref().unwrap().job.unwrap();
            let old_read = wait_for_job(&mut app, job);
            let result = result.unwrap_or_else(|| finish(&app));
            app.acted(0, "project_build_finish", &params, Ok(result));
            app.handle_done(old_read);
            settle_conversation(&mut app);
            let completions = app
                .state
                .feed
                .iter()
                .filter(|item| {
                    matches!(item, FeedItem::Step { step: Step::Done, text }
                if text == craft_anything_engine::tools::project_tools::CALLED_DONE)
                })
                .count();
            assert_eq!(completions, 1, "the same saved completion is neither lost nor appended twice");
            assert_eq!(app.workspace.as_ref().unwrap().manifest.status, Status::Ready);
        }
    }

    #[test]
    fn a_failed_conversation_worker_retries_once_and_retains_known_history() {
        for fail_again in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let ws = Workspace::create(d.path(), "Notes", "Keep this history", TargetRef::None).unwrap();
            let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
            app.open_workspace(ws.clone());
            if fail_again {
                settle_conversation(&mut app);
                app.read_conversation(&ws);
            }
            let first = app.conversation_jobs.reading.as_ref().unwrap().job.unwrap();
            let stale = wait_for_job(&mut app, first);
            app.handle_done(crate::jobs::Finished { job: first, result: Err("Conversation worker failed.".into()) });
            let retry = app.conversation_jobs.reading.as_ref().unwrap().job.unwrap();
            assert_ne!(retry, first, "the failed read gets one new worker");
            app.handle_done(stale);
            if fail_again {
                let stale = wait_for_job(&mut app, retry);
                app.handle_done(crate::jobs::Finished { job: retry, result: Err("Conversation worker failed again.".into()) });
                app.handle_done(stale);
                assert!(app.conversation_jobs.reading.is_none(), "a repeated failure cannot start an endless retry loop");
            } else {
                settle_conversation(&mut app);
            }
            assert_eq!(app.state.feed.iter().filter(|item| matches!(item, FeedItem::User(user) if user.text() == "Keep this history")).count(), 1);
        }
    }

    #[test]
    fn a_replacement_read_keeps_unsaved_rows_until_the_run_adopts_them() {
        for queued in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
            let runs = rebuild::StandIns::new();
            let mut app = app_with_runs(&runs);
            let mut starter = runs.starter();
            let mut first = true;
            app.runs = rebuild::RunSet::new(1).with_starter(Box::new(move |hub, ws, opts| {
                if ws.manifest.name == "Alpha" && first {
                    first = false;
                    return Err(craft_anything_engine::evidence::ToolError::invalid("First start refused."));
                }
                starter(hub, ws, opts)
            }));
            app.created(ws.clone(), "Add search".into(), "Agent".into(), None, true, feed::for_display(&ws));
            let old_job = app.conversation_jobs.reading.as_ref().unwrap().job.unwrap();
            let old_read = wait_for_job(&mut app, old_job);
            // Exercise the locale-refresh route without changing the process-wide catalog
            // while other tests are using it. The original worker completion stays withheld.
            app.conversation_jobs.language = Some("previous test language".into());
            app.poll_run();
            assert_ne!(app.conversation_jobs.reading.as_ref().unwrap().job, Some(old_job));
            app.handle_done(old_read);
            settle_conversation(&mut app);
            let count = |app: &CraftApp, text: &str| app.state.feed.iter().filter(|item| matches!(item, FeedItem::User(user) if user.text() == text)).count();
            assert_eq!(count(&app, "Make Alpha"), 1);
            assert_eq!(count(&app, "Add search"), 1, "a replacement read preserves the unsaved follow-up");
            assert_eq!(
                app.state.feed.iter().filter(|item| matches!(item, FeedItem::Error { message, .. } if message == "First start refused.")).count(),
                1,
                "a replacement read preserves the local start error"
            );

            let other = queued.then(|| Workspace::create(d.path(), "Beta", "Make Beta", TargetRef::None).unwrap());
            if let Some(other) = &other {
                app.runs.start(&app.hub, other.clone(), RunOptions::default()).unwrap();
            }
            app.read_conversation(&ws);
            app.follow_up(Some("Add search".into()));
            settle_conversation(&mut app);
            assert_eq!(count(&app, "Add search"), 1, "an accepted run or queue replaces the unsaved copy");
            if let Some(other) = other {
                runs.finish(&other.root);
                app.poll_run();
                settle_conversation(&mut app);
                assert_eq!(count(&app, "Add search"), 1, "the newly started run adopts the queued copy once");
            }
            app.runs.stop_all();
        }
    }

    /// A project being created starts its build when its job ends, so an update doesn't install
    /// (and close the app) until then.
    #[test]
    fn an_update_waits_for_a_project_being_created() {
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        assert!(app.safe_to_install());
        app.creating = Some(1);
        assert!(!app.safe_to_install(), "the creation isn't finished");
    }

    /// An update closes the app, so no build starts while it installs, whatever starts it (here a
    /// message whose pictures a hidden job copied). The build waits, and starts if the update
    /// fails.
    #[test]
    fn a_build_waits_while_an_update_installs() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.open_workspace(ws.clone());
        settle_conversation(&mut app);
        let ctx = egui::Context::default();
        let (release, wait) = std::sync::mpsc::channel::<()>();
        app.updates.install_using(&ctx, move || {
            let _ = wait.recv();
            Err("the download failed".into())
        });
        let root = ws.root.clone();
        app.jobs
            .spawn("Attach pictures", false, move |_| Ok(Done::Attached { root, text: "Add a title".into(), attachments: Vec::new(), files: Ok(Vec::new()) }));
        let mut frame = eframe::Frame::_new_kittest();
        let mut pass = |app: &mut CraftApp| {
            let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| eframe::App::logic(app, ctx, &mut frame));
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while app.runs.position(&ws.root).is_none() && std::time::Instant::now() < deadline {
            pass(&mut app);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.runs.position(&ws.root).is_some(), "the message's build waits in the queue");
        assert!(runs.started().is_empty(), "no build starts while the update installs");
        release.send(()).unwrap();
        while !runs.started().contains(&ws.root) && std::time::Instant::now() < deadline {
            pass(&mut app);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(!app.updates.installing(), "the update failed");
        assert!(runs.started().contains(&ws.root), "the build starts once the update failed");
        app.runs.stop_all();
    }

    /// A build's question asks for attention while the window is hidden, when only `App::logic`
    /// runs, but not while the window is in front.
    #[test]
    fn a_question_asks_for_attention_while_the_window_is_hidden() {
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let mut asked = |app: &mut CraftApp, focused: bool| {
            app.notices.push(crate::tell::Told::project(crate::tell::Event::NeedsAnswer, std::path::Path::new("Alpha")));
            let mut input = egui::RawInput::default();
            input.viewports.entry(egui::ViewportId::ROOT).or_default().focused = Some(focused);
            let output = ctx.run_logic(&input, |ctx| eframe::App::logic(app, ctx, &mut frame));
            output.viewport_commands.values().flatten().any(|c| matches!(c, egui::ViewportCommand::RequestUserAttention(_)))
        };
        assert!(asked(&mut app, false), "a hidden window asks for attention");
        assert!(!asked(&mut app, true), "a window in front doesn't");
    }

    /// While the window is hidden, eframe runs only `App::logic`: a queued build still starts
    /// when the one before it ends.
    #[test]
    fn a_queued_build_starts_while_the_window_is_hidden() {
        let d = tempfile::tempdir().unwrap();
        let a = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let b = Workspace::create(d.path(), "Beta", "Make Beta", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.runs.start(&app.hub, a.clone(), RunOptions::default()).unwrap();
        app.runs.start(&app.hub, b.clone(), RunOptions::default()).unwrap();
        assert!(!runs.started().contains(&b.root), "Beta waits for Alpha");
        runs.finish(&a.root);
        let ctx = egui::Context::default();
        let mut frame = eframe::Frame::_new_kittest();
        let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| eframe::App::logic(&mut app, ctx, &mut frame));
        assert!(runs.started().contains(&b.root), "Beta starts with no ui pass");
        app.runs.stop_all();
    }

    #[test]
    fn work_that_goes_on_with_a_note_is_not_announced_as_done() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.open_workspace(ws.clone());
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        settle_conversation(&mut app);
        app.runs.get(&ws.root).unwrap().add_note("Add search".into(), "Add search".into(), Vec::new());
        runs.finish(&ws.root);
        app.poll_run();
        assert!(app.runs.is_running(&ws.root), "the note starts the next run");
        assert!(app.notices.is_empty(), "{:?}", app.notices);
        runs.finish(&ws.root);
        app.poll_run();
        assert_eq!(app.notices.len(), 1, "{:?}", app.notices);
        app.runs.stop_all();
    }

    #[test]
    fn a_run_seen_finishing_before_it_stops_is_still_announced() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        runs.finishing(&ws.root);
        app.poll_run();
        assert!(app.notices.is_empty(), "{:?}", app.notices);
        runs.stopped(&ws.root);
        app.poll_run();
        assert_eq!(app.notices.len(), 1, "{:?}", app.notices);
        app.runs.stop_all();
    }

    /// What a build that stopped says is the builder's, and never leaves the app in a notification:
    /// only the app's own words and the project's name are told.
    #[test]
    fn a_build_that_stops_is_told_without_the_builders_words() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        let builder = "The word sk-made-up in C:\\Users\\me\\secret.txt was wrong";
        runs.send(&ws.root, RunEvent::Finished { ok: false, message: builder.into(), paused: false });
        app.poll_run();
        assert_eq!(app.notices.len(), 1, "{:?}", app.notices);
        let told = &app.notices[0];
        assert_eq!(told.event, crate::tell::Event::Failed);
        assert!(!told.text.contains("sk-made-up") && !told.text.contains("secret") && !told.text.contains(&*d.path().to_string_lossy()), "{told:?}");
        app.runs.stop_all();
    }

    /// A build that has said nothing for a while is told as stuck once, not every frame, and not
    /// while it waits for the person's answer.
    #[test]
    fn a_quiet_build_is_told_as_stuck_once() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.stall_after = std::time::Duration::ZERO;
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        app.asking.insert(ws.root.clone());
        app.watch_stalls();
        assert!(app.notices.is_empty(), "waiting for the person is not a stall: {:?}", app.notices);
        app.asking.clear();
        for _ in 0..3 {
            app.watch_stalls();
        }
        let stuck = app.notices.iter().filter(|t| t.event == crate::tell::Event::Stuck).count();
        assert_eq!(stuck, 1, "{:?}", app.notices);
        app.runs.stop_all();
    }

    #[test]
    fn an_end_of_a_replaced_run_leaves_the_new_runs_notes() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        runs.finishing(&ws.root);
        app.poll_run();
        runs.stopped(&ws.root);
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        app.runs.get(&ws.root).unwrap().add_note("Add search".into(), "Add search".into(), Vec::new());
        app.poll_run();
        assert_eq!(app.runs.get(&ws.root).unwrap().take_notes().len(), 1);
        app.runs.stop_all();
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_update_waits_for_what_follows_a_runs_end() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        runs.finishing(&ws.root);
        app.poll_run();
        runs.stopped(&ws.root);
        assert!(!app.safe_to_install(), "a note left for the builder hasn't gone yet");
    }

    #[test]
    fn a_note_waits_for_a_run_seen_finishing_to_stop() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.open_workspace(ws.clone());
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        settle_conversation(&mut app);
        app.runs.get(&ws.root).unwrap().add_note("Add search".into(), "Add search".into(), Vec::new());
        runs.finishing(&ws.root);
        app.poll_run();
        assert!(app.notices.is_empty(), "{:?}", app.notices);
        runs.stopped(&ws.root);
        app.poll_run();
        assert!(app.runs.is_running(&ws.root), "the note starts the next run");
        assert!(app.notices.is_empty(), "{:?}", app.notices);
        app.runs.stop_all();
    }

    /// Reopening the conversation sets a finished run's last events aside for the next poll.
    #[test]
    fn a_run_replaced_before_its_end_is_taken_in_is_not_announced() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        runs.finish(&ws.root);
        app.read_conversation(&ws);
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        app.poll_run();
        assert!(app.notices.is_empty(), "{:?}", app.notices);
        app.runs.stop_all();
    }

    #[test]
    fn pausing_a_queued_follow_up_does_not_restore_it_when_reopened() {
        for previous_run in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let a = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
            let b = Workspace::create(d.path(), "Beta", "Make Beta", TargetRef::None).unwrap();
            let runs = rebuild::StandIns::new();
            let mut app = app_with_runs(&runs);
            if previous_run {
                app.runs.start(&app.hub, a.clone(), RunOptions::default()).unwrap();
                runs.finish(&a.root);
                app.poll_run();
            }
            app.runs.start(&app.hub, b.clone(), RunOptions::default()).unwrap();
            app.open_workspace(a.clone());
            settle_conversation(&mut app);
            app.follow_up(Some("Cancel this follow-up".into()));
            assert_eq!(app.queue_position(), Some(1));
            app.read_conversation(&a);
            settle_conversation(&mut app);
            assert!(app.state.feed.iter().any(|item| matches!(item, FeedItem::User(user) if user.text() == "Cancel this follow-up")));
            app.pause();
            assert_eq!(app.queue_position(), None);
            app.open_workspace(b.clone());
            settle_conversation(&mut app);
            app.open_workspace(a);
            settle_conversation(&mut app);
            assert!(
                !app.state.feed.iter().any(|item| matches!(item, FeedItem::User(user) if user.text() == "Cancel this follow-up")),
                "an explicitly unqueued follow-up cannot reappear from the display cache"
            );
            assert_eq!(app.state.feed.iter().filter(|item| matches!(item, FeedItem::User(user) if user.text() == "Make Alpha")).count(), 1);
            app.runs.stop_all();
        }
    }

    #[test]
    fn an_answer_refresh_preserves_a_queued_message_until_a_run_adopts_it() {
        for fail_start in [false, true] {
            for pictures in [false, true] {
                let d = tempfile::tempdir().unwrap();
                let shown =
                    ["Repeat these words".to_string(), prompt_box::attached_line(&if pictures { vec![PathBuf::from("reference.png")] } else { Vec::new() })]
                        .into_iter()
                        .filter(|part| !part.is_empty())
                        .collect::<Vec<_>>()
                        .join("\n");
                let a = Workspace::create(d.path(), "Alpha", &shown, TargetRef::None).unwrap();
                let b = Workspace::create(d.path(), "Beta", "Make Beta", TargetRef::None).unwrap();
                let runs = if fail_start { rebuild::StandIns::new().failing("Alpha") } else { rebuild::StandIns::new() };
                let mut app = app_with_runs(&runs);
                app.runs.start(&app.hub, b.clone(), RunOptions::default()).unwrap();
                app.open_workspace(a.clone());
                settle_conversation(&mut app);
                let files = if pictures { vec![a.root.join("reference.png")] } else { Vec::new() };
                if pictures {
                    std::fs::write(&files[0], b"test picture").unwrap();
                    app.deliver(a.root.clone(), "Repeat these words".into(), Vec::new(), Ok(files.clone()));
                } else {
                    app.follow_up(Some("Repeat these words".into()));
                }
                assert_eq!(app.queue_position(), Some(1));
                app.open_workspace(b.clone());
                settle_conversation(&mut app);
                app.open_workspace(a.clone());
                settle_conversation(&mut app);
                let inbox = Inbox::new(a.inbox_dir());
                let id = inbox.post(RequestKind::Question, "Which colour?", "", Vec::new(), true, None).unwrap();
                app.answer_request(&id, Answer { text: Some("Blue".into()), ..Default::default() }, "Blue".into());
                let answer_job = app.conversation_jobs.answers[&(a.root.clone(), id.clone())];
                let answer = wait_for_job(&mut app, answer_job);
                app.handle_done(answer);
                let read = app.conversation_jobs.reading.as_ref().unwrap().job.unwrap();
                let snapshot = wait_for_job(&mut app, read);
                runs.finish(&b.root);
                app.poll_run();
                app.handle_done(snapshot);
                settle_conversation(&mut app);
                assert_eq!(
                    app.state.feed.iter().filter(|item| matches!(item, FeedItem::User(user) if user.text() == shown)).count(),
                    2,
                    "an equal historical message and the new request are both shown exactly once"
                );
                assert!(app.state.feed.contains(&FeedItem::User(UserItem::new(shown.clone(), files))));
                if fail_start {
                    assert!(app.state.feed.iter().any(|item| matches!(item, FeedItem::Error { message, .. } if message.contains("No coding agent"))));
                }
                app.read_conversation(&a);
                settle_conversation(&mut app);
                assert_eq!(
                    app.state.feed.iter().filter(|item| matches!(item, FeedItem::User(user) if user.text() == shown)).count(),
                    2,
                    "another refresh neither hides the failed queued request nor duplicates an adopted request"
                );
                app.runs.stop_all();
            }
        }
    }

    #[test]
    fn attaching_refreshes_replies_saved_after_the_creation_snapshot() {
        for start in ["running", "queued", "failed"] {
            let d = tempfile::tempdir().unwrap();
            let ws = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
            let inbox = Inbox::new(ws.inbox_dir());
            let id = inbox.post(RequestKind::Question, "Which colour?", "", Vec::new(), true, None).unwrap();
            let stale = feed::for_display(&ws);
            inbox.answer_recorded(&ws, &id, &Answer { text: Some("Blue".into()), ..Default::default() }, "Blue").unwrap();
            let runs = if start == "failed" { rebuild::StandIns::new().failing("Alpha") } else { rebuild::StandIns::new() };
            let mut app = app_with_runs(&runs);
            if start == "queued" {
                let other = Workspace::create(d.path(), "Beta", "Make Beta", TargetRef::None).unwrap();
                app.runs.start(&app.hub, other, RunOptions::default()).unwrap();
            }
            app.created(ws.clone(), "Add search".into(), "Agent".into(), None, true, stale);
            settle_conversation(&mut app);
            assert!(
                app.state.feed.iter().any(|item| matches!(item, FeedItem::Ask { request, answer: Some(answer), .. }
                if request.id == id && answer == "Blue")),
                "the worker's older pending card must be refreshed"
            );
            assert!(!app.state.feed.iter().any(|item| matches!(item, FeedItem::Ask { request, answer: None, .. } if request.id == id)));
            assert_eq!(app.state.feed.iter().filter(|item| matches!(item, FeedItem::User(user) if user.text() == "Add search")).count(), 1);
            if start == "failed" {
                assert!(app.state.feed.iter().any(|item| matches!(item, FeedItem::Error { message, .. } if message.contains("No coding agent"))));
            }
            app.runs.stop_all();
        }
    }

    #[test]
    fn a_delayed_answer_does_not_change_the_newly_opened_project_or_its_draft() {
        let d = tempfile::tempdir().unwrap();
        let a = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let b = Workspace::create(d.path(), "Beta", "Make Beta", TargetRef::None).unwrap();
        let inbox = Inbox::new(a.inbox_dir());
        let id = inbox.post(RequestKind::Question, "Which colour?", "", Vec::new(), true, None).unwrap();
        let held = craft_anything_platform::fs::open_lock_file(&inbox.dir().join(format!("{id}.request.lock")), true).unwrap();
        held.lock().unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.workspace = Some(a.clone());
        app.state.feed = feed::for_display(&a);
        app.state.answers.insert(id.clone(), "Blue".into());
        app.answer_request(&id, Answer { text: Some("Blue".into()), ..Default::default() }, "Blue".into());
        assert_eq!(app.conversation_jobs.answers.len(), 1, "the UI returned while the real request lock is held");
        assert!(!inbox.dir().join(format!("{id}.answer.json")).exists());
        app.answer_request(&id, Answer { text: Some("Red".into()), ..Default::default() }, "Red".into());
        assert_eq!(app.conversation_jobs.answers.len(), 1, "another click cannot start a competing answer");
        app.open_workspace(b.clone());
        app.state.answers.insert(id.clone(), "A newer draft".into());
        held.unlock().unwrap();
        settle_conversation(&mut app);
        assert_eq!(app.workspace.as_ref().unwrap().root, b.root);
        assert!(app.state.feed.iter().any(|item| matches!(item, FeedItem::User(text) if text.text() == "Make Beta")));
        assert!(!app.state.feed.iter().any(|item| matches!(item, FeedItem::Ask { request, .. } if request.id == id)));
        assert_eq!(app.state.answers.get(&id).map(String::as_str), Some("A newer draft"));
        let sent: Answer = serde_json::from_slice(&std::fs::read(inbox.dir().join(format!("{id}.answer.json"))).unwrap()).unwrap();
        assert_eq!(sent.text.as_deref(), Some("Blue"), "the original destination gets the original answer once");
    }

    #[test]
    fn an_answer_save_failure_keeps_the_draft_and_can_be_retried() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let inbox = Inbox::new(ws.inbox_dir());
        let id = inbox.post(RequestKind::Question, "Which colour?", "", Vec::new(), true, None).unwrap();
        let path = ws.root.join(feed::FEED_FILE);
        std::fs::create_dir(&path).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.workspace = Some(ws.clone());
        app.state.feed = feed::for_display(&ws);
        app.state.answers.insert(id.clone(), "Blue".into());
        let answer = Answer { text: Some("Blue".into()), ..Default::default() };
        app.answer_request(&id, answer.clone(), "Blue".into());
        settle_conversation(&mut app);
        assert_eq!(app.state.answers.get(&id).map(String::as_str), Some("Blue"));
        assert!(!inbox.dir().join(format!("{id}.answer.json")).exists(), "unsaved words cannot be delivered");
        assert!(app.state.toasts.iter().any(|(_, error)| *error), "the failed save is reported");
        assert!(app.state.feed.iter().any(|item| matches!(item, FeedItem::Ask { request, answer: None, .. } if request.id == id)));
        std::fs::remove_dir(&path).unwrap();
        app.answer_request(&id, answer, "Blue".into());
        settle_conversation(&mut app);
        assert!(!app.state.answers.contains_key(&id));
        assert!(app.state.feed.iter().any(|item| matches!(item, FeedItem::Ask { request, answer: Some(text), .. } if request.id == id && text == "Blue")));
    }

    /// R5.3: "Start, and use these for every new project" turns the app's own setting off only once
    /// the card took the answer; a refused answer leaves the card owed and the setting on.
    #[test]
    fn using_the_limits_for_every_new_project_turns_the_setting_off_only_when_the_answer_is_taken() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let inbox = Inbox::new(ws.inbox_dir());
        let every = rebuild::limits::START_EVERY.to_string();
        let id = inbox.post(RequestKind::Question, "Before the first build", "", vec![every.clone()], false, None).unwrap();
        let path = ws.root.join(feed::FEED_FILE);
        std::fs::create_dir(&path).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.settings.build.limits_before_first_build = true;
        app.workspace = Some(ws.clone());
        app.state.feed = feed::for_display(&ws);
        let answer = Answer { choice: Some(every.clone()), ..Default::default() };
        app.answer_request(&id, answer.clone(), every.clone());
        settle_conversation(&mut app);
        assert!(app.settings.build.limits_before_first_build, "a refused answer changes nothing");
        std::fs::remove_dir(&path).unwrap();
        app.answer_request(&id, answer, every);
        settle_conversation(&mut app);
        assert!(!app.settings.build.limits_before_first_build);
    }

    #[test]
    fn live_events_during_a_conversation_read_follow_its_snapshot_once() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let runs = rebuild::StandIns::new();
        app.runs = rebuild::RunSet::new(1).with_starter(runs.starter());
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        runs.send(&ws.root, RunEvent::Agent(AgentEvent::TextDelta { text: "Before".into() }));
        app.open_workspace(ws.clone());
        assert!(app.conversation_jobs.reading.is_some());
        app.poll_run();
        let job = app.conversation_jobs.reading.as_ref().unwrap().job.unwrap();
        let snapshot = wait_for_job(&mut app, job);
        runs.send(&ws.root, RunEvent::Agent(AgentEvent::TextDelta { text: " after".into() }));
        app.poll_run();
        assert!(!app.conversation_jobs.reading.as_ref().unwrap().events.is_empty(), "the later delta is buffered after the snapshot");
        app.handle_done(snapshot);
        settle_conversation(&mut app);
        let messages: Vec<_> = app
            .state
            .feed
            .iter()
            .filter_map(|item| match item {
                FeedItem::Agent { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(messages, ["Before after"], "events neither disappear nor replay twice across the worker boundary");
        app.runs.stop_all();
    }

    #[test]
    fn opening_a_live_conversation_does_not_wait_for_an_answer_save() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let runs = rebuild::StandIns::new();
        app.runs = rebuild::RunSet::new(1).with_starter(runs.starter());
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
        let inbox = Inbox::new(ws.inbox_dir());
        let id = inbox.post(RequestKind::Question, "Which colour?", "", Vec::new(), true, None).unwrap();
        runs.send(&ws.root, RunEvent::Ask(inbox.pending().pop().unwrap()));
        app.workspace = Some(ws.clone());
        app.poll_run();
        std::thread::scope(|scope| {
            let (locked, ready) = std::sync::mpsc::channel();
            let (observed, release) = std::sync::mpsc::channel();
            let lock_path = ws.root.join(feed::FEED_LOCK);
            let holder = scope.spawn(move || {
                let held = craft_anything_platform::fs::open_lock_file(&lock_path, true).unwrap();
                held.lock().unwrap();
                locked.send(()).unwrap();
                // A blocking UI must not deadlock the test: release after the watchdog and
                // report that the pending snapshot was never observed while the lock held.
                let observed = release.recv_timeout(std::time::Duration::from_secs(10));
                held.unlock().unwrap();
                observed
            });
            ready.recv_timeout(std::time::Duration::from_secs(10)).unwrap();
            app.answer_request(&id, Answer { text: Some("Blue".into()), ..Default::default() }, "Blue".into());
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            loop {
                if app.runs.get_mut(&ws.root).unwrap().try_snapshot().is_none() {
                    break;
                }
                assert!(std::time::Instant::now() < deadline, "the answer worker reached its save");
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            app.workspace = None;
            app.open_workspace(ws.clone());
            app.poll_run();
            let pending = app.conversation_jobs.reading.as_ref().is_some_and(|read| read.job.is_none());
            let unpublished = !inbox.dir().join(format!("{id}.answer.json")).exists();
            let _ = observed.send((pending, unpublished));
            let (pending, unpublished) = holder.join().unwrap().expect("the UI must report its pending snapshot before the lock is released");
            assert!(pending, "a busy snapshot waits for another frame");
            assert!(unpublished, "the answer remains unpublished while its feed save is locked");
        });
        settle_conversation(&mut app);
        assert!(app.state.feed.iter().any(|item| matches!(item, FeedItem::Ask { request, answer: Some(text), .. } if request.id == id && text == "Blue")));
        app.runs.stop_all();
    }

    #[test]
    fn an_answer_refresh_keeps_turn_usage_and_completion_bookkeeping_once() {
        for finish in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
            let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
            let runs = rebuild::StandIns::new();
            app.runs = rebuild::RunSet::new(1).with_starter(runs.starter());
            app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
            let inbox = Inbox::new(ws.inbox_dir());
            let id = inbox.post(RequestKind::Question, "Which colour?", "", Vec::new(), true, None).unwrap();
            runs.send(&ws.root, RunEvent::Ask(inbox.pending().pop().unwrap()));
            app.workspace = Some(ws.clone());
            app.poll_run();
            app.answer_request(&id, Answer { text: Some("Blue".into()), ..Default::default() }, "Blue".into());
            let job = app.conversation_jobs.answers[&(ws.root.clone(), id)];
            let finished = wait_for_job(&mut app, job);
            runs.send(
                &ws.root,
                RunEvent::Agent(AgentEvent::TurnDone {
                    backend: "stand-in".into(),
                    input_tokens: 17,
                    output_tokens: 9,
                    tokens_unknown: false,
                    cost_usd: Some(0.25),
                    cost_is_estimate: false,
                }),
            );
            if finish {
                runs.finish(&ws.root);
            }
            // The job result precedes poll_run in the real frame. Its refresh must not eat
            // the turn or Finished event while replacing the displayed conversation.
            app.handle_done(finished);
            app.poll_run();
            settle_conversation(&mut app);
            app.poll_run();
            assert_eq!((app.session_usage.input_tokens, app.session_usage.output_tokens), (17, 9));
            assert_eq!(app.last_run[&ws.root].words().as_deref(), Some("This run used 26 tokens, about $0.25."));
            assert_eq!(app.usage[&ws.root].working(), !finish);
            assert!(!app.asking.contains(&ws.root), "a delivered answer or completed run clears attention");
            app.runs.stop_all();
        }
    }

    /// The Try again line is read back from usage.json when this app didn't see the run (a restart).
    #[test]
    fn a_restart_shows_the_saved_last_runs_usage() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut run = RunUsage::default();
        run.add_turn(9_000, 3_000, false, Some(0.25), false);
        ProjectUsage::update(&ws.root, |u| u.last_run = Some(run)).unwrap();

        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.usage.insert(ws.root.clone(), crate::usage::ProjectClock::load(&ws.root));
        assert!(!app.last_run.contains_key(&ws.root), "this app did not see the run");
        assert_eq!(last_run_words(&app, &ws.root).as_deref(), Some("This run used 12k tokens, about $0.25."));
        app.clear_last_run(&ws.root);
        assert!(last_run_words(&app, &ws.root).is_none(), "a new attempt forgets the saved line before it starts");
    }

    /// A local start refusal has no run of its own: it must not show the previous failure's usage,
    /// even after reopening the same project and reading the saved record again.
    #[test]
    fn a_refused_start_keeps_the_previous_usage_off_its_card() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut run = RunUsage::default();
        run.add_turn(9_000, 3_000, false, Some(0.25), false);
        ProjectUsage::update(&ws.root, |u| u.last_run = Some(run.clone())).unwrap();

        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.workspace = Some(ws.clone());
        app.runs = rebuild::RunSet::new(1).with_starter(Box::new(|_, _, _| Err(craft_anything_engine::evidence::ToolError::invalid("No coding agent."))));
        app.start_run_with(ws.clone(), RunOptions::default());
        assert!(app.start_refused.contains(&ws.root), "the local refusal is remembered");

        // Reopening the selected project reads the saved usage again (the refusal's reset may not
        // have reached disk); the refusal card still must not show the previous failure's line.
        ProjectUsage::update(&ws.root, |u| u.last_run = Some(run.clone())).unwrap();
        app.open_workspace(ws.clone());
        assert!(last_run_words(&app, &ws.root).is_none(), "reopening the same project keeps the refusal's card clean");

        // Closing and reopening reads the saved conversation, where the local refusal isn't kept:
        // the previous saved failure's tally belongs on its own card again.
        app.workspace = None;
        app.open_workspace(ws.clone());
        assert!(last_run_words(&app, &ws.root).is_some(), "the saved failure keeps its own tally");
        app.runs.stop_all();
    }

    /// Reopening reads usage saved since the first show and drops a stale live tally; a run this
    /// app owns would keep it.
    #[test]
    fn reopening_a_project_refreshes_its_saved_usage() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut old = RunUsage { attempt: 1, ..RunUsage::default() };
        old.add_turn(1_000, 0, false, Some(0.1), false);
        ProjectUsage::update(&ws.root, |u| {
            u.work_ms = 1_000;
            u.last_run = Some(old.clone());
        })
        .unwrap();

        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.usage.insert(ws.root.clone(), crate::usage::ProjectClock::load(&ws.root));
        assert_eq!(app.usage[&ws.root].saved.work_ms, 1_000);

        let mut newer = RunUsage { attempt: 2, ..RunUsage::default() };
        newer.add_turn(9_000, 3_000, false, Some(0.25), false);
        ProjectUsage::update(&ws.root, |u| {
            u.work_ms = 2_000;
            u.last_run = Some(newer);
        })
        .unwrap();
        app.last_run.insert(ws.root.clone(), crate::usage::RunTally::from_saved(&old));
        app.open_workspace(ws.clone());

        let clock = &app.usage[&ws.root];
        assert_eq!(clock.saved.work_ms, 2_000, "the saved usage is read again");
        assert!(clock.since.is_none(), "no run is owned now");
        assert!(!app.last_run.contains_key(&ws.root), "the stale live tally is dropped");
        assert_eq!(last_run_words(&app, &ws.root).as_deref(), Some("This run used 12k tokens, about $0.25."));
    }

    /// A newer saved attempt replaces a live tally left from an earlier attempt.
    #[test]
    fn reopening_replaces_a_live_tally_with_a_newer_saved_attempt() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut old = RunUsage { attempt: 1, ..RunUsage::default() };
        old.add_turn(5, 5, false, Some(0.5), false);
        let old_attempt = ProjectUsage::update(&ws.root, |u| u.last_run = Some(old)).unwrap().expect("the old attempt");
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let mut live = crate::usage::RunTally::default();
        live.add_turn_at(5, 5, false, Some(0.5), false, Some(old_attempt));
        app.last_run.insert(ws.root.clone(), live);

        let mut saved = RunUsage { attempt: 2, ..RunUsage::default() };
        saved.add_turn(9_000, 3_000, false, Some(0.25), false);
        let saved_attempt = ProjectUsage::update(&ws.root, |u| u.last_run = Some(saved)).unwrap().expect("the saved attempt");
        assert_ne!(old_attempt, saved_attempt);

        app.open_workspace(ws.clone());
        assert!(!app.last_run.contains_key(&ws.root), "the newer saved attempt replaces the stale live tally");
        assert_eq!(last_run_words(&app, &ws.root).as_deref(), Some("This run used 12k tokens, about $0.25."));
    }

    /// A delayed TurnDone from an older attempt cannot supersede newer saved usage.
    #[test]
    fn reopening_rejects_a_delayed_turn_done_from_an_older_attempt() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut old = RunUsage { attempt: 1, ..RunUsage::default() };
        old.add_turn(5, 5, false, Some(0.5), false);
        let old_attempt = ProjectUsage::update(&ws.root, |u| u.last_run = Some(old)).unwrap().expect("the old attempt");

        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.workspace = Some(ws.clone());
        app.conversation_jobs.bookkeeping.push((ws.root.clone(), RunEvent::TurnUsage { attempt: Some(old_attempt) }));
        app.conversation_jobs.bookkeeping.push((
            ws.root.clone(),
            RunEvent::Agent(AgentEvent::TurnDone {
                backend: "stand-in".into(),
                input_tokens: 7,
                output_tokens: 2,
                tokens_unknown: false,
                cost_usd: Some(0.01),
                cost_is_estimate: false,
            }),
        ));

        let mut saved = RunUsage { attempt: 2, ..RunUsage::default() };
        saved.add_turn(9_000, 3_000, false, Some(0.25), false);
        let saved_attempt = ProjectUsage::update(&ws.root, |u| u.last_run = Some(saved)).unwrap().expect("the saved attempt");
        assert_ne!(old_attempt, saved_attempt);

        app.open_workspace(ws.clone());
        app.poll_run();
        assert!(!app.last_run.contains_key(&ws.root), "the delayed old event doesn't supersede newer saved usage");
        assert_eq!(last_run_words(&app, &ws.root).as_deref(), Some("This run used 12k tokens, about $0.25."));
    }

    /// A periodic UsageSaved is not a turn's result and must not identify a TurnDone: the live
    /// tally keeps no attempt, so reopening keeps the saved tally instead of an unclaimed live one.
    #[test]
    fn a_periodic_usage_save_does_not_identify_a_turn() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut saved = RunUsage { attempt: 3, ..RunUsage::default() };
        saved.add_turn(9_000, 3_000, false, Some(0.25), false);
        ProjectUsage::update(&ws.root, |u| u.last_run = Some(saved)).unwrap();

        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.workspace = Some(ws.clone());
        app.conversation_jobs.bookkeeping.push((ws.root.clone(), RunEvent::UsageSaved { attempt: Some(3) }));
        app.conversation_jobs.bookkeeping.push((
            ws.root.clone(),
            RunEvent::Agent(AgentEvent::TurnDone {
                backend: "stand-in".into(),
                input_tokens: 7,
                output_tokens: 2,
                tokens_unknown: false,
                cost_usd: Some(0.01),
                cost_is_estimate: false,
            }),
        ));
        app.poll_run();
        let live = app.last_run.get(&ws.root).expect("the turn makes a live tally");
        assert_eq!(live.attempt(), None, "a periodic save didn't identify the turn");

        app.workspace = None;
        app.open_workspace(ws.clone());
        assert!(!app.last_run.contains_key(&ws.root), "the saved tally wins when the live one has no attempt");
    }

    /// A TurnUsage from an earlier turn doesn't identify a later turn whose own save was lost:
    /// that turn keeps no attempt, so the saved tally wins on reopen.
    #[test]
    fn a_turn_without_its_own_usage_save_does_not_reuse_an_earlier_one() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut saved = RunUsage { attempt: 3, ..RunUsage::default() };
        saved.add_turn(9_000, 3_000, false, Some(0.25), false);
        ProjectUsage::update(&ws.root, |u| u.last_run = Some(saved)).unwrap();

        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.workspace = Some(ws.clone());
        // The first turn's own save identifies it. Only the later turn's save is lost, so no event
        // identifies it; taking the first turn's attempt would wrongly keep the live tally.
        app.conversation_jobs.bookkeeping.push((ws.root.clone(), RunEvent::TurnUsage { attempt: Some(3) }));
        app.conversation_jobs.bookkeeping.push((
            ws.root.clone(),
            RunEvent::Agent(AgentEvent::TurnDone {
                backend: "stand-in".into(),
                input_tokens: 7,
                output_tokens: 2,
                tokens_unknown: false,
                cost_usd: Some(0.01),
                cost_is_estimate: false,
            }),
        ));
        app.poll_run();
        let live = app.last_run.get(&ws.root).expect("the first turn makes a live tally");
        assert_eq!(live.attempt(), Some(3), "the first turn's own save identifies it");

        app.conversation_jobs.bookkeeping.push((
            ws.root.clone(),
            RunEvent::Agent(AgentEvent::TurnDone {
                backend: "stand-in".into(),
                input_tokens: 7,
                output_tokens: 2,
                tokens_unknown: false,
                cost_usd: Some(0.01),
                cost_is_estimate: false,
            }),
        ));
        app.poll_run();
        let live = app.last_run.get(&ws.root).expect("the later turn stays in the live tally");
        assert_eq!(live.attempt(), None, "an earlier turn's result doesn't identify this one");

        app.workspace = None;
        app.open_workspace(ws.clone());
        assert!(!app.last_run.contains_key(&ws.root), "the saved tally wins when this turn has no attempt");
    }

    /// Two attempts with the same figures are still different attempts: the attempt id, not the
    /// tally's content, decides whether a live tally belongs to the saved run.
    #[test]
    fn reopening_distinguishes_two_attempts_with_the_same_figures() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut old = RunUsage { attempt: 1, ..RunUsage::default() };
        old.add_turn(5, 5, false, Some(0.5), false);
        ProjectUsage::update(&ws.root, |u| u.last_run = Some(old)).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let mut live = crate::usage::RunTally::default();
        live.add_turn_at(5, 5, false, Some(0.5), false, Some(1));
        app.last_run.insert(ws.root.clone(), live);

        let mut saved = RunUsage { attempt: 2, ..RunUsage::default() };
        saved.add_turn(5, 5, false, Some(0.5), false);
        ProjectUsage::update(&ws.root, |u| u.last_run = Some(saved)).unwrap();

        app.open_workspace(ws.clone());
        assert!(!app.last_run.contains_key(&ws.root), "the same figures from a newer attempt don't keep the old live tally");
    }

    /// A saved record from the same attempt with later turns replaces a stale live tally.
    #[test]
    fn reopening_uses_the_saved_figures_when_the_same_attempt_has_more_turns() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut saved = RunUsage { attempt: 1, ..RunUsage::default() };
        saved.add_turn(9_000, 3_000, false, Some(0.25), false);
        saved.add_turn(1, 1, false, Some(0.01), false);
        ProjectUsage::update(&ws.root, |u| u.last_run = Some(saved)).unwrap();

        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let mut live = crate::usage::RunTally::default();
        live.add_turn_at(5, 5, false, Some(0.5), false, Some(1));
        app.last_run.insert(ws.root.clone(), live);

        app.open_workspace(ws.clone());
        assert!(!app.last_run.contains_key(&ws.root), "the saved record has a later turn this app never saw");
    }

    /// Reopening while this app owns the run keeps the live clock and tally, not the saved read.
    #[test]
    fn reopening_a_project_keeps_a_live_runs_usage() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();

        let mut live = RunUsage::default();
        live.add_turn(5, 5, false, Some(0.5), false);
        app.usage.insert(
            ws.root.clone(),
            crate::usage::ProjectClock {
                saved: ProjectUsage { work_ms: 111, ..ProjectUsage::default() },
                since: Some(std::time::Instant::now()),
                unreadable: false,
            },
        );
        app.last_run.insert(ws.root.clone(), crate::usage::RunTally::from_saved(&live));
        ProjectUsage::update(&ws.root, |u| u.work_ms = 999).unwrap();

        app.open_workspace(ws.clone());
        assert_eq!(app.usage[&ws.root].saved.work_ms, 111, "the live clock isn't replaced");
        assert!(app.usage[&ws.root].since.is_some(), "the live timer is kept");
        assert!(app.last_run.contains_key(&ws.root), "the live tally is kept");
        app.runs.stop_all();
    }

    /// Pending completion bookkeeping is counted before deciding whether the live tally is old,
    /// so the session sees the turn once and the newer live tally is kept.
    #[test]
    fn reopening_processes_pending_completion_before_keeping_the_live_tally() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let mut saved = RunUsage { attempt: 1, ..RunUsage::default() };
        saved.add_turn(9_000, 3_000, false, Some(0.25), false);
        let saved_attempt = ProjectUsage::update(&ws.root, |u| u.last_run = Some(saved)).unwrap().expect("the saved attempt");

        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.workspace = Some(ws.clone());
        let mut live = RunUsage::default();
        live.add_turn(5, 5, false, Some(0.5), false);
        app.last_run.insert(ws.root.clone(), crate::usage::RunTally::from_saved(&live));
        app.conversation_jobs.bookkeeping.push((ws.root.clone(), RunEvent::TurnUsage { attempt: Some(saved_attempt) }));
        app.conversation_jobs.bookkeeping.push((
            ws.root.clone(),
            RunEvent::Agent(AgentEvent::TurnDone {
                backend: "stand-in".into(),
                input_tokens: 7,
                output_tokens: 2,
                tokens_unknown: false,
                cost_usd: Some(0.01),
                cost_is_estimate: false,
            }),
        ));

        app.open_workspace(ws.clone());
        app.poll_run();
        assert_eq!((app.session_usage.input_tokens, app.session_usage.output_tokens), (7, 2), "the bookkeeping turn is counted once");
        let live = app.last_run.get(&ws.root).expect("the newer live tally is kept after bookkeeping");
        assert!(live.words().is_some_and(|words| words.contains("19 tokens")), "{:?}", live.words());
    }

    /// A same-project reopen keeps the workspace the early poll refreshed, not the sidebar clone.
    #[test]
    fn reopening_the_same_project_keeps_the_refreshed_workspace() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "Make notes", TargetRef::None).unwrap();
        let stale = ws.clone();
        Workspace::open(&ws.root).unwrap().set_person(|m| m.note = "fresh".into()).unwrap();

        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.workspace = Some(stale.clone());
        app.conversation_jobs.bookkeeping.push((ws.root.clone(), RunEvent::Finished { ok: true, message: "done".into(), paused: false }));
        app.open_workspace(stale);

        assert_eq!(app.workspace.as_ref().unwrap().manifest.note, "fresh", "the refreshed workspace isn't replaced by the stale sidebar clone");
    }

    /// A stopped run's events queued after the early poll are drained before its live tally is
    /// invalidated, even when a queued run starts during that poll.
    #[test]
    fn reopening_drains_bookkeeping_queued_after_the_early_poll() {
        use craft_anything_engine::workspace::{ProjectUsage, RunUsage};

        let d = tempfile::tempdir().unwrap();
        let a = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
        let b = Workspace::create(d.path(), "Beta", "Make Beta", TargetRef::None).unwrap();
        let fake = std::sync::Arc::new(rebuild::StandIns::new());
        let mut app = app_with_runs(&fake);
        let b_root = b.root.clone();
        let fake_in = fake.clone();
        let mut starter = fake.starter();
        app.runs = rebuild::RunSet::new(1).with_starter(Box::new(move |hub, ws, opts| {
            let run = starter(hub, ws.clone(), opts)?;
            if ws.root == b_root {
                fake_in.send(
                    &ws.root,
                    RunEvent::Agent(AgentEvent::TurnDone {
                        backend: "stand-in".into(),
                        input_tokens: 7,
                        output_tokens: 2,
                        tokens_unknown: false,
                        cost_usd: Some(0.01),
                        cost_is_estimate: false,
                    }),
                );
                fake_in.finish(&ws.root);
            }
            Ok(run)
        }));
        app.runs.start(&app.hub, a.clone(), RunOptions::default()).unwrap();
        app.runs.start(&app.hub, b.clone(), RunOptions::default()).unwrap();
        let mut saved = RunUsage { attempt: 1, ..RunUsage::default() };
        saved.add_turn(9_000, 3_000, false, Some(0.25), false);
        let saved_attempt = ProjectUsage::update(&b.root, |u| u.last_run = Some(saved)).unwrap().expect("the saved attempt");
        let mut live = RunUsage::default();
        live.add_turn(5, 5, false, Some(0.5), false);
        app.last_run.insert(b.root.clone(), crate::usage::RunTally::from_saved(&live));
        app.conversation_jobs.bookkeeping.push((b.root.clone(), RunEvent::TurnUsage { attempt: Some(saved_attempt) }));
        fake.finish(&a.root);
        app.workspace = Some(a.clone());

        app.open_workspace(b.clone());
        app.poll_run();
        assert_eq!((app.session_usage.input_tokens, app.session_usage.output_tokens), (7, 2), "the late bookkeeping turn is counted once");
        let live = app.last_run.get(&b.root).expect("the drained live tally is kept because it is newer");
        assert!(live.words().is_some_and(|words| words.contains("19 tokens")), "{:?}", live.words());
        app.runs.stop_all();
    }

    #[test]
    fn a_queued_start_failure_is_not_replaced_by_a_previous_runs_snapshot() {
        use craft_anything_ai::{AiConfig, BackendConfig, BackendEntry, BackendKind};
        for via_answer in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let a = Workspace::create(d.path(), "Alpha", "Make Alpha", TargetRef::None).unwrap();
            let b = Workspace::create(d.path(), "Beta", "Make Beta", TargetRef::None).unwrap();
            let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
            let backend =
                BackendConfig { name: "Agent".into(), kind: BackendKind::AgentCli, model: "claude-code".into(), base_url: None, ssh_host: None, enabled: true };
            let mut cfg = AiConfig::default();
            cfg.upsert(BackendEntry { config: backend, options: Default::default() });
            app.hub.save_config(&cfg).unwrap();
            app.settings.build.parallel = 1;
            let runs = rebuild::StandIns::new();
            let mut starter = runs.starter();
            let mut started_a = false;
            app.runs = rebuild::RunSet::new(1).with_starter(Box::new(move |hub, ws, opts| {
                if ws.manifest.name == "Alpha" {
                    if started_a {
                        return Err(craft_anything_engine::evidence::ToolError::invalid("Queued start refused."));
                    }
                    started_a = true;
                }
                starter(hub, ws, opts)
            }));
            app.runs.start(&app.hub, a.clone(), RunOptions::default()).unwrap();
            runs.finish(&a.root);
            app.poll_run();
            let previous = app.runs.get(&a.root).unwrap().started();
            app.runs.start(&app.hub, b.clone(), RunOptions::default()).unwrap();
            assert!(matches!(app.runs.start(&app.hub, a.clone(), RunOptions::default()), Ok(Started::Queued { .. })));
            app.open_workspace(a.clone());
            assert!(app.conversation_jobs.reading.is_some());
            let answer = if via_answer {
                let inbox = Inbox::new(a.inbox_dir());
                let id = inbox.post(RequestKind::Question, "Which colour?", "", Vec::new(), true, None).unwrap();
                app.answer_request(&id, Answer { text: Some("Blue".into()), ..Default::default() }, "Blue".into());
                let job = app.conversation_jobs.answers[&(a.root.clone(), id)];
                Some(wait_for_job(&mut app, job))
            } else {
                None
            };
            runs.finish(&b.root);
            if let Some(answer) = answer {
                app.handle_done(answer);
            }
            app.poll_run();
            assert_eq!(app.runs.get(&a.root).unwrap().started(), previous, "the failed start retains the previous run");
            settle_conversation(&mut app);
            assert!(app.state.feed.iter().any(|item| matches!(item, FeedItem::Error { message, .. } if message.contains("Queued start refused"))));
        }
    }

    /// Every item used to be drawn on every frame, so a long conversation made each frame slow
    /// (#2448). What needs the items out of view still gets them, and nothing moves.
    #[test]
    fn a_long_conversation_draws_what_is_in_view() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Game", "Make a game", TargetRef::None).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Experienced, true));
        app.workspace = Some(ws);
        app.state.screen = Screen::Project;
        app.state.feed.push(FeedItem::Plan(Vec::new()));
        for i in 0..200 {
            app.state.feed.push(FeedItem::Agent { text: format!("Answer {i} with some `code` in it."), streaming: false });
            app.state.feed.push(FeedItem::Work { tools: vec![(format!("tool_{i}"), Some(true)); 3], notes: Vec::new() });
        }
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        // How many widgets the frame made, and the text it showed with where each piece is.
        let mut frame = |events: Vec<egui::Event>, remove_first: bool| {
            if remove_first {
                app.state.feed.remove(0);
            }
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1280.0, 820.0)));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| app.show(ui));
            out.textures_delta.clear();
            let shown: Vec<_> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos.x.round(), t.pos.y.round())),
                    _ => None,
                })
                .filter(|(text, ..)| text.contains("tool ") || text.starts_with("Answer"))
                .collect();
            (ctx.viewport(|v| v.prev_pass.widgets.layers().map(|(_, w)| w.len()).sum::<usize>()), shown)
        };
        // Every item is laid out once, to know how tall it is.
        let (all, _) = frame(Vec::new(), false);
        for _ in 0..8 {
            frame(Vec::new(), false);
        }
        let (in_view, shown) = frame(Vec::new(), false);
        assert!(!shown.is_empty());
        assert!(in_view * 5 < all, "{in_view} of {all} widgets");
        let key = |key| egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers: egui::Modifiers::NONE };
        // Keyboard navigation can go to any item, and lays out the ones it can go to next.
        let (next, shown_then) = frame(vec![key(egui::Key::Tab)], false);
        assert!(next * 5 < all, "{next} of {all} widgets");
        assert_eq!(shown, shown_then, "what's in view stays where it is");
        ctx.memory_mut(|m| m.stop_text_input());
        assert!(frame(Vec::new(), false).0 * 5 < all);
        // A folded checklist is replaced: what follows it moves up, and keeps its own heights.
        frame(Vec::new(), true);
        frame(Vec::new(), false);
        let (_, shown) = frame(Vec::new(), false);
        assert_eq!(shown, frame(vec![key(egui::Key::Tab)], false).1);
        // A screen reader is told of what is in view and next to it, and comes to the rest by paging or
        // moving (`frame_time_tests` walks through all of it).
        ctx.enable_accesskit();
        assert!(frame(Vec::new(), false).0 * 5 < all);
    }

    /// What is kept for an item (a run of work the person opened, a section in it they folded) is
    /// keyed by the item's id, so it stays with that item when an item before it goes.
    #[test]
    fn a_folded_section_stays_folded_when_an_earlier_item_goes() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Game", "Make a game", TargetRef::None).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Experienced, true));
        app.workspace = Some(ws);
        app.state.screen = Screen::Project;
        app.state.feed.push(FeedItem::Agent { text: "Looking first.".into(), streaming: false });
        app.state.feed.push(FeedItem::Work { tools: vec![("folded_tool".into(), Some(true))], notes: Vec::new() });
        app.state.feed.push(FeedItem::Agent { text: "Done after.".into(), streaming: false });
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        // The text shown once the frames settle, with where each piece is.
        let mut frames = |events: Vec<egui::Event>, remove_first: bool| {
            if remove_first {
                app.state.feed.remove(0);
            }
            let mut events = Some(events);
            let mut shown = Vec::new();
            for _ in 0..12 {
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1280.0, 820.0)));
                let raw = egui::RawInput { screen_rect, events: events.take().unwrap_or_default(), ..Default::default() };
                let mut out = ctx.run_ui(raw, |ui| app.show(ui));
                out.textures_delta.clear();
                shown = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.pos + t.galley.rect.center().to_vec2())),
                        _ => None,
                    })
                    .collect::<Vec<_>>();
            }
            shown
        };
        let press = |at, pressed| egui::Event::PointerButton { pos: at, button: egui::PointerButton::Primary, pressed, modifiers: egui::Modifiers::NONE };
        let shown = frames(Vec::new(), false);
        assert!(!shown.iter().any(|(t, _)| t.contains("folded tool")), "a finished run of tools between two messages is one line: {shown:?}");
        // Opening the line shows the run as it is drawn on its own: its section open.
        let (_, at) = shown.iter().find(|(t, _)| t == "1 action").cloned().expect("the run's line");
        frames(vec![egui::Event::PointerMoved(at), press(at, true)], false);
        let shown = frames(vec![press(at, false)], false);
        assert!(shown.iter().any(|(t, _)| t.contains("folded tool")), "the line opens the run: {shown:?}");
        let (_, at) = shown.iter().find(|(t, _)| t.starts_with("Worked through")).cloned().expect("the section's title");
        frames(vec![egui::Event::PointerMoved(at), press(at, true)], false);
        assert!(!frames(vec![press(at, false)], false).iter().any(|(t, _)| t.contains("folded tool")), "the click folds it");
        let shown = frames(Vec::new(), true);
        assert!(shown.iter().any(|(t, _)| t.starts_with("Worked through")), "the run is still open after the item before it went: {shown:?}");
        assert!(!shown.iter().any(|(t, _)| t.contains("folded tool")), "still folded after the item before it went: {shown:?}");
    }

    /// The text the last of `frames` frames of the app painted.
    fn painted(ctx: &egui::Context, app: &mut CraftApp, events: Vec<egui::Event>, frames: usize) -> Vec<String> {
        let mut events = Some(events);
        let mut shown = Vec::new();
        for _ in 0..frames {
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1280.0, 820.0)));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, events: events.take().unwrap_or_default(), ..Default::default() }, |ui| app.show(ui));
            out.textures_delta.clear();
            shown = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_string()),
                    _ => None,
                })
                .collect();
        }
        shown
    }

    /// While a build works, its latest steps show as they happen, not behind a fold; once its
    /// words follow them, they fold into one line.
    #[test]
    fn live_work_shows_as_it_happens_and_folds_once_words_follow() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Alpha", "A notes app", TargetRef::None).unwrap();
        let root = ws.root.clone();
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.open_workspace(ws);
        settle_conversation(&mut app);
        app.resume(Some("Make notes".into()), Some("Make notes".into()), Vec::new());
        assert!(app.running());
        for text in ["Writing the list…", "Adding search…"] {
            assert!(runs.send(&root, RunEvent::Step { step: Step::Build, text: text.into() }));
        }
        settle(&mut app);
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        let shown = painted(&ctx, &mut app, Vec::new(), 6);
        assert!(shown.iter().any(|t| t == "Writing the list…"), "the steps show while the build works: {shown:?}");
        assert!(!shown.iter().any(|t| t.ends_with(" steps")), "no fold over live work: {shown:?}");
        assert!(runs.send(&root, RunEvent::Agent(AgentEvent::TextDelta { text: "Here is the list.".into() })));
        settle(&mut app);
        let shown = painted(&ctx, &mut app, Vec::new(), 6);
        assert!(shown.iter().any(|t| t.ends_with(" steps")), "the work before the words is one line: {shown:?}");
        assert!(!shown.iter().any(|t| t == "Writing the list…"), "{shown:?}");
        runs.send(&root, RunEvent::Finished { ok: true, message: "Stopped".into(), paused: true });
        app.runs.stop_all();
    }

    /// A long conversation's finished work stays folded without being laid out, even on a frame
    /// that needs every item (the first one); opening one run lays out only its own items.
    #[test]
    fn folded_work_is_not_laid_out_in_a_long_conversation() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Game", "Make a game", TargetRef::None).unwrap();
        let root = ws.root.clone();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Experienced, true));
        app.workspace = Some(ws);
        app.state.screen = Screen::Project;
        for i in 0..100 {
            app.state.feed.push(FeedItem::Agent { text: format!("Answer {i}."), streaming: false });
            app.state.feed.push(FeedItem::Step { step: Step::Build, text: format!("Building {i}") });
            app.state.feed.push(FeedItem::Work { tools: vec![(format!("tool_{i}"), Some(true)); 3], notes: Vec::new() });
            app.state.feed.push(FeedItem::Step { step: Step::Check, text: format!("Checking {i}") });
        }
        app.state.feed.push(FeedItem::Agent { text: "The end.".into(), streaming: false });
        let messages = app.state.feed.iter().filter(|i| !matches!(i, FeedItem::Step { .. } | FeedItem::Work { .. })).count();
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        let laid_out = |app: &mut CraftApp, events: Vec<egui::Event>| {
            ITEMS_LAID_OUT.with(|n| n.set(0));
            painted(&ctx, app, events, 1);
            ITEMS_LAID_OUT.with(std::cell::Cell::get)
        };
        for _ in 0..6 {
            laid_out(&mut app, Vec::new());
        }
        app.feed_heights = Default::default();
        let whole = laid_out(&mut app, Vec::new());
        assert!(whole <= messages, "{whole} items laid out for {messages} messages of {}", app.state.feed.len());
        // Open the last run: its three items join, nothing else.
        let first = app.state.feed.id(app.state.feed.len() - 4).unwrap();
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique(("feed-work", &root, &first)), true));
        app.feed_heights = Default::default();
        let opened = laid_out(&mut app, Vec::new());
        assert!(opened > whole && opened <= whole + 3, "{opened} laid out with one run of three open, {whole} without");
    }

    /// Selecting messages doesn't lay out the ones out of view: they are ticked by number. It goes
    /// on when the conversation is read again with every one of them, and stops when one is gone.
    #[test]
    fn selecting_lays_out_only_what_is_in_view_and_follows_the_conversation_read_again() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Game", "Make a game", TargetRef::None).unwrap();
        let mut feed = craft_anything_engine::feed::load_for_write(&ws);
        for i in 0..100 {
            feed.push(FeedItem::User(UserItem::Text(format!("Request {i}"))));
            feed.push(FeedItem::Agent { text: format!("Answer {i}."), streaming: false });
        }
        craft_anything_engine::feed::save(&ws.root, &mut feed).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Experienced, true));
        app.open_workspace(ws.clone());
        settle_conversation(&mut app);
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        let quiet = |app: &mut CraftApp| {
            for _ in 0..8 {
                ITEMS_LAID_OUT.with(|n| n.set(0));
                painted(&ctx, app, Vec::new(), 1);
            }
            ITEMS_LAID_OUT.with(std::cell::Cell::get)
        };
        let before = quiet(&mut app);
        assert!(before > 0 && before < app.state.feed.len(), "{before} of {}", app.state.feed.len());
        crate::selecting::toggle(&mut app, &ctx);
        app.selecting.as_mut().unwrap().ticked = app.state.feed.entries().filter_map(|e| e.id.number()).collect();
        // Selecting with the pointer: a control with the keyboard needs every item, as before.
        ctx.memory_mut(|m| m.stop_text_input());
        if let Some(id) = ctx.memory(|m| m.focused()) {
            ctx.memory_mut(|m| m.surrender_focus(id));
        }
        let selecting = quiet(&mut app);
        assert!(app.selecting.is_some() && selecting <= before, "{selecting} laid out while selecting, {before} before");
        app.read_conversation(&ws);
        settle_conversation(&mut app);
        assert!(app.selecting.is_some(), "the same conversation, read again");
        let mut feed = craft_anything_engine::feed::load_for_write(&ws);
        feed.clear();
        feed.push(FeedItem::User(UserItem::Text("Start over".into())));
        craft_anything_engine::feed::save(&ws.root, &mut feed).unwrap();
        app.read_conversation(&ws);
        settle_conversation(&mut app);
        assert!(app.selecting.is_none(), "one without the messages ticked");
    }

    /// While the column of checkboxes slides in or out, only what is in view is laid out and the
    /// message under the pointer stays where it is, though what is over it wraps onto more lines.
    /// Then every height is measured again, also when the slide turned back half way.
    #[test]
    fn the_checkboxes_slide_in_without_moving_the_message_under_the_pointer_or_keeping_old_heights() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Game", "Make a game", TargetRef::None).unwrap();
        let mut feed = craft_anything_engine::feed::load_for_write(&ws);
        for i in 0..60 {
            // Of many lengths, so some take one more line in a narrower column.
            feed.push(FeedItem::User(UserItem::Text(format!("Request {i} {}", "word ".repeat(40 + i)))));
            feed.push(FeedItem::Agent { text: format!("Answer {i} {}", "word ".repeat(50 + i)), streaming: false });
        }
        craft_anything_engine::feed::save(&ws.root, &mut feed).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Experienced, true));
        app.open_workspace(ws.clone());
        settle_conversation(&mut app);
        let all = app.state.feed.len();
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        // One frame: the messages painted, by their first two words, with their tops; and how many
        // items were laid out for it.
        let frame = |app: &mut CraftApp, events: Vec<egui::Event>| {
            ITEMS_LAID_OUT.with(|n| n.set(0));
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1280.0, 820.0)));
            let mut out = ctx.run_ui(egui::RawInput { screen_rect, events, ..Default::default() }, |ui| app.show(ui));
            out.textures_delta.clear();
            let words = |s: &str| s.split(' ').take(2).collect::<Vec<_>>().join(" ");
            let shown: Vec<(String, egui::Rect)> = out
                .shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().contains(" word ") => Some((words(t.galley.text()), t.galley.rect.translate(t.pos.to_vec2()))),
                    _ => None,
                })
                .collect();
            (shown, ITEMS_LAID_OUT.with(std::cell::Cell::get))
        };
        let settle = |app: &mut CraftApp| (0..40).map(|_| frame(app, Vec::new())).last().unwrap().0;
        settle(&mut app);
        let at = egui::pos2(600.0, 400.0);
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, 1500.0),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut app, vec![egui::Event::PointerMoved(at)]);
        frame(&mut app, vec![wheel]);
        // Onto the message nearest to the middle of the view.
        let shown = settle(&mut app);
        let (under, place) = shown.iter().min_by(|(_, a), (_, b)| (a.center().y - at.y).abs().total_cmp(&(b.center().y - at.y).abs())).cloned().unwrap();
        frame(&mut app, vec![egui::Event::PointerMoved(place.center())]);
        settle(&mut app);
        let top = place.top();
        let selecting = || {
            let mut s = crate::selecting::Selecting::default();
            s.root = ws.root.clone();
            Some(s)
        };
        // In, out, then in and back out half way.
        for (on, frames) in [(true, 40), (false, 40), (true, 4), (false, 40)] {
            app.selecting = if on { selecting() } else { None };
            let (mut whole, mut lefts) = (0, Vec::new());
            for i in 0..frames {
                let (shown, laid_out) = frame(&mut app, Vec::new());
                let now = shown.iter().find(|(w, _)| *w == under).expect("it is still in view").1;
                assert!((now.top() - top).abs() < 1.0, "frame {i}, selecting {on}: {under} went from {top} to {}", now.top());
                whole += usize::from(laid_out >= all);
                lefts.extend(shown.iter().filter(|(w, _)| w.starts_with("Answer")).map(|(_, r)| r.left().round() as i32));
            }
            lefts.sort_unstable();
            lefts.dedup();
            assert!(lefts.len() > 3, "selecting {on}: it slides: {lefts:?}");
            assert!(whole <= 1, "selecting {on}: the whole conversation was laid out {whole} times");
            if frames < 40 {
                continue;
            }
            // What is kept is what laying out every item gives: the end is as far away.
            let kept = frame(&mut app, Vec::new()).0;
            let height = |app: &CraftApp| app.feed_heights.heights.values().map(|(_, h)| *h).sum::<f32>();
            let sum = height(&app);
            app.feed_heights = Default::default();
            let (shown, laid_out) = frame(&mut app, Vec::new());
            assert!(laid_out >= all, "with no height known every item is laid out");
            assert_eq!(kept, shown, "selecting {on}: nothing moves when every item is laid out");
            assert!((height(&app) - sum).abs() < 1.0, "selecting {on}: {sum} kept, {} laid out", height(&app));
        }
    }

    /// One frame of `app` in a 1280 by 820 window, 20 ms after the one before.
    fn next_page(ctx: &egui::Context, app: &mut CraftApp, time: &mut f64, events: Vec<egui::Event>) -> egui::FullOutput {
        *time += 0.02;
        let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1280.0, 820.0)));
        let mut out = ctx.run_ui(egui::RawInput { screen_rect, time: Some(*time), events, ..Default::default() }, |ui| app.show(ui));
        out.textures_delta.clear();
        out
    }

    fn wheel(at: egui::Pos2, up: f32) -> Vec<egui::Event> {
        let wheel = egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: egui::vec2(0.0, up),
            phase: egui::TouchPhase::Move,
            source: egui::MouseWheelSource::Unknown,
            modifiers: egui::Modifiers::NONE,
        };
        vec![egui::Event::PointerMoved(at), wheel]
    }

    /// A project with `n` requests and answers of many lengths, opened, for [`next_page`].
    fn long_conversation(dir: &Path, n: usize) -> Workspace {
        let ws = Workspace::create(dir, "Game", "Make a game", TargetRef::None).unwrap();
        let mut feed = craft_anything_engine::feed::load_for_write(&ws);
        for i in 0..n {
            feed.push(FeedItem::User(UserItem::Text(format!("Request {i} {}", "word ".repeat(40 + i)))));
            feed.push(FeedItem::Agent { text: format!("Answer {i} {}", "word ".repeat(50 + i)), streaming: false });
        }
        craft_anything_engine::feed::save(&ws.root, &mut feed).unwrap();
        ws
    }

    /// Selecting messages while following a build at the conversation's end: its messages wrap onto
    /// more lines as the checkboxes come, and what the build says next is still followed, unless
    /// the person scrolled away meanwhile.
    #[test]
    fn selecting_at_the_end_goes_on_following_the_build() {
        for scrolls in [false, true] {
            let d = tempfile::tempdir().unwrap();
            let ws = long_conversation(d.path(), 40);
            let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
            app.open_workspace(ws.clone());
            settle_conversation(&mut app);
            app.state.feed.push(FeedItem::Agent { text: "Working on it.".into(), streaming: true });
            let ctx = egui::Context::default();
            CraftApp::setup_context(&ctx);
            let mut time = 0.0;
            let at = egui::pos2(600.0, 200.0);
            for _ in 0..60 {
                next_page(&ctx, &mut app, &mut time, vec![egui::Event::PointerMoved(at)]);
            }
            assert!(app.feed_anchor.ended && !app.feed_anchor.by_view, "at the end, with the pointer on a message");
            let mut s = crate::selecting::Selecting::default();
            s.root = ws.root.clone();
            app.selecting = Some(s);
            let mut left_it = false;
            for i in 0..60 {
                let events = if scrolls && i == 3 { wheel(at, 400.0) } else { Vec::new() };
                next_page(&ctx, &mut app, &mut time, events);
                if scrolls && i > 3 {
                    // The wheel eases on past the slide's end, so a jump back would be brief.
                    left_it |= !app.feed_anchor.ended;
                    assert!(!left_it || !app.feed_anchor.ended, "frame {i}: scrolled away, it isn't taken back to the end");
                }
            }
            assert!(left_it || !scrolls, "the wheel scrolls it");
            assert_eq!(app.feed_anchor.ended, !scrolls, "scrolled {scrolls}: once the checkboxes are there");
            for n in 1..=6 {
                if let Some(FeedItem::Agent { text, .. }) = app.state.feed.iter_mut().last() {
                    text.push_str(&format!("\n\nMore {n}."));
                }
                next_page(&ctx, &mut app, &mut time, Vec::new());
                assert_eq!(app.feed_anchor.ended, !scrolls, "scrolled {scrolls}: at new words {n}");
            }
        }
    }

    /// A running build draws the page at the display's rate while its working card is in view, and
    /// not once the conversation is scrolled away from it.
    #[test]
    fn a_running_build_scrolled_out_of_view_does_not_draw_every_frame() {
        let d = tempfile::tempdir().unwrap();
        let ws = long_conversation(d.path(), 40);
        let runs = rebuild::StandIns::new();
        let mut app = app_with_runs(&runs);
        app.open_workspace(ws);
        settle_conversation(&mut app);
        app.resume(Some("Make notes".into()), Some("Make notes".into()), Vec::new());
        settle(&mut app);
        assert!(app.running());
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        // The step under way pulses in the side panel, which stays in view.
        crate::panes::set_open(&mut app, crate::panes::Pane::Side, false);
        let mut time = 0.0;
        let mut at_once = |app: &mut CraftApp, up: f32| {
            next_page(&ctx, app, &mut time, wheel(egui::pos2(600.0, 200.0), up));
            // Long enough for the wheel, the panes and the messages to come to rest.
            let waits: Vec<_> = (0..150).map(|_| next_page(&ctx, app, &mut time, Vec::new()).viewport_output[&egui::ViewportId::ROOT].repaint_delay).collect();
            waits[130..].iter().filter(|w| w.is_zero()).count()
        };
        assert_eq!(at_once(&mut app, 0.0), 20, "the card is in view");
        assert_eq!(at_once(&mut app, 3000.0), 0, "scrolled away from it");
        assert_eq!(at_once(&mut app, -9000.0), 20, "and back");
    }

    /// A message with a find match keeps a mark that isn't a tint, ticked or not, and one without
    /// has none.
    #[test]
    fn a_match_is_marked_on_a_ticked_message_too() {
        let d = tempfile::tempdir().unwrap();
        let ws = long_conversation(d.path(), 3);
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(ws.clone());
        settle_conversation(&mut app);
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        crate::find::open(&mut app, &ctx);
        app.state.keys.find.as_mut().unwrap().query = "Answer".into();
        let mut time = 0.0;
        for tick in [false, true] {
            if tick {
                let mut s = crate::selecting::Selecting::default();
                s.root = ws.root.clone();
                s.ticked = app.state.feed.entries().filter_map(|e| e.id.number()).collect();
                app.selecting = Some(s);
            }
            let mut shapes = Vec::new();
            for _ in 0..40 {
                shapes = next_page(&ctx, &mut app, &mut time, Vec::new()).shapes;
            }
            let ink = Tokens::get(&ctx).accent_ink;
            let bars: Vec<egui::Rect> = shapes
                .iter()
                .filter_map(|s| if let egui::Shape::Vec(parts) = &s.shape { Some(parts) } else { None })
                .flatten()
                .filter_map(|s| match s {
                    egui::Shape::Rect(r) if r.fill == ink && r.rect.height() > r.rect.width() * 4.0 => Some(r.rect),
                    _ => None,
                })
                .collect();
            // The bars level with the message that starts with `words`.
            let marks = |words: &str| {
                let said = shapes.iter().find_map(|s| match &s.shape {
                    egui::Shape::Text(t) if t.galley.text().starts_with(words) => Some(t.galley.rect.translate(t.pos.to_vec2())),
                    _ => None,
                });
                let said = said.unwrap_or_else(|| panic!("{words} is painted"));
                bars.iter().filter(|b| b.right() <= said.left() && b.y_range().contains(said.center().y)).count()
            };
            assert_eq!(marks("Answer 1"), 1, "ticked {tick}: a match");
            assert_eq!(marks("Request 1"), 0, "ticked {tick}: no match");
        }
    }

    /// Every kind of movement on the project page asks for its next frame at once until it is over,
    /// and then the page asks for none: a pane folding, the checkboxes sliding in, the conversation
    /// appearing, a run of work unfolding, "Needs you" sliding up.
    #[test]
    fn what_moves_on_the_project_page_draws_at_the_displays_rate_and_then_rests() {
        use crate::motion::Motion;
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Game", "Make a game", TargetRef::None).unwrap();
        let mut feed = craft_anything_engine::feed::load_for_write(&ws);
        feed.push(FeedItem::User(UserItem::Text("Add a map".into())));
        feed.push(FeedItem::Step { step: rebuild::Step::Build, text: "Building".into() });
        feed.push(FeedItem::Work { tools: vec![("write".into(), Some(true))], notes: Vec::new() });
        feed.push(FeedItem::Agent { text: "The map is in.".into(), streaming: false });
        craft_anything_engine::feed::save(&ws.root, &mut feed).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Experienced, true));
        app.open_workspace(ws.clone());
        settle_conversation(&mut app);
        let ctx = egui::Context::default();
        CraftApp::setup_context(&ctx);
        // Fine enough to tell "Needs you" sliding from the shorter fade of the message it is about.
        const STEP: f64 = 0.004;
        let mut time = 0.0;
        // How long the page asks for frames at once, from here on, in frames; then it asks for none.
        let mut moves = |app: &mut CraftApp| {
            let mut last = 0;
            for i in 1..=250 {
                time += STEP;
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(1360.0, 860.0)));
                let mut out = ctx.run_ui(egui::RawInput { screen_rect, time: Some(time), ..Default::default() }, |ui| app.show(ui));
                out.textures_delta.clear();
                // A frame asked for after that is a timer's (an approval's buttons wait half a
                // second) or a read's that finished behind the page.
                if out.viewport_output[&egui::ViewportId::ROOT].repaint_delay.is_zero() && last == i - 1 {
                    last = i;
                }
            }
            assert!(last < 125, "{last} frames in a row: it should have come to rest");
            last
        };
        let frames = |m: Motion| (f64::from(m.secs()) / STEP) as usize;
        assert!(moves(&mut app) >= frames(Motion::FeedItem), "the conversation appears");
        crate::panes::set_open(&mut app, crate::panes::Pane::Side, false);
        // What leaves takes less.
        let folding = (f64::from(Motion::Pane.leaving_secs()) / STEP) as usize;
        assert!(moves(&mut app) >= folding, "the side panel folds");
        crate::panes::set_open(&mut app, crate::panes::Pane::Side, true);
        assert!(moves(&mut app) >= frames(Motion::Pane), "the side panel shows");
        crate::panes::set_open(&mut app, crate::panes::Pane::Sidebar, false);
        assert!(moves(&mut app) >= folding, "the sidebar folds");
        crate::selecting::toggle(&mut app, &ctx);
        assert!(moves(&mut app) >= frames(Motion::Pane), "the checkboxes slide in");
        let step = app.state.feed.iter().position(|i| matches!(i, FeedItem::Step { .. })).unwrap();
        let (root, run) = (app.workspace.as_ref().unwrap().root.clone(), app.state.feed.id(step).unwrap());
        ctx.data_mut(|d| d.insert_temp(egui::Id::unique(("feed-work", &root, &run)), true));
        assert!(moves(&mut app) >= frames(Motion::Fold), "the work unfolds");
        let request = Request {
            id: "1".into(),
            kind: RequestKind::Approval,
            title: "Run a command: `npm test`".into(),
            detail: "npm test".into(),
            choices: vec![],
            allow_text: false,
            action: None,
            created_ms: 0,
        };
        app.state.feed.push(FeedItem::Ask { request, answer: None, submission: None });
        assert!(moves(&mut app) >= frames(Motion::Tray), "what needs the person slides up");
    }

    /// While a pane slides, its edge moves on every frame but the conversation is wrapped once, for
    /// the width it will have, and is measured as a whole only once the pane is there. The message
    /// at the top of the view keeps its place through all of it, also when the pane turns back half
    /// way, and with Reduce motion, when it is there at once.
    #[test]
    fn a_pane_slides_over_a_conversation_wrapped_once_that_keeps_its_place() {
        use crate::panes::Pane;
        use craft_anything_engine::settings::ReduceMotion;
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Game", "Make a game", TargetRef::None).unwrap();
        let mut feed = craft_anything_engine::feed::load_for_write(&ws);
        for i in 0..60 {
            // Of many lengths, so some take more lines in a narrower column.
            feed.push(FeedItem::User(UserItem::Text(format!("Request {i} {}", "word ".repeat(40 + i)))));
            feed.push(FeedItem::Agent { text: format!("Answer {i} {}", "word ".repeat(50 + i)), streaming: false });
        }
        craft_anything_engine::feed::save(&ws.root, &mut feed).unwrap();
        let sizes = [(1280.0, 820.0, Pane::Side), (1280.0, 820.0, Pane::Sidebar), (1000.0, 700.0, Pane::Sidebar)];
        for (w, h, pane, reduce) in sizes.into_iter().flat_map(|(w, h, pane)| [(w, h, pane, false), (w, h, pane, true)]) {
            let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Experienced, true));
            app.settings.reduce_motion = if reduce { ReduceMotion::On } else { ReduceMotion::Off };
            app.open_workspace(ws.clone());
            settle_conversation(&mut app);
            let all = app.state.feed.len();
            let ctx = egui::Context::default();
            CraftApp::setup_context(&ctx);
            let mut time = 0.0;
            // One frame: where the pane's tab is, the messages painted (first two words, the width
            // they were wrapped to, their top) and how many items were laid out for it.
            let mut frame = |app: &mut CraftApp, events: Vec<egui::Event>| {
                time += 0.01;
                ITEMS_LAID_OUT.with(|n| n.set(0));
                let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, Vec2::new(w, h)));
                let mut out = ctx.run_ui(egui::RawInput { screen_rect, time: Some(time), events, ..Default::default() }, |ui| app.show(ui));
                out.textures_delta.clear();
                let shown: Vec<(String, f32, f32)> = out
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        egui::Shape::Text(t) if t.galley.text().contains(" word ") => {
                            let name = t.galley.text().split(' ').take(2).collect::<Vec<_>>().join(" ");
                            Some((name, t.galley.job.wrap.max_width, t.pos.y))
                        }
                        _ => None,
                    })
                    .collect();
                let tab = ctx.read_response(egui::Id::unique(("pane-handle", pane))).unwrap().rect.left();
                (tab, shown, ITEMS_LAID_OUT.with(std::cell::Cell::get))
            };
            for _ in 0..80 {
                frame(&mut app, Vec::new());
            }
            let wheel = egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, 1500.0),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
                modifiers: egui::Modifiers::NONE,
            };
            frame(&mut app, vec![egui::Event::PointerMoved(egui::pos2(w / 2.0, h / 2.0)), wheel]);
            for _ in 0..80 {
                frame(&mut app, Vec::new());
            }
            frame(&mut app, vec![egui::Event::PointerGone]);
            // Folded, shown, then folded and shown again half way.
            for (open, frames) in [(false, 40), (true, 40), (false, 6), (true, 40)] {
                let case = format!("{w}x{h}, {pane:?}, reduced {reduce}, open {open}, {frames} frames");
                let (_, shown, _) = frame(&mut app, Vec::new());
                let at = app.feed_anchor.at.as_ref().and_then(|(id, _)| app.state.feed.position(id)).unwrap();
                let kept = message_actions::words(&app.state.feed[at]).unwrap().split(' ').take(2).collect::<Vec<_>>().join(" ");
                let find = |shown: &[(String, f32, f32)]| shown.iter().find(|(name, ..)| *name == kept).cloned();
                let (_, _, top) = find(&shown).unwrap_or_else(|| panic!("{case}: {kept} isn't in view: {shown:?}"));
                crate::panes::set_open(&mut app, pane, open);
                // The tab's place read after a frame can be the one it had on the frame before.
                let (mut tabs, mut widths, mut whole) = (Vec::new(), Vec::new(), Vec::new());
                for i in 0..frames {
                    let (tab, shown, laid_out) = frame(&mut app, Vec::new());
                    tabs.push(tab);
                    let (_, width, y) = find(&shown).unwrap_or_else(|| panic!("{case}, frame {i}: {kept} is out of view"));
                    widths.push(width);
                    assert!((y - top).abs() < 1.0, "{case}, frame {i}: {kept} went from {top} to {y}");
                    if laid_out >= all {
                        whole.push(i);
                        assert!(app.state.panes.page_to_be().is_none(), "{case}, frame {i}: the whole conversation is laid out while the pane slides");
                    }
                }
                tabs.dedup();
                assert_eq!(tabs.len() <= 2, reduce, "{case}: the pane moves over several frames, at once with Reduce motion: {tabs:?}");
                let rises = tabs.is_sorted() || tabs.iter().rev().is_sorted();
                assert!(rises, "{case}: it goes one way: {tabs:?}");
                widths.dedup();
                assert!(widths.len() <= 2, "{case}: wrapped to {widths:?}");
                assert!(whole.len() <= 1, "{case}: the whole conversation was laid out on frames {whole:?}");
            }
        }
    }

    #[test]
    fn automatically_forwarded_notes_keep_their_saved_identities() {
        use craft_anything_ai::{AiConfig, BackendConfig, BackendEntry, BackendKind};
        use craft_anything_platform::sync::Mutex;
        use std::sync::Arc;
        for opened in [true, false] {
            let d = tempfile::tempdir().unwrap();
            let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
            let engine = Arc::new(craft_anything_engine::Engine::new(craft_anything_engine::testing::session()));
            let mut app = crate::demo::app(engine);
            let backend =
                BackendConfig { name: "Agent".into(), kind: BackendKind::AgentCli, model: "claude-code".into(), base_url: None, ssh_host: None, enabled: true };
            app.backends = vec![backend.clone()];
            let mut cfg = AiConfig::default();
            cfg.upsert(BackendEntry { config: backend, options: Default::default() });
            app.hub.save_config(&cfg).unwrap();
            let fake = rebuild::StandIns::new();
            let mut start = fake.starter();
            let seen = Arc::new(Mutex::new(Vec::new()));
            let requests = seen.clone();
            app.runs = rebuild::RunSet::new(1).with_starter(Box::new(move |hub, ws, opts| {
                requests.lock().unwrap().push((opts.message.clone(), opts.carried_notes.clone()));
                start(hub, ws, opts)
            }));
            if opened {
                app.open_workspace(ws.clone());
            }
            app.runs.start(&app.hub, ws.clone(), RunOptions::default()).unwrap();
            let mut left = rebuild::notes::Left {
                text: "Make the header blue".into(),
                shown: "Use this blue".into(),
                pictures: vec![ws.root.join("blue.png")],
                added: None,
            };
            let id = app.runs.get(&ws.root).unwrap().add_note(left.text.clone(), left.shown.clone(), left.pictures.clone());
            left.added = Some(app.runs.get(&ws.root).unwrap().waiting().into_iter().find(|note| note.id == id).unwrap().added);
            fake.finish(&ws.root);
            app.poll_run();
            let seen = seen.lock().unwrap();
            assert_eq!(seen.len(), 2, "the waiting note starts a follow-up");
            assert_eq!(seen[1].0.as_deref(), Some(left.text.as_str()));
            assert_eq!(seen[1].1, [rebuild::notes::Carried { id, note: left }]);
        }
    }

    /// Counting again after a reset reads the new record but keeps a running build's clock.
    #[test]
    fn a_reset_keeps_a_running_builds_clock() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join(craft_anything_engine::workspace::USAGE_FILE), b"{ not json").unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let mut clock = crate::usage::ProjectClock::load(d.path());
        clock.saved_again(d.path(), true);
        app.usage.insert(d.path().to_path_buf(), clock);
        std::thread::sleep(std::time::Duration::from_millis(30));
        let before = app.usage[d.path()].elapsed();
        craft_anything_engine::workspace::ProjectUsage::reset(d.path()).unwrap();
        app.usage_reset(Ok(serde_json::json!({"project": d.path()})));
        let clock = &app.usage[d.path()];
        assert!(clock.working() && !clock.unreadable, "the new record is read");
        assert!(clock.elapsed() >= before, "the build's time so far isn't lost");
    }

    #[test]
    fn the_app_starts_with_the_persons_settings_while_the_engine_is_busy() {
        let engine = crate::demo::engine(craft_anything_engine::Mode::Beginner, true);
        engine.session().settings.deep_mode = true;
        let (held, release) = (std::sync::mpsc::channel(), std::sync::mpsc::channel::<()>());
        let busy = {
            let engine = engine.clone();
            std::thread::spawn(move || {
                let _lock = engine.session();
                let _ = held.0.send(());
                let _ = release.1.recv_timeout(std::time::Duration::from_millis(300));
            })
        };
        held.1.recv().unwrap();
        let app = crate::demo::app(engine);
        busy.join().unwrap();
        assert!(app.settings.deep_mode, "a busy engine at startup must not mean default settings");
        drop(release.0);
    }

    /// Send pressed while a picture is still being pasted: the message waits for it and goes with it,
    /// instead of going without it and leaving the picture for the next message.
    #[test]
    fn a_message_sent_while_a_picture_is_pasted_waits_for_it() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let root = ws.root.clone();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(ws);
        app.state.screen = Screen::Project;
        let shot = d.path().join("shot.png");
        std::fs::write(&shot, b"\x89PNG\r\n\x1a\n").unwrap();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (project, files) = (Some(root.clone()), vec![shot.clone()]);
        let job = app.jobs.spawn("Paste pictures", false, move |_| {
            let _ = wait.recv_timeout(std::time::Duration::from_secs(10));
            Ok(Done::Pasted { project, files, refused: None })
        });
        app.pending_paste = Some(PendingPaste { job, root, send: false, attached: false });
        // While it's read, it's the one paste: another Ctrl+V waits (`paste_pictures` checks this).
        assert!(app.pasting().is_some_and(|p| p.job == job));
        app.state.project_input = "Like this".into();
        app.send_message();
        assert_eq!(app.state.project_input, "Like this", "it waits for the picture");
        go.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.pending_paste.is_some() && std::time::Instant::now() < deadline {
            app.take_finished_jobs();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(app.state.project_input.is_empty() && app.state.project_attachments.is_empty(), "the message went");
        assert!(app.jobs.running().any(|j| j.title == "Attach pictures"), "with its picture");
        assert!(app.pasting().is_none(), "a next paste can start");
    }

    /// A video goes in the project's prompt box under its own limit: one over 100 MB is refused
    /// by name, one over a picture's 20 MB is attached, and the message goes with it.
    #[test]
    fn a_video_is_attached_up_to_100_mb_and_sent_with_the_message() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let root = ws.root.clone();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(ws);
        app.state.screen = Screen::Project;
        let wait = |app: &mut CraftApp, done: &dyn Fn(&CraftApp) -> bool| {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while !done(app) && std::time::Instant::now() < deadline {
                app.take_finished_jobs();
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        };
        let long = d.path().join("long.mov");
        std::fs::File::create(&long).unwrap().set_len(100 * 1024 * 1024 + 1).unwrap();
        app.attach(vec![long]);
        wait(&mut app, &|a| !a.state.toasts.is_empty());
        assert!(app.state.toasts.iter().any(|(t, error)| *error && t.contains("long.mov") && t.contains("videos up to 100 MB")), "{:?}", app.state.toasts);
        assert!(app.state.project_attachments.is_empty(), "a refused video isn't attached");

        let clip = d.path().join("bug.mp4");
        std::fs::File::create(&clip).unwrap().set_len(30 * 1024 * 1024).unwrap();
        let shot = d.path().join("shot.png");
        std::fs::write(&shot, b"\x89PNG\r\n\x1a\n").unwrap();
        app.attach(vec![clip.clone(), shot.clone()]);
        wait(&mut app, &|a| a.state.project_attachments.len() == 2);
        assert_eq!(app.state.project_attachments, vec![clip, shot], "a 30 MB video is within its limit");
        app.state.project_input = "It crashes here".into();
        app.send_message();
        let sent =
            |a: &CraftApp| a.state.feed.iter().any(|f| matches!(f, FeedItem::User(t) if t.text() == "It crashes here\n(1 picture and 1 video attached)"));
        wait(&mut app, &sent);
        assert!(sent(&app), "{:?}", app.state.feed);
        assert!(root.join("attachments/video-1.mp4").is_file(), "the video is kept in the project like a picture");
        assert!(root.join("attachments/picture-1.png").is_file());
    }

    /// Checking a Make picture finishes after the person opened a project: it still belongs to the
    /// Make draft, not the project.
    #[test]
    fn a_make_picture_checked_after_opening_a_project_stays_in_the_draft() {
        let pic = PathBuf::from("shot.png");
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.state.screen = Screen::Project;
        app.pictures_checked(vec![pic.clone()], None, PictureTarget::Make);
        assert_eq!(app.state.make.pictures, vec![pic]);
    }

    /// Taking a note back restores the pictures saved with it, even if they have since grown past
    /// the size a new attachment may be; sending checks the size again.
    #[test]
    fn a_taken_back_note_restores_its_saved_pictures_without_the_size_guard() {
        let d = tempfile::tempdir().unwrap();
        let big = d.path().join("big.png");
        std::fs::File::create(&big).unwrap().set_len(20 * 1024 * 1024 + 1).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.restore_attachments(vec![big.clone()]);
        assert_eq!(app.state.project_attachments, vec![big]);
    }

    /// Send waits for the picture-size checks for the prompt box; once they pass, the message
    /// goes with the picture instead of leaving it for the next message.
    #[test]
    fn sending_while_pictures_are_checked_waits_for_them() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(ws);
        app.state.screen = Screen::Project;
        let shot = d.path().join("shot.png");
        std::fs::write(&shot, b"\x89PNG\r\n\x1a\n").unwrap();
        app.attach(vec![shot]);
        app.state.project_input = "Like this".into();
        app.send_message();
        assert_eq!(app.state.project_input, "Like this", "it waits for the picture check");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app.state.feed.iter().any(|f| matches!(f, FeedItem::User(t) if t.text().contains("Like this") && t.text().contains("1 picture attached")))
            && std::time::Instant::now() < deadline
        {
            app.take_finished_jobs();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.state.feed.iter().any(|f| matches!(f, FeedItem::User(t) if t.text().contains("Like this") && t.text().contains("1 picture attached"))),
            "{:?}",
            app.state.feed
        );
    }

    /// A Send waiting on one project's checks is not sent in another project, and is not lost when
    /// that project is opened again.
    #[test]
    fn a_waiting_send_stays_with_its_project_when_another_opens() {
        let d = tempfile::tempdir().unwrap();
        let a = Workspace::create(&d.path().join("a"), "Alpha", "A notes app", TargetRef::None).unwrap();
        let b = Workspace::create(&d.path().join("b"), "Beta", "A notes app", TargetRef::None).unwrap();
        let ra = a.root.clone();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(a.clone());
        app.state.screen = Screen::Project;
        app.pending_attach_checks.insert(ra.clone(), 1);
        app.state.project_input = "For A".into();
        app.send_message();
        assert!(app.send_after_checks.contains(&ra));

        app.open_workspace(b.clone());
        app.state.project_input = "For B".into();
        app.send_message();
        assert_eq!(app.state.project_input, "", "B sends without waiting for A's check");
        let pic = d.path().join("shot.png");
        std::fs::write(&pic, b"\x89PNG\r\n\x1a\n").unwrap();
        app.pictures_checked(vec![pic], None, PictureTarget::Attach(Some(ra.clone())));
        assert!(app.send_after_checks.contains(&ra), "A's Send is kept");
        assert!(app.state.project_attachments.is_empty(), "B's box is untouched");

        app.open_workspace(a);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while !app.state.feed.iter().any(|f| matches!(f, FeedItem::User(t) if t.text().contains("For A") && t.text().contains("1 picture attached")))
            && std::time::Instant::now() < deadline
        {
            app.take_finished_jobs();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            app.state.feed.iter().any(|f| matches!(f, FeedItem::User(t) if t.text().contains("For A") && t.text().contains("1 picture attached"))),
            "{:?}",
            app.state.feed
        );
    }

    /// A refused picture clears Send's wait and leaves the message in the box.
    #[test]
    fn a_refused_picture_clears_the_waiting_send() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let root = ws.root.clone();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(ws);
        app.state.screen = Screen::Project;
        app.pending_attach_checks.insert(root.clone(), 1);
        app.state.project_input = "Like this".into();
        app.send_message();
        assert!(app.send_after_checks.contains(&root));
        app.pictures_checked(Vec::new(), Some("big.png".into()), PictureTarget::Attach(Some(root.clone())));
        assert!(!app.send_after_checks.contains(&root));
        assert_eq!(app.state.project_input, "Like this");
        assert!(app.state.project_attachments.is_empty());
    }

    /// Make Start waits for the Make size checks instead of starting without the pictures.
    #[test]
    fn make_start_waits_for_picture_checks() {
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.backends.push(craft_anything_ai::BackendConfig {
            name: "Claude Code".into(),
            kind: craft_anything_ai::BackendKind::AgentCli,
            model: "claude-code".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        });
        app.builder = Some("Claude Code".into());
        app.state.make.request = "A notes app".into();
        app.pending_make_checks = 1;
        app.start_make();
        assert!(app.start_after_pictures.is_some());
        assert!(app.creating.is_none(), "it doesn't create the project yet");
        app.pending_make_checks = 0;
        app.start_after_pictures = None;
    }

    /// The check finishing starts the draft Start was pressed for, not whatever is in Make now.
    #[test]
    fn make_start_fires_the_draft_it_deferred() {
        let d = tempfile::tempdir().unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.settings.projects_dir = Some(d.path().join("projects"));
        app.backends.push(craft_anything_ai::BackendConfig {
            name: "Claude Code".into(),
            kind: craft_anything_ai::BackendKind::AgentCli,
            model: "claude-code".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        });
        app.builder = Some("Claude Code".into());
        app.state.make.request = "A notes app".into();
        app.pending_make_checks = 1;
        app.start_make();
        assert!(app.start_after_pictures.is_some());
        let pic = d.path().join("shot.png");
        std::fs::write(&pic, b"\x89PNG\r\n\x1a\n").unwrap();
        app.pictures_checked(vec![pic], None, PictureTarget::Make);
        assert!(app.start_after_pictures.is_none());
        assert!(app.creating.is_some(), "it starts the retained draft");
    }

    /// Editing Make while Start waits cancels that Start; the new draft is not started.
    #[test]
    fn changing_the_make_draft_cancels_the_deferred_start() {
        let d = tempfile::tempdir().unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.settings.projects_dir = Some(d.path().join("projects"));
        app.backends.push(craft_anything_ai::BackendConfig {
            name: "Claude Code".into(),
            kind: craft_anything_ai::BackendKind::AgentCli,
            model: "claude-code".into(),
            base_url: None,
            ssh_host: None,
            enabled: true,
        });
        app.builder = Some("Claude Code".into());
        app.state.make.request = "A notes app".into();
        app.pending_make_checks = 1;
        app.start_make();
        app.state.make.request = "Something else".into();
        let pic = d.path().join("shot.png");
        std::fs::write(&pic, b"\x89PNG\r\n\x1a\n").unwrap();
        app.pictures_checked(vec![pic], None, PictureTarget::Make);
        assert!(app.start_after_pictures.is_none());
        assert!(app.creating.is_none(), "the changed draft isn't started");
    }

    /// A refused paste (over 20 MB) must not send the message waiting for it.
    #[test]
    fn a_refused_paste_does_not_send_the_waiting_message() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let root = ws.root.clone();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(ws);
        app.state.screen = Screen::Project;
        let big = d.path().join("big.png");
        std::fs::File::create(&big).unwrap().set_len(20 * 1024 * 1024 + 1).unwrap();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let (project, files) = (Some(root.clone()), vec![big]);
        let job = app.jobs.spawn("Paste pictures", false, move |_| {
            let _ = wait.recv_timeout(std::time::Duration::from_secs(10));
            Ok(Done::Pasted { project, files, refused: Some("big.png".into()) })
        });
        app.pending_paste = Some(PendingPaste { job, root, send: false, attached: false });
        app.state.project_input = "Like this".into();
        app.send_message();
        assert_eq!(app.state.project_input, "Like this", "it waits for the picture");
        go.send(()).unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while app.pending_paste.is_some() && std::time::Instant::now() < deadline {
            app.take_finished_jobs();
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(app.state.project_input, "Like this", "the refused picture leaves the message in the box");
        assert!(app.state.project_attachments.is_empty());
        assert!(app.pasting().is_none(), "a next paste can start");
        assert!(app.state.toasts.iter().any(|(t, error)| *error && t.contains("20 MB")), "{:?}", app.state.toasts);
        assert!(!app.jobs.running().any(|j| j.title == "Attach pictures"), "nothing was sent");
    }

    /// A paste read while the person went Home goes nowhere, though the project is still the
    /// open one: it would land in a prompt box nobody can see.
    #[test]
    fn a_paste_reaches_a_project_only_while_its_screen_shows() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let root = ws.root.clone();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        app.open_workspace(ws);
        let shot = vec![PathBuf::from("pasted-1.png")];
        app.state.screen = Screen::Home;
        app.pasted(Some(root.clone()), shot.clone(), None);
        assert!(app.state.project_attachments.is_empty());
        assert!(app.state.toasts.iter().any(|(t, error)| *error && t.contains("another screen")), "{:?}", app.state.toasts);
        app.state.screen = Screen::Project;
        app.pasted(Some(root), shot.clone(), None);
        assert_eq!(app.state.project_attachments, shot);
    }

    #[test]
    fn a_fix_that_names_a_command_offers_it() {
        let hint = craft_anything_ai::cli_agents::sign_in_hint("Not logged in").unwrap();
        assert_eq!(command_in(&hint), Some("claude auth login"));
        assert_eq!(command_in("Run `codex login` in a terminal."), Some("codex login"));
        for none in ["Try again later.", "Files go in `app/`.", "An `unclosed quote"] {
            assert_eq!(command_in(none), None, "{none}");
        }
    }

    #[test]
    fn events_fold_into_a_readable_feed() {
        let mut feed = Feed::new();
        let ev = |e| RunEvent::Agent(e);
        for e in [
            RunEvent::Step { step: Step::Build, text: "Building".into() },
            ev(AgentEvent::TextDelta { text: "Looking at ".into() }),
            ev(AgentEvent::TextDelta { text: "the page.".into() }),
            ev(AgentEvent::ToolStarted { call_id: "1".into(), tool: "Write".into(), input: serde_json::json!({}) }),
            ev(AgentEvent::ToolStarted { call_id: "2".into(), tool: "Bash".into(), input: serde_json::json!({}) }),
            ev(AgentEvent::ToolFinished { call_id: "1".into(), tool: "Write".into(), ok: true, summary: String::new(), evidence_id: None }),
            ev(AgentEvent::TextDelta { text: "Done.".into() }),
            RunEvent::Checked(CheckResult { similarity: Some(88.0), ..CheckResult::new(CheckResult::WEB_VISUAL, 1, true, "n") }),
            RunEvent::Finished { ok: true, message: "Ready".into(), paused: false },
        ] {
            apply(&mut feed, &e);
        }
        assert!(matches!(&feed[1], FeedItem::Agent { text, streaming: false } if text == "Looking at the page."));
        assert!(matches!(&feed[2], FeedItem::Work { tools, .. } if tools.len() == 2 && tools[0].1 == Some(true) && tools[1].1.is_none()));
        assert!(matches!(&feed[3], FeedItem::Agent { text, .. } if text == "Done."));
        assert!(matches!(&feed[4], FeedItem::Check(_)));
        assert_eq!(feed.len(), 5, "a successful finish adds nothing");
        apply(&mut feed, &ev(AgentEvent::Error { message: "x".into(), remediation: None, log: None }));
        apply(&mut feed, &RunEvent::Finished { ok: false, message: "x".into(), paused: false });
        assert_eq!(feed.iter().filter(|f| matches!(f, FeedItem::Error { .. })).count(), 1, "an explained failure isn't repeated");
        // A pause isn't a failure: a calm line, not an error card.
        apply(&mut feed, &RunEvent::Finished { ok: false, message: "Paused.".into(), paused: true });
        assert!(matches!(feed.last(), Some(FeedItem::Paused)));
        assert_eq!(feed.iter().filter(|f| matches!(f, FeedItem::Error { .. })).count(), 1, "a pause adds no error");
    }

    /// #2814: two checks of one round, and a retry's round after them, each get their own title.
    #[test]
    fn check_cards_in_one_round_have_different_titles() {
        let numbered = |check: &str, round, number| CheckResult { number, ..CheckResult::new(check, round, true, "n") };
        let compared = CheckResult { similarity: Some(88.0), ..numbered(CheckResult::WEB_VISUAL, 1, 2) };
        let cards = [numbered(CheckResult::BUILD, 1, 1), numbered("mechanics", 1, 2), numbered(CheckResult::BUILD, 2, 3)];
        let titles: Vec<String> = cards.iter().map(check_title).collect();
        assert_eq!(titles, ["Check 1", "Check 2", "Check 3"]);
        assert_eq!(check_title(&compared), "Check 2: about 88% like the original");
        // A result no manifest numbered keeps its round, as before.
        assert_eq!(check_title(&CheckResult::new(CheckResult::BUILD, 4, true, "n")), "Check 4");
    }

    /// #966: a newly created project appears in app.projects immediately so the sidebar lists it.
    #[test]
    fn created_project_appears_in_projects_list_immediately() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        assert!(app.projects.is_empty());
        app.created(ws.clone(), "A notes app".into(), "test-backend".into(), None, false, Feed::new());
        assert!(!app.projects.is_empty(), "project is added to app.projects immediately");
        assert_eq!(app.projects[0].root, ws.root);
    }

    /// #966: opening a project ensures it is listed in app.projects immediately.
    #[test]
    fn opening_project_adds_to_projects_list() {
        let d = tempfile::tempdir().unwrap();
        let ws = Workspace::create(d.path(), "Timer", "A timer app", TargetRef::None).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        assert!(app.projects.is_empty());
        app.open_workspace(ws.clone());
        assert!(!app.projects.is_empty(), "open project is listed in app.projects");
        assert_eq!(app.projects[0].root, ws.root);
    }

    /// An attached folder keeps its saved settings, and its typed request starts the run as a
    /// follow-up instead of being dropped.
    #[test]
    fn an_attached_project_starts_with_the_typed_request() {
        use craft_anything_ai::{AiConfig, BackendConfig, BackendEntry, BackendKind};
        let d = tempfile::tempdir().unwrap();
        let mut ws = Workspace::create(d.path(), "Notes", "A notes app", TargetRef::None).unwrap();
        ws.set_person(|m| {
            m.builder = Some("Local".into());
            m.asset_budget_usd = 42.0;
            m.generate_assets = true;
        })
        .unwrap();
        ws.manifest.stack = "Godot".into();
        ws.save().unwrap();
        let mut original = craft_anything_ai::rebuild::feed::load_for_write(&ws);
        original.clear();
        original.push(FeedItem::User(UserItem::Text("earlier message".into())));
        craft_anything_ai::rebuild::feed::save(&ws.root, &mut original).unwrap();
        let mut app = crate::demo::app(crate::demo::engine(craft_anything_engine::Mode::Beginner, true));
        let local = BackendConfig {
            name: "Local".into(),
            kind: BackendKind::OpenaiCompatible,
            model: "qwen3:8b".into(),
            // Nothing listens there: the run only has to start and write its feed.
            base_url: Some("http://127.0.0.1:0/v1".into()),
            ssh_host: None,
            enabled: true,
        };
        app.backends = vec![local.clone()];
        let mut cfg = AiConfig::default();
        cfg.upsert(BackendEntry { config: local, options: Default::default() });
        app.hub.save_config(&cfg).unwrap();
        // "Off" isn't a backend: the attached project must use the builder it saved instead.
        app.created(ws.clone(), "add a jump".into(), "Off".into(), None, true, feed::for_display(&ws));
        assert!(app.state.feed.iter().any(|i| matches!(i, FeedItem::User(u) if u.text() == "earlier message")), "the saved feed is kept: {:?}", app.state.feed);
        assert!(app.state.feed.iter().any(|i| matches!(i, FeedItem::User(u) if u.text() == "add a jump")), "the new request is appended: {:?}", app.state.feed);
        let saved_feed = craft_anything_ai::rebuild::feed::load(&ws);
        assert!(
            saved_feed.iter().any(|i| matches!(i, FeedItem::User(u) if u.text() == "add a jump")),
            "the run recorded the request in the feed: {saved_feed:?}"
        );
        let feed = app.runs.get_mut(&ws.root).expect("the run started").feed_now();
        assert!(feed.iter().any(|i| matches!(i, FeedItem::User(u) if u.text() == "add a jump")), "the typed request is the run's follow-up: {feed:?}");
        let saved = Workspace::open(&ws.root).unwrap().manifest;
        assert_eq!(saved.builder.as_deref(), Some("Local"), "the saved builder is kept");
        assert_eq!(saved.asset_budget_usd, 42.0, "the saved budget is kept");
        assert!(saved.generate_assets, "the saved asset setting is kept");
        assert_eq!(saved.stack, "Godot", "the saved stack is kept");
        app.runs.stop_all();
    }
}

#[cfg(test)]
mod one_line_tests {
    use super::one_line;

    /// #666: a header title is one short line; the first line of a note, cut at 90 characters.
    #[test]
    fn a_header_title_is_the_first_line_cut_short() {
        assert_eq!(one_line("  Reading the code  \nmore"), "Reading the code");
        assert_eq!(one_line("\n\nSecond\n"), "Second");
        assert_eq!(one_line(""), "");
        let long = "x".repeat(200);
        let cut = one_line(&long);
        assert_eq!(cut.chars().count(), 91, "90 characters and an ellipsis");
        assert!(cut.ends_with('…'));
        let spaced = format!("{} tail", "a".repeat(89));
        assert_eq!(one_line(&spaced), format!("{}…", "a".repeat(89)), "a cut never leaves a space before the ellipsis");
    }
}
