---
name: projmap
description: Analyze repository structure, architecture, dependencies and graph data with the projmap MCP server.
---

# Project map

Use the `projmap` MCP server before answering repository-wide architecture questions.

## Workflow

1. Use `scan_project` with the repository root.
2. Prefer JSON for analysis and Mermaid or DOT for diagrams.
3. Separate confirmed evidence from heuristics.
4. Report architecture, languages, stack, key modules and dependencies.
5. Mark architecture findings as low or medium confidence when the IR indicates that level.

