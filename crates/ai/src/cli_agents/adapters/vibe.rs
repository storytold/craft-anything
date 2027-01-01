//! The person's installed Mistral Vibe CLI, driven over ACP (`vibe-acp`). Sign-in stays in
//! `vibe --setup`; Craft Anything checks that an auth file exists and does not read it.
//!
//! Why ACP and not `vibe -p`: the print mode reads MCP servers only from the person's own
//! `~/.vibe/config.toml` (no flag or environment variable hands a run our tool server without
//! replacing `VIBE_HOME`, which would drop the person's sign-in and sessions), and a one-shot
//! process has no channel for approvals to come back to. Over ACP the message travels in the
//! session, our server is handed over in `session/new` (`mcpServers`), and tool approvals come
//! back as `session/request_permission`.
//!
//! Verified live against vibe-acp 3.2.9: `initialize` answers with `protocolVersion` 1 and
//! `agentInfo.name` `@mistralai/mistral-vibe`; `session/new` returns `configOptions` whose `model`
//! entry lists the available models (Vibe puts them there, not in ACP's `models` field, so the
//! catalogue reads `configOptions`); the session modes are `ask`, `accept-edits`, `smart-approve`
//! and `auto-approve`, and `session/set_config_option` sets `mode` and `model`.

use super::*;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Mistral Vibe's ACP-only adapter. `acp = false` or an SSH host fails closed: the plain runner
/// would open the interactive terminal interface, which has no approval channel back to Craft
/// Anything.
pub struct Vibe;

