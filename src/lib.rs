use globset::{Glob, GlobSet, GlobSetBuilder};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use tree_sitter::{Node as TsNode, Parser};
use walkdir::{DirEntry, WalkDir};

const DEFAULT_THRESHOLD: f64 = 0.82;
const DEFAULT_MIN_LINES: usize = 4;
const DEFAULT_MIN_NODES: usize = 20;

#[derive(Debug, Clone, PartialEq)]
pub struct Options {
    pub paths: Vec<PathBuf>,
    pub threshold: f64,
    pub min_lines: usize,
    pub min_nodes: usize,
    pub format: OutputFormat,
    pub excludes: Vec<String>,
    pub strict: bool,
    pub candidate_kinds: BTreeSet<CandidateKind>,
    pub manifest_path: Option<PathBuf>,
    pub workspace: bool,
    pub packages: Vec<String>,
    pub show_snippets: bool,
    pub context_lines: usize,
    pub help: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputFormat {
    Text,
    Json,
    Jsonl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CandidateKind {
    Function,
    Method,
    Closure,
    MatchArm,
    ImplBlock,
    MacroDefinition,
    MacroInvocation,
    AsyncBlock,
}

impl CandidateKind {
    fn label(self) -> &'static str {
        match self {
            CandidateKind::Function => "function",
            CandidateKind::Method => "method",
            CandidateKind::Closure => "closure",
            CandidateKind::MatchArm => "match-arm",
            CandidateKind::ImplBlock => "impl-block",
            CandidateKind::MacroDefinition => "macro-definition",
            CandidateKind::MacroInvocation => "macro-invocation",
            CandidateKind::AsyncBlock => "async-block",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Location {
    pub file: String,
    pub start_line: usize,
    pub end_line: usize,
    pub qualname: String,
    pub kind: CandidateKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attributes: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cfgs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Candidate {
    pub score: f64,
    pub left: Location,
    pub right: Location,
    pub left_nodes: usize,
    pub right_nodes: usize,
    pub shared_fingerprints: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DuplicateGroup {
    pub score: f64,
    pub average_score: f64,
    pub duplicated_lines: usize,
    pub locations: Vec<Location>,
    pub pairs: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct JsonOutput {
    candidates: Vec<Candidate>,
    groups: Vec<DuplicateGroup>,
}

#[derive(Debug)]
pub enum Error {
    InvalidArgs(String),
    Io(std::io::Error),
    Parse { file: PathBuf, message: String },
    Config { file: PathBuf, message: String },
    Json(serde_json::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::InvalidArgs(msg) => write!(f, "{msg}"),
            Error::Io(err) => write!(f, "{err}"),
            Error::Parse { file, message } => write!(f, "{}: {message}", file.display()),
            Error::Config { file, message } => write!(f, "{}: {message}", file.display()),
            Error::Json(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(value: std::io::Error) -> Self {
        Error::Io(value)
    }
}

impl From<serde_json::Error> for Error {
    fn from(value: serde_json::Error) -> Self {
        Error::Json(value)
    }
}

impl Default for Options {
    fn default() -> Self {
        Self {
            paths: vec![PathBuf::from(".")],
            threshold: DEFAULT_THRESHOLD,
            min_lines: DEFAULT_MIN_LINES,
            min_nodes: DEFAULT_MIN_NODES,
            format: OutputFormat::Text,
            excludes: Vec::new(),
            strict: false,
            candidate_kinds: default_candidate_kinds(),
            manifest_path: None,
            workspace: false,
            packages: Vec::new(),
            show_snippets: false,
            context_lines: 2,
            help: false,
        }
    }
}

#[derive(Debug, Default)]
struct CliOverrides {
    paths: Option<Vec<PathBuf>>,
    threshold: Option<f64>,
    min_lines: Option<usize>,
    min_nodes: Option<usize>,
    format: Option<OutputFormat>,
    excludes: Vec<String>,
    strict: Option<bool>,
    candidate_kinds: Option<BTreeSet<CandidateKind>>,
    manifest_path: Option<PathBuf>,
    workspace: Option<bool>,
    packages: Vec<String>,
    show_snippets: Option<bool>,
    context_lines: Option<usize>,
    help: bool,
}

fn default_candidate_kinds() -> BTreeSet<CandidateKind> {
    [
        CandidateKind::Function,
        CandidateKind::Method,
        CandidateKind::Closure,
        CandidateKind::MatchArm,
        CandidateKind::ImplBlock,
        CandidateKind::MacroDefinition,
        CandidateKind::MacroInvocation,
        CandidateKind::AsyncBlock,
    ]
    .into_iter()
    .collect()
}

pub fn usage() -> &'static str {
    "Usage: dry4rust [options] [file-or-directory ...]\n\nFind fuzzy structural duplicate Rust code.\n\nOptions:\n  --threshold N       Similarity threshold (default: 0.82)\n  --min-lines N       Minimum source lines per candidate (default: 4)\n  --min-nodes N       Minimum normalized nodes per candidate (default: 20)\n  --format F          Output format: text, json, or jsonl (default: text)\n  --exclude GLOB      Exclude files or directories matching GLOB (repeatable)\n  --strict            Fail when a Rust file has parse errors\n  --kinds LIST        Candidate kinds: functions,methods,closures,match-arms,impl-blocks,macros,async-blocks\n  --workspace         Scan Cargo workspace members\n  --package NAME      Scan one Cargo package in a workspace (repeatable)\n  --manifest-path P   Cargo.toml path for workspace/package discovery\n  --show-snippets     Include source snippets in output\n  --context N         Snippet context lines (default: 2)\n  --json              Alias for --format json\n  --jsonl             Alias for --format jsonl\n  --text              Alias for --format text\n  -h, --help          Show this help\n\nConfig:\n  dry4rust loads the nearest .dry4rust.toml from the current directory or an ancestor.\n"
}

pub fn parse_args<I, S>(args: I) -> Result<Options, Error>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let overrides = parse_cli(args.into_iter().map(Into::into).collect())?;
    if overrides.help {
        return Ok(Options {
            help: true,
            ..Options::default()
        });
    }

    let mut options = if let Some(config_path) = find_config(Path::new(".")) {
        load_config(&config_path)?
    } else {
        Options::default()
    };

    if let Some(paths) = overrides.paths {
        options.paths = paths;
    }
    if let Some(threshold) = overrides.threshold {
        options.threshold = threshold;
    }
    if let Some(min_lines) = overrides.min_lines {
        options.min_lines = min_lines;
    }
    if let Some(min_nodes) = overrides.min_nodes {
        options.min_nodes = min_nodes;
    }
    if let Some(format) = overrides.format {
        options.format = format;
    }
    if let Some(strict) = overrides.strict {
        options.strict = strict;
    }
    if let Some(candidate_kinds) = overrides.candidate_kinds {
        options.candidate_kinds = candidate_kinds;
    }
    if let Some(manifest_path) = overrides.manifest_path {
        options.manifest_path = Some(manifest_path);
    }
    if let Some(workspace) = overrides.workspace {
        options.workspace = workspace;
    }
    if !overrides.packages.is_empty() {
        options.packages = overrides.packages;
    }
    if let Some(show_snippets) = overrides.show_snippets {
        options.show_snippets = show_snippets;
    }
    if let Some(context_lines) = overrides.context_lines {
        options.context_lines = context_lines;
    }
    options.excludes.extend(overrides.excludes);
    validate_options(&options)?;
    Ok(options)
}

fn parse_cli(args: Vec<String>) -> Result<CliOverrides, Error> {
    let mut overrides = CliOverrides::default();
    let mut paths = Vec::new();
    let mut index = 0;

    while index < args.len() {
        let arg = &args[index];
        match arg.as_str() {
            "-h" | "--help" => overrides.help = true,
            "--json" => overrides.format = Some(OutputFormat::Json),
            "--jsonl" => overrides.format = Some(OutputFormat::Jsonl),
            "--text" => overrides.format = Some(OutputFormat::Text),
            "--strict" => overrides.strict = Some(true),
            "--workspace" => overrides.workspace = Some(true),
            "--show-snippets" => overrides.show_snippets = Some(true),
            "--threshold" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| missing_value("--threshold"))?;
                overrides.threshold = Some(
                    value
                        .parse()
                        .map_err(|_| invalid_value("--threshold", value))?,
                );
            }
            "--min-lines" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| missing_value("--min-lines"))?;
                overrides.min_lines = Some(
                    value
                        .parse()
                        .map_err(|_| invalid_value("--min-lines", value))?,
                );
            }
            "--min-nodes" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| missing_value("--min-nodes"))?;
                overrides.min_nodes = Some(
                    value
                        .parse()
                        .map_err(|_| invalid_value("--min-nodes", value))?,
                );
            }
            "--format" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| missing_value("--format"))?;
                overrides.format = Some(parse_format(value)?);
            }
            "--exclude" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| missing_value("--exclude"))?;
                overrides.excludes.push(value.clone());
            }
            "--kinds" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| missing_value("--kinds"))?;
                overrides.candidate_kinds = Some(parse_candidate_kinds(value)?);
            }
            "--package" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| missing_value("--package"))?;
                overrides.packages.push(value.clone());
            }
            "--manifest-path" => {
                index += 1;
                let value = args
                    .get(index)
                    .ok_or_else(|| missing_value("--manifest-path"))?;
                overrides.manifest_path = Some(PathBuf::from(value));
            }
            "--context" => {
                index += 1;
                let value = args.get(index).ok_or_else(|| missing_value("--context"))?;
                overrides.context_lines = Some(
                    value
                        .parse()
                        .map_err(|_| invalid_value("--context", value))?,
                );
            }
            _ if arg.starts_with("--threshold=") => {
                let value = &arg[12..];
                overrides.threshold = Some(
                    value
                        .parse()
                        .map_err(|_| invalid_value("--threshold", value))?,
                );
            }
            _ if arg.starts_with("--min-lines=") => {
                let value = &arg[12..];
                overrides.min_lines = Some(
                    value
                        .parse()
                        .map_err(|_| invalid_value("--min-lines", value))?,
                );
            }
            _ if arg.starts_with("--min-nodes=") => {
                let value = &arg[12..];
                overrides.min_nodes = Some(
                    value
                        .parse()
                        .map_err(|_| invalid_value("--min-nodes", value))?,
                );
            }
            _ if arg.starts_with("--format=") => {
                overrides.format = Some(parse_format(&arg[9..])?);
            }
            _ if arg.starts_with("--exclude=") => {
                overrides.excludes.push(arg[10..].to_string());
            }
            _ if arg.starts_with("--kinds=") => {
                overrides.candidate_kinds = Some(parse_candidate_kinds(&arg[8..])?);
            }
            _ if arg.starts_with("--package=") => {
                overrides.packages.push(arg[10..].to_string());
            }
            _ if arg.starts_with("--manifest-path=") => {
                overrides.manifest_path = Some(PathBuf::from(&arg[16..]));
            }
            _ if arg.starts_with("--context=") => {
                let value = &arg[10..];
                overrides.context_lines = Some(
                    value
                        .parse()
                        .map_err(|_| invalid_value("--context", value))?,
                );
            }
            _ if arg.starts_with('-') => {
                return Err(Error::InvalidArgs(format!("unknown option: {arg}")))
            }
            _ => paths.push(PathBuf::from(arg)),
        }
        index += 1;
    }

    if !paths.is_empty() {
        overrides.paths = Some(paths);
    }
    Ok(overrides)
}

