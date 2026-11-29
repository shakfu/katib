---
tags: [python, ffi, c]
---
# cffi

[cffi](https://cffi.readthedocs.io) takes C declarations as text, copied from a header. It has two modes:

- **ABI mode** loads a shared library at run time, as [[ctypes]] does. It needs no compiler.
- **API mode** generates and compiles a small extension module. The C compiler checks the declarations against the real header.

Install it with `pip install cffi`. PyPy ships it, and on PyPy it is the fastest way to call C.

## ABI mode

```python
from cffi import FFI

ffi = FFI()
ffi.cdef("""
    int add(int a, int b);
    double sum(const double *xs, size_t n);
""")
lib = ffi.dlopen("./libmathlib.so")

print(lib.add(2, 3))  # 5

xs = ffi.new("double[]", [1.0, 2.0, 3.5])
print(lib.sum(xs, 3))  # 6.5
```

`ffi.new` allocates C memory. Python frees it when `xs` is collected.

## API mode

`build_mathlib.py`:

```python
from cffi import FFI

ffibuilder = FFI()
ffibuilder.cdef("""
    int add(int a, int b);
    double sum(const double *xs, size_t n);
""")
ffibuilder.set_source(
    "_mathlib",                  # name of the generated module
    '#include "mathlib.h"',      # C code placed before the wrappers
    sources=["mathlib.c"],
)

if __name__ == "__main__":
    ffibuilder.compile(verbose=True)
```

```sh
python build_mathlib.py
```

```python
from _mathlib import ffi, lib

print(lib.add(2, 3))
```

In a package, list the builder in `setup.py` as `cffi_modules=["build_mathlib.py:ffibuilder"]`. Then `pip install .` compiles it.

## NumPy arrays

```python
import numpy as np

arr = np.ascontiguousarray([1.0, 2.0, 3.5])
buf = ffi.from_buffer("double[]", arr)  # no copy
print(lib.sum(buf, arr.size))
```

## ctypes or cffi

- cffi reads C syntax, so a header can be pasted in. ctypes needs each type rebuilt in Python.
- API mode catches a wrong declaration at compile time. ctypes and ABI mode crash at call time instead.
- ctypes is in the standard library, while cffi is a dependency.
