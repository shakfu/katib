---
tags: [python, ffi, fortran, numpy]
---
# f2py

[f2py](https://numpy.org/doc/stable/f2py/) ships with NumPy. It reads Fortran source and generates an extension module whose functions take and return NumPy arrays. It needs a Fortran compiler such as `gfortran`.

## Wrapping a Fortran routine

`mathlib.f90`:

```fortran
subroutine vsum(xs, n, total)
  implicit none
  integer, intent(in) :: n
  double precision, intent(in) :: xs(n)
  double precision, intent(out) :: total
  total = sum(xs)
end subroutine vsum

subroutine scale(xs, n, factor)
  implicit none
  integer, intent(in) :: n
  double precision, intent(inout) :: xs(n)
  double precision, intent(in) :: factor
  xs = xs * factor
end subroutine scale
```

```sh
python -m numpy.f2py -c -m fmathlib mathlib.f90
```

```python
import numpy as np
import fmathlib

print(fmathlib.vsum([1.0, 2.0, 3.5]))  # 6.5

xs = np.array([1.0, 2.0, 3.0])
fmathlib.scale(xs, 2.0)                # changes xs in place
print(xs)                              # [2. 4. 6.]

print(fmathlib.vsum.__doc__)           # the signature f2py generated
```

f2py turns the Fortran signatures into Python ones:

- `n` becomes optional, since f2py can infer it from the length of `xs`.
- `intent(out)` arguments become return values.
- `intent(inout)` arguments must be NumPy arrays of the right type and order, which f2py changes in place.

## Notes

- Fortran stores arrays column-major. Passing a C-ordered 2-D array makes f2py copy it; create it with `np.asfortranarray` or `order="F"` to avoid that.
- A *signature file* (`.pyf`) or `!f2py` comment lines in the source adjust the interface without changing the Fortran code.
- From Python 3.12, `distutils` is gone and f2py builds with Meson instead. That needs `meson` and `ninja` installed.
- Modern Fortran can also export a C ABI with `bind(c)` from `iso_c_binding`. Any [[Research/python-bindings/c-and-cpp]] tool can then call it.
