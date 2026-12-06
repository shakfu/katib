"""stub.py functions with no I/O beyond imports and the file system."""

import ast
import base64
import textwrap

import pytest

import stub
from stub import Refused


def param(name, type="str", choices=()):
    return {"name": name, "label": name, "type": type, "default": None, "choices": list(choices)}


PARAMS = [param("year", "int", [2025, 2026]), param("unit", "str", ["k", "m"]),
          param("rate", "float"), param("detail", "bool")]


# Cells.

@pytest.mark.parametrize("cell, source", [
    ({"source": ["a\n", "b"]}, "a\nb"),
    ({"source": "a"}, "a"),
    ({}, ""),
])
def test_cell_source(cell, source):
    assert stub.cell_source(cell) == source


def test_cell_language_defaults_to_python():
    assert stub.cell_language({}) == "python"
    assert stub.cell_language({"metadata": {"language": "r"}}) == "r"


# check_args.

@pytest.mark.parametrize("args", [
    [],
    [(None, 2025), (None, "m")],
    [("unit", "k"), ("year", 2026)],
    [(None, 2025), ("rate", -0.5), ("detail", True)],
    [("year", 2025.0)],  # An integral float is an int.
    [("rate", 3)],  # An int is a float.
])
def test_check_args_accepts(args):
    stub.check_args("f", PARAMS, args)


@pytest.mark.parametrize("args, message", [
    ([(None, 2025), (None, "k"), (None, 1.0), (None, True), (None, 1)], "no parameter 5"),
    ([("nope", 1)], "no parameter nope"),
    ([(None, 2025), ("year", 2026)], "year is given twice"),
    ([("year", "2025")], "year must be of type int"),
    ([("year", 2025.5)], "year must be of type int"),
    ([("year", True)], "year must be of type int"),
    ([("rate", False)], "rate must be of type float"),
    ([("detail", 1)], "detail must be of type bool"),
    ([("unit", 1)], "unit must be of type str"),
    ([("unit", None)], "unit must be of type str"),
    ([("year", 2024)], "year must be one of 2025, 2026"),
    ([("unit", "g")], "unit must be one of k, m"),
])
def test_check_args_refuses(args, message):
    with pytest.raises(Refused, match=message):
        stub.check_args("f", PARAMS, args)


def test_unknown_type_is_checked_as_str():
    stub.check_args("f", [param("x", "date")], [("x", "2026-01-01")])
    with pytest.raises(Refused):
        stub.check_args("f", [param("x", "date")], [("x", 1)])


# Python cells.

@pytest.mark.parametrize("source, value", [("1", 1), ("-1.5", -1.5), ("'a'", "a"),
                                           ("True", True), ("None", None)])
def test_python_value(source, value):
    assert stub.python_value(ast.parse(source, mode="eval").body) == value


@pytest.mark.parametrize("source", ["-True", "-'a'", "x", "[1]", "1 + 1", "f()", "--1"])
def test_python_value_refuses_non_literals(source):
    with pytest.raises(Refused, match="literals"):
        stub.python_value(ast.parse(source, mode="eval").body)


CATALOG_PY = {("acme", "company"): {"report": PARAMS}}


def check_python(source, bound=None):
    bound = {} if bound is None else bound
    stub.check_python(ast.parse(textwrap.dedent(source)), CATALOG_PY, bound)
    return bound


def test_check_python_binds_imports():
    assert check_python("from acme import company") == {"company": ("acme", "company")}
    assert check_python("from acme import company as c") == {"c": ("acme", "company")}


def test_check_python_accepts_a_query_across_cells():
    bound = check_python("from acme import company")
    check_python("company.report(2025, unit='m', detail=False)", bound)


