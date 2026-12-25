use clap::{Parser, Subcommand, ValueEnum};
use ignore::WalkBuilder;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    io::{self, BufRead, Write},
    path::{Path, PathBuf},
    process::exit,
};
use tree_sitter::{Language, Node, Parser as TreeSitterParser};

#[derive(Clone, Copy, Debug, ValueEnum)]
enum OutputFormat {
    Json,
    Mermaid,
    Graphml,
    Dot,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
enum Agent {
    Claude,
    Codex,
    Copilot,
    Antigravity,
    All,
}

#[derive(Debug, Parser)]
struct InstallArgs {
    /// Agent or family of agents to configure
    #[arg(long, value_enum, default_value = "all")]
    agent: Agent,

    /// Project directory for local agent configuration
    #[arg(long, default_value = ".")]
    project: PathBuf,

    /// Replace an existing projmap configuration
    #[arg(long)]
    force: bool,

    /// Register the package through npx instead of an absolute Rust binary
    #[arg(long)]
    npx: bool,
}

#[derive(Debug, Subcommand)]
enum CliCommand {
    /// Register projmap MCP and skill files with an agent
    Install(InstallArgs),
}

#[derive(Debug, Parser)]
#[command(
    name = "projmap",
    version,
    about = "Generates a project graph from source code"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<CliCommand>,

    /// Project directory to analyze
    #[arg(default_value = ".")]
    root: PathBuf,

    /// Output format
    #[arg(short, long, value_enum, default_value = "json")]
    format: OutputFormat,

    /// Write the result to a file instead of stdout
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Pretty-print JSON output
    #[arg(long)]
    pretty: bool,

    /// Disable reading and writing the incremental analysis cache
    #[arg(long)]
    no_cache: bool,

    /// Run a JSON-RPC MCP server over stdin/stdout
    #[arg(long)]
    mcp: bool,
}

#[derive(Default)]
struct SyntaxAnalysis {
    imports: Vec<String>,
    symbols: Vec<(String, String, u32, u32)>,
}

fn node_text(node: Node<'_>, source: &str) -> String {
    node.utf8_text(source.as_bytes())
        .unwrap_or("")
        .trim()
        .to_string()
}

fn child_name(node: Node<'_>, source: &str) -> Option<String> {
    node.child_by_field_name("name")
        .map(|child| node_text(child, source))
        .filter(|name| !name.is_empty())
}

fn language_for_tree_sitter(ext: &str) -> Option<Language> {
    match ext {
        "rs" => Some(tree_sitter_rust::LANGUAGE.into()),
        "py" => Some(tree_sitter_python::LANGUAGE.into()),
        "js" | "jsx" | "mjs" | "cjs" => Some(tree_sitter_javascript::LANGUAGE.into()),
        "ts" | "tsx" => Some(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into()),
        "go" => Some(tree_sitter_go::LANGUAGE.into()),
        _ => None,
    }
}

fn syntax_kind(ext: &str, node_kind: &str) -> Option<&'static str> {
    match (ext, node_kind) {
        ("rs", "function_item") => Some("function"),
        ("rs", "struct_item") => Some("struct"),
        ("rs", "enum_item") => Some("enum"),
        ("rs", "trait_item") => Some("trait"),
        ("rs", "impl_item") => Some("impl"),
        ("rs", "mod_item") => Some("module"),
        ("py", "function_definition") => Some("function"),
        ("py", "class_definition") => Some("class"),
        ("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx", "function_declaration") => Some("function"),
        ("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx", "class_declaration") => Some("class"),
        ("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx", "method_definition") => Some("method"),
        ("go", "function_declaration") => Some("function"),
        ("go", "method_declaration") => Some("method"),
        ("go", "type_declaration") => Some("type"),
        _ => None,
    }
}

fn import_kind(ext: &str, node_kind: &str) -> bool {
    match ext {
        "rs" => matches!(node_kind, "use_declaration"),
        "py" => matches!(node_kind, "import_from_statement" | "import_statement"),
        "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" => {
            matches!(node_kind, "import_statement" | "export_statement")
        }
        "go" => matches!(node_kind, "import_spec"),
        _ => false,
    }
}

fn analyze_syntax(ext: &str, source: &str) -> Option<SyntaxAnalysis> {
    let language = language_for_tree_sitter(ext)?;
    let mut parser = TreeSitterParser::new();
    parser.set_language(&language).ok()?;
    let tree = parser.parse(source, None)?;
    let mut cursor = tree.walk();
    let mut pending = vec![tree.root_node()];
    let mut result = SyntaxAnalysis::default();

    while let Some(node) = pending.pop() {
        let kind = node.kind();
        if import_kind(ext, kind) {
            let text = node_text(node, source);
            if !text.is_empty() {
                result.imports.push(text);
            }
        }
        if let (Some(symbol_kind), Some(name)) = (syntax_kind(ext, kind), child_name(node, source))
        {
            result.symbols.push((
                name,
                symbol_kind.to_string(),
                node.start_position().row as u32 + 1,
                node.end_position().row as u32 + 1,
            ));
        }
        cursor.reset(node);
        for child in node.named_children(&mut cursor) {
            pending.push(child);
        }
    }

    result.imports.sort();
    result.imports.dedup();
    result.symbols.sort_by(|a, b| (a.2, &a.0).cmp(&(b.2, &b.0)));
    Some(result)
}

fn syntax_import_specs(ext: &str, statements: &[String]) -> Vec<String> {
    let mut specs = BTreeSet::new();
    for statement in statements {
        match ext {
            "rs" => {
                if let Some(path) = statement
                    .strip_prefix("use ")
                    .and_then(|text| text.strip_suffix(';'))
                {
                    let path = path.trim();
                    if path.starts_with("crate::")
                        || path.starts_with("self::")
                        || path.starts_with("super::")
                    {
                        specs.insert(path.to_string());
                    } else {
                        specs.insert(path.split("::").next().unwrap_or(path).to_string());
                    }
                }
            }
            "py" => {
                if let Some(path) = statement.strip_prefix("from ") {
                    if let Some(module) = path.split_whitespace().next() {
                        specs.insert(module.to_string());
                    }
                } else if let Some(path) = statement.strip_prefix("import ") {
                    for module in path.split(',') {
                        specs.insert(module.trim().split('.').next().unwrap_or("").to_string());
                    }
                }
            }
            "js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" => {
                for quote in ['"', '\''] {
                    let mut rest = statement.as_str();
                    while let Some(start) = rest.find(quote) {
                        rest = &rest[start + quote.len_utf8()..];
                        if let Some(end) = rest.find(quote) {
                            let spec = rest[..end].trim();
                            if !spec.is_empty() {
                                specs.insert(spec.to_string());
                            }
                            rest = &rest[end + quote.len_utf8()..];
                        } else {
                            break;
                        }
                    }
                }
            }
            "go" => {
                let spec = statement.trim().trim_matches(|c| c == '"' || c == '`');
                if !spec.is_empty() {
                    specs.insert(spec.to_string());
                }
            }
            _ => {}
        }
    }
    specs.into_iter().collect()
}

/// Manifest or config file name -> the technology it proves.
fn tech_for(name: &str) -> Option<&'static str> {
    Some(match name {
        "Cargo.toml" => "Rust",
        "go.mod" => "Go",
        "package.json" => "Node.js",
        "tsconfig.json" => "TypeScript",
        "pyproject.toml" | "requirements.txt" | "setup.py" | "Pipfile" => "Python",
        "pom.xml" => "Maven",
        "build.gradle" | "build.gradle.kts" => "Gradle",
        "composer.json" => "PHP",
        "Gemfile" => "Ruby",
        "pubspec.yaml" => "Dart",
        "Dockerfile" => "Docker",
        "docker-compose.yml" | "docker-compose.yaml" | "compose.yml" | "compose.yaml" => {
            "Docker Compose"
        }
        _ if name.ends_with(".csproj") || name.ends_with(".sln") => ".NET",
        _ if name.ends_with(".tf") => "Terraform",
        _ => return None,
    })
}

