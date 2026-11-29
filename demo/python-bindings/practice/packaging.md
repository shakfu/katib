---
tags: [python, ffi, packaging]
---
# Packaging

An extension module is compiled for one platform, one CPU architecture and usually one Python version. Users without a compiler need a prebuilt *wheel* that matches all three.

## Build backends

`pyproject.toml` names a build backend. `pip install .` and `python -m build` both call it.

| Backend | Builds with | Typical for |
|---|---|---|
| setuptools | Its own compiler driver | [[c-api]], [[cython]], [[cffi]] API mode, [[swig]] |
| [scikit-build-core](https://scikit-build-core.readthedocs.io) | CMake | [[pybind11]], [[nanobind]], large C++ projects |
| [meson-python](https://meson-python.readthedocs.io) | Meson | NumPy, SciPy, [[f2py]] |
| [maturin](https://www.maturin.rs) | Cargo | [[pyo3]] |

## Wheels for every platform

[cibuildwheel](https://cibuildwheel.pypa.io) builds and tests wheels for each Python version on Linux, macOS and Windows. It runs in CI or locally:

```sh
pipx run cibuildwheel --platform linux   # needs Docker or Podman
```

```toml
[tool.cibuildwheel]
test-requires = "pytest"
test-command = "pytest {project}/tests"
```

Linux wheels are built in *manylinux* containers. These have an old glibc, so the wheels run on most distributions. A wheel that links a shared library must carry a copy of it:

- `auditwheel repair` on Linux
- `delocate-wheel` on macOS
- `delvewheel repair` on Windows

cibuildwheel runs the first two by default.

## The stable ABI

By default a wheel is tagged for one CPython version, such as `cp312`. Building against the *limited API* produces an `abi3` wheel instead. That one wheel loads on the version it targets and every later one. The cost is a smaller API: some macros and internal fields are not available.

| Tool | How |
|---|---|
| [[c-api]] | `#define Py_LIMITED_API 0x030B0000`, and `py_limited_api=True` in setuptools |
| [[cython]] | Partial support from Cython 3.0, through the same macro |
| [[nanobind]] | `STABLE_ABI` in `nanobind_add_module`, Python 3.12+ |
| [[pyo3]] | The PyO3 feature `abi3-py39`, or `abi3-py3X` for another minimum version |

## Checks

- Install the built wheel into a clean virtualenv and import it there. A test run inside the source tree can import the uncompiled source instead.
- On macOS, set `MACOSX_DEPLOYMENT_TARGET` to the oldest macOS version you support.
