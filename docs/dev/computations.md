# katib computations

Status: proposed 2026-11-30. Nothing here is built.

A note holds Quarto code cells, and live mode shows their results. A general manager preparing a board deck opens a note holding this cell and sees a table:

````markdown
```{python}
#| echo: false
company.profitloss(year=2026)
```
````

The cell runs on a compute service, not on the user's machine. Neither Quarto, Python nor R is installed there.

## 1. Goals

- Draw cells as Quarto renders them, by their cell options.

- Show its result in live mode: a table or a chart.

- Export the note, with results, to a document or a slide deck.

- Need nothing on the user's machine beyond katib.

Non-goals:

- A notebook interface for programmers. Raw mode shows the cells; nothing more is built for editing code.

- Interactive outputs (HTML, JavaScript widgets). Live mode cannot draw them.

- A compute service run by the katib project.

## 2. Principles this changes

The README says "No ... server", and design.md lists hosting a server as a non-goal. This design keeps katib free of a server, but it lets a vault use one that its owner or organisation runs.

- Computation is opt-in per vault, by naming a service in `.katib/config.toml`.

- A note with no code cells never contacts the service.

- A note with code cells contacts it when it opens. The status bar says so. This departs from "reading a note contacts no server", which holds today because remote images are not fetched.

- Running a cell sends its code. Exporting sends the whole note and the files it links to. Settings, Computation states both.

## 3. The note format

