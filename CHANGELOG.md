# Changelog

All notable changes to katib. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/). Design detail is in [docs/dev/design.md](docs/dev/design.md).

## 0.3.0

### Added

- **Workflows.** A template note's `##` sections each open with an instruction in a `::: {.content-hidden}` div, which Quarto leaves out of every render and live mode draws muted; a step's output goes below it, so a run keeps its instructions. An HTML comment would also render as nothing, but draws as raw source and is lost once filled. the keys of its `params:` are its inputs, `~` for a required one, else a default, and the run writes their values into its own `params:`, so R cells and inline code can read them. Live mode draws a template's or run's front matter as a summary, and sets off placeholders. Placeholders are written `<% name %>`: q2 refuses a block holding a bare `{name}`. "Run workflow..." (also in the right-click menu of a template or run) creates a run folder whose `README.md` is the template filled in, and a fresh built-in agent fills each step, in the template's `order`. Steps read the vault and the web, and write only in the run folder; the runner alone writes the README, since fetched pages can carry instructions and no one watches the run. A step left unfilled resumes on the next run. A page step turns an outline's links into a wiki of notes, each written by its own agent, since one agent writing every page runs out of context and turns. Templates name model roles (`strong`, `fast`), not models, so a synced template runs on any provider; each machine maps the roles in Settings. The run dialog changes one run's folder, page limits and models, and the run records the model ids it used, so a resume runs on the same models. The status bar shows what a run has spent. A `budget` in USD stops a run before it overspends, since each request is granted only the output the money left pays for; a cap in Settings holds over any template or `run_workflow` caller, whose budget may be another person's. `katib mcp` offers the same as `run_workflow`. Web search uses Exa if its key is found, else Brave Search. Google's Custom Search API takes no new customers and ends on 2027-01-01. Design: [docs/dev/workflows.md](docs/dev/workflows.md).

- **Live mode reads notes as q2 does.** Live mode parses each top-level block with q2's parser (`pampa`), so it draws what Quarto 2 will render. It works on one note at a time, the one on screen: q2 reads a note when live mode shows it, and nothing checks the rest of the vault. Callouts draw as tinted, titled boxes; `appearance="minimal"` draws a border only. Attribute spans show their text, styled for `.underline`, `.mark` and the edit marks (`[++ ]`, `[-- ]`, `[!! ]`). Shortcodes draw as code; citations and cross-references as links. Where q2 and CommonMark differ, live mode shows q2's reading: setext headings, reference links and definition lists read as paragraphs, and indented code and fence info words are errors. A block q2 rejects is drawn as CommonMark reads it, and marked. Link maintenance and the index still read CommonMark, since q2 reads no reference links. A keystroke costs 0.75 ms on a 7.6 KB note, against 0.3 ms before.

- **q2 marks and fixes.** q2's errors (red) and warnings (amber) are marked where they point, except in the caret's block; hovering a mark shows q2's message. A mark with a mechanical rewrite offers it: a button in the message, `cmd-.` (`ctrl-.` off macOS) at the caret, and "Apply q2 reformat" in the right-click menu for the whole of the open note, as one undo step; other notes are not changed. Setext headings become `#` headings, reference links inline links (unused definitions are then deleted), definition lists bullet lists, indented code a fence, and fence info words attributes.

- **HTML and slides export with nothing installed.** "Export" to HTML or Slides (HTML) renders in-process with q2's engine (`quarto-core`), so neither Quarto nor q2 is needed: 8 ms for a 7.6 KB note once warm, against 1.39 s for `quarto render`. Over running a `q2` process (branch `q2-proc`): katib targets non-technical users, who should not have to install q2 (178 MB) or Quarto. The output is a folder, `<id>_html/` or `<id>_revealjs/`, since q2 cannot embed resources. q2 rejects a lone `"`, such as the inch mark in `5"`; katib escapes it and renders again. A note with `filters:`, vault defaults with a `project:` key, or any other q2 error renders with Quarto or the compute service, as before; a crash in a Lua filter cannot end the editor. Docx, PowerPoint and PDF still need Quarto. Design and measurements: [docs/dev/q2-integration.md](docs/dev/q2-integration.md).