fn lang_for(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "rs" => "Rust",
        "go" => "Go",
        "py" => "Python",
        "js" | "jsx" | "mjs" | "cjs" => "JavaScript",
        "ts" | "tsx" => "TypeScript",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "cs" => "C#",
        "rb" => "Ruby",
        "php" => "PHP",
        "c" | "h" => "C",
        "cpp" | "cc" | "hpp" => "C++",
        "swift" => "Swift",
        "dart" => "Dart",
        "sql" => "SQL",
        "sh" => "Shell",
        "html" => "HTML",
        "css" | "scss" => "CSS",
        "vue" => "Vue",
        "svelte" => "Svelte",
        _ => return None,
    })
}

// shortcut: frameworks are detected only from package.json, add other manifests when a project needs them
const JS_FRAMEWORKS: &[(&str, &str)] = &[
    ("react", "React"),
    ("next", "Next.js"),
    ("vue", "Vue"),
    ("@angular/core", "Angular"),
    ("svelte", "Svelte"),
    ("express", "Express"),
    ("@nestjs/core", "NestJS"),
];

fn js_frameworks(pkg: &Value) -> Vec<&'static str> {
    JS_FRAMEWORKS
        .iter()
        .filter(|(dep, _)| {
            ["dependencies", "devDependencies"]
                .iter()
                .any(|k| pkg[*k].get(*dep).is_some())
        })
        .map(|(_, name)| *name)
        .collect()
}

fn manifest_dependencies(name: &str, content: &str) -> Vec<String> {
    if name == "package.json" {
        return serde_json::from_str::<Value>(content)
            .ok()
            .and_then(|pkg| pkg.as_object().cloned())
            .map(|pkg| {
                ["dependencies", "devDependencies", "optionalDependencies"]
                    .iter()
                    .filter_map(|key| pkg.get(*key)?.as_object())
                    .flat_map(|deps| deps.keys().cloned())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect()
            })
            .unwrap_or_default();
    }

    if name == "Cargo.toml" {
        let mut deps = Vec::new();
        let mut in_dep_section = false;
        for line in content.lines() {
            let line = line.trim();
            if line.starts_with('[') {
                in_dep_section = matches!(
                    line,
                    "[dependencies]" | "[dev-dependencies]" | "[build-dependencies]"
                );
                continue;
            }
            if in_dep_section
                && let Some(dep) = line
                    .split('=')
                    .next()
                    .map(str::trim)
                    .filter(|v| !v.is_empty())
            {
                deps.push(dep.trim_matches('"').trim_matches('\'').to_string());
            }
        }
        return deps;
    }

    if name == "go.mod" {
        let mut deps = Vec::new();
        let mut in_require = false;
        for line in content.lines().map(str::trim) {
            if line == "require (" {
                in_require = true;
                continue;
            }
            if in_require && line == ")" {
                in_require = false;
                continue;
            }
            if let Some(requirement) = line.strip_prefix("require ") {
                deps.push(
                    requirement
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_string(),
                );
            } else if in_require && let Some(dep) = line.split_whitespace().next() {
                deps.push(dep.to_string());
            }
        }
        return deps.into_iter().filter(|dep| !dep.is_empty()).collect();
    }

    if matches!(name, "pyproject.toml" | "requirements.txt") {
        return content
            .lines()
            .filter_map(|line| {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') || line.starts_with('[') {
                    return None;
                }
                let dep = line
                    .split(&['<', '>', '=', '~', '!', '['][..])
                    .next()
                    .unwrap_or("")
                    .trim();
                (!dep.is_empty()).then(|| dep.to_string())
            })
            .collect();
    }

    Vec::new()
}

fn imports_for(ext: Option<&str>, content: &str) -> Vec<String> {
    let mut imports = BTreeSet::new();
    for line in content.lines().map(str::trim) {
        match ext {
            Some("rs") => {
                if let Some(rest) = line.strip_prefix("use ")
                    && let Some(path) = rest.split(';').next()
                {
                    let path = path.trim();
                    if !path.starts_with("crate::")
                        && !path.starts_with("self::")
                        && !path.starts_with("super::")
                    {
                        imports.insert(path.to_string());
                    }
                }
            }
            Some("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "vue") => {
                for marker in ["from ", "import ", "require("] {
                    if let Some(pos) = line.find(marker) {
                        let rest = &line[pos + marker.len()..];
                        if let Some(value) = rest
                            .split(['"', '\'', '(', ')', ';'])
                            .find(|value| value.starts_with('.') || value.contains('/'))
                        {
                            imports.insert(
                                value
                                    .trim_matches([' ', '[', '{', '}', ']', '*'])
                                    .to_string(),
                            );
                        }
                    }
                }
            }
            Some("py") => {
                if let Some(rest) = line.strip_prefix("from ") {
                    imports.insert(rest.split_whitespace().next().unwrap_or("").to_string());
                } else if let Some(rest) = line.strip_prefix("import ") {
                    imports.insert(rest.split(&[',', ' '][..]).next().unwrap_or("").to_string());
                }
            }
            Some("go") => {
                if line.starts_with("\"") && line.ends_with("\"") {
                    imports.insert(line.trim_matches('"').to_string());
                } else if line.starts_with("`") && line.ends_with("`") {
                    imports.insert(line.trim_matches('`').to_string());
                }
            }
            _ => {}
        }
    }
    imports.into_iter().collect()
}

fn resolve_relative_import(
    source: &Path,
    spec: &str,
    root: &Path,
    known: &BTreeSet<String>,
) -> Option<String> {
    let mut targets = Vec::new();
    let base = source.parent().unwrap_or(Path::new(""));

    if let Some(rest) = spec.strip_prefix("crate::") {
        let rest = rest.trim_start_matches('{').trim_end_matches('}');
        let parts = rest.split("::").collect::<Vec<_>>();
        for end in (1..=parts.len()).rev() {
            targets.push(root.join("src").join(parts[..end].join("/")));
        }
    } else if let Some(rest) = spec.strip_prefix("self::") {
        let rest = rest.replace("::", "/");
        targets.push(base.join(rest));
    } else if let Some(rest) = spec.strip_prefix("super::") {
        let target_base = base.parent().unwrap_or(Path::new(""));
        let rest = rest.replace("::", "/");
        targets.push(target_base.join(rest));
    } else if spec.starts_with('.') {
        let mut target = base.to_path_buf();
        let leading_dots = spec.bytes().take_while(|byte| *byte == b'.').count();
        for _ in 0..leading_dots.saturating_sub(1) {
            target = target.parent().unwrap_or(Path::new("")).to_path_buf();
        }
        let module = spec.trim_start_matches('.').trim_start_matches('/');
        if !module.is_empty() {
            target = target.join(module.replace(['.', '/'], "/"));
        }
        targets.push(target);
    } else {
        return None;
    }

    for target in targets {
        let candidates = [
            target.clone(),
            target.with_extension("rs"),
            target.with_extension("js"),
            target.with_extension("jsx"),
            target.with_extension("ts"),
            target.with_extension("tsx"),
            target.with_extension("py"),
            target.join("index.js"),
            target.join("index.ts"),
            target.join("index.tsx"),
            target.join("__init__.py"),
            target.join("mod.rs"),
        ];
        if let Some(candidate) = candidates.into_iter().find_map(|candidate| {
            candidate
                .strip_prefix(root)
                .ok()
                .map(|path| path.to_string_lossy().replace('\\', "/"))
                .filter(|id| known.contains(id))
        }) {
            return Some(candidate);
        }
    }
    None
}

