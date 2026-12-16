#!/usr/bin/env python3
"""Fetch the complete GitHub Issues inventory and its comments/linkage via gh.

Requires GitHub CLI authentication. Data is read-only; this script never mutates GitHub.
"""
from __future__ import annotations

import json
import re
import subprocess
import sys
from collections import Counter, defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
OUT = ROOT / "engineering" / "audit" / "issues"
REPO = sys.argv[1] if len(sys.argv) > 1 else "opengeos/RustGIS"


def gh_json(*args: str) -> dict | list:
    proc = subprocess.run(["gh", "api", *args], text=True, capture_output=True)
    if proc.returncode:
        raise RuntimeError(f"gh api {' '.join(args[:2])} failed: {proc.stderr.strip()}")
    return json.loads(proc.stdout)


def decode_json_pages(text: str) -> list[dict]:
    decoder = json.JSONDecoder()
    pages: list[list[dict]] = []
    pos = 0
    while pos < len(text):
        while pos < len(text) and text[pos].isspace():
            pos += 1
        if pos == len(text):
            break
        page, pos = decoder.raw_decode(text, pos)
        if not isinstance(page, list):
            raise ValueError("gh --paginate did not return an array page")
        pages.append(page)
    return [row for page in pages for row in page]


def fetch_pr_status(repo: str) -> list[dict]:
    """Fetch merged/closed PR metadata separately from the issues endpoint."""
    proc = subprocess.run(
        ["gh", "api", "--paginate", f"repos/{repo}/pulls?state=all&per_page=100"],
        text=True,
        capture_output=True,
    )
    if proc.returncode:
        raise RuntimeError(f"Pull request status fetch failed: {proc.stderr.strip()}")
    records = decode_json_pages(proc.stdout)
    status = []
    for pr in records:
        status.append({
            "number": pr["number"],
            "title": pr.get("title"),
            "state": pr.get("state"),
            "created_at": pr.get("created_at"),
            "updated_at": pr.get("updated_at"),
            "closed_at": pr.get("closed_at"),
            "merged_at": pr.get("merged_at"),
            "merge_commit_sha": pr.get("merge_commit_sha"),
            "author": (pr.get("user") or {}).get("login"),
            "url": pr.get("html_url"),
            "head_sha": (pr.get("head") or {}).get("sha"),
            "base_sha": (pr.get("base") or {}).get("sha"),
        })
    return sorted(status, key=lambda pr: pr["number"], reverse=True)


def graphql_issue_data(issues: list[dict]) -> dict[int, dict]:
    data: dict[int, dict] = {}
    # Stay comfortably under GitHub's GraphQL node and query complexity limits.
    for start in range(0, len(issues), 30):
        batch = issues[start : start + 30]
        node_ids = json.dumps([x["node_id"] for x in batch])
        query = f'''query {{
          nodes(ids: {node_ids}) {{
            ... on Issue {{
              number
              comments(first: 100) {{
                totalCount pageInfo {{ hasNextPage endCursor }}
                nodes {{ databaseId body createdAt updatedAt url author {{ login }} authorAssociation }}
              }}
              timelineItems(first: 100, itemTypes: [CROSS_REFERENCED_EVENT, REFERENCED_EVENT]) {{
                totalCount pageInfo {{ hasNextPage endCursor }}
                nodes {{
                  __typename
                  ... on CrossReferencedEvent {{
                    actor {{ login }} createdAt willCloseTarget
                    source {{
                      __typename
                      ... on Issue {{ number title state url }}
                      ... on PullRequest {{ number title state url merged mergedAt }}
                    }}
                  }}
                  ... on ReferencedEvent {{ commit {{ oid messageHeadline url committedDate }} }}
                }}
              }}
            }}
          }}
        }}'''
        result = gh_json("graphql", "-f", f"query={query}")
        if result.get("errors"):
            raise RuntimeError(f"GraphQL errors in batch {start // 30 + 1}: {result['errors']}")
        nodes = result.get("data", {}).get("nodes") or []
        for node in nodes:
            if node:
                data[node["number"]] = node
        print(f"GraphQL metadata: {min(start + 30, len(issues))}/{len(issues)} issues", file=sys.stderr)
    return data