fn missing_value(flag: &str) -> Error {
    Error::InvalidArgs(format!("missing value for {flag}"))
}

fn invalid_value(flag: &str, value: &str) -> Error {
    Error::InvalidArgs(format!("invalid value for {flag}: {value}"))
}

fn parse_format(value: &str) -> Result<OutputFormat, Error> {
    match value {
        "text" => Ok(OutputFormat::Text),
        "json" => Ok(OutputFormat::Json),
        "jsonl" => Ok(OutputFormat::Jsonl),
        _ => Err(Error::InvalidArgs(format!(
            "invalid value for --format: {value}"
        ))),
    }
}

fn parse_candidate_kinds(value: &str) -> Result<BTreeSet<CandidateKind>, Error> {
    let mut kinds = BTreeSet::new();
    for raw in value.split(',') {
        let item = raw.trim();
        let parsed = match item {
            "function" | "functions" => CandidateKind::Function,
            "method" | "methods" => CandidateKind::Method,
            "closure" | "closures" => CandidateKind::Closure,
            "match-arm" | "match-arms" | "match_arm" | "match_arms" => CandidateKind::MatchArm,
            "impl-block" | "impl-blocks" | "impl" | "impls" => CandidateKind::ImplBlock,
            "macro-definition" | "macro-definitions" | "macro-definition-item" => {
                CandidateKind::MacroDefinition
            }
            "macro-invocation" | "macro-invocations" => CandidateKind::MacroInvocation,
            "macro" | "macros" => {
                kinds.insert(CandidateKind::MacroDefinition);
                kinds.insert(CandidateKind::MacroInvocation);
                continue;
            }
            "async-block" | "async-blocks" => CandidateKind::AsyncBlock,
            "all" => {
                kinds.extend(default_candidate_kinds());
                continue;
            }
            "" => continue,
            _ => {
                return Err(Error::InvalidArgs(format!(
                    "invalid candidate kind: {item}"
                )))
            }
        };
        kinds.insert(parsed);
    }
    if kinds.is_empty() {
        return Err(Error::InvalidArgs("--kinds must not be empty".to_string()));
    }
    Ok(kinds)
}

fn validate_options(options: &Options) -> Result<(), Error> {
    if !(0.0..=1.0).contains(&options.threshold) {
        return Err(Error::InvalidArgs(
            "--threshold must be between 0 and 1".to_string(),
        ));
    }
    if options.min_lines == 0 {
        return Err(Error::InvalidArgs(
            "--min-lines must be greater than 0".to_string(),
        ));
    }
    if options.min_nodes == 0 {
        return Err(Error::InvalidArgs(
            "--min-nodes must be greater than 0".to_string(),
        ));
    }
    if options.candidate_kinds.is_empty() {
        return Err(Error::InvalidArgs(
            "at least one candidate kind must be enabled".to_string(),
        ));
    }
    Ok(())
}

