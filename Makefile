.PHONY: build test test-rust test-stub check run venv dev stub image serve-image

build:
	cargo build --workspace

# Both suites run even if one fails; `make test` fails if either does.
test:
	$(MAKE) -k test-rust test-stub

test-rust:
	cargo test --workspace

# Needs uv; installs pytest only, not the kernels.
test-stub:
	uv run --project compute-stub --only-group dev pytest -q compute-stub

check:
	cargo fmt --all --check
	cargo clippy --workspace --all-targets -- -D warnings

# demo/ is a sample vault. Sync stays off there: it needs `sync = true` in
# demo/.katib/config.toml, which is not set.
VAULT ?= demo

# Exports go to build/out/ here, not into the vault (KATIB_OUT).
run:
	KATIB_OUT="$(CURDIR)/build/out" cargo run -p katib -- "$(VAULT)"

# Python with Jupyter, and an R library with IRkernel and the demo package, in
# compute-stub/.venv (docs/dev/computations.md 4.4). Needs uv, R, and network once.
VENV := compute-stub/.venv
RLIB := $(abspath $(VENV))/lib/R/library

venv: $(VENV)/.katib-ready

$(VENV)/.katib-ready: compute-stub/pyproject.toml compute-stub/uv.lock $(shell find compute-stub/acmereports -type f)
	uv sync --project compute-stub
	mkdir -p $(RLIB) $(VENV)/share/jupyter/kernels/ir
	R_LIBS=$(RLIB) Rscript -e 'if (!requireNamespace("IRkernel", quietly = TRUE)) install.packages("IRkernel", lib = Sys.getenv("R_LIBS"), repos = "https://cloud.r-project.org")'
	R CMD INSTALL --library=$(RLIB) compute-stub/acmereports
	printf '%s\n' '{"argv": ["R", "--slave", "-e", "IRkernel::main()", "--args", "{connection_file}"],' \
		'"display_name": "R", "language": "R"}' > $(VENV)/share/jupyter/kernels/ir/kernel.json
	touch $@

# Cells run on this machine's Python and R, any cell, unchecked (docs/dev/computations.md 4.4).
dev: venv
	KATIB_COMPUTE=dev KATIB_PYTHON=$(abspath $(VENV))/bin/python R_LIBS=$(RLIB) \
		cargo run -p katib -- "$(VAULT)"

# A compute service for code cells (docs/dev/computations.md). To use it,
# add to the vault's .katib/config.toml:
#   [compute]
#   url = "http://127.0.0.1:8765"
stub:
	python3 -B compute-stub/stub.py --port 8765

# The stub and Quarto in a container (docs/dev/computations.md section 4.5).
image:
	docker build -t katib-compute compute-stub

serve-image:
	docker run --rm -p 127.0.0.1:8765:8765 --read-only --tmpfs /tmp \
		--cap-drop ALL --security-opt no-new-privileges katib-compute
