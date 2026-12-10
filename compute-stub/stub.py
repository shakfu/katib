"""A stub compute service for katib development (docs/dev/computations.md).

Serves POST /v1/run: takes an ipynb, runs its code cells, returns it with
outputs. Each cell's `metadata.language` is `python` (the default) or `r`;
each language runs in its own Jupyter kernel, in document order. Without
`jupyter_client`, Python cells run with `exec` in this process and R cells in
one `Rscript` process per request; without either, R cells are refused with 501.

Serves GET /v1/catalog: the public objects of the allowed Python modules and
their public methods, read with `inspect`, and the exported functions of the
allowed R packages, read with `Rscript`. A Python method's `katib` attribute,
or an R function's `katib` attribute, adds labels and per-parameter choices.

Serves POST /v1/render: a staged note and its files as JSON, rendered with the
`quarto` on PATH, with `--no-execute`, to the file returned. Quarto still runs
Lua filters and shortcodes a note's front matter names; a shared service must
run it in a sandbox, such as the container in this folder.

The catalog is the allowlist (catalog-only mode). A setup cell may import
only catalog objects (`from module import name`) or load catalog packages
(`library(pkg)`); a query may call only a catalog method, with literal
arguments that name catalog parameters, have their types, and are among
their choices. Anything else is refused with 403 before any kernel starts, so
a synced note can choose arguments but no code.

    python3 compute-stub/stub.py [--host 127.0.0.1] [--port 8765]
        [--allow acme_reports] [--allow-r acmereports] [--path DIR] [--dev]

`--dev` is for writing query packages on this machine: any cell runs, with
no check, and packages under `--path` (and beside this script) are read again
on every request. It listens on loopback only, and exits when its standard
input closes, so a katib that started it takes it down when it quits.
Standard output holds one line, `KATIB_COMPUTE_URL=<url>`; the rest goes to
standard error. `--port 0` picks a free port.

Set KATIB_COMPUTE_TOKEN to require `Authorization: Bearer <token>`.
"""

import argparse
import ast
import base64
import contextlib
import functools
import hmac
import importlib
import inspect
import io
import json
import os
import re
import shutil
import threading
import subprocess
import sys
import tempfile
import traceback
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

HERE = Path(__file__).resolve().parent
MAX_BODY = 4 << 20
MAX_RENDER_BODY = 200 << 20
RENDER_TIMEOUT = 120
CELL_TIMEOUT = 120
FORMATS = {"html", "typst", "docx", "epub", "gfm", "revealjs", "pptx"}
KERNELS = {"python": "python3", "r": "ir"}
# Run in each Python kernel before its cells, as Quarto's setup does
# (share/jupyter/lang/python/setup.py): plotly then emits HTML, not only its own MIME type.
PYTHON_SETUP = """
try:
    import plotly.io as pio
    pio.renderers.default = "notebook_connected"
except ImportError:
    pass
"""


class Refused(Exception):
    pass


class Unavailable(Exception):
    pass


def cell_source(cell):
    source = cell.get("source", "")
    return "".join(source) if isinstance(source, list) else source


def cell_language(cell):
    return cell.get("metadata", {}).get("language", "python")


# Python cells: checked on their syntax tree.

def check_args(where, params, args):
    """Refuse arguments that are not catalog parameters of the right type and choice.
    `args` holds (keyword or None, value) in call order."""
    by_name = {p["name"]: p for p in params}
    seen = set()
    for position, (keyword, value) in enumerate(args):
        if keyword is None:
            param = params[position] if position < len(params) else None
        else:
            param = by_name.get(keyword)
        if param is None:
            raise Refused(f"{where}: no parameter {keyword or position + 1}")
        name = param["name"]
        if name in seen:
            raise Refused(f"{where}: {name} is given twice")
        seen.add(name)
        number = isinstance(value, (int, float)) and not isinstance(value, bool)
        fits = {
            "int": number and float(value).is_integer(),
            "float": number,
            "bool": isinstance(value, bool),
        }.get(param["type"], isinstance(value, str))
        if not fits:
            raise Refused(f"{where}: {name} must be of type {param['type']}, not {value!r}")
        if param["choices"] and value not in param["choices"]:
            shown = ", ".join(map(str, param["choices"]))
            raise Refused(f"{where}: {name} must be one of {shown}, not {value!r}")


