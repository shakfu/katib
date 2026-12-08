---
tags: [python, ffi, c]
---
# The C API

Every other extension tool generates code against [CPython's C API](https://docs.python.org/3/c-api/index.html). Writing it by hand needs no dependencies and gives full control. You also manage every reference count yourself.

## mathlibmodule.c

```c
#define PY_SSIZE_T_CLEAN
#include <Python.h>
#include <string.h>
#include "mathlib.h"

static PyObject *py_add(PyObject *self, PyObject *args) {
    int a, b;
    if (!PyArg_ParseTuple(args, "ii", &a, &b))
        return NULL;                      /* exception already set */
    return PyLong_FromLong(add(a, b));
}

/* Sum any C-contiguous buffer of doubles: array.array('d'), a NumPy array, ... */
static PyObject *py_sum(PyObject *self, PyObject *arg) {
    Py_buffer view;
    if (PyObject_GetBuffer(arg, &view, PyBUF_FORMAT | PyBUF_C_CONTIGUOUS) < 0)
        return NULL;
    if (view.format == NULL || strcmp(view.format, "d") != 0) {
        PyBuffer_Release(&view);
        PyErr_SetString(PyExc_TypeError, "expected a buffer of doubles");
        return NULL;
    }
    double total;
    Py_BEGIN_ALLOW_THREADS                /* release the GIL around pure C work */
    total = sum(view.buf, (size_t)(view.len / sizeof(double)));
    Py_END_ALLOW_THREADS
    PyBuffer_Release(&view);
    return PyFloat_FromDouble(total);
}

static PyMethodDef methods[] = {
    {"add", py_add, METH_VARARGS, "Add two integers."},
    {"sum", py_sum, METH_O, "Sum a buffer of doubles."},
    {NULL, NULL, 0, NULL},
};

static struct PyModuleDef module = {
    PyModuleDef_HEAD_INIT, "mathlib", "Bindings for mathlib.", -1, methods,
};

PyMODINIT_FUNC PyInit_mathlib(void) {
    return PyModule_Create(&module);
}
```

## Building

`setup.py`:

```python
from setuptools import Extension, setup

setup(
    name="mathlib",
    ext_modules=[Extension("mathlib", ["mathlibmodule.c", "mathlib.c"])],
)
```

```sh
python -m pip install .
python -c "import mathlib, array; print(mathlib.add(2, 3), mathlib.sum(array.array('d', [1, 2, 3.5])))"
```

## Rules to keep

- A function returning `PyObject *` returns a new reference, or `NULL` with an exception set.
- Each `PyObject_GetBuffer` needs a matching `PyBuffer_Release`, including on error paths.
- Do not touch Python objects between `Py_BEGIN_ALLOW_THREADS` and `Py_END_ALLOW_THREADS`.
- Single-phase init with `PyModule_Create`, as above, is the simplest form. Multi-phase init ([PEP 489](https://peps.python.org/pep-0489/)) is needed for subinterpreters. It is also where a module declares free-threading support; see [[pitfalls]].

## The limited API

Define `Py_LIMITED_API` before including `Python.h` to build against the stable ABI. One wheel then works on every later CPython. For example, `#define Py_LIMITED_API 0x030B0000` targets 3.11 and later. With setuptools, also pass `py_limited_api=True` to `Extension`. See [[packaging]].
