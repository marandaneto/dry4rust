use dry4rust::{
    find_duplicates, format_json, format_text, groups, CandidateKind, Options, Scanner,
};
use std::fs;
use std::path::Path;
use tempfile::TempDir;

fn write_file(dir: &TempDir, relative: &str, contents: &str) {
    let path = dir.path().join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
}

fn options(path: &Path) -> Options {
    Options {
        paths: vec![path.to_path_buf()],
        min_nodes: 10,
        ..Options::default()
    }
}

#[test]
fn finds_structural_duplicates_with_renamed_identifiers_and_literals() {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir,
        "src/lib.rs",
        r#"
fn alpha(items: &[i32]) -> i32 {
    let mut sum = 0;
    for item in items {
        if *item > 10 {
            sum += *item;
        }
    }
    sum
}

fn beta(values: &[i32]) -> i32 {
    let mut total = 100;
    for value in values {
        if *value > 20 {
            total += *value;
        }
    }
    total
}
"#,
    );

    let candidates = find_duplicates(&options(dir.path())).unwrap();
    assert_eq!(candidates.len(), 1);
    assert!(candidates[0].score >= 0.95);
    assert_eq!(candidates[0].left.qualname, "alpha");
    assert_eq!(candidates[0].right.qualname, "beta");
}

#[test]
fn reports_impl_method_qualified_names() {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir,
        "src/lib.rs",
        r#"
struct Parser;
impl Parser {
    fn parse_a(&self, input: &str) -> usize {
        let mut count = 0;
        for ch in input.chars() {
            if ch.is_ascii_digit() {
                count += 1;
            }
        }
        count
    }

    fn parse_b(&self, text: &str) -> usize {
        let mut total = 0;
        for c in text.chars() {
            if c.is_ascii_digit() {
                total += 1;
            }
        }
        total
    }
}
"#,
    );

    let candidates = find_duplicates(&options(dir.path())).unwrap();
    assert_eq!(candidates.len(), 1);
    assert!(candidates[0].left.qualname.contains("impl Parser::parse_a"));
    assert!(candidates[0]
        .right
        .qualname
        .contains("impl Parser::parse_b"));
}

#[test]
fn filters_short_functions_and_target_directory() {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir,
        "src/lib.rs",
        r#"
fn tiny_a() { println!("a"); }
fn tiny_b() { println!("b"); }
"#,
    );
    write_file(
        &dir,
        "target/generated.rs",
        r#"
fn generated_a(items: &[i32]) -> i32 {
    let mut sum = 0;
    for item in items { if *item > 1 { sum += *item; } }
    sum
}
fn generated_b(values: &[i32]) -> i32 {
    let mut total = 0;
    for value in values { if *value > 2 { total += *value; } }
    total
}
"#,
    );

    let candidates = find_duplicates(&options(dir.path())).unwrap();
    assert!(candidates.is_empty());
}

#[test]
fn supports_ignore_pragmas_and_ignores_pragma_text_in_strings() {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir,
        "src/lib.rs",
        r#"
fn alpha(items: &[i32]) -> i32 {
    let marker = "dry4rust: ignore-file";
    let mut sum = 0;
    let mut index = 0;
    while index < items.len() {
        sum += items[index];
        index += 1;
    }
    sum + marker.len() as i32
}

// dry4rust: ignore
fn beta(values: &[i32]) -> i32 {
    let marker = "dry4rust: ignore";
    let mut total = 0;
    for value in values { if *value > 20 { total += *value; } }
    total + marker.len() as i32
}

fn gamma(values: &[i32]) -> i32 {
    let marker = "dry4rust: ignore";
    let mut total = 0;
    for value in values { if *value > 20 { total += *value; } }
    total + marker.len() as i32
}
"#,
    );

    let candidates = find_duplicates(&options(dir.path())).unwrap();
    assert!(
        candidates.is_empty(),
        "ignored beta should not match gamma: {candidates:?}"
    );
}

