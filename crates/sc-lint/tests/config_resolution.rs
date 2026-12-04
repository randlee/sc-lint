//! Black-box coverage of repo-root discovery, the boundary-family
//! `boundaries/` requirement and per-table Python config resolution (l-4).
//! Every test runs the built binary once with `Command::output()` against a
//! tmp-dir repository; nothing waits, polls or depends on timing.

use std::path::Path;
use std::path::PathBuf;
use std::process::Command;
use std::process::Output;

use serde_json::Value;
use serde_json::json;
use tempfile::TempDir;

// Mirrors `EXIT_CONFIG` in crates/sc-lint/src/consts.rs.
const EXIT_CONFIG: i32 = 3;
const PACKAGE_DIR: &str = "bindings/sc-lint-py/python/sc_lint";
// The same support files the logging_integration.rs WorkspaceFixture copies.
const PACKAGE_FILES: [&str; 9] = [
    "__init__.py",
    "_binary.py",
    "_toml.py",
    "lint_common.py",
    "python_adapter.py",
    "view_common.py",
    "lint_line_counts.py",
    "lint_identity_literals.py",
    "view_findings.py",
];
const WORKSPACE_MANIFEST: &str = "[workspace]\nmembers = []\n";
const PACKAGE_MANIFEST: &str = "[package]\nname = \"inner\"\nversion = \"0.1.0\"\n";
const KIT_SC_LINT_TOML: &str = "[logging]\nconsole = false\n";
const LINE_COUNTS_500: &str = "[line_counts]\nmax_total_lines = 500\n";
const LINE_COUNTS_300: &str = "[line_counts]\nmax_total_lines = 300\n";
const LINE_COUNTS_200: &str = "[line_counts]\nmax_total_lines = 200\n";
const LINE_COUNTS_EMPTY: &str = "[line_counts]\n";
const UNKNOWN_CODE_STUB: &str = r#"import sys

from sc_lint.python_adapter import AdapterError, error_payload
from sc_lint.python_adapter import write_json as write_adapter_json


def main(argv):
    write_adapter_json(
        error_payload(AdapterError("config", "stub failure", details={"code": "config.unknown_code"}))
    )
    return 3


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
"#;

#[test]
fn line_counts_crate_budget_is_a_real_cli_verdict() {
    let sandbox = Sandbox::fixture();
    sandbox.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/demo\"]\nresolver = \"2\"\n",
    );
    sandbox.write(
        "crates/demo/Cargo.toml",
        "[package]\nname = \"demo\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    );
    sandbox.write("crates/demo/src/lib.rs", "pub fn a() {}\npub fn b() {}\n");
    for (budget, expected) in [(1, 10), (2, 0), (3, 0)] {
        sandbox.write(
            "sc-lint.toml",
            &format!("[line_counts.crate_budgets]\ndemo = {budget}\n"),
        );
        let output = sandbox.line_counts();
        assert_eq!(
            output.status.code(),
            Some(expected),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let envelope: Value = serde_json::from_slice(&output.stdout).expect("JSON envelope");
        assert_eq!(envelope["ok"], true);
        assert_eq!(envelope["data"]["limits"]["crate_budgets"]["demo"], budget);
        assert_eq!(
            envelope["data"]["status"],
            if expected == 0 { "pass" } else { "fail" }
        );
        if expected == 10 {
            assert_eq!(
                envelope["data"]["findings"][0],
                "demo: crate prod=2 exceeds budget 1"
            );
        }
    }
    sandbox.write("sc-lint.toml", "[line_counts]\nmax_production_lines = 1\n");
    let per_file = sandbox.line_counts();
    assert_eq!(per_file.status.code(), Some(10));
    let envelope: Value = serde_json::from_slice(&per_file.stdout).expect("JSON envelope");
    assert_eq!(envelope["ok"], true);
    assert_eq!(envelope["data"]["status"], "fail");
    assert!(
        envelope["data"]["findings"][0]
            .as_str()
            .expect("finding")
            .contains("prod=2 exceeds limit 1")
    );
    sandbox.write("sc-lint.toml", "[line_counts.crate_budgets]\ndemo = 0\n");
    let invalid = sandbox.line_counts();
    assert_eq!(invalid.status.code(), Some(3));
    let error: Value = serde_json::from_slice(&invalid.stderr).expect("JSON envelope");
    assert_eq!(error["error"]["kind"], "config");

    sandbox.write("sc-lint.toml", "[line_counts.crate_budgets]\nfuture = 1\n");
    let mut command = Command::new(env!("CARGO_BIN_EXE_sc-lint"));
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("ATM_") {
            command.env_remove(key);
        }
    }
    let notice = command
        .current_dir(sandbox.path(""))
        .env("ATM_HOME", sandbox.atm.path().join("home"))
        .env("ATM_CONFIG_HOME", sandbox.atm.path().join("config-home"))
        .args([
            "--root",
            sandbox.path("").to_str().expect("UTF-8 root"),
            "lint",
            "line-counts",
        ])
        .output()
        .expect("sc-lint runs");
    assert_eq!(notice.status.code(), Some(0));
    assert!(
        String::from_utf8_lossy(&notice.stdout).contains("budgeted crate future not in workspace")
    );
}

