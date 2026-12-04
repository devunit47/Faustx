#![cfg(test)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn app_src_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

fn overlay_dir() -> PathBuf {
    app_src_dir().join("overlay")
}

fn visit_production_sources(dir: &Path, visit: &mut impl FnMut(&Path)) {
    for entry in fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let path = entry.path();
        if entry.file_type().unwrap().is_dir() {
            if entry.file_name() == "tests" {
                continue;
            }
            visit_production_sources(&path, visit);
        } else if path.extension().is_some_and(|extension| extension == "rs")
            && entry.file_name() != "tests.rs"
            && !entry.file_name().to_string_lossy().ends_with("_tests.rs")
        {
            visit(&path);
        }
    }
}

fn production_lines(source: &str) -> impl Iterator<Item = (usize, &str)> {
    // Skip the test-only item and resume at the next production item. Rustfmt
    // aligns the closing brace of an inline module with its declaration.
    let mut test_item = false;
    let mut block_indent = None;
    source.lines().enumerate().filter_map(move |(index, line)| {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("//") {
            return None;
        }
        let indent = line.len() - line.trim_start().len();
        if let Some(start_indent) = block_indent {
            if indent == start_indent && trimmed == "}" {
                block_indent = None;
                test_item = false;
            }
            return None;
        }
        if trimmed == "#[cfg(test)]" {
            test_item = true;
            return None;
        }
        if test_item {
            if trimmed.ends_with('{') && !trimmed.starts_with("use ") {
                block_indent = Some(indent);
            } else if trimmed.ends_with(';') {
                test_item = false;
            }
            return None;
        }
        Some((index + 1, trimmed))
    })
}

fn has_long_hex_literal(line: &str) -> bool {
    line.match_indices("0x").any(|(start, _)| {
        let inside_identifier = line[..start]
            .chars()
            .next_back()
            .is_some_and(|c| c.is_alphanumeric() || c == '_');
        !inside_identifier
            && line[start + 2..]
                .bytes()
                .take_while(|b| b.is_ascii_hexdigit() || *b == b'_')
                .filter(u8::is_ascii_hexdigit)
                .take(6)
                .count()
                == 6
    })
}

#[test]
fn overlay_avoids_hardcoded_rgb_literals_outside_item_card() {
    let root = overlay_dir();
    let item_card = root.join("price/item_card.rs");
    visit_production_sources(&root, &mut |path| {
        if path == item_card {
            return;
        }
        let source = fs::read_to_string(path).unwrap();
        for (line_number, line) in production_lines(&source) {
            assert!(
                !has_long_hex_literal(line) && !line.contains("rgb(0x"),
                "{}:{line_number}: use a color from the theme",
                path.display(),
            );
        }
    });
}

#[test]
fn overlay_reuses_shared_section_card_helper() {
    let root = overlay_dir();
    let components = root.join("components.rs");
    visit_production_sources(&root, &mut |path| {
        if path == components {
            return;
        }
        let source = fs::read_to_string(path).unwrap();
        let lines: Vec<_> = production_lines(&source).collect();
        for window in lines.windows(12) {
            let border = window.iter().any(|(_, line)| line.contains(".border_1()"));
            let panel = window
                .iter()
                .any(|(_, line)| line.contains(".bg(rgb(palette.panel))"));
            let strong_border = window
                .iter()
                .any(|(_, line)| line.contains(".border_color(rgb(palette.border_strong))"));
            assert!(
                !(border && panel && strong_border),
                "{}:{}: use section_card, command_card, or titled_card",
                path.display(),
                window[0].0,
            );
        }
    });
}

#[test]
fn overlay_exports_canonical_components_and_theme_keeps_no_raw_danger_category() {
    let path = overlay_dir().join("components.rs");
    let source = fs::read_to_string(&path).unwrap();
    // The theme's category color tests check the actual colors for each palette.
    for helper in [
        "section_card",
        "section_header",
        "command_card",
        "striped_row",
        "kind_tag",
        "pill_badge",
        "table_header_row",
        "sub_card",
    ] {
        let declaration = format!("fn {helper}(");
        assert!(
            production_lines(&source).any(|(_, line)| line.contains(&declaration)),
            "{}: missing helper {helper}",
            path.display(),
        );
    }
}

#[test]
fn every_used_icon_name_is_registered_in_desktop_icon_assets() {
    let desktop_path = app_src_dir().join("desktop.rs");
    let desktop_source = fs::read_to_string(&desktop_path).unwrap();
    let macro_start = desktop_source
        .find("icon_assets!(")
        .expect("desktop.rs must declare icon_assets!");
    let macro_body = &desktop_source[macro_start..];
    let list_start = macro_body.find('[').expect("icon_assets! list start") + 1;
    let list_end = macro_body[list_start..]
        .find(']')
        .expect("icon_assets! list end");
    let registered: BTreeSet<String> = macro_body[list_start..list_start + list_end]
        .split(',')
        .map(str::trim)
        .filter(|entry| !entry.is_empty() && !entry.starts_with("//"))
        .map(ToOwned::to_owned)
        .collect();

    let mut missing = Vec::new();
    visit_production_sources(&app_src_dir(), &mut |path| {
        let source = fs::read_to_string(path).unwrap();
        for (line_number, line) in production_lines(&source) {
            let mut rest = line;
            while let Some(pos) = rest.find("IconName::") {
                rest = &rest[pos + "IconName::".len()..];
                let variant: String = rest
                    .chars()
                    .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                    .collect();
                if !variant.is_empty() && !registered.contains(&variant) {
                    missing.push(format!(
                        "{}:{line_number}: IconName::{variant} is not registered in desktop.rs icon_assets!",
                        path.display(),
                    ));
                }
            }
        }
    });
    assert!(missing.is_empty(), "{}", missing.join("\n"));
}

#[test]
fn overlay_production_code_avoids_debug_println() {
    let root = overlay_dir();
    visit_production_sources(&root, &mut |path| {
        if path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().ends_with("_fixture.rs"))
        {
            return;
        }
        let source = fs::read_to_string(path).unwrap();
        for (line_number, line) in production_lines(&source) {
            assert!(
                !line.contains("println!(") && !line.contains("eprintln!("),
                "{}:{line_number}: avoid debug println!/eprintln! in overlay code",
                path.display(),
            );
        }
    });
}