def python_value(node):
    """A literal argument's value: a constant, or a negated number."""
    if isinstance(node, ast.Constant):
        return node.value
    if (isinstance(node, ast.UnaryOp) and isinstance(node.op, ast.USub)
            and isinstance(node.operand, ast.Constant)
            and isinstance(node.operand.value, (int, float))
            and not isinstance(node.operand.value, bool)):
        return -node.operand.value
    raise Refused("query arguments must be literals")


def check_python(tree, catalog_py, bound):
    """Refuse Python code that is not an import of a catalog object or a catalog call.
    `bound` maps each name the cells import to its (module, object)."""
    for node in tree.body:
        if isinstance(node, ast.ImportFrom) and node.level == 0:
            for alias in node.names:
                key = (node.module, alias.name)
                if key not in catalog_py:
                    raise Refused(f"{node.module}.{alias.name} is not in the catalog")
                bound[alias.asname or alias.name] = key
        elif isinstance(node, ast.Expr) and isinstance(node.value, ast.Call):
            call = node.value
            func = call.func
            if not (isinstance(func, ast.Attribute) and isinstance(func.value, ast.Name)
                    and func.value.id in bound):
                raise Refused("a query calls a method of an object a setup cell imports")
            where = f"{func.value.id}.{func.attr}"
            params = catalog_py[bound[func.value.id]].get(func.attr)
            if params is None:
                raise Refused(f"{where} is not in the catalog")
            if any(k.arg is None for k in call.keywords):
                raise Refused("query arguments must be literals")
            args = [(None, python_value(a)) for a in call.args]
            args += [(k.arg, python_value(k.value)) for k in call.keywords]
            check_args(where, params, args)
        else:
            raise Refused(f"line {node.lineno}: only catalog imports and query calls run here")


# R cells: matched against a strict grammar, since R has no parser here. Anything
# the grammar does not cover is refused, so its gaps can only refuse more.

R_NAME = r"[A-Za-z][A-Za-z0-9._]*"
R_STRING = r'"(?:[^"\\\n]|\\.)*"' + "|" + r"'(?:[^'\\\n]|\\.)*'"
R_NUMBER = r"-?(?:\d+\.?\d*|\.\d+)(?:[eE][+-]?\d+)?L?"
R_LITERAL = rf"(?:{R_STRING}|{R_NUMBER}|TRUE|FALSE|NULL|NA)"
R_ARG = rf"\s*(?:{R_NAME}\s*=\s*)?{R_LITERAL}\s*"
R_QUERY = re.compile(rf"\s*({R_NAME})(?:\$({R_NAME}))?\s*\((?:{R_ARG}(?:,{R_ARG})*)?\)\s*")
R_LIBRARY = re.compile(rf'\s*library\(\s*(?:"({R_NAME})"|({R_NAME}))\s*\)\s*')


R_ARGS = re.compile(rf"({R_NAME})\s*=\s*({R_LITERAL})|({R_LITERAL})")


def r_value(literal):
    """An R literal's value, for checking it against the catalog."""
    if literal in ("TRUE", "FALSE"):
        return literal == "TRUE"
    if literal in ("NULL", "NA"):
        return None
    if literal[0] in "\"'":
        return ast.literal_eval(literal)
    number = literal.removesuffix("L")
    return float(number) if any(c in number for c in ".eE") else int(number)


