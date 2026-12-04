from __future__ import annotations

import json
from contextlib import redirect_stderr, redirect_stdout
from io import StringIO
from pathlib import Path
import sys
import tempfile
import unittest


from sc_lint.lint_line_counts import collect_file_counts
from sc_lint.lint_line_counts import evaluate_limits
from sc_lint.lint_line_counts import load_config
from sc_lint.lint_line_counts import main


class LineCountsTests(unittest.TestCase):
    def test_crate_budget_rejects_only_over_limit(self) -> None:
        with tempfile.TemporaryDirectory() as tempdir:
            root = seed_workspace(Path(tempdir))
            config_file = root / ".just/lint-config.toml"
            for budget, expected in ((1, 1), (2, 0), (3, 0)):
                with self.subTest(budget=budget):
                    config_file.write_text(f"[line_counts.crate_budgets]\ndemo = {budget}\n")
                    config = load_config(root)
                    failures = evaluate_limits(collect_file_counts(root, config), config)
                    with redirect_stdout(StringIO()):
                        self.assertEqual(main(["lint_line_counts.py", "--root", str(root), "--json"]), expected)
                    summary = json.loads((root / "artifacts/findings/line-counts/summary.json").read_text())
                    self.assertEqual(summary["limits"]["crate_budgets"], {"demo": budget})
                    self.assertEqual(failures, ["demo: crate prod=2 exceeds budget 1"] if expected else [])
                    self.assertEqual(summary["findings"], failures)

    def test_unbudgeted_crate_and_test_scope_do_not_count(self) -> None:
        with tempfile.TemporaryDirectory() as tempdir:
            root = seed_workspace(Path(tempdir))
            (root / "Cargo.toml").write_text('[workspace]\nmembers = ["crates/demo", "crates/other"]\nresolver = "2"\n')
            other = root / "crates/other"
            (other / "src").mkdir(parents=True)
            (other / "Cargo.toml").write_text('[package]\nname = "other"\nversion = "0.1.0"\nedition = "2024"\n')
            (other / "src/lib.rs").write_text("pub fn extra() {}\n" * 20)
            (root / ".just/lint-config.toml").write_text("[line_counts.crate_budgets]\ndemo = 2\n")
            with redirect_stdout(StringIO()):
                self.assertEqual(main(["lint_line_counts.py", "--root", str(root), "--json"]), 0)
            summary = json.loads((root / "artifacts/findings/line-counts/summary.json").read_text())
            self.assertEqual(summary["findings"], [])
            self.assertEqual({item["crate"]: item["prod"] for item in summary["crate_totals"]}, {"demo": 2, "other": 20})
            self.assertGreater(next(item["test"] for item in summary["crate_totals"] if item["crate"] == "demo"), 0)

    def test_invalid_crate_budgets_are_config_errors(self) -> None:
        with tempfile.TemporaryDirectory() as tempdir:
            root = seed_workspace(Path(tempdir))
            config_file = root / ".just/lint-config.toml"
            for value in ("0", "-1", '"3"', "true", "1.5"):
                with self.subTest(value=value):
                    config_file.write_text(f"[line_counts.crate_budgets]\ndemo = {value}\n")
                    with redirect_stderr(StringIO()):
                        self.assertEqual(main(["lint_line_counts.py", "--root", str(root)]), 3)
            config_file.write_text('[line_counts]\ncrate_budgets = "wrong"\n')
            with redirect_stderr(StringIO()):
                self.assertEqual(main(["lint_line_counts.py", "--root", str(root)]), 3)

    def test_absent_crate_is_a_non_failing_notice(self) -> None:
        with tempfile.TemporaryDirectory() as tempdir:
            root = seed_workspace(Path(tempdir))
            (root / ".just/lint-config.toml").write_text("[line_counts.crate_budgets]\nfuture = 1\n")
            output = StringIO()
            with redirect_stdout(output):
                self.assertEqual(main(["lint_line_counts.py", "--root", str(root)]), 0)
            self.assertIn("budgeted crate future not in workspace", output.getvalue())
            summary = json.loads((root / "artifacts/findings/line-counts/summary.json").read_text())
            self.assertEqual(summary["notices"], ["budgeted crate future not in workspace"])

    def test_existing_crate_without_counted_files_is_not_missing(self) -> None:
        with tempfile.TemporaryDirectory() as tempdir:
            root = seed_workspace(Path(tempdir))
            (root / ".just/lint-config.toml").write_text(
                '[line_counts.crate_budgets]\ndemo = 1\n[line_counts.exclusions]\n"crates/demo/src/lib.rs" = "fixture"\n'
            )
            with redirect_stdout(StringIO()):
                self.assertEqual(main(["lint_line_counts.py", "--root", str(root), "--json"]), 0)
            summary = json.loads((root / "artifacts/findings/line-counts/summary.json").read_text())
            self.assertEqual(summary["notices"], [])
            self.assertEqual(summary["findings"], [])

    def test_line_count_limit_is_config_driven(self) -> None:
        with tempfile.TemporaryDirectory() as tempdir:
            repo_root = seed_workspace(Path(tempdir))
            (repo_root / ".just/lint-config.toml").write_text(
                """\
[line_counts]
max_production_lines = 1
""",
                encoding="utf-8",
            )

            config = load_config(repo_root)
            counts = collect_file_counts(repo_root, config)
            failures = evaluate_limits(counts, config)

            self.assertEqual(len(failures), 1)
            self.assertIn("exceeds limit 1", failures[0])

    def test_line_count_exclusion_skips_named_file(self) -> None:
        with tempfile.TemporaryDirectory() as tempdir:
            repo_root = seed_workspace(Path(tempdir))
            (repo_root / ".just/lint-config.toml").write_text(
                """\
[line_counts]
max_production_lines = 1

[line_counts.exclusions]
"crates/demo/src/lib.rs" = "fixture exception"
""",
                encoding="utf-8",
            )

            result = main(["lint_line_counts.py", "--root", str(repo_root), "--json"])

            self.assertEqual(result, 0)
            summary = json.loads(
                (repo_root / "artifacts/findings/line-counts/summary.json").read_text(encoding="utf-8")
            )
            self.assertEqual(summary["findings"], [])

    def test_line_counts_table_falls_back(self) -> None:
        with tempfile.TemporaryDirectory() as tempdir:
            repo_root = seed_workspace(Path(tempdir))
            (repo_root / "sc-lint.toml").write_text("[logging]\nconsole = false\n", encoding="utf-8")
            (repo_root / ".just/lint-config.toml").write_text("[line_counts]\nmax_production_lines = 1\n", encoding="utf-8")
            self.assertEqual(load_config(repo_root).max_production_lines, 1)


def seed_workspace(repo_root: Path) -> Path:
    (repo_root / ".just").mkdir(parents=True, exist_ok=True)
    (repo_root / "Cargo.toml").write_text(
        """\
[workspace]
members = ["crates/demo"]
resolver = "2"
""",
        encoding="utf-8",
    )
    crate_dir = repo_root / "crates/demo/src"
    crate_dir.mkdir(parents=True, exist_ok=True)
    (repo_root / "crates/demo/Cargo.toml").write_text(
        """\
[package]
name = "demo"
version = "0.1.0"
edition = "2024"
""",
        encoding="utf-8",
    )
    (crate_dir / "lib.rs").write_text(
        """\
pub fn alpha() {}
pub fn beta() {}

#[cfg(test)]
mod tests {
    #[test]
    fn sample() {}
}
""",
        encoding="utf-8",
    )
    return repo_root


if __name__ == "__main__":
    unittest.main()
