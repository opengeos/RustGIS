#!/usr/bin/env python3
"""Build a cautious, auditable issue triage from the saved upstream GitHub snapshot.

This script does not treat a closed issue or a PR mention as a verified fix. Text references,
priority buckets and path mentions remain candidates unless an assessment records source/history
evidence explicitly. Run fetch_issue_inventory.py first to refresh the source snapshot.
"""
from __future__ import annotations

import json
import re
import subprocess
from collections import Counter, defaultdict
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / "engineering" / "audit" / "issues"


def load(name: str):
    return json.loads((OUT / name).read_text(encoding="utf-8"))


def save(name: str, value) -> None:
    (OUT / name).write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")


def refs(text: str) -> set[int]:
    return {int(n) for n in re.findall(r"(?<![A-Za-z0-9_])#(\d+)\b", text or "")}


def extract_paths(text: str, tracked: set[str]) -> list[str]:
    candidates = re.findall(r"(?:crates|apps|docs|tests|\.github)/[A-Za-z0-9_./@+-]+", text or "")
    return sorted({p.rstrip(".,:;`)]}") for p in candidates if p.rstrip(".,:;`)]}") in tracked})


def section(text: str, names: tuple[str, ...], limit: int = 1600) -> str | None:
    if not text:
        return None
    headings = list(re.finditer(r"(?im)^\s{0,3}#{1,6}\s+(.+?)\s*$", text))
    wanted = {name.lower() for name in names}
    for i, heading in enumerate(headings):
        title = re.sub(r"[^a-z0-9 ]", "", heading.group(1).lower()).strip()
        if title in wanted:
            end = headings[i + 1].start() if i + 1 < len(headings) else len(text)
            content = text[heading.end():end].strip()
            if content:
                return content[:limit]
    return None


def classify(issue: dict) -> tuple[str, str, str, str, str]:
    """Return category, priority, severity, subsystem, and a short classification basis."""
    title = issue.get("title") or ""
    body = issue.get("description") or ""
    text = f"{title}\n{body}".lower()
    lower_title = title.lower()
    labels = {str(label).lower() for label in issue.get("labels", [])}

    has_bug_template = bool(re.search(
        r"(?im)^\s*#{1,6}\s*what happened\??\s*$.*?^\s*#{1,6}\s*steps to reproduce\b",
        body,
        re.S,
    ))
    bug_title = bool(re.search(r"^\s*(?:\[bug\]|bug:|bug\b)", title, re.I))
    feature_title = "[feature]" in lower_title or "[enhancement]" in lower_title
    tracking = "[tracking]" in lower_title or "tracking issue" in lower_title
    is_bug = "bug" in labels or "regression" in labels or bug_title or (has_bug_template and not feature_title)
    is_feature = "enhancement" in labels or "wishlist" in labels or feature_title
    security_bug = bool(
        ("security" in labels or "[security]" in lower_title)
        and is_bug
    ) or bool(is_bug and re.search(
        r"\b(security vulnerability|remote code execution|credential leak|sql injection|arbitrary code execution)\b",
        text,
    ))
    is_docs = "documentation" in labels or bool(re.search(r"\b(docs?|documentation|typo in guide)\b", lower_title))
    is_perf = "performance" in labels or bool(re.search(r"\b(performance|faster|lighter|slow|latency|startup time|memory consumption)\b", lower_title))
    is_regression = "regression" in labels or bool(re.search(r"^\s*\[regression\]", title, re.I))

    if security_bug:
        category = "security"
    elif tracking:
        category = "tracking"
    elif is_regression:
        category = "regression"
    elif is_bug:
        category = "bug"
    elif is_docs:
        category = "documentation"
    elif is_perf:
        category = "performance"
    elif is_feature:
        category = "enhancement"
    else:
        category = "other"

    explicit_p0 = bool(
        {"p0", "priority: critical", "critical"} & labels
        or re.search(r"\[p0\]|\bpriority\s*:?\s*p0\b", title, re.I)
    )
    if security_bug or explicit_p0:
        priority, severity = "P0", "critical"
    elif category in {"bug", "regression"}:
        priority, severity = "P1", "high"
    elif category == "documentation":
        priority, severity = "P3", "low"
    else:
        priority, severity = "P2", "medium"

    if security_bug:
        subsystem = "security/data-ingestion"
    elif any(term in text for term in ("geolibre", "working_crs", "gp.run", "summarize_within")):
        subsystem = "analysis/geolibre"
    elif any(term in text for term in ("raster", "geotiff", "warp", "georeferenc", "nodata", "cog", "zonal")):
        subsystem = "raster/georeferencing"
    elif any(term in text for term in ("crs", "projection", "coordinate", "datum", "epsg", "transform")):
        subsystem = "crs/transformations"
    elif any(term in text for term in ("label", "callout", "symbology", "render", "legend", "style")):
        subsystem = "rendering/cartography"
    elif any(term in text for term in ("package", "geopackage", "shapefile", "geodatabase", "read", "import", "export", "stac", "download")):
        subsystem = "data/providers-and-io"
    elif any(term in text for term in ("undo", "redo", "edit", "attribute table", "feature")):
        subsystem = "editing/data-model"
    elif any(term in text for term in ("ui", "window", "pane", "dialog", "button", "touch", "mobile")):
        subsystem = "ui/platform"
    elif any(term in text for term in ("cli", "mcp", "assistant", "plugin", "script", "command")):
        subsystem = "commands/extensions"
    else:
        subsystem = "unclassified"

    if "bug" in labels or "regression" in labels or bug_title:
        basis = "repository label/title"
    elif has_bug_template:
        basis = "bug-report template headings"
    elif tracking:
        basis = "tracking title marker"
    elif is_feature:
        basis = "enhancement label/title"
    elif is_docs or is_perf:
        basis = "label/title keyword"
    else:
        basis = "unclassified from labels/title; review required"
    return category, priority, severity, subsystem, basis