#[test]
fn line_counts_human_verdict_names_every_exceeded_crate() {
    let sandbox = Sandbox::fixture();
    sandbox.write(
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/first\", \"crates/second\"]\nresolver = \"2\"\n",
    );
    for name in ["first", "second"] {
        sandbox.write(
            &format!("crates/{name}/Cargo.toml"),
            &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2024\"\n"),
        );
        sandbox.write(
            &format!("crates/{name}/src/lib.rs"),
            "pub fn a() {}\npub fn b() {}\n",
        );
    }
    sandbox.write(
        "sc-lint.toml",
        "[line_counts.crate_budgets]\nfirst = 1\nsecond = 1\n",
    );
    let mut command = Command::new(env!("CARGO_BIN_EXE_sc-lint"));
    for (key, _) in std::env::vars_os() {
        if key.to_string_lossy().starts_with("ATM_") {
            command.env_remove(key);
        }
    }
    let output = command
        .current_dir(sandbox.path(""))
        .env("ATM_HOME", sandbox.atm.path().join("home"))
        .env("ATM_CONFIG_HOME", sandbox.atm.path().join("config-home"))
        .args([
            "--root",
            sandbox.path("").to_str().expect("UTF-8 root"),
            "lint",
            "line-counts",
        ])
        .output()
        .expect("sc-lint runs");
    assert_eq!(output.status.code(), Some(10));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        stdout.contains("first: crate prod=2 exceeds budget 1"),
        "{stdout}"
    );
    assert!(
        stdout.contains("second: crate prod=2 exceeds budget 1"),
        "{stdout}"
    );
}

/// A tmp-dir tree plus an isolated ATM home, so no test touches the
/// developer's ATM state.
struct Sandbox {
    repo: TempDir,
    atm: TempDir,
}

impl Sandbox {
    fn new() -> Self {
        Self {
            repo: TempDir::new().expect("repo temp dir"),
            atm: TempDir::new().expect("ATM temp dir"),
        }
    }

    /// The shared fixture: a `[workspace]` manifest, a kit `sc-lint.toml`
    /// holding no Python table, the Python package and no `boundaries/`.
    fn fixture() -> Self {
        let sandbox = Self::new();
        sandbox.write("Cargo.toml", WORKSPACE_MANIFEST);
        sandbox.write("sc-lint.toml", KIT_SC_LINT_TOML);
        sandbox.install_python_package("");
        sandbox
    }

    fn path(&self, relative: &str) -> PathBuf {
        if relative.is_empty() {
            self.repo.path().to_path_buf()
        } else {
            self.repo.path().join(relative)
        }
    }

    fn write(&self, relative: &str, contents: &str) {
        let path = self.path(relative);
        std::fs::create_dir_all(path.parent().expect("fixture parent")).expect("create parent");
        std::fs::write(path, contents).expect("write fixture file");
    }

