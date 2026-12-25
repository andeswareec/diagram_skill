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

Install globally:

```bash
cargo install --path .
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
      "command": "projmap",
      "args": ["--mcp"]
    }
  }
}
```

The `scan_project` tool accepts:

- `root`: project directory, default `"."`
- `format`: `"json"`, `"mermaid"`, `"graphml"`, or `"dot"`
- `no_cache`: disable the incremental cache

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
