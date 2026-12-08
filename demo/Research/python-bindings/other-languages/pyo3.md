---
tags: [python, ffi, rust]
---
# PyO3 and maturin

[PyO3](https://pyo3.rs) writes Python extension modules in Rust. Attribute macros generate the C API glue. Its type conversions carry the borrow and GIL rules into Rust's type system. [maturin](https://www.maturin.rs) builds the crate into a wheel.

## A new project

```sh
pip install maturin
maturin new --bindings pyo3 mathlib
cd mathlib
```

`maturin new` writes `Cargo.toml` and `pyproject.toml` pinned to the current PyO3. The parts that matter:

```toml
[lib]
name = "mathlib"
crate-type = ["cdylib"]   # a C-style shared library: the extension module

[dependencies]
pyo3 = "0.23"             # or the version maturin chose
```

## src/lib.rs

```rust
use pyo3::exceptions::PyValueError;
use pyo3::prelude::*;

/// Add two integers.
#[pyfunction]
fn add(a: i64, b: i64) -> i64 {
    a + b
}

/// Sum a sequence of floats. PyO3 copies the list into a Vec.
#[pyfunction]
fn sum(xs: Vec<f64>) -> f64 {
    xs.iter().sum()
}

/// Mean of a sequence; an empty one raises ValueError.
#[pyfunction]
fn mean(xs: Vec<f64>) -> PyResult<f64> {
    if xs.is_empty() {
        return Err(PyValueError::new_err("mean of an empty sequence"));
    }
    Ok(xs.iter().sum::<f64>() / xs.len() as f64)
}

#[pyclass]
struct Counter {
    n: i64,
}

#[pymethods]
impl Counter {
    #[new]
    #[pyo3(signature = (start = 0))]
    fn new(start: i64) -> Self {
        Counter { n: start }
    }

    fn inc(&mut self) {
        self.n += 1;
    }

    #[getter]
    fn value(&self) -> i64 {
        self.n
    }
}

#[pymodule]
fn mathlib(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(add, m)?)?;
    m.add_function(wrap_pyfunction!(sum, m)?)?;
    m.add_function(wrap_pyfunction!(mean, m)?)?;
    m.add_class::<Counter>()?;
    Ok(())
}
```

```sh
maturin develop            # build and install into the active virtualenv
python -c "import mathlib; print(mathlib.add(2, 3), mathlib.mean([1, 2, 3.5]))"
maturin build --release    # build a wheel into target/wheels/
```

## Notes

- A Rust panic becomes a Python `PanicException`, not a crash.
- `Result<T, E>` maps to Python exceptions. Implement `From<E> for PyErr` to convert your own error types.
- For NumPy arrays without copying, use the [numpy](https://github.com/PyO3/rust-numpy) crate, whose `PyReadonlyArray1<f64>` borrows the buffer.
- To release the GIL around long work, use PyO3's GIL-release call (`allow_threads` in older releases). The name has changed between versions, so check the guide for yours.
- To wrap a C library from Rust, generate bindings with `bindgen`, then expose a safe API through PyO3.
- The PyO3 features `abi3-py3X` build stable-ABI wheels. See [[packaging]].
- The `Bound<'_, PyModule>` signature above is the API from PyO3 0.21 onwards. Older tutorials use `&PyModule`.
