# Mistral Vibe as an AI backend

Craft Anything can run Mistral Vibe locally through ACP (`vibe-acp`, verified against 3.2.9).
Vibe owns its provider connections and sign-in. Set these up in Vibe on the computer where it
will run (`vibe --setup`).

**Why ACP and not `vibe -p`.** Vibe's print mode reads MCP servers only from the person's own
`~/.vibe/config.toml`; no flag or environment variable hands a run our tool server without
replacing `VIBE_HOME`, which would drop the person's sign-in and sessions. A one-shot process
also has no channel for approvals to come back to. Over ACP the message travels in the session,
our server is handed over in `session/new` (`mcpServers`), and tool approvals come back as
`session/request_permission`.

**Access.** Only a deep build is allowed. Vibe's own reads don't ask permission in its default
mode (`accept-edits` auto-approves file edits), and a saved permission can let it edit and run
commands without a request, so Clean room, deep chat and questions promise limits it can't be
held to. For a build the session mode is set to `ask` through `session/set_config_option`.
Craft Anything handles `session/request_permission` requests, but the effect of Vibe's saved
permissions in that mode has not been verified in a live build. Review Vibe's saved permissions
before starting a deep build; do not rely on the host to intercept every tool call.

**Models.** Vibe lists its models in the `model` entry of the session's `configOptions` (not in
ACP's `models` field). The catalogue reads them from there; the chosen model is applied with
`session/set_config_option` (`configId: "model"`). Thinking depth stays in Vibe's own settings.

**Sign-in.** Craft Anything checks that `auth_mechanism.json` (OIDC) or `api_key_scope.json`
(API key) exists in Vibe's home (`$VIBE_HOME`, else `~/.vibe`). It never opens the file. Missing
is unknown, not signed out: an environment variable can authenticate with no auth file, and the
run reports an authentication problem itself. Sign in with `vibe --setup` in a terminal.

## Desktop

1. Open **Settings → AI → Detect**, then add **Mistral Vibe**. Detection looks for `vibe-acp` on
   the search path.
2. If needed, choose the program's full path.
3. Under the backend, click **Change…** to load the models from that Vibe installation.
4. Choose a model, then **Apply**.

## CLI

```sh
craft-anything-cli ai add "Mistral Vibe" --kind agent_cli --model vibe
craft-anything-cli ai model "Mistral Vibe"
craft-anything-cli ai model "Mistral Vibe" mistral-large-4-0
craft-anything-cli ai model "Mistral Vibe" --default
```

The agent identity stays `model = "vibe"`; the program is `vibe-acp`. The optional model choice
is saved as `cli_model`:

```toml
[[ai.backends]]
name = "Mistral Vibe"
kind = "agent_cli"
model = "vibe"
cli_model = "mistral-large-4-0"
```

## Setup (MCP server registration)

`craft-anything-cli setup --client vibe` registers the Craft Anything MCP server in Vibe's
config (`$VIBE_HOME/config.toml`, else `~/.vibe/config.toml`). Vibe keeps servers in a
`[[mcp_servers]]` array of tables, each named by its `name` field:

```toml
[[mcp_servers]]
name = "craft-anything"
transport = "stdio"
command = "/path/to/craft-anything-cli"
args = ["mcp"]
```

Setup merges into an existing entry of ours (the person's extra fields and comments stay),
replaces a foreign entry named the same, and leaves other servers alone. Running it again
changes nothing. The same entry can be added by hand with
`vibe mcp add craft-anything --transport stdio --command /path/to/craft-anything-cli --arg mcp`.