fn find_config(start: &Path) -> Option<PathBuf> {
    let mut dir = fs::canonicalize(start).ok()?;
    loop {
        let candidate = dir.join(".dry4rust.toml");
        if candidate.is_file() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn load_config(path: &Path) -> Result<Options, Error> {
    let text = fs::read_to_string(path)?;
    let value: toml::Value = toml::from_str(&text).map_err(|err| Error::Config {
        file: path.to_path_buf(),
        message: err.to_string(),
    })?;

    let table = config_table(&value).unwrap_or(&value);
    let mut options = Options::default();
    let base = path.parent().unwrap_or_else(|| Path::new("."));

    if let Some(value) = table.get("threshold") {
        options.threshold = toml_number(value).ok_or_else(|| Error::Config {
            file: path.to_path_buf(),
            message: "threshold must be a number".to_string(),
        })?;
    }
    if let Some(value) = table.get("min-lines").or_else(|| table.get("min_lines")) {
        options.min_lines = toml_positive_usize(value, "min-lines", path)?;
    }
    if let Some(value) = table.get("min-nodes").or_else(|| table.get("min_nodes")) {
        options.min_nodes = toml_positive_usize(value, "min-nodes", path)?;
    }
    if let Some(value) = table.get("format").and_then(toml::Value::as_str) {
        options.format = parse_format(value)?;
    }
    if let Some(value) = table.get("strict").and_then(toml::Value::as_bool) {
        options.strict = value;
    }
    if let Some(value) = table
        .get("candidate-kinds")
        .or_else(|| table.get("candidate_kinds"))
    {
        options.candidate_kinds = parse_config_candidate_kinds(value, path)?;
    }
    if let Some(value) = table
        .get("manifest-path")
        .or_else(|| table.get("manifest_path"))
        .and_then(toml::Value::as_str)
    {
        options.manifest_path = Some(base.join(value));
    }
    if let Some(value) = table.get("workspace").and_then(toml::Value::as_bool) {
        options.workspace = value;
    }
    if let Some(packages) = table
        .get("packages")
        .or_else(|| table.get("package"))
        .and_then(toml::Value::as_array)
    {
        options.packages = packages
            .iter()
            .filter_map(toml::Value::as_str)
            .map(ToString::to_string)
            .collect();
    }
    if let Some(value) = table
        .get("show-snippets")
        .or_else(|| table.get("show_snippets"))
        .and_then(toml::Value::as_bool)
    {
        options.show_snippets = value;
    }
    if let Some(value) = table
        .get("context-lines")
        .or_else(|| table.get("context_lines"))
    {
        options.context_lines = toml_nonnegative_usize(value, "context-lines", path)?;
    }
    if let Some(paths) = table.get("paths").and_then(toml::Value::as_array) {
        options.paths = paths
            .iter()
            .filter_map(toml::Value::as_str)
            .map(|path| base.join(path))
            .collect();
    }
    if let Some(excludes) = table
        .get("exclude")
        .or_else(|| table.get("excludes"))
        .and_then(toml::Value::as_array)
    {
        options.excludes = excludes
            .iter()
            .filter_map(toml::Value::as_str)
            .flat_map(|pattern| config_exclude_patterns(base, pattern))
            .collect();
    }
    validate_options(&options)?;
    Ok(options)
}

fn toml_number(value: &toml::Value) -> Option<f64> {
    value
        .as_float()
        .or_else(|| value.as_integer().map(|integer| integer as f64))
}

fn toml_positive_usize(value: &toml::Value, key: &str, path: &Path) -> Result<usize, Error> {
    let integer = value.as_integer().ok_or_else(|| Error::Config {
        file: path.to_path_buf(),
        message: format!("{key} must be a positive integer"),
    })?;
    if integer <= 0 {
        return Err(Error::Config {
            file: path.to_path_buf(),
            message: format!("{key} must be greater than 0"),
        });
    }
    Ok(integer as usize)
}

fn toml_nonnegative_usize(value: &toml::Value, key: &str, path: &Path) -> Result<usize, Error> {
    let integer = value.as_integer().ok_or_else(|| Error::Config {
        file: path.to_path_buf(),
        message: format!("{key} must be a non-negative integer"),
    })?;
    if integer < 0 {
        return Err(Error::Config {
            file: path.to_path_buf(),
            message: format!("{key} must be non-negative"),
        });
    }
    Ok(integer as usize)
}

fn parse_config_candidate_kinds(
    value: &toml::Value,
    path: &Path,
) -> Result<BTreeSet<CandidateKind>, Error> {
    if let Some(text) = value.as_str() {
        return parse_candidate_kinds(text).map_err(|err| Error::Config {
            file: path.to_path_buf(),
            message: err.to_string(),
        });
    }
    let Some(array) = value.as_array() else {
        return Err(Error::Config {
            file: path.to_path_buf(),
            message: "candidate-kinds must be a string or array".to_string(),
        });
    };
    let joined = array
        .iter()
        .filter_map(toml::Value::as_str)
        .collect::<Vec<_>>()
        .join(",");
    parse_candidate_kinds(&joined).map_err(|err| Error::Config {
        file: path.to_path_buf(),
        message: err.to_string(),
    })
}

fn config_exclude_patterns(base: &Path, pattern: &str) -> Vec<String> {
    let mut patterns = vec![pattern.to_string()];
    if !Path::new(pattern).is_absolute() {
        patterns.push(base.join(pattern).to_string_lossy().to_string());
    }
    patterns
}

fn config_table(value: &toml::Value) -> Option<&toml::Value> {
    value
        .get("tool")
        .and_then(|tool| tool.get("dry4rust"))
        .or_else(|| value.get("dry4rust"))
}

#[derive(Debug, Clone)]
pub struct ScanUnit {
    pub location: Location,
    pub nodes: usize,
    pub weight: usize,
    pub shape_key: String,
    fingerprints: HashMap<String, usize>,
}

pub struct Scanner {
    pub options: Options,
}

impl Scanner {
    pub fn new(options: Options) -> Self {
        Self { options }
    }

    pub fn scan(&self) -> Result<Vec<ScanUnit>, Error> {
        let files = files_for_options(&self.options)?;
        let mut entries = Vec::new();
        for file in files {
            entries.extend(scan_file(&file, &self.options)?);
        }
        Ok(entries)
    }
}

pub struct DuplicateDetector {
    pub options: Options,
}

impl DuplicateDetector {
    pub fn new(options: Options) -> Self {
        Self { options }
    }

    pub fn find_duplicates(&self) -> Result<Vec<Candidate>, Error> {
        let entries = Scanner::new(self.options.clone()).scan()?;
        Ok(self.find_duplicates_in_units(&entries))
    }

    pub fn find_duplicates_in_units(&self, entries: &[ScanUnit]) -> Vec<Candidate> {
        let mut candidates = Vec::new();
        for left_index in 0..entries.len() {
            for right_index in (left_index + 1)..entries.len() {
                let left = &entries[left_index];
                let right = &entries[right_index];
                if !might_match(left, right, self.options.threshold) {
                    continue;
                }
                let (score, shared) = similarity(left, right);
                if score >= self.options.threshold {
                    candidates.push(Candidate {
                        score,
                        left: left.location.clone(),
                        right: right.location.clone(),
                        left_nodes: left.nodes,
                        right_nodes: right.nodes,
                        shared_fingerprints: shared,
                    });
                }
            }
        }

        candidates.sort_by(|a, b| {
            b.score
                .partial_cmp(&a.score)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.left.file.cmp(&b.left.file))
                .then_with(|| a.left.start_line.cmp(&b.left.start_line))
                .then_with(|| a.right.file.cmp(&b.right.file))
                .then_with(|| a.right.start_line.cmp(&b.right.start_line))
        });
        candidates
    }
}

pub struct Normalizer;

impl Normalizer {
    pub fn normalized_source(source: &str) -> Result<String, Error> {
        let mut parser = Parser::new();
        parser
            .set_language(tree_sitter_rust::language())
            .map_err(|err| Error::InvalidArgs(err.to_string()))?;
        let tree = parser
            .parse(source, None)
            .ok_or_else(|| Error::InvalidArgs("parser returned no tree for source".to_string()))?;
        let normalized = normalize_node(tree.root_node(), source.as_bytes()).ok_or_else(|| {
            Error::InvalidArgs("source did not produce a normalized tree".to_string())
        })?;
        Ok(serialize_node(&normalized))
    }
}

pub fn find_duplicates(options: &Options) -> Result<Vec<Candidate>, Error> {
    DuplicateDetector::new(options.clone()).find_duplicates()
}

fn files_for_options(options: &Options) -> Result<Vec<PathBuf>, Error> {
    let paths = effective_paths(options)?;
    files_for_paths(&paths, &options.excludes)
}

fn effective_paths(options: &Options) -> Result<Vec<PathBuf>, Error> {
    if options.workspace || !options.packages.is_empty() {
        return cargo_workspace_paths(options);
    }
    if let Some(manifest_path) = &options.manifest_path {
        if options.paths == vec![PathBuf::from(".")] {
            let manifest = normalize_manifest_path(manifest_path);
            return Ok(vec![manifest
                .parent()
                .unwrap_or_else(|| Path::new("."))
                .to_path_buf()]);
        }
    }
    Ok(options.paths.clone())
}

fn cargo_workspace_paths(options: &Options) -> Result<Vec<PathBuf>, Error> {
    let manifest = normalize_manifest_path(
        options
            .manifest_path
            .as_deref()
            .unwrap_or_else(|| Path::new("Cargo.toml")),
    );
    let root_manifest = find_workspace_manifest(&manifest).unwrap_or(manifest);
    let root = root_manifest.parent().unwrap_or_else(|| Path::new("."));
    let text = fs::read_to_string(&root_manifest)?;
    let value: toml::Value = toml::from_str(&text).map_err(|err| Error::Config {
        file: root_manifest.clone(),
        message: err.to_string(),
    })?;

    let mut member_dirs = Vec::new();
    if value.get("package").is_some() {
        member_dirs.push(root.to_path_buf());
    }
    if let Some(members) = value
        .get("workspace")
        .and_then(|workspace| workspace.get("members"))
        .and_then(toml::Value::as_array)
    {
        for member in members.iter().filter_map(toml::Value::as_str) {
            let pattern = root.join(member).to_string_lossy().to_string();
            let matches = glob::glob(&pattern).map_err(|err| Error::Config {
                file: root_manifest.clone(),
                message: err.to_string(),
            })?;
            for path in matches.flatten() {
                if path.join("Cargo.toml").is_file() {
                    member_dirs.push(path);
                }
            }
        }
    } else if member_dirs.is_empty() {
        member_dirs.push(root.to_path_buf());
    }

    let excluded_dirs = workspace_excludes(&value, root);
    member_dirs.retain(|dir| {
        !excluded_dirs
            .iter()
            .any(|excluded| same_path_or_child(dir, excluded))
    });

    if options.packages.is_empty() {
        member_dirs.sort();
        member_dirs.dedup();
        return Ok(member_dirs);
    }

    let wanted: BTreeSet<_> = options.packages.iter().cloned().collect();
    let mut selected = Vec::new();
    for dir in member_dirs {
        let cargo_toml = dir.join("Cargo.toml");
        if package_name(&cargo_toml)?.is_some_and(|name| wanted.contains(&name)) {
            selected.push(dir);
        }
    }
    if selected.is_empty() {
        return Err(Error::InvalidArgs(format!(
            "no matching Cargo packages found for: {}",
            options.packages.join(", ")
        )));
    }
    Ok(selected)
}

fn workspace_excludes(value: &toml::Value, root: &Path) -> Vec<PathBuf> {
    let mut excluded = Vec::new();
    for exclude in value
        .get("workspace")
        .and_then(|workspace| workspace.get("exclude"))
        .and_then(toml::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(toml::Value::as_str)
    {
        let pattern = root.join(exclude).to_string_lossy().to_string();
        if let Ok(matches) = glob::glob(&pattern) {
            for path in matches.flatten() {
                excluded.push(path);
            }
        }
        excluded.push(root.join(exclude));
    }
    excluded
}

fn same_path_or_child(path: &Path, excluded: &Path) -> bool {
    path == excluded || path.starts_with(excluded)
}

fn normalize_manifest_path(path: &Path) -> PathBuf {
    if path.is_dir() {
        path.join("Cargo.toml")
    } else {
        path.to_path_buf()
    }
}

fn find_workspace_manifest(start_manifest: &Path) -> Option<PathBuf> {
    let mut dir = start_manifest.parent()?.to_path_buf();
    loop {
        let candidate = dir.join("Cargo.toml");
        if candidate.is_file()
            && fs::read_to_string(&candidate)
                .ok()
                .is_some_and(|text| text.contains("[workspace]"))
        {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

fn package_name(manifest: &Path) -> Result<Option<String>, Error> {
    let text = fs::read_to_string(manifest)?;
    let value: toml::Value = toml::from_str(&text).map_err(|err| Error::Config {
        file: manifest.to_path_buf(),
        message: err.to_string(),
    })?;
    Ok(value
        .get("package")
        .and_then(|package| package.get("name"))
        .and_then(toml::Value::as_str)
        .map(ToString::to_string))
}

fn files_for_paths(paths: &[PathBuf], excludes: &[String]) -> Result<Vec<PathBuf>, Error> {
    let exclude_set = build_excludes(excludes)?;
    let mut files = BTreeSet::new();

    for path in paths {
        if path.is_file() {
            if is_rust_file(path) && !matches_exclude(path, &exclude_set) {
                files.insert(fs::canonicalize(path)?);
            }
            continue;
        }
        if path.is_dir() {
            for entry in WalkDir::new(path)
                .into_iter()
                .filter_entry(|entry| should_walk(entry, &exclude_set))
            {
                let entry = entry.map_err(|err| Error::Io(err.into()))?;
                let file_path = entry.path();
                if entry.file_type().is_file()
                    && is_rust_file(file_path)
                    && !matches_exclude(file_path, &exclude_set)
                {
                    files.insert(fs::canonicalize(file_path)?);
                }
            }
            continue;
        }
        return Err(Error::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            format!("path not found: {}", path.display()),
        )));
    }

    Ok(files.into_iter().collect())
}

fn build_excludes(excludes: &[String]) -> Result<GlobSet, Error> {
    let defaults = [
        "target/**",
        "**/target/**",
        ".git/**",
        "**/.git/**",
        "vendor/**",
        "**/vendor/**",
        "node_modules/**",
        "**/node_modules/**",
        "generated/**",
        "**/generated/**",
        "gen/**",
        "**/gen/**",
        "**/*.pb.rs",
        "**/*_pb.rs",
        "**/*_generated.rs",
        "**/bindings.rs",
        "**/schema.rs",
    ];
    let mut builder = GlobSetBuilder::new();
    for pattern in defaults
        .into_iter()
        .chain(excludes.iter().map(String::as_str))
    {
        builder.add(Glob::new(pattern).map_err(|err| {
            Error::InvalidArgs(format!("invalid exclude glob {pattern:?}: {err}"))
        })?);
    }
    builder
        .build()
        .map_err(|err| Error::InvalidArgs(format!("invalid exclude glob: {err}")))
}

fn should_walk(entry: &DirEntry, excludes: &GlobSet) -> bool {
    if !entry.file_type().is_dir() {
        return true;
    }
    let name = entry.file_name().to_string_lossy();
    if matches!(name.as_ref(), ".git" | "target" | "vendor" | "node_modules") {
        return false;
    }
    if entry.depth() > 0 && entry.path().join("Cargo.toml").is_file() {
        return false;
    }
    !matches_exclude(entry.path(), excludes)
}

fn matches_exclude(path: &Path, excludes: &GlobSet) -> bool {
    let path_text = path.to_string_lossy();
    excludes.is_match(path)
        || excludes.is_match(path_text.as_ref())
        || path
            .file_name()
            .is_some_and(|name| excludes.is_match(Path::new(name)))
}

fn is_rust_file(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "rs")
}

fn scan_file(path: &Path, options: &Options) -> Result<Vec<ScanUnit>, Error> {
    let source = fs::read_to_string(path)?;
    if looks_generated(path, &source) {
        return Ok(Vec::new());
    }
    let mut parser = Parser::new();
    parser
        .set_language(tree_sitter_rust::language())
        .map_err(|err| Error::Parse {
            file: path.to_path_buf(),
            message: err.to_string(),
        })?;
    let tree = parser.parse(&source, None).ok_or_else(|| Error::Parse {
        file: path.to_path_buf(),
        message: "parser returned no tree".to_string(),
    })?;

    if options.strict && tree.root_node().has_error() {
        return Err(Error::Parse {
            file: path.to_path_buf(),
            message: "parse errors found".to_string(),
        });
    }

    let comments = collect_comments(tree.root_node(), source.as_bytes());
    if comments
        .iter()
        .any(|comment| comment.text.contains("dry4rust: ignore-file"))
    {
        return Ok(Vec::new());
    }

    let ignore_lines: BTreeSet<usize> = comments
        .iter()
        .filter(|comment| {
            comment.text.contains("dry4rust: ignore")
                && !comment.text.contains("dry4rust: ignore-file")
        })
        .map(|comment| comment.line)
        .collect();

    let lines: Vec<&str> = source.lines().collect();
    let mut entries = Vec::new();
    let context = ScanContext {
        source: source.as_bytes(),
        path,
        lines: &lines,
        ignore_lines: &ignore_lines,
        options,
    };
    collect_candidates(tree.root_node(), &context, &mut Vec::new(), &mut entries);
    Ok(entries)
}

struct ScanContext<'a> {
    source: &'a [u8],
    path: &'a Path,
    lines: &'a [&'a str],
    ignore_lines: &'a BTreeSet<usize>,
    options: &'a Options,
}

