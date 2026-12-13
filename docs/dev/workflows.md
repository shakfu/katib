# katib workflows

Status: built 2026-12-13, except "Rerun section" (section 10). Code: `katib_core::workflow`, `katib_agent::workflow`, `katib_agent::web`, `crates/katib/src/app/workflow.rs`. Example: `demo/Workflows/research-summarize/README.md`.

A workflow is a template note. Each run creates a folder, writes the template into its `README.md` with the inputs filled in, and has an agent fill each step. The run needs no one present.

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
topic: ~
workflow:
  order: [Outline, Pages, Overview]
  pages: {from: Outline, max: 8, words: 1000}
  models: {steps: strong, pages: fast}
---

## Overview

::: {.content-hidden}
Read the pages and sum up <% topic %> in 300 words.
:::

## Outline

::: {.content-hidden}
List 5 to 8 pages on <% topic %> as `- [[slug|Title]]: scope`.
:::

## Pages

::: {.content-hidden}
Write "<% page %>": <% scope %>. About <% words %> words.
:::
````

- A note is a template when its front matter has a `workflow:` mapping. By convention a template is its workflow folder's page, and its runs are that folder's subfolders, so the tree shows a workflow and its runs together:

  ```
  Workflows/
    research-summarize/
      README.md              the template
      261213-rust-async/
        README.md            a run
  ```

  Any note can be a template.

- `workflow:` takes `folder`, `order`, `pages` (section 4), `models` (section 5) and `budget` (section 6); another key is refused, so a misspelt key fails rather than being ignored.

