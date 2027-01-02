use craft_anything_ai::cli_agents::{Builder, CliConversation, CliSpec};
use craft_anything_ai::{AgentEvent, BackendConfig, BackendKind, BackendOptions, Conversation};
use std::error::Error;
use std::time::{Duration, Instant};

fn turn(c: &mut CliConversation, prompt: &str) -> Result<(String, bool), Box<dyn Error>> {
    c.send(prompt);
    let deadline = Instant::now() + Duration::from_secs(180);
    let mut text = String::new();
    let mut listed_targets = false;
    let mut target_call = None;
    let mut error = None;
    while Instant::now() < deadline {
        for event in c.poll() {
            match event {
                AgentEvent::TextDelta { text: delta } => text.push_str(&delta),
                AgentEvent::ToolStarted { call_id, tool, .. } => {
                    if tool.ends_with("core_targets_list") {
                        target_call = Some(call_id);
                    }
                }
                AgentEvent::ToolFinished { call_id, ok, .. } => {
                    if !ok {
                        c.stop();
                        return Err("MCP tool failed".into());
                    }
                    listed_targets |= target_call.as_deref() == Some(call_id.as_str());
                }
                AgentEvent::Error { message, .. } => error = Some(message),
                AgentEvent::TurnDone { .. } => {
                    return match error {
                        Some(message) => Err(message.into()),
                        None => Ok((text.trim().to_string(), listed_targets)),
                    };
                }
                _ => {}
            }
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    c.stop();
    Err("agent smoke check exceeded three minutes".into())
}

fn main() -> Result<(), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    let config =
        BackendConfig { name: "DeepSeek Harness".into(), kind: BackendKind::AgentCli, model: "dsh".into(), base_url: None, ssh_host: None, enabled: true };
    let options = BackendOptions { cli_model: std::env::args().nth(1), ..Default::default() };
    let mut spec = CliSpec::new(config, options, false, Some(dir.path().to_path_buf()));
    spec.builder = Some(Builder { investigation: None, inbox: dir.path().join("inbox") });
    spec.preamble = Some("This is a bounded adapter smoke check. Only perform the requested actions in the working folder. ".into());
    let mut c = CliConversation::new(spec.clone());

    let (reply, tool_ok) = turn(
        &mut c,
        "Remember the marker amber-dsh-47 in this conversation. Call Craft Anything's core_targets_list MCP tool. Create smoke.txt containing exactly amber-dsh-47 in the working folder. Do not use any other tools except those needed to create the file. Reply with exactly READY.",
    )?;
    if reply.lines().last() != Some("READY") || !tool_ok || std::fs::read_to_string(dir.path().join("smoke.txt"))?.trim() != "amber-dsh-47" {
        return Err("First turn did not verify MCP, file creation and the expected reply".into());
    }
    let saved = c.session_id().ok_or("DeepSeek Harness did not report a session id")?;
    println!("dsh: first turn session = {saved}");

    std::fs::remove_file(dir.path().join("smoke.txt"))?;
    let follow_up = "What marker did I ask you to remember? Use conversation memory only, without tools or reading files. Reply with only the marker.";
    let (second, _) = turn(&mut c, follow_up)?;
    if second != "amber-dsh-47" || c.session_id().as_deref() != Some(saved.as_str()) {
        return Err(format!("Second turn did not retain the session and marker: reply={second:?}, session={:?}", c.session_id()).into());
    }
    println!("dsh: second turn kept the marker and session");

    spec.resume = Some(saved.clone());
    drop(c);
    let mut reopened = CliConversation::new(spec);
    let (third, tool_ok) = turn(
        &mut reopened,
        "Call Craft Anything's core_targets_list MCP tool and create resumed.txt containing exactly amber-dsh-47 in the working folder. Reply with exactly amber-dsh-47.",
    )?;
    if third.lines().last() != Some("amber-dsh-47")
        || !tool_ok
        || reopened.session_id().as_deref() != Some(saved.as_str())
        || std::fs::read_to_string(dir.path().join("resumed.txt"))?.trim() != "amber-dsh-47"
    {
        return Err("A reopened conversation did not retain the session or MCP tools".into());
    }
    println!("dsh: reopened conversation kept the session and MCP tools");
    Ok(())
}