def check_r(code, catalog_r, loaded):
    """Refuse R code that is not `library()` of a catalog package or one call of a catalog
    function of a loaded package, with literal arguments."""
    lines = [l for l in code.splitlines() if l.strip() and not l.lstrip().startswith("#")]
    libraries = [R_LIBRARY.fullmatch(l) for l in lines]
    if lines and all(libraries):
        for m in libraries:
            package = m.group(1) or m.group(2)
            if package not in catalog_r:
                raise Refused(f"package {package} is not in the catalog")
            loaded.add(package)
        return
    joined = "\n".join(lines)
    m = R_QUERY.fullmatch(joined)
    if m is None:
        raise Refused("only library() and query calls with literal arguments run here")
    if m.group(2) is not None:
        raise Refused(f"{m.group(1)}${m.group(2)} is not in the catalog")
    function = m.group(1)
    package = next((p for p in sorted(loaded) if function in catalog_r[p]), None)
    if package is None:
        raise Refused(f"{function} is not a catalog function of a package a setup cell loads")
    inner = joined[joined.index("(") + 1:joined.rindex(")")]
    args = [(a.group(1), r_value(a.group(2) or a.group(3))) for a in R_ARGS.finditer(inner)]
    check_args(function, catalog_r[package][function], args)


# Running.

def output_of(msg):
    """An nbformat output from a kernel's iopub message, if it is one."""
    kind, c = msg["msg_type"], msg["content"]
    if kind == "stream":
        return {"output_type": "stream", "name": c["name"], "text": c["text"]}
    if kind in ("display_data", "execute_result"):
        out = {"output_type": kind, "data": c["data"], "metadata": c.get("metadata", {})}
        if kind == "execute_result":
            out["execution_count"] = c.get("execution_count")
        return out
    if kind == "error":
        return {"output_type": "error", "ename": c["ename"], "evalue": c["evalue"],
                "traceback": c["traceback"]}
    return None


def run_kernel(kernel, cells):
    """Run `cells` in a new kernel, stopping at the first error."""
    from jupyter_client.manager import start_new_kernel

    with tempfile.TemporaryDirectory(prefix="katib-run-") as cwd:
        # No bytecode files in the package folders.
        env = dict(os.environ, PYTHONPATH=os.pathsep.join(map(str, Handler.paths)),
                   PYTHONDONTWRITEBYTECODE="1")
        km, kc = start_new_kernel(kernel_name=kernel, startup_timeout=60, cwd=cwd, env=env)
        try:
            if kernel == KERNELS["python"]:
                kc.execute_interactive(PYTHON_SETUP, output_hook=lambda msg: None,
                                       timeout=CELL_TIMEOUT, allow_stdin=False)
            for count, cell in enumerate(cells, 1):
                outputs = []

                def hook(msg):
                    out = output_of(msg)
                    if out is not None:
                        outputs.append(out)

                reply = kc.execute_interactive(cell_source(cell), output_hook=hook,
                                               timeout=CELL_TIMEOUT, allow_stdin=False)
                cell["execution_count"] = count
                cell["outputs"] = outputs
                if reply["content"]["status"] != "ok":
                    break
        finally:
            kc.stop_channels()
            km.shutdown_kernel(now=True)


def rich(value):
    """The display data for `value`, as IPython's display protocol gives it."""
    data = {"text/plain": repr(value)}
    for method, mime in [
        ("_repr_markdown_", "text/markdown"),
        ("_repr_svg_", "image/svg+xml"),
        ("_repr_png_", "image/png"),
    ]:
        shown = getattr(value, method, None)
        out = shown() if callable(shown) else None
        if out is not None:
            data[mime] = base64.b64encode(out).decode() if mime == "image/png" else out
    return data


def run_exec(cells):
    """Run Python `cells` in this process, for a machine without Jupyter."""
    namespace = {"__name__": "__main__"}
    for count, cell in enumerate(cells, 1):
        tree = ast.parse(cell_source(cell))
        outputs = []
        stdout = io.StringIO()
        last = tree.body.pop() if tree.body and isinstance(tree.body[-1], ast.Expr) else None
        try:
            with contextlib.redirect_stdout(stdout):
                exec(compile(tree, f"<cell {count}>", "exec"), namespace)
                value = (eval(compile(ast.Expression(last.value), f"<cell {count}>", "eval"), namespace)
                         if last else None)
        except Exception as e:
            if stdout.getvalue():
                outputs.append({"output_type": "stream", "name": "stdout", "text": stdout.getvalue()})
            outputs.append({"output_type": "error", "ename": type(e).__name__, "evalue": str(e),
                            "traceback": traceback.format_exception(e)})
            cell["outputs"] = outputs
            return
        if stdout.getvalue():
            outputs.append({"output_type": "stream", "name": "stdout", "text": stdout.getvalue()})
        if value is not None:
            outputs.append({"output_type": "execute_result", "execution_count": count,
                            "metadata": {}, "data": rich(value)})
        cell["execution_count"] = count
        cell["outputs"] = outputs


