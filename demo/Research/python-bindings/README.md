---
tags: [python, ffi]
---
# Wrapping non-Python code in Python

Ways to call C, C++, Rust, Fortran, Go, Java and .NET code from Python.

## Folders

- [[Research/python-bindings/c-and-cpp]]: ctypes, cffi, the C API, Cython, pybind11, nanobind, SWIG.
- [[Research/python-bindings/other-languages]]: Rust, Fortran, Go, the JVM and .NET.
- [[Research/python-bindings/practice]]: building wheels, the GIL, memory and other pitfalls.
- [[out-of-process]]: run the foreign code as a separate program.

## Four ways across

| Approach | Compile step | Call overhead | Tools |
|---|---|---|---|
| Load a shared library at run time | None | Highest of the in-process options | ctypes, cffi ABI mode |
| Build an extension module | Yes, per platform and Python version | Lowest | C API, cffi API mode, Cython, pybind11, nanobind, SWIG, PyO3, f2py |
| Embed another runtime in the process | None for Python | Medium; values cross a runtime boundary | JPype, pythonnet |
| Run another process | None for Python | Highest; every call is IPC | subprocess, sockets, gRPC |

An *extension module* is a shared library that Python imports like a `.py` file. It exports one init function, `PyInit_<name>`.

## Choosing

- A C library, and no compiler on the user's machine: [[ctypes]], or [[cffi]] in ABI mode.
- A C library, with the header checked by the compiler: [[cffi]] in API mode.
- C++ classes and templates: [[nanobind]] for new code, [[pybind11]] for the widest ecosystem.
- Loops over numbers that should run at C speed: [[cython]].
- New native code: Rust with [[pyo3]].
- Fortran numerics: [[f2py]].
- One interface file for many target languages: [[swig]].
- Code that may crash, has an incompatible license, or needs another architecture: [[out-of-process]].
