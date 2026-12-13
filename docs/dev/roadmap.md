# katib roadmap

Direction as of 2026-12-10. Not a schedule.

## Base application

One cross-platform desktop app with three parts:

- An md/qmd wiki: notes as files, wiki links, backlinks, tasks, search.

- Built-in agent features: the agent panel, ACP agents, `katib mcp`, and workflows ([workflows.md](workflows.md), proposed).

- Built-in Quarto: q2 renders in-process for live mode and export, with nothing installed.

In-process q2 is the main differentiator. Without it, katib competes with Obsidian as a plain notes app.

Users are both advanced and non-technical. How one app serves both is open.

Git is the first sync method, not a requirement. Only `app/sync.rs` and `app/overview.rs` use `katib_sync`; keep it that way, so another method can replace it.

## Collaboration server

Future, not built. Planned features:

- User authentication.

- Budgets on agent use. Each provider takes a `base_url`, so a gateway can meter it.

- Finer access to the compute service: tokens and catalogs per user or role.

- Pre-designed templates.

- Shared wikis.

### Published wikis

Example: a company policy wiki.

- Each policy has an owner, who checks it out, edits it and publishes it.

- Readers see a read-only rendered site.

- Every published state is versioned.

Open, for the server design: owner checks versus locks (`git lfs lock` exists), an approval step before publishing, an `effective:` date apart from the publish date, and whose compute rights produce published outputs.

## Constraints on the base app

- A vault must not depend on one machine's local state.

- Rendering and export stay in `katib-core`, callable without the window, so the server can reuse them.

- Commits name a host, not a user. The server will need a user identity.

## Similar Directions

q2 at the pinned commit (`febe348`) ships Quarto Hub (`hub-client/`): a collaborative browser editor that renders with q2 compiled to WASM, and an offline local editor build. Posit is both katib's upstream and a competitor in collaboration.
