"""A demo query package for the compute stub: made-up figures for one company."""

_FIGURES = {
    2025: {"Revenue": 4_120, "Cost of sales": -2_310, "Operating expenses": -1_180},
    2026: {"Revenue": 4_870, "Cost of sales": -2_590, "Operating expenses": -1_260},
}

_CASH = {2025: 1_340, 2026: 1_610}


def query(label, **params):
    """Labels and choices for the catalog katib's wizard shows."""

    def mark(fn):
        fn.katib = {"label": label, "params": params}
        return fn

    return mark


class Table:
    """Rows drawn as a markdown table, which katib's live mode renders."""

    def __init__(self, header, rows):
        self.header = header
        self.rows = rows

    def _repr_markdown_(self):
        align = ["---"] + ["--:"] * (len(self.header) - 1)
        lines = [self.header, align] + self.rows
        return "\n".join("| " + " | ".join(str(c) for c in line) + " |" for line in lines)

    def __repr__(self):
        return f"<Table {len(self.rows)} rows>"


def _scale(value, unit):
    return f"{value:,}" if unit == "k" else f"{value / 1000:,.2f}"


class Company:
    katib_label = "Company"

    @query("Profit and loss", year={"label": "Year", "choices": sorted(_FIGURES)},
           unit={"label": "Unit", "choices": ["k", "m"]})
    def profitloss(self, year: int = 2026, unit: str = "k"):
        """Profit and loss for a year, in thousands (k) or millions (m)."""
        if year not in _FIGURES:
            raise ValueError(f"no figures for {year}; years: {sorted(_FIGURES)}")
        lines = _FIGURES[year]
        rows = [[name, _scale(value, unit)] for name, value in lines.items()]
        rows.append(["**Operating profit**", f"**{_scale(sum(lines.values()), unit)}**"])
        return Table(["", f"{year} ({unit})"], rows)

    @query("Cash position", year={"label": "Year", "choices": sorted(_CASH)})
    def cash(self, year: int = 2026):
        """Cash at the end of a year, in thousands."""
        return Table(["", "Cash (k)"], [[str(year), f"{_CASH[year]:,}"]])


company = Company()
