---
description: Scan a project and generate a project diagram
---

# /diagram

Generate a project diagram using the `projmap` MCP server.

Arguments:
- `root` (optional): project directory to scan. Default: current repository.
- `format` (optional): `mermaid`, `json`, `graphml`, or `dot`. Default: `mermaid`.
- `no-cache` (optional): add `no_cache: true` to force a fresh analysis.

Workflow:
1. Use `scan_project` with the requested root and format.
2. For a visual answer, prefer Mermaid or DOT.
3. Summarize confirmed stack, modules, dependencies and architecture evidence.
4. Mark uncertain architecture findings instead of presenting them as facts.
5. Link or return the generated graph in the final response.

If no arguments are provided, scan the current repository and return a Mermaid diagram.

