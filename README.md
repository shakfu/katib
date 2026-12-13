# katib

A desktop notes app with wiki links. Notes are markdown files in a folder (a vault). katib syncs the vault across machines through git.

Built in Rust on [gpui-kit](https://gpui-kit.com). Runs on macOS, Linux and Windows. Design: [docs/dev/design.md](docs/dev/design.md). Changes: [CHANGELOG.md](CHANGELOG.md).

## Principles

- Markdown files are the source of truth. The index is a cache rebuilt from them.

- The vault stays usable without katib: in another editor, with `git log`, on GitHub.

- No edit is lost to sync. A conflict is shown, never resolved silently.

- One user, several desktops. No shared editing, no phone client, no server.

## Features

### Editing

- **Live mode** (default): formatted text, tables included; markdown syntax shows only on the caret's block. Front matter is hidden until the caret enters it.

- **Raw mode**: highlighted markdown source. Switching keeps the caret position.

- **Guarded saves**: a note saves 1 s after typing stops. A save is refused if the file changed on disk since it was read.

- **Atomic writes** through a temporary file and a rename.

- **Draft recovery**: a failed or conflicting save goes to `.katib/drafts/` and is offered back on reopen.

- **External changes** reload within a second, unless the buffer has unsaved edits.

### Links and search

- `[[name]]` (the file name), `[[path#Heading|label]]`, relative markdown links, bare URLs and email addresses.

- **Backlinks** panel under each note.

- **Link completion** after `[[`, by file name, title or path. It writes the file name.

- **Broken links** list, with close matches to retarget and "Create" for a missing note.

- **Full-text search** in SQLite FTS5. A title match (weight 10) ranks above a heading or tag (5) above body text (1).

- **Command palette** to open, search, create notes and run commands.

### Notes and folders

- Create, rename, move and delete notes; rename or move folders.

- A move rewrites every link to the moved notes, including reference-style definitions, and rebases the moved notes' own relative links. The rename dialog lists the notes it will rewrite before you confirm.

- **Folder pages**: a folder's `README.md` is its page. `[[folder]]`, `[[folder/]]` and a markdown link to `folder/` open it, as on GitHub. In the tree, clicking the folder opens its page, which is not listed among the folder's notes. "Create folder page" in a folder's menu adds one.

- Buttons over the tree: new note, new folder, sort order, auto-reveal of the open note, collapse all.

- Drag a note or folder in the tree onto a folder to move it there. The move dialog opens, filled in, to confirm.

- "Hoist folder" in a folder's menu shows only that folder in the tree. A breadcrumb trail over the note links its folders; click one to hoist it.

- Delete moves the note to `.katib/trash/`.

- **Export** a note with [Quarto](https://quarto.org) to HTML, PDF, Word, EPUB or GitHub markdown. "Run and export" also runs its R or Python code cells.

- **Tabs**, each with its own autosave and back/forward history. The first tab is a fixed overview.

- **Daily notes** at `<journal folder>/YYYY-MM-DD.md`, from the toolbar calendar.

### Tasks and tags

- **Checklist items**: `- [ ] text`, with optional `due:YYYY-MM-DD`. Click the checkbox in live mode to tick it.

- **Task notes**: front matter `type: task` with `status` (open, doing, done), `priority` and `due`.

- One tasks list, open first, by due date. Overdue shows red; due within 7 days shows amber.

- "Promote" turns a checklist item into a task note.

- **Tags** from front matter `tags`, matched ignoring case. In the palette, `#` lists tags and `#name` lists tagged notes. Inline `#tag` is not read: it collides with headings and issue numbers.

### Overview

- Latest changes, with the last commit's author.

- Tasks.

- Stats: note count, broken links, most-linked notes, orphans, dead ends, tags.

### Attachments

- Paste or drop images and files, or use "Attach file...".

- Stored as `attachments/<hash prefix>/<sha256>-<name>`, so identical bytes are stored once. Files over 50 MB are refused.

- Remote images are not fetched, so reading a note contacts no server.

- "Remove unused attachments..." moves unlinked files to the trash.

- Optional **Git LFS** backend: `[objects] backend = "lfs"`. An unreachable LFS server delays attachments, not notes.

### Agent

- **Agent panel** beside the note (mod-shift-a). The built-in agent reads, searches and edits notes in the vault, and is told which note is open. Select text and press mod-shift-l, or right-click in live mode, to quote it into the prompt. Provider, model and key are set per machine in Settings, Agent.

- Or run Claude Code, Gemini CLI or another ACP agent there: see [Outside agents in the panel](#outside-agents-in-the-panel-acp).

- **Workflows**: a template note whose `##` sections each open with an instruction in a `::: {.content-hidden}` div, which renders as nothing. "Run workflow..." (Note menu, palette, or right-click a template) asks for the template's inputs, its `params:`, creates a run folder whose `README.md` is the filled-in template, and has the built-in agent fill each step unattended. Steps read the vault and the web (Exa or Brave Search: key in `$EXA_API_KEY` or `exa.key`, else `$BRAVE_API_KEY` or `brave.key`) and write only in the run folder. Running a run's README again resumes it. A page step writes one note per page an outline step links, each with a fresh agent on a cheaper model: `models: {steps: strong, pages: fast}`, mapped to models in Settings > Agent > Workflows. "Run settings" in the run dialog changes one run's folder, page limits, models and budget; the status bar shows what the run has spent. `budget: 3` stops a run before it spends more than $3, and Settings caps every run on this machine. Runs go beside the template: `Workflows/research-summarize/README.md` is a template, and `Workflows/research-summarize/261213-rust-async/` a run. Example: `demo/Workflows/research-summarize/`. Design: [docs/dev/workflows.md](docs/dev/workflows.md).

### Sync

Opt-in per vault. katib commits, fetches, merges and pushes with the `git` binary, so your SSH agent, credential helper and git config apply unchanged.

- A cycle starts after 30 s without edits, every 60 s, and on window focus.

- Merges run in memory (`git merge-tree --write-tree`). The working tree never holds conflict markers.

- **Conflicts** open a dialog: keep mine, keep theirs, or keep both.

- Offline retries back off from 60 s to 10 min. The status bar shows the sync state.

- Commits are named `katib: <hostname> <ISO 8601 time>`.

## Requirements

- Rust with edition 2024 support (1.85 or later).

- git 2.38 or later, for sync.

- git-lfs, only for the LFS backend.

- On Windows, CMake and NASM, to build aws-lc-rs, the TLS library the agent uses ([requirements](https://aws.github.io/aws-lc-rs/requirements/windows.html)).

## Usage

```sh
make run                      # opens demo/, a sample vault with sync off
make run VAULT=~/notes        # opens another vault
cargo run -p katib -- <vault> # the same, without make
cargo run -p katib            # the last vault opened, or pick one
```

A vault is any directory. Without one named, katib opens the last vault this machine used, or asks for a folder. File, Open Vault... switches to another. To sync it, make it the top level of a git repository with a remote, then turn on sync in Settings or in `.katib/config.toml`:

```toml
sync = true

[objects]
backend = "git"   # or "lfs"
```

`.katib/config.toml` is committed, so every clone shares it. `.katib/cache/`, `drafts/` and `trash/` are ignored.

### Outside agents (MCP)

`katib mcp <vault>` serves the built-in agent's tools over MCP's stdio transport: `list`, `read`, `search`, `backlinks`, `write`, `edit`, `move` and `delete`, and `run_workflow`, which runs a workflow template with this machine's model and returns the run's README. Replacing or deleting a note requires reading it first, and fails if it changed since. `delete` moves the note to `.katib/trash/`. `move` rewrites links across the vault. For Claude Code:

```sh
claude mcp add katib -- katib mcp ~/notes
```

The server writes files and does not commit them. With sync on, the window's next sync cycle commits them.

### Outside agents in the panel (ACP)

In Settings, Agent, choose Claude Code, Gemini CLI, minima or a custom command instead of the built-in agent. katib runs the command in the vault folder and speaks the [Agent Client Protocol](https://agentclientprotocol.com/protocol/) to it:

| preset | command |
|-|-|
| Claude Code | `npx -y @agentclientprotocol/claude-agent-acp` |
| Gemini CLI | `npx -y @google/gemini-cli --acp` |
| minima | `minima --acp` |

- The agent keeps its own sign-in, model and tools. Its tools can reach outside the vault.

- katib answers the agent's file requests only inside the vault, outside hidden folders. A write to a file it read through katib fails if the file changed since.

- Each session is offered `katib mcp <vault>`, so an agent with an MCP client also gets the note tools.

- A permission request shows in the transcript with the agent's options. Stop or Escape cancels it with the prompt.

An agent that needs a sign-in, such as Claude Code, needs it done once in a terminal.

### Code cells

A vault can name a compute service that runs its Python and R cells, so the machine needs neither Quarto, Python nor R:

```toml
[compute]
url = "http://127.0.0.1:8765"   # https:// for a service on another machine
```

A cell is a Quarto `{python}` or `{r}` fence. Live mode shows its highlighted code, then its outputs, and honours Quarto's `include`, `echo`, `output` and `eval` options, from `#|` lines or front matter `execute:`:

````markdown
```{python}
#| echo: false
company.profitloss(year=2026)
```
````

Moving the caret into a cell, or clicking its output, shows its source. `{.python}`, `{{python}}` and plain fences are highlighted and never run. "Export" shows each cell as live mode does, in any format including slides and PowerPoint. The access token, if the service needs one, goes in `compute.key` in the machine's config folder, as `<service url> <token>`; katib sends it only to that service.

For development: `make venv` builds a local environment with uv (Jupyter, IRkernel, the demo packages), and `make dev` runs cells with it, any cell, unchecked; `make stub` runs a stub service with demo packages, and `make image` and `make serve-image` run it in a container. Design: [docs/dev/computations.md](docs/dev/computations.md).

### Other editors (LSP)

`katib lsp [vault]` is a language server for markdown files in a vault; without a vault argument it serves the folder the editor opens. It offers:

- wiki link completion after `[[`

- go to definition on a wiki or markdown link, to the note or its heading

- broken links as warnings: no note, several notes, a missing file, or a path out of the vault

- rename on a link to a note, which moves the note and rewrites every link to it

Rename returns the edits and the file rename for the editor to apply; save the changed files afterwards. It is refused while a note it rewrites has unsaved changes, and in an editor that cannot rename files through LSP. For Helix, in `languages.toml`:

```toml
[language-server.katib]
command = "katib"
args = ["lsp"]

[[language]]
name = "markdown"
language-servers = ["katib"]
```

## Keys

`mod` is cmd on macOS and ctrl elsewhere.

| key | action |
|-|-|
| mod-p | command palette |
| mod-e | toggle live and raw mode |
| mod-f | find in note |
| mod-n | new note |
| mod-s | save |
| mod-t / mod-w | new tab / close tab |
| ctrl-tab, mod-shift-] | next tab |
| ctrl-shift-tab, mod-shift-[ | previous tab |
| ctrl-- / ctrl-shift-- (macOS), alt-left / alt-right | back / forward |
| mod-shift-d | today's daily note |
| mod-\ | toggle sidebar |
| mod-shift-b | toggle backlinks |
| mod-shift-a | toggle agent panel |
| mod-shift-l | ask the agent about the selection |
| mod-, | settings |
| mod-click on a link | follow it, or create the missing note |

## Development

```sh
make build   # cargo build --workspace
make test    # cargo test --workspace
make check   # rustfmt and clippy, warnings as errors
```

| crate | owns |
|-|-|
| `katib-core` | vault, parsing, link resolution, index, guarded writes, moves, attachments, tasks |
| `katib-editor` | the live mode editor element |
| `katib-sync` | the git sync state machine |
| `katib-lsp` | `katib lsp`: the language server, over `katib-core` |
| `katib-agent` | the built-in agent: vault tools, keys and memory, and the thread it runs on, over `minima-core`; the MCP server and the ACP client |
| `katib` | the app: window, tree, palette, tabs, dialogs |

## License

MIT. See [LICENSE](LICENSE).