#[test]
fn formats_text_json_and_groups() {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir,
        "src/lib.rs",
        r#"
fn one(items: &[i32]) -> i32 {
    let mut sum = 0;
    for item in items { if *item > 10 { sum += *item; } }
    sum
}
fn two(values: &[i32]) -> i32 {
    let mut total = 0;
    for value in values { if *value > 20 { total += *value; } }
    total
}
fn three(values: &[i32]) -> i32 {
    let mut total = 0;
    for value in values { if *value > 30 { total += *value; } }
    total
}
"#,
    );

    let candidates = find_duplicates(&options(dir.path())).unwrap();
    assert_eq!(candidates.len(), 3);
    let grouped = groups(&candidates);
    assert_eq!(grouped.len(), 1);
    assert_eq!(grouped[0].locations.len(), 3);

    let text = format_text(&candidates);
    assert!(text.contains("DUPLICATE GROUP"));
    assert!(text.contains("pairs=3"));

    let json = format_json(&candidates).unwrap();
    assert!(json.contains("\"candidates\""));
    assert!(json.contains("\"groups\""));
}

#[test]
fn supports_trait_impls_generics_and_lifetimes() {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir,
        "src/lib.rs",
        r#"
trait Render<'a> { fn render(&self, input: &'a str) -> Result<String, String>; }
struct User;
struct Admin;
impl<'a, T> Render<'a> for User where T: Clone {
    fn render(&self, input: &'a str) -> Result<String, String> {
        let mut output = String::new();
        for part in input.split(',') {
            if !part.is_empty() {
                output.push_str(part);
            }
        }
        Ok(output)
    }
}
impl<'a, T> Render<'a> for Admin where T: Clone {
    fn render(&self, text: &'a str) -> Result<String, String> {
        let mut result = String::new();
        for item in text.split(',') {
            if !item.is_empty() {
                result.push_str(item);
            }
        }
        Ok(result)
    }
}
"#,
    );
    let mut opts = options(dir.path());
    opts.candidate_kinds = [CandidateKind::Method].into_iter().collect();

    let candidates = find_duplicates(&opts).unwrap();
    assert_eq!(candidates.len(), 1);
    assert!(candidates[0].left.qualname.contains("impl Render"));
    assert!(candidates[0].left.qualname.contains("for User"));
}

#[test]
fn supports_macro_definitions_invocations_closures_async_unsafe_and_cfg() {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir,
        "src/lib.rs",
        r#"
macro_rules! first_macro {
    ($value:expr) => {{
        let mut total = 0;
        for item in $value { if *item > 1 { total += *item; } }
        total
    }};
}
macro_rules! second_macro {
    ($input:expr) => {{
        let mut sum = 0;
        for element in $input { if *element > 2 { sum += *element; } }
        sum
    }};
}

#[cfg(feature = "fast")]
fn closure_a(items: &[i32]) -> i32 {
    let work = |values: &[i32]| {
        let mut total = 0;
        for value in values { if *value > 1 { total += *value; } }
        total
    };
    work(items)
}
#[cfg(feature = "slow")]
fn closure_b(items: &[i32]) -> i32 {
    let work = |input: &[i32]| {
        let mut sum = 0;
        for item in input { if *item > 2 { sum += *item; } }
        sum
    };
    work(items)
}

async fn async_a(ptr: *const i32) -> i32 {
    let value = async {
        unsafe {
            if ptr.is_null() { 0 } else { *ptr }
        }
    };
    value.await
}
async fn async_b(raw: *const i32) -> i32 {
    let value = async {
        unsafe {
            if raw.is_null() { 1 } else { *raw }
        }
    };
    value.await
}
"#,
    );

    let mut opts = options(dir.path());
    opts.min_lines = 3;
    opts.min_nodes = 6;
    opts.show_snippets = true;
    let units = Scanner::new(opts.clone()).scan().unwrap();
    assert!(units
        .iter()
        .any(|unit| unit.location.kind == CandidateKind::MacroDefinition));
    assert!(units
        .iter()
        .any(|unit| unit.location.kind == CandidateKind::Closure));
    assert!(units
        .iter()
        .any(|unit| unit.location.kind == CandidateKind::AsyncBlock));
    assert!(units.iter().any(|unit| !unit.location.cfgs.is_empty()));
    assert!(units.iter().any(|unit| unit.location.snippet.is_some()));

    let candidates = find_duplicates(&opts).unwrap();
    assert!(candidates.iter().any(|candidate| {
        candidate.left.kind == CandidateKind::MacroDefinition
            || candidate.right.kind == CandidateKind::MacroDefinition
    }));
}