impl AgentAdapter for Vibe {
    fn ids(&self) -> &'static [&'static str] {
        // The ACP program is `vibe-acp`; a backend saved under `vibe` or `mistral-vibe` is this agent too.
        &["vibe", "mistral-vibe"]
    }

    fn args(&self, _cx: &ArgsCx) -> Vec<String> {
        // The native runner refuses `requires_acp` before it asks for arguments.
        Vec::new()
    }

    fn requires_acp(&self) -> bool {
        true
    }

    fn has_model_catalog(&self) -> bool {
        true
    }

    fn model_catalog(
        &self,
        config: &BackendConfig,
        options: &BackendOptions,
        directory: Option<&Path>,
        stop: &Stop,
    ) -> Result<Vec<models::AgentModel>, ToolError> {
        let metadata = super::super::acp_model_metadata(config, options, directory, stop)?;
        Ok(catalogue(&metadata))
    }

    /// Only the options are checked here: the model goes to `session/set_config_option`, and a
    /// name Vibe doesn't know fails there with its own message, so a catalogue that came back
    /// empty can't refuse a model Vibe would take. Thinking depth stays in Vibe's own settings, so
    /// an explicit thinking choice is refused rather than silently dropped.
    fn validate_model(&self, _config: &BackendConfig, options: &BackendOptions, _directory: Option<&Path>, stop: &Stop) -> Result<(), ToolError> {
        stop.check()?;
        self.validate_options(options)
    }

    fn plain_fallback(&self) -> bool {
        false
    }

    /// Questions reach [`validate_access`](Self::validate_access), which refuses them with a
    /// reason, rather than being turned away with no word about Vibe.
    fn answers_questions(&self) -> bool {
        true
    }

    fn model_in_use(&self, options: Option<&BackendOptions>) -> Option<String> {
        Some(chosen_model(options).unwrap_or_else(|| "Mistral Vibe default".into()))
    }

    fn model_choices(&self, config: &BackendConfig, options: &BackendOptions) -> Result<Vec<String>, ToolError> {
        Ok(self.model_catalog(config, options, None, &Stop::default())?.into_iter().map(|model| model.id).collect())
    }

    fn check_tool_server(&self, stop: &CancelToken) -> Result<(), ToolError> {
        cli_can_start(craft_anything_platform::self_cli_path().as_deref(), stop)
    }

    /// `vibe-acp` takes no startup flags: the model and mode go by `session/set_config_option`,
    /// and extra arguments could request blanket approval. None are passed, and
    /// [`validate_options`](Self::validate_options) refuses them.
    fn acp_options(&self, _options: &BackendOptions, _access: Access) -> Vec<String> {
        Vec::new()
    }

    fn validate_options(&self, options: &BackendOptions) -> Result<(), ToolError> {
        if !options.args.is_empty() {
            return Err(ToolError::invalid("Extra Mistral Vibe arguments could bypass Craft Anything's approval checks.")
                .with_remediation("Remove this backend's extra arguments. Set its program and model through the backend options instead."));
        }
        if options.cli_thinking.is_some() {
            return Err(ToolError::invalid("Mistral Vibe keeps its thinking depth in its own settings.")
                .with_remediation("Leave the thinking depth at the model default."));
        }
        Ok(())
    }

    /// Vibe's own reads don't ask permission in its default mode (`accept-edits` auto-approves
    /// file edits), and a saved permission can let it edit and run commands without a request,
    /// so Clean room, deep chat and questions promise limits it can't be held to. A deep build
    /// is allowed; the session mode is set to `ask` and permission requests go through
    /// Craft Anything. Previously saved tool permissions have not been verified in that mode.
    fn validate_access(&self, access: Access) -> Result<(), ToolError> {
        match access {
            Access::Build => Ok(()),
            Access::Analyse | Access::CleanRoomAnalyse | Access::CleanRoomBuild | Access::CleanRoomQuestion | Access::Question => Err(ToolError::invalid(
                "Mistral Vibe reads, and in its default mode edits, without asking, so a Clean room run, a deep chat, or a question can't hold it back.",
            )
            .with_remediation("Use a deep build. Craft Anything sets Vibe's `ask` mode; review saved permissions in Vibe before building.")),
        }
    }

    fn acp_session_config(&self, options: &BackendOptions) -> Vec<(String, String)> {
        let mut config = Vec::new();
        // Request `ask` rather than Vibe's default `accept-edits` mode; permission requests
        // are handled by the host. Previously saved permissions may affect this.
        config.push(("mode".into(), "ask".into()));
        if let Some(model) = chosen_model(Some(options)) {
            config.push(("model".into(), model));
        }
        config
    }

    fn sign_in_fix(&self) -> Option<String> {
        Some("Sign in with `vibe --setup` in a terminal, then try again. Mistral Vibe keeps the sign-in; Craft Anything never sees it.".into())
    }

    fn signed_in(&self, _program: &str) -> Option<bool> {
        auth_present(vibe_home(std::env::var_os("VIBE_HOME").as_deref(), dirs::home_dir().as_deref()))
    }
}

/// The model the backend names, trimmed; `None` keeps Vibe's own `active_model`.
fn chosen_model(options: Option<&BackendOptions>) -> Option<String> {
    options.and_then(|options| options.cli_model.as_deref()).map(str::trim).filter(|model| !model.is_empty()).map(str::to_string)
}

/// `VIBE_HOME` when that variable is set, otherwise `~/.vibe`: where Vibe keeps its sign-in,
/// settings and sessions.
fn vibe_home(vibe_home: Option<&OsStr>, user_home: Option<&Path>) -> Option<PathBuf> {
    match vibe_home {
        Some(home) if !home.is_empty() => Some(PathBuf::from(home)),
        _ => user_home.map(|home| home.join(".vibe")),
    }
}

/// `Some(true)` when an auth file exists in Vibe's home. Existence only: no file is opened.
/// Missing is unknown (`None`), not "signed out": an environment variable can authenticate with
/// no auth file, and the run reports an authentication problem itself.
fn auth_present(home: Option<PathBuf>) -> Option<bool> {
    let home = home?;
    // `auth_mechanism.json` for an OIDC sign-in, `api_key_scope.json` for an API key.
    (home.join("auth_mechanism.json").is_file() || home.join("api_key_scope.json").is_file()).then_some(true)
}

