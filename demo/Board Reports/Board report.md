---
title: Board report
---

# Board report

Figures for the board meeting. With `make stub` running and a `[compute]` url in `.katib/config.toml`, each cell below shows as a table; without them, it shows its code. `#| echo: false` hides a cell's code once it has a table; click the table to edit the cell.

```{python}
x = 100
class Person:
    def talk(self, id):
        print(id)
p = Person()
p.talk(x)
```


```{python}
#| include: false
from acme_reports import company
```

## Profit and loss

```{python}
#| echo: false
company.profitloss(year=2026)
```

Compared with last year:

```{python}
#| echo: false
company.profitloss(year=2025)
```

## Fuel economy

```{python}
#| echo: false
from plotnine import *
from plotnine.data import mpg

(
    ggplot(mpg, aes("cty", "hwy"))
    + geom_point(mapping=aes(colour="displ"))
    + geom_smooth(method="lm", color="blue")
    + scale_color_continuous(cmap_name="viridis")
    + facet_grid("year ~ drv")
    + coord_fixed()
    + theme_minimal()
    + theme(panel_grid_minor=element_blank())
)
```

## Grand touring cars

```{python}
from great_tables import GT
from great_tables.data import gtcars

cars = gtcars[["mfr", "model", "year", "hp", "mpg_c", "msrp"]].head(8)
(
    GT(cars, rowname_col="model", groupname_col="mfr")
    .tab_header(title="Grand touring cars", subtitle="Power, economy and price")
    .fmt_integer(columns="hp")
    .fmt_currency(columns="msrp", decimals=0)
    .cols_label(year="Year", hp="Horsepower", mpg_c="City MPG", msrp="Price")
    .tab_source_note("Source: the gtcars data in great_tables")
)
```
