#!/usr/bin/env bash
# Run the Rust and TypeScript client localnet tests against the Zolana
# cli-v0.10.0 release: its CLI, prover, Photon and
# surfpool, the deployed shielded-pool v1.0.0 program and the deployed
# user-registry v1.0.0 program. Nothing here clones or builds Zolana.
#
# ZOLANA_PORT_OFFSET (default 500) shifts the localnet ports and
# ZOLANA_PROVER_URL (default http://127.0.0.1:13301) picks the prover port, so a
# run can avoid ports another checkout uses.
set -euo pipefail

repo_dir=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)
# shellcheck source=zolana-release.sh
source "$repo_dir/test-utils/zolana-release.sh"
cd "$repo_dir"
# Every Zolana Cargo pin must match the release.
check_all_pins "$repo_dir"
export ZOLANA_TEST_ARTIFACTS_DIR="${ZOLANA_TEST_ARTIFACTS_DIR:-$repo_dir/target/release-tests}"
mkdir -p "$ZOLANA_TEST_ARTIFACTS_DIR"
ZOLANA_TEST_ARTIFACTS_DIR=$(cd "$ZOLANA_TEST_ARTIFACTS_DIR" && pwd)
# The CLI caches the artifacts it downloads under $ZOLANA_CONFIG_DIR/cache.
export ZOLANA_CONFIG_DIR="$ZOLANA_TEST_ARTIFACTS_DIR/zolana-config"

# 1. The release CLI, checked against the release's SHA256SUMS.
release_dir="$ZOLANA_TEST_ARTIFACTS_DIR/$zolana_release"
cli="$ZOLANA_TEST_ARTIFACTS_DIR/bin/zolana"
install_zolana_cli "$release_dir" "$cli"

# 2. The prover, Photon, surfpool and shielded-pool program the CLI pins. It
# verifies each download and prints ZOLANA_CLI_BIN, SHIELDED_POOL_PROGRAM_PATH,
# PROVER_BIN, ZOLANA_PHOTON_BIN and SURFPOOL_BIN as NAME=path lines.
artifacts=$("$cli" dev artifacts)
while IFS='=' read -r name value; do
    case $name in
        ZOLANA_CLI_BIN | SHIELDED_POOL_PROGRAM_PATH | PROVER_BIN | ZOLANA_PHOTON_BIN | SURFPOOL_BIN)
            export "$name=$value"
            ;;
        *)
            echo "Unexpected zolana dev artifacts line: $name=$value" >&2
            exit 1
            ;;
    esac
done <<<"$artifacts"
for name in ZOLANA_CLI_BIN SHIELDED_POOL_PROGRAM_PATH PROVER_BIN ZOLANA_PHOTON_BIN SURFPOOL_BIN; do
    if [[ ! -f ${!name:-} ]]; then
        echo "zolana dev artifacts did not provide $name" >&2
        exit 1
    fi
done

# 3. The deployed user registry.
export USER_REGISTRY_PROGRAM_PATH="$ZOLANA_TEST_ARTIFACTS_DIR/$user_registry_release/spr_user_registry.so"
fetch_user_registry "$USER_REGISTRY_PROGRAM_PATH"

export ZOLANA_PROVER_AUTO_DOWNLOAD=true
export ZOLANA_PROVER_URL="${ZOLANA_PROVER_URL:-http://127.0.0.1:13301}"
export ZOLANA_PORT_OFFSET="${ZOLANA_PORT_OFFSET:-500}"
export ZOLANA_PROCESS_SCOPE_DIR="$ZOLANA_TEST_ARTIFACTS_DIR/processes"
mkdir -p "$ZOLANA_PROCESS_SCOPE_DIR" "$ZOLANA_TEST_ARTIFACTS_DIR/proving-keys"
prover_port=${ZOLANA_PROVER_URL##*:}
prover_port=${prover_port%/}
# The CLI puts the prover's metrics port at 9998 plus the prover port's offset
# from 3001.
python3 - "$prover_port" "$((9998 + prover_port - 3001))" <<'PY'
import socket
import sys
for port in sys.argv[1:]:
    with socket.socket() as listener:
        listener.bind(("127.0.0.1", int(port)))
PY
"$SURFPOOL_BIN" --version

# The client suites use test numbers 5 and 6 (LocalnetPorts::for_test).
cleanup() {
    for test_number in 5 6; do
        "$ZOLANA_CLI_BIN" test-env --stop \
            --rpc-port "$((8899 + ZOLANA_PORT_OFFSET + 1000 * test_number))" \
            --photon-port "$((8784 + ZOLANA_PORT_OFFSET + 1000 * test_number))" \
            --prover-port "$prover_port" || true
    done
}
trap cleanup EXIT

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$repo_dir/target/integration}"

# Each client suite starts its own validator and indexer and shares the release prover.
cargo test --manifest-path rust-client/Cargo.toml --test client_localnet --locked \
    -- --nocapture --test-threads=1
