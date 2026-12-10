# TODO

## Critical

### Compute review (c07c616, unverified)

- [x] `check_url` (`katib-core/src/compute.rs:224`) reads the host without removing `user:pass@`; `http://localhost:80@evil.com` passes as local and the token goes out over plain HTTP. Parse with `url::Url` and check `host_str()`

- [x] The synced vault config chooses where `compute.key` is sent (`katib/src/compute.rs:54`), and opening a note sends it with no prompt. Key the token by service host, or confirm the first send to a new one

- [x] `stub.py:609` accepts a negative `Content-Length`, and `rfile.read(-1)` then reads with no limit; a non-numeric value raises outside the `try`. Reject missing, negative or non-integer values with 400/411

## High

### Compute review (c07c616, unverified)

- [x] Plain export of a note that mixes query cells with other Python/R cells always fails (`app/export.rs:101`): `auto_runs` is false, so no run starts. Fixed: every cell that runs is sent

- [ ] A failed run leaves `self.sent` set (`pane.rs:275`); cells never rerun until their code changes. Clear it on `Err`

- [ ] Overlapping runs: an older run can overwrite newer cached results on disk (`pane.rs:270`). Store only after the `this.sent == notebook` check

- [x] Obsolete, wizard removed: Insert query at byte 0 or in front matter puts the cell above `---` (`query.rs:321`). Clamp to the front matter's end; fix `inserting_adds_the_cell_and_a_setup_cell`, which asserts the broken output

- [x] Obsolete, wizard removed: `replace` and `with_import` treat the last code line of a cell left open at EOF as its closing fence (`query.rs:335`). Check for the fence; append one if missing

- [x] `occurrence` counts `{bash}`/`{julia}` cells and lookup ignores language (`katib-core/src/compute.rs:134`); a cell can show no output or another cell's output. Fixed: only cells that run are counted

- [x] Obsolete, wizard removed: A float choice shows as `2.0` but is written as `2` (`query.rs:185`); on re-edit the Select is empty and the value resets to its default. Compare parsed f64s

### Quarto and q2 (design: docs/dev/computations.md)

