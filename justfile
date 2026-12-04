#!/usr/bin/env just --justfile
#
# The model checker, invoked from the repo root as `just kla <recipe>`. Its own workspace
# on moq's stable toolchain, which its rust-toolchain.toml pins.

set shell := ["bash", "-euo", "pipefail", "-c"]

# Clippy enforced from the compile itself, which the tests share.
clippy := "CARGO_BUILD_WARNINGS=deny RUSTC_WORKSPACE_WRAPPER=" + quote(require("clippy-driver"))

default:
    @just --list

# Lint and format-check the checker.
check:
    cargo clippy --locked --all-targets -- -D warnings
    just lint

# Everything `check` verifies besides the clippy compile, which `test` enforces in one pass.
lint:
    cargo fmt --all --check
    cargo shear
    cargo sort --workspace --check --no-format

# Run the unit tests, enforcing clippy from the same compile, then the doctests nextest cannot run.
# The doctests share the prefix so their library build is clippy-checked too; the crate denies warnings in them.
test *args:
    {{ clippy }} cargo nextest run --locked {{ args }}
    {{ clippy }} cargo test --locked --doc

# Apply formatters without changing program behavior.
fix:
    cargo clippy --locked --fix --allow-staged --allow-dirty --all-targets
    cargo fmt --all
    cargo shear --fix
    cargo sort --workspace --no-format
