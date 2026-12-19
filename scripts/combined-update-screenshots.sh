#!/usr/bin/env bash
# Render synthetic update offers; no feed requests or installer execution.
set -euo pipefail
# Keep fixture files and screenshots independent of the worker user's home.
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export HOME=/tmp/demo
export XDG_CONFIG_HOME=/tmp/demo/config
export XDG_CACHE_HOME=/tmp/demo/cache
export XDG_DATA_HOME=/tmp/demo/data
export XDG_STATE_HOME=/tmp/demo/state
mkdir -p "$HOME"
cargo fmt --all --check
if [[ "${1:-}" == "--fmt-only" ]]; then
    exit 0
fi
if [[ "${1:-}" == "--render-only" ]]; then
    cargo clippy -p dutchman-gui --all-targets --locked -- -D warnings
    cargo test -p dutchman-gui --locked --features dutchman-gui/test-support --lib i18n::
    cargo test -p dutchman-gui --locked --features dutchman-gui/test-support --lib module_update::
    cargo test -p dutchman-gui --locked --features dutchman-gui/test-support --lib updates::
    cargo test -p dutchman-gui --locked --features dutchman-gui/test-support --lib update:: -- --skip module_update::
else
    cargo test -p dutchman-gui --locked --features dutchman-gui/test-support
fi
export DUTCHMAN_GUI_SCREENSHOTS="${DUTCHMAN_GUI_SCREENSHOTS:-$PWD/shots}"
mkdir -p "$DUTCHMAN_GUI_SCREENSHOTS"
cargo test -p dutchman-gui --locked --features dutchman-gui/test-support --lib combined_update_screenshots -- --ignored
if [[ "${1:-}" == "--render-only" ]]; then
    cargo test -p dutchman-gui --locked --features dutchman-gui/test-support --test all ui:: -- --test-threads=1 --nocapture
fi
