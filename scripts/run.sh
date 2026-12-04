#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BASE_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"

# Ensure release binary of k3 (Zig) is built
if [[ ! -f "$BASE_DIR/zigk3/zig-out/bin/k3" ]]; then
    echo "--> Compiling Kotlin3 (Zig .fast) release binary..."
    (cd "$BASE_DIR/zigk3" && zig build)
fi

# Execute benchmark runner with environment parameters
python3 "$SCRIPT_DIR/benchmark_runner.py"
