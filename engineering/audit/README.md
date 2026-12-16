# Engineering issue audit

This directory contains a conservative triage of the upstream `opengeos/RustGIS` issue and pull-request inventory, a targeted source/history review, and a small local draft for issue [#4734](https://github.com/opengeos/RustGIS/issues/4734).

## Reports

- [Issue triage and status summary](issue-triage-report.md)
- [Issue-to-code map](issue-code-map.md)
- [Issue and pull-request relationship review](issue-relationships.md)

## Saved data

The normalized JSON is under [`issues/`](issues/):

- [`all-issues.json`](issues/all-issues.json), [`open-issues.json`](issues/open-issues.json), and [`closed-issues.json`](issues/closed-issues.json)
- [`issue-comments.json`](issues/issue-comments.json)
- [`issue-pr-history.json`](issues/issue-pr-history.json)
- [`issue-dependencies.json`](issues/issue-dependencies.json)
- [`issue-to-code-map.json`](issues/issue-to-code-map.json)
- [`_current-upstream-checks.json`](issues/_current-upstream-checks.json), a focused live recheck of selected issues/PRs

The complete inventory was fetched at **2026-12-15T20:20:40.686519+00:00**. The focused API recheck was fetched at **2026-12-15T20:46:45.966297+00:00** for 11 issues and 7 PRs; it did **not** refresh every issue or PR in the full inventory.

## Method and limitations

- Classification uses labels, title markers, and bug-report template headings. Category, priority, severity, issue references, path mentions, and most issue/PR relationships are triage candidates, not maintainer decisions or verified findings.
- A closed issue, a `Closes #N` phrase, a cross-reference, or an automated candidate link is not by itself proof that a bug was fixed. The reports call out the few source/history dispositions reviewed manually.
- Five issues have targeted source traces; 781 have paths merely named in issue text/comments. See the code-map report for the distinction.
- The full source snapshot includes 1,460 issues and 3,227 PR records. 1,487 comments were retrieved for the issues; API comment-count mismatches: 0.
- Focused issue/PR checks are read-only and use `gh api`; the fetcher/refiner never create or update GitHub issues or PRs.
- Large raw API response dumps and the intermediate PR-status cache are git-ignored; the normalized JSON and Markdown summaries are retained.

## Refresh and regenerate

From the repository root, with authenticated `gh` and Python 3.10+:

```sh
python3 engineering/audit/scripts/fetch_issue_inventory.py
python3 engineering/audit/scripts/check_upstream_candidates.py
python3 engineering/audit/scripts/refine_issue_inventory.py
python3 engineering/audit/scripts/render_audit_reports.py
```

The full fetch may take a while. To check different candidates, pass comma-separated numbers, for example `--issues 4734,4737 --pull-requests 4732` to `check_upstream_candidates.py`. Source-reviewed dispositions are maintained explicitly in `refine_issue_inventory.py` and should only be changed when their evidence is re-reviewed.

## Local #4734 draft

The branch contains uncommitted Rust/doc changes for structured loss reporting and regression coverage. At the last toolchain check, neither `cargo` nor `rustc` was installed, so the Rust changes have **not** been compiled or tested. Python audit scripts were syntax-checked and the JSON/Markdown reports regenerated. No upstream comment or PR was posted.