def extract_refs(text: str) -> set[int]:
    return {int(x) for x in re.findall(r"(?<![A-Za-z0-9_])#(\d+)\b", text or "")}


def parse_paths(text: str, tracked: set[str]) -> list[str]:
    candidates = set(re.findall(r"(?:crates|apps|docs|tests|\.github)/[A-Za-z0-9_./@+-]+", text or ""))
    return sorted(p.rstrip(".,:;`)]}") for p in candidates if p.rstrip(".,:;`)]}") in tracked)


def categorize(issue: dict) -> tuple[str, str, str, str]:
    labels = {x["name"].lower() for x in issue.get("labels", [])}
    text = f"{issue.get('title', '')}\n{issue.get('body') or ''}".lower()
    if "security" in labels or re.search(r"\b(security|vulnerability|credential leak|path traversal|zip bomb|sql injection)\b", text):
        category, priority, severity = "security", "P0", "critical"
    elif any(x in labels for x in ("bug", "regression")) or re.search(r"\b(bug|regression|crash|panic|corrupt|incorrect|wrong result|data loss|deadlock)\b", text):
        category = "regression" if "regression" in labels or "regression" in text else "bug"
        if re.search(r"\b(data loss|corrupt|corruption|overwrite|credential leak|sql injection)\b", text):
            priority, severity = "P0", "critical"
        elif re.search(r"\b(crash|panic|deadlock|wrong result|incorrect|coordinate|crs|projection|import|export)\b", text):
            priority, severity = "P1", "high"
        else:
            priority, severity = "P1", "high"
    elif "documentation" in labels or re.search(r"\b(documentation|docs|guide|typo)\b", issue.get("title", "").lower()):
        category, priority, severity = "documentation", "P3", "low"
    elif "performance" in labels or re.search(r"\b(performance|slow|faster|memory|latency|startup time)\b", text):
        category, priority, severity = "performance", "P2", "medium"
    else:
        category, priority, severity = "enhancement", "P2", "medium"
    if any(term in text for term in ("security", "vulnerability", "path traversal", "credential", "archive", "plugin sandbox", "untrusted")):
        subsystem = "security/data-ingestion"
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
    return category, priority, severity, subsystem


