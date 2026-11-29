---
tags: [python, ffi, c, cython]
---
# Cython

[Cython](https://cython.org) compiles a superset of Python to C. A `.pyx` file can declare C functions and typed variables. Typed code compiles to plain C, and untyped code still runs as Python. Cython is good for two jobs: wrapping a C library, and speeding up numeric loops.

## Wrapping mathlib

`pymathlib.pyx`:

```cython
# cython: language_level=3

cdef extern from "mathlib.h":
    # The string gives the C name, so the Python names can be add and sum.
    int c_add "add" (int a, int b)
    double c_sum "sum" (const double *xs, size_t n) nogil

def add(int a, int b):
    """Add two integers."""
    return c_add(a, b)

def sum(const double[::1] xs):
    """Sum a contiguous buffer of doubles without copying it."""
    cdef double total = 0.0
    if xs.shape[0] == 0:
        return total
    with nogil:
        total = c_sum(&xs[0], xs.shape[0])
    return total
```

`const double[::1]` is a *typed memoryview*: a read-only, C-contiguous view of any buffer of doubles. NumPy arrays and `array.array('d')` both qualify.

The Python module is named `pymathlib`. Naming it `mathlib.pyx` would make Cython write `mathlib.c` over the C source.

`setup.py`:

```python
from Cython.Build import cythonize
from setuptools import Extension, setup

setup(ext_modules=cythonize([
    Extension("pymathlib", ["pymathlib.pyx", "mathlib.c"]),
]))
```

```sh
python -m pip install .
```

## Fast loops without C code

```cython
def mean(const double[::1] xs):
    cdef Py_ssize_t i
    cdef double total = 0.0
    for i in range(xs.shape[0]):
        total += xs[i]
    return total / xs.shape[0]
```

With `i` and `total` typed, the loop compiles to a C `for` loop.

`cython -a pymathlib.pyx` writes an HTML report. Yellow lines still call into the Python runtime.

## Pure Python mode

The same types can go in ordinary `.py` files as annotations, using the `cython` module:

```python
import cython

def mean(xs: cython.double[::1]) -> cython.double:
    i: cython.Py_ssize_t
    total: cython.double = 0.0
    for i in range(xs.shape[0]):
        total += xs[i]
    return total / xs.shape[0]
```

The file still runs uncompiled under plain Python. It is only fast once compiled.

## Notes

- `cdef` functions are callable only from Cython, `def` only from Python, and `cpdef` from both.
- `cdef extern from` can also declare C++ classes and templates. With [[pybind11]] or [[nanobind]] you write C++ instead.
- Declare a function `nogil` before calling it inside `with nogil:`.
