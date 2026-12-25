---
mode: agent
description: Scan a project and generate a project diagram
---

Generate a project diagram using the `projmap` MCP server.

Arguments:
- `root` (optional): project directory to scan. Default: current repository.
- `format` (optional): `mermaid`, `json`, `graphml`, or `dot`. Default: `mermaid`.
- `no-cache` (optional): add `no_cache: true` to force a fresh analysis.

Use `scan_project`, summarize confirmed evidence, and prefer Mermaid or DOT for visual output.

