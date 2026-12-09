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

## Plot
In R, with base graphics:

```{r}
#| echo: false
# Load the built-in mtcars dataset
data(mtcars)

# Create a scatter plot of Weight vs. Miles Per Gallon
plot(
  x = mtcars$wt,
  y = mtcars$mpg,
  main = "Car Weight vs. Fuel Efficiency",
  xlab = "Weight (1,000 lbs)",
  ylab = "Miles Per Gallon (MPG)",
  pch = 19,          # Solid circle points
  col = "steelblue"  # Point color
)

# Add a simple linear regression trendline
abline(lm(mpg ~ wt, data = mtcars), col = "darkred", lwd = 2)
```