    fn mkdir(&self, relative: &str) -> PathBuf {
        let path = self.path(relative);
        std::fs::create_dir_all(&path).expect("create fixture dir");
        path
    }

    fn install_python_package(&self, under: &str) {
        for file in PACKAGE_FILES {
            let relative = format!("{PACKAGE_DIR}/{file}");
            let source = repo_source_root().join(&relative);
            let contents = std::fs::read_to_string(&source).expect("read package file");
            self.write(&join_relative(under, &relative), &contents);
        }
    }

    fn canonical_root(&self) -> PathBuf {
        dunce::canonicalize(self.repo.path()).expect("canonical repo root")
    }

    /// Runs `sc-lint --json --root <start> <args...>` once.
    fn run(&self, start: &Path, args: &[&str]) -> Output {
        let mut command = Command::new(env!("CARGO_BIN_EXE_sc-lint"));
        command.current_dir(start);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("ATM_") {
                command.env_remove(key);
            }
        }
        command.env("ATM_HOME", self.atm.path().join("home"));
        command.env("ATM_CONFIG_HOME", self.atm.path().join("config-home"));
        command
            .arg("--json")
            .arg("--root")
            .arg(start)
            .args(args)
            .output()
            .expect("sc-lint runs")
    }

    fn line_counts(&self) -> Output {
        self.run(&self.path(""), &["lint", "line-counts"])
    }
}

fn join_relative(under: &str, relative: &str) -> String {
    if under.is_empty() {
        relative.to_string()
    } else {
        format!("{under}/{relative}")
    }
}

fn repo_source_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("workspace root")
        .to_path_buf()
}

