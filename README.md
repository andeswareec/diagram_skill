# projmap

`projmap` scans a local project and emits a structured project graph. It detects
languages and technologies, extracts symbols and imports with Tree-sitter, and
can report basic architecture patterns.

## Requirements

- Rust 1.100 or newer

## Build and run

```bash
cargo build --release
./target/release/projmap .
```

For a one-off build and run:

```bash
cargo run -- .
```

Run directly through npm/npx:

```bash
npx -y projmap-mcp --help
npx -y projmap-mcp --mcp
npx -y projmap-mcp --pretty .
```

Register the MCP server and create the `/diagram` command for an agent:

```bash
npx -y projmap-mcp install --npx --agent claude --project .
npx -y projmap-mcp install --npx --agent codex --project .
npx -y projmap-mcp install --npx --agent copilot --project .
npx -y projmap-mcp install --npx --agent antigravity --project .
npx -y projmap-mcp install --npx --agent all --project .
```

Use `--force` to replace an existing `projmap` entry. The installer also writes
agent skill instructions and prints the exact MCP/configuration and command paths.

Then reload the agent and run:

```text
/diagram
/diagram mermaid
/diagram dot src
/diagram graphml docs/architecture.graphml
```

## CLI

```text
projmap [ROOT] [OPTIONS]
```

Options:

- `--format <json|mermaid|graphml|dot>`
- `--pretty`
- `--output <FILE>`
- `--no-cache`
- `--mcp`

Examples:

```bash
projmap --pretty .
projmap --format mermaid --output project.mmd .
projmap --format graphml --output project.graphml .
projmap --format dot --output project.dot .
projmap --no-cache --format json .
```

## MCP over stdio

Start the server:

```bash
projmap --mcp
```

The server speaks newline-delimited JSON-RPC 2.0 and exposes:

- `ping`
- `scan_project`
- `resources/list` and `resources/read`
- `prompts/list` and `prompts/get`

Example MCP client configuration:

```json
{
  "mcpServers": {
    "projmap": {
      "command": "npx",
      "args": ["-y", "projmap-mcp", "--mcp"]
    }
  }
}
```

The `scan_project` tool accepts:

- `root`: project directory, default `"."`
- `format`: `"json"`, `"mermaid"`, `"graphml"`, or `"dot"`
- `no_cache`: disable the incremental cache

## Install as an MCP tool in agents

The MCP server is the portable integration for Claude, Codex, Copilot, Antigravity,
and compatible clients.

Recommended installation through npm/npx:

```bash
npx -y projmap-mcp --help
npx -y projmap-mcp install --npx --agent all --project .
```

Optional native installation with Cargo:

```bash
cargo install --git https://github.com/andeswareec/diagram_skill.git projmap
```

Confirm the installation and locate the binary:

```bash
projmap --help
command -v projmap
```

Use the absolute binary path in agent configuration when `projmap` is not in
the agent's `PATH`. For repository-local Claude Code configuration, this project
already includes `.mcp.json`.

Examples of MCP configuration:

```json
// Claude Code: .mcp.json
{
  "mcpServers": {
    "projmap": {
      "command": "npx",
      "args": ["-y", "projmap-mcp", "--mcp"]
    }
  }
}
```

```json
// VS Code/Copilot: .vscode/mcp.json
{
  "servers": {
    "projmap": {
      "type": "stdio",
      "command": "npx",
      "args": ["-y", "projmap-mcp", "--mcp"]
    }
  }
}
```

```toml
# Codex: ~/.codex/config.toml
[mcp_servers.projmap]
command = "projmap"
args = ["--mcp"]
```

Antigravity and other MCP-capable clients generally expose an MCP configuration
with an `mcpServers` entry. Add the same `command: "projmap"` and
`args: ["--mcp"]` configuration in that client's MCP settings. Restart the
agent after changing the configuration.

See [Agent installation guide](docs/agent-install.md) for Claude Desktop,
Claude Code, Codex, VS Code/Copilot, Antigravity and optional skill wrappers.

## Incremental cache

The syntax cache is stored outside the project under the user cache directory:
`$XDG_CACHE_HOME/projmap` or `~/.cache/projmap`. It can be disabled with
`--no-cache`.

## Quality

```bash
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-targets --all-features
cargo audit
```