@functools.cache
def kernels():
    """The languages this machine has a Jupyter kernel for."""
    try:
        from jupyter_client.kernelspec import KernelSpecManager
    except ImportError:
        return frozenset()
    specs = KernelSpecManager().find_kernel_specs()
    return frozenset(lang for lang, name in KERNELS.items() if name in specs)


def run(nb, allowed, allowed_r):
    allowed, allowed_r = tuple(sorted(allowed)), tuple(sorted(allowed_r))
    cells = [c for c in nb.get("cells", []) if c.get("cell_type") == "code"]
    groups = {"python": [], "r": []}
    for cell in cells:
        language = cell_language(cell)
        if language not in groups:
            raise Refused(f"{language} cells do not run here")
        groups[language].append(cell)
    if groups["r"] and "r" not in kernels() and not shutil.which("Rscript"):
        raise Unavailable("R cells need IRkernel or Rscript, which this service lacks")
    if Handler.dev:
        forget_packages()
    else:
        bound, loaded = {}, set()
        catalog_py = methods(python_catalog(allowed), lambda o: (o["module"], o["name"]))
        info = r_info(allowed_r) if groups["r"] else {"objects": []}
        if info is None:
            raise Unavailable("R cells need an R that can list the catalog, which this service lacks")
        catalog_r = methods(info["objects"], lambda o: o["module"])
        for cell in cells:
            if cell_language(cell) == "python":
                check_python(ast.parse(cell_source(cell)), catalog_py, bound)
            else:
                check_r(cell_source(cell), catalog_r, loaded)
    for language, group in groups.items():
        if not group:
            continue
        if language in kernels():
            run_kernel(KERNELS[language], group)
        elif language == "r":
            run_rscript(group)
        else:
            run_exec(group)
    return nb


def forget_packages():
    """Drop modules loaded from the package folders, so the next import reads them again,
    and the cached catalogs."""
    roots = [str(p) for p in Handler.paths]
    for name, module in list(sys.modules.items()):
        path = getattr(module, "__file__", None) or ""
        if name != "__main__" and any(path.startswith(root) for root in roots):
            del sys.modules[name]
    python_catalog.cache_clear()
    r_info.cache_clear()


R_RUNNER = r"""
args <- commandArgs(TRUE)
cells <- jsonlite::fromJSON(args[[1]], simplifyVector = FALSE)
env <- new.env(parent = globalenv())
has_repr <- requireNamespace("repr", quietly = TRUE)
stream <- function(text) list(output_type = "stream", name = "stdout",
                              text = paste0(paste(text, collapse = "
"), "
"))
results <- list()
for (i in seq_along(cells)) {
  outputs <- list()
  text <- character()
  failed <- tryCatch({
    for (e in parse(text = cells[[i]])) {
      text <- c(text, utils::capture.output(v <- withVisible(eval(e, env))))
      if (v$visible && !is.null(v$value)) {
        if (length(text)) {
          outputs[[length(outputs) + 1]] <- stream(text)
          text <- character()
        }
        data <- list(`text/plain` = paste(utils::capture.output(print(v$value)), collapse = "
"))
        if (has_repr) {
          md <- tryCatch(repr::repr_markdown(v$value), error = function(e) NULL)
          if (!is.null(md)) data[["text/markdown"]] <- paste(md, collapse = "
")
        }
        outputs[[length(outputs) + 1]] <- list(output_type = "execute_result",
          execution_count = i, metadata = setNames(list(), character()), data = data)
      }
    }
    NULL
  }, error = function(e) e)
  if (length(text)) outputs[[length(outputs) + 1]] <- stream(text)
  if (!is.null(failed)) {
    outputs[[length(outputs) + 1]] <- list(output_type = "error", ename = "ERROR",
      evalue = conditionMessage(failed), traceback = list())
  }
  results[[i]] <- outputs
  if (!is.null(failed)) break
}
writeLines(jsonlite::toJSON(results, auto_unbox = TRUE, null = "null"), args[[2]])
"""