Notes stay plain Quarto ([Python](https://quarto.org/docs/computations/python.html), [R](https://quarto.org/docs/computations/r.html)). A vault renders the same in Quarto without katib.

A **cell** is a fence whose info string starts `{lang}`: `{python}`, `{r}`, `{bash}`. Python and R cells run; other cells show their code. `{.python}`, `{{python}}` and a plain `python` fence are code with a language: highlighted, never run. A note may mix Python and R cells; each language runs in its own kernel, so they share no variables.

katib reads four [execution options](https://quarto.org/docs/computations/execution-options.html), from a cell's leading option lines (`#|`; `//|`, `%%|` or `--|` in languages whose comments start so) or from the front matter's top-level `execute:` mapping. A cell's lines override the front matter.

| option | `false` means |
|-|-|
| `eval` | the cell is not sent; it has no outputs |
| `echo` | its code is hidden once it has outputs |
| `output` | its outputs are hidden |
| `include` | the cell is hidden; it still runs |

Only YAML's `false` turns an option off, so `echo: fenced`, `output: asis` and `eval: [1, 2]` leave it on. katib is not a YAML parser: an indented `#|` line continues the value before it and is skipped, and knitr's inline options (`{r echo=FALSE}`) are not read.

A note that imports once and then calls hides the import:

````markdown
```{python}
#| include: false
from acme_reports import company
```
````

## 4. The compute service

### 4.1 Protocol

HTTP and JSON, versioned by path. katib uses `reqwest`, which is already a dependency through `minima-core`.

| request | does |
|-|-|
| `GET /v1/catalog` | the importable objects, their methods, and each parameter's type, default and allowed values; the stub's allowlist (section 6). katib does not call it |
| `POST /v1/run` | runs a notebook's code cells in order; returns the notebook with outputs |
| `POST /v1/render` | renders a staged note with Quarto, running no code; returns the file |

`/v1/run` takes and returns an ipynb ([nbformat 4.5](https://nbformat.readthedocs.io/en/latest/format_description.html)). The request holds every code cell of the note, in order, with no outputs; the response adds each cell's outputs. Over a format of katib's own: ipynb outputs are already MIME bundles, Positron and Jupyter read it, and q2 (section 4.2) makes the same choice for its execution records ([epic](https://github.com/quarto-dev/q2/blob/main/claude-notes/plans/2026-10-28-execution-records-epic.md)).

`/v1/run` is stateless: each request runs the whole note. Reuse is whole-document or nothing, since skipped cells cannot be re-created in kernel state. A session api would make katib track the kernel's lifetime across network failures.

`/v1/render` takes the folder `katib_core::export` stages, as JSON: each file's path and base64 bytes, the input, the format, the output name, and whether to embed resources and read a metadata file. JSON over tar: no tar crate is in katib's tree, and the service needs only a JSON parser. The service validates every path against the bundle's folder and renders with `--no-execute`; with it, a note naming `engine: knitr` ran no R (tested on Quarto 1.10.18).

### 4.2 Implementation

A small Python application that owns Jupyter kernels through `jupyter_client` and calls the `quarto` binary. It is a separate program, not a katib crate. `compute-stub/stub.py` is that application, simplified: each request starts a kernel per language (IRkernel for R) and stops it after the run, with no pool. Without `jupyter_client` it runs Python cells with `exec` in its own process and refuses R with 501, so `make stub` needs only the standard library.

[q2](https://github.com/quarto-dev/q2), the Rust rewrite of Quarto, is the candidate engine once it is stable. It runs Jupyter and knitr natively, keeps a warm kernel per document, and writes ipynb execution records. It has no HTTP api (`q2 serve` is not implemented), so the service still wraps it. katib does not link q2's crates: they are not on crates.io and the repository pins a nightly toolchain. Its operator installs Python, R, Quarto and the compute packages, once, on the server. This removes environment setup from every user's machine, which was the largest risk of running cells locally.

Over a stock Jupyter Server: its kernel channels are WebSockets, which adds a dependency to katib, and it has no render endpoint, so a custom extension is needed anyway.

### 4.3 Configuration

- `.katib/config.toml`, committed: `[compute] url = "https://compute.example.com"`. Every clone uses the same service.

- `dirs::config_dir()/katib/compute.key`, per machine: access tokens, one `<service url> <token>` per line, sent as `Authorization: Bearer`. A token goes only to a service whose scheme, host and port match its line. The vault's `url` is synced, so it must not choose where a token goes. Tokens are never committed, the same rule as agent keys (design.md section 8.1).

- TLS is required, except for `localhost`.

### 4.4 Local mode and dev mode

The same service can run on `localhost` for a user who has the environment, or who needs to work offline. katib does not tell the two cases apart.

**Dev mode** is for writing compute packages. `KATIB_COMPUTE=dev` makes katib start `compute-stub/stub.py --dev` on a free loopback port on first use, and use it in place of the vault's `[compute] url`:

```sh
make venv   # once: compute-stub/.venv with Jupyter, IRkernel and the demo R package
make dev    # demo/ in dev mode, with the venv's Python and R library
KATIB_COMPUTE=dev KATIB_COMPUTE_ARGS="--path ~/work/reports --allow reports" make run
```

`make venv` runs `uv sync` on `compute-stub/pyproject.toml` (`jupyter-client`, `ipykernel`; locked in `uv.lock`), installs IRkernel from CRAN into an R library at `compute-stub/.venv/lib/R/library` unless R already has it, installs `compute-stub/acmereports` there, and writes IRkernel's kernel spec into the venv. `make dev` passes the venv's Python as `KATIB_PYTHON` and the library as `R_LIBS`. R itself comes from the system; uv manages Python only.

- Cells run with this machine's interpreters: Jupyter kernels if `jupyter_client` is installed, else Python in the stub's process and R in one `Rscript` per request (needs the `jsonlite` package; `repr` gives markdown tables). The shell's environment applies, so an activated conda environment or `R_LIBS` reaches them.

- Any cell runs: there is no catalog check. Packages under `--path`, and beside the stub, are read again on every request, so an edit shows on the next run without a restart.

- It is per machine: an environment variable, never vault config. The stub refuses `--dev` on any address but loopback. The status bar says "dev mode".

- katib stops the stub on quit; the stub also exits when its standard input closes, so it does not outlive a katib that crashed.

- `KATIB_PYTHON` names the interpreter (`python3`; `python` on Windows), `KATIB_COMPUTE_STUB` the script, and `KATIB_COMPUTE_ARGS` more stub options, split on whitespace.

Over katib running interpreters itself: dev mode then exercises the service's code path, so what works in dev works against the image, apart from versions. Before deploying a package, run it against the image (section 4.5).

### 4.5 Container image

`compute-stub/Dockerfile` builds the stub on `debian:bookworm-slim` with Quarto 1.10.18, and Python 3.11, Jupyter, R 4.2 and IRkernel from Debian, so their versions fit together: 1.14 GB. The demo R package `compute-stub/acmereports/` is installed in it. The Quarto package is checked against SHA-256 sums pinned in the Dockerfile. It runs as a non-root user and works with a read-only root filesystem, no capabilities and `no-new-privileges`:

```sh
make image
make serve-image    # http://127.0.0.1:8765, published on the host's loopback only
```

The container keeps synced code away from the user's files: a cell or a Lua filter sees the bundle and `/tmp`, nothing else. It does not stop network access, since the container must serve HTTP; blocking egress needs an internal Docker network and a proxy in front. For technical users it is local mode: the same image, on `localhost`. A non-technical user's machine does not run it: Docker Desktop needs administrator rights, a virtual machine and several GB, so the service runs elsewhere.

`KATIB_TEST_COMPUTE_URL=http://127.0.0.1:8765 cargo test -p katib compute` runs the end-to-end tests against a running image instead of starting the stub.

## 5. Output

### 5.1 Contract

Live mode draws markdown and local images. A cell's output is one of:

| result | MIME type | Python | R |
|-|-|-|-|
| table | `text/markdown` | `_repr_markdown_` ([IPython display](https://ipython.readthedocs.io/en/stable/config/integrating.html)) | a `repr::repr_markdown` method; data frames have one |
| chart | `image/png`, `image/svg+xml` | `_repr_png_`, `_repr_svg_` | a plot |
| HTML | `text/html` | `_repr_html_`: Great Tables, pandas, a Styler, plotly | an htmlwidget |
| text | `text/plain` | `__repr__` | `print` |

katib takes the first type it reads, in that order. HTML comes before plain text, which for an HTML object is often a long Python repr (19.9 KB for a Great Tables table).

Exports and the browser preview carry HTML as a raw block. Live mode draws an HTML output's first table as a markdown table, as Quarto converts one for Word and PDF. Column alignment, bold and italic carry over; colours, borders and fonts do not. A row spanning the table is a line above or below it (a Great Tables title, subtitle or note), or a bold row between body rows (a group heading); HTML of only scripts and styles draws nothing; other HTML, such as a chart, draws as a notice. A Python kernel sets plotly's renderer to `notebook_connected` before the cells run, as Quarto does (`share/jupyter/lang/python/setup.py`); without it, plotly emits only its own MIME type, which katib does not read.

### 5.2 Display

- A cell off the caret shows its highlighted code without its option lines, then its outputs, as its options say. The caret's cell shows its source: raw fence lines around its highlighted body. Clicking an output moves the caret to its cell. Raw mode shows the code.

- `echo: false` code shows until the cell has outputs, so a note not yet run is not blank.

- Each output shows its time and a refresh control. Output depends on the data, so a cache keyed on the code goes stale when figures change.

### 5.3 Cache

The last response for each note is cached in `.katib/cache/compute/` (ignored), with its images as files beside it. A cell takes the outputs of the response cell with the same source, counting repeats in order: the SHA-256 of the cell's code and its occurrence index. Edits to the prose around a cell keep its output; an edited cell shows no output until the next run. q2 matches cells the same way.

A note opens with its cached outputs and runs again in the background. A save that changes any code cell runs again. Offline, the cached outputs stay.

### 5.4 HTML outputs in exports (2026-12-09)

A note with a Great Tables table, a pandas Styler, a DataFrame and a plotly chart, run in the stub's kernel, then exported through katib's staging (great_tables 1.3.0, pandas 3.1.2, plotly 7.2.0, Quarto 1.10.18, q2 at `febe348` and 2.0.50):

| Format | Renderer | Tables | plotly |
|-|-|-|-|
| HTML, Reveal.js | q2, in-process | as HTML, styled | shown; plotly.js from its CDN, since q2 cannot embed |
| HTML, Reveal.js | `quarto` | as HTML, styled | shown, plotly.js embedded |
| Word, PowerPoint, PDF (Typst) | `quarto` | native tables, values as formatted | dropped |
| Word, PDF (Typst) | `q2` subprocess | native tables, values as formatted | dropped |
| EPUB, GitHub markdown | `quarto` | tables | raw HTML |

Quarto 1 running the same cells itself gives the same tables and drops plotly from Word and PDF too. Quarto and q2 both convert a raw HTML table to a native one ([HTML tables](https://quarto.org/docs/authoring/tables.html)); a Styler's cell colours are lost in that conversion.

## 6. The catalog

The service lists what it allows. katib wrote cells from it through a wizard until cells became plain Quarto (section 9, step 6); the stub keeps it as its allowlist (section 7).

`GET /v1/catalog` returns JSON:

```json
{"objects": [{"name": "company", "module": "acme_reports", "label": "Company",
  "methods": [{"name": "profitloss", "label": "Profit and loss", "doc": "...",
    "params": [{"name": "year", "label": "Year", "type": "int",
                "default": 2026, "choices": [2025, 2026]}]}]}]}
```

`type` is `int`, `float`, `str` or `bool`; anything else is read as `str`. `label`, `doc`, `default` and `choices` are optional. The stub reads names, types and defaults with `inspect.signature`; a method's `katib` attribute adds labels and allowed values.

## 7. Trust

The service runs whatever code a request carries. Code in a synced note may have been written on another machine, or by someone else.

- katib sends every cell that runs (section 3) on open and on a save that changes one. It does not check the code: a check by name cannot bound what a synced note runs, since `import os` and `os.system("...")` are one import and one call. The service holds the boundary.

- **Catalog-only mode**: the service's catalog is its allowlist. A cell may import only catalog objects (`from module import name`), load catalog packages (`library(pkg)`), and call catalog methods or functions. Each argument must name a catalog parameter, once, with its type, and be one of its choices if it has any. Anything else is refused with 403 before any kernel starts, and the whole note gets no outputs. A synced note can then choose arguments to code the operator installed, and nothing else. The stub runs only in this mode.

- The stub checks Python on its syntax tree. It matches R against a strict grammar instead of parsing R, so a construct the grammar lacks is refused, never run.

- Dev mode (section 4.4) runs any cell, by choice of the machine's user.

The service authenticates every request. It must isolate one user's kernels from another's. That is the operator's job, and the reference implementation documents it.

## 8. Export

An export shows what live mode shows. With a service, katib applies each cell's options to the staged note: its code if `echo`, then its cached outputs as markdown if it runs and `output`, or nothing if `include: false`. Images are copied beside the note. The render then executes nothing. An export waits until every shown cell that runs has an output. Over re-running cells inside Quarto: no second run, no code at export time, and the file holds the figures the user checked. q2 presents its execution records the same way.

Rendering cascades: the local `quarto` if there is one, else the service's `/v1/render`, else an error. Both render plain markdown, so they differ only by Quarto version and installed fonts. "Run and export" stays local, since a catalog-only service refuses most code.

Running cells has no local fallback. The compute package and its data live on the service, so local Python would fail, or show other figures, and would run synced code as the user.

`Format` adds `revealjs` (one HTML file, resources embedded) and `pptx` ([presentations](https://quarto.org/docs/presentations/)).

Quarto runs Lua filters and shortcodes that front matter names, with or without `--no-execute`. A plain export has run them as the user since 0.2.0, so "Export never runs the note's code" holds only for code cells. A shared service must render in a sandbox (section 4.5).

## 9. Steps

1. Service with `/v1/run`, Python only. katib draws cell outputs, with the cache. Built against `compute-stub/`; the time and refresh control of section 5.2 is not.

2. `/v1/catalog` and the wizard. Built against `compute-stub/`.

3. `/v1/render`; `revealjs` and `pptx`. Built against `compute-stub/`.

3b. A container image of the service, Quarto and Python (section 4.5). Built.

4. R, through the same protocol, on Jupyter kernels in the service. Built; R runs in the image, not in `make stub` without Jupyter.

5. Catalog-only mode (section 7). Built in the stub; tested on Python and R.

6. Plain Quarto cells: katib draws and exports each cell by its options (section 3) and sends every cell that runs. The wizard, katib's query check and its catalog client are removed: a query cell was a parsed shape, so a small edit changed how a cell drew and whether it ran, with no notice. Built.

## 10. Open

- **Who writes the compute packages and runs the service.** A company's IT, a vendor, or the user. That decides whether the catalog metadata is a public format.

- **R's engine.** Live mode and "Export" both show IRkernel's outputs, since an export uses the cached ones. Only a local "Run and export" goes through knitr, which can print tables and size plots differently.

- **Committed outputs.** The cache is per machine, so GitHub and a machine without access to the service show the code. Committing each note's ipynb record beside it fixes that, at the cost of a generated file per note and merge conflicts in it. GitHub renders an ipynb, and q2's planned freeze consumes ipynb records. Quarto 1's `freeze` commits outputs under `_freeze/`, but only for a Quarto project ([freeze](https://quarto.org/docs/projects/code-execution.html#freeze)).

- **Records without a live service.** A server or a scheduled job could run the vault's notes and commit their records, and katib would only draw them. That suits a report refreshed nightly, not editing a cell and seeing its result.

- **A hosted option.** Posit Connect renders Quarto on a server. Whether its api fits `/v1/render` is unchecked.

- **Which user is running.** Whether the service needs a user per token, for data that differs by role.
