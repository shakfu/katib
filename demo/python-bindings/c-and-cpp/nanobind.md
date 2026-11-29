---
tags: [python, ffi, cpp]
---
# nanobind

[nanobind](https://nanobind.readthedocs.io) is a successor to [[pybind11]] by the same author, Wenzel Jakob. Its API is similar. Its documentation reports smaller binaries, faster compiles and lower call overhead. It requires C++17.

## Binding mathlib

`bindings.cpp`:

```cpp
#include <nanobind/nanobind.h>
#include <nanobind/ndarray.h>

extern "C" {
#include "mathlib.h"
}

namespace nb = nanobind;
using namespace nb::literals;

NB_MODULE(mathlib, m) {
    m.def("add", &add, "a"_a, "b"_a, "Add two integers");

    // A read-only, 1-D, C-contiguous array of doubles: NumPy, PyTorch, JAX, ...
    m.def("sum", [](nb::ndarray<const double, nb::ndim<1>, nb::c_contig> xs) {
        nb::gil_scoped_release release;
        return sum(xs.data(), xs.shape(0));
    }, "xs"_a);
}
```

`nb::ndarray` accepts any array that supports DLPack or the buffer protocol. Unlike pybind11's `forcecast`, it does not convert a plain list. Pass `numpy.asarray(xs, dtype=float)` instead.

## Building with CMake

`CMakeLists.txt`:

```cmake
cmake_minimum_required(VERSION 3.15...3.30)
project(mathlib LANGUAGES C CXX)

find_package(Python COMPONENTS Interpreter Development.Module REQUIRED)
find_package(nanobind CONFIG REQUIRED)

nanobind_add_module(mathlib bindings.cpp mathlib.c)
install(TARGETS mathlib LIBRARY DESTINATION .)
```

`pyproject.toml`:

```toml
[build-system]
requires = ["scikit-build-core", "nanobind"]
build-backend = "scikit_build_core.build"

[project]
name = "mathlib"
version = "0.1.0"
```

## Compared with pybind11

- Classes bind the same way: `nb::class_<Counter>(m, "Counter").def(nb::init<int>())...`.
- Fewer implicit type conversions than pybind11. Read nanobind's porting guide before moving code.
- `STABLE_ABI` in `nanobind_add_module` builds against the stable ABI on Python 3.12 and later, so one wheel covers later versions. See [[packaging]].
- `FREE_THREADED` declares support for the free-threaded build; see [[pitfalls]].
- Smaller ecosystem: fewer third-party type casters and examples than pybind11.
