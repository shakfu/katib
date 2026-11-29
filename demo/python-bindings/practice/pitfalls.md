---
tags: [python, ffi, threads]
---
# Pitfalls

## The GIL

In standard CPython, only one thread at a time runs Python code. That thread holds the *global interpreter lock* (GIL). A native call that keeps the GIL blocks every other Python thread until it returns. Release the GIL around long native work that touches no Python objects:

| Tool | Release the GIL |
|---|---|
| [[c-api]] | `Py_BEGIN_ALLOW_THREADS ... Py_END_ALLOW_THREADS` |
| [[cython]] | `with nogil:`, calling only functions declared `nogil` |
| [[pybind11]] | `py::gil_scoped_release release;` |
| [[nanobind]] | `nb::gil_scoped_release release;` |
| [[pyo3]] | the closure-taking GIL-release method on `Python`; its name depends on the PyO3 version |
| [[ctypes]] | Released automatically for `CDLL` calls |

## Free-threaded Python

CPython 3.13 added an optional build without the GIL, `python3.13t` ([PEP 703](https://peps.python.org/pep-0703/)). When that build imports an extension that does not declare support, it turns the GIL back on and prints a warning. To declare support, first make the module thread-safe, then:

| Tool | Declaration |
|---|---|
| [[c-api]] | The `Py_mod_gil` slot set to `Py_MOD_GIL_NOT_USED` (multi-phase init) |
| [[cython]] | `# cython: freethreading_compatible = True` |
| [[pybind11]] | `PYBIND11_MODULE(mathlib, m, py::mod_gil_not_used())` |
| [[nanobind]] | `FREE_THREADED` in `nanobind_add_module` |
| [[pyo3]] | `#[pymodule(gil_used = false)]` |

These names come from each tool's docs as of their first free-threading releases. They may change, so check them before you rely on them.

## Memory ownership

Every pointer crossing the boundary needs one owner that frees it.

- **C returns memory.** Export a matching free function, such as `mathlib_free(ptr)`, and call it from Python. Memory from the library's `malloc` must go back to the same library's `free`; on Windows each C runtime has its own heap.
- **Python lends a buffer.** It is valid only while the Python object lives and does not resize. C must not keep the pointer after the call.
- **C keeps a callback.** Keep the Python callback object alive for as long as C may call it. This is the classic [[ctypes]] crash.
- **C++ returns a pointer to a member.** pybind11 and nanobind need a return value policy, such as `reference_internal`, to know that the parent must outlive it.

## Errors and crashes

- A segfault in native code kills the interpreter with no traceback. Run with `python -X faulthandler` to print the Python stack at the crash.
- Do not let C++ exceptions or Rust panics cross a C boundary. pybind11, nanobind and PyO3 convert them at the module boundary. Hand-written `extern "C"` code must catch them itself.
- A C API function that fails must set an exception and return `NULL`. Returning `NULL` without one raises `SystemError`.
- Build with AddressSanitizer (`-fsanitize=address`) to find use-after-free and buffer overruns. Running it requires preloading the sanitizer runtime into Python.

## Strings

C strings end at the first NUL byte, and their encoding is whatever the library assumes. Encode explicitly, as in `name.encode("utf-8")`. Check what a function returns: a borrowed `const char *` must not be freed, but an allocated `char *` must be.
