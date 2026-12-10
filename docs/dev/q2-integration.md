# q2 crates for katib

Status: sketch, 2026-12-08. Nothing here is built. Deferred until the crates katib needs are on crates.io (`TODO.md`, "Quarto and q2").

[q2](https://github.com/quarto-dev/q2) is the Rust rewrite of Quarto: 60 crates in one workspace, MIT, 2.0 expected January 2027 ([#1495](https://github.com/quarto-dev/q2/discussions/1495)). This file lists which crates katib would use, and what blocks each. Facts come from each crate's `Cargo.toml` on `main` as of this date.

Rule kept from `TODO.md`: katib does not re-implement Quarto. On `main`, rendering stays a `quarto` or `q2` subprocess, or the compute service. The `q2-core` variant below tests rendering in-process.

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

Not blocked. It is outside the deferral's scope only if front matter needs nested options; today it does not.

### 5. Lower value

- `quarto-math`: TeX math to Typst and OMML. For math in live mode, if katib draws math.
- `quarto-citeproc`, `quarto-csl`: citations in live mode. Export already has them through Quarto.

## Not for katib

- `quarto-core` on `main`: the render pipeline. See the `q2-core` variant below.
- `quarto-hub`, `quarto-p2p`: collaborative editing over Automerge. katib syncs with git; adopting these changes the sync model.
- `quarto-sass`, `quarto-brand`, `quarto-navigation`, `quarto-doctemplate`, `quarto-transpile`: website and theme output.
- `quarto-project-*`, `quarto-publish`, `quarto-preview`, `quarto-source-fetch`: Quarto CLI commands.
- `wasm-*`, `quarto-trace*`, `quarto-test`, `quarto-output-extract`, `perf-harness`, `xtask`: q2's own builds and tests.

## Order once unblocked

1. `pampa` parse-only spike: build, time, and map `md::Node` uses. It settles the broad or narrow decision.
2. `quarto-highlight`, which needs no AST change in katib.
3. `pampa` as live mode's engine, if the spike passes.
4. `quarto-lsp-core` diagnostics.

## Variant: `q2-core` branch

Code: branch `q2-core`, from commit `08991cb`. `main` holds this plan only.

A katib build that renders in-process with `quarto-core`, on a branch off `main`. It tests whether in-process rendering is worth its costs before any of it reaches `main`.

A branch can use a git dependency, which `publish = false` does not block. The deferral above applies to `main` only.

### Why a variant

On `main`, rendering is a subprocess, for these reasons:

1. Formats other than HTML still need Pandoc ([#1495](https://github.com/quarto-dev/q2/discussions/1495)), so a subprocess path stays in any case.
2. `quarto-core` has about 60 direct dependencies, among them `pampa` with Lua, Sass, `oxc` and tokio.
3. There is no promise of crate api stability.
4. A crash or hang in a Lua filter's C code takes down the editor with its unsaved buffers.
5. It brings q2's kernel management into katib, which sends code to the compute service.

In-process rendering offers three things the subprocess does not:

- Preview latency: no process start or project discovery per render. This is for the WebView preview in `TODO.md`.
- Source locations kept through the render (`quarto-ast-reconcile`), for a click in the preview to reach the note.
- HTML and Reveal.js export with no Quarto installed and no compute service configured.

The variant measures whether these outweigh the costs.

### Scope

- HTML and Reveal.js render in-process. Docx, PowerPoint and PDF stay on the `quarto` or `q2` subprocess cascade (`crates/katib/src/app/export.rs`).
- Live mode keeps `pulldown-cmark`. Swapping in `pampa` is a separate question (candidate 1); keeping them apart lets each be measured alone.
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
5. Time a render of a typical note in-process, and with `q2 render` as a subprocess. If the subprocess is fast enough for a preview, stop here: the variant's case rests on latency.
6. Preview: `render_qmd_to_html` on a background thread, never the UI thread, into the WebView from the `TODO.md` spike, re-rendered after edits settle.
7. Source mapping from the preview to the note, if `RenderOutput` or `PreviewAstOutput` carries locations.

### Results: steps 1 to 3 (2026-12-09)

q2 pinned at `febe348`; stable Rust 1.100.1; Apple M-series, 8 cores; sccache off. The probe is a scratch binary that calls `render_to_file` on one note, for numbers katib cannot give until it calls `quarto-core`.

**Toolchain.** `quarto-core` builds on stable. The nightly pin is not needed for native builds.

**Resolution needs three workarounds**, each rechecked on every q2 bump:

1. q2's `[patch.crates-io]` does not reach a consumer. katib copies the `runtimelib` and `jupyter-protocol` patches (a fork at `cscheid/runtimed`). Without them `quarto-core` fails to compile.
2. The lockfile must hold `jupyter-protocol` 2.0.0 from the fork only. Cargo otherwise also picks crates.io's 2.0.4, and two `JupyterMessage` types fail to unify.
3. `quarto-system-runtime` pins `wasm-bindgen-futures = "=0.4.58"` for q2's wasm hub client. That forces `wasm-bindgen` 0.2.108; gpui-kit 0.11 needs 0.2.120 or later, and cargo resolves wasm-only dependencies on every target. katib patches in `vendor/quarto-system-runtime` with the pin relaxed (`vendor/README.md`, both on the `q2-core` branch).

No version in `main`'s lockfile changes; the branch adds 390 packages (853 to 1243).

**Build and size**

| | Clean release build | Binary |
|-|-|-|
| katib `main` | 3 min 31 s | 43 MB |
| katib `q2-core`, nothing called yet | 9 min 5 s | 43 MB |
| probe (`quarto-core` alone, rendering) | 6 min 39 s | 102 MB |

The probe's 102 MB is about 38 MB of code and 57 MB of constant data, mostly resources embedded with `include_dir!`. Expect katib near 140 MB once it renders; not measured.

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

### Risks

- q2's `main` changes daily. A pinned commit keeps the branch building; each bump may need fixes.
- `main` and the branch drift apart. Rebase the branch on `main` often, or move the code behind a cargo feature (below).
- Synced Lua filters run inside katib's process. This is the same privilege as a subprocess, but a crash in a filter now ends the editor. Refuse `filters:` in in-process renders, as the open item for plain export in `TODO.md` already proposes.
- `quarto-core` may start its own async runtime or threads. Keep it off GPUI's executor and the UI thread.
- `BinaryDependencies::discover` looks for Pandoc and other tools. HTML must not need them; confirm that it fails gracefully when they are missing.

### Results that decide

- Merge to `main` if the in-process HTML render is at least 10x faster than the subprocess for a typical note, and the binary size and build time increase is acceptable. "Acceptable" is set once step 3 gives the numbers.
- Keep it as a variant if latency matters only for the preview: ship the preview from the branch.
- Drop it if the subprocess is fast enough. Then a long-running `q2` process gives the same latency without linking. It depends on whether `quarto-preview` offers an api, which is unchecked.

### Branch or feature

Alternative: a cargo feature `q2-core` on `main`, off by default, in place of a long-lived branch.

- Feature: no drift, and CI builds both. Its cost: `main`'s `Cargo.lock` holds the git dependency, so every build resolves it, even with the feature off. `make check` must also run with the feature.
- Branch: `main` is untouched. Its cost: rebasing as both change.

Start on the branch. Move to a feature if the variant survives step 5.


## Variant: `q2-proc` branch

Code: branch `q2-proc`. It runs q2 only as a process: `q2 render`, `q2 preview`, `q2 lsp`. It links no q2 crate, so it needs none of `q2-core`'s resolution workarounds. `main` is not touched; q2-independent pieces of `q2-core` are ported here as needed.

### Steps

1. Export: `q2 render` before `quarto` for plain HTML and Reveal.js.
2. Browser preview: a resident `q2 preview --no-browser` on the staged note, falling back to render-on-save without `q2`.
3. Live mode: marks and fixes from `q2 lsp` diagnostics. Check whether its semantic tokens carry divs and spans for callouts.
4. Results against `q2-core`.

### Criteria, beyond those above

- Keystroke-to-mark latency: `q2 lsp` against `pampa`'s 0.75 ms.
- What works with `q2` missing.
- Recovery when `q2` crashes or hangs.
- Whether one bad block hides marks elsewhere.

### Results: step 1, export (2026-12-10)

`q2` 2.0.50. A plain HTML or Reveal.js export runs `q2 render --no-execute --json-errors` (`export::render_q2`). A q2 error falls back to the `quarto` and compute-service cascade; with no `q2` installed it is skipped.

- **Output** is a folder, as in `q2-core`: `<out>/<id>_<format>/`, with the note's folder kept inside it.
- **Vault defaults** go into the staged `_quarto.yml`, as in `q2-core`. Only q2's project file has `quarto-required: "^2"`, which silences warning `Q-5-53`; Quarto 1 refuses that line.
- **Lua filters** are not refused. A filter crash ends `q2`, not the editor.
- **Cancel** kills the process, unlike the in-process render.
- **Lone quotes.** `--json-errors` gives every parse error in one pass, as 1-based lines and character columns. A `q2 render --dry-run` (about 20 ms) finds them first, and katib escapes the quotes they point at before rendering; the preview does the same. q2's lines count the staged note, whose front matter differs, so an error message quotes the source line instead of a line number.
- **Search path** adds `~/.local/bin`, where q2's installer puts it; an app opened from the Finder lacks it.

### Results: step 2, browser preview (2026-12-10)

"Preview in Browser" (`cmd-shift-r`) starts `q2 preview --no-browser` on the staged note (`export::preview::Q2Preview`) and opens its address. Each save, and each end of a cell run, writes the staged note again, with its cached outputs; q2's watcher sees the change and patches the page. Triggers and queueing are `q2-core`'s step 9.

- **Lone quotes.** Each publish escapes them as export does (step 1), off the UI thread. Without it, the demo note's inch marks failed the page (`Q-2-11`).
- **Folder.** `q2 preview` watches files, so the staged note is copied into a folder that lives as long as the server. Only changed files are written, each by a rename, so the watcher sees no partial file and no spurious change.
- **Start.** q2 prints its address about 30 ms before it accepts connections. katib waits for the port, up to 15 s, before opening the browser.
- **Lifetime.** On Unix, q2 runs under an `sh` guard that kills it when katib's end of a pipe closes, so a crash of katib leaves no server. Previewing another note, or quitting, stops it. A server that died is started again on the next save, with a warning.
- **Without q2.** If `q2` is missing or fails to start, Quarto renders the page to a file that reloads itself, as on `q2-core`.
- **In a browser.** `demo/Idea Box/Eurorack Platform.md` previews in the default browser (2026-12-10, after the quote fix). Save-to-patch latency is not measured. The page renders from q2's synced project in the browser, possibly in wasm (inferred from `q2 preview --help`), so it may differ from `q2 render`'s HTML.

### Results: step 3, live mode marks (2026-12-10)

Live mode keeps `pulldown-cmark`'s reading. It marks two kinds of issue:

- katib's own, from its CommonMark read: setext headings, reference links and their definitions (`md::issues`). q2 reports nothing for these; `q2-core` marked them the same way.
- q2's, from a `q2 lsp` per window (`katib_core::q2`, `crates/katib/src/q2.rs`). Each tab sends its text on every change, saved or not.

Hover messages, `cmd-.`, "Fix q2 Marks" and the fixes are `q2-core`'s. q2's issues are kept with the text they are for, and move with later edits until q2 reports again (`md::remap`). An edit across one drops it.

**What `q2 lsp` gives** (`q2` 2.0.50):

- Diagnostics with codes, for unsaved text. Positions count characters, not the protocol's default UTF-16 units; no other encoding is negotiated. Each warning is published twice.
- No AST. Semantic tokens are lexical (heading text, emphasis, `{...}` attributes) and carry no div structure. The protocol extensions give metadata and a document profile.
- So this variant has no q2 reading of blocks, callouts or attribute spans. Drawing them needs `pampa`, or katib re-implementing Quarto's parser.

**Fixes.** Definition lists (`Q-2-54`), indented code (`Q-2-59`) and fence info words (a parse error with no code) keep `q2-core`'s fixes, located from where q2 points (`md::q2_fix`). A lone quote (`Q-2-11`) has none, as on `q2-core`.

**One error hides every warning.** With any error in the note, q2 publishes only errors. Errors in separate blocks are all reported. `pampa` per block, on `q2-core`, had no such coupling.

**Latency**, `demo/Idea Box/Eurorack Platform.md` (7.6 KB):

| | Time |
|-|-|
| `q2 lsp`, open to diagnostics | 23 ms |
| `q2 lsp`, change to diagnostics, median of 30 | 14 ms (max 15 ms) |
| `pampa` in-process, per keystroke (`q2-core`) | 0.75 ms |

Marks arrive one or two frames after a keystroke; the caret's segment shows none in either variant. The 32 demo notes open in 90 ms; one has errors (the inch marks).

**Failure handling.**

- `q2` missing: katib's own marks only.
- `q2 lsp` exits on stdin EOF, so a katib crash ends it. A q2 that died is started again on the next edit, at most once per 10 s, with every open note.
- Messages go to q2 from a writer thread: a hung q2 cannot block the editor on a full pipe. A hung q2 is not detected, since its process still runs: marks stop updating, and the queue of unsent texts grows without bound until katib quits.

**Unchecked in the running app.** Tests cover the client against `q2` and the editor in a headless window; the window wiring is not exercised by a test.

### Results: step 4, against `q2-core` (2026-12-10)

Same machine and toolchain as `q2-core`'s steps 1 to 3; sccache off. `q2-core` numbers are from its sections above.

| | `q2-core` | `q2-proc` |
|-|-|-|
| q2 crates linked | `quarto-core`, `pampa` and their closure: 390 packages | none |
| Resolution workarounds | 3, rechecked on each q2 bump | none |
| Clean release build | 9 min 5 s, before rendering was called | 3 min 23 s (`main`: 3 min 31 s) |
| Binary, release | 150 MB, 132 MB stripped | 43 MB, 33 MB stripped (`main`: 43 MB) |
| Needs installed | nothing for HTML and Reveal.js | the 178 MB `q2` binary, else Quarto as before |
| HTML export render | 8 ms warm, about 110 ms first | about 90-120 ms per process |
| Export cancel | once the render ends | kills q2 |
| Lua filter crash | ends the editor, so `filters:` is refused | ends q2; filters allowed |
| Browser preview | render to a file per save; the page polls and reloads | resident `q2 preview`; the page is patched in place, keeping scroll. Save-to-patch time unmeasured: no browser here |
| Live mode reading | q2's, per block: callouts, attribute spans, its readings of setext and reference links | CommonMark's; no callouts or spans |
| Marks latency | 0.75 ms per keystroke, synchronous | 14 ms median per change, asynchronous |
| Marks with an error present | warnings kept; errors stay in their block | every warning hidden until the error is gone |
| Fixes | setext, reference links, definitions, definition lists, indented code, fence info | the same set |
| q2 crash or exit | the editor ends | restarted on the next edit; a hang is not detected |
| Mergeable to `main` now | no: git dependencies on `publish = false` crates | yes: no new dependency but `async-channel`, already in the workspace |

`q2-proc`'s `Cargo.lock` has 40 more packages than `main`'s: `gpui-kit`'s `test-support` (criterion, proptest), a dev dependency of the headless editor tests. The release binary does not link them.

**Reading.** This is an inference from the table, not a measured preference.

- Latency does not separate them for a user. Both export renders and both mark times are under a typing pause; `q2-core`'s 0.75 ms is synchronous, `q2-proc`'s 14 ms lands a frame or two late.
- What only `q2-core` gives is q2's reading in live mode: callouts, spans, and per-block marks that survive an error elsewhere. Each needs `pampa`'s AST, which `q2 lsp` does not expose.
- What only `q2-proc` gives is a `main`-compatible build: no git dependencies, no workarounds, `main`'s build time and size, and q2 failures isolated from the editor.
- The third variant named under "Order once unblocked", `pampa` alone, would sit between them: `q2-proc`'s export and preview, with `pampa` linked for live mode's reading only. It inherits `pampa`'s `publish = false` block, but none of `quarto-core`'s three workarounds (inferred: they come from `quarto-core`'s jupyter and wasm dependencies).

**Open.** Save-to-patch time of the browser preview, and the window wiring of live-mode marks, need the running app.
