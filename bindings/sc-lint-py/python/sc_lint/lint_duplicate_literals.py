#!/usr/bin/env python3
"""Report every Rust string literal value that occurs more than once within a crate."""
from __future__ import annotations

import argparse
from collections import defaultdict
from fnmatch import fnmatch
from pathlib import Path
import re
import sys

from sc_lint.lint_common import CHAR_LITERAL_RE
from sc_lint.lint_common import ConfigError
from sc_lint.lint_common import LintDirectivePolicy
from sc_lint.lint_common import discover_repo_root
from sc_lint.lint_common import line_is_suppressed
from sc_lint.lint_common import monotonic_now
from sc_lint.lint_common import resolve_table
from sc_lint.lint_common import rust_file_test_scope
from sc_lint.lint_common import table_missing_error
from sc_lint.lint_common import workspace_manifest_paths
from sc_lint.lint_identity_literals import _read_rust_string_literal
from sc_lint.lint_identity_literals import _skip_rust_trivia
from sc_lint.python_adapter import AdapterError
from sc_lint.python_adapter import error_payload
from sc_lint.python_adapter import success_payload
from sc_lint.python_adapter import write_json as write_adapter_json
from sc_lint.view_common import relative_artifact_path
from sc_lint.view_common import reset_findings_dir
from sc_lint.view_common import write_json
from sc_lint.view_common import write_text


TOOL_NAME = "duplicate-literals"
CONFIG_TABLE = "duplicate_literals"
DIRECTIVE_POLICY = LintDirectivePolicy(tool_key=TOOL_NAME)
DEFAULTS = {"min_length": 1, "include_tests": True, "exempt_patterns": [], "exempt_paths": []}


def load_config(repo_root: Path, config_path: str | None = None) -> dict:
    table, _ = resolve_table(CONFIG_TABLE, Path(config_path) if config_path else None, repo_root)
    unknown = sorted(set(table) - set(DEFAULTS))
    if unknown:
        raise AdapterError("config", f"[{CONFIG_TABLE}] has unknown keys: {', '.join(unknown)}")
    config = {**DEFAULTS, **table}
    if type(config["min_length"]) is not int or config["min_length"] < 0:
        raise AdapterError("config", f"[{CONFIG_TABLE}].min_length must be a non-negative integer")
    if not isinstance(config["include_tests"], bool):
        raise AdapterError("config", f"[{CONFIG_TABLE}].include_tests must be a boolean")
    for key in ("exempt_patterns", "exempt_paths"):
        if not isinstance(config[key], list) or not all(isinstance(item, str) for item in config[key]):
            raise AdapterError("config", f"[{CONFIG_TABLE}].{key} must be an array of strings")
    for pattern in config["exempt_patterns"]:
        try:
            re.compile(pattern)
        except re.error as error:
            raise AdapterError("config", f"[{CONFIG_TABLE}].exempt_patterns: {pattern!r}: {error}") from error
    return config


def iter_string_literals(source: str):
    """Yield `(offset, value)` for each string literal; comments and char literals are skipped."""
    cursor = 0
    while cursor < len(source):
        if source.startswith(("//", "/*"), cursor):
            cursor = _skip_rust_trivia(source, cursor)
            continue
        literal = _read_rust_string_literal(source, cursor)
        if literal is not None:
            yield cursor, literal[1]
            cursor = literal[0]
            continue
        char_literal = CHAR_LITERAL_RE.match(source, cursor)
        if char_literal is not None:
            cursor = char_literal.end()
            continue
        if source[cursor].isalnum() or source[cursor] == "_":
            end = cursor + 1
            while end < len(source) and (source[end].isalnum() or source[end] == "_"):
                end += 1
            # `br"..."` and `cr"..."` are raw: read them from the `r`.
            if source[cursor:end] in ("br", "cr"):
                raw = _read_rust_string_literal(source, cursor + 1)
                if raw is not None:
                    yield cursor, raw[1]
                    end = raw[0]
            cursor = end
            continue
        cursor += 1