@pytest.mark.parametrize("source, message", [
    ("from acme import other", "acme.other is not in the catalog"),
    ("from os import system", "os.system is not in the catalog"),
    ("from .acme import company", "only catalog imports"),
    ("import acme", "only catalog imports"),
    ("x = 1", "only catalog imports"),
    ("company.report", "only catalog imports"),
    ("print(1)", "calls a method of an object"),
    ("other.report()", "calls a method of an object"),
    ("company.inner.report()", "calls a method of an object"),
    ("company.delete()", "company.delete is not in the catalog"),
    ("company.report(**{'year': 2025})", "literals"),
    ("company.report(*[2025])", "literals"),
    ("company.report(year=x)", "literals"),
    ("company.report(year=2024)", "must be one of"),
    ("company.report(2025); import os", "only catalog imports"),
])
def test_check_python_refuses(source, message):
    with pytest.raises(Refused, match=message):
        check_python("from acme import company\n" + source)


# R cells.

@pytest.mark.parametrize("literal, value", [
    ("TRUE", True), ("FALSE", False), ("NULL", None), ("NA", None),
    ('"a\\"b"', 'a"b'), ("'x'", "x"),
    ("1", 1), ("-2L", -2), ("1.", 1.0), (".5", 0.5), ("1e3", 1000.0), ("1e3L", 1000.0),
])
def test_r_value(literal, value):
    got = stub.r_value(literal)
    assert got == value and type(got) is type(value)


CATALOG_R = {"acmereports": {"report": PARAMS}, "other": {"secret": []}}


def check_r(code, loaded=None):
    loaded = set() if loaded is None else loaded
    stub.check_r(textwrap.dedent(code), CATALOG_R, loaded)
    return loaded


def test_check_r_loads_libraries():
    code = """
        # comments and blank lines are skipped

        library(acmereports)
        library("other")
    """
    assert check_r(code) == {"acmereports", "other"}


@pytest.mark.parametrize("code", [
    "report()",
    "report(2025, 'm')",
    'report(unit = "k", year = 2026L)',
    "report(\n  year = 2025,\n  rate = -1.5e-1,\n  detail = TRUE\n)",
])
def test_check_r_accepts_queries(code):
    check_r(code, {"acmereports"})


def test_check_r_keeps_commas_and_equals_inside_strings():
    params = [param("label")]
    stub.check_r('f(label = "a, b = 1")', {"p": {"f": params}}, {"p"})
    with pytest.raises(Refused, match="no parameter 2"):
        stub.check_r('f("a", "b = 1")', {"p": {"f": params}}, {"p"})


@pytest.mark.parametrize("code, loaded, message", [
    ("library(base)", set(), "package base is not in the catalog"),
    ("library(acmereports)\nreport()", set(), "only library"),
    ("report(); system('x')", {"acmereports"}, "only library"),
    ("report()\nreport()", {"acmereports"}, "only library"),
    ("report(1) # note", {"acmereports"}, "only library"),
    ("report(year = x)", {"acmereports"}, "only library"),
    ("report(paste0('a'))", {"acmereports"}, "only library"),
    ("acmereports$report()", {"acmereports"}, r"acmereports\$report is not in the catalog"),
    ("acmereports::report()", {"acmereports"}, "only library"),
    ("report()", set(), "report is not a catalog function"),
    ("secret()", {"acmereports"}, "secret is not a catalog function"),
    ("report(year = 2024)", {"acmereports"}, "must be one of"),
    ("report(detail = NA)", {"acmereports"}, "must be of type bool"),
    ("", {"acmereports"}, "only library"),
])
def test_check_r_refuses(code, loaded, message):
    with pytest.raises(Refused, match=message):
        check_r(code, loaded)


# Outputs.

def msg(kind, **content):
    return {"msg_type": kind, "content": content}


def test_output_of_maps_kernel_messages():
    assert stub.output_of(msg("stream", name="stdout", text="hi")) == {
        "output_type": "stream", "name": "stdout", "text": "hi"}
    assert stub.output_of(msg("display_data", data={"text/plain": "x"})) == {
        "output_type": "display_data", "data": {"text/plain": "x"}, "metadata": {}}
    assert stub.output_of(msg("execute_result", data={}, metadata={"a": 1},
                              execution_count=3)) == {
        "output_type": "execute_result", "data": {}, "metadata": {"a": 1},
        "execution_count": 3}
    assert stub.output_of(msg("error", ename="E", evalue="v", traceback=["t"])) == {
        "output_type": "error", "ename": "E", "evalue": "v", "traceback": ["t"]}


