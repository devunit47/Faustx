#![cfg(test)]

use std::fs;
use std::path::Path;

fn workspace_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
}

#[test]
fn crate_dependency_boundaries_are_enforced() {
    let crates = workspace_root().join("crates");
    for (name, forbidden) in [
        (
            "faustx-data",
            &[
                "faustx-core",
                "faustx-mcp",
                "faustx-win32",
                "faustx-app",
                "gpui-kit",
            ][..],
        ),
        (
            "faustx-core",
            &["faustx-mcp", "faustx-win32", "faustx-app", "gpui-kit"][..],
        ),
        ("faustx-mcp", &["faustx-app", "gpui-kit"][..]),
    ] {
        let path = crates.join(name).join("Cargo.toml");
        let manifest = fs::read_to_string(&path).unwrap();
        let mut dependency_table = false;
        for (index_in_file, line) in manifest.lines().enumerate() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            if let Some(header) = line.strip_prefix('[').and_then(|s| s.split(']').next()) {
                dependency_table = header == "dependencies"
                    || (header.starts_with("target.") && header.ends_with(".dependencies"));
                continue;
            }
            if let Some((key, _)) = line.split_once('=').filter(|_| dependency_table) {
                let dependency = key
                    .split('.')
                    .next()
                    .unwrap()
                    .trim()
                    .trim_matches(['\'', '"']);
                assert!(
                    !forbidden.contains(&dependency),
                    "{}:{}: {name} must not depend on {dependency}",
                    path.display(),
                    index_in_file + 1,
                );
            }
        }
    }
}

#[test]
fn workspace_forbids_heavy_or_disallowed_dependencies() {
    let forbidden_direct = [
        "tokio",
        "aws-lc-rs",
        "webview2-com",
        "wry",
        "tauri",
        "schemars",
        "tungstenite",
        "tokio-tungstenite",
    ];
    let forbidden_transitive = [
        "aws-lc-rs",
        "webview2-com",
        "wry",
        "tauri",
        "tungstenite",
        "tokio-tungstenite",
    ];

    let mut violations = Vec::new();
    let mut manifests = vec![workspace_root().join("Cargo.toml")];
    for entry in fs::read_dir(workspace_root().join("crates")).unwrap() {
        let manifest = entry.unwrap().path().join("Cargo.toml");
        if manifest.is_file() {
            manifests.push(manifest);
        }
    }
    for path in manifests {
        let contents = fs::read_to_string(&path).unwrap();
        let mut dependency_table = false;
        for (index, line) in contents.lines().enumerate() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            if let Some(header) = line.strip_prefix('[').and_then(|s| s.split(']').next()) {
                dependency_table = header == "dependencies"
                    || header == "workspace.dependencies"
                    || header.ends_with(".dependencies");
                continue;
            }
            if let Some((key, _)) = line.split_once('=').filter(|_| dependency_table) {
                let dependency = key
                    .split('.')
                    .next()
                    .unwrap()
                    .trim()
                    .trim_matches(['\'', '"']);
                if forbidden_direct.contains(&dependency) {
                    violations.push(format!(
                        "{}:{}: forbidden direct dependency {dependency}",
                        path.display(),
                        index + 1,
                    ));
                }
            }
        }
    }

    let lockfile = fs::read_to_string(workspace_root().join("Cargo.lock")).unwrap();
    for (index, line) in lockfile.lines().enumerate() {
        if let Some((key, value)) = line.split_once('=')
            && key.trim() == "name"
            && let Some(value) = value.trim_start().strip_prefix('"')
            && let Some((name, _)) = value.split_once('"')
            && forbidden_transitive.contains(&name)
        {
            violations.push(format!(
                "Cargo.lock:{}: forbidden transitive package {name}",
                index + 1
            ));
        }
    }
    assert!(violations.is_empty(), "{}", violations.join("\n"));
}

fn assert_source_omits(dir: &Path, forbidden: &[&str]) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            assert_source_omits(&path, forbidden);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            let source = fs::read_to_string(&path).unwrap();
            for (index, line) in source.lines().enumerate() {
                for token in forbidden {
                    assert!(
                        !line.contains(token),
                        "{}:{}: forbidden source text {token}",
                        path.display(),
                        index + 1,
                    );
                }
            }
        }
    }
}

#[test]
fn ggg_developer_policy_forbids_memory_or_injection_apis() {
    let forbidden = [
        "ReadProcessMemory",
        "WriteProcessMemory",
        "VirtualAllocEx",
        "CreateRemoteThread",
        "NtReadVirtualMemory",
        "NtWriteVirtualMemory",
        "PROCESS_VM_READ",
        "PROCESS_VM_WRITE",
        "PROCESS_VM_OPERATION",
    ];

    for entry in fs::read_dir(workspace_root().join("crates")).unwrap() {
        let src = entry.unwrap().path().join("src");
        if src.is_dir() {
            assert_source_omits(&src, &forbidden);
        }
    }
}

#[test]
fn mcp_crate_does_not_initialize_global_logger() {
    assert_source_omits(
        &workspace_root().join("crates/faustx-mcp/src"),
        &["set_logger", "set_boxed_logger", "diagnostics"],
    );
}

#[test]
fn public_markdown_relative_links_exist() {
    let root = workspace_root();
    let mut docs = Vec::new();
    for entry in fs::read_dir(root).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|ext| ext == "md")
            && path.file_name().is_some_and(|name| name != "AGENTS.md")
        {
            docs.push(path);
        }
    }
    let docs_dir = root.join("docs");
    if docs_dir.is_dir() {
        collect_markdown(&docs_dir, &mut docs);
    }

    let mut broken = Vec::new();
    for doc in docs {
        let content = fs::read_to_string(&doc).unwrap();
        let base_dir = doc.parent().unwrap();
        for (line_number, line) in content.lines().enumerate() {
            let mut rest = line;
            while let Some(open) = rest.find("](") {
                rest = &rest[open + 2..];
                let Some(close) = rest.find(')') else {
                    break;
                };
                let target = &rest[..close];
                rest = &rest[close + 1..];
                if target.starts_with("http://")
                    || target.starts_with("https://")
                    || target.starts_with('#')
                    || target.starts_with("mailto:")
                {
                    continue;
                }
                let path_part = target.split('#').next().unwrap_or("");
                if path_part.is_empty() {
                    continue;
                }
                let resolved = base_dir.join(path_part);
                if !resolved.exists() {
                    broken.push(format!(
                        "{}:{}: broken link ({target})",
                        doc.display(),
                        line_number + 1,
                    ));
                }
            }
        }
    }
    assert!(broken.is_empty(), "{}", broken.join("\n"));
}

fn collect_markdown(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            collect_markdown(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "md") {
            out.push(path);
        }
    }
}
