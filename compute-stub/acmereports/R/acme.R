# Made-up figures, in thousands, as compute-stub/acme_reports.py has them.
figures <- list(
  "2025" = c("Revenue" = 4120, "Cost of sales" = -2310, "Operating expenses" = -1180),
  "2026" = c("Revenue" = 4870, "Cost of sales" = -2590, "Operating expenses" = -1260)
)
cash_at <- c("2025" = 1340, "2026" = 1610)

acme_table <- function(header, rows) {
  structure(list(header = header, rows = rows), class = "acme_table")
}

# The table as markdown, which katib's live mode renders; IRkernel asks for it.
repr_markdown.acme_table <- function(obj, ...) {
  line <- function(cells) paste0("| ", paste(cells, collapse = " | "), " |")
  align <- c("---", rep("--:", length(obj$header) - 1))
  paste(c(line(obj$header), line(align), vapply(obj$rows, line, "")), collapse = "\n")
}

print.acme_table <- function(x, ...) {
  cat(repr_markdown.acme_table(x), "\n")
  invisible(x)
}

scale <- function(value, unit) {
  if (unit == "k") format(value, big.mark = ",") else formatC(value / 1000, format = "f", digits = 2)
}

profitloss <- function(year = 2026, unit = "k") {
  lines <- figures[[as.character(year)]]
  if (is.null(lines)) stop("no figures for ", year, "; years: ", paste(names(figures), collapse = ", "))
  rows <- lapply(names(lines), function(n) c(n, scale(lines[[n]], unit)))
  rows <- c(rows, list(c("**Operating profit**", paste0("**", scale(sum(lines), unit), "**"))))
  acme_table(c("", paste0(year, " (", unit, ")")), rows)
}
attr(profitloss, "katib") <- list(
  label = "Profit and loss (R)",
  doc = "Profit and loss for a year, in thousands (k) or millions (m).",
  params = list(
    year = list(label = "Year", type = "int", choices = as.integer(names(figures))),
    unit = list(label = "Unit", choices = c("k", "m"))
  )
)

cash <- function(year = 2026) {
  acme_table(c("", "Cash (k)"), list(c(as.character(year), format(cash_at[[as.character(year)]], big.mark = ","))))
}
attr(cash, "katib") <- list(
  label = "Cash position (R)",
  doc = "Cash at the end of a year, in thousands.",
  params = list(year = list(label = "Year", type = "int", choices = as.integer(names(cash_at))))
)
