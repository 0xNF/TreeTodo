# List the available recipes
default:
    @just --list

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
