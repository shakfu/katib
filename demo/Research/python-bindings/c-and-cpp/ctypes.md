---
tags: [python, ffi, c]
---
# ctypes

[ctypes](https://docs.python.org/3/library/ctypes.html) is in the standard library. It loads a shared library at run time and calls its functions. It needs no compiler and no build step. It reads no header either, so you declare each signature by hand.

## Calling mathlib

Build `libmathlib.so` as in [[Research/python-bindings/c-and-cpp]], then:

```python
import ctypes

lib = ctypes.CDLL("./libmathlib.so")

lib.add.argtypes = [ctypes.c_int, ctypes.c_int]
lib.add.restype = ctypes.c_int

lib.sum.argtypes = [ctypes.POINTER(ctypes.c_double), ctypes.c_size_t]
lib.sum.restype = ctypes.c_double

print(lib.add(2, 3))  # 5

xs = (ctypes.c_double * 3)(1.0, 2.0, 3.5)
print(lib.sum(xs, len(xs)))  # 6.5
```

With NumPy, pass the array's buffer without copying:

```python
import numpy as np

arr = np.ascontiguousarray([1.0, 2.0, 3.5], dtype=np.float64)
ptr = arr.ctypes.data_as(ctypes.POINTER(ctypes.c_double))
print(lib.sum(ptr, arr.size))
```

## Structs and callbacks

```python
class Point(ctypes.Structure):
    _fields_ = [("x", ctypes.c_double), ("y", ctypes.c_double)]

# A C callback type: int (*)(int)
Callback = ctypes.CFUNCTYPE(ctypes.c_int, ctypes.c_int)

@Callback
def twice(n):
    return 2 * n
```

Keep a reference to `twice` while C code can still call it. If Python collects it, the next call crashes.

## Pitfalls

- Without `restype`, ctypes assumes the function returns `int`. On a 64-bit platform this cuts a returned pointer to 32 bits.
- A wrong `argtypes` entry is not an error. It corrupts the call or crashes the interpreter.
- `ctypes.util.find_library("m")` finds a system library by its short name, but works differently on each platform.
- On Windows, use `ctypes.WinDLL` for `stdcall` functions such as the Win32 API.
- ctypes releases the GIL during each call through `CDLL`. `PyDLL` keeps it, for functions that call back into the C API.

See also [[cffi]], which reads C declarations instead of `argtypes`.