def claim_in_comments(comments: list[dict]) -> str | None:
    patterns = (
        r"\b(?:i['’]?m taking|i['’]?ll take|i am taking|i am working on|working on this|"
        r"i['’]?ll work on|i['’]?d like to work on|taking this one)\b",
    )
    for comment in comments:
        body = comment.get("body", "")
        if any(re.search(pattern, body, re.I) for pattern in patterns):
            author = comment.get("author") or "unknown contributor"
            return author
    return None


# Explicit assessments from inspected source/history. These supplement heuristics; they do not
# make claims of local runtime reproduction or successful validation.
MANUAL = {
    4193: {
        "resolution_status": "Already fixed",
        "status_note": "Closed by merged upstream PR #4263 (2026-12-11). Source and PR metadata show Assign Projection Vector refuses map layers/tables and directs users to Define Projection; this is a verified disposition of #4193, not a claim that other staging issues are fixed.",
        "reproduction_status": "Merged-PR regression evidence inspected; not rerun locally",
        "root_cause": "The command could label staged UTM coordinates with the layer's own CRS. Merged PR #4263 now refuses map-layer use and points to the built-in Define Projection command.",
        "verified_code_paths": ["crates/geolibre/src/lib.rs"],
    },
    4195: {
        "resolution_status": "Needs upstream coordination",
        "status_note": "Still open in the live check. Merged PRs #4296 and #4644 provide partial mitigation (scale reporting and refusal beyond the 0.5% length-distortion bound); open issue #4645 separately proposes staging map layers in a shared projected CRS. The remaining output precision and wide shared-layer cases are not shown fixed.",
        "reproduction_status": "Reported numeric reproduction/source path reviewed; not rerun locally",
        "root_cause": "The no-raster GeoLibre working-CRS path derives one UTM zone from unioned vector extents, which can distort measurements far from its central meridian; it does not select a shared projected CRS for map layers.",
        "verified_code_paths": ["crates/geolibre/src/lib.rs", "crates/geolibre/src/tests.rs"],
    },
    4645: {
        "resolution_status": "Investigated",
        "status_note": "Still open and unassigned in the live check. Source review confirms the current working_crs logic chooses a raster CRS or derives longitude/latitude/UTM from vector extents; it does not select a shared projected CRS already held by map layers. The proposal still needs runner-output CRS verification, correct held_in treatment, unit notices, non-UTM scale checks and behavior-change tests.",
        "reproduction_status": "Code path inspected; behavior change not implemented or runtime-tested",
        "root_cause": "The GeoLibre working-CRS selector has no branch for a shared projected CRS among map-layer inputs.",
        "verified_code_paths": ["crates/geolibre/src/lib.rs", "crates/geolibre/src/tests.rs"],
    },
    4678: {
        "resolution_status": "Investigated",
        "status_note": "Tracking/performance umbrella, not one defect. Merged PR #4676 is an independently reviewed, measured layer-read caching change but is not an issue-linked closing PR; treat it as context only. Issue-level findings and any remaining child work require separate review.",
        "reproduction_status": "Issue/PR history reviewed; no local benchmark run",
        "root_cause": "Tracking issue; no single root cause applies to the umbrella.",
        "verified_code_paths": ["crates/engine/src/lib.rs"],
    },
    4734: {
        "resolution_status": "Fix drafted; validation and upstream coordination pending",
        "status_note": "Live issue check: open, unassigned, zero comments, no issue timeline events, last updated 2026-12-15T17:48:23Z. Open PR #4732 is by the issue author, modifies the same imagery command/tests, and describes the resampled-class/overview notices, but it does not add the requested loss codes; treat it as an overlap/coordination risk, not a fix. Its body also points to open issue #4735 for path-based off-window work, so the file-output path deserves coordination too. A local patch and regression tests are drafted; no upstream comment or PR was posted.",
        "live_check_snapshot": "engineering/audit/issues/_current-upstream-checks.json",
        "overlap_candidate_prs": [4732],
        "overlap_candidate_issues": [4735],
        "reproduction_status": "Source-path defect confirmed; runtime regression tests added but not run (no Rust toolchain installed)",
        "root_cause": "On the inspected base, warp_to_fit and project_raster in crates/engine/src/cmd/imagery.rs called report_resampled_classes and emitted overview notices via plain Session::notify, so those notices had no LossCode. The existing class-resampling test checked text/output metadata but not structured codes. Existing LossCode::ApproximatedOverview already describes using overview values; class-name loss needs a new DroppedClassNames code.",
        "proposed_fix": "Report resampled class-name loss with LossCode::DroppedClassNames and a NoticeText template; use existing LossCode::ApproximatedOverview for reduced-resolution warp/project notices; add lossy/clean coverage for both commands and memory/file outputs; document the codes.",
        "test_requirements": "Assert code and NoticeText template for lossy class resampling, no class loss for nearest/mode/palette-safe/clean inputs, overview code for both raster.georeference and raster.project, no overview code at full resolution, and both memory/file outputs.",
        "verified_code_paths": ["crates/engine/src/cmd/imagery.rs", "crates/data/src/loss.rs", "crates/engine/src/tests.rs", "docs/user-guide/loss-codes.md"],
    },
    4737: {
        "resolution_status": "Needs upstream coordination",
        "status_note": "Open issue has a comment by a contributor saying they are taking it; no competing implementation was started.",
    },
    4706: {
        "resolution_status": "Needs upstream coordination",
        "status_note": "Open issue has a contributor comment indicating work is underway; no competing implementation was started.",
    },
    4714: {
        "resolution_status": "Needs upstream coordination",
        "status_note": "Open PR #4732 by the issue author implements the requested georeferencing transform/fit UI. The PR is related to #4714, not a fix for #4734.",
    },
    4693: {
        "resolution_status": "Needs upstream coordination",
        "status_note": "Open PR #4708 addresses the reported HTTP scheme/repeated-item behavior; verify its checks and merge disposition before duplicate work.",
    },
    4688: {
        "resolution_status": "Needs upstream coordination",
        "status_note": "Open issue has a contributor comment saying they are taking it; no competing implementation was started.",
    },
}