#[derive(Debug)]
struct Comment {
    line: usize,
    text: String,
}

fn collect_comments(node: TsNode<'_>, source: &[u8]) -> Vec<Comment> {
    let mut comments = Vec::new();
    collect_comments_inner(node, source, &mut comments);
    comments
}

fn collect_comments_inner(node: TsNode<'_>, source: &[u8], comments: &mut Vec<Comment>) {
    if node.kind() == "line_comment" || node.kind() == "block_comment" {
        comments.push(Comment {
            line: node.start_position().row + 1,
            text: node.utf8_text(source).unwrap_or_default().to_string(),
        });
    }
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_comments_inner(child, source, comments);
    }
}

fn looks_generated(path: &Path, source: &str) -> bool {
    let lower_path = path.to_string_lossy().to_ascii_lowercase();
    if lower_path.contains("/out/")
        || lower_path.contains("/generated/")
        || lower_path.contains("/gen/")
    {
        return true;
    }
    source.lines().take(12).any(|line| {
        let lower = line.to_ascii_lowercase();
        lower.contains("@generated")
            || lower.contains("automatically generated")
            || lower.contains("auto-generated")
            || lower.contains("generated by")
            || lower.contains("do not edit")
    })
}

fn collect_candidates(
    node: TsNode<'_>,
    context: &ScanContext<'_>,
    scope: &mut Vec<String>,
    entries: &mut Vec<ScanUnit>,
) {
    let entered_scope = enter_scope(node, context.source);
    if let Some(scope_name) = entered_scope.as_ref() {
        scope.push(scope_name.clone());
    }

    if let Some(kind) = candidate_kind(node, scope) {
        if context.options.candidate_kinds.contains(&kind)
            && has_candidate_body(node, kind)
            && !is_ignored(node, context.lines, context.ignore_lines)
        {
            if let Some(entry) = make_entry(node, context, scope, kind) {
                entries.push(entry);
            }
        }
    }

    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        collect_candidates(child, context, scope, entries);
    }

    if entered_scope.is_some() {
        scope.pop();
    }
}