@pytest.mark.parametrize("kind", ["status", "execute_input", "clear_output"])
def test_output_of_skips_other_messages(kind):
    assert stub.output_of(msg(kind)) is None


def test_rich():
    class Shown:
        _repr_svg_ = "<svg/>"  # Not callable: skipped.

        def _repr_markdown_(self):
            return "**x**"

        def _repr_png_(self):
            return b"\x89PNG"

        def __repr__(self):
            return "Shown()"

    assert stub.rich(1) == {"text/plain": "1"}
    assert stub.rich(Shown()) == {
        "text/plain": "Shown()", "text/markdown": "**x**",
        "image/png": base64.b64encode(b"\x89PNG").decode()}


# Catalog.

@pytest.mark.parametrize("annotation, default, type_", [
    (int, None, "int"), (bool, None, "bool"), (list, None, "str"),
    (stub.inspect.Parameter.empty, 1.5, "float"), (stub.inspect.Parameter.empty, True, "bool"),
    (stub.inspect.Parameter.empty, None, "str"), (float, 1, "float"),
])
def test_param_type(annotation, default, type_):
    assert stub.param_type(annotation, default) == type_


@pytest.mark.parametrize("value, out", [(1, 1), (1.5, 1.5), ("a", "a"), (False, False),
                                        (None, None), ([1], None), ((1,), None)])
def test_scalar(value, out):
    assert stub.scalar(value) == out


def test_methods_indexes_by_key_then_name():
    objects = [{"module": "m", "name": "o", "methods": [{"name": "f", "params": PARAMS}]}]
    assert stub.methods(objects, lambda o: (o["module"], o["name"])) == {
        ("m", "o"): {"f": PARAMS}}


def test_python_catalog_reads_public_methods_of_module_objects(tmp_path, monkeypatch):
    (tmp_path / "katib_test_catalog.py").write_text(textwrap.dedent('''
        import os

        def mark(fn):
            fn.katib = {"label": "Report", "params": {"unit": {"label": "Unit",
                                                               "choices": ["k", object()]}}}
            return fn

        class Source:
            katib_label = "Source"

            @mark
            def report(self, year: int, unit="k", *args, **kwargs):
                """First line.

                More."""

            def plain(self, rate=0.5, when=None):
                pass

            def _hidden(self):
                pass

        class Empty:
            def _hidden(self):
                pass

        source = Source()
        _private = Source()
        empty = Empty()
        number = 3
    '''))
    monkeypatch.syspath_prepend(str(tmp_path))
    assert stub.python_catalog(("katib_test_catalog",)) == [{
        "name": "source", "module": "katib_test_catalog", "language": "python",
        "label": "Source",
        "methods": [
            {"name": "plain", "label": "plain", "doc": "", "params": [
                {"name": "rate", "label": "rate", "type": "float", "default": 0.5,
                 "choices": []},
                {"name": "when", "label": "when", "type": "str", "default": None,
                 "choices": []}]},
            {"name": "report", "label": "Report", "doc": "First line.\n\nMore.", "params": [
                {"name": "year", "label": "year", "type": "int", "default": None,
                 "choices": []},
                {"name": "unit", "label": "Unit", "type": "str", "default": "k",
                 "choices": ["k"]}]},
        ],
    }]


# Rendering paths.

@pytest.mark.parametrize("rel", ["a.qmd", "sub/a.qmd", "sub/../a.qmd", "./a.qmd"])
def test_inside_accepts_paths_under_root(tmp_path, rel):
    root = tmp_path.resolve()
    assert stub.inside(root, rel) == (root / rel).resolve()


@pytest.mark.parametrize("rel", ["", None, 1, "/etc/passwd", "\\x", "C:x", "../x",
                                 "sub/../../x", ".."])
def test_inside_refuses_paths_outside_root(tmp_path, rel):
    assert stub.inside(tmp_path.resolve(), rel) is None


def test_inside_refuses_a_symlink_out(tmp_path):
    root = tmp_path / "root"
    root.mkdir()
    (root / "out").symlink_to(tmp_path)
    assert stub.inside(root.resolve(), "out/x") is None