fn analyze_architecture(nodes: &[Value]) -> Value {
    let mut evidence = BTreeMap::<String, BTreeSet<String>>::new();
    let mut score = BTreeMap::<String, u32>::new();
    let mut layers = BTreeSet::new();

    for node in nodes {
        let id = node["id"].as_str().unwrap_or("").to_lowercase();
        let name = node["name"].as_str().unwrap_or(&id).to_lowercase();
        let symbol_kind = node["symbol_kind"].as_str().unwrap_or("");
        let semantic_terms = id
            .split(['/', '\\', '.', '_', '-', '#'])
            .filter(|term| !term.is_empty())
            .collect::<BTreeSet<_>>();

        for (segment, layer) in [
            ("controller", "presentation"),
            ("controllers", "presentation"),
            ("api", "presentation"),
            ("routes", "presentation"),
            ("view", "presentation"),
            ("views", "presentation"),
            ("presentation", "presentation"),
            ("model", "domain"),
            ("models", "domain"),
            ("domain", "domain"),
            ("entity", "domain"),
            ("entities", "domain"),
            ("service", "application"),
            ("services", "application"),
            ("application", "application"),
            ("usecase", "application"),
            ("usecases", "application"),
            ("repository", "infrastructure"),
            ("repositories", "infrastructure"),
            ("infrastructure", "infrastructure"),
            ("persistence", "infrastructure"),
            ("database", "infrastructure"),
            ("db", "infrastructure"),
            ("test", "testing"),
            ("tests", "testing"),
        ] {
            if id
                .split(['/', '\\', '.', '_', '-'])
                .any(|part| part == segment)
            {
                layers.insert(layer.to_string());
                evidence
                    .entry(layer.to_string())
                    .or_default()
                    .insert(id.clone());
            }
        }

        for (term, pattern) in [
            ("controller", "MVC"),
            ("model", "MVC"),
            ("view", "MVC"),
            ("repository", "Repository"),
            ("service", "Service"),
            ("handler", "Handler"),
            ("adapter", "Hexagonal"),
            ("port", "Hexagonal"),
        ] {
            let exact_name =
                name == term || name.split(['_', '-', '.', ':']).any(|part| part == term);
            if semantic_terms.contains(term) || exact_name || symbol_kind == term {
                *score.entry(pattern.to_string()).or_default() += 1;
                evidence
                    .entry(pattern.to_string())
                    .or_default()
                    .insert(id.clone());
            }
        }
        let path_segments = id.split('/').collect::<Vec<_>>();
        let testing_path = path_segments.iter().any(|segment| {
            matches!(
                segment.trim_start_matches('.'),
                "test" | "tests" | "spec" | "specs" | "__tests__"
            )
        });
        let testing_name = id.ends_with("_test.rs")
            || id.ends_with("_test.py")
            || id.ends_with(".test.js")
            || id.ends_with(".test.ts")
            || id.ends_with(".spec.js")
            || id.ends_with(".spec.ts");
        if testing_path || testing_name {
            *score.entry("Testing".to_string()).or_default() += 1;
            evidence
                .entry("Testing".to_string())
                .or_default()
                .insert(id.clone());
        }
    }

    let mut patterns = Vec::new();
    for (name, count) in &score {
        if *count >= 1 {
            patterns.push(json!({
                "name": name,
                "confidence": if *count >= 3 { "high" } else if *count >= 2 { "medium" } else { "low" },
                "evidence": evidence.get(name.as_str()).into_iter().flat_map(|items| items.iter()).take(10).cloned().collect::<Vec<_>>(),
            }));
        }
    }
    patterns.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));

    let mvc_terms = ["controller", "model", "view"]
        .iter()
        .filter(|term| {
            evidence
                .get("MVC")
                .is_some_and(|items| items.iter().any(|id| id.contains(**term)))
        })
        .count();
    let mvc_count = score.get("MVC").copied().unwrap_or(0);
    let architecture = if layers.contains("domain")
        && layers.contains("application")
        && layers.contains("infrastructure")
    {
        "layered"
    } else if mvc_terms >= 2 && mvc_count >= 2 {
        "mvc"
    } else if score.get("Hexagonal").is_some_and(|count| *count >= 2) {
        "hexagonal"
    } else {
        "unclassified"
    };

    json!({
        "architecture": architecture,
        "confidence": if architecture == "unclassified" { "low" } else { "medium" },
        "layers": layers.into_iter().collect::<Vec<_>>(),
        "patterns": patterns,
    })
}

