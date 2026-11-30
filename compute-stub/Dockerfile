# The compute stub with Quarto and Jupyter kernels for Python and R, as one image
# (docs/dev/computations.md section 4.5).
#
#   docker build -t katib-compute compute-stub
#   docker run --rm -p 127.0.0.1:8765:8765 --read-only --tmpfs /tmp \
#     --cap-drop ALL --security-opt no-new-privileges katib-compute
#
# Python, Jupyter, R and IRkernel come from Debian, so their versions fit together.

FROM debian:bookworm-slim

ARG QUARTO_VERSION=1.10.18
ARG TARGETARCH
# From quarto-${QUARTO_VERSION}-checksums.txt on the release page, pinned here so a
# changed download fails the build.
ARG QUARTO_SHA256_amd64=4bdf5a17df300003beb2f8f0e4dfe568e2ca0ff91318220c8537d2655015c430
ARG QUARTO_SHA256_arm64=ed3f70f63ee12b290ea1e38da08aa7c74c6843f6bed6df828e1e1652ef6d7d98

RUN set -eu; \
    arch="${TARGETARCH:-amd64}"; \
    case "$arch" in \
      amd64) sum="$QUARTO_SHA256_amd64" ;; \
      arm64) sum="$QUARTO_SHA256_arm64" ;; \
      *) echo "no Quarto build for $arch" >&2; exit 1 ;; \
    esac; \
    apt-get update; \
    apt-get install -y --no-install-recommends \
      ca-certificates curl \
      python3 python3-jupyter-client python3-ipykernel \
      r-base-core r-cran-irkernel r-cran-repr r-cran-jsonlite; \
    deb="quarto-${QUARTO_VERSION}-linux-${arch}.deb"; \
    curl -fsSLo "/tmp/$deb" "https://github.com/quarto-dev/quarto-cli/releases/download/v${QUARTO_VERSION}/$deb"; \
    echo "$sum  /tmp/$deb" | sha256sum -c -; \
    apt-get install -y --no-install-recommends "/tmp/$deb"; \
    rm "/tmp/$deb"; \
    apt-get purge -y curl; \
    apt-get autoremove -y; \
    rm -rf /var/lib/apt/lists/*

# IRkernel's spec, written directly: `IRkernel::installspec()` needs the `jupyter` command.
RUN mkdir -p /usr/local/share/jupyter/kernels/ir && \
    printf '%s\n' '{"argv": ["R", "--slave", "-e", "IRkernel::main()", "--args", "{connection_file}"],' \
      '"display_name": "R", "language": "R"}' > /usr/local/share/jupyter/kernels/ir/kernel.json

WORKDIR /app
COPY acmereports /tmp/acmereports
RUN R CMD INSTALL /tmp/acmereports && rm -rf /tmp/acmereports
COPY stub.py acme_reports.py ./

RUN useradd --create-home --uid 10001 katib
USER katib
# Quarto, Deno and the kernels write caches and connection files; with --read-only
# only /tmp is writable.
ENV HOME=/tmp \
    XDG_CACHE_HOME=/tmp/cache \
    JUPYTER_RUNTIME_DIR=/tmp/jupyter \
    PYTHONDONTWRITEBYTECODE=1 \
    PYTHONUNBUFFERED=1
EXPOSE 8765
# 0.0.0.0 inside the container; publish it on the host's loopback (`-p 127.0.0.1:...`).
CMD ["python3", "stub.py", "--host", "0.0.0.0", "--port", "8765"]
