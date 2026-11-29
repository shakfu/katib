---
tags: [python, ffi, c, cpp]
---
# C and C++

Every note in this folder wraps the same two C functions, so the tools compare directly.

`mathlib.h`:

```c
#include <stddef.h>

int add(int a, int b);
double sum(const double *xs, size_t n);
```

`mathlib.c`:

```c
#include "mathlib.h"

int add(int a, int b) { return a + b; }

double sum(const double *xs, size_t n) {
    double total = 0.0;
    for (size_t i = 0; i < n; i++)
        total += xs[i];
    return total;
}
```

The run-time loaders ([[ctypes]], [[cffi]] ABI mode) need it as a shared library:

```sh
cc -shared -fPIC -O2 -o libmathlib.so mathlib.c     # Linux
cc -shared -O2 -o libmathlib.dylib mathlib.c        # macOS
```

`add` takes scalars. `sum` takes a pointer and a length, so it shows how each tool passes an array.

## Tools

| Tool | Glue written in | Compiler needed to install | Best at |
|---|---|---|---|
| [[ctypes]] | Python | No | Quick access to an existing library; in the standard library |
| [[cffi]] | Python plus C declarations | ABI mode no, API mode yes | C libraries; fast on PyPy |
| [[c-api]] | C | Yes | Full control; no dependencies |
| [[cython]] | Cython, a Python superset | Yes | Fast loops; mixing Python and C |
| [[pybind11]] | C++11 | Yes | C++ classes; mature, widely used |
| [[nanobind]] | C++17 | Yes | C++ classes; smaller and faster than pybind11 |
| [[swig]] | Interface file | Yes | One interface for many languages |