fn sha256_hex(content: &str) -> String {
    Sha256::digest(content.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

const CACHE_VERSION: u32 = 1;

fn project_cache_key(root: &Path) -> String {
    let absolute = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    sha256_hex(&absolute.to_string_lossy())
}

fn cache_path(root: &Path) -> PathBuf {
    let cache_home = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(std::env::temp_dir);
    cache_home
        .join("projmap")
        .join(format!("{}.json", project_cache_key(root)))
}

fn load_cache(root: &Path) -> Value {
    fs::read_to_string(cache_path(root))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .filter(|cache: &Value| cache["version"].as_u64() == Some(CACHE_VERSION as u64))
        .unwrap_or_else(|| {
            json!({
                "version": CACHE_VERSION,
                "files": {}
            })
        })
}

fn syntax_cache_entry(hash: &str, analysis: &SyntaxAnalysis) -> Value {
    json!({
        "hash": hash,
        "imports": analysis.imports,
        "symbols": analysis.symbols.iter().map(|(name, kind, start, end)| {
            json!([name, kind, start, end])
        }).collect::<Vec<_>>(),
    })
}

fn cached_syntax(entry: &Value) -> Option<SyntaxAnalysis> {
    let imports = entry["imports"]
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    let symbols = entry["symbols"]
        .as_array()?
        .iter()
        .filter_map(|symbol| {
            let items = symbol.as_array()?;
            Some((
                items.first()?.as_str()?.to_string(),
                items.get(1)?.as_str()?.to_string(),
                items.get(2)?.as_u64()? as u32,
                items.get(3)?.as_u64()? as u32,
            ))
        })
        .collect();
    Some(SyntaxAnalysis { imports, symbols })
}

fn scan_project(root: &Path, no_cache: bool) -> Value {
    if !root.is_dir() {
        eprintln!("not a directory: {}", root.display());
        exit(2);
    }
    let (mut nodes, mut edges) = (Vec::new(), Vec::new());
    let mut stack: BTreeMap<&str, Vec<String>> = BTreeMap::new();
    let mut langs: BTreeMap<&str, (u64, u64)> = BTreeMap::new();
    let mut known_ids = BTreeSet::new();
    let mut file_sources: Vec<(String, PathBuf, Option<&'static str>)> = Vec::new();
    let mut dependencies: BTreeSet<String> = BTreeSet::new();
    let cache = if no_cache {
        json!({"version": CACHE_VERSION, "files": {}})
    } else {
        load_cache(root)
    };
    let mut next_files = Map::new();
    let mut cache_hits = 0_u32;
    let mut cache_misses = 0_u32;

    // require_git(false): honor .gitignore even when the project is not a git repository
    for entry in WalkBuilder::new(root).require_git(false).build() {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                eprintln!("skip: {e}");
                continue;
            }
        };
        let rel = entry.path().strip_prefix(root).unwrap_or(entry.path());
        let id = if entry.depth() == 0 {
            ".".to_string()
        } else {
            rel.to_string_lossy().into_owned()
        };
        if entry.depth() > 0 {
            let parent = rel
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .map_or(".".to_string(), |p| p.to_string_lossy().into_owned());
            edges.push(json!({"from": parent, "to": id, "kind": "contains"}));
        }
        if entry.file_type().is_some_and(|t| t.is_dir()) {
            nodes.push(json!({"id": id, "kind": "dir"}));
            known_ids.insert(id);
            continue;
        }
        let bytes = entry.metadata().map(|m| m.len()).unwrap_or(0);
        let lang = entry
            .path()
            .extension()
            .and_then(|e| e.to_str())
            .and_then(lang_for);
        if let Some(l) = lang {
            let stat = langs.entry(l).or_default();
            stat.0 += 1;
            stat.1 += bytes;
        }
        let name = entry.file_name().to_string_lossy();
        if let Some(tech) = tech_for(&name) {
            stack.entry(tech).or_default().push(id.clone());
        }
        if name == "package.json" {
            let content = fs::read_to_string(entry.path()).ok().unwrap_or_default();
            let pkg = serde_json::from_str::<Value>(&content)
                .ok()
                .unwrap_or(Value::Null);
            for dependency in manifest_dependencies(&name, &content) {
                dependencies.insert(dependency.clone());
                edges.push(
                    json!({"from": id, "to": format!("package:{dependency}"), "kind":"declares"}),
                );
            }
            for framework in js_frameworks(&pkg) {
                stack.entry(framework).or_default().push(id.clone());
            }
        }
        if matches!(
            name.as_ref(),
            "Cargo.toml" | "go.mod" | "pyproject.toml" | "requirements.txt"
        ) && let Ok(content) = fs::read_to_string(entry.path())
        {
            for dependency in manifest_dependencies(&name, &content) {
                dependencies.insert(dependency.clone());
                edges.push(
                    json!({"from": id, "to": format!("package:{dependency}"), "kind":"declares"}),
                );
            }
        }
        if lang.is_some() {
            file_sources.push((id.clone(), entry.path().to_path_buf(), lang));
        }
        nodes.push(json!({"id": id, "kind": "file", "lang": lang, "bytes": bytes}));
        known_ids.insert(id);
    }

    for (id, path, _lang) in file_sources {
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        let ext = path.extension().and_then(|e| e.to_str());
        let mut specs = imports_for(ext, &content)
            .into_iter()
            .collect::<BTreeSet<_>>();
        let hash = sha256_hex(&content);
        let cached_entry = cache
            .get("files")
            .and_then(Value::as_object)
            .and_then(|files| files.get(&id))
            .filter(|entry| entry["hash"].as_str() == Some(hash.as_str()));
        let analysis = if let Some(entry) = cached_entry {
            cache_hits += 1;
            cached_syntax(entry)
        } else {
            cache_misses += 1;
            ext.and_then(|extension| analyze_syntax(extension, &content))
        };
        if let (Some(ext), Some(analysis)) = (ext, analysis) {
            if !no_cache {
                next_files.insert(id.clone(), syntax_cache_entry(&hash, &analysis));
            }
            for spec in syntax_import_specs(ext, &analysis.imports) {
                specs.insert(spec);
            }
            for (name, kind, start_line, end_line) in analysis.symbols {
                let symbol_id = format!("{id}#{name}:{start_line}");
                nodes.push(json!({
                    "id": symbol_id,
                    "kind": "symbol",
                    "symbol_kind": kind,
                    "name": name,
                    "lang": lang_for(ext),
                    "start_line": start_line,
                    "end_line": end_line,
                }));
                edges.push(json!({"from": id, "to": symbol_id, "kind":"declares"}));
            }
        }
        for spec in specs {
            if let Some(target) = resolve_relative_import(&path, &spec, root, &known_ids) {
                edges.push(json!({"from": id, "to": target, "kind":"imports"}));
            } else {
                dependencies.insert(spec.clone());
                edges.push(json!({"from": id, "to": format!("package:{spec}"), "kind":"imports"}));
            }
        }
    }

    for dependency in &dependencies {
        nodes.push(json!({
            "id": format!("package:{dependency}"),
            "kind": "package",
            "name": dependency
        }));
    }

    if !no_cache
        && let Ok(serialized) = serde_json::to_string_pretty(&json!({
            "version": CACHE_VERSION,
            "files": next_files,
        }))
    {
        let path = cache_path(root);
        if let Some(parent) = path.parent()
            && fs::create_dir_all(parent).is_ok()
            && fs::write(&path, format!("{serialized}\n")).is_err()
        {
            eprintln!("skip cache write");
        }
    }

    let out = json!({
        "ir_version": "1",
        "root": root.display().to_string(),
        "architecture": analyze_architecture(&nodes),
        "summary": {
            "nodes": nodes.len(),
            "edges": edges.len(),
            "packages": dependencies.len(),
            "cache_hits": cache_hits,
            "cache_misses": cache_misses,
        },
        "stack": stack.iter().map(|(n, ev)| json!({"name": n, "evidence": ev})).collect::<Vec<_>>(),
        "languages": langs
            .iter()
            .map(|(l, (files, bytes))| (l.to_string(), json!({"files": files, "bytes": bytes})))
            .collect::<Map<_, _>>(),
        "nodes": nodes,
        "edges": edges,
    });
    out
}

fn mermaid_id(id: &str) -> String {
    id.chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '_' })
        .collect()
}

fn mermaid_label(value: &str) -> String {
    value
        .replace('\\', "/")
        .replace('"', "&quot;")
        .replace('[', "(")
        .replace(']', ")")
}

fn to_mermaid(out: &Value) -> String {
    let mut result = vec![String::from("flowchart LR")];
    if let Some(nodes) = out["nodes"].as_array() {
        for node in nodes {
            let id = node["id"].as_str().unwrap_or("");
            let kind = node["kind"].as_str().unwrap_or("node");
            let label = node["name"]
                .as_str()
                .or_else(|| node["id"].as_str())
                .unwrap_or("");
            let shape = match kind {
                "dir" => format!("{}[[\"{}\"]]", mermaid_id(id), mermaid_label(label)),
                "package" => format!("{}{{{{\"{}\"}}}}", mermaid_id(id), mermaid_label(label)),
                "symbol" => format!("{}[\"{}\"]", mermaid_id(id), mermaid_label(label)),
                _ => format!("{}[\"{}\"]", mermaid_id(id), mermaid_label(label)),
            };
            result.push(format!("  {shape}"));
        }
    }
    if let Some(edges) = out["edges"].as_array() {
        for edge in edges {
            let from = edge["from"].as_str().unwrap_or("");
            let to = edge["to"].as_str().unwrap_or("");
            let kind = edge["kind"].as_str().unwrap_or("");
            result.push(format!(
                "  {} -->|{}| {}",
                mermaid_id(from),
                mermaid_label(kind),
                mermaid_id(to)
            ));
        }
    }
    result.join("\n")
}

