# Issue and pull-request relationship review

Issue/PR links and dependencies are intentionally labeled **candidates**. The normalizer combines issue text/comment number references, GitHub cross-reference/timeline links, and PR-body closing syntax. A candidate is not proof of semantic relevance or a fix.

## Candidate-link coverage

- 1,372 of 1,460 issues have at least one candidate PR association.
- 668 issues have at least one related-issue reference candidate (1,206 candidate edges).
- 21 issues have a possible explicit dependency phrase (22 candidate edges).
- Machine-readable outputs: [`issues/issue-pr-history.json`](issues/issue-pr-history.json) and [`issues/issue-dependencies.json`](issues/issue-dependencies.json).

These counts describe candidate discovery, not validated graph edges. The large number of PR candidates is expected from references, follow-up reports, and cross-links; use the manually reviewed cases below for stronger claims.

## Manually reviewed candidate relationships

| Issue | State | Candidate PRs (current status where rechecked) | Closing syntax in PR body | Merged closing PRs | Interpretation |
|---|---|---|---|---|---|
| [#4193](https://github.com/opengeos/RustGIS/issues/4193) | closed | [#4183](https://github.com/opengeos/RustGIS/pull/4183) (merged 2026-12-10); [#4263](https://github.com/opengeos/RustGIS/pull/4263) (merged 2026-12-11); [#4296](https://github.com/opengeos/RustGIS/pull/4296) (merged 2026-12-12); [#4644](https://github.com/opengeos/RustGIS/pull/4644) (merged 2026-12-14); [#4673](https://github.com/opengeos/RustGIS/pull/4673) (merged 2026-12-15) | #4263 | #4263 | Closed by merged upstream PR #4263 (2026-12-11). Source and PR metadata show Assign Projection Vector refuses map layers/tables and directs users to Define Projection; this is a verified disposition of #4193, not a claim that other staging issues are fixed. |
| [#4195](https://github.com/opengeos/RustGIS/issues/4195) | open | [#4183](https://github.com/opengeos/RustGIS/pull/4183) (merged 2026-12-10); [#4296](https://github.com/opengeos/RustGIS/pull/4296) (merged 2026-12-12); [#4644](https://github.com/opengeos/RustGIS/pull/4644) (merged 2026-12-14) | — | — | Still open in the live check. Merged PRs #4296 and #4644 provide partial mitigation (scale reporting and refusal beyond the 0.5% length-distortion bound); open issue #4645 separately proposes staging map layers in a shared projected CRS. The remaining output precision and wide shared-layer cases are not shown fixed. |
| [#4645](https://github.com/opengeos/RustGIS/issues/4645) | open | [#4644](https://github.com/opengeos/RustGIS/pull/4644) (merged 2026-12-14) | — | — | Still open and unassigned in the live check. Source review confirms the current working_crs logic chooses a raster CRS or derives longitude/latitude/UTM from vector extents; it does not select a shared projected CRS already held by map layers. The proposal still needs runner-output CRS verification, correct held_in treatment, unit notices, non-UTM scale checks and behavior-change tests. |
| [#4678](https://github.com/opengeos/RustGIS/issues/4678) | open | [#4435](https://github.com/opengeos/RustGIS/pull/4435) (merged 2026-12-13); [#4444](https://github.com/opengeos/RustGIS/pull/4444) (merged 2026-12-13); [#4538](https://github.com/opengeos/RustGIS/pull/4538) (merged 2026-12-14); [#4539](https://github.com/opengeos/RustGIS/pull/4539) (merged 2026-12-14); [#4554](https://github.com/opengeos/RustGIS/pull/4554) (merged 2026-12-14); [#4635](https://github.com/opengeos/RustGIS/pull/4635) (merged 2026-12-14); [#4637](https://github.com/opengeos/RustGIS/pull/4637) (merged 2026-12-14); +2 more | — | — | Tracking/performance umbrella, not one defect. Merged PR #4676 is an independently reviewed, measured layer-read caching change but is not an issue-linked closing PR; treat it as context only. Issue-level findings and any remaining child work require separate review. |
| [#4734](https://github.com/opengeos/RustGIS/issues/4734) | open | [#4732](https://github.com/opengeos/RustGIS/pull/4732) (open) | — | — | Live issue check: open, unassigned, zero comments, no issue timeline events, last updated 2026-12-15T17:48:23Z. Open PR #4732 is by the issue author, modifies the same imagery command/tests, and describes the resampled-class/overview notices, but it does not add the requested loss codes; treat it as an overlap/coordination risk, not a fix. Its body also points to open issue #4735 for path-based off-window work, so the file-output path deserves coordination too. A local patch and regression tests are drafted; no upstream comment or PR was posted. |
| [#4737](https://github.com/opengeos/RustGIS/issues/4737) | open | [#4641](https://github.com/opengeos/RustGIS/pull/4641) (merged 2026-12-15) | — | — | Open issue has a comment by a contributor saying they are taking it; no competing implementation was started. |
| [#4706](https://github.com/opengeos/RustGIS/issues/4706) | open | [#4641](https://github.com/opengeos/RustGIS/pull/4641) (merged 2026-12-15) | — | — | Open issue has a contributor comment indicating work is underway; no competing implementation was started. |
| [#4714](https://github.com/opengeos/RustGIS/issues/4714) | open | [#4732](https://github.com/opengeos/RustGIS/pull/4732) (open) | #4732 | — | Open PR #4732 by the issue author implements the requested georeferencing transform/fit UI. The PR is related to #4714, not a fix for #4734. |
| [#4693](https://github.com/opengeos/RustGIS/issues/4693) | open | [#4621](https://github.com/opengeos/RustGIS/pull/4621) (merged 2026-12-15); [#4708](https://github.com/opengeos/RustGIS/pull/4708) (open) | #4708 | — | Open PR #4708 addresses the reported HTTP scheme/repeated-item behavior; verify its checks and merge disposition before duplicate work. |
| [#4688](https://github.com/opengeos/RustGIS/issues/4688) | open | — | — | — | Open issue has a contributor comment saying they are taking it; no competing implementation was started. |

## Selected issue-reference candidates

| Issue | Related issue references | Explicit dependency phrase candidates |
|---|---|---|
| #4193 | #4164 | — |
| #4195 | #4050, #4164, #4193 | — |
| #4645 | #4195 | — |
| #4678 | #1111, #2032, #2640, #3902, #3903 | — |
| #4737 | #4558 | — |
| #4714 | #609, #3682 | — |

## Findings that need careful separation

- **#4193:** merged PR #4263 is the verified disposition: Assign Projection Vector refuses map-layer/table inputs and directs users to Define Projection. Other PR candidates are not automatically part of that fix.
- **#4195 / #4645:** merged PRs #4296 and #4644 provide partial staging/scale mitigation for #4195; #4645 is a separate open proposal to use a shared projected CRS already held by map layers. Neither relationship alone proves the remaining cases fixed.
- **#4678 / #4676:** #4678 is a tracking umbrella. Merged PR #4676 is a measured layer-read caching change, but it is not an issue-linked closing PR for #4678; treat it as context, not disposition.
- **#4734 / #4732 / #4735:** #4732 is open, by the issue author, and changes `crates/engine/src/cmd/imagery.rs` and engine tests. Current diff review shows the overview notice still uses plain `s.notify` and does not add the requested loss codes. Its body points to open issue #4735 for path-based off-window work, so the file-output path is also an overlap/coordination concern. PR #4732 is not a verified fix for #4734.
- **#4714 / #4732:** #4732 is an open PR with closing syntax for #4714; that PR has not merged, so #4714 remains open.
- **#4693 / #4708:** #4708 is an open PR whose title and file changes match the reported STAC behavior and whose body has closing syntax for #4693. It is not merged; #4693 remains open. The issue also has a contributor comment offering to take it.
- **#4737, #4706, and #4688:** contributor comments indicate work/ownership on the open issues. PR #4641 appears as a candidate for #4737/#4706, but its mention/merge is not proof that either newly reported behavior is fixed.

The `merged_closing_prs` field only means a merged PR body contains closing syntax. It is not independent test or source verification. See the triage report for the focused live state and the issue code map for source-traced evidence.
