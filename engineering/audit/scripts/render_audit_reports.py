#!/usr/bin/env python3
"""Render the Markdown summaries from the normalized saved issue/PR inventory."""
from __future__ import annotations

import json
from collections import Counter
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
AUDIT = ROOT / "engineering/audit"
ISSUES = AUDIT / "issues"
REVIEWED_ISSUES = [4193, 4195, 4645, 4678, 4734, 4737, 4706, 4714, 4693, 4688]


def load(path: Path) -> dict:
    return json.loads(path.read_text(encoding="utf-8"))


def md(value: object) -> str:
    text = str(value if value is not None else "")
    return text.replace("|", "\\|").replace("\r\n", "<br>").replace("\n", "<br>").strip()


def link_issue(issue: dict) -> str:
    number = issue["issue_number"]
    url = issue.get("url") or f"https://github.com/opengeos/RustGIS/issues/{number}"
    return f"[#{number}]({url})"


def link_pr(pr: dict) -> str:
    number = pr["pr_number"]
    url = pr.get("url") or f"https://github.com/opengeos/RustGIS/pull/{number}"
    return f"[#{number}]({url})"


def path_list(paths: list[str]) -> str:
    return ", ".join(f"`{path}`" for path in paths) if paths else "—"


def pr_state(pr: dict | None) -> str:
    if not pr:
        return "state unavailable"
    state = pr.get("state", "unknown")
    merged = pr.get("merged_at")
    if merged:
        state = f"merged {merged[:10]}"
    return state


def load_data() -> dict:
    return {
        "all": load(ISSUES / "all-issues.json"),
        "open": load(ISSUES / "open-issues.json"),
        "code_map": load(ISSUES / "issue-to-code-map.json"),
        "dependencies": load(ISSUES / "issue-dependencies.json"),
        "pr_history": load(ISSUES / "issue-pr-history.json"),
        "live": load(ISSUES / "_current-upstream-checks.json"),
    }


def render_readme(data: dict) -> str:
    meta = data["all"]["metadata"]
    current = data["live"]
    inventory_time = meta.get("retrieved_at_utc", "unknown")
    current_time = current.get("checked_at_utc", "unknown")
    return f'''# Engineering issue audit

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

The complete inventory was fetched at **{inventory_time}**. The focused API recheck was fetched at **{current_time}** for {len(current.get('issues', []))} issues and {len(current.get('pull_requests', []))} PRs; it did **not** refresh every issue or PR in the full inventory.

## Method and limitations

- Classification uses labels, title markers, and bug-report template headings. Category, priority, severity, issue references, path mentions, and most issue/PR relationships are triage candidates, not maintainer decisions or verified findings.
- A closed issue, a `Closes #N` phrase, a cross-reference, or an automated candidate link is not by itself proof that a bug was fixed. The reports call out the few source/history dispositions reviewed manually.
- Five issues have targeted source traces; 781 have paths merely named in issue text/comments. See the code-map report for the distinction.
- The full source snapshot includes {meta.get('unique_issue_numbers', 0):,} issues and {meta.get('unique_pull_request_records_separated', 0):,} PR records. {meta.get('comment_records_retrieved', 0):,} comments were retrieved for the issues; API comment-count mismatches: {len(meta.get('issues_with_api_comment_count_mismatch', []))}.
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
'''


