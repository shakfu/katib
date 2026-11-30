---
title: Board report
---

# Board report

Figures for the board meeting. With `make stub` running and a `[compute]` url in `.katib/config.toml`, the cell below shows as a table; without them, it shows its code. Note, Insert Query... adds another; click a table to change its year.

```{python}
#| include: false
from acme_reports import company
```

## Profit and loss

```{python}
company.profitloss(year=2026)
```

Compared with last year:

```{python}
company.profitloss(year=2025)
```