fn xml_escape(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn dot_escape(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn graphml_id(id: &str) -> String {
    id.chars()
        .enumerate()
        .map(|(index, ch)| {
            if ch.is_ascii_alphanumeric() || (index > 0 && ch == '_') {
                ch
            } else {
                '_'
            }
        })
        .collect()
}

fn to_graphml(out: &Value) -> String {
    let mut result = vec![String::from(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<graphml xmlns="http://graphml.graphdrawing.org/xmlns"
  xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"
  xsi:schemaLocation="http://graphml.graphdrawing.org/xmlns
  http://graphml.graphdrawing.org/xmlns/1.0/graphml.xsd">
  <key id="kind" for="node" attr.name="kind" attr.type="string"/>
  <key id="label" for="node" attr.name="label" attr.type="string"/>
  <key id="kind_edge" for="edge" attr.name="kind" attr.type="string"/>
  <graph id="G" edgedefault="directed">"#,
    )];

    if let Some(nodes) = out["nodes"].as_array() {
        for node in nodes {
            let id = node["id"].as_str().unwrap_or("");
            let kind = node["kind"].as_str().unwrap_or("node");
            let label = node["name"]
                .as_str()
                .or_else(|| node["id"].as_str())
                .unwrap_or("");
            result.push(format!(
                r#"    <node id="{id}">
      <data key="kind">{kind}</data>
      <data key="label">{label}</data>
    </node>"#,
                id = xml_escape(&graphml_id(id)),
                kind = xml_escape(kind),
                label = xml_escape(label),
            ));
        }
    }

    if let Some(edges) = out["edges"].as_array() {
        for (index, edge) in edges.iter().enumerate() {
            let from = edge["from"].as_str().unwrap_or("");
            let to = edge["to"].as_str().unwrap_or("");
            let kind = edge["kind"].as_str().unwrap_or("");
            result.push(format!(
                r#"    <edge id="e{index}" source="{from}" target="{to}">
      <data key="kind_edge">{kind}</data>
    </edge>"#,
                from = xml_escape(&graphml_id(from)),
                to = xml_escape(&graphml_id(to)),
                kind = xml_escape(kind),
            ));
        }
    }

    result.push(String::from("  </graph>\n</graphml>"));
    result.join("\n")
}

fn to_dot(out: &Value) -> String {
    let mut result = vec![String::from("digraph projmap {")];
    result.push(String::from("  graph [rankdir=LR];"));
    result.push(String::from("  node [shape=box];"));

    if let Some(nodes) = out["nodes"].as_array() {
        for node in nodes {
            let id = node["id"].as_str().unwrap_or("");
            let label = node["name"]
                .as_str()
                .or_else(|| node["id"].as_str())
                .unwrap_or("");
            result.push(format!(
                "  \"{}\" [label=\"{}\"];",
                dot_escape(&mermaid_id(id)),
                dot_escape(label),
            ));
        }
    }

    if let Some(edges) = out["edges"].as_array() {
        for edge in edges {
            let from = edge["from"].as_str().unwrap_or("");
            let to = edge["to"].as_str().unwrap_or("");
            let kind = edge["kind"].as_str().unwrap_or("");
            result.push(format!(
                "  \"{}\" -> \"{}\" [label=\"{}\"];",
                dot_escape(&mermaid_id(from)),
                dot_escape(&mermaid_id(to)),
                dot_escape(kind),
            ));
        }
    }

    result.push(String::from("}"));
    result.join("\n")
}

fn mcp_result(id: &Value, result: Value) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "result": result,
    })
}

fn mcp_error(id: &Value, code: i32, message: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": {
            "code": code,
            "message": message,
        },
    })
}

fn mcp_resources_list() -> Value {
    json!({
        "resources": [
            {
                "uri": "projmap://project/json",
                "name": "Project IR",
                "description": "Current project graph in JSON format",
                "mimeType": "application/json"
            },
            {
                "uri": "projmap://project/mermaid",
                "name": "Mermaid project graph",
                "description": "Current project graph in Mermaid format",
                "mimeType": "text/plain"
            }
        ]
    })
}

fn mcp_prompts_list() -> Value {
    json!({
        "prompts": [
            {
                "name": "review_architecture",
                "description": "Review the detected project architecture",
                "arguments": [
                    {
                        "name": "focus",
                        "description": "Optional architecture concern to emphasize",
                        "required": false
                    }
                ]
            },
            {
                "name": "summarize_project",
                "description": "Summarize stack, languages and structure",
                "arguments": []
            }
        ]
    })
}

fn mcp_tools_list() -> Value {
    json!({
        "tools": [
            {
                "name": "scan_project",
                "description": "Scan a local project and return its project IR",
                "inputSchema": {
                    "type": "object",
                    "properties": {
                        "root": {
                            "type": "string",
                            "description": "Project directory"
                        },
                        "format": {
                            "type": "string",
                            "enum": ["json", "mermaid", "graphml", "dot"]
                        },
                        "no_cache": {
                            "type": "boolean"
                        }
                    }
                }
            },
            {
                "name": "ping",
                "description": "Verify that the MCP server is responsive",
                "inputSchema": {
                    "type": "object",
                    "properties": {}
                }
            }
        ]
    })
}

fn mcp_call_tool(params: &Value) -> Result<Value, String> {
    let name = params["name"].as_str().ok_or("missing tool name")?;
    let arguments = params["arguments"].as_object();

    match name {
        "ping" => Ok(json!({
            "content": [{"type": "text", "text": "pong"}],
            "isError": false
        })),
        "scan_project" => {
            let root = arguments
                .and_then(|args| args.get("root"))
                .and_then(Value::as_str)
                .unwrap_or(".");
            let no_cache = arguments
                .and_then(|args| args.get("no_cache"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let format = arguments
                .and_then(|args| args.get("format"))
                .and_then(Value::as_str)
                .unwrap_or("json");
            let root_path = Path::new(root);
            if !root_path.is_dir() {
                return Err(format!("not a directory: {root}"));
            }
            let out = scan_project(root_path, no_cache);
            let text = if format == "mermaid" {
                to_mermaid(&out)
            } else if format == "graphml" {
                to_graphml(&out)
            } else if format == "dot" {
                to_dot(&out)
            } else {
                serde_json::to_string_pretty(&out)
                    .map_err(|error| format!("serialize project: {error}"))?
            };
            Ok(json!({
                "content": [{"type": "text", "text": text}],
                "isError": false
            }))
        }
        _ => Err(format!("unknown tool: {name}")),
    }
}

fn mcp_read_resource(params: &Value) -> Result<Value, String> {
    let uri = params["uri"].as_str().ok_or("missing resource uri")?;
    let root = params["root"].as_str().unwrap_or(".");
    let root_path = Path::new(root);
    if !root_path.is_dir() {
        return Err(format!("not a directory: {root}"));
    }
    let out = scan_project(root_path, false);
    match uri {
        "projmap://project/json" => Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "application/json",
                "text": serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".into())
            }]
        })),
        "projmap://project/mermaid" => Ok(json!({
            "contents": [{
                "uri": uri,
                "mimeType": "text/plain",
                "text": to_mermaid(&out)
            }]
        })),
        _ => Err(format!("unknown resource: {uri}")),
    }
}

fn mcp_get_prompt(params: &Value) -> Result<Value, String> {
    let name = params["name"].as_str().ok_or("missing prompt name")?;
    let focus = params["arguments"]["focus"].as_str();
    match name {
        "review_architecture" => {
            let detail = focus
                .map(|value| format!(" Focus especially on {value}."))
                .unwrap_or_default();
            Ok(json!({
                "description": "Review the project architecture detected by projmap",
                "messages": [{
                    "role": "user",
                    "content": {
                        "type": "text",
                        "text": format!("Analyze the project IR and report architecture, layers, patterns and risks.{detail}")
                    }
                }]
            }))
        }
        "summarize_project" => Ok(json!({
            "description": "Summarize stack and project structure",
            "messages": [{
                "role": "user",
                "content": {
                    "type": "text",
                    "text": "Summarize the project stack, languages, main modules and graph structure."
                }
            }]
        })),
        _ => Err(format!("unknown prompt: {name}")),
    }
}