def run_rscript(cells):
    """Run R `cells` in one `Rscript` process, for a machine without IRkernel. Needs the
    jsonlite package; repr, when installed, gives markdown tables."""
    with tempfile.TemporaryDirectory(prefix="katib-r-") as tmp:
        source, result = Path(tmp) / "cells.json", Path(tmp) / "outputs.json"
        source.write_text(json.dumps([cell_source(c) for c in cells]))
        done = subprocess.run(["Rscript", "--no-save", "--no-restore", "-e", R_RUNNER,
                               str(source), str(result)],
                              cwd=tmp, capture_output=True, text=True, timeout=CELL_TIMEOUT,
                              stdin=subprocess.DEVNULL)
        if not result.exists():
            raise RuntimeError("Rscript failed: " + done.stderr.strip()[-600:])
        for count, (cell, outputs) in enumerate(zip(cells, json.loads(result.read_text())), 1):
            cell["execution_count"] = count
            cell["outputs"] = outputs


# Catalog.

TYPES = {int: "int", float: "float", str: "str", bool: "bool"}


def param_type(annotation, default):
    if annotation in TYPES:
        return TYPES[annotation]
    if default is not None and type(default) in TYPES:
        return TYPES[type(default)]
    return "str"


def scalar(value):
    return value if isinstance(value, (int, float, str, bool)) else None


def methods(objects, key):
    """Each catalog object's methods' parameters, by `key(object)` then method name."""
    return {key(o): {m["name"]: m["params"] for m in o["methods"]} for o in objects}


@functools.cache
def python_catalog(allowed):
    objects = []
    for module_name in sorted(allowed):
        module = importlib.import_module(module_name)
        for name, obj in sorted(vars(module).items()):
            if name.startswith("_") or inspect.ismodule(obj) or inspect.isclass(obj) or callable(obj):
                continue
            methods = []
            for method_name, fn in inspect.getmembers(type(obj), inspect.isfunction):
                if method_name.startswith("_"):
                    continue
                meta = getattr(fn, "katib", {})
                params = []
                for p in list(inspect.signature(fn).parameters.values())[1:]:
                    if p.kind in (p.VAR_POSITIONAL, p.VAR_KEYWORD):
                        continue
                    default = None if p.default is p.empty else scalar(p.default)
                    extra = meta.get("params", {}).get(p.name, {})
                    params.append({
                        "name": p.name,
                        "label": extra.get("label", p.name),
                        "type": param_type(p.annotation, default),
                        "default": default,
                        "choices": [c for c in extra.get("choices", []) if scalar(c) is not None],
                    })
                doc = inspect.getdoc(fn) or ""
                methods.append({
                    "name": method_name,
                    "label": meta.get("label") or doc.split("\n")[0] or method_name,
                    "doc": doc,
                    "params": params,
                })
            if methods:
                objects.append({"name": name, "module": module_name, "language": "python",
                                "label": getattr(obj, "katib_label", name), "methods": methods})
    return objects


R_CATALOG = r"""
packages <- Filter(function(p) requireNamespace(p, quietly = TRUE), commandArgs(TRUE))
text <- function(x, otherwise) if (is.null(x)) otherwise else x
objects <- lapply(packages, function(pkg) {
  ns <- asNamespace(pkg)
  fns <- Filter(function(n) is.function(get(n, ns)), sort(getNamespaceExports(pkg)))
  methods <- lapply(fns, function(n) {
    f <- get(n, ns)
    meta <- attr(f, "katib")
    fm <- formals(f)
    params <- lapply(setdiff(names(fm), "..."), function(p) {
      extra <- meta$params[[p]]
      default <- NULL
      if (!identical(fm[[p]], quote(expr = ))) {
        d <- fm[[p]]
        if (is.atomic(d) && length(d) == 1 && !is.na(d)) default <- d
      }
      type <- if (!is.null(extra$type)) extra$type else if (is.logical(default)) "bool"
        else if (is.numeric(default)) "float" else "str"
      list(name = p, label = text(extra$label, p), type = type, default = default,
           choices = as.list(text(extra$choices, list())))
    })
    list(name = n, label = text(meta$label, n), doc = text(meta$doc, ""), params = params)
  })
  list(name = "", module = pkg, language = "r", label = pkg, methods = methods)
})
cat(jsonlite::toJSON(list(objects = objects), auto_unbox = TRUE, null = "null"))
"""


