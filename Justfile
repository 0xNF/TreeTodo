# Without it, Tauri compiles for development: the window would look for a development server.
production := "tauri/custom-protocol"

# List the available recipes
default:
    @just --list

# Building needs the libraries of GTK 3 and WebKitGTK 4.1, which `nix develop` has.
# Install the tools that a release needs
setup:
    @command -v mise > /dev/null || { echo "Install mise first: https://mise.jdx.dev"; exit 1; }
    mise install

# Build the debug binary with cargo
build:
    cargo build

# Run the desktop app, or a headless command: `just run list`, `just run add "Buy milk"`
run *args:
    cargo run -- {{ args }}

# Run the test suite, optionally filtered: `just test swap`
test *args:
    cargo test {{ args }}

# Lint with clippy, treating warnings as errors
lint:
    cargo clippy --all-targets -- -D warnings

# Format Rust and Nix sources
fmt:
    cargo fmt
    nix fmt -- flake.nix

# Everything that should pass before committing: formatting, lints, tests
check:
    cargo fmt --check
    just lint
    just test

# Build for production into dist/: the binary and its SBOM (CycloneDX). Default target: this machine
release target=`rustc -vV | sed -n 's/^host: //p'`:
    #!/usr/bin/env bash
    set -euo pipefail
    # The commit's time instead of the clock, for the SBOM and any tool that writes a date.
    if time=$(git log -1 --format=%ct 2>/dev/null); then export SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-$time}"; fi
    cargo build --release --locked --features "{{ production }}" --target "{{ target }}"
    rm -rf dist
    mkdir dist
    built="${CARGO_TARGET_DIR:-target}/{{ target }}/release/treetodo"
    if [ -f "$built.exe" ]; then built="$built.exe"; fi
    cp "$built" dist/
    mise exec -- cargo cyclonedx --features "{{ production }}" --format json --spec-version 1.5 --describe binaries --target "{{ target }}"
    # The tool records where the source was on this machine; that is nobody's business.
    sed "s|file://$PWD|file://.|g" treetodo_bin.cdx.json > dist/treetodo.cdx.json
    rm treetodo_bin.cdx.json
    ls -l dist

# Build the last commit twice, as on two machines, and fail unless binary and SBOM are identical
reproduce:
    #!/usr/bin/env bash
    set -euo pipefail
    # Not in /tmp, which is often kept in memory.
    cache="${XDG_CACHE_HOME:-$HOME/.cache}"
    mkdir -p "$cache"
    tmp=$(mktemp -d "$cache/reproduce.XXXXXX")
    trap 'rm -rf "$tmp"' EXIT
    export MISE_TRUSTED_CONFIG_PATHS="$tmp"
    unset CARGO_TARGET_DIR
    # An export and not a clone, so that this also works in a subfolder of a repository.
    export GIT_COMMIT=$(git rev-parse --short=12 HEAD) SOURCE_DATE_EPOCH=$(git log -1 --format=%ct)
    # The second copy gets a Cargo home of its own, since paths into it are what usually differs.
    mkdir "$tmp/cargo-home"
    for f in config.toml credentials.toml; do
        if [ -f "${CARGO_HOME:-$HOME/.cargo}/$f" ]; then ln -s "${CARGO_HOME:-$HOME/.cargo}/$f" "$tmp/cargo-home/"; fi
    done
    # One after the other: a single build of Tauri keeps the whole machine busy.
    for copy in a another/folder; do
        mkdir -p "$tmp/$copy"
        git archive HEAD . | tar -x -C "$tmp/$copy"
        if [ "$copy" != a ]; then export CARGO_HOME="$tmp/cargo-home"; fi
        (cd "$tmp/$copy" && just release > "$tmp/build.log" 2>&1) || { tail -n 20 "$tmp/build.log"; exit 1; }
    done
    diff -r "$tmp/a/dist" "$tmp/another/folder/dist"
    (cd "$tmp/a/dist" && sha256sum *)
    echo "Reproducible ✓"

# Build the Nix package into ./result
nix-build:
    nix build -L

# Run the Nix-built app: `just nix-run list`
nix-run *args:
    nix run . -- {{ args }}

# Install the Nix package into your user profile (binary, desktop entry, icon),
# or rebuild it from the current checkout if it is already installed
install:
    if nix profile list --json | grep -q '"treetodo":'; then nix profile upgrade treetodo; else nix profile add .; fi

# Remove it from your user profile again
uninstall:
    nix profile remove treetodo

# Evaluate and check the flake
nix-check:
    nix flake check

# Update flake.lock to the latest nixpkgs
nix-update:
    nix flake update

# Remove cargo and Nix build outputs
clean:
    cargo clean
    rm -f result
    rm -rf dist