fn handle_mcp_request(request: &Value) -> Option<Value> {
    let id = request.get("id").unwrap_or(&Value::Null);
    let is_notification = request.get("id").is_none();
    let method = request["method"].as_str().unwrap_or("");

    if is_notification {
        return None;
    }

    match method {
        "initialize" => Some(mcp_result(
            id,
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {
                    "tools": {},
                    "resources": {},
                    "prompts": {}
                },
                "serverInfo": {
                    "name": "projmap",
                    "version": env!("CARGO_PKG_VERSION")
                }
            }),
        )),
        "ping" => Some(mcp_result(id, json!({}))),
        "tools/list" => Some(mcp_result(id, mcp_tools_list())),
        "resources/list" => Some(mcp_result(id, mcp_resources_list())),
        "prompts/list" => Some(mcp_result(id, mcp_prompts_list())),
        "resources/read" => match mcp_read_resource(&request["params"]) {
            Ok(result) => Some(mcp_result(id, result)),
            Err(message) => Some(mcp_error(id, -32602, &message)),
        },
        "prompts/get" => match mcp_get_prompt(&request["params"]) {
            Ok(result) => Some(mcp_result(id, result)),
            Err(message) => Some(mcp_error(id, -32602, &message)),
        },
        "tools/call" => match mcp_call_tool(&request["params"]) {
            Ok(result) => Some(mcp_result(id, result)),
            Err(message) => Some(mcp_result(
                id,
                json!({
                    "content": [{"type": "text", "text": message}],
                    "isError": true
                }),
            )),
        },
        _ => Some(mcp_error(id, -32601, "method not found")),
    }
}

fn run_mcp_server() -> io::Result<()> {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();

    for line in stdin.lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let request = match serde_json::from_str::<Value>(&line) {
            Ok(request) => request,
            Err(error) => {
                let response = mcp_error(&Value::Null, -32700, &format!("parse error: {error}"));
                writeln!(
                    stdout,
                    "{}",
                    serde_json::to_string(&response).unwrap_or_default()
                )?;
                stdout.flush()?;
                continue;
            }
        };
        if let Some(response) = handle_mcp_request(&request) {
            writeln!(
                stdout,
                "{}",
                serde_json::to_string(&response).unwrap_or_default()
            )?;
            stdout.flush()?;
        }
    }
    Ok(())
}

const SKILL_CONTENT: &str = r#"---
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
"#;

const DIAGRAM_COMMAND_CONTENT: &str = r#"---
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
"#;

fn executable_path() -> Result<String, String> {
    std::env::current_exe()
        .ok()
        .and_then(|path| path.canonicalize().ok())
        .map(|path| path.to_string_lossy().replace('\\', "/"))
        .ok_or_else(|| "cannot determine projmap executable path".to_string())
}

fn merge_json_mcp(
    path: &Path,
    root_key: &str,
    executable: &str,
    npx: bool,
    force: bool,
) -> Result<(), String> {
    let mut config = fs::read_to_string(path)
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| value.as_object().cloned())
        .unwrap_or_default();

    let servers = config
        .entry(root_key.to_string())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("{} must be a JSON object", path.display()))?;

    if servers.contains_key("projmap") && !force {
        return Ok(());
    }
    let launcher = if npx {
        if root_key == "servers" {
            json!({
                "type": "stdio",
                "command": "npx",
                "args": ["-y", "projmap-mcp", "--mcp"]
            })
        } else {
            json!({
                "command": "npx",
                "args": ["-y", "projmap-mcp", "--mcp"]
            })
        }
    } else if root_key == "servers" {
        json!({
            "type": "stdio",
            "command": executable,
            "args": ["--mcp"]
        })
    } else {
        json!({
            "command": executable,
            "args": ["--mcp"]
        })
    };
    servers.insert("projmap".to_string(), launcher);

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    let serialized = serde_json::to_string_pretty(&Value::Object(config))
        .map_err(|error| format!("serialize {}: {error}", path.display()))?;
    fs::write(path, format!("{serialized}\n"))
        .map_err(|error| format!("write {}: {error}", path.display()))
}

fn write_skill(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    fs::write(path, SKILL_CONTENT).map_err(|error| format!("write {}: {error}", path.display()))
}

fn write_command(path: &Path) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    fs::write(path, DIAGRAM_COMMAND_CONTENT)
        .map_err(|error| format!("write {}: {error}", path.display()))
}

fn merge_codex_config(path: &Path, executable: &str, npx: bool, force: bool) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    let mut text = fs::read_to_string(path).unwrap_or_default();
    let header = "[mcp_servers.projmap]";
    if text.contains(header) && !force {
        return Ok(());
    }

    let block = if npx {
        "[mcp_servers.projmap]\ncommand = \"npx\"\nargs = [\"-y\", \"projmap-mcp\", \"--mcp\"]\n"
            .to_string()
    } else {
        format!(
            "[mcp_servers.projmap]\ncommand = \"{}\"\nargs = [\"--mcp\"]\n",
            executable.replace('\\', "\\\\").replace('"', "\\\"")
        )
    };
    if text.contains(header) {
        let start = text.find(header).unwrap_or(text.len());
        let end = text[start..]
            .find("\n[")
            .map(|offset| start + offset)
            .unwrap_or(text.len());
        text.replace_range(start..end, block.trim_end());
    } else {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&block);
    }
    fs::write(path, text).map_err(|error| format!("write {}: {error}", path.display()))
}

fn install_for_agent(
    agent: Agent,
    project: &Path,
    npx: bool,
    force: bool,
) -> Result<Vec<String>, String> {
    let executable = if npx {
        "npx".to_string()
    } else {
        executable_path()?
    };
    let mut changes = Vec::new();
    let agents = if agent == Agent::All {
        vec![
            Agent::Claude,
            Agent::Codex,
            Agent::Copilot,
            Agent::Antigravity,
        ]
    } else {
        vec![agent]
    };
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);

    for agent in agents {
        match agent {
            Agent::Claude => {
                let config = project.join(".mcp.json");
                merge_json_mcp(&config, "mcpServers", &executable, npx, force)?;
                let skill = project.join(".claude/skills/projmap/SKILL.md");
                write_skill(&skill)?;
                let command = project.join(".claude/commands/diagram.md");
                write_command(&command)?;
                changes.push(format!("{}: {}", agent_name(agent), config.display()));
                changes.push(format!("{}: {}", agent_name(agent), skill.display()));
                changes.push(format!("{}: {}", agent_name(agent), command.display()));
            }
            Agent::Codex => {
                let config = home.join(".codex/config.toml");
                merge_codex_config(&config, &executable, npx, force)?;
                let skill = home.join(".agents/skills/projmap/SKILL.md");
                write_skill(&skill)?;
                let command = home.join(".codex/prompts/diagram.md");
                write_command(&command)?;
                changes.push(format!("{}: {}", agent_name(agent), config.display()));
                changes.push(format!("{}: {}", agent_name(agent), skill.display()));
                changes.push(format!("{}: {}", agent_name(agent), command.display()));
            }
            Agent::Copilot => {
                let config = project.join(".vscode/mcp.json");
                merge_json_mcp(&config, "servers", &executable, npx, force)?;
                let skill = project.join(".github/skills/projmap/SKILL.md");
                write_skill(&skill)?;
                let command = project.join(".github/prompts/diagram.prompt.md");
                write_command(&command)?;
                changes.push(format!("{}: {}", agent_name(agent), config.display()));
                changes.push(format!("{}: {}", agent_name(agent), skill.display()));
                changes.push(format!("{}: {}", agent_name(agent), command.display()));
            }
            Agent::Antigravity => {
                let config = project.join(".antigravity/mcp.json");
                merge_json_mcp(&config, "mcpServers", &executable, npx, force)?;
                let skill = project.join(".antigravity/skills/projmap/SKILL.md");
                write_skill(&skill)?;
                let command = project.join(".antigravity/commands/diagram.md");
                write_command(&command)?;
                changes.push(format!("{}: {}", agent_name(agent), config.display()));
                changes.push(format!("{}: {}", agent_name(agent), skill.display()));
                changes.push(format!("{}: {}", agent_name(agent), command.display()));
            }
            Agent::All => unreachable!(),
        }
    }
    Ok(changes)
}