def render_triage(data: dict) -> str:
    all_data = data["all"]
    issues = all_data["issues"]
    meta = all_data["metadata"]
    current = data["live"]
    issue_by = {issue["issue_number"]: issue for issue in issues}
    current_issue_by = {issue["number"]: issue for issue in current.get("issues", [])}
    pr_by = {pr["pr_number"]: pr for pr in data["pr_history"]["pull_requests"]}
    statuses = Counter(issue["assessment"]["resolution_status"] for issue in issues if issue["state"] == "open")
    categories = Counter((issue["assessment"]["category"], issue["assessment"]["priority"]) for issue in issues if issue["state"] == "open")
    statuses_table = "\n".join(f"| {md(status)} | {count:,} |" for status, count in sorted(statuses.items()))
    categories_table = "\n".join(f"| {md(category)} | {md(priority)} | {count:,} |" for (category, priority), count in sorted(categories.items()))

    selected_rows = []
    for number in REVIEWED_ISSUES:
        issue = issue_by.get(number)
        if not issue:
            continue
        assessment = issue["assessment"]
        live = current_issue_by.get(number)
        live_state = live.get("state", "not rechecked") if live else "not rechecked"
        live_claims = assessment.get("upstream_live_check", {}).get("claim_comments", [])
        claimant = ", ".join(sorted({comment.get("author", "unknown") for comment in live_claims})) or "—"
        note = assessment.get("status_note", "")
        selected_rows.append(
            f"| {link_issue(issue)} | {issue['state']} / {live_state} | {md(assessment.get('category'))} / {md(assessment.get('priority'))} | {md(assessment.get('resolution_status'))} | {md(claimant)} | {md(note)} |"
        )

    open_candidate_rows = []
    for issue in issues:
        if issue["state"] != "open" or issue["assessment"].get("resolution_status") != "Open PR candidate — relation unverified":
            continue
        open_candidates = [pr_by[number] for number in issue.get("candidate_prs", []) if number in pr_by and pr_by[number].get("state") == "open"]
        candidates = []
        for pr in open_candidates:
            freshness = "live recheck" if pr.get("status_source") == "focused live API recheck" else "saved status"
            candidates.append(f"{link_pr(pr)} ({freshness}) — {md(pr.get('title'))}")
        open_candidate_rows.append(
            f"| {link_issue(issue)} — {md(issue.get('title'))} | {'<br>'.join(candidates) or '—'} | relation unverified; confirm diff, timeline and closing semantics |"
        )

    current_issue_rows = []
    for issue in current.get("issues", []):
        assignees = ", ".join(issue.get("assignees", [])) or "—"
        claim_comments = [
            c for c in issue.get("comments", [])
            if any(phrase in (c.get("body", "").lower()) for phrase in ("i'm taking", "i’ll take", "i'll take", "i'm working", "i am working", "i’d like to work on", "i'd like to work on", "i’ll take this"))
        ]
        claimants = ", ".join(sorted({c.get("author") or "unknown" for c in claim_comments})) or "—"
        current_issue_rows.append(f"| [#{issue['number']}]({issue.get('url')}) | {md(issue.get('state'))} | {issue.get('comment_count_api', 0)} | {md(assignees)} | {md(claimants)} | {md(issue.get('updated_at'))} |")

    current_pr_rows = []
    for pr in current.get("pull_requests", []):
        changed = ", ".join(f"`{p}`" for p in pr.get("changed_files", [])) or "—"
        merged = pr.get("merged_at") or "—"
        current_pr_rows.append(f"| [#{pr['number']}]({pr.get('url')}) | {md(pr.get('state'))} | {md(merged)} | {md(pr.get('author'))} | {md(changed)} |")

    return f'''# Issue triage and status summary

Generated from the saved upstream inventory and a separate focused API recheck. This is a triage aid, not a maintainer-assigned priority list or a statement that every candidate relationship is valid.

## Snapshot

- **Repository:** `{md(meta.get('source_repository'))}`
- **Full issue/PR inventory retrieved:** `{md(meta.get('retrieved_at_utc'))}`
- **Classification/reporting regenerated:** `{md(meta.get('classification_reviewed_at_utc'))}`
- **Focused current API recheck:** `{md(current.get('checked_at_utc'))}` ({len(current.get('issues', []))} issues and {len(current.get('pull_requests', []))} PRs only)
- **Inventory:** {meta.get('unique_issue_numbers', 0):,} issues ({meta.get('open_issues', 0):,} open; {meta.get('closed_issues', 0):,} closed), {meta.get('unique_pull_request_records_separated', 0):,} PR records
- **Issue comments:** {meta.get('comment_records_retrieved', 0):,} retrieved; {len(meta.get('issues_with_api_comment_count_mismatch', []))} issue comment-count mismatches

The focused recheck is not a full inventory refresh. Most issue state and all unselected relationships remain as captured in the full snapshot.

## Open issue classification candidates

Priority and severity are heuristic candidates from labels/title/template indicators; they are not maintainer-set values or independently validated impact.

| Candidate category | Priority candidate | Open issues |
|---|---:|---:|
{categories_table}

## Open triage disposition

| Disposition | Count |
|---|---:|
{statuses_table}

An open PR association by itself is counted separately as **Open PR candidate — relation unverified**. An issue with a contributor claim/assignee is flagged for coordination even when the automated PR association is weak.

## Targeted issue reviews

Snapshot state is shown first; focused live state second. The selected rows are the issues manually/source reviewed during this pass, not an exhaustive investigation of all 1,460 issues.

| Issue | Snapshot / live state | Category / priority candidate | Disposition | Live claimant comment | Review note |
|---|---|---|---|---|---|
{chr(10).join(selected_rows)}

## Open issues with an open PR candidate (all unverified)

These {len(open_candidate_rows)} rows are generated link candidates, not manual fix assessments. The PR's saved state source is called out; only the {len(current.get('pull_requests', []))} PRs in the focused check were rechecked live.

| Issue | Open PR candidate(s) | Required verification |
|---|---|---|
{chr(10).join(open_candidate_rows)}

## Focused issue recheck

| Issue | Live state | Comments | Assignees | Claim comments | Updated |
|---|---|---:|---|---|---|
{chr(10).join(current_issue_rows)}

## Focused PR recheck

| PR | Live state | Merged at | Author | Changed files |
|---|---|---|---|---|
{chr(10).join(current_pr_rows)}

## Validation boundary

The local #4734 changes remain a **draft**: they have not been compiled or tested because `cargo` and `rustc` were unavailable at the last check. The issue remains open and unassigned in the live recheck; open PR #4732 is an overlap/coordination risk, not a verified fix. See [relationship review](issue-relationships.md) and [code map](issue-code-map.md).
'''


