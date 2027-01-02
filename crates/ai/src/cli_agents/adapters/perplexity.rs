//! Perplexity CLI (`perplexity computer exec`), for Perplexity Pro, Max and Enterprise accounts.
//!
//! `computer exec` runs one turn headless and exits. `--json` streams its events one per line,
//! the message goes in on stdin (a long one passes Windows' command-line limit, #402), and
//! `--resume <thread_id>` continues the session in the next turn. A resumed session keeps its
//! model and device, so `--model` and `--device` go only to a new one.
//!
//! The agent itself runs in Perplexity's cloud; its tools run on the device the session is placed
//! on. `--device here` keeps a new session on this computer, in the project folder, whatever the
//! person's own default says. `--on-interaction deny` declines anything the session asks for
//! approval, and the session carries on: nobody is there to answer, and the run must not wait or
//! approve on the person's behalf.
//!
//! It takes only remote `https://` MCP servers, so it can't be given our tool server: it builds by
//! editing files, as Aider does. Its file access on the device isn't limited to its folder, so its
//! reads can't be checked and a Clean room run is refused, as are runs that may only read: it has
//! no mode that stops it editing. Sign-in stays in the CLI (`perplexity login`).
//!
//! Ending the `perplexity` process doesn't stop the turn in the cloud (only Ctrl-C and `--timeout`
//! ask the server), so a turn whose end never came is stopped with `computer session stop`.

use super::*;

pub struct Perplexity;

/// `exec` options that only a new session takes: `--resume` keeps the session's device, Project,
/// model and incognito setting, and refuses these.
const NEW_SESSION_VALUED: &[&str] = &["--model", "--effort", "--device", "--project"];
const NEW_SESSION_BARE: &[&str] = &["--no-project", "--incognito", "--gpu", "--no-gpu"];

/// `args` without the new-session options, for a resumed turn.
fn without_new_session_options(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let flag = a.split('=').next().unwrap_or_default();
        if NEW_SESSION_VALUED.contains(&a.as_str()) {
            it.next();
        } else if !(NEW_SESSION_BARE.contains(&a.as_str()) || (a.contains('=') && NEW_SESSION_VALUED.contains(&flag))) {
            out.push(a.clone());
        }
    }
    out
}

/// What a failed run's error `code` means, and what to tell the person. Only the documented codes
/// are matched, never the error's text.
fn failure_of(code: &str) -> Option<(FailureKind, &'static str)> {
    Some(match code {
        "sign_in_required" | "credentials_rejected" | "login_expired" => {
            (FailureKind::Authentication, "Sign in to the Perplexity CLI: run `perplexity login` in a terminal, then try again.")
        }
        "not_enabled" => {
            (FailureKind::Configuration, "This Perplexity account doesn't have the Perplexity CLI. It needs a Pro, Max or Enterprise plan with CLI access.")
        }
        "credits_exhausted" => {
            (FailureKind::Billing, "Perplexity is out of Computer credits or held by a spending limit. Only billing on perplexity.ai clears it.")
        }
        "update_required" => (FailureKind::Configuration, "This Perplexity CLI version is no longer served. Run `perplexity update`, then try again."),
        "rate_limited" => (FailureKind::RateLimited, "Perplexity is limiting requests. Try again in a while."),
        "auth_unavailable" | "service_unavailable" | "release_unavailable" => {
            (FailureKind::Transient, "Perplexity is temporarily unavailable. Try again in a while.")
        }
        _ => return None,
    })
}