fn enter_scope(node: TsNode<'_>, source: &[u8]) -> Option<String> {
    match node.kind() {
        "mod_item" => node
            .child_by_field_name("name")
            .and_then(|child| child.utf8_text(source).ok())
            .map(ToString::to_string),
        "trait_item" => node
            .child_by_field_name("name")
            .and_then(|child| child.utf8_text(source).ok())
            .map(|name| format!("trait {name}")),
        "impl_item" => Some(format!("impl {}", impl_name(node, source))),
        "function_item" => node
            .child_by_field_name("name")
            .and_then(|child| child.utf8_text(source).ok())
            .map(ToString::to_string),
        _ => None,
    }
}

fn impl_name(node: TsNode<'_>, source: &[u8]) -> String {
    if let Some(type_node) = node.child_by_field_name("type") {
        let type_name = compact_text(type_node, source);
        if let Some(trait_node) = node.child_by_field_name("trait") {
            return format!("{} for {}", compact_text(trait_node, source), type_name);
        }
        return type_name;
    }
    let mut cursor = node.walk();
    for child in node.named_children(&mut cursor) {
        if !matches!(
            child.kind(),
            "visibility_modifier" | "type_parameters" | "where_clause" | "block"
        ) {
            return compact_text(child, source);
        }
    }
    "unknown".to_string()
}

