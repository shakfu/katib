# vendor

Copies of q2 crates that katib patches in on the `q2-core` branch (docs/dev/q2-integration.md).

`quarto-system-runtime`: q2 at `febe348`, with two changes, redone on each q2 bump:

- `wasm-bindgen-futures = "=0.4.58"` relaxed to `"0.4"`. The exact pin (wasm32 only, for q2's hub client) forces `wasm-bindgen` 0.2.108; gpui-kit 0.11 needs 0.2.120 or later.
- Fields inherited from q2's workspace written out, and `quarto-util` taken from q2 by git at the same commit.
