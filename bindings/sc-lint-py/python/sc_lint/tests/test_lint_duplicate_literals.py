from __future__ import annotations

from contextlib import redirect_stderr
from contextlib import redirect_stdout
import io
import json
from pathlib import Path
import tempfile
import unittest

from sc_lint.lint_duplicate_literals import collect_duplicates
from sc_lint.lint_duplicate_literals import iter_string_literals
from sc_lint.lint_duplicate_literals import load_config
from sc_lint.lint_duplicate_literals import main


def write_workspace(root: Path, files: dict[str, str], table: str = "[duplicate_literals]\n") -> None:
    files = {
        "Cargo.toml": '[workspace]\nmembers = ["crates/*"]\n',
        "sc-lint.toml": table,
        "crates/a/Cargo.toml": '[package]\nname = "a"\n',
        **files,
    }
    for name, body in files.items():
        path = root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(body, encoding="utf-8")


class DuplicateLiteralsTests(unittest.TestCase):
    def setUp(self) -> None:
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)

    def findings(self) -> list[dict]:
        return collect_duplicates(self.root, load_config(self.root))

    def run_main(self) -> tuple[int, str]:
        out = io.StringIO()
        with redirect_stdout(out), redirect_stderr(out):
            code = main(["lint_duplicate_literals.py", "--root", str(self.root), "--json"])
        return code, out.getvalue()

    def test_scanner_reads_code_literals_only(self) -> None:
        source = (
            '// "comment"\n/* "block" */\n/// "doc"\n'
            "let q = '\"'; // \"trailing\"\n"
            '#[x(rename = "attr")]\nf(r#"a"b"#, b"by", br"c\\d", "multi\n//line");\n'
        )
        values = [value for _, value in iter_string_literals(source)]
        self.assertEqual(values, ["attr", 'a"b', "by", "c\\d", "multi\n//line"])

    def test_each_occurrence_is_listed_and_crates_are_separate(self) -> None:
        write_workspace(
            self.root,
            {
                "crates/a/src/lib.rs": 'const A: &str = "k";\nfn f() { g("once"); }\n',
                "crates/a/tests/t.rs": 'fn t() { g("k"); }\n',
                "crates/b/Cargo.toml": '[package]\nname = "b"\n',
                "crates/b/src/lib.rs": 'const B: &str = "once";\n',
            },
        )
        self.assertEqual(
            self.findings(),
            [{"crate": "crates/a", "literal": "k",
              "occurrences": ["crates/a/src/lib.rs:1", "crates/a/tests/t.rs:1"]}],
        )
        code, output = self.run_main()
        self.assertEqual(code, 1)
        self.assertEqual(json.loads(output)["data"]["status"], "fail")

    def test_options_exempt_occurrences(self) -> None:
        files = {
            "crates/a/src/lib.rs": (
                'const A: &str = "kk";\n#[cfg(test)]\nmod t {\n    fn f() { g("kk"); }\n}\n'
            ),
            "crates/a/src/generated.rs": 'const G: &str = "kk";\n',
        }
        write_workspace(self.root, files)
        self.assertEqual(len(self.findings()), 1)
        for option in (
            "min_length = 3",
            "exempt_patterns = ['k+']",
            "include_tests = false\nexempt_paths = ['*/generated.rs']",
        ):
            write_workspace(self.root, files, f"[duplicate_literals]\n{option}\n")
            self.assertEqual(self.findings(), [], option)

    def test_suppression_directive_and_clean_exit(self) -> None:
        write_workspace(
            self.root,
            {"crates/a/src/lib.rs": 'f("k");\n// lint-duplicate-literals: allow-next-line\nf("k");\n'},
        )
        self.assertEqual(self.run_main()[0], 0)

    def test_single_package_without_workspace_is_scanned(self) -> None:
        write_workspace(
            self.root,
            {"Cargo.toml": '[package]\nname = "p"\n', "src/lib.rs": 'f("k");\nf("k");\n'},
        )
        self.assertEqual([finding["crate"] for finding in self.findings()], ["."])

    def test_configuration_errors_exit_3(self) -> None:
        for table in ("", "[duplicate_literals]\nmin_lenght = 2\n", "[duplicate_literals]\nmin_length = -1\n"):
            write_workspace(self.root, {}, table)
            self.assertEqual(self.run_main()[0], 3, table)


if __name__ == "__main__":
    unittest.main()
