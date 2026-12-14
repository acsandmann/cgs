#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/.."

# Dev dependencies can mask missing framework features in tests and examples.
cargo check --lib --no-default-features
for feature in window-server layers compositor cover screencapture switcher ui tracing; do
    cargo check --lib --no-default-features --features "$feature"
done

# Check transitive dependencies too, since objc2 features can enable other frameworks.
check_absent() {
    local tree
    tree=$(cargo tree --edges normal --prefix none --features "$1")
    if grep -E "^($2) " <<< "$tree"; then
        echo "Unexpected dependencies for feature '$1'" >&2
        exit 1
    fi
}

test "$(cargo tree --edges normal --prefix none --depth 1 | wc -l)" -eq 1
check_absent window-server 'objc2|objc2-quartz-core|objc2-app-kit|objc2-screen-capture-kit|objc2-metal'
check_absent compositor 'objc2-app-kit|objc2-screen-capture-kit|objc2-metal'
check_absent ui 'objc2-screen-capture-kit|objc2-metal'
check_absent cover 'objc2-app-kit|objc2-metal|objc2-core-media|objc2-core-video'
check_absent screencapture 'objc2-app-kit'