@functools.cache
def r_info(allowed_r):
    """The R packages' catalog objects; they do not change while serving. None when
    Rscript cannot list them, such as without jsonlite: the service then has no R."""
    if not allowed_r:
        return {"objects": []}
    try:
        done = subprocess.run(["Rscript", "--no-save", "--no-restore", "-e", R_CATALOG,
                               *allowed_r], capture_output=True, text=True, timeout=60)
        if done.returncode != 0:
            raise RuntimeError(done.stderr.strip()[-600:])
        return {"objects": json.loads(done.stdout)["objects"]}
    except (OSError, subprocess.TimeoutExpired, RuntimeError, ValueError, KeyError) as e:
        print(f"stub: no R catalog, so no R: {e}", file=sys.stderr)
        return None


def catalog(allowed, allowed_r):
    if Handler.dev:
        forget_packages()
    objects = list(python_catalog(tuple(sorted(allowed))))
    if "r" in kernels() or shutil.which("Rscript"):
        objects += (r_info(tuple(sorted(allowed_r))) or {"objects": []})["objects"]
    return {"objects": objects}


# Rendering.

def inside(root, rel):
    """`rel` under `root`, or None for an absolute path or one that climbs out."""
    if not isinstance(rel, str) or not rel or rel.startswith(("/", "\\")) or ":" in rel:
        return None
    path = (root / rel).resolve()
    return path if path.is_relative_to(root) else None


def render(request):
    """Render a /v1/render request; the output's bytes."""
    quarto = shutil.which("quarto")
    if quarto is None:
        raise Unavailable("quarto is not installed on this service")
    to, output = request.get("to"), request.get("output", "")
    if to not in FORMATS:
        raise ValueError(f"format {to!r} is not offered")
    # A leading "-" reaches pandoc as options: "-dx.yml" loads a defaults file.
    if not re.fullmatch(r"[\w.-]+", output) or output.startswith((".", "-")):
        raise ValueError(f"output name {output!r} is not allowed")
    with tempfile.TemporaryDirectory(prefix="katib-render-") as tmp:
        root = Path(tmp).resolve()
        for rel, data in request.get("files", {}).items():
            path = inside(root, rel)
            if path is None:
                raise ValueError(f"file path {rel!r} is outside the bundle")
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_bytes(base64.b64decode(data, validate=True))
        source = inside(root, request.get("input"))
        if source is None or not source.is_file():
            raise ValueError("the bundle has no such input")
        # "./" so Quarto does not read a name starting with "-" as an option.
        args = [quarto, "render", f"./{source.name}", "--to", to, "--output", output, "--no-execute"]
        if request.get("embed_resources"):
            args.append("--embed-resources")
        if request.get("metadata_file") is not None:
            metadata = inside(root, request["metadata_file"])
            if metadata is None or not metadata.is_file():
                raise ValueError("the bundle has no such metadata file")
            args += ["--metadata-file", str(metadata)]
        done = subprocess.run(args, cwd=source.parent, capture_output=True, text=True,
                              timeout=RENDER_TIMEOUT, stdin=subprocess.DEVNULL)
        if done.returncode != 0:
            log = (done.stderr or done.stdout).strip().splitlines()
            raise RuntimeError("quarto failed: " + "\n".join(log[-15:]))
        return (source.parent / output).read_bytes()


