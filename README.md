# dry4rust

`dry4rust` finds fuzzy structural duplicate Rust code. It is inspired by `dry4go`, `dry4python`, and `dry4swift`, but uses Rust syntax, Cargo workspace discovery, and Rust project defaults.

It parses Rust with tree-sitter, normalizes syntax trees so local names and literal values do not dominate, builds weighted fingerprints for every normalized subtree, then compares candidates with weighted Jaccard similarity. A cheap prefilter avoids many obviously unrelated pairwise comparisons.

## Install / run

```bash
cargo run -- path/to/crate
# or
cargo install --path .
dry4rust path/to/crate
```

## Usage

```text
Usage: dry4rust [options] [file-or-directory ...]

Options:
  --threshold N       Similarity threshold (default: 0.82)
  --min-lines N       Minimum source lines per candidate (default: 4)
  --min-nodes N       Minimum normalized nodes per candidate (default: 20)
  --format F          Output format: text, json, or jsonl (default: text)
  --exclude GLOB      Exclude files or directories matching GLOB (repeatable)
  --strict            Fail when a Rust file has parse errors
  --kinds LIST        Candidate kinds: functions,methods,closures,match-arms,impl-blocks,macros,async-blocks
  --workspace         Scan Cargo workspace members
  --package NAME      Scan one Cargo package in a workspace (repeatable)
  --manifest-path P   Cargo.toml path for workspace/package discovery
  --show-snippets     Include source snippets in output
  --context N         Snippet context lines (default: 2)
  --json              Alias for --format json
  --jsonl             Alias for --format jsonl
  --text              Alias for --format text
  -h, --help          Show help
```

With no paths, `dry4rust` scans the current directory. It skips common generated/dependency paths such as `target`, `.git`, `vendor`, `node_modules`, `generated`, `gen`, protobuf output, Diesel-style `schema.rs`, generated files, and `bindings.rs`. Files with common generated-code markers near the top are also skipped.

## Rust candidate kinds

Enabled by default:

- free functions and nested functions
- inherent impl methods
- trait default methods and trait impl methods
- closures
- match arms
- aggregate impl blocks
- macro definitions
- macro invocations
- async blocks

Limit the scan when you want less noise:

```bash
dry4rust --kinds functions,methods src
dry4rust --kinds macros --min-lines 2 --min-nodes 6 src
```

Rust-aware normalization preserves important structure such as mutability, async/await, unsafe, ownership-ish operators, common standard-library type constructors like `Option`, `Result`, `Vec`, `Box`, `Arc`, and attributes/cfg shape while still normalizing local identifiers and literal values.

## Cargo workspaces

```bash
dry4rust --workspace --manifest-path Cargo.toml
dry4rust --workspace --package my-crate
dry4rust --manifest-path crates/my-crate/Cargo.toml
```

`--workspace` expands workspace members from `Cargo.toml`. `--package` filters by package name.

## Output

Text output:

```text
DUPLICATE score=1.00 shared=42
  src/lib.rs:10-20 alpha (function)
  src/lib.rs:22-32 beta (function)
```

Connected duplicate clusters are grouped with max score, average score, pair count, and duplicated line estimate:

```text
DUPLICATE GROUP score=0.93 avg=0.89 pairs=3 lines=42
  src/lib.rs:10-20 one (function)
  src/lib.rs:22-32 two (function)
  src/lib.rs:34-44 three (function)
```

JSON output includes pairwise candidates and connected groups:

```bash
dry4rust --json src
```

JSONL emits one compact object per candidate/group:

```bash
dry4rust --jsonl src
```

Snippets:

```bash
dry4rust --show-snippets --context 3 src
```

## Ignore pragmas

Skip a single candidate:

```rust
// dry4rust: ignore
fn intentionally_similar() {
    // ...
}
```

Skip a whole file:

```rust
// dry4rust: ignore-file
```

Pragmas are read from Rust comments, not from string literals.

## Config

`dry4rust` loads the nearest `.dry4rust.toml` from the current directory or an ancestor. Top-level keys, `[dry4rust]`, and `[tool.dry4rust]` are supported. Relative `paths`, `manifest-path`, and `exclude` entries are resolved against the config file directory.

```toml
threshold = 0.85
min-lines = 5
min-nodes = 25
format = "text"
strict = false
paths = ["src", "tests"]
exclude = ["**/fixtures/**"]
candidate-kinds = ["functions", "methods", "closures"]
workspace = false
packages = ["my-crate"]
manifest-path = "Cargo.toml"
show-snippets = false
context-lines = 2
```

CLI values override scalar config values. Repeated `--exclude` values are appended to configured excludes.

## Library API

```rust
use dry4rust::{DuplicateDetector, Options, Scanner};

let options = Options::default();
let units = Scanner::new(options.clone()).scan()?;
let candidates = DuplicateDetector::new(options).find_duplicates_in_units(&units);
# Ok::<(), dry4rust::Error>(())
```

`Normalizer::normalized_source` is also exposed for tests, experiments, and downstream tooling.