def main() -> None:
    OUT.mkdir(parents=True, exist_ok=True)
    proc = subprocess.run(
        ["gh", "api", "--paginate", f"repos/{REPO}/issues?state=all&per_page=100"],
        text=True,
        capture_output=True,
    )
    if proc.returncode:
        raise RuntimeError(proc.stderr.strip())
    records = decode_json_pages(proc.stdout)
    unique: dict[int, dict] = {}
    for record in records:
        unique[record["number"]] = record
    records = sorted(unique.values(), key=lambda x: x["number"], reverse=True)
    issues = [x for x in records if "pull_request" not in x]
    prs = [x for x in records if "pull_request" in x]
    pr_status = fetch_pr_status(REPO)
    pr_status_by = {pr["number"]: pr for pr in pr_status}
    details = graphql_issue_data(issues)
    tracked = set(
        subprocess.run(["git", "ls-files"], cwd=ROOT, text=True, capture_output=True, check=True).stdout.splitlines()
    )

    pr_refs: dict[int, set[int]] = defaultdict(set)
    for pr in prs:
        for ref in extract_refs(f"{pr.get('title', '')}\n{pr.get('body') or ''}"):
            if ref in {i["number"] for i in issues}:
                pr_refs[ref].add(pr["number"])

    normalized: list[dict] = []
    all_comments: list[dict] = []
    dependencies: list[dict] = []
    issue_links: list[dict] = []
    pr_history: list[dict] = []
    issue_numbers = {i["number"] for i in issues}
    for raw in issues:
        extra = details.get(raw["number"], {})
        gql_comments = extra.get("comments", {}).get("nodes", [])
        gql_timeline = extra.get("timelineItems", {}).get("nodes", [])
        comments = [
            {
                "id": c.get("databaseId"),
                "author": (c.get("author") or {}).get("login"),
                "created_at": c.get("createdAt"),
                "updated_at": c.get("updatedAt"),
                "url": c.get("url"),
                "author_association": c.get("authorAssociation"),
                "body": c.get("body") or "",
            }
            for c in gql_comments
        ]
        comments.sort(key=lambda x: (x["created_at"] or "", x["id"] or 0))
        all_comments.append({"issue_number": raw["number"], "comments": comments})
        issue_text = "\n".join([raw.get("body") or ""] + [c["body"] for c in comments])
        refs = extract_refs(issue_text) & issue_numbers
        related_prs = set(pr_refs.get(raw["number"], set()))
        referenced_commits = []
        timeline_related_issues = set()
        for event in gql_timeline:
            if event.get("__typename") == "CrossReferencedEvent":
                source = event.get("source") or {}
                if source.get("__typename") == "PullRequest":
                    related_prs.add(source["number"])
                elif source.get("__typename") == "Issue" and source.get("number") != raw["number"]:
                    timeline_related_issues.add(source["number"])
            elif event.get("__typename") == "ReferencedEvent" and event.get("commit"):
                referenced_commits.append(event["commit"])
        related_issues = sorted((refs | timeline_related_issues) - {raw["number"]})
        category, priority, severity, subsystem = categorize(raw)
        paths = parse_paths(issue_text, tracked)
        assessment = {
            "issue_number": raw["number"],
            "category": category,
            "severity": severity,
            "priority": priority,
            "subsystem": subsystem,
            "affected_files": paths,
            "reproduction_status": "not_reproduced",
            "root_cause": "Not established; code-level investigation/reproduction required.",
            "proposed_fix": "Review the reported behavior and discussion; identify the smallest correct fix before implementation.",
            "dependencies": related_issues,
            "related_prs": sorted(related_prs),
            "referenced_commits": referenced_commits,
            "test_requirements": "Add a focused regression test for the reported expected/actual behavior; test edge cases and affected platforms.",
            "resolution_status": "open_not_yet_validated" if raw["state"] == "open" else "closed_historical_review_pending",
        }
        normalized.append({
            "issue_number": raw["number"],
            "title": raw.get("title"),
            "description": raw.get("body") or "",
            "state": raw.get("state"),
            "state_reason": raw.get("state_reason"),
            "labels": [x["name"] for x in raw.get("labels", [])],
            "author": (raw.get("user") or {}).get("login"),
            "created_at": raw.get("created_at"),
            "updated_at": raw.get("updated_at"),
            "closed_at": raw.get("closed_at"),
            "assignees": [x.get("login") for x in raw.get("assignees", [])],
            "milestone": ({"number": raw["milestone"]["number"], "title": raw["milestone"]["title"], "state": raw["milestone"]["state"], "due_on": raw["milestone"].get("due_on")} if raw.get("milestone") else None),
            "comment_count_api": raw.get("comments", 0),
            "comment_count_retrieved": len(comments),
            "url": raw.get("html_url"),
            "body_referenced_issues": sorted(refs - {raw["number"]}),
            "timeline_related_issues": sorted(timeline_related_issues),
            "linked_prs": sorted(related_prs),
            "referenced_commits": referenced_commits,
            "assessment": assessment,
        })
        dependencies.append({
            "issue_number": raw["number"],
            "related_issue_numbers": related_issues,
            "evidence": "Issue title/body/comments and GitHub cross-reference timeline; semantic dependency needs maintainer review.",
        })
        issue_links.append({
            "issue_number": raw["number"],
            "affected_files": paths,
            "paths_explicitly_named": paths,
            "mapping_status": "candidate_paths_from_issue_text" if paths else "no_path_named_code_trace_pending",
        })

    issue_by_number = {x["issue_number"]: x for x in normalized}
    for pr in prs:
        text = f"{pr.get('title', '')}\n{pr.get('body') or ''}"
        linked_issues = sorted(extract_refs(text) & issue_numbers)
        for issue_number in linked_issues:
            if pr["number"] not in issue_by_number[issue_number]["linked_prs"]:
                issue_by_number[issue_number]["linked_prs"].append(pr["number"])
                issue_by_number[issue_number]["linked_prs"].sort()
                issue_by_number[issue_number]["assessment"]["related_prs"] = issue_by_number[issue_number]["linked_prs"]
        status = pr_status_by.get(pr["number"], {})
        pr_history.append({
            "pr_number": pr["number"],
            "title": status.get("title", pr.get("title")),
            "state": status.get("state", pr.get("state")),
            "created_at": status.get("created_at", pr.get("created_at")),
            "updated_at": status.get("updated_at", pr.get("updated_at")),
            "closed_at": status.get("closed_at", pr.get("closed_at")),
            "merged_at": status.get("merged_at"),
            "merge_commit_sha": status.get("merge_commit_sha"),
            "author": status.get("author") or (pr.get("user") or {}).get("login"),
            "url": status.get("url") or pr.get("html_url"),
            "head_sha": status.get("head_sha"),
            "base_sha": status.get("base_sha"),
            "mentioned_issue_numbers": linked_issues,
            "body": pr.get("body") or "",
            "pull_request_url": (pr.get("pull_request") or {}).get("url"),
        })

    metadata = {
        "source_repository": REPO,
        "retrieved_at_utc": __import__("datetime").datetime.now(__import__("datetime").timezone.utc).isoformat(),
        "pagination_method": "gh api --paginate; all returned pages parsed and de-duplicated by issue/PR number",
        "total_api_records_including_pull_requests": len(records),
        "unique_issue_numbers": len(issues),
        "unique_pull_request_records_separated": len(prs),
        "pull_request_status_records": len(pr_status),
        "pull_requests_with_merged_at": sum(bool(pr.get("merged_at")) for pr in pr_status),
        "open_issues": sum(x["state"] == "open" for x in issues),
        "closed_issues": sum(x["state"] == "closed" for x in issues),
        "issues_with_comments": sum(bool(x["comments"]) for x in all_comments),
        "comment_records_retrieved": sum(len(x["comments"]) for x in all_comments),
        "issues_with_comments_mismatched": [
            {"issue_number": x["issue_number"], "api_count": x["comment_count_api"], "retrieved": x["comment_count_retrieved"]}
            for x in normalized if x["comment_count_api"] != x["comment_count_retrieved"]
        ],
        "note": "Issue assessments are triage records, not claims of reproduction or verified root cause. PR issue mentions are candidates; GitHub cross-reference timeline links are retained separately.",
    }
    outputs = {
        "all-issues.json": {"metadata": metadata, "issues": normalized},
        "open-issues.json": {"metadata": metadata, "issues": [x for x in normalized if x["state"] == "open"]},
        "closed-issues.json": {"metadata": metadata, "issues": [x for x in normalized if x["state"] == "closed"]},
        "issue-comments.json": {"metadata": metadata, "issues": all_comments},
        "issue-to-code-map.json": {"metadata": metadata, "issues": issue_links},
        "issue-dependencies.json": {"metadata": metadata, "issues": dependencies},
        "issue-pr-history.json": {"metadata": metadata, "pull_requests": pr_history, "issue_links": [{"issue_number": x["issue_number"], "linked_prs": x["linked_prs"], "referenced_commits": x["referenced_commits"]} for x in normalized]},
    }
    for name, value in outputs.items():
        (OUT / name).write_text(json.dumps(value, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    (OUT / "_pr-status.json").write_text(json.dumps(pr_status, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps(metadata, indent=2))


if __name__ == "__main__":
    main()