/// Vibe's models, from the `model` entry of the session's `configOptions` (Vibe lists them there,
/// not in ACP's `models` field), its current one included. Thinking isn't offered: Vibe keeps it
/// in its own settings, and `session/set_config_option` only applies `mode` and `model`.
fn catalogue(metadata: &super::super::acp::ModelMetadata) -> Vec<models::AgentModel> {
    let model_option = metadata.config_options.iter().find(|option| option.get("id").and_then(Value::as_str) == Some("model"));
    let mut ordered: Vec<String> = Vec::new();
    if let Some(option) = model_option {
        for entry in option.get("options").and_then(Value::as_array).into_iter().flatten() {
            let Some(id) = entry.get("value").and_then(Value::as_str).filter(|id| !id.is_empty()) else { continue };
            if !ordered.iter().any(|existing| existing == id) {
                ordered.push(id.to_string());
            }
        }
        if let Some(current) = option.get("currentValue").and_then(Value::as_str).filter(|id| !id.is_empty())
            && !ordered.iter().any(|existing| existing == current)
        {
            ordered.push(current.to_string());
        }
    }
    // Fall back to ACP's standard `models` field when `configOptions` has no model entry.
    if ordered.is_empty() {
        for id in metadata.models.iter().chain(std::iter::once(&metadata.current_model)) {
            if !id.is_empty() && !ordered.contains(id) {
                ordered.push(id.clone());
            }
        }
    }
    ordered.into_iter().map(|id| models::AgentModel { name: id.clone(), thinking: Vec::new(), id }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vibe_is_acp_only_and_registered() {
        let registry = AgentAdapters::built_in();
        let adapter = registry.for_agent("vibe");
        assert!(adapter.ids().contains(&"vibe"), "registered, not the plain adapter");
        assert!(registry.for_agent("mistral-vibe").ids().contains(&"vibe"), "the alternative name finds it too");
        assert!(adapter.requires_acp() && !adapter.plain_fallback() && adapter.answers_questions());
        assert!(adapter.has_model_catalog() && !adapter.supports_model_tuning());
        assert!(adapter.acp_trailing().is_empty());
        assert_eq!(super::super::acp::acp_args("vibe"), Some(&[][..]));
        assert!(super::super::acp::model_args("vibe", Some("mistral-large-4-0")).is_empty(), "the model goes by session option");
        assert!(super::super::acp::key_auth_method("vibe").is_none(), "its own sign-in, never a stored key");
        assert_eq!(super::super::program_for("vibe"), "vibe-acp");
        assert_eq!(super::super::display_for("vibe"), "Mistral Vibe");
        assert_eq!(super::super::program_for("mistral-vibe"), "vibe-acp");
        assert_eq!(super::super::display_for("mistral-vibe"), "Mistral Vibe");
        assert_eq!(super::super::super::selected_acp_args(adapter.as_ref(), "mistral-vibe", &BackendOptions::default()), Some(&[][..]));
        assert_eq!(Vibe.folder_var(), None);
    }

    #[test]
    fn nothing_before_acp_and_the_model_and_mode_go_by_session_option() {
        let defaults = BackendOptions::default();
        assert!(Vibe.acp_options(&defaults, Access::Build).is_empty());
        assert!(Vibe.acp_mode_options(&defaults, Access::Build).is_empty());
        // Every build requests ask mode rather than accepting the agent's default.
        assert_eq!(Vibe.acp_session_config(&defaults), [("mode".to_string(), "ask".to_string())]);
        assert_eq!(Vibe.model_in_use(None).as_deref(), Some("Mistral Vibe default"));
        let options = BackendOptions { cli_model: Some("  mistral-large-4-0  ".into()), args: vec!["--auto-approve".into()], ..Default::default() };
        // Saved extra arguments are refused and never copied in front of `acp`.
        let refused = Vibe.validate_options(&options).expect_err("extra arguments are refused");
        assert!(refused.message.contains("approval"), "{}", refused.message);
        assert!(Vibe.acp_options(&options, Access::Build).is_empty());
        assert_eq!(Vibe.acp_session_config(&options), [("mode".to_string(), "ask".to_string()), ("model".to_string(), "mistral-large-4-0".to_string())]);
        assert_eq!(Vibe.model_in_use(Some(&options)).as_deref(), Some("mistral-large-4-0"));
        let blank = BackendOptions { cli_model: Some("  ".into()), ..Default::default() };
        assert_eq!(Vibe.acp_session_config(&blank), [("mode".to_string(), "ask".to_string())]);
        assert!(Vibe.validate_options(&blank).is_ok());
        assert!(Vibe.validate_model(&vibe_config(), &blank, None, &Stop::default()).is_ok());
        let with_thinking = BackendOptions { cli_model: Some("mistral-large-4-0".into()), cli_thinking: Some(crate::Effort::High), ..Default::default() };
        let refused_thinking = Vibe.validate_model(&vibe_config(), &with_thinking, None, &Stop::default()).expect_err("unapplied thinking depth is refused");
        assert!(refused_thinking.message.contains("thinking"), "{}", refused_thinking.message);
        assert!(Vibe.validate_options(&with_thinking).is_err(), "a saved depth is also refused on the build path");
    }

    #[test]
    fn only_a_deep_build_is_allowed() {
        assert!(Vibe.validate_access(Access::Build).is_ok());
        for access in [Access::Analyse, Access::CleanRoomAnalyse, Access::CleanRoomBuild, Access::CleanRoomQuestion, Access::Question] {
            let error = Vibe.validate_access(access).expect_err("only a deep build");
            assert!(error.message.contains("Clean room") && error.message.contains("deep chat") && error.message.contains("question"), "{}", error.message);
            assert!(error.remediation.as_deref().is_some_and(|fix| fix.contains("deep build")));
        }
        let fix = Vibe.sign_in_fix().expect("a sign-in fix");
        assert!(fix.contains("vibe --setup") && fix.contains("never sees"), "{fix}");
    }

    #[test]
    fn the_vibe_home_follows_the_environment() {
        let home = Path::new("/home/u");
        assert_eq!(vibe_home(None, Some(home)), Some(PathBuf::from("/home/u/.vibe")));
        assert_eq!(vibe_home(Some(OsStr::new("")), Some(home)), Some(PathBuf::from("/home/u/.vibe")));
        assert_eq!(vibe_home(Some(OsStr::new("/x/vibe")), Some(home)), Some(PathBuf::from("/x/vibe")));
        assert_eq!(vibe_home(Some(OsStr::new("/x/vibe")), None), Some(PathBuf::from("/x/vibe")));
        assert_eq!(vibe_home(None, None), None);
    }

    #[test]
    fn a_saved_auth_file_counts_as_signed_in_and_anything_else_is_unknown() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(auth_present(Some(dir.path().to_path_buf())), None, "no auth file: unknown, not signed out");
        std::fs::write(dir.path().join("config.toml"), "").unwrap();
        assert_eq!(auth_present(Some(dir.path().to_path_buf())), None, "a config file isn't an auth file");
        std::fs::write(dir.path().join("auth_mechanism.json"), "{}").unwrap();
        assert_eq!(auth_present(Some(dir.path().to_path_buf())), Some(true));
        std::fs::remove_file(dir.path().join("auth_mechanism.json")).unwrap();
        std::fs::write(dir.path().join("api_key_scope.json"), "{}").unwrap();
        assert_eq!(auth_present(Some(dir.path().to_path_buf())), Some(true), "an API key file counts too");
        assert_eq!(auth_present(None), None);
    }

    #[test]
    fn the_catalogue_reads_models_from_config_options() {
        // Vibe lists models in the `model` config option, not in ACP's `models` field.
        let metadata = super::super::super::acp::ModelMetadata {
            models: Vec::new(),
            current_model: String::new(),
            config_options: vec![
                json!({"id":"mode","currentValue":"accept-edits","options":[{"value":"ask"},{"value":"accept-edits"}]}),
                json!({"id":"model","currentValue":"mistral-5-0-flash","options":[
                    {"value":"mistral-large-4-0","name":"Mistral Large 4","_meta":{"thinking_levels":["low","medium","high"]}},
                    {"value":"mistral-5-0-flash","name":"Mistral 5 Flash","_meta":{"thinking_levels":["low","high","max"]}},
                    {"value":"mistral-5-0-flash","name":"duplicate","_meta":{"thinking_levels":[]}}
                ]}),
            ],
        };
        let models = catalogue(&metadata);
        let ids: Vec<&str> = models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(ids, ["mistral-large-4-0", "mistral-5-0-flash"], "the current model is already in the list, duplicates skipped");
        assert!(models.iter().all(|m| m.thinking.is_empty()), "thinking depth stays in Vibe's own settings");

        // The current model is appended when the options don't list it.
        let metadata = super::super::super::acp::ModelMetadata {
            models: Vec::new(),
            current_model: String::new(),
            config_options: vec![json!({"id":"model","currentValue":"vibe-latest","options":[{"value":"mistral-large-4-0"}]})],
        };
        let ids: Vec<String> = catalogue(&metadata).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["mistral-large-4-0", "vibe-latest"]);

        // Fall back to ACP's standard `models` field when configOptions has no model entry.
        let metadata = super::super::super::acp::ModelMetadata {
            models: vec!["a".into(), "b".into()],
            current_model: "b".into(),
            config_options: vec![json!({"id":"mode","currentValue":"ask"})],
        };
        let ids: Vec<String> = catalogue(&metadata).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["a", "b"]);
    }

    fn vibe_config() -> BackendConfig {
        BackendConfig { name: "Mistral Vibe".into(), kind: crate::BackendKind::AgentCli, model: "vibe".into(), base_url: None, ssh_host: None, enabled: true }
    }

    /// A deep build of the Mistral Vibe backend, run with `program`.
    fn deep_build(program: &Path, cli_model: Option<&str>, inbox: &Path) -> CliSpec {
        let options = BackendOptions { command: Some(program.display().to_string()), cli_model: cli_model.map(str::to_string), ..Default::default() };
        let mut spec = CliSpec::new(vibe_config(), options, false, None);
        spec.deep = true;
        spec.project = inbox.parent().map(Path::to_path_buf);
        spec.builder = Some(super::super::super::Builder { investigation: None, inbox: inbox.to_path_buf() });
        spec
    }

    fn finish(c: &mut dyn Conversation) -> Vec<AgentEvent> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        let mut all = Vec::new();
        while !all.iter().any(|e| matches!(e, AgentEvent::TurnDone { .. })) {
            assert!(std::time::Instant::now() < deadline, "no TurnDone: {all:?}");
            all.extend(c.poll());
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        all
    }

    /// A stand-in `vibe-acp` answers ACP the way the real one does (verified against 3.2.9):
    /// `initialize` with `agentInfo`, `session/new` with `configOptions` (mode, agent, model),
    /// `session/set_config_option` for mode and model, then the turn. It records its arguments
    /// and every request.
    #[cfg(unix)]
    fn stand_in(dir: &Path) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let program = dir.join("vibe-acp");
        let script = r#"#!/bin/sh