fn compact_text(node: TsNode<'_>, source: &[u8]) -> String {
    node.utf8_text(source)
        .unwrap_or("unknown")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn candidate_kind(node: TsNode<'_>, scope: &[String]) -> Option<CandidateKind> {
    match node.kind() {
        "function_item" => {
            if scope
                .iter()
                .any(|part| part.starts_with("impl ") || part.starts_with("trait "))
            {
                Some(CandidateKind::Method)
            } else {
                Some(CandidateKind::Function)
            }
        }
        "closure_expression" => Some(CandidateKind::Closure),
        "match_arm" => Some(CandidateKind::MatchArm),
        "impl_item" => Some(CandidateKind::ImplBlock),
        "macro_definition" => Some(CandidateKind::MacroDefinition),
        "macro_invocation" => Some(CandidateKind::MacroInvocation),
        "async_block" => Some(CandidateKind::AsyncBlock),
        _ => None,
    }
}

fn has_candidate_body(node: TsNode<'_>, kind: CandidateKind) -> bool {
    match kind {
        CandidateKind::Function | CandidateKind::Method => {
            let mut cursor = node.walk();
            let has_body = node
                .named_children(&mut cursor)
                .any(|child| child.kind() == "block");
            has_body
        }
        _ => true,
    }
}

fn is_ignored(node: TsNode<'_>, lines: &[&str], ignore_lines: &BTreeSet<usize>) -> bool {
    let start_line = node.start_position().row + 1;
    if ignore_lines.contains(&start_line) {
        return true;
    }
    if let Some(previous) = previous_nonblank_line(lines, start_line) {
        return ignore_lines.contains(&previous);
    }
    false
}

fn previous_nonblank_line(lines: &[&str], one_based_line: usize) -> Option<usize> {
    if one_based_line <= 1 {
        return None;
    }
    for index in (0..(one_based_line - 1)).rev() {
        if !lines[index].trim().is_empty() {
            return Some(index + 1);
        }
    }
    None
}

fn make_entry(
    node: TsNode<'_>,
    context: &ScanContext<'_>,
    scope: &[String],
    kind: CandidateKind,
) -> Option<ScanUnit> {
    let start_line = node.start_position().row + 1;
    let end_line = node.end_position().row + 1;
    let line_count = end_line.saturating_sub(start_line) + 1;
    if line_count < context.options.min_lines {
        return None;
    }

    let normalized = normalize_candidate(node, context.source, kind);
    let nodes = count_nodes(&normalized);
    if nodes < context.options.min_nodes {
        return None;
    }

    let attributes = attributes_for_node(context.lines, start_line);
    let cfgs = attributes
        .iter()
        .filter(|attribute| attribute.contains("cfg"))
        .cloned()
        .collect();
    let qualname = qualname_for_candidate(node, context.source, scope, kind, start_line);
    let snippet = context.options.show_snippets.then(|| {
        snippet(
            context.lines,
            start_line,
            end_line,
            context.options.context_lines,
        )
    });
    let fingerprints = fingerprints(&normalized);
    let weight = fingerprints.values().sum();
    Some(ScanUnit {
        location: Location {
            file: context.path.display().to_string(),
            start_line,
            end_line,
            qualname,
            kind,
            attributes,
            cfgs,
            snippet,
        },
        nodes,
        weight,
        shape_key: shape_key(&normalized),
        fingerprints,
    })
}

fn attributes_for_node(lines: &[&str], start_line: usize) -> Vec<String> {
    let mut attributes = Vec::new();
    let mut index = start_line.saturating_sub(1);
    while index > 0 {
        let trimmed = lines[index - 1].trim();
        if trimmed.is_empty() {
            index -= 1;
            continue;
        }
        if trimmed.starts_with("#") && trimmed.contains('[') {
            attributes.push(trimmed.to_string());
            index -= 1;
            continue;
        }
        break;
    }
    attributes.reverse();
    attributes
}

fn qualname_for_candidate(
    node: TsNode<'_>,
    source: &[u8],
    scope: &[String],
    kind: CandidateKind,
    start_line: usize,
) -> String {
    match kind {
        CandidateKind::Function | CandidateKind::Method | CandidateKind::ImplBlock => {
            scope.join("::")
        }
        CandidateKind::MacroDefinition | CandidateKind::MacroInvocation => node
            .child_by_field_name("name")
            .and_then(|child| child.utf8_text(source).ok())
            .map(|name| format!("{}{}{}", scope_prefix(scope), name, macro_suffix(kind)))
            .unwrap_or_else(|| format!("{}{}@{}", scope_prefix(scope), kind.label(), start_line)),
        CandidateKind::Closure | CandidateKind::MatchArm | CandidateKind::AsyncBlock => {
            format!("{}{}@{}", scope_prefix(scope), kind.label(), start_line)
        }
    }
}

fn scope_prefix(scope: &[String]) -> String {
    if scope.is_empty() {
        String::new()
    } else {
        format!("{}::", scope.join("::"))
    }
}

fn macro_suffix(kind: CandidateKind) -> &'static str {
    match kind {
        CandidateKind::MacroInvocation => "!",
        _ => "",
    }
}

fn snippet(lines: &[&str], start_line: usize, end_line: usize, context_lines: usize) -> String {
    let start = start_line.saturating_sub(context_lines + 1);
    let end = (end_line + context_lines).min(lines.len());
    (start..end)
        .map(|index| format!("{:>5} | {}", index + 1, lines[index]))
        .collect::<Vec<_>>()
        .join("\n")
}

#[derive(Debug, Clone, Eq, PartialEq, Ord, PartialOrd)]
struct NormNode {
    tag: String,
    children: Vec<NormNode>,
}

fn normalize_candidate(node: TsNode<'_>, source: &[u8], kind: CandidateKind) -> NormNode {
    let mut root = NormNode {
        tag: kind.label().to_string(),
        children: Vec::new(),
    };
    if let Some(child) = normalize_node(node, source) {
        root.children.push(child);
    }
    root
}

fn normalize_node(node: TsNode<'_>, source: &[u8]) -> Option<NormNode> {
    if node.kind() == "line_comment" || node.kind() == "block_comment" {
        return None;
    }

    if !node.is_named() {
        let tag = normalize_token(node.kind(), node.utf8_text(source).unwrap_or_default())?;
        return Some(NormNode {
            tag,
            children: Vec::new(),
        });
    }

    let tag = normalize_kind(node.kind(), node.utf8_text(source).unwrap_or_default());
    let mut children = Vec::new();
    let mut cursor = node.walk();
    for child in node.children(&mut cursor) {
        if let Some(normalized) = normalize_node(child, source) {
            children.push(normalized);
        }
    }

    Some(NormNode { tag, children })
}

