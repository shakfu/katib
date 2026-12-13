# katib workflows

Status: proposed 2026-12-13. Nothing here is built.

A workflow is a note in `workflows/` that serves as a template. Each run creates a folder, writes the template into its `README.md` with the inputs filled in, and has the agent fill each section. The run needs no one present.

## 1. Goals

- Run a multi-step agent task the same way each time: the same steps, the same order, the same instructions.

- Keep each run's product in the vault, where search, backlinks and sync already work.

- Return the README's text to a caller of `katib mcp`.

Non-goals:

- Branching and loops. Steps run in a fixed order. Lua (already linked through q2's `pampa`) is the candidate if a real workflow needs them.

- Repeatable model output. The run fixes the steps and their inputs, not the replies.

- A run log beyond the folder. The folder and git history are the record.

## 2. The template

````markdown
---
title: ~
topic: ~
workflow:
  folder: research/{date}-{topic}
  order: [Research Findings, Sources, Summary]
---

## Summary

<!-- Summarize "Research Findings" in under 150 words. -->

## Research Findings

<!-- Search the web and the vault for {topic}. Save each page you cite to the folder. Quote and link each source. -->

## Sources

<!-- List every source cited above: a [[link]] for a note, the URL and saved file for a page. -->
````

- A note is a template when its front matter has a `workflow:` mapping. Templates live in the visible `workflows/` folder, so they are edited, searched and linked like any note.

- A top-level front matter key whose value is null (`~` or empty) is an input. The run asks for each one. A null marker, over a sentinel string such as `"<enter this>"`: a misspelt sentinel would run as literal text.

- `{name}` in `folder` or in an instruction is replaced by an input's value. `{date}` is the run's date, `YYYY-MM-DD`. A value is slugged in `folder` and inserted as written in instructions.

- Each `##` section is a step. Its HTML comment is the instruction. Quarto does not show comments in rendered output, so a template renders as an outline.

- `order` lists the sections in run order. Without it, they run in document order. An explicit order is needed because a document's reading order (summary first) is not its dependency order.

## 3. A run

"Run workflow..." in the palette, or the `run_workflow` tool of `katib mcp`:

1. Ask for the inputs. Refuse an empty value.

2. Create the folder. If the path exists, add `-2`, `-3`, ... rather than reuse it.

3. Write `README.md`: the template with inputs filled, `workflow:` replaced by `template: "[[workflows/<name>]]"` and `run: <date>`. The link lists every run in the template's backlinks panel.

4. For each section in `order`, start a fresh `Agent` (`minima_core::Agent::new`). Its prompt is the instruction, the README's current text and the folder's path. Its reply replaces the comment.

5. Return the README's text and path.

A section still holding its instruction comment is not done. Running a folder's README again fills only those sections, so a failed run resumes where it stopped. "Rerun section" puts the template's comment back in one section and runs it.

## 4. Tools

A run's agent has the vault tools (section 8.1 of design.md), plus three new ones:

| tool | does |
|-|-|
| `web_search` | queries a search API; returns titles, URLs and snippets |
| `fetch` | GETs a URL; returns the page as markdown text |
| `save` | writes a file of any type into the run folder, such as a fetched page or an image |

- `save` is separate from `write`, which takes a note id and so writes markdown only.

- The search API's key is machine-local, as model keys are (design.md 8.1).

- `fetch` connects only to public addresses, checked at connect time. Without the check, a page could direct the agent to a LAN or loopback service.

## 5. Unattended runs and fetched text

The run asks no one, and fetched pages are untrusted text that can instruct the agent. So, during a run:

- `write`, `edit`, `move`, `delete` and `save` act only inside the run folder. Reads and searches cover the whole vault.

- Fetched text reaches the model wrapped and marked as untrusted data.

- Running a template is an explicit command, as "Run and export" is: a synced template carries another person's instructions.

Workflows run on the built-in agent only. An outside ACP agent's own tools reach outside the vault (design.md 8.1), so the folder limit could not hold.

## 6. Edits during a run

The user may edit the README while a step runs. The step's write is then refused, as any stale save is. The step re-reads the README and retries once; a second refusal stops the run, which a later run resumes (section 3).

## 7. Open

- **The search API.** Proposed: Brave Search API, which returns results without page text and so leaves content to `fetch`. Tavily and Exa charge more to include page text. The alternative is a model provider's own web search, which needs no search key but a change to minima-core's wire formats; it works only on providers that offer it, and its results bypass katib's tool policy (section 5).

- **Template versions.** A run links the template as it is now, not as it was. Recording the template's last commit in `run:` would fix that, if needed.

- **Broken links in templates.** An instruction holding `[[{topic}]]` lists as a broken link. `workflows/` may need excluding from that list.

- **Live mode and comments.** Live mode draws an HTML comment as its source lines (`md::Kind::Other` has no formatted form in `katib-editor/src/project.rs`), so an unfilled step shows its instruction. That marks pending steps; drawing comments dimmed is optional polish.

- **Splitting the command.** "New note from template" (inputs and folder) and "Fill empty sections" (the agent) could be two commands. Each would work alone; the cost is a second command.