d=$(dirname "$0")
printf '%s\n' "$@" > "$d/argv"
IFS= read -r line; printf '%s\n' "$line" >> "$d/requests"
echo '{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"audio":false,"embeddedContext":true},"mcpCapabilities":{"http":true,"sse":false},"sessionCapabilities":{"list":{},"delete":{},"fork":{},"resume":{},"close":{}}},"authMethods":[{"id":"browser-auth","name":"Sign in through Mistral AI Studio"}],"agentInfo":{"name":"@mistralai/mistral-vibe","title":"Mistral Vibe","version":"3.2.9"}}}'
IFS= read -r line; printf '%s\n' "$line" >> "$d/requests"
echo '{"jsonrpc":"2.0","id":2,"result":{"sessionId":"v-1","modes":{"currentModeId":"accept-edits","availableModes":[{"id":"ask","name":"Ask"},{"id":"accept-edits","name":"Accept Edits"},{"id":"auto-approve","name":"Auto Approve"}]},"configOptions":[{"id":"mode","currentValue":"accept-edits","options":[{"value":"ask"},{"value":"accept-edits"}]},{"id":"model","currentValue":"mistral-5-0-flash","options":[{"value":"mistral-large-4-0","_meta":{"thinking_levels":["low","medium","high"]}},{"value":"mistral-5-0-flash","_meta":{"thinking_levels":["low","high","max"]}}]}]}}'
IFS= read -r line; printf '%s\n' "$line" >> "$d/requests"
echo '{"jsonrpc":"2.0","id":3,"result":{"configOptions":[{"id":"mode","currentValue":"ask"},{"id":"model","currentValue":"mistral-5-0-flash"}]}}'
IFS= read -r line; printf '%s\n' "$line" >> "$d/requests"
echo '{"jsonrpc":"2.0","id":4,"result":{"configOptions":[{"id":"mode","currentValue":"ask"},{"id":"model","currentValue":"mistral-large-4-0"}]}}'
IFS= read -r line; printf '%s\n' "$line" >> "$d/requests"
echo '{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"v-1","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Built it."}}}}'
echo '{"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}'
"#;
        std::fs::write(&program, script).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    /// A deep build goes over ACP: `vibe-acp` with no arguments, the whole message in
    /// `session/prompt`, our server in `session/new`, and the mode set to `ask` plus the chosen
    /// model by `session/set_config_option` before the prompt.
    #[cfg(unix)]
    #[test]
    fn a_deep_build_runs_vibe_acp_with_our_server_and_the_message_in_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = dir.path().join("inbox");
        std::fs::create_dir_all(&inbox).unwrap();
        let program = stand_in(dir.path());
        let spec = deep_build(&program, Some("mistral-large-4-0"), &inbox);
        let mut c = super::super::super::acp_for(&spec).expect("Mistral Vibe goes over ACP by default");
        let long = format!("Build the page. {}", "x".repeat(40_000));
        c.send(&long);
        let events = finish(&mut c);
        assert!(!events.iter().any(|e| matches!(e, AgentEvent::Error { .. })), "{events:?}");
        assert!(events.iter().any(|e| matches!(e, AgentEvent::TextDelta { text } if text == "Built it.")), "{events:?}");

        assert_eq!(std::fs::read_to_string(dir.path().join("argv")).unwrap(), "\n", "vibe-acp takes no arguments");
        let requests: Vec<Value> = std::fs::read_to_string(dir.path().join("requests")).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        let methods: Vec<&str> = requests.iter().map(|r| r["method"].as_str().unwrap_or_default()).collect();
        assert_eq!(
            methods,
            ["initialize", "session/new", "session/set_config_option", "session/set_config_option", "session/prompt"],
            "mode then model are set before the prompt: {methods:?}"
        );
        let server = &requests[1]["params"]["mcpServers"][0];
        assert_eq!(server["name"], MCP_NAME);
        // The mode is set to `ask` first, then the model.
        assert_eq!(requests[2]["params"]["configId"], "mode");
        assert_eq!(requests[2]["params"]["value"], "ask");
        assert_eq!(requests[3]["params"]["configId"], "model");
        assert_eq!(requests[3]["params"]["value"], "mistral-large-4-0");
        let text = requests[4]["params"]["prompt"][0]["text"].as_str().unwrap();
        assert!(text.ends_with(&long), "the whole message reaches the session");
    }

    /// Off ACP (`acp = false`) there is no approval channel, so the run refuses before anything
    /// starts.
    #[test]
    fn without_acp_nothing_starts() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("vibe-acp-never-started");
        let mut off = deep_build(&program, None, dir.path());
        off.options.acp = Some(false);
        assert!(super::super::super::acp_for(&off).is_none());
        let mut c = CliConversation::new(off);
        c.send("Build the page.");
        let events = finish(&mut c);
        assert!(events.iter().any(|e| matches!(e, AgentEvent::Error { message, .. } if message.contains("requires a local ACP connection"))), "{events:?}");
        assert!(!program.exists());
    }
}
