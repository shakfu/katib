---
title: Board report (R)
---

# Board report (R)

The same figures from an R package. R cells need the compute image (`make image`, `make serve-image`); `make stub` without Jupyter runs Python only.

```{r}
#| include: false
library(acmereports)
```

## Profit and loss

```{r}
#| echo: false
profitloss(year = 2026, unit = "m")
```