Rule: do not re-implement Quarto in katib. Quarto renders; q2 (<https://github.com/quarto-dev/q2>) is the candidate engine for turning markdown into live mode.

Integrated in-process (2026-12-10, merged from `q2-core`): `quarto-core` and `pampa` as git dependencies pinned to a q2 commit. Over running q2 as a process (`q2-proc`, kept as a branch): katib targets non-technical users, who should not have to install q2 or Quarto. The crates are still unpublished (`publish = false`; `pampa` and `quarto` on crates.io are unrelated projects), so bumps are by hand. Pre-merge state: branch `base`. Design and measurements: [docs/dev/q2-integration.md](docs/dev/q2-integration.md).

- [ ] Re-check q2 crate publication, to replace the git pins, for `pampa`, `quarto-pandoc-types`, `tree-sitter-qmd`, `quarto-highlight`, `quarto-lsp-core`:
  - crates.io: a crate of that name whose `repository` is `quarto-dev/q2` or `posit-dev/<crate>`

  - GitHub: a `posit-dev/<crate>` repository. Posit extracts a crate there before publishing it (as with `quarto-yaml`), so a new one is the early signal

- [x] Decide: q2 for slide structure only (narrow), or q2's parser (`pampa`) as live mode's whole markdown engine in place of pulldown-cmark (broad). Broad, merged from `q2-core`: `pampa` reads each top-level block; pulldown-cmark splits the blocks and reads any `pampa` rejects (`md/qmd.rs`)

- [x] q2 spike: build `pampa` from katib as a git dependency on stable Rust (q2 pins nightly); parse a 32 KiB note with source locations (`parse_qmd(input, include_resolved_locations)`); time it against pulldown-cmark's 0.20 ms and the 8 ms frame; check whether `quarto-core`'s `build_reveal_slides` can be used without the rest of `quarto-core`

- [ ] WebView spike: a gpui-kit `WebView` (`gpui-webview`, `wry`) beside the note, outside gpui-shell, on Linux, macOS and Windows, showing a Reveal.js preview that Quarto renders on save (local or service cascade)

- [ ] Slide breaks in live mode, from q2's slide builder; blocked on the decision and the q2 spike

- [ ] Run the compute features in the window: `make dev`, `make serve-image`; clicking an output to reach its cell, `echo: false` cells, "dev mode" in the status bar, the stub stopping on quit

## Medium

### Editor

- [ ] Highlight code with tree-sitter in place of syntect: gpui-kit's `tree-sitter` feature plus one `tree-sitter-<lang>` feature per language, in place of `syntect` in `crates/katib/Cargo.toml`. gpui-kit 0.11 has no R grammar, so register `tree-sitter-r` through gpui-component's `LanguageRegistry` or R cells lose highlighting. Grammars cost tens of MB against syntect's few. Re-time with `crates/katib-editor/examples/timing.rs`, which now times syntect's parse

### Quarto

- [x] Add query objects: Since katib also aims to be easy to use for non-technical users, there should be an an 'insert' menu which inserts query objects which are rendered when the caret is no on the same line as them. For example, and this could be a simple python call: `abc.profitloss_table(year=2026)` renders this table in the document. This is typical of quarto code blocks.

- [ ] Plain export runs Lua filters a note's front matter names, as the user (since 0.2.0): refuse `filters:` in a plain export, or render it in the container when a service is configured

- [ ] Move the render cascade choice (local quarto, else service) from `app/export.rs` into `katib-core` with a test; say in `ExportError::NoQuarto` that a vault can name a compute service

- [ ] Committed outputs: an `.ipynb` record beside each note, so GitHub and machines without the service show results

- [ ] Each output's "as of" time and a refresh control (computations.md 5.2)

- [ ] "Run cells" for plain cells on a service that allows them

- [ ] One line in computations.md section 7: a `str` parameter without choices passes any text to the package's code

- [ ] Production service: a warm kernel pool, a token per user, blocking network egress from the container

- [ ] Bundle `compute-stub/stub.py` with an installed katib; today dev mode finds it at a path compiled in from the repo

- [ ] R plots (PNG from IRkernel and the `Rscript` runner) are untested

- [ ] Quiet the dev stub's request log in `cargo test`

### Appearances

- [x] Add support for themes

- [x] Add support for fonts

- [ ] Right-to-left text (Arabic, Persian, Hebrew). Deferred: gpui wraps RTL paragraphs in visual order and maps carets and clicks wrongly in RTL runs (gpui-pre 0.3.14 and gpui 0.3.0). Revisit when upstream fixes it: [zed#31102](https://github.com/zed-industries/zed/issues/31102); [zed#57239](https://github.com/zed-industries/zed/pull/57239) is a reference design

### Agent Subsystem

- [x] Select text -> righ-click -> send as prompt to current agent / model

### Sidebar

- [x] Hoist a folder from its menu; unhoist from the toolbar button or the right-click menus

- [x] Breadcrumb trail over the note; a folder crumb hoists it, the hoisted one is grey

- [x] A refresh no longer reopens a collapsed folder holding the open note

### Editor performance

- [x] Optimize dependencies in dev builds

- [x] Re-project a note only when its text changes or the caret enters another block

## Low

### Editor performance

- [ ] Virtualize live mode (render only visible segments) if long notes jitter in release builds

- [ ] `opt-level = 1` for `katib-core` and `katib-editor` in dev builds; typing still costs 8.4 ms per key in debug

- [ ] Show `LiveEditor::stats` frame times in the status bar behind an environment variable

### Testing

- [ ] A GPUI test harness, to cover tree selection and expansion (the collapsed-folder fix has no test)
