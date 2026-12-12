set shell := ["bash", "-euo", "pipefail", "-c"]

# List the available development commands.
default:
    @just --list

# Run what CI runs: every gate test in quest.toml, each skipped when a pass for the same files is cached.
# Arguments go to `quest test`, such as `--no-cache` or `--fail-fast`.
ci *args:
    quest test --tier gate --all {{ args }}

# Lint and format-check the crate, workflows, dependency tree, and quest tree.
check *args:
    quest test --all --only lint --only actionlint --only deny --only clippy --only quest-check {{ args }}

# Run unit, integration, and doc tests.
test *args:
    quest test --all --only test {{ args }}

# Run the state-matching benchmark harness; see bench/state-matching/README.md.
bench *args:
    python3 bench/state-matching/run.py {{ args }}

# Assemble kla.kixel.me with the shared logo and a standalone copy of the Rust example.
site:
    rm -rf .tmp/kla-site
    mkdir -p .tmp/kla-site
    cp -R site/. .tmp/kla-site/
    cp assets/kla.svg .tmp/kla-site/
    sed '/^#\[cfg(test)\]$/,/^mod test;$/d' examples/window/main.rs > .tmp/kla-site/window.rs

# Publish the static site to its Cloudflare custom domain.
deploy-site: site
    nix shell nixpkgs#wrangler -c wrangler deploy

# Apply formatters without changing program behavior.
fix:
    quest fmt
    cargo shear --fix
    cargo sort --workspace --no-format
