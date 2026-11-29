---
tags: [python, ffi, cpp]
---
# pybind11

[pybind11](https://pybind11.readthedocs.io) is a header-only C++11 library. It describes bindings in C++ and infers argument and return conversions from the function types. It converts C++ exceptions to Python exceptions.

## Binding mathlib

`bindings.cpp`:

```cpp
#include <pybind11/pybind11.h>
#include <pybind11/numpy.h>

extern "C" {
#include "mathlib.h"
}

namespace py = pybind11;

PYBIND11_MODULE(mathlib, m) {
    m.doc() = "Bindings for mathlib";

    m.def("add", &add, "Add two integers", py::arg("a"), py::arg("b"));

    // forcecast converts lists and int arrays to a contiguous float64 array.
    m.def("sum", [](py::array_t<double, py::array::c_style | py::array::forcecast> xs) {
        py::buffer_info buf = xs.request();
        py::gil_scoped_release release;  // no Python objects touched below
        return sum(static_cast<const double *>(buf.ptr), static_cast<size_t>(buf.size));
    }, "Sum an array of doubles", py::arg("xs"));
}
```

The `extern "C"` block is needed because `mathlib.h` is a C header compiled as C++.

```python
import mathlib
mathlib.add(2, 3)            # 5
mathlib.add(a=2, b=3)        # keyword arguments from py::arg
mathlib.sum([1.0, 2.0, 3.5]) # 6.5
```

## Binding a C++ class

```cpp
#include <string>

class Counter {
public:
    explicit Counter(int start = 0) : n_(start) {}
    void inc() { ++n_; }
    int value() const { return n_; }
private:
    int n_;
};

// inside PYBIND11_MODULE:
py::class_<Counter>(m, "Counter")
    .def(py::init<int>(), py::arg("start") = 0)
    .def("inc", &Counter::inc)
    .def_property_readonly("value", &Counter::value)
    .def("__repr__", [](const Counter &c) {
        return "<Counter " + std::to_string(c.value()) + ">";
    });
```

## Building with CMake

`CMakeLists.txt`:

```cmake
cmake_minimum_required(VERSION 3.15...3.30)
project(mathlib LANGUAGES C CXX)

set(PYBIND11_FINDPYTHON ON)
find_package(pybind11 CONFIG REQUIRED)

pybind11_add_module(mathlib bindings.cpp mathlib.c)
install(TARGETS mathlib DESTINATION .)
```

`pyproject.toml`:

```toml
[build-system]
requires = ["scikit-build-core", "pybind11"]
build-backend = "scikit_build_core.build"

[project]
name = "mathlib"
version = "0.1.0"
```

`pip install .` runs CMake through [scikit-build-core](https://scikit-build-core.readthedocs.io). See [[packaging]].

## Notes

- `#include <pybind11/stl.h>` converts `std::vector`, `std::map` and similar types to and from Python lists and dicts. Each conversion copies.
- A return value policy decides who owns a returned pointer. Get it wrong and objects are freed twice or never; see [[pitfalls]].
- Templates add compile time and binary size; [[nanobind]] spends less of both.
