#!/usr/bin/env python3
"""Refresh a focused set of issue/PR records from GitHub with the authenticated gh CLI.

The full historical inventory is fetched separately by fetch_issue_inventory.py. This script only
refreshes selected coordination and overlap candidates, and writes their state without mutating
GitHub. Override --issues/--pull-requests to check a different comma-separated set.
"""
from __future__ import annotations

import argparse
import json
import subprocess
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
DEFAULT_REPO = "opengeos/RustGIS"
DEFAULT_ISSUES = [4193, 4195, 4645, 4678, 4734, 4735, 4737, 4706, 4714, 4693, 4688]
DEFAULT_PRS = [4263, 4296, 4641, 4644, 4676, 4708, 4732]


def gh_json(*args: str) -> dict | list:
    result = subprocess.run(["gh", "api", *args], text=True, capture_output=True)
    if result.returncode:
        raise RuntimeError(f"gh api {' '.join(args[:2])} failed: {result.stderr.strip()}")
    return json.loads(result.stdout)


def issue_record(repo: str, number: int) -> dict:
    issue = gh_json(f"repos/{repo}/issues/{number}")
    comments = gh_json(f"repos/{repo}/issues/{number}/comments?per_page=100")
    timeline = gh_json(f"repos/{repo}/issues/{number}/timeline?per_page=100")
    return {
        "number": number,
        "title": issue.get("title"),
        "state": issue.get("state"),
        "updated_at": issue.get("updated_at"),
        "closed_at": issue.get("closed_at"),
        "author": (issue.get("user") or {}).get("login"),
        "assignees": [user.get("login") for user in issue.get("assignees", [])],
        "labels": [label.get("name") for label in issue.get("labels", [])],
        "comment_count_api": issue.get("comments"),
        "comments": [
            {
                "created_at": comment.get("created_at"),
                "author": (comment.get("user") or {}).get("login"),
                "body": comment.get("body") or "",
            }
            for comment in comments
        ],
        "timeline_events": [
            {
                "event": event.get("event"),
                "created_at": event.get("created_at"),
                "actor": (event.get("actor") or {}).get("login"),
                "commit_id": event.get("commit_id"),
                "source_number": ((event.get("source") or {}).get("issue") or {}).get("number"),
            }
            for event in timeline
        ],
        "url": issue.get("html_url"),
    }


def pull_request_record(repo: str, number: int) -> dict:
    pr = gh_json(f"repos/{repo}/pulls/{number}")
    files = gh_json(f"repos/{repo}/pulls/{number}/files?per_page=100")
    return {
        "number": number,
        "title": pr.get("title"),
        "state": pr.get("state"),
        "created_at": pr.get("created_at"),
        "updated_at": pr.get("updated_at"),
        "closed_at": pr.get("closed_at"),
        "merged_at": pr.get("merged_at"),
        "merge_commit_sha": pr.get("merge_commit_sha"),
        "author": (pr.get("user") or {}).get("login"),
        "head_sha": (pr.get("head") or {}).get("sha"),
        "base_sha": (pr.get("base") or {}).get("sha"),
        "changed_files_count": pr.get("changed_files"),
        "changed_files": [file.get("filename") for file in files],
        "url": pr.get("html_url"),
    }


def parse_numbers(value: str) -> list[int]:
    try:
        numbers = [int(part.strip().lstrip("#")) for part in value.split(",") if part.strip()]
    except ValueError as error:
        raise argparse.ArgumentTypeError("use comma-separated issue/PR numbers") from error
    return sorted(set(numbers))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", default=DEFAULT_REPO, help="GitHub owner/repository")
    parser.add_argument("--issues", type=parse_numbers, default=DEFAULT_ISSUES, help="comma-separated issue numbers")
    parser.add_argument("--pull-requests", type=parse_numbers, default=DEFAULT_PRS, help="comma-separated PR numbers")
    parser.add_argument("--output", type=Path, default=ROOT / "engineering/audit/issues/_current-upstream-checks.json")
    args = parser.parse_args()

    result = {
        "checked_at_utc": datetime.now(timezone.utc).isoformat(),
        "repository": args.repo,
        "issues": [issue_record(args.repo, number) for number in args.issues],
        "pull_requests": [pull_request_record(args.repo, number) for number in args.pull_requests],
    }
    args.output.parent.mkdir(parents=True, exist_ok=True)
    args.output.write_text(json.dumps(result, ensure_ascii=False, indent=2) + "\n", encoding="utf-8")
    print(json.dumps({
        "checked_at_utc": result["checked_at_utc"],
        "repository": result["repository"],
        "issues": len(result["issues"]),
        "pull_requests": len(result["pull_requests"]),
        "output": str(args.output.relative_to(ROOT) if args.output.is_relative_to(ROOT) else args.output),
    }, indent=2))


if __name__ == "__main__":
    main()