def collect_duplicates(repo_root: Path, config: dict) -> list[dict]:
    """Group literal occurrences by (crate, value) and keep the groups with two or more."""
    patterns = [re.compile(pattern) for pattern in config["exempt_patterns"]]
    findings: list[dict] = []
    # A single package without `[workspace]` has no members; scan it rather than pass on nothing.
    for manifest_path in workspace_manifest_paths(repo_root) or [repo_root / "Cargo.toml"]:
        crate_root = manifest_path.parent
        occurrences: defaultdict[str, list[str]] = defaultdict(list)
        paths = [p for name in ("src", "tests") for p in sorted((crate_root / name).rglob("*.rs"))]
        for abs_path in paths:
            rel_path = abs_path.relative_to(repo_root).as_posix()
            if any(fnmatch(rel_path, glob) for glob in config["exempt_paths"]):
                continue
            lines = abs_path.read_text(encoding="utf-8").splitlines()
            source = "\n".join(lines)
            # The leading "/" lets the scope helper see `src/` and `tests/` of a root crate.
            scope = rust_file_test_scope(Path("/") / abs_path.relative_to(crate_root), lines)
            for offset, value in iter_string_literals(source):
                line_number = source.count("\n", 0, offset) + 1
                if (
                    len(value) < config["min_length"]
                    or (not config["include_tests"] and scope[line_number - 1])
                    or any(pattern.fullmatch(value) for pattern in patterns)
                    or line_is_suppressed(line_number, lines, DIRECTIVE_POLICY)
                ):
                    continue
                occurrences[value].append(f"{rel_path}:{line_number}")
        crate = crate_root.relative_to(repo_root).as_posix()
        findings.extend(
            {"crate": crate, "literal": value, "occurrences": places}
            for value, places in sorted(occurrences.items())
            if len(places) > 1
        )
    return findings


def render(finding: dict) -> list[str]:
    head = f"{finding['crate']}: {finding['literal']!r} occurs {len(finding['occurrences'])} times"
    return [head, *(f"  {place}" for place in finding["occurrences"])]


def build_data(repo_root: Path, config: dict, findings: list[dict], elapsed_ms: int) -> dict:
    output_dir = reset_findings_dir(repo_root, TOOL_NAME)
    data = {
        "tool": f"sc-lint-{TOOL_NAME}",
        "status": "fail" if findings else "pass",
        "summary": (
            "duplicated string literals found in Rust code"
            if findings
            else "no duplicated string literals found in Rust code"
        ),
        "config": config,
        "findings": findings,
        "elapsed_ms": elapsed_ms,
    }
    write_json(output_dir / "summary.json", data)
    lines = [data["summary"], *(line for finding in findings for line in render(finding))]
    write_text(output_dir / "summary.txt", "\n".join(lines) + "\n")
    data["artifact_dir"] = relative_artifact_path(repo_root, output_dir)
    return data


def parse_args(argv: list[str]) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description="Reject string literals repeated within a Rust crate.")
    parser.add_argument("--root", help="Repo root to inspect.")
    parser.add_argument("--config", help="Repo config file override.")
    parser.add_argument("--json", action="store_true")
    return parser.parse_args(argv[1:])


def main(argv: list[str]) -> int:
    args = None
    try:
        args = parse_args(argv)
        repo_root = discover_repo_root(args.root)
        config = load_config(repo_root, args.config)
        started = monotonic_now()
        findings = collect_duplicates(repo_root, config)
        data = build_data(repo_root, config, findings, int((monotonic_now() - started) * 1000))
        if args.json:
            write_adapter_json(success_payload(summary=data["summary"], data=data))
        else:
            print(f"{TOOL_NAME} {'failed' if findings else 'passed'}")
            for finding in findings:
                print("\n".join(render(finding)))
        return 1 if findings else 0
    except (AdapterError, ConfigError) as caught:
        error = table_missing_error(caught) if isinstance(caught, ConfigError) else caught
        if args is not None and args.json:
            write_adapter_json(error_payload(error))
        else:
            print(error.message, file=sys.stderr)
        return 3 if error.kind == "config" else 1
    except Exception as caught:  # pragma: no cover - contract guardrail
        error = AdapterError(
            "backend_protocol",
            f"failed to evaluate duplicate literals: {caught}",
            details={"tool": f"sc-lint-{TOOL_NAME}"},
        )
        if args is not None and args.json:
            write_adapter_json(error_payload(error))
        else:
            print(error.message, file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
