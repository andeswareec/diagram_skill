# Installing projmap in AI agents

`projmap` is an MCP server. It exposes tools, resources and prompts through
standard input/output. MCP is the recommended integration for Claude, Codex,
Copilot, Antigravity and other compatible agents.

## 1. Install the executable

Recommended: run directly with npm/npx:

```bash
npx -y projmap-mcp --help
npx -y projmap-mcp --mcp
```

Optional native installation:

```bash
cargo install --git https://github.com/andeswareec/diagram_skill.git projmap
```

Verify:

```bash
projmap --version
projmap --help
```

## Register the `/diagram` command

After installing the executable, register it with the target agent:

```bash
npx -y projmap-mcp install --npx --agent claude --project .
npx -y projmap-mcp install --npx --agent codex --project .
npx -y projmap-mcp install --npx --agent copilot --project .
npx -y projmap-mcp install --npx --agent antigravity --project .
npx -y projmap-mcp install --npx --agent all --project .
```

For a native Cargo installation, use:

```bash
projmap install --agent claude --project .
projmap install --agent codex --project .
projmap install --agent copilot --project .
projmap install --agent antigravity --project .
projmap install --agent all --project .
```

The command creates MCP configuration and an agent command/skill. Reload or
restart the agent after installation.

Use `/diagram` in the agent:

```text
/diagram
/diagram mermaid
/diagram dot src
/diagram graphml docs/architecture.graphml
```

Arguments:

- No arguments: scan the current repository and return Mermaid.
- First argument: `mermaid`, `json`, `graphml`, or `dot`.
- Optional directory: a project root to scan.
- Optional output path for file-oriented graph formats.

The installer uses `--force` to replace an existing `projmap` MCP entry:

```bash
projmap install --agent all --project . --force
```

If the agent cannot find `projmap`, use `command -v projmap` and put the absolute
path in its configuration.

## Claude Code

The repository includes `.mcp.json`:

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

Start Claude Code from the repository and approve the MCP server if prompted.
You can alternatively run `/mcp` and inspect the registered server.

## Claude Desktop

Add an entry to the Claude Desktop MCP configuration:

- macOS: `~/Library/Application Support/Claude/claude_desktop_config.json`
- Windows: `%APPDATA%\Claude\claude_desktop_config.json`
- Linux: `~/.config/Claude/claude_desktop_config.json`

```json
{
  "mcpServers": {
    "projmap": {
      "command": "/absolute/path/to/projmap",
      "args": ["--mcp"]
    }
  }
}
```

Restart Claude Desktop after editing the file.

## Codex

Add this to `~/.codex/config.toml`:

```toml
[mcp_servers.projmap]
command = "/absolute/path/to/projmap"
args = ["--mcp"]
```

If Codex supports project-local MCP configuration, use the same `projmap`
entry in that configuration file.

## VS Code and GitHub Copilot

Create `.vscode/mcp.json`:

```json
{
  "servers": {
    "projmap": {
      "type": "stdio",
      "command": "/absolute/path/to/projmap",
      "args": ["--mcp"]
    }
  }
}
```

Open the MCP server view or run the VS Code command to start/reload MCP servers,
then approve it if VS Code asks.

## Antigravity

Open Antigravity's MCP settings and add an MCP server named `projmap` with:

- Transport: `stdio`
- Command: `/absolute/path/to/projmap`
- Arguments: `--mcp`

If Antigravity exposes a JSON configuration, use this shape:

```json
{
  "mcpServers": {
    "projmap": {
      "command": "/absolute/path/to/projmap",
      "args": ["--mcp"]
    }
  }
}
```

Restart or reload the MCP connection after saving.

## Optional skill wrapper

MCP and skill are separate concepts:

- MCP provides tools, resources and prompts.
- A skill adds instructions, examples and workflow conventions.

For an agent that supports `SKILL.md`, create a skill directory containing:

```markdown
---
name: projmap
description: Analyze a repository with the projmap MCP server.
---

Use the `scan_project` tool to inspect the project directory.
Prefer JSON for analysis and Mermaid, DOT or GraphML for visualization.
Report evidence for detected architecture patterns and do not overstate
unclassified results.
```

Directory names vary by client:

| Agent | Typical skill location |
| --- | --- |
| Claude Code | `.claude/skills/projmap/SKILL.md` |
| Codex | `.agents/skills/projmap/SKILL.md` |
| Copilot Agent Skills | `.github/skills/projmap/SKILL.md` |
| Antigravity | Use the client skill or MCP UI if it does not expose a project skill folder |

## Available tools

- `ping`: verify the server.
- `scan_project`: scan a directory and return JSON or a graph format.

Example prompt:

```text
Scan this repository with projmap and summarize:
1. stack and languages,
2. architecture and detected patterns,
3. key modules,
4. major dependencies.
Use the evidence in the result and mark uncertain findings.
```
