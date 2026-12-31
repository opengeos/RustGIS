# Contributing

Contributions are welcome. See [AGENTS.md](https://github.com/opengeos/RustGIS/blob/main/AGENTS.md)
for the conventions.

1. Fork the repository and create a branch.
2. Make your change with tests. [I want to add](#i-want-to-add) says where new code goes. See each
   new or changed test fail: for a fix, run it without the fix and quote the failure in the pull
   request's Testing section;
   for a new check, name a change that breaks what it checks and say the test then fails.
3. Run `cargo xtask ci` and `pre-commit run --all-files`.
4. Open a pull request. Rust CI runs on Linux by default. A maintainer can label it `ci:windows`,
   `ci:macos` or `ci:full` to test those platforms before merging (`ci:windows` tests Windows x64
   and ARM64); pushes to `main` test them all. `ci:full` also builds the release apps. The nightly
   workflow tests and release-builds them all when there are new commits, and opens an issue on
   failure.
5. The docs workflow builds a site preview when a pull request changes the docs, and the web app
   in it too when a maintainer adds the `preview` label. A fork's preview needs a maintainer to
   add `preview` or re-run the workflow, for each new commit. Previews share one origin, so the
   preview app keeps its settings, including AI provider keys, only until the page closes.

Pull requests merge through a merge queue: the queue tests each one merged with `main` and the
pull requests ahead of it, and squash-merges it only if that passes, so two changes that pass apart
but break together never reach `main`. The queue runs CI's Linux jobs; the Python package, Docker
images and the phone apps are tested by the push to `main` after the merge. A maintainer's `automerge` label approves a pull request and
adds it to the queue after its required checks pass. Pushing again removes the label and disables auto-merge; removing the label also
disables it.

A maintainer's `claude-autofix` label has Claude bring a pull request up to date: it merges the base
branch and resolves any conflicts, then fixes the open review comments it agrees with, replies to
each and resolves the ones it fixed or found already fixed, and pushes the commits to the branch (a
fork's too, when edits by maintainers are allowed). The label comes off when it's done; add it again
for another round.

Not every review comment has to be settled before a pull request merges. A quality point (style,
naming, wording, a refactor, an extra test for code that works) can be left for the **release
quality pass**: before each release, maintainers gather these from the merged pull requests and fix
them together. Reply on the comment that it's left for the release quality pass (agents end the
reply with `<!-- quality-sweep -->`), so it can be found. Bugs, crashes, silent data loss and
breaks of the rules in AGENTS.md are fixed in the pull request, even when the problem predates it,
the input that triggers it is rare, the fix needs a wider change or earlier code does the same. A
defect too large for the pull request gets an issue, filed and linked from the reply, instead of
the marker.

The Claude review ends each inline comment with its category (`Category: bug`, security,
performance, quality or agents-md). CI's **Preflight** job (`No defect left for the release quality pass`), which runs on each push and again in the
merge queue, fails when a reply leaves a bug, security or AGENTS.md finding for the release quality
pass. A maintainer can override it for one finding by ending a reply in its thread with
`<!-- deferral-approved -->` and running the check again. The override isn't a reason: it records
that a maintainer accepts the finding for the release quality pass, or judges it misclassified. A maintainer here is the repository's owner, a member of its organization or a
collaborator, and the pull request's author may be that maintainer. Comments from
other reviewers carry no category, so the check lets them through: those reviewers answer the
reply themselves.

The limits in `xtask/row-uses.txt` and `xtask/memory-limits.txt` only go down. CI's **Preflight**
job (`No limit raised`), which runs on each push and again in the merge queue, fails when a pull request raises
or removes one against the base commit; a new memory scenario is fine. A maintainer
approves a deliberate raise (or a removed scenario) by commenting on the pull request, or reviewing
it, with the line the failure prints for it on a line of its own, such as
`<!-- ratchet-raise-approved: xtask/row-uses.txt count=790 -->` (a maintainer as for the deferral
override above), and the check is run again. The line names the limit and its value, so a later
push that raises it further needs a new approval.

Changes to saved or generated output must classify each new owning field: address, executable
parameters, generated text or user data. Use the shared durable-output transaction and keep
credential removal separate from execution and approval identity. Review every writer that
consumes the owner, including packages and peer exchange. Reuse a focused regression that checks
the written output, restoration of live fields on failure, counted notices and clean-input
silence. Opaque data needs an explicit preservation policy; recursive removal by key name can
destroy user data.

## I want to add

The compiler and `cargo xtask ci` name many of the places a new thing must be registered. The last
column lists the ones they don't; an empty cell means we know of none.

| To add | Start in | Easy to miss: no check catches these |
| --- | --- | --- |
| A command | A `CommandSpec` in the `commands()` of a module in `crates/engine/src/cmd/`. A new module also goes in `all()` in `cmd/mod.rs`. Declare its `.effects(…)` and `.roles(…)`, then run `cargo xtask commands` | Its button or menu row, if it has one: `location` doesn't create it, `crates/ui-egui/src/ribbon.rs` does. `ADDS_DATA` in `cmd/project.rs`, if it adds layers from outside Home › Add. `docs/privacy.md`, if it sends anything over the network |
| A UI-only command (`ui.*`) | `UI_COMMANDS` in `crates/ui-egui/src/uicmds.rs`, and `run_ui` in `lib.rs` | `UiCommand::listed` to offer it in Command Search and the shortcut editor. If it is desktop only, `web: false` hides it there, and its handler and any button need their own check |
| A geoprocessing tool | A `ToolSpec` in `TOOLS` in `crates/analysis/src/tools.rs`, with the work in a module in `tools/`. If it writes features made from its input's geometry, `heights::of_tool` says what it does with their heights (Z) and measures (M) | In `crates/analysis/src/lib.rs`: `OWN_SYSTEM_TOOLS`, if it can work in its first input's projected coordinate system; `READ_AREAS_IN_THE_PLANE`, if it reads polygons as areas in the analysis plane rather than measuring them on the ground. In `crates/engine/src/model.rs`, unless it writes a file: `SCRIPT_NAMED`, if its result is a layer it can be told to name, or `SCRIPT_NO_LAYER`, if it makes none; otherwise a model using it can't be written as a script. A case in `long_commands` in `crates/engine/src/tests/cancellation.rs`, if its work grows with its input |
| A vector file format | A `Format` in `FORMATS` in `crates/data/src/formats.rs`, with its reader in `io/vector_read.rs`, its writer in `io/vector_write.rs`, or both. A reader's losses go in the table in `crates/engine/tests/integration/reading_loss_table.rs`. One the browser exports goes in the list the Export Features test in `dialogs.rs` expects | Reading: a clean and a lossy file in `never_silent_reading.rs`, beside that table, which `read_routes.rs` then reads by each route that can carry them, except GDAL and DuckDB: check those yourself. Writing: `dialog_order`, or Export Features doesn't offer it; `table_formats` in `crates/ui-egui/src/dialogs.rs`, if it can't hold a table without geometry; and `FORMATS` in `never_silent_roundtrip.rs`, in the same folder |
| A right-hand pane | A `RightPane` in `crates/ui-egui/src/lib.rs`, and a `ui.pane.*` command to open it | Its button in View › Windows. `PANES` in `layout_reach/desktop.rs`, or its layout isn't tested. If it can have its own window, `PANES` and `for_pane!` in `panewindow.rs`. If it needs no layer, document or service to open, `RIGHT` in `setup.rs`, so that a setup can open it |
| A dialog | `Dialogs::open_for` and `show` in `crates/ui-egui/src/dialogs.rs`; `ui.dialog` opens it by name | A layout test: `DIALOGS` in `layout_reach/desktop.rs` if it opens on the sample project, otherwise a surface of its own there |
| A setting saved in the project | An optional field, whose absence means today's behaviour, on `Project` in `crates/engine/src/project.rs` or the saved type that owns it. Then `cargo xtask schema`, and a fixture in `schema/fixtures/` | If an older RustGIS would lose or misread it: a name in `CAPABILITIES` in `project.rs`, required in `project_capabilities.rs` both where the field is saved and where a saved command sets it, and described in [Maintaining](maintaining.md#saved-files-and-settings) |
| A loss code | `loss_codes!` in `crates/data/src/loss.rs`, and its entry in the [guide](user-guide/loss-codes.md) | |
| An expression function | `Func`, its `Func::spec` and its evaluation in `crates/data/src/query.rs`, and the [guide](user-guide/expressions.md) | |
| An Assistant skill | `crates/assistant/skills/<name>/SKILL.md`, and `built_in` in `skills.rs` | |
| An AI provider | `PRESETS` in `crates/assistant/src/provider.rs` | The [requirements for a preset](https://github.com/opengeos/RustGIS/blob/main/CONTRIBUTING.md#adding-an-ai-provider) |
| An interface language | [Languages](i18n.md) | |

Also add anything a user can see to the [user guide](user-guide/index.md), and read the `AGENTS.md`
in the crate you are changing. Some additions need
[a maintainer's reply first](https://github.com/opengeos/RustGIS/blob/main/CONTRIBUTING.md#pick-freely-or-coordinate-first).

## Developer checks

`cargo xtask ci` runs `cargo fmt --all --check`,
`cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace -q`,
`cargo xtask layers`, `cargo xtask test-hygiene`, `cargo xtask attribution`, `cargo xtask rows`
and `cargo xtask schema --check`. The pre-commit hooks also check TOML, YAML, JSON, whitespace and large files.
CI separately builds `rustgis-web` for `wasm32-unknown-unknown` and runs
`cargo deny --locked check licenses sources` against `deny.toml`, including development
dependencies. The fuzz workflow applies the same source policy using `fuzz/deny.toml`, which
also permits NCSA for libFuzzer. Sources are limited to crates.io; an intentional git source needs an explicit
allowlist entry and a pinned revision. CI also runs `python3 .github/scripts/check-cargo-sources.py`
to reject repository Cargo configuration with `source`, `paths` or `patch` overrides, including
case variants of `.cargo/config` and `.cargo/config.toml` used on case-insensitive filesystems.
Tracked `.cargo` directories must be real directories.
Config `include` directives are also rejected so those checks cannot be bypassed by loading
another file; put intentional dependency patches in `Cargo.toml` for review.
User-level Cargo mirrors are outside this repository check.

CI runs the workspace's tests with [cargo-nextest](https://nexte.st), and `cargo test --doc` for the
doctests it doesn't run (`.config/nextest.toml`, profile `ci`). Nextest runs a test that fails
again, up to twice, and a test that passes on a retry is flaky: it is listed in the job summary,
and on a push to `main` it gets an issue titled `Flaky test: <binary> <test>`. A flaky test is a
bug to fix, not a retry to rely on; the retries are a stopgap for tests that wait on timers
(`cargo xtask test-hygiene`) and go back to zero once those are gone. `cargo xtask ci` still runs
`cargo test` locally.

A pull request's CI runs the tests of the packages it changes and those that depend on them, as
`cargo xtask changed --list` finds them. The whole workspace is tested for a push to `main`, a
`ci:` label, a manual run on every platform, a change to `Cargo.lock`, `rust-toolchain*`, `.github/`
or `.config/`, and a file outside every package that nothing includes. Lint and the wasm build
always run whole; the licence and schema checks run on pull requests and merge groups only when
their watched files change. The `Tests pass` job fails when any other job
does; it is the check to require before merging.

Workflow actions are pinned to full commit SHAs with the previous version or branch in a comment.
Dependabot's existing GitHub Actions updates keep these pins current. When changing an action,
resolve the commit in that action's own repository and keep the version comment in step.

Other workspace tasks:

| Task | Purpose |
| --- | --- |
| `cargo xtask changed [--list] [base]` | Run the `cargo xtask ci` checks on only the packages your branch changes and those that depend on them: a quicker check while you work. A file outside every package that no package includes, such as `Cargo.lock`, checks the whole workspace. `--list` prints the packages without checking them |
| `cargo xtask layers` | Check crate dependency direction (target-specific dependencies included) and keep UI dependencies out of lower layers; a new crate under `crates/` needs a layer in `LAYERS` |
| `cargo xtask test-hygiene` | Check tests for documented timer waits (`// test-wait:`), `#[ignore = "..."]` reasons and tautological assertions |
| `cargo xtask attribution` | Check that every image, font, data and test file has a row in `ATTRIBUTION.md` (its full path, a directory above it or a pattern in backticks; a bare name covers a file at the repository root) |
| `cargo xtask rows [--update]` | Check that direct `Feature` row accesses outside `rustgis-data` stay within `xtask/row-uses.txt`; `--update` writes a lower count |
| `cargo xtask memory` | Measure peak memory of representative CLI workflows against `xtask/memory-limits.txt` (Linux); `--formats` only reports what each file format takes once read, as a multiple of its size on disk |
| `cargo xtask commands` | Refresh `crates/engine/command-surface.txt` after adding, removing or renaming a registered command or parameter |
| `cargo xtask schema [--check]` | Regenerate `schema/project.schema.json` from the saved project types, or verify it is up to date (`--check`) |
| `cargo xtask notices` | Regenerate the shipped `THIRD-PARTY-LICENSES.txt` files after changing dependencies, or after adding code or data from another project to `INCLUDED` in `xtask/src/notices.rs` (with its licence text in `third-party/`); requires `cargo-about` |
| `cargo xtask notices --check` | Check the notices without writing them; stale notices warn in CI but block releases |
| `cargo xtask web-pwa <dir>` | Generate the service worker in a Trunk build output directory, such as `dist/web` |

Interface strings must be translatable: use `tl!("…")` for literals and
`i18n::fmt("… {name} …", &[("name", value)])` for messages with values. New strings can fall back
to English until the catalogs are updated; see [Languages](i18n.md).

## Ribbon guidelines

See [Ribbon guidelines](ribbon-guidelines.md).

## Documentation

The site is built with [Zensical](https://zensical.org):

```sh
pip install -r requirements_docs.txt
zensical serve        # http://localhost:8000
```

Images live in [rustgis-assets](https://github.com/opengeos/rustgis-assets) and are linked by
URL; don't commit images to this repository.

For PR screenshots, GitHub web attachments are fine. The optional
[`gh image` extension](https://github.com/drogers0/gh-image) can automate uploads and return
image links; `gh` itself has no native standalone attachment-upload command.

The screenshots are rendered by the app itself. From the repository root, run
`crates/ui-egui/examples/shots/render.sh`; it needs ImageMagick (`magick`) and network access for
tiles, plugins and the sample DEM. It runs the `ui_shot` scripts beside it and writes WebP files
to `target/shots/`; copy them to `images/` in rustgis-assets. The `assistant` shot asks a real
model, so set `RUSTGIS_ASSISTANT_PROVIDER` and the provider's key first, or it shows an empty
pane (see [AI Assistant](user-guide/assistant.md#choosing-a-model)).
