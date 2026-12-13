# q2 crates for katib

Status, 2026-12-10. Merged into `main` (`0e7b644`): live mode reads notes with `pampa`, and HTML and Reveal.js render in-process with `quarto-core` ("In-process q2", below). The crates are still unpublished, so they are git dependencies pinned to a q2 commit. `main` before the merge is branch `base`; the process variant is branch `q2-proc`.

[q2](https://github.com/quarto-dev/q2) is the Rust rewrite of Quarto: 60 crates in one workspace, MIT, 2.0 expected January 2027 ([#1495](https://github.com/quarto-dev/q2/discussions/1495)). This file lists which crates katib would use, and what blocks each. Facts come from each crate's `Cargo.toml` on `main` as of this date.

Rule kept from `TODO.md`: katib does not re-implement Quarto. HTML and Reveal.js render in-process with q2; other formats stay a `quarto` or `q2` subprocess, or the compute service.

## Publication

crates.io refuses a crate whose dependencies are not on crates.io. A crate is usable only when it and its whole dependency closure are published.

| State | Crates |
|-|-|
| Published, from separate `posit-dev/<crate>` repositories | `quarto-source-map` 0.3.1, `quarto-error-reporting` 0.4.1, `quarto-yaml` 0.5.0 |
| `publish = false` | `pampa`, `quarto-pandoc-types`, `tree-sitter-qmd`, `tree-sitter-lmd`, `quarto-config`, `quarto-ast-reconcile`, `quarto-doctemplate`, `quarto-parse-errors` |
| Not published; blocked by a `publish = false` dependency | `quarto-core`, `quarto-highlight`, `quarto-lsp-core`, `quarto-analysis`, `quarto-citeproc`, and every crate built on `pampa` |

Posit extracts a crate into its own repository before publishing it. A re-check looks in two places (the checklist is in `TODO.md`): crates.io, for the crate with `repository` set to `quarto-dev/q2` or `posit-dev/<crate>`; and GitHub, for a new `posit-dev/<crate>` repository. The names `pampa` and `quarto` on crates.io belong to unrelated projects.

## Candidates, by use

### 1. `pampa`, with `quarto-pandoc-types` and `tree-sitter-qmd`: the QMD parser

Parses `.qmd` into a Pandoc AST with source locations. With `default-features = false` it is parser-only: no Lua (`mlua`), no filters, no terminal output. Its manifest names that mode for parser-only consumers.

Uses in katib:

- Live mode's markdown engine in place of `pulldown-cmark` in `katib-core/src/md.rs` (the "broad" option in `TODO.md`).

- Slide structure for slide breaks in live mode (the "narrow" option).

- Code cells and their `#|` options, now found by `katib-core/src/compute.rs`.

- Quarto syntax `pulldown-cmark` does not read: divs (`:::`), spans with attributes, cross-references, shortcodes.

Checks before adopting:

- Parse time for a 32 KiB note against `pulldown-cmark`'s 0.20 ms and the 8 ms frame (the spike in `TODO.md`).

- It builds on stable. Its only `#![feature]` is behind `cfg(coverage_nightly)`, so the nightly pin looks tied to q2's wasm builds. This is an inference; the spike confirms it.

- Every katib-core consumer of `md::Node` moves to the Pandoc AST: links, headings, tasks, the editor's live-mode blocks. This is the largest cost on this list.

Blocked: `publish = false` on all three.

### 2. `quarto-highlight`: code highlighting

Highlights code blocks with tree-sitter. It bundles about 20 grammars, R and Julia included.

Use: the `TODO.md` item to replace `syntect` with tree-sitter. gpui-kit 0.11 has no R grammar, so cells in R lose highlighting without it.

Checks: its tree-sitter version (0.26) against gpui-kit's; binary size against `syntect`.

Blocked: depends on `quarto-pandoc-types` and `tree-sitter-qmd`.

### 3. `quarto-lsp-core` and `quarto-analysis`: diagnostics

Transport-agnostic analysis of Quarto documents, shared by q2's LSP and render pipeline.

Use: Quarto diagnostics (bad cell options, front matter errors) in `katib-lsp` and as marks in the editor. katib-lsp keeps its own vault features: links, moves, completion.

Blocked: depends on `pampa` and `quarto-core`.

### 4. `quarto-yaml`, `quarto-source-map`, `quarto-error-reporting`: published now

`quarto-yaml` is a YAML 1.2 parser that keeps a byte range for every node.

Use: front matter. `katib-core/src/front.rs` reads top-level `key: value` lines and is not a YAML parser. `quarto-yaml` would read nested Quarto options (`execute:`, `format:`) with locations for diagnostics.

Checks: whether it writes YAML. `front::set` edits a field in place, keeping other lines as written. A parser alone replaces only `front::read`. Its MSRV is unchecked.

Not blocked: it is on crates.io. katib needs it only if front matter needs nested options; today it does not.

### 5. Lower value

- `quarto-math`: TeX math to Typst and OMML. For math in live mode, if katib draws math.

- `quarto-citeproc`, `quarto-csl`: citations in live mode. Export already has them through Quarto.

## Not for katib

- `quarto-core` on `main`: the render pipeline. See "In-process q2" below.

- `quarto-hub`, `quarto-p2p`: collaborative editing over Automerge. katib syncs with git; adopting these changes the sync model.

- `quarto-sass`, `quarto-brand`, `quarto-navigation`, `quarto-doctemplate`, `quarto-transpile`: website and theme output.

- `quarto-project-*`, `quarto-publish`, `quarto-preview`, `quarto-source-fetch`: Quarto CLI commands.

- `wasm-*`, `quarto-trace*`, `quarto-test`, `quarto-output-extract`, `perf-harness`, `xtask`: q2's own builds and tests.

## Order

1. Done: `pampa` parse-only spike, and the broad decision.

2. `quarto-highlight`, which needs no AST change in katib.

3. Done: `pampa` as live mode's engine (step 8 below).

4. `quarto-lsp-core` diagnostics.

5. On publication: replace the git pins with crates.io versions, and drop the workarounds (steps 1 to 3 results).

## In-process q2

Built on branch `q2-core` from `08991cb`, merged into `main` on 2026-12-10 (`0e7b644`). The steps and results below are the branch's record. A git dependency is allowed: `publish = false` blocks only crates.io.

### Why it was a variant

Before the merge, rendering was a subprocess, for these reasons:

1. Formats other than HTML still need Pandoc ([#1495](https://github.com/quarto-dev/q2/discussions/1495)), so a subprocess path stays in any case.

2. `quarto-core` has about 60 direct dependencies, among them `pampa` with Lua, Sass, `oxc` and tokio.

3. There is no promise of crate api stability.

4. A crash or hang in a Lua filter's C code takes down the editor with its unsaved buffers.

5. It brings q2's kernel management into katib, which sends code to the compute service.

In-process rendering offers three things the subprocess does not:

- Preview latency: no process start or project discovery per render. This is for the WebView preview in `TODO.md`.

- Source locations kept through the render (`quarto-ast-reconcile`), for a click in the preview to reach the note.

- HTML and Reveal.js export with no Quarto installed and no compute service configured.

The variant measured whether these outweigh the costs. The decision is below.

### Scope

- HTML and Reveal.js render in-process. Docx, PowerPoint and PDF stay on the `quarto` or `q2` subprocess cascade (`crates/katib/src/app/export.rs`).

- Live mode kept `pulldown-cmark` until step 8, so the render was measured alone.

- Cells do not run in-process. Their outputs come from katib's cache (`.katib/cache/compute/`), as export staging does now.

### `quarto-core` api to use

From `crates/quarto-core/src/lib.rs` on q2 `main`, 2026-12-09:

- `render_qmd_to_html(content: &[u8], source_name, &mut RenderContext, &HtmlRenderConfig, runtime) -> RenderOutput`: async; native callers drive it with `pollster::block_on`. It takes the note's bytes, so a preview can render an unsaved buffer.

- `render_qmd_to_preview_ast(...)`: the serialized AST and diagnostics for a preview. It takes an optional engine registry and a `CapturePayload`, which may be how cached outputs could be passed in; unchecked.

- `render_to_file(input_path, format, &RenderToFileOptions, runtime)`: renders a file to disk, for export.

- `ProjectContext::discover`, `RenderContext::new`, `BinaryDependencies::discover`, `Format::html()`: setup, as in the crate's doc example.

### Steps

1. Branch `q2-core` from `main`. Add `quarto-core` as a git dependency pinned to a q2 commit (`rev = "..."`). Bump the pin by hand, never by tracking a branch.

2. Toolchain: try stable first. If it fails, use q2's `rust-toolchain.toml` channel (`nightly-2026-04-28` today) on the branch only.

3. Build-only measurement: clean build time, incremental build time, and binary size, each against `main`.

4. Export: render HTML and Reveal.js with `render_to_file`, the staged note as input. Keep the subprocess for every other format, and as a fallback when the in-process render errors.

5. Time a render of a typical note in-process, and with `q2 render` as a subprocess. Done; the variant goes on, and a resident `q2` process is tested on its own branch (step 5 results).

6. Preview: `render_qmd_to_html` on a background thread, never the UI thread, into the WebView from the `TODO.md` spike, re-rendered after edits settle. Built, then removed (below).

7. Source mapping from the preview to the note, if `RenderOutput` or `PreviewAstOutput` carries locations. Built, then removed with step 6.

8. Live mode reads notes with `pampa` (candidate 1).

9. Preview in the browser: the note rendered with its cached outputs, again on each save and each run of its cells.

### Results: steps 1 to 3 (2026-12-09)

q2 pinned at `febe348`; stable Rust 1.100.1; Apple M-series, 8 cores; sccache off. The probe is a scratch binary that calls `render_to_file` on one note, for numbers katib cannot give until it calls `quarto-core`.

**Toolchain.** `quarto-core` builds on stable. The nightly pin is not needed for native builds.

**Resolution needs three workarounds**, each rechecked on every q2 bump:

1. q2's `[patch.crates-io]` does not reach a consumer. katib copies the `runtimelib` and `jupyter-protocol` patches (a fork at `cscheid/runtimed`). Without them `quarto-core` fails to compile.

2. The lockfile must hold `jupyter-protocol` 2.0.0 from the fork only. Cargo otherwise also picks crates.io's 2.0.4, and two `JupyterMessage` types fail to unify.

3. `quarto-system-runtime` pins `wasm-bindgen-futures = "=0.4.58"` for q2's wasm hub client. That forces `wasm-bindgen` 0.2.108; gpui-kit 0.11 needs 0.2.120 or later, and cargo resolves wasm-only dependencies on every target. katib patches in `vendor/quarto-system-runtime` with the pin relaxed (`vendor/README.md`). Kept with gpui-kit 0.13 (`wasm-bindgen` 0.2.130 in the lockfile); whether 0.13 still needs it is unchecked.

No version in `main`'s lockfile changes; the branch adds 390 packages (853 to 1243).

**Build and size**

| | Clean release build | Binary |
|-|-|-|
| katib `main` | 3 min 31 s | 43 MB |
| katib `q2-core`, nothing called yet | 9 min 5 s | 43 MB |
| probe (`quarto-core` alone, rendering) | 6 min 39 s | 102 MB |

The probe's 102 MB is about 38 MB of code and 57 MB of constant data, mostly resources embedded with `include_dir!`. katib with in-process rendering and `pampa` (steps 4 to 9): 150 MB release on macOS, 132 MB stripped, 2026-12-09. The table's sizes are unstripped.

**Render time**, `demo/Idea Box/Eurorack Platform.md` (7.6 KB) to HTML:

| | Time |
|-|-|
| In-process, warm process | 8 ms |
| In-process, first render of a process | 105-124 ms |
| Fresh process per render (stand-in for `q2 render`) | 111 ms |
| Quarto 1.10, `quarto render` | 1.39 s |

HTML rendered with no Pandoc on `PATH`.

**Stricter syntax.** q2 refused the note: `5"` (an inch mark) is error `Q-2-11`, Unclosed Double Quote, at 2 places. CommonMark, `pulldown-cmark` and Pandoc accept it. Notes that open in katib can fail to render under q2. The timed copy escaped them (`5\"`).

**Reading.** In-process is 14x a fresh process, above the 10x bar. A fresh process at 111 ms may still serve a preview that waits for typing to pause, and a long-running `q2` process would get the 8 ms warm time without linking. Step 5 decides between them.

### Results: step 4, export (2026-12-09)

A plain HTML or Reveal.js export renders in-process (`export::render_in_process`). On an error it falls back to the `quarto` and compute-service cascade. "Run and export" and other formats never render in-process.

- **Output is a folder.** q2 has no `embed-resources`, so the export holds the HTML, its `_files/` scripts, and copies of linked files. It goes to `<id>_html/` or `<id>_revealjs/` in the export folder, and each export replaces the folder. Quarto's export is one file.

- **Vault defaults.** `.katib/quarto.yml` is merged into the staged `_quarto.yml` as project metadata. The note's front matter still wins, as with `--metadata-file`. A `project:` key in the defaults sends the export to Quarto.

- **Lua filters.** A `filters:` line in the front matter or defaults sends the export to Quarto. A crash in a filter would otherwise end the editor.

- **Cancel.** It takes effect once the render ends. `quarto-core`'s cancellation stops only child processes, and an HTML render starts none.

- **Lone quotes.** q2 rejects a `"` with no partner, such as the inch mark `5"`: error `Q-2-11` in prose, an uncoded parse error in a table cell. Pandoc reads it as a literal quote. On a q2 error, katib escapes each quote that q2's parser (`pampa`) locates as `\"` and renders once more. The output matches Pandoc's. Other q2 errors fall back to Quarto, or fail with q2's error if Quarto is not installed.

### Results: step 5, subprocess side (2026-12-09)

`q2` 2.0.50 binary, installed build; its q2 commit is unrecorded. Same note and escaping as above. `Q-2-11` still refuses the unescaped note.

| | Time per render |
|-|-|
| In-process, warm (probe, above) | 8 ms |
| `q2 preview --static`, resident process | 44 ms (2 edits) |
| `q2 render`, fresh process | 90 ms (6 runs) |

The resident time runs from change detection to output written, from `-v` log timestamps. It excludes the watcher's 500 ms debounce.

**Reading.**

- In-process is 11x a fresh process and 5.5x a resident one. The 10x bar holds only against a fresh process.

- All three are under a typing-pause delay of about 300 ms. Linking saves 36-82 ms per render.

- Not timed: `q2 preview` in its default live mode. Its help says it re-renders incrementally and patches only changed parts of the page. The browser may render from the synced project, possibly in wasm; this is inferred from the help text.

- `q2 preview --allow-edit` edits the source from a click in the page. It may already map the page back to the source, which is step 7's case for linking. Unchecked.

**Decision.** This branch keeps testing in-process rendering: steps 4, 6 and 7 go on. A separate branch tests a resident `q2 preview --no-browser` behind katib's WebView, timed from keystroke to page patch. The two are compared on that latency, on source mapping, and on install size: a 178 MB `q2` binary against about 140 MB for katib.

### Steps 6 and 7: preview, removed (2026-12-09)

A WebView beside the note showed it rendered by q2, and a click moved the caret to the clicked element's line. Both worked. They were removed: live mode is katib's view of a note, and a second view duplicates it. The WebView also drew over GPUI's menus.

### Step 9: preview in the browser (2026-12-09)

"Preview in Browser" (`cmd-shift-r`) renders the open note to HTML, as export does: in-process with q2, else `quarto`, with the cached cell outputs. It opens the page in the default browser and renders again on each save, and when a run of the note's cells ends. A save whose cells are running keeps the page until the run ends, so cells do not flash back to their code.

It is for what live mode cannot draw: a Great Tables table as styled, an interactive chart. It plays the part of `quarto preview` without a server or a WebView. The page loads a version script beside it each second and reloads when the version changes, since a browser lets a `file://` page load a script but not fetch a file. Unchecked in a browser here; no driveable browser is installed.

### Step 8: live mode reads with q2 (2026-12-09)

Live mode draws a note as q2 reads it (`md::parse_qmd`). Link maintenance and the index keep `pulldown-cmark` (`md::parse`): q2 reads no reference links, and a move must still rewrite them.

- **Scope.** One note at a time: the one live mode shows. The parse runs when the editor draws, and the fixes act on its text. Nothing reads the rest of the vault with q2; the index and link maintenance read every note with `pulldown-cmark`.

- **Blocks.** `pulldown-cmark` splits the note into top-level blocks, with a closed fenced div kept whole. `pampa` reads each block alone, cached by its text. q2's grammar (`tree-sitter-qmd`) was the first splitter, but after a syntax error it reads the rest of the note as one error node or flat tokens. While typing, that is most keystrokes.

- **Errors.** A block `pampa` rejects is drawn as `pulldown-cmark` reads it, and marked unless export's quote escape (step 4) makes it parse. q2 warnings are marked where they point, except raw HTML (`Q-2-9`). Errors are red, warnings amber. The caret's segment shows no marks. Hovering a mark shows q2's message.

- **Fixes.** A mark with a mechanical rewrite offers it: a button in the hover message, `cmd-.` at the caret, and "Apply q2 reformat" in the right-click menu for the whole note. Setext headings become `#` headings, reference links inline links (then unused definitions are deleted), definition lists bullet lists, indented code a fence, and a fence's info words attributes. A setext heading in a quote or list item gets no fix: the rewrite would drop its markers.

- **Callouts.** A `callout-<type>` div draws as a gpui-kit block surface: a tinted box titled with its type, else its `title` attribute or first heading as Quarto does, in the callout's colour. `appearance="minimal"` draws a border only. `collapse` is ignored: live mode has no folded state. Another div draws as a blockquote.

- **Inline syntax.** Attribute spans show their text, styled for `.underline`, `.mark` and the edit marks (`[++ ]`, `[-- ]`, `[!! ]`). Shortcodes draw as code; citations and cross-references draw as written, styled as links. Math, footnotes, super- and subscripts stay as written.

- **Tests.** `katib-editor/src/view/tests.rs` drives the editor in gpui-kit's headless window (`test-support`): clicks, hovers and the text drawn. Colours are not checked.

- **Cost.** On a 7.6 KB note: 0.75 ms mean per keystroke, 1.4 ms worst, against 0.3 ms for `pulldown-cmark` alone. A first read is 32-40 ms. The 34 demo notes read in 80 ms with no marks.

Where q2 and CommonMark differ, live mode now shows q2's reading:

| Source | Shown | Mark |
|-|-|-|
| Setext heading (`===` underline) | paragraph | warning (katib) |
| Reference link `[a][b]` | literal brackets | warning (katib) |
| Link definition `[b]: url` | a paragraph | warning (katib) |
| Indented code | CommonMark code block | error |
| Fence info `` ```rust title `` | CommonMark code block | error |
| Definition list | a paragraph per line | warning (`Q-2-54`) |

The table records the q2 commit pinned here; q2 documents these differences in `docs/guides/authoring/migrating-markdown.qmd`. q2 reports nothing for the first three rows, so katib marks them from its CommonMark read. Docx and PDF export still go through Pandoc, which reads every row the CommonMark way.

Live mode needs `pampa` only, not `quarto-core`.

### Risks

- q2's `main` changes daily. A pinned commit keeps katib building; each bump may need fixes.

- A clean CI build on Linux takes about 26 minutes uncached, for the 390 packages q2 adds.

- Synced Lua filters run inside katib's process. This is the same privilege as a subprocess, but a crash in a filter now ends the editor. In-process export refuses `filters:` (step 4).

- `quarto-core` may start its own async runtime or threads. Keep it off GPUI's executor and the UI thread.

- `BinaryDependencies::discover` looks for Pandoc and other tools. HTML rendered with no Pandoc on `PATH` (steps 1 to 3); other missing tools are unchecked.

### Decision (2026-12-10)

`q2-core` was compared with `q2-proc`, which runs q2 only as a process (`q2 render`, `q2 preview`, `q2 lsp`) and links no q2 crate. The full table is in this file on branch `q2-proc`.

| | In-process (`q2-core`) | Process (`q2-proc`) |
|-|-|-|
| Needs installed | nothing for HTML and Reveal.js | the `q2` binary (178 MB), else Quarto |
| Live mode | callouts and spans, as q2 reads them | CommonMark only |
| Marks after a keystroke | 0.75 ms, synchronous | 14 ms median |
| A note with an error | other warnings stay marked | every warning hidden |
| A q2 crash | ends the editor | restarted on the next edit |
| Binary, clean release build | 150 MB, 9 min 5 s | 43 MB, 3 min 23 s |

In-process won. katib targets non-technical users, who should not have to install q2 or Quarto. It was merged as a plain dependency, not behind a cargo feature: one build, and no second configuration for `make check` and CI.
