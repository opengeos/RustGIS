#!/usr/bin/env python3
"""Build a cargo-nextest filter expression for tests that call GDAL/DuckDB `test_runs()`.

Scans `crates/data` and `crates/engine` for Rust test functions whose body calls
`test_runs()`, so renaming or adding a GDAL/DuckDB test with any name is picked
up automatically without hardcoding test names in workflow YAML.
"""

from __future__ import annotations

import pathlib
import re
import sys

FN_RE = re.compile(r"^\s*(?:pub(?:\([^)]*\))?\s+)?(?:async\s+)?fn\s+([A-Za-z_][A-Za-z0-9_]*)\b")
TEST_RUNS_CALL_RE = re.compile(r"\btest_runs\s*\(")
# Definitions of `test_runs` themselves live in these modules; skip their own `fn test_runs`.
SKIP_FNS = {"test_runs"}


def find_test_runs_functions(roots: list[pathlib.Path]) -> list[str]:
    names: set[str] = set()
    for root in roots:
        if not root.exists():
            continue
        for path in sorted(root.rglob("*.rs")):
            text = path.read_text(encoding="utf-8", errors="replace")
            if "test_runs(" not in text:
                continue
            current_fn: str | None = None
            for line in text.splitlines():
                m = FN_RE.match(line)
                if m:
                    current_fn = m.group(1)
                if current_fn and current_fn not in SKIP_FNS and TEST_RUNS_CALL_RE.search(line):
                    names.add(current_fn)
    return sorted(names)


def build_filter(roots: list[pathlib.Path]) -> str:
    names = find_test_runs_functions(roots)
    if not names:
        raise RuntimeError("No test_runs() callers found under crates/data or crates/engine")
    # Exact function-name suffix match (`::name` or bare `name`) so each caller is selected
    # regardless of module path, unioned with gdal/duckdb/filegdb module matches.
    escaped = "|".join(re.escape(n) for n in names)
    return (
        "(package(rustgis-data) | package(rustgis-engine)) & "
        f"(test(/(?:^|::)(?:{escaped})$/) | test(/gdal|duckdb|filegdb/))"
    )


def main(argv: list[str]) -> int:
    repo = pathlib.Path(argv[1]) if len(argv) > 1 else pathlib.Path(".")
    roots = [repo / "crates" / "data", repo / "crates" / "engine"]
    print(build_filter(roots))
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv))
