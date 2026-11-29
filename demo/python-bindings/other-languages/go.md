---
tags: [python, ffi, go]
---
# Go

Go has no binding generator for Python in its toolchain. Instead, cgo builds a C shared library whose exported functions any C tool can load, such as [[ctypes]] or [[cffi]].

## A shared library from Go

`gomath.go`:

```go
package main

import "C"
import "unsafe"

//export Add
func Add(a, b C.int) C.int {
	return a + b
}

//export Sum
func Sum(xs *C.double, n C.size_t) C.double {
	values := unsafe.Slice((*float64)(unsafe.Pointer(xs)), int(n))
	var total float64
	for _, v := range values {
		total += v
	}
	return C.double(total)
}

func main() {} // required for -buildmode=c-shared
```

`unsafe.Slice` needs Go 1.17 or later. The `//export` comment must sit directly above the function, with no space after `//`.

```sh
go build -buildmode=c-shared -o libgomath.so gomath.go   # also writes libgomath.h
```

```python
import ctypes

lib = ctypes.CDLL("./libgomath.so")
lib.Add.argtypes = [ctypes.c_int, ctypes.c_int]
lib.Add.restype = ctypes.c_int
lib.Sum.argtypes = [ctypes.POINTER(ctypes.c_double), ctypes.c_size_t]
lib.Sum.restype = ctypes.c_double

print(lib.Add(2, 3))                                  # 5
print(lib.Sum((ctypes.c_double * 3)(1, 2, 3.5), 3))   # 6.5
```

## Caveats

- Loading the library starts a Go runtime in the Python process, with its own threads and garbage collector.
- cgo's pointer rules forbid C keeping a pointer to Go memory after the call returns. Return results as C values, or as C memory with a matching free function.
- Strings cross as `*C.char`. `C.CString` allocates with `malloc`, and the caller must free the result.
- Loading two Go shared libraries into one process starts two runtimes. That is not supported in general, so build one library.
- For a Go service, [[out-of-process]] with gRPC is often simpler than cgo.
