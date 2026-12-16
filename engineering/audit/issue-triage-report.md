# Issue triage and status summary

Generated from the saved upstream inventory and a separate focused API recheck. This is a triage aid, not a maintainer-assigned priority list or a statement that every candidate relationship is valid.

## Snapshot

- **Repository:** `opengeos/RustGIS`
- **Full issue/PR inventory retrieved:** `2026-12-15T20:20:40.686519+00:00`
- **Classification/reporting regenerated:** `2026-12-15T20:47:08.036209+00:00`
- **Focused current API recheck:** `2026-12-15T20:46:45.966297+00:00` (11 issues and 7 PRs only)
- **Inventory:** 1,460 issues (252 open; 1,208 closed), 3,227 PR records
- **Issue comments:** 1,487 retrieved; 0 issue comment-count mismatches

The focused recheck is not a full inventory refresh. Most issue state and all unselected relationships remain as captured in the full snapshot.

## Open issue classification candidates

Priority and severity are heuristic candidates from labels/title/template indicators; they are not maintainer-set values or independently validated impact.

| Candidate category | Priority candidate | Open issues |
|---|---:|---:|
| bug | P1 | 70 |
| enhancement | P2 | 143 |
| other | P2 | 36 |
| performance | P2 | 2 |
| tracking | P2 | 1 |

## Open triage disposition

| Disposition | Count |
|---|---:|
| Fix drafted; validation and upstream coordination pending | 1 |
| Investigated | 2 |
| Needs upstream coordination | 59 |
| Not actionable | 1 |
| Not investigated | 175 |
| Open PR candidate — relation unverified | 14 |

An open PR association by itself is counted separately as **Open PR candidate — relation unverified**. An issue with a contributor claim/assignee is flagged for coordination even when the automated PR association is weak.

## Targeted issue reviews

Snapshot state is shown first; focused live state second. The selected rows are the issues manually/source reviewed during this pass, not an exhaustive investigation of all 1,460 issues.