impl AgentAdapter for Perplexity {
    fn ids(&self) -> &'static [&'static str] {
        &["perplexity"]
    }

    fn args(&self, cx: &ArgsCx) -> Vec<String> {
        // Extra arguments are `exec` flags (`--effort`, `--project`), so they go after the subcommand.
        let mut a: Vec<String> = ["computer", "exec"].map(String::from).into();
        match cx.resume {
            Some(_) => a.extend(without_new_session_options(&cx.options.args)),
            None => a.extend(cx.options.args.iter().cloned()),
        }
        a.extend(["--json", "--on-interaction", "deny"].map(String::from));
        match cx.resume {
            Some(r) => a.extend(["--resume".into(), r.to_string()]),
            None => {
                a.extend(["--device".into(), "here".into()]);
                if let Some(m) = cx.options.cli_model.as_deref().filter(|m| !m.trim().is_empty()) {
                    a.extend(["--model".into(), m.to_string()]);
                }
            }
        }
        a
    }

    fn prompt_on_stdin(&self) -> bool {
        true
    }

    /// It takes no separate system prompt, so the preamble goes in front of the message.
    fn stdin_text(&self, preamble: &str, prompt: &str) -> String {
        format!("{preamble}{prompt}")
    }

    fn required_flags(&self) -> (&'static [&'static str], &'static [&'static str]) {
        (&["computer", "exec", "--help"], &["--json", "--on-interaction", "--resume"])
    }

    /// Plain `perplexity <prompt>` opens its terminal interface instead of answering.
    fn plain_fallback(&self) -> bool {
        false
    }

    fn missing_flags_error(&self) -> Option<(&'static str, &'static str)> {
        Some((
            "This Perplexity CLI doesn't offer `computer exec --json`, which Craft Anything drives it with.",
            "Update it with `perplexity update`, then try again.",
        ))
    }

    fn validate_access(&self, access: Access) -> Result<(), ToolError> {
        match access {
            Access::Build => Ok(()),
            Access::CleanRoomAnalyse | Access::CleanRoomBuild | Access::CleanRoomQuestion => {
                Err(ToolError::invalid("The Perplexity CLI reads files on this computer without asking, so a Clean room run can't hold it back.")
                    .with_remediation("Use a deep build for the Perplexity CLI. Its reads aren't checked, so it can't be kept out of the original's files."))
            }
            Access::Analyse | Access::Question => {
                Err(ToolError::invalid("The Perplexity CLI has no mode that only reads, so it can't be kept from changing files here.")
                    .with_remediation("Use the Perplexity CLI for builds, or pick another agent for this."))
            }
        }
    }

    fn streams_json(&self) -> bool {
        true
    }

    fn expects_terminal_result(&self) -> bool {
        true
    }

    fn resumes(&self) -> bool {
        true
    }

    /// Its `--json` events: the session from `session.started`, tool steps and the answer from the
    /// transcript items (in their final form, `item.completed`), the end of the turn, and a failure
    /// by its `code`.
    fn parse(&self, p: &mut StreamParser, v: &Value) -> Vec<AgentEvent> {
        let mut out = Vec::new();
        let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
        match s(v, "type").as_str() {
            "session.started" => {
                if let Some(id) = v.get("thread_id").and_then(Value::as_str) {
                    p.session_id = Some(id.to_string());
                    // Until the turn's end arrives, it may still be running in the cloud.
                    p.run_session = Some(id.to_string());
                }
            }
            kind @ ("item.started" | "item.updated" | "item.completed") => {
                let Some(item) = v.get("item") else { return out };
                let id = s(item, "id");
                match s(item, "kind").as_str() {
                    "step" => {
                        let name = Some(s(item, "tool_name")).filter(|n| !n.is_empty()).unwrap_or_else(|| s(item, "title"));
                        if !p.tool_names.contains_key(&id) {
                            out.push(p.started(&id, &name, json!({"title": s(item, "title")})));
                        }
                        let status = s(item, "status");
                        if matches!(status.as_str(), "completed" | "failed" | "cancelled") {
                            out.push(p.finished(&id, status == "completed", &s(item, "title")));
                        }
                    }
                    "answer_markdown" if kind == "item.completed" => {
                        let text = s(item, "markdown");
                        if !text.is_empty() {
                            out.push(AgentEvent::TextDelta { text });
                        }
                    }
                    "note" | "update" if kind == "item.completed" => {
                        let text = s(item, "markdown");
                        if !text.trim().is_empty() {
                            out.push(AgentEvent::Status { text });
                        }
                    }
                    "notice" if kind == "item.completed" => out.push(AgentEvent::Status { text: format!("Perplexity: {}", s(item, "message")) }),
                    _ => {}
                }
            }
            "turn.completed" => {
                p.saw_result = true;
                p.run_session = None;
            }
            "turn.failed" => {
                let code = v.pointer("/error/code").and_then(Value::as_str).unwrap_or_default();
                let message = v.pointer("/error/message").and_then(Value::as_str).unwrap_or("the turn failed");
                let (kind, remediation) = failure_of(code).map_or((FailureKind::Unknown, None), |(k, r)| (k, Some(r.to_string())));
                p.failure = Some(TurnFailure::new(kind));
                p.run_session = None;
                out.push(AgentEvent::Error { message: format!("Perplexity: {message}"), remediation, log: None });
            }
            "turn.cancelled" => {
                p.run_session = None;
                out.push(AgentEvent::Error { message: "Perplexity: the turn was stopped.".into(), remediation: None, log: None });
            }
            "error" => {
                let code = s(v, "code");
                let message = Some(s(v, "error")).filter(|m| !m.is_empty()).unwrap_or_else(|| "the run failed".into());
                let (kind, remediation) = match failure_of(&code) {
                    Some((k, r)) => (k, Some(r.to_string())),
                    // Nothing can answer it here: `--on-interaction deny` already declined what it could.
                    None if code == "interaction_required" => (
                        FailureKind::Unknown,
                        Some(
                            "The session stopped to ask something only the person can answer. Open it on perplexity.ai to answer, then try again.".to_string(),
                        ),
                    ),
                    None if s(v, "recovery") == "sign_in" => {
                        (FailureKind::Authentication, Some(failure_of("sign_in_required").map(|(_, r)| r.to_string()).unwrap_or_default()))
                    }
                    None => (FailureKind::Unknown, None),
                };
                p.failure = Some(TurnFailure::new(kind));
                out.push(AgentEvent::Error { message: format!("Perplexity: {message}"), remediation, log: None });
            }
            _ => {}
        }
        out
    }

    /// A turn whose end never came (Stop, a time limit, a crash) may still run in the cloud:
    /// ask the server to stop it. The session itself is kept.
    fn discard_unfinished(&self, program: &str, id: &str, host: Option<&str>) -> Result<(), ToolError> {
        let on = host.map(|h| format!(" on {h}")).unwrap_or_default();
        let by_hand = format!("Stop it yourself{on} with `perplexity computer session stop {id} -y`, or on perplexity.ai.");
        // From the agent's output: one read as a flag would stop nothing, or something else.
        if id.is_empty() || id.starts_with('-') {
            return Err(ToolError::invalid(format!("Perplexity named its session {id:?}, which can't be passed to `perplexity computer session stop`."))
                .with_remediation(by_hand));
        }
        let args = ["computer", "session", "stop", id, "-y"].map(String::from);
        let proc = match host {
            Some(h) => Process::new("ssh").args(crate::ssh::ssh_line_args(h, super::opencode::remote_discard_command(program, &args))),
            None => self.process(program).args(args),
        };
        let out = proc.timeout(std::time::Duration::from_secs(30)).stdout_cap(64 * 1024).run().map_err(|e| e.with_remediation(by_hand.clone()))?;
        if out.success {
            return Ok(());
        }
        let code = out.code.map_or("no code".into(), |c| c.to_string());
        Err(ToolError::new(ErrorCode::ProgramFailed, format!("`perplexity computer session stop` exited with {code}")).with_remediation(by_hand))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(resume: Option<&str>, options: &BackendOptions) -> Vec<String> {
        let mcp = McpCommand { command: "craft-anything-cli".into(), args: vec!["mcp".into()], notes: None };
        Perplexity.args(&ArgsCx {
            options,
            prompt: "build it",
            preamble: "PRE ",
            mcp: &mcp,
            resume,
            builder: true,
            reads_checked: false,
            question: false,
            message_file: None,
            run_dir: None,
        })
    }

    /// A new session is placed on this computer with the chosen model; a resumed one keeps its own
    /// (it refuses new-session options), and the message never goes in argv.
    #[test]
    fn a_new_session_stays_on_this_computer_and_a_resumed_one_keeps_its_own() {
        let options = BackendOptions { cli_model: Some("sonar-max".into()), args: vec!["--effort".into(), "high".into()], ..Default::default() };
        let new = args(None, &options);
        assert_eq!(new[..4], ["computer", "exec", "--effort", "high"], "extra arguments are `exec` flags");
        assert!(new.windows(2).any(|w| w == ["--device", "here"]) && new.windows(2).any(|w| w == ["--model", "sonar-max"]), "{new:?}");
        assert!(new.windows(2).any(|w| w == ["--on-interaction", "deny"]), "nothing waits for an answer: {new:?}");
        let resumed = args(Some("thread-1"), &options);
        assert!(resumed.windows(2).any(|w| w == ["--resume", "thread-1"]), "{resumed:?}");
        assert!(!resumed.iter().any(|a| a == "--device" || a == "--model" || a == "--effort"), "new-session options aren't resent: {resumed:?}");
        let kept = without_new_session_options(&["--effort=high", "--incognito", "--usage", "--project", "p", "--verbose"].map(String::from));
        assert_eq!(kept, ["--usage", "--verbose"]);
        assert!(!new.iter().chain(&resumed).any(|a| a.contains("build it")), "the message goes on stdin");
        assert_eq!(Perplexity.stdin_text("PRE ", "build it"), "PRE build it");
    }

    /// Only a deep build runs: it can't be held to reading, nor kept out of the original's files.
    #[test]
    fn only_a_deep_build_runs() {
        assert!(Perplexity.validate_access(Access::Build).is_ok());
        for access in [Access::Analyse, Access::Question, Access::CleanRoomAnalyse, Access::CleanRoomBuild, Access::CleanRoomQuestion] {
            assert!(Perplexity.validate_access(access).is_err(), "{access:?}");
        }
    }

    #[test]
    fn its_event_stream_becomes_a_turn() {
        let mut p = StreamParser::new(Arc::new(Perplexity));
        let line = |p: &mut StreamParser, v: Value| p.line(&v.to_string());
        assert!(line(&mut p, json!({"schema_version":1,"seq":1,"type":"session.started","thread_id":"t-1","resumed":false,"target":"here"})).is_empty());
        assert_eq!(p.session_id.as_deref(), Some("t-1"));
        let step = |status: &str| json!({"schema_version":1,"type":"item.updated","turn_key":"k","item":{"id":"s1","kind":"step","title":"Run tests","tool_name":"shell","status":status}});
        assert!(matches!(line(&mut p, step("running")).as_slice(), [AgentEvent::ToolStarted { tool, .. }] if tool == "shell"));
        assert!(line(&mut p, step("running")).is_empty(), "started once");
        assert!(matches!(line(&mut p, step("failed")).as_slice(), [AgentEvent::ToolFinished { ok: false, .. }]));
        let answer = |kind: &str| json!({"schema_version":1,"type":kind,"item":{"id":"a1","kind":"answer_markdown","markdown":"Done."}});
        assert!(line(&mut p, answer("item.updated")).is_empty(), "only the final form is the answer");
        assert!(matches!(line(&mut p, answer("item.completed")).as_slice(), [AgentEvent::TextDelta { text }] if text == "Done."));
        assert!(!p.saw_result);
        assert!(line(&mut p, json!({"schema_version":1,"type":"turn.completed","turn_key":"k","status":"completed"})).is_empty());
        assert!(p.saw_result && p.failure.is_none());
        assert!(p.run_session.is_none(), "a finished turn needs no stop");
    }

    /// A turn cut off before its end is left marked for a stop; a flag-like id is refused.
    #[test]
    fn a_turn_cut_off_before_its_end_is_stopped_in_the_cloud() {
        let mut p = StreamParser::new(Arc::new(Perplexity));
        p.line(&json!({"type":"session.started","thread_id":"t-2"}).to_string());
        assert_eq!(p.run_session.as_deref(), Some("t-2"));
        p.line(&json!({"type":"turn.failed","status":"failed","error":null}).to_string());
        assert!(p.run_session.is_none(), "a failed turn has ended");
        let e = Perplexity.discard_unfinished("no-such-perplexity-here", "--all", None).unwrap_err();
        assert!(e.remediation.is_some_and(|r| r.contains("session stop")));
        assert!(Perplexity.discard_unfinished("no-such-perplexity-here", "t-2", None).is_err(), "a stop that can't run says so");
    }

    /// A failure is read by its code, never its text, and says how to fix it.
    #[test]
    fn a_failure_says_how_to_fix_it() {
        let mut p = StreamParser::new(Arc::new(Perplexity));
        let evs = p.line(&json!({"type":"error","error":"Sign in first","code":"sign_in_required","recovery":"sign_in"}).to_string());
        let [AgentEvent::Error { remediation: Some(fix), .. }] = evs.as_slice() else { panic!("{evs:?}") };
        assert!(fix.contains("perplexity login"), "{fix}");
        assert_eq!(p.failure.as_ref().map(|f| f.kind), Some(FailureKind::Authentication));

        let mut p = StreamParser::new(Arc::new(Perplexity));
        p.line(&json!({"type":"turn.failed","status":"failed","error":{"code":"credits_exhausted","message":"No credits"}}).to_string());
        assert_eq!(p.failure.as_ref().map(|f| f.kind), Some(FailureKind::Billing));
        assert!(!p.saw_result);
    }
}