- The keys of `params:` are the inputs. `~` makes one required; any other value is its default, shown filled in. A null marker, over a sentinel string such as `"<enter this>"`: a misspelt sentinel would run as literal text. A run writes the values into its own `params:`, so its README is a parameterized Quarto document ([parameters](https://quarto.org/docs/computations/parameters.html)): an R cell or `` `{r} params$topic` `` reads them when Quarto runs knitr (tested with Quarto 1.10; it needs `engine: knitr` or a code cell). q2's in-process render shows inline code unrun, but renders `{{< meta params.topic >}}`. Jupyter reads only a tagged cell, not `params:`.

- `<% name %>` is filled by katib when the run is created, because agents read the README's text, not its render; Quarto's inline code is left alone for Quarto. A `title` holding placeholders, such as `"Research: <% topic %>"`, names the run.

- `<% name %>` is replaced by an input's value, `<% date %>` by the run's date as `YYYY-MM-DD`, and `<% yymmdd %>` by it as `YYMMDD`. With a page step, `<% max %>` and `<% words %>` are its limits, so an outline can ask for as many pages as the run writes. In `folder` the value is slugged; in the body it is inserted as written. A placeholder naming nothing stays. `folder` is a path from the vault root. Without it, a run goes beside the template, in `<% yymmdd %>-<% first input %>`: in the template's folder for a folder page, else in a folder named after the template.

- Live mode hides front matter, so a template's or run's draws as a summary in its place: inputs, steps (with those left to do, for a run), pages, models, budget and spend, or the front matter's fault. Clicking it opens the YAML. Placeholders draw on a blue background.

- Placeholders are `<% name %>`, spaced: q2 reads a bare `{name}` as attribute syntax and refuses its block (Q-2-41), and reads `<%name%>` unspaced as an autolink.

- A step is a `##` section whose first block is a `::: {.content-hidden}` div, the instruction. Quarto leaves the div out of every render ([conditional content](https://quarto.org/docs/authoring/conditional.html)), so a template renders as an outline. Live mode draws it formatted and muted, so an instruction can hold lists, code and links. The index reads no links or tasks inside it, so an instruction's example `[[slug|Title]]` is no broken link.

- The div was chosen over an HTML comment, which also renders as nothing: a comment draws as raw source in live mode, cannot be formatted, and is replaced by the step's output, so a run loses its instructions.

- `order` lists the steps in run order; a step left out of it is an error. Without `order`, steps run in document order. A document's reading order (summary first) is often not its dependency order.

## 3. A run

"Run workflow..." (palette, Note menu, right-click menu) on a template, or the `run_workflow` tool of `katib mcp`:

1. Ask for the inputs, defaults filled in. Refuse a required one left empty. "Run settings", folded by default, changes this run's folder, page limits and models (section 3.1).

2. Create the folder. If it exists, add `-2`, `-3`, ... rather than reuse it.

3. Write `README.md`: the template with its inputs filled in, `workflow:` replaced by `run: {template, date, order}`, and a first line `Run of [[<template id>]] on <date>.` The link is in the body because the index reads no links in front matter; it lists every run in the template's backlinks panel.

4. For each step in `order`, start a fresh agent, or one per page for a page step (section 4). Its prompt is the instruction, the README as it stands, and the folder's path. Its final reply goes below the instruction, which stays: each run keeps the instructions it ran with.

5. Return the README's text (MCP), or open it and show progress in the status bar (window).

The status bar shows what the run has spent so far, and the final notification the total. A turn is priced by the provider's reported cost, else by the model's listed price; a model with neither adds tokens only. `run_workflow` reports the same in its reply.

A step with nothing after its instruction is not done. "Run workflow..." on a run's README fills only those steps, so a failed or cancelled run resumes where it stopped. A run keeps its `order`, so it resumes without its template.

### 3.1 Run settings

| setting | template key |
|-|-|
| Folder | `folder` |
| Max pages, Words per page, Turns per page | `pages.max`, `pages.words`, `pages.turns` |
| Steps model, Pages model | `models.steps`, `models.pages` |
| Budget, USD | `budget` |

- Each is checked as its template key is, and lands in the run's `run:`. The template is unchanged.

- `order` and `pages.from`/`pages.step` are not offered: they define the steps, so changing them is editing the template.

- A model field lists this machine's provider's models, so a run can only name a model the provider offers. It shows the role's model first; left as is, `run:` keeps the role.

- `run_workflow` takes the same as `settings: {folder, max_pages, words, turns, steps_model, pages_model, budget}`; a model is `strong`, `fast` or an id.

## 4. Pages

A page step turns one step into a wiki: a note per page, each written by its own agent.

| key | default | does |
|-|-|-|
| `from` | required | the step whose wiki links name the pages; it must run first |
| `step` | `Pages` | the step that writes them |
| `max` | 8 | pages beyond it are dropped, their outline links left as plain titles (1 to 50) |
| `words` | 1000 | the value of `<% words %>` (50 to 20000) |
| `turns` | 30 | each page agent's turn limit (1 to 200) |

- A page is a wiki link in the `from` section with no `/` in its target. Its id is `<run folder>/<slug>`. Its title is the link's label, else its target. Its scope is the text after the link on its line, `<% scope %>`.

- The runner rewrites those links to `[[<id>|<title>]]`, so the outline links the pages.

- Each page agent gets the step's instruction with `<% page %>`, `<% scope %>` and `<% words %>` filled in, the other pages to link, and the README. Its reply, under `# <title>`, becomes the page's note.

- The step's section becomes the list of pages. A page whose note exists is skipped, so a run resumes per page.

- One agent per page keeps each context to one scope. One agent writing every page would carry all of them in its context, and its pages would shrink as it ran out of turns.

## 5. Models

`models: {steps, pages}` names a role for the ordinary steps and for the page agents. A role is `strong` or `fast`; the defaults are `strong` and `fast`.

- A template names roles only, and refuses a model id: a synced template runs on any machine, and each machine maps the roles to its own provider's models. Model ids differ between providers (`claude-opus-5-5` on Anthropic, `anthropic/claude-opus-5-5` on OpenRouter), so an id would tie a template to one.

- A run names ids. When it starts, the runner replaces each role in `run:` with the model id it resolved to, so a resume runs on the same models after Settings change, and the README records what wrote it.

- Settings > Agent > Workflows sets each role's model for the chosen provider. Unset, Anthropic's are `claude-opus-5-5` and `claude-haiku-5-5`; other providers use the agent's model for both.

- The strong model plans and sums up, the cheap one does the many page reads. Fetched pages are most of the tokens, and they go to the page agents.

## 6. Budget

`budget: 3` caps a run at $3. Settings > Agent > Workflows > "Budget cap" caps every run on this machine; a run stops at the lower of the two.

- The cap holds whatever a template or a `run_workflow` caller asks. A template's budget is its author's estimate, and the author may be someone else: a synced template, or an outside agent over MCP.

- Each request is granted only the output tokens the money left pays for, at the model's listed rates (minima-core's `Budget`, joined to each agent). So a run stops before it overspends, not one turn after. A grant under 1024 tokens stops it: no reply would fit.

- A budget needs a listed price. A run with a budget or cap on a model without one is refused before it starts.

- After each agent, the runner records `spent` in `run:`. A resume counts it. A run stopped by its budget resumes once `budget` in its `run:` is raised; the cap still holds.

- The model is told the budget and what is left, so it can stop searching sooner.

## 7. Tools

| tool | does |
|-|-|
| `list`, `read`, `search`, `backlinks` | as in the agent panel, over the whole vault |
| `write`, `edit` | as in the agent panel, inside the run folder only |
| `web_search` | queries Exa or Brave Search; returns titles, URLs, and highlights (Exa) or a snippet (Brave) |
| `fetch` | GETs a URL; returns HTML as markdown, other text as is |
| `save` | writes a download (`url`) or text (`content`) into the run folder; never replaces a file |

- `move` and `delete` are not offered: a move rewrites links across the vault, outside the run folder.

- The search key is machine-local, as model keys are: `$EXA_API_KEY` or `exa.key`, else `$BRAVE_API_KEY` or `brave.key`, in katib's config folder. Exa comes first: it ranked official sources higher in third-party tests, which suits research steps; Brave is cheaper and suits news. Settings > Agent > Workflows names the engine found.

- Exa results carry highlights, not whole pages, so a step's context stays small; `fetch` reads a page whole. The request caps highlights at 800 characters (`maxCharacters`), yet a live search on 2026-12-13 returned up to 1,400 per result: 8 results add about 10 KB to the context.

- A step runs on the built-in agent's provider and model, even when the agent panel uses an outside agent: an outside agent's own tools reach outside the vault (design.md 8.1), so the folder limit could not hold.

## 8. Unattended runs and fetched text

The run asks no one, and fetched pages can carry instructions. So:

- The README and the pages are written only by the runner. A step's tools cannot write them.

- `fetch` and `save` connect only to public addresses: each redirect hop is resolved, checked, and pinned for its connection, so a DNS answer cannot change between the check and the connect.

- Search results and fetched text reach the model between markers that call them data, not instructions. The closing marker is escaped inside the text.

- Running a template is an explicit command, as "Run and export" is: a synced template carries another person's instructions.

## 9. Edits during a run

Before writing a step, the runner reads the README again. If the user filled that section meanwhile, the step's reply is dropped. If the file changes between that read and the guarded write, the runner tries once more, then stops; running the workflow again resumes.

## 10. Open

- **Rerun section.** Not built. It would clear the output below one step's instruction, which the run keeps, and run that step.

- **Template versions.** A run links the template as it is now, not as it was. Recording the template's last commit in `run:` would fix that.

- **Search spend.** The budget counts model tokens only. Exa and Brave bill per query, outside it.

- **Splitting the command.** "New note from template" (inputs and folder) and "Fill empty sections" (the agent) could be two commands. Each would work alone; the cost is a second command.