fn normalize_kind(kind: &str, text: &str) -> String {
    match kind {
        "identifier" | "field_identifier" => "ident".to_string(),
        "type_identifier" => normalize_type_identifier(text),
        "crate" | "super" => "path-root".to_string(),
        "self" => "self".to_string(),
        "lifetime" => "lifetime".to_string(),
        "integer_literal" => "literal/integer".to_string(),
        "float_literal" => "literal/float".to_string(),
        "string_literal" | "raw_string_literal" => "literal/string".to_string(),
        "char_literal" => "literal/char".to_string(),
        "boolean_literal" => "literal/bool".to_string(),
        "line_comment" | "block_comment" => "comment".to_string(),
        "attribute_item" | "inner_attribute_item" => normalize_attribute(text),
        _ if text == "true" || text == "false" => "literal/bool".to_string(),
        _ => kind.to_string(),
    }
}

fn normalize_type_identifier(text: &str) -> String {
    match text {
        "Option" | "Result" | "Vec" | "String" | "Box" | "Rc" | "Arc" | "Cow" | "HashMap"
        | "BTreeMap" | "HashSet" | "BTreeSet" | "Path" | "PathBuf" | "str" | "bool" | "usize"
        | "isize" | "u8" | "u16" | "u32" | "u64" | "u128" | "i8" | "i16" | "i32" | "i64"
        | "i128" | "f32" | "f64" => format!("type/{text}"),
        _ => "type/ident".to_string(),
    }
}

fn normalize_attribute(text: &str) -> String {
    if text.contains("cfg") {
        "attribute/cfg".to_string()
    } else if text.contains("test") {
        "attribute/test".to_string()
    } else if text.contains("derive") {
        "attribute/derive".to_string()
    } else if text.contains("allow")
        || text.contains("warn")
        || text.contains("deny")
        || text.contains("inline")
    {
        "attribute/noise".to_string()
    } else {
        "attribute/other".to_string()
    }
}

fn normalize_token(kind: &str, text: &str) -> Option<String> {
    let token = if kind.is_empty() { text } else { kind };
    let is_keyword = matches!(
        token,
        "async"
            | "await"
            | "const"
            | "unsafe"
            | "move"
            | "mut"
            | "ref"
            | "pub"
            | "return"
            | "break"
            | "continue"
            | "if"
            | "else"
            | "match"
            | "for"
            | "while"
            | "loop"
            | "in"
            | "where"
            | "impl"
            | "trait"
            | "fn"
            | "let"
            | "static"
    );
    if is_keyword {
        return Some(format!("kw/{token}"));
    }
    let is_operator = matches!(
        token,
        "+" | "-"
            | "*"
            | "/"
            | "%"
            | "&&"
            | "||"
            | "!"
            | "&"
            | "|"
            | "^"
            | "<<"
            | ">>"
            | "=="
            | "!="
            | "<"
            | ">"
            | "<="
            | ">="
            | "="
            | "+="
            | "-="
            | "*="
            | "/="
            | "%="
            | "&="
            | "|="
            | "^="
            | "<<="
            | ">>="
            | "?"
            | ".."
            | "..="
            | "=>"
            | "@"
            | "_"
    );
    if is_operator {
        Some(format!("op/{token}"))
    } else {
        None
    }
}

fn count_nodes(node: &NormNode) -> usize {
    1 + node.children.iter().map(count_nodes).sum::<usize>()
}

fn fingerprints(node: &NormNode) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    collect_fingerprints(node, &mut out);
    out
}

fn collect_fingerprints(node: &NormNode, out: &mut HashMap<String, usize>) {
    *out.entry(serialize_node(node)).or_default() += 1;
    for child in &node.children {
        collect_fingerprints(child, out);
    }
}

fn shape_key(node: &NormNode) -> String {
    let mut parts = vec![node.tag.clone()];
    if let Some(first) = node.children.first() {
        parts.push(first.tag.clone());
        parts.extend(first.children.iter().take(5).map(|child| child.tag.clone()));
    }
    parts.join("/")
}

fn serialize_node(node: &NormNode) -> String {
    if node.children.is_empty() {
        return node.tag.clone();
    }
    let mut text = String::new();
    text.push_str(&node.tag);
    text.push('(');
    for (index, child) in node.children.iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        text.push_str(&serialize_node(child));
    }
    text.push(')');
    text
}

fn might_match(left: &ScanUnit, right: &ScanUnit, threshold: f64) -> bool {
    if left.location.kind != right.location.kind
        && !matches!(
            (left.location.kind, right.location.kind),
            (CandidateKind::Function, CandidateKind::Method)
                | (CandidateKind::Method, CandidateKind::Function)
        )
    {
        return false;
    }
    let min_nodes = left.nodes.min(right.nodes) as f64;
    let max_nodes = left.nodes.max(right.nodes) as f64;
    if max_nodes > 0.0 && min_nodes / max_nodes < (threshold * 0.5).min(0.5) {
        return false;
    }
    left.shape_key == right.shape_key
        || left
            .fingerprints
            .keys()
            .any(|fingerprint| right.fingerprints.contains_key(fingerprint))
}

fn similarity(left: &ScanUnit, right: &ScanUnit) -> (f64, usize) {
    if left.fingerprints.is_empty() && right.fingerprints.is_empty() {
        return (1.0, 0);
    }
    let mut shared_keys = 0;
    let mut intersection = 0;
    let mut union = 0;
    for (fingerprint, left_count) in &left.fingerprints {
        let right_count = right
            .fingerprints
            .get(fingerprint)
            .copied()
            .unwrap_or_default();
        if right_count > 0 {
            shared_keys += 1;
        }
        intersection += (*left_count).min(right_count);
        union += (*left_count).max(right_count);
    }
    for (fingerprint, right_count) in &right.fingerprints {
        if !left.fingerprints.contains_key(fingerprint) {
            union += right_count;
        }
    }
    if union == 0 {
        (0.0, shared_keys)
    } else {
        (intersection as f64 / union as f64, shared_keys)
    }
}

pub fn groups(candidates: &[Candidate]) -> Vec<DuplicateGroup> {
    if candidates.is_empty() {
        return Vec::new();
    }

    let mut ids: BTreeMap<String, usize> = BTreeMap::new();
    for candidate in candidates {
        for location in [&candidate.left, &candidate.right] {
            let key = location_key(location);
            if !ids.contains_key(&key) {
                let next = ids.len();
                ids.insert(key, next);
            }
        }
    }

    let mut uf = UnionFind::new(ids.len());
    for candidate in candidates {
        let left = ids[&location_key(&candidate.left)];
        let right = ids[&location_key(&candidate.right)];
        uf.union(left, right);
    }

    let mut by_root: BTreeMap<usize, Vec<Location>> = BTreeMap::new();
    let mut locations_by_id = vec![None; ids.len()];
    for candidate in candidates {
        for location in [&candidate.left, &candidate.right] {
            let id = ids[&location_key(location)];
            locations_by_id[id] = Some(location.clone());
        }
    }
    for (id, location) in locations_by_id.iter().enumerate() {
        let root = uf.find(id);
        by_root
            .entry(root)
            .or_default()
            .push(location.clone().unwrap());
    }

    let mut pair_counts: HashMap<usize, usize> = HashMap::new();
    let mut scores: HashMap<usize, f64> = HashMap::new();
    let mut score_sums: HashMap<usize, f64> = HashMap::new();
    for candidate in candidates {
        let root = uf.find(ids[&location_key(&candidate.left)]);
        *pair_counts.entry(root).or_default() += 1;
        *score_sums.entry(root).or_default() += candidate.score;
        scores
            .entry(root)
            .and_modify(|score| *score = (*score).max(candidate.score))
            .or_insert(candidate.score);
    }

    let mut groups: Vec<_> = by_root
        .into_iter()
        .map(|(root, mut locations)| {
            locations.sort_by(|a, b| {
                a.file
                    .cmp(&b.file)
                    .then_with(|| a.start_line.cmp(&b.start_line))
                    .then_with(|| a.qualname.cmp(&b.qualname))
            });
            let pairs = pair_counts[&root];
            let duplicated_lines = locations
                .iter()
                .map(|location| location.end_line.saturating_sub(location.start_line) + 1)
                .sum();
            DuplicateGroup {
                score: scores[&root],
                average_score: score_sums[&root] / pairs as f64,
                duplicated_lines,
                locations,
                pairs,
            }
        })
        .collect();
    groups.sort_by(|a, b| {
        b.score
            .partial_cmp(&a.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| b.pairs.cmp(&a.pairs))
            .then_with(|| {
                a.locations
                    .first()
                    .map(|l| &l.file)
                    .cmp(&b.locations.first().map(|l| &l.file))
            })
    });
    groups
}