def main() -> None:
    all_data = load("all-issues.json")
    comments_data = load("issue-comments.json")
    live_checks = load("_current-upstream-checks.json") if (OUT / "_current-upstream-checks.json").exists() else {"issues": [], "pull_requests": []}
    live_issue_by = {issue["number"]: issue for issue in live_checks.get("issues", [])}
    live_pr_by = {pr["number"]: pr for pr in live_checks.get("pull_requests", [])}
    pr_history_path = OUT / "issue-pr-history.json"
    previous_pr_data = load("issue-pr-history.json") if pr_history_path.exists() else {"pull_requests": []}
    raw_path = OUT / "_api-records.json"
    raw_is_newest = raw_path.exists() and (not pr_history_path.exists() or raw_path.stat().st_mtime > pr_history_path.stat().st_mtime)
    if raw_is_newest:
        raw = json.loads(raw_path.read_text(encoding="utf-8"))
        prs = [record for record in raw if "pull_request" in record]
    else:
        # The fetched or previously normalized PR history is authoritative when newer than the
        # optional raw payload; it retains mention/closing candidates even when raw payloads are absent.
        prs = []
        for record in previous_pr_data.get("pull_requests", []):
            number = record.get("pr_number", record.get("number"))
            if number is None:
                continue
            prs.append({**record, "number": number, "body": record.get("body", "")})
    pr_status_path = OUT / "_pr-status.json"
    pr_status = json.loads(pr_status_path.read_text(encoding="utf-8")) if pr_status_path.exists() else previous_pr_data.get("pull_requests", [])
    pr_status_by = {}
    for record in previous_pr_data.get("pull_requests", []):
        number = record.get("number", record.get("pr_number"))
        if number is not None:
            pr_status_by[number] = record
    for record in pr_status:
        number = record.get("number", record.get("pr_number"))
        if number is None:
            continue
        existing = pr_status_by.get(number, {})
        if (record.get("updated_at") or "") >= (existing.get("updated_at") or ""):
            pr_status_by[number] = {**existing, **record}
    # Selected current API checks supersede the older bulk PR-status snapshot for those PRs.
    for live_pr in live_checks.get("pull_requests", []):
        number = live_pr.get("number")
        if number is not None:
            pr_status_by[number] = {**pr_status_by.get(number, {}), **live_pr}
    comment_by = {row["issue_number"]: row["comments"] for row in comments_data["issues"]}
    issues = all_data["issues"]
    issue_numbers = {issue["issue_number"] for issue in issues}
    pr_numbers = {pr["number"] for pr in prs}
    issue_by = {issue["issue_number"]: issue for issue in issues}
    tracked = set(subprocess.run(["git", "ls-files"], cwd=ROOT, text=True, capture_output=True, check=True).stdout.splitlines())

    # All references here are candidates. In particular, a number in a report or PR title/body is
    # not proof that a pull request fixes an issue.
    issue_mentions_prs: dict[int, set[int]] = defaultdict(set)
    issue_mentions_issues: dict[int, set[int]] = defaultdict(set)
    pr_mentions_issues: dict[int, set[int]] = defaultdict(set)
    pr_closes_issues: dict[int, set[int]] = defaultdict(set)
    for pr in prs:
        pr_text = f"{pr.get('title') or ''}\n{pr.get('body') or ''}"
        mentioned = refs(pr_text) | set(pr.get("mentioned_issue_numbers", []))
        for number in mentioned & issue_numbers:
            pr_mentions_issues[pr["number"]].add(number)
        closers = re.findall(
            r"(?i)\b(?:close[sd]?|fix(?:e[sd])?|resolve[sd]?)\s+(?:(?:opengeos|teaphile)/RustGIS)?\s*#(\d+)\b",
            pr.get("body") or "",
        )
        closed_numbers = {int(value) for value in closers} | set(pr.get("closing_issue_numbers_in_body", []))
        pr_closes_issues[pr["number"]].update(closed_numbers & issue_numbers)

    for issue in issues:
        number = issue["issue_number"]
        body = issue.get("description") or ""
        comments = comment_by.get(number, [])
        text = f"{body}\n" + "\n".join(comment.get("body", "") for comment in comments)
        for candidate in refs(text):
            if candidate in issue_numbers and candidate != number:
                issue_mentions_issues[number].add(candidate)
            if candidate in pr_numbers:
                issue_mentions_prs[number].add(candidate)
    for pr_number, mentioned in pr_mentions_issues.items():
        for issue_number in mentioned:
            issue_mentions_prs[issue_number].add(pr_number)
    closing_prs_by_issue: dict[int, list[int]] = defaultdict(list)
    for pr_number, closed_numbers in pr_closes_issues.items():
        for issue_number in closed_numbers:
            closing_prs_by_issue[issue_number].append(pr_number)

    code_map: list[dict] = []
    dependency_rows: list[dict] = []
    for issue in issues:
        number = issue["issue_number"]
        comments = comment_by.get(number, [])
        live_issue = live_issue_by.get(number)
        status_comments = live_issue.get("comments", []) if live_issue and "comments" in live_issue else comments
        comment_text = "\n".join(comment.get("body", "") for comment in comments)
        full_text = f"{issue.get('description') or ''}\n{comment_text}"
        explicit_paths = extract_paths(full_text, tracked)
        related_issues = sorted(issue_mentions_issues.get(number, set()))
        saved_pr_candidates = issue.get("candidate_prs", issue.get("linked_prs", []))
        candidate_prs = sorted(set(saved_pr_candidates) | issue_mentions_prs.get(number, set()))
        category, priority, severity, subsystem, basis = classify(issue)
        proposed = section(issue.get("description") or "", ("proposed solution", "proposal", "fix direction", "fix", "suggested fix", "proposed fix"))
        root = section(issue.get("description") or "", ("root cause", "where it comes from", "what was wrong", "why it happens"))
        test_text = section(issue.get("description") or "", ("test", "tests", "testing", "reproduction", "steps to reproduce"))
        dependencies: set[int] = set()
        for match in re.finditer(
            r"(?is)\b(?:depends on|blocked by|requires|prerequisite(?:s)?(?: is| are)?|must follow)\b.{0,240}",
            full_text,
        ):
            dependencies.update(refs(match.group(0)) & issue_numbers)

        assigned = [name for name in issue.get("assignees", []) if name]
        claimant = claim_in_comments(status_comments)
        open_pr_candidates = [n for n in candidate_prs if pr_status_by.get(n, {}).get("state") == "open"]
        if category == "tracking" and issue.get("state") == "open":
            status = "Not actionable"
            status_note = "Tracking umbrella; review and disposition concrete child issues separately."
        elif issue.get("state") == "open" and (assigned or claimant):
            status = "Needs upstream coordination"
            owner = ", ".join(assigned) if assigned else claimant
            status_note = f"Live/snapshot issue metadata shows a current assignee or explicit contributor claim ({owner}); coordinate before duplicating work."
        elif issue.get("state") == "open" and open_pr_candidates:
            status = "Open PR candidate — relation unverified"
            status_note = "An open PR is mentioned or associated in the saved inventory; verify source diff, timeline and closing semantics before treating it as related."
        else:
            status = "Not investigated"
            status_note = "Inventory-level triage only; code trace, reproduction and historical resolution review remain pending."

        assessment = issue.setdefault("assessment", {})
        assessment.update({
            "issue_number": number,
            "category": category,
            "classification_basis": basis,
            "severity": severity,
            "priority": priority,
            "priority_basis": "Heuristic candidate from labels/title; not a maintainer-set priority or independently validated impact.",
            "subsystem": subsystem,
            "affected_files": explicit_paths,
            "reported_paths_only": explicit_paths,
            "reproduction_status": "Not attempted",
            "root_cause": ("Reported, not independently verified: " + root[:1100]) if root else "Not established; the issue report is evidence of a symptom, not a verified code-level cause.",
            "reported_root_cause_section": root,
            "proposed_fix": ("Issue proposal, not independently validated: " + proposed[:1600]) if proposed else "No explicit proposal extracted; identify the smallest correct design after tracing the source.",
            "dependency_issue_numbers": sorted(dependencies - {number}),
            "related_issue_numbers": related_issues,
            "candidate_prs": candidate_prs,
            "candidate_pr_evidence": "Issue/PR number references and saved GitHub cross-reference candidates; relation is not semantically verified.",
            "test_requirements": test_text[:1200] if test_text else "Add a focused regression test for the reported behavior, including a clean/no-loss case and relevant platform/output paths.",
            "resolution_status": status,
            "status_note": status_note,
        })
        issue["body_referenced_issues"] = related_issues
        issue["candidate_prs"] = candidate_prs
        issue.pop("linked_prs", None)
        issue["closing_prs"] = sorted(closing_prs_by_issue.get(number, []))
        issue["merged_closing_prs"] = sorted(
            pr for pr in closing_prs_by_issue.get(number, []) if pr_status_by.get(pr, {}).get("merged_at")
        )
        issue["assessment"] = assessment

        manual = MANUAL.get(number)
        code_paths = manual.get("verified_code_paths", []) if manual else []
        code_map.append({
            "issue_number": number,
            "paths_named_in_issue_or_comments": explicit_paths,
            "source_traced_paths": code_paths,
            "mapping_status": "source-traced in this audit" if code_paths else "report path mentions only; code trace pending" if explicit_paths else "no tracked path named; code trace pending",
            "evidence": manual.get("root_cause") if manual else None,
        })
        dependency_rows.append({
            "issue_number": number,
            "related_issue_candidates": related_issues,
            "explicit_dependency_candidates": sorted(dependencies - {number}),
            "evidence": "Markdown number references and dependency phrases in the issue body/comments; semantic dependencies require review.",
        })

    for number, details in MANUAL.items():
        issue = issue_by.get(number)
        if not issue:
            continue
        assessment = issue["assessment"]
        assessment.update({key: value for key, value in details.items() if key != "verified_code_paths"})
        if number == 4734:
            assessment.update({
                "category": "bug",
                "classification_basis": "manual source review of the reported loss-reporting defect",
                "severity": "high",
                "priority": "P1",
                "subsystem": "raster/georeferencing",
                "affected_files": details["verified_code_paths"],
                "reported_paths_only": extract_paths(
                    f"{issue.get('description') or ''}\n" + "\n".join(c.get("body", "") for c in comment_by.get(number, [])), tracked
                ),
                "priority_basis": "Manually assessed high-impact reporting defect; no maintainer priority label.",
                "dependency_issue_numbers": [],
                "related_issue_numbers": [],
                "candidate_prs": sorted(set(issue.get("candidate_prs", [])) | {4732}),
            })
        elif number in (4193, 4195, 4645, 4678):
            assessment["reproduction_status"] = details.get("reproduction_status", assessment.get("reproduction_status"))
            assessment["root_cause"] = details.get("root_cause", assessment.get("root_cause"))
            assessment["affected_files"] = details.get("verified_code_paths", assessment.get("affected_files", []))
            assessment["subsystem"] = "analysis/geolibre"
        if details.get("verified_code_paths"):
            for row in code_map:
                if row["issue_number"] == number:
                    row["source_traced_paths"] = details["verified_code_paths"]
                    row["mapping_status"] = "source-traced in this audit"
                    row["evidence"] = assessment.get("root_cause")
                    break

    # Preserve the current API recheck independently of the older all-pages snapshot.
    for number, live in live_issue_by.items():
        issue = issue_by.get(number)
        if not issue or not live:
            continue
        claim_comments = [
            {"author": comment.get("author"), "created_at": comment.get("created_at")}
            for comment in live.get("comments", [])
            if re.search(r"\b(?:i['’]?m taking|i['’]?ll take|i am taking|i am working on|working on this|i['’]?ll work on|i['’]?d like to work on|taking this one)\b", comment.get("body", ""), re.I)
        ]
        issue["assessment"]["upstream_live_check"] = {
            "snapshot_file": "engineering/audit/issues/_current-upstream-checks.json",
            "checked_at_utc": live_checks.get("checked_at_utc"),
            "state": live.get("state"),
            "updated_at": live.get("updated_at"),
            "assignees": live.get("assignees", []),
            "comment_count_api": live.get("comment_count_api"),
            "comments_retrieved_live": len(live.get("comments", [])),
            "timeline_event_count": len(live.get("timeline_events", [])),
            "claim_comments": claim_comments,
        }
    if 4734 in issue_by:
        issue_by[4734]["assessment"]["overlap_candidate_prs_live"] = [
            live_pr_by[number]
            for number in issue_by[4734]["assessment"].get("overlap_candidate_prs", [])
            if number in live_pr_by
        ]

    metadata = all_data.setdefault("metadata", {})
    mismatches = [
        {"issue_number": issue["issue_number"], "api_count": issue.get("comment_count_api"), "retrieved": issue.get("comment_count_retrieved")}
        for issue in issues
        if issue.get("comment_count_api", 0) != issue.get("comment_count_retrieved", 0)
    ]
    metadata.update({
        "assessment_method": "Conservative labels/title/template triage across the full snapshot. Priority/category/path references are candidates; manual source/history dispositions are called out issue-by-issue. A closed state or PR mention never alone means fixed.",
        "classification_reviewed_at_utc": datetime.now(timezone.utc).isoformat(),
        "issues_with_api_comment_count_mismatch": mismatches,
        "issue_comments_retrieved": sum(len(row.get("comments", [])) for row in comments_data["issues"]),
        "pull_requests_with_merged_at": sum(bool(pr.get("merged_at")) for pr in pr_status),
        "issues_with_PR_body_closing_reference": sum(bool(issue.get("closing_prs")) for issue in issues),
        "issues_with_merged_PR_body_closing_reference": sum(bool(issue.get("merged_closing_prs")) for issue in issues),
        "PR_body_closing_references_are_not_fix_verification": True,
        "focused_live_check_path": "engineering/audit/issues/_current-upstream-checks.json",
        "focused_live_check_at_utc": live_checks.get("checked_at_utc"),
        "focused_live_issue_numbers": sorted(live_issue_by),
        "focused_live_pull_request_numbers": sorted(live_pr_by),
    })
    open_data = {"metadata": metadata, "issues": [issue for issue in issues if issue["state"] == "open"]}
    closed_data = {"metadata": metadata, "issues": [issue for issue in issues if issue["state"] == "closed"]}
    save("all-issues.json", all_data)
    save("open-issues.json", open_data)
    save("closed-issues.json", closed_data)
    save("issue-to-code-map.json", {"metadata": metadata, "issues": code_map})
    save("issue-dependencies.json", {"metadata": metadata, "issues": dependency_rows})

    pr_history = []
    for pr in prs:
        status = pr_status_by.get(pr["number"], {})
        pr_history.append({
            "pr_number": pr["number"],
            "title": status.get("title", pr.get("title")),
            "state": status.get("state", pr.get("state")),
            "created_at": pr.get("created_at", status.get("created_at")),
            "updated_at": status.get("updated_at", pr.get("updated_at")),
            "closed_at": status.get("closed_at", pr.get("closed_at")),
            "merged_at": status.get("merged_at"),
            "merge_commit_sha": status.get("merge_commit_sha"),
            "changed_files_count": status.get("changed_files_count"),
            "changed_files": status.get("changed_files"),
            "status_source": "focused live API recheck" if pr["number"] in live_pr_by else "bulk inventory/status snapshot",
            "author": pr.get("author") or (pr.get("user") or {}).get("login"),
            "url": pr.get("html_url") or pr.get("url"),
            "head_sha": status.get("head_sha"),
            "base_sha": status.get("base_sha"),
            "mentioned_issue_numbers": sorted(pr_mentions_issues.get(pr["number"], set())),
            "closing_issue_numbers_in_body": sorted(pr_closes_issues.get(pr["number"], set())),
            "association_note": "Mentions/closing syntax are candidates. Verify GitHub timeline, source diff and tests before marking a resolution.",
        })
    issue_pr_links = [{
        "issue_number": issue["issue_number"],
        "candidate_prs": issue.get("candidate_prs", []),
        "closing_prs": issue.get("closing_prs", []),
        "merged_closing_prs": issue.get("merged_closing_prs", []),
    } for issue in issues]
    save("issue-pr-history.json", {
        "metadata": {**metadata, "pull_request_records_included": len(pr_history)},
        "pull_requests": sorted(pr_history, key=lambda row: row["pr_number"], reverse=True),
        "issue_candidates": issue_pr_links,
    })

    print(json.dumps({
        "issues": len(issues),
        "open": sum(issue["state"] == "open" for issue in issues),
        "closed": sum(issue["state"] == "closed" for issue in issues),
        "open_statuses": dict(sorted(Counter(issue["assessment"]["resolution_status"] for issue in issues if issue["state"] == "open").items())),
        "open_categories_priorities": {f"{key[0]}|{key[1]}": count for key, count in sorted(Counter((issue["assessment"]["category"], issue["assessment"]["priority"]) for issue in issues if issue["state"] == "open").items())},
        "issues_with_report_path_mentions": sum(bool(row["paths_named_in_issue_or_comments"]) for row in code_map),
        "issues_with_source_traces": sum(bool(row["source_traced_paths"]) for row in code_map),
        "issues_with_candidate_prs": sum(bool(issue.get("candidate_prs")) for issue in issues),
        "pull_request_records": len(pr_history),
        "open_high_priority_candidates": [
            {"number": issue["issue_number"], "priority": issue["assessment"]["priority"], "title": issue["title"]}
            for issue in issues if issue["state"] == "open" and issue["assessment"]["priority"] in {"P0", "P1"}
        ],
        "now": datetime.now(timezone.utc).isoformat(),
    }, ensure_ascii=False, indent=2))


if __name__ == "__main__":
    main()