fn context(output: &Output) -> String {
    format!(
        "exit={:?}\nstdout={}\nstderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn success_json(output: &Output) -> Value {
    assert_eq!(output.status.code(), Some(0), "{}", context(output));
    serde_json::from_slice(&output.stdout).expect("success JSON on stdout")
}

fn config_error(output: &Output) -> Value {
    assert_eq!(
        output.status.code(),
        Some(EXIT_CONFIG),
        "{}",
        context(output)
    );
    let envelope: Value = serde_json::from_slice(&output.stderr).expect("error JSON on stderr");
    envelope["error"].clone()
}

fn limits_summary(output: &Output) -> String {
    let payload = success_json(output);
    payload["data"]["limits"]["summary"]
        .as_str()
        .unwrap_or_else(|| panic!("data.limits.summary missing: {payload}"))
        .to_string()
}

fn summary_json(root: &Path) -> PathBuf {
    root.join("artifacts/findings/line-counts/summary.json")
}

#[test]
fn lints_run_without_boundaries_dir() {
    let sandbox = Sandbox::fixture();
    sandbox.write(".just/lint-config.toml", LINE_COUNTS_500);

    assert_eq!(limits_summary(&sandbox.line_counts()), "total<=500");
}

#[test]
fn boundary_family_fails_without_boundaries_dir() {
    let sandbox = Sandbox::fixture();
    sandbox.write(".just/lint-config.toml", LINE_COUNTS_500);
    let canonical_root = sandbox.canonical_root();

    let error = config_error(&sandbox.run(&sandbox.path(""), &["lint", "sc-boundary"]));

    assert_eq!(error["kind"], "config");
    assert_eq!(error["code"], "config.boundaries_dir_missing");
    assert_eq!(
        error["message"],
        "the boundary family requires a `boundaries/` directory"
    );
    assert_eq!(
        error["cause"],
        format!(
            "no `boundaries/` directory under repo root `{}`",
            canonical_root.display()
        )
    );
    assert_eq!(
        error["suggested_action"],
        "create `boundaries/` or do not run the boundary family"
    );
    assert_eq!(
        error["details"]["repo_root"],
        canonical_root.display().to_string()
    );
}

#[test]
fn repo_root_nearer_workspace_manifest_beats_farther_sc_lint_toml() {
    let sandbox = Sandbox::new();
    sandbox.write("outer/sc-lint.toml", KIT_SC_LINT_TOML);
    sandbox.write("outer/inner/Cargo.toml", WORKSPACE_MANIFEST);
    sandbox.write("outer/inner/.just/lint-config.toml", LINE_COUNTS_EMPTY);
    sandbox.install_python_package("outer/inner");
    let start = sandbox.mkdir("outer/inner/src");

    let output = sandbox.run(&start, &["lint", "line-counts"]);

    success_json(&output);
    assert!(
        summary_json(&sandbox.path("outer/inner")).is_file(),
        "{}",
        context(&output)
    );
    assert!(!summary_json(&sandbox.path("outer")).exists());
}

#[test]
fn repo_root_nearer_sc_lint_toml_beats_farther_workspace_manifest() {
    let sandbox = Sandbox::new();
    sandbox.write("outer/Cargo.toml", WORKSPACE_MANIFEST);
    sandbox.write("outer/inner/sc-lint.toml", LINE_COUNTS_EMPTY);
    sandbox.write("outer/inner/Cargo.toml", PACKAGE_MANIFEST);
    sandbox.install_python_package("outer/inner");
    let start = sandbox.mkdir("outer/inner/src");

    let output = sandbox.run(&start, &["lint", "line-counts"]);

    success_json(&output);
    assert!(
        summary_json(&sandbox.path("outer/inner")).is_file(),
        "{}",
        context(&output)
    );
    assert!(!summary_json(&sandbox.path("outer")).exists());
}

#[test]
fn repo_root_ignores_package_only_manifest() {
    let sandbox = Sandbox::new();
    sandbox.write("outer/sc-lint.toml", LINE_COUNTS_EMPTY);
    sandbox.write("outer/Cargo.toml", WORKSPACE_MANIFEST);
    sandbox.install_python_package("outer");
    sandbox.write("outer/pkg/Cargo.toml", PACKAGE_MANIFEST);
    let start = sandbox.mkdir("outer/pkg/src");

    let output = sandbox.run(&start, &["lint", "line-counts"]);

    success_json(&output);
    assert!(
        summary_json(&sandbox.path("outer")).is_file(),
        "{}",
        context(&output)
    );
    assert!(!summary_json(&sandbox.path("outer/pkg")).exists());
}

#[test]
fn table_falls_back_per_table() {
    // The kit sc-lint.toml exists but lacks [line_counts].
    let sandbox = Sandbox::fixture();
    sandbox.write(".just/lint-config.toml", LINE_COUNTS_500);

    assert_eq!(limits_summary(&sandbox.line_counts()), "total<=500");
}

#[test]
fn rust_analyzers_discover_split_file_config_through_cli_dispatch() {
    // Both Rust analyzer dispatch paths must pass no path when --config was
    // omitted. The disabled analyzer tables live only in .just; without the
    // fallback each analyzer tries to load this deliberately invalid workspace.
    let sandbox = Sandbox::new();
    sandbox.write("sc-lint.toml", KIT_SC_LINT_TOML);
    sandbox.write("Cargo.toml", "this is deliberately not a Cargo manifest\n");
    sandbox.mkdir("boundaries");
    sandbox.write(
        ".just/lint-config.toml",
        "[tool.sc-lint.analyzers.boundary]\nenabled = false\n\n[tool.sc-lint.analyzers.portability]\nenabled = false\n",
    );

    for target in ["sc-boundary", "sc-portability"] {
        let output = sandbox.run(&sandbox.path(""), &["lint", target]);
        let payload = success_json(&output);
        assert_eq!(
            payload["data"]["status"],
            "pass",
            "{target}: {}",
            context(&output)
        );
        assert_eq!(
            payload["data"]["findings"],
            json!([]),
            "{target}: {}",
            context(&output)
        );
    }
}

#[test]
fn sc_lint_toml_table_wins() {
    let sandbox = Sandbox::fixture();
    sandbox.write("sc-lint.toml", LINE_COUNTS_300);
    sandbox.write(".just/lint-config.toml", LINE_COUNTS_500);

    assert_eq!(limits_summary(&sandbox.line_counts()), "total<=300");
}

#[test]
fn explicit_config_wins_over_repo_files() {
    let sandbox = Sandbox::fixture();
    sandbox.write("sc-lint.toml", LINE_COUNTS_300);
    sandbox.write(".just/lint-config.toml", LINE_COUNTS_500);
    let explicit_dir = TempDir::new().expect("explicit config dir");
    let explicit = explicit_dir.path().join("explicit.toml");
    std::fs::write(&explicit, LINE_COUNTS_200).expect("write explicit config");
    let explicit = explicit.to_str().expect("utf-8 explicit path");

    let output = sandbox.run(
        &sandbox.path(""),
        &["--config", explicit, "lint", "line-counts"],
    );

    assert_eq!(limits_summary(&output), "total<=200");
}

#[test]
fn table_in_neither_file_fails() {
    let sandbox = Sandbox::fixture();
    let message = "configuration table [line_counts] not found in any of: sc-lint.toml, .just/lint-config.toml";

    let error = config_error(&sandbox.line_counts());

    assert_eq!(error["kind"], "config");
    assert_eq!(error["code"], "config.table_missing");
    assert_eq!(error["message"], message);
    assert_eq!(error["cause"], message);
    assert_eq!(error["details"]["code"], "config.table_missing");
    assert_eq!(error["details"]["table"], "line_counts");
    assert_eq!(
        error["details"]["searched"],
        json!(["sc-lint.toml", ".just/lint-config.toml"])
    );
    assert_eq!(
        error["suggested_action"],
        "add the table to `sc-lint.toml` or `.just/lint-config.toml`"
    );
}

#[test]
fn unknown_adapter_code_stays_in_details() {
    let sandbox = Sandbox::fixture();
    sandbox.write(
        &format!("{PACKAGE_DIR}/lint_line_counts.py"),
        UNKNOWN_CODE_STUB,
    );

    let error = config_error(&sandbox.line_counts());

    assert_eq!(error["kind"], "config");
    assert_eq!(error["code"], "CLI.CONFIG_ERROR");
    assert_eq!(error["message"], "stub failure");
    assert_eq!(error["details"]["code"], "config.unknown_code");
    assert!(error.get("cause").is_none(), "unexpected cause: {error}");
}

#[test]
fn consumer_commands_preserve_typed_config_errors_and_row_recovery() {
    let commands: [&[&str]; 2] = [&["test"], &["lint", "ci", "--consumer"]];
    for args in commands {
        let unknown_table = Sandbox::new();
        unknown_table.write("sc-lint.toml", "[setup]\ncommand = \"nope\"\n");
        let error = config_error(&unknown_table.run(&unknown_table.path(""), args));
        assert_eq!(error["code"], "config.unknown_table", "{args:?}");
        assert!(
            error["suggested_action"]
                .as_str()
                .is_some_and(|action| !action.contains("just setup")),
            "{args:?}: {error}"
        );

        let malformed_row = Sandbox::new();
        malformed_row.write(
            "sc-lint.toml",
            "[tool.sc-lint]\nminimum_version = \"0.4.0\"\n\n[[tool.sc-lint.lint]]\nname = \"lint\"\ncommand = [\"cargo\", \"check\"]\n\n[[tool.sc-lint.test]]\nname = 5\ncommand = [\"cargo\", \"test\"]\n",
        );
        let error = config_error(&malformed_row.run(&malformed_row.path(""), args));
        assert_eq!(error["code"], "CLI.SC_LINT_CONFIG_MALFORMED", "{args:?}");
        assert_eq!(error["details"]["profile"], "test", "{args:?}");
        assert!(
            error["suggested_action"]
                .as_str()
                .is_some_and(|action| action.contains("test` selectors")),
            "{args:?}: {error}"
        );
    }
}