fn location_key(location: &Location) -> String {
    format!(
        "{}:{}:{}:{}",
        location.file, location.start_line, location.end_line, location.qualname
    )
}

struct UnionFind {
    parent: Vec<usize>,
}

impl UnionFind {
    fn new(size: usize) -> Self {
        Self {
            parent: (0..size).collect(),
        }
    }

    fn find(&mut self, value: usize) -> usize {
        let parent = self.parent[value];
        if parent == value {
            value
        } else {
            let root = self.find(parent);
            self.parent[value] = root;
            root
        }
    }

    fn union(&mut self, left: usize, right: usize) {
        let left_root = self.find(left);
        let right_root = self.find(right);
        if left_root != right_root {
            self.parent[right_root] = left_root;
        }
    }
}

pub fn format_text(candidates: &[Candidate]) -> String {
    if candidates.is_empty() {
        return "No duplicate candidates found.\n".to_string();
    }

    let groups = groups(candidates);
    if groups.iter().all(|group| group.locations.len() <= 2) {
        let mut out = String::new();
        for candidate in candidates {
            out.push_str(&format!(
                "DUPLICATE score={:.2} shared={}\n",
                candidate.score, candidate.shared_fingerprints
            ));
            out.push_str(&format_location(&candidate.left));
            out.push_str(&format_location(&candidate.right));
        }
        return out;
    }

    let mut out = String::new();
    for group in groups {
        if group.locations.len() <= 2 {
            if let Some(candidate) = candidates.iter().find(|candidate| {
                group
                    .locations
                    .iter()
                    .any(|location| location_key(location) == location_key(&candidate.left))
                    && group
                        .locations
                        .iter()
                        .any(|location| location_key(location) == location_key(&candidate.right))
            }) {
                out.push_str(&format!(
                    "DUPLICATE score={:.2} shared={}\n",
                    candidate.score, candidate.shared_fingerprints
                ));
                out.push_str(&format_location(&candidate.left));
                out.push_str(&format_location(&candidate.right));
            }
        } else {
            out.push_str(&format!(
                "DUPLICATE GROUP score={:.2} avg={:.2} pairs={} lines={}\n",
                group.score, group.average_score, group.pairs, group.duplicated_lines
            ));
            for location in &group.locations {
                out.push_str(&format_location(location));
            }
        }
    }
    out
}

fn format_location(location: &Location) -> String {
    let mut out = format!(
        "  {}:{}-{} {} ({})",
        location.file,
        location.start_line,
        location.end_line,
        location.qualname,
        location.kind.label()
    );
    if !location.cfgs.is_empty() {
        out.push_str(&format!(" cfg={}", location.cfgs.join(",")));
    }
    out.push('\n');
    if let Some(snippet) = &location.snippet {
        out.push_str(snippet);
        out.push('\n');
    }
    out
}

pub fn format_json(candidates: &[Candidate]) -> Result<String, Error> {
    let output = JsonOutput {
        candidates: candidates.to_vec(),
        groups: groups(candidates),
    };
    Ok(format!("{}\n", serde_json::to_string_pretty(&output)?))
}

pub fn format_jsonl(candidates: &[Candidate]) -> Result<String, Error> {
    let mut out = String::new();
    for candidate in candidates {
        out.push_str(&serde_json::to_string(&serde_json::json!({
            "type": "candidate",
            "candidate": candidate,
        }))?);
        out.push('\n');
    }
    for group in groups(candidates) {
        out.push_str(&serde_json::to_string(&serde_json::json!({
            "type": "group",
            "group": group,
        }))?);
        out.push('\n');
    }
    Ok(out)
}

#[cfg(test)]
mod unit_tests {
    use super::*;

    #[test]
    fn parse_default_args() {
        let options = parse_args(Vec::<String>::new()).unwrap();
        assert_eq!(options.paths, vec![PathBuf::from(".")]);
        assert_eq!(options.threshold, DEFAULT_THRESHOLD);
        assert_eq!(options.format, OutputFormat::Text);
    }

    #[test]
    fn parse_json_alias_and_path() {
        let options = parse_cli(vec!["--json".into(), "src".into()]).unwrap();
        assert_eq!(options.format, Some(OutputFormat::Json));
        assert_eq!(options.paths, Some(vec![PathBuf::from("src")]));
    }

    #[test]
    fn parse_macros_kind_enables_definitions_and_invocations() {
        let kinds = parse_candidate_kinds("macros").unwrap();
        assert!(kinds.contains(&CandidateKind::MacroDefinition));
        assert!(kinds.contains(&CandidateKind::MacroInvocation));
    }

    #[test]
    fn config_accepts_integer_threshold_and_rejects_negative_sizes() {
        let dir = tempfile::TempDir::new().unwrap();
        let config = dir.path().join(".dry4rust.toml");
        fs::write(&config, "threshold = 1\nmin-lines = 4\nmin-nodes = 10\n").unwrap();
        let options = load_config(&config).unwrap();
        assert_eq!(options.threshold, 1.0);

        fs::write(&config, "min-lines = -1\n").unwrap();
        let error = load_config(&config).unwrap_err().to_string();
        assert!(error.contains("min-lines must be greater than 0"));
    }

    #[test]
    fn config_relative_excludes_are_resolved_against_config_dir() {
        let dir = tempfile::TempDir::new().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(
            dir.path().join("src/skip.rs"),
            "fn a() { let x = 1; }\nfn b() { let y = 2; }\n",
        )
        .unwrap();
        let config = dir.path().join(".dry4rust.toml");
        fs::write(
            &config,
            "paths = [\"src\"]\nexclude = [\"src/skip.rs\"]\nmin-lines = 1\nmin-nodes = 1\n",
        )
        .unwrap();
        let options = load_config(&config).unwrap();
        assert!(files_for_options(&options).unwrap().is_empty());
    }
}
