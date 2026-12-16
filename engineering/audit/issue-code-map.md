# Issue-to-code map

Generated from the issue report/path mentions plus the limited source traces recorded in the manual assessment. **A path named in an issue is not a verified affected path.**

## Coverage

- 1,460 issue rows in the map.
- 781 issues name at least one tracked path in the issue body/comments.
- 5 issues have an explicit source trace in this audit.
- Full machine-readable map: [`issues/issue-to-code-map.json`](issues/issue-to-code-map.json).

## Source-traced issues

| Issue | Source-traced paths | Mapping status | Review evidence |
|---|---|---|---|
| [#4734](https://github.com/opengeos/RustGIS/issues/4734) — Report the "class names not kept" and "reduced resolution" warp notes with a LossCode | `crates/engine/src/cmd/imagery.rs`, `crates/data/src/loss.rs`, `crates/engine/src/tests.rs`, `docs/user-guide/loss-codes.md` | source-traced in this audit | On the inspected base, warp_to_fit and project_raster in crates/engine/src/cmd/imagery.rs called report_resampled_classes and emitted overview notices via plain Session::notify, so those notices had no LossCode. The existing class-resampling test checked text/output metadata but not structured codes. Existing LossCode::ApproximatedOverview already describes using overview values; class-name loss needs a new DroppedClassNames code. |
| [#4678](https://github.com/opengeos/RustGIS/issues/4678) — [Feature]: Tracking: a faster, lighter RustGIS | `crates/engine/src/lib.rs` | source-traced in this audit | Tracking issue; no single root cause applies to the umbrella. |
| [#4645](https://github.com/opengeos/RustGIS/issues/4645) — GeoLibre: stage map layers in their own projected system when they all share one | `crates/geolibre/src/lib.rs`, `crates/geolibre/src/tests.rs` | source-traced in this audit | The GeoLibre working-CRS selector has no branch for a shared projected CRS among map-layer inputs. |
| [#4195](https://github.com/opengeos/RustGIS/issues/4195) — [Bug]: GeoLibre tools stage data up to 40° wide in one UTM zone, so areas far from its meridian come out 3–4% too large and outputs shift a few metres | `crates/geolibre/src/lib.rs`, `crates/geolibre/src/tests.rs` | source-traced in this audit | The no-raster GeoLibre working-CRS path derives one UTM zone from unioned vector extents, which can distort measurements far from its central meridian; it does not select a shared projected CRS for map layers. |
| [#4193](https://github.com/opengeos/RustGIS/issues/4193) — [Bug]: GeoLibre's Assign Projection Vector labels the coordinates RustGIS staged (a UTM zone), not the layer's own, so its output lands in the wrong place | `crates/geolibre/src/lib.rs` | source-traced in this audit | The command could label staged UTM coordinates with the layer's own CRS. Merged PR #4263 now refuses map-layer use and points to the built-in Define Projection command. |

## Source-traced path frequency

| Path | Reviewed issue count |
|---|---:|
| `crates/data/src/loss.rs` | 1 |
| `crates/engine/src/cmd/imagery.rs` | 1 |
| `crates/engine/src/lib.rs` | 1 |
| `crates/engine/src/tests.rs` | 1 |
| `crates/geolibre/src/lib.rs` | 3 |
| `crates/geolibre/src/tests.rs` | 2 |
| `docs/user-guide/loss-codes.md` | 1 |

## Interpretation

The `Conservative labels/title/template triage across the full snapshot. Priority/category/path references are candidates; manual source/history dispositions are called out issue-by-issue. A closed state or PR mention never alone means fixed.` workflow deliberately retains reported path mentions separately from source-traced paths. The map is incomplete by design: the issue inventory has not been source-audited end-to-end. The #4734 row describes a local draft on this branch; it does not mean the upstream issue is resolved, and that Rust draft is still unvalidated.
