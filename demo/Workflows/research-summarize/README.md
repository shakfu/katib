---
title: "Research: <% topic %>"
params:
  topic: ~
  audience: a reader new to it
workflow:
  order: [Outline, Pages, Overview, Sources]
  pages:
    from: Outline
    max: 8
    words: 1000
    turns: 30
  models:
    steps: strong
    pages: fast
  budget: 3
---

## Overview

::: {.content-hidden}
Read each page listed in "Pages". Write a 300-word overview of <% topic %> for <% audience %>. Say what the pages agree on and where they differ, and link each page as `[[id|Title]]` where it adds detail.
:::

## Outline

::: {.content-hidden}
Plan a wiki on <% topic %>. Search the vault and the web enough to know its main parts. Then list up to <% max %> pages:

- one per line, as `- [[slug|Title]]: scope`
- scope: one sentence on what the page covers
- no two pages overlap
- nothing after the list
:::

## Pages

::: {.content-hidden}
Write the page "<% page %>": <% scope %>. Search the vault and the web, and fetch the most authoritative pages. About <% words %> words, under ## subheadings, for a reader who knows the overview. Cite each claim with a link to its note or web page.
:::

## Sources

::: {.content-hidden}
Read each page listed in "Pages". List every web page and note they cite, once each, grouped by page: a `[[link]]` for a note, a markdown link for a web page.
:::
