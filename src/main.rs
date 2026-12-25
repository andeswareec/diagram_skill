use ignore::WalkBuilder;
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs, io,
    path::{Path, PathBuf},
    process::exit,
};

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
            ["dependencies", "devDependencies"].iter().any(|k| pkg[*k].get(*dep).is_some())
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
            if in_dep_section {
                if let Some(dep) = line.split('=').next().map(str::trim).filter(|v| !v.is_empty()) {
                    deps.push(dep.trim_matches('"').trim_matches('\'').to_string());
                }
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
            if line.starts_with("require ") {
                deps.push(line["require ".len()..].split_whitespace().next().unwrap_or("").to_string());
            } else if in_require {
                if let Some(dep) = line.split_whitespace().next() {
                    deps.push(dep.to_string());
                }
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
                if let Some(rest) = line.strip_prefix("use ") {
                    if let Some(path) = rest.split(';').next() {
                        let path = path.trim();
                        if !path.starts_with("crate::")
                            && !path.starts_with("self::")
                            && !path.starts_with("super::")
                        {
                            imports.insert(path.to_string());
                        }
                    }
                }
            }
            Some("js" | "jsx" | "mjs" | "cjs" | "ts" | "tsx" | "vue") => {
                for marker in ["from ", "import ", "require("] {
                    if let Some(pos) = line.find(marker) {
                        let rest = &line[pos + marker.len()..];
                        if let Some(value) = rest
                            .split(|c| c == '"' || c == '\'' || c == '(' || c == ')' || c == ';')
                            .find(|value| value.starts_with('.') || value.contains('/'))
                        {
                            imports.insert(value.trim_matches([' ', '[', '{', '}', ']', '*']).to_string());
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

fn resolve_relative_import(source: &Path, spec: &str, root: &Path, known: &BTreeSet<String>) -> Option<String> {
    if !spec.starts_with('.') {
        return None;
    }
    let base = source.parent().unwrap_or(Path::new(""));
    let target = base.join(spec);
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
    ];

    candidates.into_iter().find_map(|candidate| {
        candidate
            .strip_prefix(root)
            .ok()
            .map(|path| path.to_string_lossy().replace('\\', "/"))
            .filter(|id| known.contains(id))
    })
}

fn main() {
    let root = env::args().nth(1).unwrap_or_else(|| ".".into());
    let root = Path::new(&root);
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
        let id = if entry.depth() == 0 { ".".to_string() } else { rel.to_string_lossy().into_owned() };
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
        let lang = entry.path().extension().and_then(|e| e.to_str()).and_then(lang_for);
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
            let content = fs::read_to_string(entry.path())
                .ok()
                .unwrap_or_default();
            let pkg = serde_json::from_str::<Value>(&content)
                .ok()
                .unwrap_or(Value::Null);
            for dependency in manifest_dependencies(&name, &content) {
                dependencies.insert(dependency.clone());
                edges.push(json!({"from": id, "to": format!("package:{dependency}"), "kind":"declares"}));
            }
            for framework in js_frameworks(&pkg) {
                stack.entry(framework).or_default().push(id.clone());
            }
        }
        if matches!(
            name.as_ref(),
            "Cargo.toml" | "go.mod" | "pyproject.toml" | "requirements.txt"
        ) {
            if let Ok(content) = fs::read_to_string(entry.path()) {
                for dependency in manifest_dependencies(&name, &content) {
                    dependencies.insert(dependency.clone());
                    edges.push(json!({"from": id, "to": format!("package:{dependency}"), "kind":"declares"}));
                }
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
        for spec in imports_for(ext, &content) {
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

    let out = json!({
        "ir_version": "1",
        "root": root.display().to_string(),
        "summary": {
            "nodes": nodes.len(),
            "edges": edges.len(),
            "packages": dependencies.len(),
        },
        "stack": stack.iter().map(|(n, ev)| json!({"name": n, "evidence": ev})).collect::<Vec<_>>(),
        "languages": langs
            .iter()
            .map(|(l, (files, bytes))| (l.to_string(), json!({"files": files, "bytes": bytes})))
            .collect::<Map<_, _>>(),
        "nodes": nodes,
        "edges": edges,
    });
    if let Err(e) = serde_json::to_writer(io::stdout().lock(), &out) {
        eprintln!("write: {e}");
        exit(1);
    }
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