def render_code_map(data: dict) -> str:
    code_data = data["code_map"]
    all_meta = data["all"]["metadata"]
    issue_by = {issue["issue_number"]: issue for issue in data["all"]["issues"]}
    rows = []
    file_counts: Counter[str] = Counter()
    traced_count = 0
    for row in code_data["issues"]:
        paths = row.get("source_traced_paths", [])
        file_counts.update(paths)
        if not paths:
            continue
        traced_count += 1
        issue = issue_by.get(row["issue_number"], {"issue_number": row["issue_number"], "url": None, "title": ""})
        rows.append(
            f"| {link_issue(issue)} — {md(issue.get('title'))} | {path_list(paths)} | {md(row.get('mapping_status'))} | {md(row.get('evidence'))} |"
        )
    frequency = "\n".join(f"| `{path}` | {count} |" for path, count in sorted(file_counts.items())) or "| — | 0 |"
    return f'''# Issue-to-code map

Generated from the issue report/path mentions plus the limited source traces recorded in the manual assessment. **A path named in an issue is not a verified affected path.**

## Coverage

- {len(code_data['issues']):,} issue rows in the map.
- {sum(bool(row.get('paths_named_in_issue_or_comments')) for row in code_data['issues']):,} issues name at least one tracked path in the issue body/comments.
- {traced_count} issues have an explicit source trace in this audit.
- Full machine-readable map: [`issues/issue-to-code-map.json`](issues/issue-to-code-map.json).

## Source-traced issues

| Issue | Source-traced paths | Mapping status | Review evidence |
|---|---|---|---|
{chr(10).join(rows)}

## Source-traced path frequency

| Path | Reviewed issue count |
|---|---:|
{frequency}

## Interpretation

The `{all_meta.get('assessment_method', '')}` workflow deliberately retains reported path mentions separately from source-traced paths. The map is incomplete by design: the issue inventory has not been source-audited end-to-end. The #4734 row describes a local draft on this branch; it does not mean the upstream issue is resolved, and that Rust draft is still unvalidated.
'''