#[test]
fn supports_jsonl_output() {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir,
        "src/lib.rs",
        r#"
fn a(items: &[i32]) -> i32 {
    let mut total = 0;
    for value in items { if *value > 1 { total += *value; } }
    total
}
fn b(items: &[i32]) -> i32 {
    let mut total = 0;
    for value in items { if *value > 2 { total += *value; } }
    total
}
"#,
    );
    let candidates = find_duplicates(&options(dir.path())).unwrap();
    let jsonl = dry4rust::format_jsonl(&candidates).unwrap();
    assert!(jsonl
        .lines()
        .any(|line| line.contains("\"type\":\"candidate\"")));
    assert!(jsonl
        .lines()
        .any(|line| line.contains("\"type\":\"group\"")));
}

#[test]
fn supports_cargo_workspace_package_scanning_and_relative_config_excludes() {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir,
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/*\"]\n",
    );
    write_file(
        &dir,
        "crates/a/Cargo.toml",
        "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(
        &dir,
        "crates/b/Cargo.toml",
        "[package]\nname = \"b\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(
        &dir,
        "crates/a/src/lib.rs",
        r#"
fn a(items: &[i32]) -> i32 {
    let mut total = 0;
    for value in items { if *value > 1 { total += *value; } }
    total
}
fn b(items: &[i32]) -> i32 {
    let mut total = 0;
    for value in items { if *value > 2 { total += *value; } }
    total
}
"#,
    );
    write_file(
        &dir,
        "crates/b/src/lib.rs",
        r#"
fn c(items: &[i32]) -> i32 {
    let mut total = 0;
    for value in items { if *value > 1 { total += *value; } }
    total
}
fn d(items: &[i32]) -> i32 {
    let mut total = 0;
    for value in items { if *value > 2 { total += *value; } }
    total
}
"#,
    );

    let mut opts = options(dir.path());
    opts.workspace = true;
    opts.manifest_path = Some(dir.path().join("Cargo.toml"));
    opts.packages = vec!["b".to_string()];
    let candidates = find_duplicates(&opts).unwrap();
    assert!(!candidates.is_empty());
    assert!(candidates
        .iter()
        .all(|candidate| candidate.left.file.contains("crates/b")
            && candidate.right.file.contains("crates/b")));

    let mut excluded = options(dir.path());
    excluded.paths = vec![dir.path().join("crates/b/src")];
    excluded.excludes = vec![dir
        .path()
        .join("crates/b/src/lib.rs")
        .to_string_lossy()
        .to_string()];
    assert!(find_duplicates(&excluded).unwrap().is_empty());
}

#[test]
fn workspace_scanning_includes_root_package_and_honors_workspace_exclude() {
    let dir = TempDir::new().unwrap();
    write_file(
        &dir,
        "Cargo.toml",
        "[package]\nname = \"root\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[workspace]\nmembers = [\"crates/*\"]\nexclude = [\"crates/excluded\"]\n",
    );
    write_file(
        &dir,
        "crates/excluded/Cargo.toml",
        "[package]\nname = \"excluded\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    );
    write_file(
        &dir,
        "src/lib.rs",
        r#"
fn root_a(items: &[i32]) -> i32 {
    let mut total = 0;
    for value in items { if *value > 1 { total += *value; } }
    total
}
fn root_b(items: &[i32]) -> i32 {
    let mut total = 0;
    for value in items { if *value > 2 { total += *value; } }
    total
}
"#,
    );
    write_file(
        &dir,
        "crates/excluded/src/lib.rs",
        r#"
fn excluded_a(items: &[i32]) -> i32 {
    let mut total = 0;
    for value in items { if *value > 1 { total += *value; } }
    total
}
fn excluded_b(items: &[i32]) -> i32 {
    let mut total = 0;
    for value in items { if *value > 2 { total += *value; } }
    total
}
"#,
    );

    let mut opts = options(dir.path());
    opts.workspace = true;
    opts.manifest_path = Some(dir.path().join("Cargo.toml"));
    let candidates = find_duplicates(&opts).unwrap();
    assert!(!candidates.is_empty());
    assert!(candidates
        .iter()
        .all(|candidate| !candidate.left.file.contains("excluded")
            && !candidate.right.file.contains("excluded")));
    assert!(candidates
        .iter()
        .any(|candidate| candidate.left.file.contains("src/lib.rs")
            && candidate.right.file.contains("src/lib.rs")));
}
