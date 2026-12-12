#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
if ! command -v cargo >/dev/null 2>&1 && [[ -d "${HOME}/.cargo/bin" ]]; then
    export PATH="${HOME}/.cargo/bin:${PATH}"
fi

PROFILE="${1:-debug}"
CARGO_PROFILE_ARGS=()
case "${PROFILE}" in
    debug) ;;
    release)
        CARGO_PROFILE_ARGS+=(--release)
        ;;
    *)
        echo "Usage: $0 [debug|release]" >&2
        exit 1
        ;;
esac

echo "Building devspot-core (${PROFILE})..."
cargo build --manifest-path "${ROOT_DIR}/Cargo.toml" --lib "${CARGO_PROFILE_ARGS[@]+"${CARGO_PROFILE_ARGS[@]}"}"

TARGET_DIR="${ROOT_DIR}/target/${PROFILE}"
DYLIB_PATH="${TARGET_DIR}/libdevspot_core.dylib"
STATICLIB_PATH="${TARGET_DIR}/libdevspot_core.a"

if [[ ! -f "${DYLIB_PATH}" ]]; then
    echo "Missing dylib at ${DYLIB_PATH}" >&2
    exit 1
fi
if [[ ! -f "${STATICLIB_PATH}" ]]; then
    echo "Missing staticlib at ${STATICLIB_PATH}" >&2
    exit 1
fi

TMP_OUT="$(mktemp -d)"
cleanup() {
    rm -rf "${TMP_OUT}"
}
trap cleanup EXIT

echo "Generating Swift UniFFI bindings..."
cargo run --manifest-path "${ROOT_DIR}/Cargo.toml" --bin uniffi-bindgen -- \
    generate \
    --library "${DYLIB_PATH}" \
    --language swift \
    --config "${ROOT_DIR}/uniffi.toml" \
    --out-dir "${TMP_OUT}"

GEN_DIR="${ROOT_DIR}/macos-ui/Generated"
FFI_INCLUDE_DIR="${GEN_DIR}/FFI/include"
SWIFT_DIR="${GEN_DIR}/Swift"
LIB_DIR="${GEN_DIR}/lib"

mkdir -p "${FFI_INCLUDE_DIR}" "${SWIFT_DIR}" "${LIB_DIR}"

cp "${TMP_OUT}/devspot_core.swift" "${SWIFT_DIR}/devspot_core.swift"
cp "${TMP_OUT}/devspot_coreFFI.h" "${FFI_INCLUDE_DIR}/devspot_coreFFI.h"
cp "${TMP_OUT}/devspot_coreFFI.modulemap" "${FFI_INCLUDE_DIR}/module.modulemap"
cp "${STATICLIB_PATH}" "${LIB_DIR}/libdevspot_core.a"

cat <<'EOF' > "${GEN_DIR}/FFI/shim.c"
#include "devspot_coreFFI.h"
EOF

echo "Generated Swift bindings in ${GEN_DIR}"