def render_relationships(data: dict) -> str:
    issue_by = {issue["issue_number"]: issue for issue in data["all"]["issues"]}
    pr_history = data["pr_history"]["pull_requests"]
    pr_by = {pr["pr_number"]: pr for pr in pr_history}
    dep_rows = data["dependencies"]["issues"]
    issue_candidates = data["pr_history"].get("issue_candidates", [])
    candidate_count = sum(bool(issue.get("candidate_prs")) for issue in issue_by.values())
    related_count = sum(bool(row.get("related_issue_candidates")) for row in dep_rows)
    related_edges = sum(len(row.get("related_issue_candidates", [])) for row in dep_rows)
    explicit_count = sum(bool(row.get("explicit_dependency_candidates")) for row in dep_rows)
    explicit_edges = sum(len(row.get("explicit_dependency_candidates", [])) for row in dep_rows)

    relationship_rows = []
    for number in REVIEWED_ISSUES:
        issue = issue_by.get(number)
        if not issue:
            continue
        candidates = issue.get("candidate_prs", [])
        candidate_text = []
        for candidate in candidates[:7]:
            pr = pr_by.get(candidate)
            if pr:
                candidate_text.append(f"{link_pr(pr)} ({md(pr_state(pr))})")
            else:
                candidate_text.append(f"PR #{candidate} (candidate record unavailable)")
        if len(candidates) > 7:
            candidate_text.append(f"+{len(candidates) - 7} more")
        closing = issue.get("closing_prs", [])
        merged_closing = issue.get("merged_closing_prs", [])
        closing_text = ", ".join(f"#{n}" for n in closing) or "—"
        merged_text = ", ".join(f"#{n}" for n in merged_closing) or "—"
        relationship_rows.append(
            f"| {link_issue(issue)} | {md(issue.get('state'))} | {'; '.join(candidate_text) or '—'} | {closing_text} | {merged_text} | {md(issue['assessment'].get('status_note'))} |"
        )

    dep_selected = []
    for number in REVIEWED_ISSUES:
        row = next((x for x in dep_rows if x["issue_number"] == number), None)
        if not row:
            continue
        if row.get("related_issue_candidates") or row.get("explicit_dependency_candidates"):
            dep_selected.append(
                f"| #{number} | {', '.join('#'+str(n) for n in row.get('related_issue_candidates', [])) or '—'} | {', '.join('#'+str(n) for n in row.get('explicit_dependency_candidates', [])) or '—'} |"
            )

    return f'''# Issue and pull-request relationship review

Issue/PR links and dependencies are intentionally labeled **candidates**. The normalizer combines issue text/comment number references, GitHub cross-reference/timeline links, and PR-body closing syntax. A candidate is not proof of semantic relevance or a fix.

## Candidate-link coverage

- {candidate_count:,} of {len(issue_by):,} issues have at least one candidate PR association.
- {related_count:,} issues have at least one related-issue reference candidate ({related_edges:,} candidate edges).
- {explicit_count:,} issues have a possible explicit dependency phrase ({explicit_edges:,} candidate edges).
- Machine-readable outputs: [`issues/issue-pr-history.json`](issues/issue-pr-history.json) and [`issues/issue-dependencies.json`](issues/issue-dependencies.json).

These counts describe candidate discovery, not validated graph edges. The large number of PR candidates is expected from references, follow-up reports, and cross-links; use the manually reviewed cases below for stronger claims.

## Manually reviewed candidate relationships

| Issue | State | Candidate PRs (current status where rechecked) | Closing syntax in PR body | Merged closing PRs | Interpretation |
|---|---|---|---|---|---|
{chr(10).join(relationship_rows)}

## Selected issue-reference candidates

| Issue | Related issue references | Explicit dependency phrase candidates |
|---|---|---|
{chr(10).join(dep_selected) if dep_selected else '| — | — | — |'}

## Findings that need careful separation

- **#4193:** merged PR #4263 is the verified disposition: Assign Projection Vector refuses map-layer/table inputs and directs users to Define Projection. Other PR candidates are not automatically part of that fix.
- **#4195 / #4645:** merged PRs #4296 and #4644 provide partial staging/scale mitigation for #4195; #4645 is a separate open proposal to use a shared projected CRS already held by map layers. Neither relationship alone proves the remaining cases fixed.
- **#4678 / #4676:** #4678 is a tracking umbrella. Merged PR #4676 is a measured layer-read caching change, but it is not an issue-linked closing PR for #4678; treat it as context, not disposition.
- **#4734 / #4732 / #4735:** #4732 is open, by the issue author, and changes `crates/engine/src/cmd/imagery.rs` and engine tests. Current diff review shows the overview notice still uses plain `s.notify` and does not add the requested loss codes. Its body points to open issue #4735 for path-based off-window work, so the file-output path is also an overlap/coordination concern. PR #4732 is not a verified fix for #4734.
- **#4714 / #4732:** #4732 is an open PR with closing syntax for #4714; that PR has not merged, so #4714 remains open.
- **#4693 / #4708:** #4708 is an open PR whose title and file changes match the reported STAC behavior and whose body has closing syntax for #4693. It is not merged; #4693 remains open. The issue also has a contributor comment offering to take it.
- **#4737, #4706, and #4688:** contributor comments indicate work/ownership on the open issues. PR #4641 appears as a candidate for #4737/#4706, but its mention/merge is not proof that either newly reported behavior is fixed.

The `merged_closing_prs` field only means a merged PR body contains closing syntax. It is not independent test or source verification. See the triage report for the focused live state and the issue code map for source-traced evidence.
'''


def main() -> None:
    data = load_data()
    (AUDIT / "README.md").write_text(render_readme(data), encoding="utf-8")
    (AUDIT / "issue-triage-report.md").write_text(render_triage(data), encoding="utf-8")
    (AUDIT / "issue-code-map.md").write_text(render_code_map(data), encoding="utf-8")
    (AUDIT / "issue-relationships.md").write_text(render_relationships(data), encoding="utf-8")
    print(json.dumps({
        "reports": [
            "engineering/audit/README.md",
            "engineering/audit/issue-triage-report.md",
            "engineering/audit/issue-code-map.md",
            "engineering/audit/issue-relationships.md",
        ],
        "generated_at_utc": datetime.now(timezone.utc).isoformat(),
    }, indent=2))


if __name__ == "__main__":
    main()