- **Preview in Browser.** `cmd-shift-r` renders the open note to HTML with its cached cell outputs, as export does, and opens it in the default browser. The page reloads after each save and each run of the note's cells. It is for what live mode cannot draw, such as a styled table or an interactive chart. Over a preview pane beside the note: live mode is katib's view of a note, and a WebView drew over katib's menus.

- **Fonts.** Settings > Appearance > Fonts sets the note font and size (live mode; headings scale with the size) and the code font and size (code blocks and raw mode). Like themes, they are per machine, in `appearance.json`. The interface keeps the system font.

- **Themes and dark mode.** Settings > Appearance chooses Light, Dark or Follow the system, and a theme for each. Three themes ship: Paper (light), Ink and Slate (dark). More theme sets are JSON files in gpui-kit's format in `themes/` in katib's config folder; katib reloads them on change. The choice is per machine, in `appearance.json` there, not in the vault: two machines with different displays may want different modes.

- **Show vault folder.** A sidebar button opens the vault's root folder in Finder, or the file manager off macOS.

- **Code cells.** A vault that names a compute service, `[compute] url = "..."` in `.katib/config.toml`, runs a note's Python and R cells there and shows their outputs in live mode. Neither Quarto, Python nor R is needed on the machine. A cell is a `{python}` or `{r}` fence; `{.python}`, `{{python}}` and plain fences show code and never run. Live mode and export honour Quarto's `include`, `echo`, `output` and `eval` options, from `#|` lines or front matter `execute:`. `echo: false` code shows until the cell has output. A cell's `#|` lines show only under the caret. Every cell that runs is sent on open and on save; the service holds the boundary, and `compute-stub/` (`make stub`) refuses code outside its catalog. Outputs are cached per note in `.katib/cache/compute/`, so a note opens with its last results. The token goes in `compute.key` in the machine's config folder. Design: [docs/dev/computations.md](docs/dev/computations.md).

- **Export with cell results, and slides.** With a compute service, "Export" shows each cell's last results as live mode does; it waits until every shown cell that runs has a result. It renders with the local `quarto` if there is one, else on the service, so a machine without Quarto can export. New formats: "Slides (HTML)" (Reveal.js, one self-contained file) and "PowerPoint".

- **Catalog-only service.** The compute stub runs only what its catalog lists: cells may import catalog objects or load catalog packages, and call catalog methods with literal arguments that name catalog parameters, have their types and are among their choices. Allowing a module or package no longer lets a synced note call its other names, such as a class's constructor or a function the catalog leaves out.

- **Dev mode.** `KATIB_COMPUTE=dev` (or `make dev`) runs cells with this machine's Python and R, for writing compute packages: katib starts the compute stub on loopback, uses it in place of the vault's service, and stops it on quit. Any cell runs, unchecked, and packages are read again on each run. It is set per machine, never in the vault, since it runs whatever a synced note holds. R runs through `Rscript` when IRkernel is missing. `make venv` builds `compute-stub/.venv` with uv: Jupyter for Python, and an R library with IRkernel and the demo R package; `make dev` uses it.

- **Compute container.** `make image` builds the compute stub with Quarto into one image, and `make serve-image` runs it on `127.0.0.1:8765` as a non-root user with a read-only root filesystem and no capabilities. Synced code it runs, cells or Quarto's Lua filters, sees the request and nothing of your files. It does not block network access. The image carries Jupyter kernels for Python and R, from Debian (1.14 GB).

- **Drag to move.** Drag a note or folder in the sidebar onto a folder, a note (its folder), or the empty space (the top of the shown tree). The move dialog opens with the destination filled in and lists the links it will update; Enter moves. Over moving on drop: a move rewrites links across the vault and has no undo, so a misdrop should cost one Escape.

### Changed

- **HTML comments draw muted in live mode**, markers included. They stay source, editable in place.