| Issue | Snapshot / live state | Category / priority candidate | Disposition | Live claimant comment | Review note |
|---|---|---|---|---|---|
| [#4193](https://github.com/opengeos/RustGIS/issues/4193) | closed / closed | bug / P1 | Already fixed | — | Closed by merged upstream PR #4263 (2026-12-11). Source and PR metadata show Assign Projection Vector refuses map layers/tables and directs users to Define Projection; this is a verified disposition of #4193, not a claim that other staging issues are fixed. |
| [#4195](https://github.com/opengeos/RustGIS/issues/4195) | open / open | bug / P1 | Needs upstream coordination | elpidioassinaturas | Still open in the live check. Merged PRs #4296 and #4644 provide partial mitigation (scale reporting and refusal beyond the 0.5% length-distortion bound); open issue #4645 separately proposes staging map layers in a shared projected CRS. The remaining output precision and wide shared-layer cases are not shown fixed. |
| [#4645](https://github.com/opengeos/RustGIS/issues/4645) | open / open | enhancement / P2 | Investigated | — | Still open and unassigned in the live check. Source review confirms the current working_crs logic chooses a raster CRS or derives longitude/latitude/UTM from vector extents; it does not select a shared projected CRS already held by map layers. The proposal still needs runner-output CRS verification, correct held_in treatment, unit notices, non-UTM scale checks and behavior-change tests. |
| [#4678](https://github.com/opengeos/RustGIS/issues/4678) | open / open | performance / P2 | Investigated | — | Tracking/performance umbrella, not one defect. Merged PR #4676 is an independently reviewed, measured layer-read caching change but is not an issue-linked closing PR; treat it as context only. Issue-level findings and any remaining child work require separate review. |
| [#4734](https://github.com/opengeos/RustGIS/issues/4734) | open / open | bug / P1 | Fix drafted; validation and upstream coordination pending | — | Live issue check: open, unassigned, zero comments, no issue timeline events, last updated 2026-12-15T17:48:23Z. Open PR #4732 is by the issue author, modifies the same imagery command/tests, and describes the resampled-class/overview notices, but it does not add the requested loss codes; treat it as an overlap/coordination risk, not a fix. Its body also points to open issue #4735 for path-based off-window work, so the file-output path deserves coordination too. A local patch and regression tests are drafted; no upstream comment or PR was posted. |
| [#4737](https://github.com/opengeos/RustGIS/issues/4737) | open / open | bug / P1 | Needs upstream coordination | jgregoriorincon | Open issue has a comment by a contributor saying they are taking it; no competing implementation was started. |
| [#4706](https://github.com/opengeos/RustGIS/issues/4706) | open / open | other / P2 | Needs upstream coordination | dwarburg | Open issue has a contributor comment indicating work is underway; no competing implementation was started. |
| [#4714](https://github.com/opengeos/RustGIS/issues/4714) | open / open | enhancement / P2 | Needs upstream coordination | jgregoriorincon | Open PR #4732 by the issue author implements the requested georeferencing transform/fit UI. The PR is related to #4714, not a fix for #4734. |
| [#4693](https://github.com/opengeos/RustGIS/issues/4693) | open / open | other / P2 | Needs upstream coordination | quanguet0409 | Open PR #4708 addresses the reported HTTP scheme/repeated-item behavior; verify its checks and merge disposition before duplicate work. |
| [#4688](https://github.com/opengeos/RustGIS/issues/4688) | open / open | bug / P1 | Needs upstream coordination | quanguet0409 | Open issue has a contributor comment saying they are taking it; no competing implementation was started. |

## Open issues with an open PR candidate (all unverified)

These 14 rows are generated link candidates, not manual fix assessments. The PR's saved state source is called out; only the 7 PRs in the focused check were rechecked live.

| Issue | Open PR candidate(s) | Required verification |
|---|---|---|
| [#4735](https://github.com/opengeos/RustGIS/issues/4735) — Make the warp of raster.georeference with a path off the window thread | [#4732](https://github.com/opengeos/RustGIS/pull/4732) (live recheck) — feat(ui): choose the transformation and check the fit when georeferencing | relation unverified; confirm diff, timeline and closing semantics |
| [#4729](https://github.com/opengeos/RustGIS/issues/4729) — [Feature]: The session log lists the rasters a project reads after it shows | [#4624](https://github.com/opengeos/RustGIS/pull/4624) (saved status) — Show an opened project before its plain local rasters are read (#4383) | relation unverified; confirm diff, timeline and closing semantics |
| [#4702](https://github.com/opengeos/RustGIS/issues/4702) — Nightly build failed | [#4739](https://github.com/opengeos/RustGIS/pull/4739) (saved status) — Fix the nightly: phone builds' dead code and a Windows-only test expectation | relation unverified; confirm diff, timeline and closing semantics |
| [#4677](https://github.com/opengeos/RustGIS/issues/4677) — Packages: count by kind what only an older version folder holds | [#4629](https://github.com/opengeos/RustGIS/pull/4629) (saved status) — feat: open ArcGIS packages through Add Data (#4159, part 3a) | relation unverified; confirm diff, timeline and closing semantics |
| [#4672](https://github.com/opengeos/RustGIS/issues/4672) — Packages: list and add a CityGML file named .xml | [#4629](https://github.com/opengeos/RustGIS/pull/4629) (saved status) — feat: open ArcGIS packages through Add Data (#4159, part 3a) | relation unverified; confirm diff, timeline and closing semantics |
| [#4653](https://github.com/opengeos/RustGIS/issues/4653) — [Feature]: Stream stac.download files to disk, with Cancel between chunks | [#4708](https://github.com/opengeos/RustGIS/pull/4708) (live recheck) — fix(stac): accept upper-case HTTP schemes and count repeated items once (#4693) | relation unverified; confirm diff, timeline and closing semantics |
| [#4630](https://github.com/opengeos/RustGIS/issues/4630) — [Bug]: Selecting by rectangle, polygon or radius on a layer read in place doesn't say how much of it was searched | [#4691](https://github.com/opengeos/RustGIS/pull/4691) (saved status) — Selecting an area on a layer read in place says how much it searched (#4630) | relation unverified; confirm diff, timeline and closing semantics |
| [#4626](https://github.com/opengeos/RustGIS/issues/4626) — [Bug]: Desktop save, export and folder pickers still block the UI thread on Wayland | [#4736](https://github.com/opengeos/RustGIS/pull/4736) (saved status) — fix(ui): move desktop save/export/folder pickers off the UI thread | relation unverified; confirm diff, timeline and closing semantics |
| [#4550](https://github.com/opengeos/RustGIS/issues/4550) — [Bug]: ZIP import silently swaps Shapefile attributes when decoded member names collide | [#4560](https://github.com/opengeos/RustGIS/pull/4560) (saved status) — fix(data): refuse ambiguous Shapefile members in ZIP imports | relation unverified; confirm diff, timeline and closing semantics |
| [#4543](https://github.com/opengeos/RustGIS/issues/4543) — [Feature]: Tick several STAC results, download them, and add them as one virtual mosaic | [#4733](https://github.com/opengeos/RustGIS/pull/4733) (saved status) — feat(data): add several downloaded STAC tiles as one raster mosaic layer (#4543) | relation unverified; confirm diff, timeline and closing semantics |
| [#4496](https://github.com/opengeos/RustGIS/issues/4496) — [Bug]: A map series with "margin": 0 still leaves about 12% of room around each page's feature | [#4552](https://github.com/opengeos/RustGIS/pull/4552) (saved status) — fix(layout): a map series' margin is the whole room round its page, so margin 0 fits it (#4496) | relation unverified; confirm diff, timeline and closing semantics |
| [#4383](https://github.com/opengeos/RustGIS/issues/4383) — [Feature]: Show the window at start-up without waiting for a project's local raster layers | [#4624](https://github.com/opengeos/RustGIS/pull/4624) (saved status) — Show an opened project before its plain local rasters are read (#4383) | relation unverified; confirm diff, timeline and closing semantics |
| [#4000](https://github.com/opengeos/RustGIS/issues/4000) — [Feature]: Shaded Relief: a Z factor adjusted to the map's scale, so relief doesn't flatten as the map zooms out | [#4628](https://github.com/opengeos/RustGIS/pull/4628) (saved status) — Shaded Relief: adjust the Z factor to the scale with zScaling (#4000) | relation unverified; confirm diff, timeline and closing semantics |
| [#2001](https://github.com/opengeos/RustGIS/issues/2001) — [Feature]: Open ArcGIS Pro projects: maps (.aprx) and layouts (.pagx), with layers that can be repaired | [#4629](https://github.com/opengeos/RustGIS/pull/4629) (saved status) — feat: open ArcGIS packages through Add Data (#4159, part 3a) | relation unverified; confirm diff, timeline and closing semantics |

## Focused issue recheck

| Issue | Live state | Comments | Assignees | Claim comments | Updated |
|---|---|---:|---|---|---|
| [#4193](https://github.com/opengeos/RustGIS/issues/4193) | closed | 0 | — | — | 2026-12-13T23:08:42Z |
| [#4195](https://github.com/opengeos/RustGIS/issues/4195) | open | 3 | — | elpidioassinaturas | 2026-12-13T23:07:41Z |
| [#4645](https://github.com/opengeos/RustGIS/issues/4645) | open | 0 | — | — | 2026-12-14T19:14:44Z |
| [#4678](https://github.com/opengeos/RustGIS/issues/4678) | open | 0 | — | — | 2026-12-15T01:33:21Z |
| [#4734](https://github.com/opengeos/RustGIS/issues/4734) | open | 0 | — | — | 2026-12-15T17:48:23Z |
| [#4735](https://github.com/opengeos/RustGIS/issues/4735) | open | 0 | — | — | 2026-12-15T18:21:29Z |
| [#4737](https://github.com/opengeos/RustGIS/issues/4737) | open | 1 | — | jgregoriorincon | 2026-12-15T18:26:21Z |
| [#4706](https://github.com/opengeos/RustGIS/issues/4706) | open | 1 | — | dwarburg | 2026-12-15T16:46:54Z |
| [#4714](https://github.com/opengeos/RustGIS/issues/4714) | open | 1 | — | jgregoriorincon | 2026-12-15T15:28:00Z |
| [#4693](https://github.com/opengeos/RustGIS/issues/4693) | open | 1 | — | quanguet0409 | 2026-12-15T07:37:14Z |
| [#4688](https://github.com/opengeos/RustGIS/issues/4688) | open | 1 | — | quanguet0409 | 2026-12-15T07:35:48Z |

## Focused PR recheck

| PR | Live state | Merged at | Author | Changed files |
|---|---|---|---|---|
| [#4263](https://github.com/opengeos/RustGIS/pull/4263) | closed | 2026-12-11T02:52:55Z | elpidioassinaturas | `crates/geolibre/src/lib.rs`, `crates/geolibre/src/tests.rs`, `docs/user-guide/analysis.md` |
| [#4296](https://github.com/opengeos/RustGIS/pull/4296) | closed | 2026-12-12T03:18:51Z | elpidioassinaturas | `crates/data/src/loss.rs`, `crates/geolibre/src/lib.rs`, `crates/geolibre/src/tests.rs`, `docs/user-guide/analysis.md`, `docs/user-guide/loss-codes.md` |
| [#4641](https://github.com/opengeos/RustGIS/pull/4641) | closed | 2026-12-15T10:14:44Z | jgregoriorincon | `crates/data/src/loss.rs`, `crates/engine/src/cmd/edit.rs`, `crates/engine/src/cmd/items.rs`, `crates/engine/src/cmd/labels.rs`, `crates/engine/src/cmd/repair.rs`, `crates/engine/src/cmd/service_group.rs`, `crates/engine/src/cmd/symbology_copy.rs`, `crates/engine/src/project.rs`, `crates/engine/src/project_capabilities.rs`, `crates/engine/src/project_label_losses.rs`, `crates/engine/src/tests.rs`, `crates/engine/src/tests/capabilities_inline_items.rs`, `crates/engine/src/tests/label_convert_callout.rs`, `crates/engine/src/tests/style_apply_notices.rs`, `crates/engine/src/undo_memory.rs`, `crates/map/src/lib.rs`, `crates/map/src/qgis/labels.rs`, `crates/map/src/symbology.rs`, `crates/render/src/lib.rs`, `crates/render/src/stream_tests.rs`, `crates/tiles/src/symbols.rs`, `docs/maintaining.md`, `docs/user-guide/cartography.md`, `docs/user-guide/loss-codes.md`, `schema/fixtures/label_callout_from.rgis`, `schema/project.schema.json` |
| [#4644](https://github.com/opengeos/RustGIS/pull/4644) | closed | 2026-12-14T23:31:54Z | elpidioassinaturas | `crates/geolibre/src/lib.rs`, `crates/geolibre/src/tests.rs`, `docs/user-guide/analysis.md`, `docs/user-guide/loss-codes.md` |
| [#4676](https://github.com/opengeos/RustGIS/pull/4676) | closed | 2026-12-15T20:01:38Z | Mavrick-F | `crates/data/src/memory.rs`, `crates/data/src/provenance.rs`, `crates/engine/src/cmd/gp.rs`, `crates/engine/src/cmd/kept_read.rs`, `crates/engine/src/cmd/mod.rs`, `crates/engine/src/cmd/workflows.rs`, `crates/engine/src/lib.rs`, `crates/engine/src/undo_memory.rs`, `crates/map/src/lib.rs`, `crates/map/src/source.rs` |
| [#4708](https://github.com/opengeos/RustGIS/pull/4708) | open | — | quanguet0409 | `crates/engine/command-surface.txt`, `crates/engine/src/cmd/exports.rs`, `crates/engine/src/cmd/mod.rs`, `crates/engine/src/cmd/stac.rs`, `crates/engine/src/cmd/stac_download.rs`, `crates/engine/src/tests.rs`, `crates/engine/src/tests/browser_exports.rs`, `crates/engine/src/tests/cancellation.rs`, `crates/engine/src/tests/open_guard.rs`, `crates/ui-egui/src/lib.rs`, `crates/ui-egui/src/stacui.rs`, `docs/user-guide/web-data.md` |
| [#4732](https://github.com/opengeos/RustGIS/pull/4732) | open | — | jgregoriorincon | `crates/engine/src/cmd/imagery.rs`, `crates/engine/src/tests.rs`, `crates/engine/src/tests/cancellation.rs`, `crates/ui-egui/src/analysispane.rs`, `crates/ui-egui/src/readjob.rs`, `crates/ui-egui/tests/smoke.rs` |

## Validation boundary

The local #4734 changes remain a **draft**: they have not been compiled or tested because `cargo` and `rustc` were unavailable at the last check. The issue remains open and unassigned in the live recheck; open PR #4732 is an overlap/coordination risk, not a verified fix. See [relationship review](issue-relationships.md) and [code map](issue-code-map.md).
