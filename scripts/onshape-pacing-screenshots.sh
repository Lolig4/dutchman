#!/usr/bin/env bash
# Render synthetic Onshape pacing and queued-batch confirmations in both languages.
set -uo pipefail
export RUSTUP_HOME="${RUSTUP_HOME:-$HOME/.rustup}"
export CARGO_HOME="${CARGO_HOME:-$HOME/.cargo}"
export HOME="$PWD/.lane/onshape-demo"
export TMPDIR="$PWD/.lane/tmp"
export XDG_CONFIG_HOME="$HOME/config"
export XDG_CACHE_HOME="$HOME/cache"
export XDG_DATA_HOME="$HOME/data"
export XDG_STATE_HOME="$HOME/state"
mkdir -p "$HOME" "$TMPDIR" "$XDG_CONFIG_HOME" "$XDG_CACHE_HOME" "$XDG_DATA_HOME" "$XDG_STATE_HOME"
status=0
check() {
    "$@"
    local code=$?
    echo "EXIT $code: $*"
    if (( code != 0 )); then status=1; fi
}
check cargo fmt --all --check
check cargo clippy -p dutchman-gui --all-targets --features dutchman-gui/test-support --locked -- -D warnings
export DUTCHMAN_GUI_SCREENSHOTS="$PWD/.lane/shots/onshape-pacing"
mkdir -p "$DUTCHMAN_GUI_SCREENSHOTS"
check cargo test -p dutchman-gui --features dutchman-gui/test-support --locked --test all -- --ignored --exact ui::onshape_pacing_screenshots
for name in onshape-pacing-en onshape-pacing-de onshape-batch-en onshape-batch-de; do
    file="$DUTCHMAN_GUI_SCREENSHOTS/$name.png"
    if [[ -f "$file" ]]; then wc -c "$file"; else echo "Missing PNG: $file"; status=1; fi
done
echo "EXIT=$status"
exit "$status"
