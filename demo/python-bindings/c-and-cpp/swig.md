---
tags: [python, ffi, c, cpp]
---
# SWIG

[SWIG](https://www.swig.org) reads C or C++ headers through an interface file. It generates wrappers for Python and about 20 other languages from the same file. It suits a library that needs bindings for many languages. For Python alone, [[pybind11]] or [[cffi]] gives more readable glue.

## Wrapping mathlib

`mathlib.i`:

```swig
%module mathlib

%{
#include "mathlib.h"
%}

/* Helpers to build a C double array from Python. */
%include "carrays.i"
%array_class(double, doubleArray);

%include "mathlib.h"
```

- The `%{ ... %}` block is copied verbatim into the generated C file.
- `%include "mathlib.h"` wraps every declaration in the header.
- `%array_class` generates a `doubleArray` type that can be passed where `double *` is expected.

```sh
swig -python mathlib.i     # writes mathlib_wrap.c and mathlib.py
```

`setup.py`:

```python
from setuptools import Extension, setup

setup(
    name="mathlib",
    ext_modules=[Extension("_mathlib", ["mathlib_wrap.c", "mathlib.c"])],
    py_modules=["mathlib"],
)
```

SWIG produces two parts: a compiled `_mathlib` module and a Python shim, `mathlib.py`, that imports it.

```python
import mathlib

print(mathlib.add(2, 3))  # 5

xs = mathlib.doubleArray(3)
for i, v in enumerate([1.0, 2.0, 3.5]):
    xs[i] = v
print(mathlib.sum(xs.cast(), 3))  # 6.5
```

## Notes

- *Typemaps* control how a C type converts to Python. SWIG ships a `numpy.i` with typemaps that turn a `(double *xs, size_t n)` pair into one NumPy argument.
- With `-c++`, SWIG wraps classes, overloads and many templates. Templates need a `%template` line per instantiation.
- The generated code is large and hard to read when debugging.