- **q2 is linked in.** q2's crates are not on crates.io, so `quarto-core`, `pampa` and `tree-sitter-qmd` are git dependencies pinned to a q2 commit (`febe348`) and bumped by hand. Three workarounds come with them, rechecked on each bump: the `runtimelib` and `jupyter-protocol` patches, `jupyter-protocol` 2.0.0 held in the lockfile, and `vendor/quarto-system-runtime` with a wasm pin relaxed. The release binary grows from 43 MB to 150 MB (132 MB stripped), and a clean release build from 3.5 to 9 minutes. The state before the merge is branch `base`.

- **gpui-kit 0.13.** Up from 0.11 (gpui-pre 0.3.16). Windows now open asynchronously, so a window that fails to open is logged, and katib quits only if no other window is open.

- **Notes are labelled by file name.** The tree, tabs, breadcrumb, title bar, command palette, backlinks and overview show a note's file name, or a folder page's folder name, in place of its title. A renamed `Ideas.md` with `# Ideas` kept showing "Ideas", while the rename dialog and links used the file name. Over renaming the file when the heading changes: that would rewrite links across the vault on every heading edit. The palette shows a differing title beside the id, and still matches it. The tree sorts by name.

- **Wiki links by file name.** Link completion, task promotion and agent instructions write `[[file name]]`, not `[[Title]]`; a title link broke when its heading was edited. Resolution tries the file name before the title, so a new link is not taken by another note's title. A file name shared by several notes still gives way to a unique title, so existing `[[Title]]` links keep resolving.

- **A rename retitles a note titled by its old name.** When the title (front matter `title`, else the first level-one heading) equals the old file name, a move sets it to the new one; LSP renames too. Any other title is left alone. The move dialog's preview says so.

- **Code under the caret is highlighted.** In live mode, the fenced code block holding the caret shows its fence lines as source and its body as an editable, highlighted code block. It used to turn into plain lines in the body font. Over colouring those lines: that needs syntect as a direct dependency, and gpui-kit's text marks have no foreground colour. Unchanged code blocks also keep their highlights across edits, so typing re-highlights none of them.

### Security

- serde_json 1.0.157 fixes RUSTSEC-2026-0649, -0650 and -0659. quick-xml 0.38 and 0.39 (RUSTSEC-2026-0194, -0195) remain: typst's citationberg and q2's quarto-xml pin them.

## 0.2.0

### Added

- **Note management.** Create, rename, move and delete notes, and rename or move folders, from the tree's context menu or the palette. A move rewrites every link to the moved notes, including reference-style definitions, and rebases the moved notes' own relative links. Delete moves the note to `.katib/trash/`. "New folder..." creates a folder with its page, `README.md`, since git keeps no empty folder and the tree lists notes.

- **Attachments.** Paste or drop images and files, or use "Attach file...". Files are stored under `attachments/<hash>/` named by SHA-256, so the same bytes are stored once; files over 50 MB are refused. "Remove unused attachments..." moves unlinked files to the trash. Remote images are not fetched, so reading a note tells no server.

- **Git LFS backend.** With `[objects] backend = "lfs"`, attachments are committed as LFS pointers. Sync fast-forwards with `GIT_LFS_SKIP_SMUDGE=1` and then runs `git lfs pull`, so an unreachable LFS server delays attachments but not notes. Turning LFS on moves already-committed attachments to LFS on the next commit, without rewriting history. Sync stays off if git-lfs is missing, rather than committing attachments as plain files.

- **Folder pages.** A folder's `README.md` is its page, and folder links reach it as GitHub renders them; the rules are in [design.md section 7](docs/dev/design.md#7-links-and-the-index). In the tree, clicking a folder opens its page, which is not listed as a child. The folder's menu creates, renames or deletes the page. A link that matched a note by title or file name, such as `[[folder]]` reaching `other/folder.md`, moves to the page once `folder/README.md` exists.

- **Tables and front matter in live mode.** GFM tables draw as grids, with links and emphasis in cells. Front matter is hidden until the caret enters it; Up from the first line reaches it. In a table, write a wiki link label as `[[Page\|label]]`, since a bare `|` splits the cell; links read and moves keep that form.