class Handler(BaseHTTPRequestHandler):
    allowed = frozenset()
    allowed_r = frozenset()
    token = None
    dev = False
    # Folders query packages are imported from.
    paths = [HERE]

    def send(self, status, body, kind="text/plain; charset=utf-8"):
        data = body if isinstance(body, bytes) else body.encode()
        self.send_response(status)
        self.send_header("content-type", kind)
        self.send_header("content-length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def authorized(self):
        if self.token is None:
            return True
        given = self.headers.get("authorization", "")
        if hmac.compare_digest(given, f"Bearer {self.token}"):
            return True
        self.send(401, "a valid token is required\n")
        return False

    def body(self, limit):
        values = self.headers.get_all("content-length") or []
        if not values:
            self.send(411, "content-length is required\n")
            return None
        # RFC 9110 8.6: 1*DIGIT. int() alone also takes "-1", "+1", " 1" and "1_0".
        if len(values) > 1 or not (values[0].isascii() and values[0].isdigit()):
            self.send(400, "content-length must be one non-negative integer\n")
            return None
        length = int(values[0])
        if length > limit:
            self.send(413, "request too large\n")
            return None
        return self.rfile.read(length)

    def do_GET(self):
        if self.path != "/v1/catalog":
            return self.send(404, "no such endpoint\n")
        if not self.authorized():
            return
        try:
            out = catalog(self.allowed, self.allowed_r)
        except RuntimeError as e:
            return self.send(500, f"{e}\n")
        self.send(200, json.dumps(out), "application/json")

    def do_POST(self):
        if self.path not in ("/v1/run", "/v1/render"):
            return self.send(404, "no such endpoint\n")
        if not self.authorized():
            return
        rendering = self.path == "/v1/render"
        body = self.body(MAX_RENDER_BODY if rendering else MAX_BODY)
        if body is None:
            return
        try:
            request = json.loads(body)
            if rendering:
                return self.send(200, render(request), "application/octet-stream")
            out = run(request, self.allowed, self.allowed_r)
        except Refused as e:
            return self.send(403, f"{e}\n")
        except Unavailable as e:
            return self.send(501, f"{e}\n")
        except (ValueError, TypeError, AttributeError, KeyError, SyntaxError) as e:
            return self.send(400, f"{e}\n")
        except (subprocess.TimeoutExpired, TimeoutError):
            return self.send(504, "took too long\n")
        except RuntimeError as e:
            return self.send(422 if rendering else 500, f"{e}\n")
        self.send(200, json.dumps(out), "application/x-ipynb+json")


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--host", default="127.0.0.1",
                        help="address to listen on; 0.0.0.0 only inside a container")
    parser.add_argument("--port", type=int, default=8765)
    parser.add_argument("--allow", action="append", default=None,
                        help="a Python module setup cells may import (repeatable; default acme_reports)")
    parser.add_argument("--allow-r", action="append", default=None,
                        help="an R package setup cells may load (repeatable; default acmereports)")
    parser.add_argument("--path", action="append", default=[], type=Path,
                        help="a folder query packages are imported from (repeatable)")
    parser.add_argument("--dev", action="store_true",
                        help="run any cell and read packages again on each request; loopback only")
    args = parser.parse_args()
    if args.dev and args.host not in ("127.0.0.1", "localhost", "::1"):
        parser.error("--dev runs any code it is sent, so it listens on loopback only")
    Handler.paths = [p.resolve() for p in args.path] + [HERE]
    sys.path[:0] = [str(p) for p in Handler.paths]
    Handler.allowed = frozenset(args.allow or ["acme_reports"])
    Handler.allowed_r = frozenset(args.allow_r or ["acmereports"])
    Handler.token = os.environ.get("KATIB_COMPUTE_TOKEN") or None
    Handler.dev = args.dev
    server = ThreadingHTTPServer((args.host, args.port), Handler)
    host, port = server.server_address[:2]
    shown = f"[{host}]" if ":" in host else host
    print(f"KATIB_COMPUTE_URL=http://{shown}:{port}", flush=True)
    print(f"katib compute stub{' (dev: any code runs)' if args.dev else ''}; Python "
          f"{sorted(Handler.allowed)}, R {sorted(Handler.allowed_r)}; "
          f"kernels: {sorted(kernels()) or 'none'}", file=sys.stderr, flush=True)
    if args.dev:
        # The parent holds our standard input; it closes when the parent exits or dies.
        def exit_with_parent():
            sys.stdin.read()
            os._exit(0)
        threading.Thread(target=exit_with_parent, daemon=True).start()
    server.serve_forever()


if __name__ == "__main__":
    main()