fn agent_name(agent: Agent) -> &'static str {
    match agent {
        Agent::Claude => "Claude",
        Agent::Codex => "Codex",
        Agent::Copilot => "Copilot",
        Agent::Antigravity => "Antigravity",
        Agent::All => "All",
    }
}

fn main() {
    let cli = Cli::parse();
    if let Some(CliCommand::Install(args)) = cli.command {
        let project = args.project.canonicalize().unwrap_or(args.project);
        match install_for_agent(args.agent, &project, args.npx, args.force) {
            Ok(changes) => {
                println!("Registered projmap:");
                for change in changes {
                    println!("  {change}");
                }
                println!("Restart or reload the agent MCP connection.");
            }
            Err(error) => {
                eprintln!("install: {error}");
                exit(1);
            }
        }
        return;
    }
    if cli.mcp {
        if let Err(error) = run_mcp_server() {
            eprintln!("stdio: {error}");
            exit(1);
        }
        return;
    }
    let out = scan_project(&cli.root, cli.no_cache);
    let rendered = match cli.format {
        OutputFormat::Json if cli.pretty => {
            serde_json::to_string_pretty(&out).unwrap_or_else(|_| "{}".into())
        }
        OutputFormat::Json => serde_json::to_string(&out).unwrap_or_else(|_| "{}".into()),
        OutputFormat::Mermaid => to_mermaid(&out),
        OutputFormat::Graphml => to_graphml(&out),
        OutputFormat::Dot => to_dot(&out),
    };

    if let Some(output) = cli.output {
        if let Err(e) = fs::write(output, format!("{rendered}\n")) {
            eprintln!("write: {e}");
            exit(1);
        }
    } else if let Err(e) = io::stdout().write_all(rendered.as_bytes()) {
        eprintln!("write: {e}");
        exit(1);
    }
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_project(files: &[(&str, &str)]) -> PathBuf {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("projmap-test-{nonce}"));
        fs::create_dir_all(&root).expect("create temp project");
        for (relative, content) in files {
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).expect("create fixture directory");
            }
            fs::write(path, content).expect("write fixture");
        }
        root
    }

    #[test]
    fn detects_tech_languages_and_frameworks() {
        assert_eq!(tech_for("Cargo.toml"), Some("Rust"));
        assert_eq!(tech_for("api.csproj"), Some(".NET"));
        assert_eq!(tech_for("main.rs"), None);
        assert_eq!(lang_for("tsx"), Some("TypeScript"));
        assert_eq!(lang_for("bin"), None);
        let pkg = json!({"dependencies": {"react": "19"}, "devDependencies": {"next": "15"}});
        assert_eq!(js_frameworks(&pkg), vec!["React", "Next.js"]);
        assert!(js_frameworks(&Value::Null).is_empty());
    }

    #[test]
    fn extracts_manifest_dependencies_and_relative_imports() {
        let pkg = r#"{"dependencies":{"serde":"1.0"},"devDependencies":{"ignore":"0.4"}}"#;
        let deps = manifest_dependencies("package.json", pkg);
        assert!(deps.contains(&"serde".to_string()));
        assert!(deps.contains(&"ignore".to_string()));

        let cargo = "[dependencies]\nserde = \"1\"\nignore = { version = \"0.4\" }\n";
        let deps = manifest_dependencies("Cargo.toml", cargo);
        assert!(deps.contains(&"serde".to_string()));
        assert!(deps.contains(&"ignore".to_string()));

        let imports = imports_for(Some("py"), "from pkg import thing\nimport os\n");
        assert!(imports.contains(&"pkg".to_string()));
        assert!(imports.contains(&"os".to_string()));
    }

    #[test]
    fn extracts_tree_sitter_rust_symbols_and_imports() {
        let source = r#"use ignore::WalkBuilder;
pub struct ProjectMap {}
pub fn build() {}
"#;
        let analysis = analyze_syntax("rs", source).expect("Rust parser");
        assert!(analysis.imports.iter().any(|item| item.contains("ignore")));
        assert!(
            analysis
                .symbols
                .iter()
                .any(|(name, kind, _, _)| name == "ProjectMap" && kind == "struct")
        );
        assert!(
            analysis
                .symbols
                .iter()
                .any(|(name, kind, _, _)| name == "build" && kind == "function")
        );
        assert!(syntax_import_specs("rs", &analysis.imports).contains(&"ignore".to_string()));
    }

    #[test]
    fn resolves_rust_crate_and_relative_imports() {
        let root = Path::new("/project");
        let source = root.join("src/main.rs");
        let mut known = BTreeSet::new();
        known.insert("src/lib.rs".to_string());
        known.insert("src/domain/mod.rs".to_string());

        assert_eq!(
            resolve_relative_import(&source, "crate::lib", root, &known),
            Some("src/lib.rs".to_string())
        );

        let domain_source = root.join("src/domain/service.rs");
        assert_eq!(
            resolve_relative_import(&domain_source, "self::model", root, &known),
            None
        );
        assert_eq!(
            resolve_relative_import(&domain_source, "crate::domain", root, &known,),
            Some("src/domain/mod.rs".to_string())
        );
    }

    #[test]
    fn renders_mermaid_from_ir() {
        let out = json!({
            "nodes": [
                {"id": "src", "kind": "dir"},
                {"id": "src/main.rs", "kind": "file", "name": "main.rs"},
            ],
            "edges": [
                {"from": "src", "to": "src/main.rs", "kind": "contains"},
            ],
        });
        let mermaid = to_mermaid(&out);
        assert!(mermaid.starts_with("flowchart LR"));
        assert!(mermaid.contains("-->|contains|"));
        assert!(mermaid.contains("src_main_rs"));
    }

    #[test]
    fn detects_layered_architecture_patterns() {
        let nodes = vec![
            json!({"id": "src/domain/user.rs", "kind": "file"}),
            json!({"id": "src/application/user_service.rs", "kind": "file"}),
            json!({"id": "src/infrastructure/user_repository.rs", "kind": "file"}),
            json!({"id": "src/presentation/user_controller.rs", "kind": "file"}),
        ];
        let analysis = analyze_architecture(&nodes);
        assert_eq!(analysis["architecture"], "layered");
        assert!(analysis["layers"].as_array().is_some_and(|layers| {
            layers.iter().any(|layer| layer == "domain")
                && layers.iter().any(|layer| layer == "application")
                && layers.iter().any(|layer| layer == "infrastructure")
        }));
        assert!(analysis["patterns"].as_array().is_some_and(|patterns| {
            patterns
                .iter()
                .any(|pattern| pattern["name"] == "Repository")
                && patterns.iter().any(|pattern| pattern["name"] == "Service")
        }));
    }

    #[test]
    fn does_not_match_architecture_terms_inside_unrelated_names() {
        let nodes = vec![json!({
            "id": "src/syntax_import_specs.rs",
            "kind": "file",
            "name": "syntax_import_specs"
        })];
        let analysis = analyze_architecture(&nodes);
        assert_eq!(analysis["architecture"], "unclassified");
        assert!(
            analysis["patterns"]
                .as_array()
                .is_some_and(|patterns| patterns.is_empty())
        );
    }

    #[test]
    fn caches_syntax_analysis_by_content_hash() {
        let source = "pub struct Cached;";
        let hash = sha256_hex(source);
        let analysis = SyntaxAnalysis {
            imports: vec!["std".to_string()],
            symbols: vec![("Cached".to_string(), "struct".to_string(), 1, 1)],
        };
        let entry = syntax_cache_entry(&hash, &analysis);
        assert_eq!(entry["hash"].as_str(), Some(hash.as_str()));
        let restored = cached_syntax(&entry).expect("cache entry");
        assert_eq!(restored.imports, vec!["std".to_string()]);
        assert_eq!(restored.symbols[0].0, "Cached");
    }

    #[test]
    fn exposes_mcp_tools_and_ping() {
        let tools = mcp_tools_list();
        let names = tools["tools"]
            .as_array()
            .expect("tool list")
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect::<Vec<_>>();
        assert!(names.contains(&"scan_project"));
        assert!(names.contains(&"ping"));

        let result = mcp_call_tool(&json!({
            "name": "ping",
            "arguments": {}
        }))
        .expect("ping");
        assert_eq!(result["isError"], false);
    }

    #[test]
    fn handles_mcp_initialize_and_unknown_method() {
        let initialize = handle_mcp_request(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {}
        }))
        .expect("initialize response");
        assert_eq!(initialize["id"], 1);
        assert_eq!(initialize["result"]["serverInfo"]["name"], "projmap");

        let unknown = handle_mcp_request(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "unknown",
            "params": {}
        }))
        .expect("unknown response");
        assert_eq!(unknown["error"]["code"], -32601);
    }

    #[test]
    fn exposes_mcp_resources_and_prompts() {
        let resources = mcp_resources_list();
        assert_eq!(
            resources["resources"].as_array().expect("resources").len(),
            2
        );
        let prompts = mcp_prompts_list();
        assert_eq!(prompts["prompts"].as_array().expect("prompts").len(), 2);

        let resource = mcp_read_resource(&json!({
            "uri": "projmap://project/json",
            "root": "."
        }))
        .expect("project resource");
        assert_eq!(resource["contents"][0]["mimeType"], "application/json");

        let prompt = mcp_get_prompt(&json!({
            "name": "review_architecture",
            "arguments": {"focus": "coupling"}
        }))
        .expect("architecture prompt");
        assert!(
            prompt["messages"][0]["content"]["text"]
                .as_str()
                .is_some_and(|text| text.contains("coupling"))
        );
    }

    #[test]
    fn renders_graphml_and_dot() {
        let out = json!({
            "nodes": [
                {"id": "src", "kind": "dir"},
                {"id": "src/main.rs", "kind": "file", "name": "main.rs"},
            ],
            "edges": [
                {"from": "src", "to": "src/main.rs", "kind": "contains"},
            ],
        });
        let graphml = to_graphml(&out);
        assert!(graphml.starts_with(r#"<?xml version="1.0" encoding="UTF-8"?>"#));
        assert!(graphml.contains("<graphml"));
        assert!(graphml.contains(r#"<edge id="e0""#));

        let dot = to_dot(&out);
        assert!(dot.starts_with("digraph projmap"));
        assert!(dot.contains(" -> "));
        assert!(dot.contains("[label=\"contains\"]"));
    }

    #[test]
    fn scans_multilingual_fixture_end_to_end() {
        let root = temp_project(&[
            (
                "Cargo.toml",
                "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\n",
            ),
            (
                "src/lib.rs",
                "pub struct Widget;\npub fn calculate() -> u32 { 42 }\n",
            ),
            (
                "app.py",
                "from models import User\n\nclass Service:\n    def run(self):\n        return User()\n",
            ),
        ]);

        let out = scan_project(&root, true);
        assert_eq!(out["languages"]["Rust"]["files"], 1);
        assert_eq!(out["languages"]["Python"]["files"], 1);
        assert!(
            out["nodes"]
                .as_array()
                .is_some_and(|nodes| nodes.iter().any(|node| node["name"] == "Widget"))
        );
        assert!(
            out["nodes"]
                .as_array()
                .is_some_and(|nodes| nodes.iter().any(|node| node["name"] == "Service"))
        );
        assert!(out["edges"].as_array().is_some_and(|edges| {
            edges
                .iter()
                .any(|edge| edge["kind"] == "imports" && edge["to"] == "package:models")
        }));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn mcp_scan_tool_returns_valid_project_ir() {
        let root = temp_project(&[
            ("src/main.rs", "fn main() {}\n"),
            ("package.json", r#"{"dependencies":{"react":"19"}}"#),
        ]);
        let result = mcp_call_tool(&json!({
            "name": "scan_project",
            "arguments": {
                "root": root.to_string_lossy(),
                "format": "json",
                "no_cache": true
            }
        }))
        .expect("MCP scan");
        assert_eq!(result["isError"], false);
        let text = result["content"][0]["text"].as_str().expect("text content");
        let out: Value = serde_json::from_str(text).expect("valid JSON IR");
        assert!(
            out["summary"]["nodes"]
                .as_u64()
                .is_some_and(|nodes| nodes >= 3)
        );
        assert!(
            out["stack"]
                .as_array()
                .is_some_and(|stack| stack.iter().any(|item| item["name"] == "React"))
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cache_keys_are_project_specific_and_versioned() {
        let first = temp_project(&[("main.rs", "fn main() {}\n")]);
        let second = temp_project(&[("main.rs", "fn main() {}\n")]);
        assert_ne!(project_cache_key(&first), project_cache_key(&second));

        let key = project_cache_key(&first);
        let path = cache_path(&first);
        assert!(path.ends_with(format!("{key}.json")));
        assert_eq!(
            load_cache(&first)["version"].as_u64(),
            Some(CACHE_VERSION as u64)
        );

        let _ = fs::remove_dir_all(&first);
        let _ = fs::remove_dir_all(&second);
    }

    #[test]
    fn installer_creates_mcp_and_slash_command_for_claude() {
        let root = temp_project(&[]);
        let changes =
            install_for_agent(Agent::Claude, &root, false, false).expect("Claude install");
        assert!(!changes.is_empty());
        assert!(root.join(".mcp.json").is_file());
        assert!(root.join(".claude/skills/projmap/SKILL.md").is_file());
        assert!(root.join(".claude/commands/diagram.md").is_file());

        let command =
            fs::read_to_string(root.join(".claude/commands/diagram.md")).expect("diagram command");
        assert!(command.contains("/diagram"));
        assert!(command.contains("scan_project"));
        assert!(command.contains("mermaid"));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn npx_install_registers_npx_mcp_launcher() {
        let root = temp_project(&[]);
        install_for_agent(Agent::Claude, &root, true, true).expect("NPX Claude install");
        let config: Value =
            serde_json::from_str(&fs::read_to_string(root.join(".mcp.json")).expect("config"))
                .expect("JSON config");
        assert_eq!(config["mcpServers"]["projmap"]["command"], "npx");
        assert_eq!(
            config["mcpServers"]["projmap"]["args"],
            json!(["-y", "projmap-mcp", "--mcp"])
        );

        let _ = fs::remove_dir_all(&root);
    }
}