- **Export with Quarto.** "Export note..." renders the open note to HTML, PDF, Word, EPUB or GitHub markdown in `.katib/out/`, and opens it. Code cells are shown, not run, so neither R nor Python is needed. "Run and export note..." runs them first, in the note's folder. Running is a separate command, not a default, because synced notes can carry other people's code. Links to other notes become their label, since a single file has nowhere for them to go. The note's front matter reaches Quarto, so options such as `format: typst: toc: true` and `bibliography:` apply. Files the front matter names are copied along with it. In front matter, `${VAULT}` is the vault root and `${HOME}` your home folder, as in `reference-doc: ${VAULT}/templates/house.docx`; templates in the vault sync with it. Other names are refused rather than read from the environment, since a synced note could otherwise copy a secret into a document you share. Vault-wide defaults go in `.katib/quarto.yml`, which is committed with the vault; a note's front matter overrides them. Needs [Quarto](https://quarto.org) on PATH.

- **Export for GitHub.** `katib export <vault> <dest>`, or "Export vault for GitHub...", writes a copy of the vault with wiki links as relative markdown links, which GitHub's file view renders. `--wiki`, or "Export vault as GitHub wiki...", writes it for a GitHub wiki instead: notes at the top level under unique page names, since wiki page URLs ignore folders. A vault with no root README gets a generated `Home` page that lists every note. Front matter, which a wiki shows as text, is dropped; its `title` becomes the heading. Links that match no single note are left as text and listed. The destination must be empty, or a git work tree with nothing uncommitted, whose files are replaced; so a wiki clone can be exported into, then committed. Rules: [docs/dev/github-export.md](docs/dev/github-export.md).

- **Open a vault without a path.** `katib` alone opens the last vault this machine used, or asks for a folder; "Open Vault..." in the File menu switches to another. The last vault is kept in the machine's config folder, not the vault, since a path from one machine means nothing on another.

- **Agent panel.** cmd-shift-a opens a conversation beside the note with katib's built-in agent, which reads, searches and edits the vault through the same tools as `katib mcp`. Each prompt carries the open note's id, so "this note" needs no naming. "Ask agent about selection" (cmd-shift-l, or right-click in live mode) quotes the selection into the input, headed by its note and line numbers, for you to add the question. Provider, model and keys are kept per machine, not in the vault, since keys must not be committed.

- **Outside agents over ACP.** Settings, Agent runs Claude Code, Gemini CLI, minima or a custom command in the panel instead, over the Agent Client Protocol. katib answers its file requests inside the vault only and offers it `katib mcp`; the agent's own tools can still reach outside the vault.

- **MCP server.** `katib mcp <vault>` serves the vault over the Model Context Protocol's stdio transport, for agents outside katib: list, read, search, backlinks, write, edit, move and delete. Replacing or deleting a note requires reading it first and fails if it changed since, so an agent never overwrites an edit it has not seen. Moves exclude a sync cycle across processes through a lock file in `.katib/cache/`, so a commit never holds half a move. The server does not commit; the window's sync does.

- **LSP server.** `katib lsp [vault]` gives other editors wiki link completion, go to definition, broken links as diagnostics, and rename as a move that rewrites every link to the note. Rename sends the edits and the file rename for the editor to apply, rather than writing files under its open buffers. It is refused while a note it would rewrite has unsaved changes, since its edits are computed from the files.

- **Move preview.** The rename dialog lists the notes a move will rewrite, or why it would be refused, as you type.

- **Tabs.** One tab per open note, each with its own autosave and back/forward history (ctrl-- and ctrl-shift-- on macOS, alt-left and alt-right elsewhere). The first tab is a fixed overview.

- **Overview.** Recent changes with the last commit's author, tasks, and link stats: most-linked notes, orphans, dead ends, tags, and the broken link count.

- **Sidebar buttons.** Over the note tree: new note, new folder, sort order (title A to Z or Z to A, modified new to old or old to new; folders stay first, by name), auto-reveal of the open note, and collapse all. Right-click the sidebar's empty space for a new note or folder. The sort order and auto-reveal last until the window closes. With auto-reveal off, the tree highlights the open note only if its row is visible, and never opens a folder to show it.

- **Folder hoisting.** "Hoist folder" in a folder's menu shows only that folder's contents in the tree. While hoisted, an unhoist button over the tree and "Unhoist" in the sidebar's right-click menus show the whole vault again. While hoisted, the new note and new folder buttons create in that folder, and notes outside it are not revealed. The hoist follows a moved folder, ends when the folder goes, and lasts until the window closes.

- **Breadcrumbs.** A trail over the note names its vault, folders and title. Click a folder to hoist it, or the vault to show everything; the hoisted folder's crumb is highlighted. Folder crumbs hoist rather than open the folder's page, since every folder can be hoisted but not every folder has a page.

- **Live mode editing keys.** Word move, select and delete (alt on macOS, ctrl elsewhere), document start and end, shift to select to line start or end, double-click for a word and triple-click for a line, page up and page down. Enter in a list item starts the next one, counting numbers up and unticking a task box; Enter in an empty item ends the list. Not inside a code fence.

- **Find in live mode.** cmd-f (ctrl-f) opens a find bar over the note, ignoring case. Enter and shift-Enter step through the matches; Escape returns to the text at the selected one. Raw mode keeps gpui-kit's own find panel on the same key.

- **Link completion.** Typing after `[[` offers notes by title or path, in both live and raw mode.

- **Broken links.** "Broken links..." lists links that reach no note or file, several notes, or outside the vault, with close matches to retarget each and "Create" for a missing note.

- **Tasks.** Checklist items (`- [ ] text`, optional `due:YYYY-MM-DD`) and task notes (front matter `type: task` with `status`, `priority`, `due`), listed together, open first, by due date. Items tick from the list or by clicking the checkbox in live mode; "Promote" turns an item into a task note.

- **Tags.** Front matter `tags`, matched ignoring case. Type `#` in the palette to list tags, `#name` for the notes carrying one; "Edit tags..." rewrites the field. Inline `#tag` is not read, since it collides with headings and issue numbers.

- **Daily notes.** A calendar in the toolbar opens or creates `<journal folder>/YYYY-MM-DD.md`; cmd-shift-d opens today's.

- **Settings.** Sync, the attachment backend and the journal folder, written to `.katib/config.toml` with its comments kept, so every clone shares them.

- **Window chrome.** A title bar holding the toolbar on every platform, a status bar (save state, words, tags, sync), native menus on macOS and an in-window menu bar on Windows and Linux. Palette commands show their key bindings.

### Changed

- Search weights a match in the title (10) over a heading or tag (5) over body text (1). The index schema is now version 4; each vault's index rebuilds on first open.

- `.katib/config.toml` is read in one place, `katib_core::config`. An unknown backend value is reported, not guessed at.

- Live mode re-parses a note only when its text changes or the caret enters another block. Before, every frame re-parsed the whole note, scrolling included: 1.6 ms for 32 KiB in a release build.

- Dev builds optimize dependencies (`opt-level = 2`), as unoptimized GPUI made `make run` jitter. Workspace crates stay unoptimized. The first dev build takes longer.

### Fixed

- The overview's status bar named cmd-p on every platform; it now shows the bound key, ctrl-p off macOS.

- Settings said every setting syncs with the vault. Agent settings stay on the machine, and the Agent page now says so.

- An index that could not be read or updated was reported only on stderr, so search and backlinks went stale without notice. The status bar now shows the error until an index sync succeeds.

- A push rejected on every cycle made sync retry about twice a second, with no limit. That happens when fetch and push reach different remotes, for example with a `pushurl` set. Sync now retries a rejected push at once up to 3 times in a row, then backs off as it does offline, and the status bar says so.

- After a folder move, the sidebar kept expansion state for the old path, and a folder that later reappeared at that path opened expanded. Expansion now follows the move, and state for vanished folders is dropped.

## 0.1.0 (4f9e4e4)

First version: the live and raw markdown editor, the SQLite index with backlinks and full-text search, the palette, the folder tree, guarded atomic saves with draft recovery, and opt-in git sync with in-memory merges and a conflict dialog.
