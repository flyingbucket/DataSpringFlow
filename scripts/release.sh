#!/usr/bin/env bash
set -euo pipefail

if [ ! -f "rust/Cargo.toml" ] && [ ! -d ".git" ]; then
  echo "ERROR: no typical file detected（rust/Cargo.toml or .git）。"
  echo "Make sure you ar running this script under the root path of this project DataSpringFlow ！"
  exit 1
fi

if [[ "${0}" != "./scripts/release.sh" && "${0}" != "scripts/release.sh" ]]; then
  echo "ERROR: don't enter dir \`scripts\` to run this script！"
  echo "Run this script under the root path of this project: ./scripts/release.sh"
  exit 1
fi

# Release signing is deliberately outside the container. Only the public
# verification key is supplied to Cargo. Never mount a private key under /io.
PUBLISH=0
if [[ "${1:-}" == --publish ]]; then PUBLISH=1; shift; fi
[[ $# -eq 0 ]] || { echo "Usage: ./scripts/release.sh [--publish]" >&2; exit 2; }
RELEASE_KEY=$(sed -n '2p' scripts/release.pub)
: "${RELEASE_KEY:?Missing release public key}"
: "${DSF_UPDATE_PUBLIC_KEY:=$RELEASE_KEY}"
if (( PUBLISH )) && [[ "$DSF_UPDATE_PUBLIC_KEY" != "$RELEASE_KEY" ]]; then
  echo "Refusing to publish a build signed with a different key" >&2
  exit 1
fi
: "${DSF_SIGNING_KEY:?Set the path of the release signing key outside the repository}"
[[ -f "$DSF_SIGNING_KEY" && "$(realpath "$DSF_SIGNING_KEY")" != "$PWD/"* ]] || {
  echo "Keep the release secret key outside the source tree" >&2; exit 1;
}
command -v minisign >/dev/null || command -v rsign >/dev/null || {
  echo "Release signing requires minisign or rsign" >&2; exit 1;
}
export DSF_UPDATE_PUBLIC_KEY
DIST_DIR="dist_payload"
VERSION=$(sed -n 's/^version = "\([^"]*\)"$/\1/p' pyproject.toml)
if [[ -z "$VERSION" || "$VERSION" != "$(sed -n 's/^version = "\([^"]*\)"$/\1/p' rust/Cargo.toml)" ]]; then
  echo "ERROR: Python and Rust package versions must match."
  exit 1
fi
rm -rf "$DIST_DIR" payload.tar.gz ./release/dsf_installer_manylinux_2_28_x86_64.sh
mkdir -p "$DIST_DIR"

echo " [Step 1] Starting manylinux container and compile..."

mkdir -p .cargo_cache/rustup .cargo_cache/cargo rust/target_container

podman run --rm \
  --env DSF_UPDATE_PUBLIC_KEY \
  --env CARGO_NET_OFFLINE \
  -v "$(pwd)":/io:z \
  -v "$(pwd)/.cargo_cache/rustup:/root/.rustup:z" \
  -v "$(pwd)/.cargo_cache/cargo:/root/.cargo:z" \
  quay.io/pypa/manylinux_2_28_x86_64 bash -c "
    set -euo pipefail
    cd /io
   
    export CARGO_TARGET_DIR=\"/io/rust/target_container_release\"
    export PATH=/root/.cargo/bin:/opt/python/cp311-cp311/bin:\$PATH

    if ! command -v cargo &>/dev/null; then
        echo '--> Installing Rust toolchain (First time only)...'
        curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --default-toolchain stable
        source /root/.cargo/env
    fi
    
    echo '--> Compiling dsf binary...'
    cd rust
    cargo build --locked --release --bin dsf
    cd ..

    echo '--> Compiling manylinux wheel...'
    if ! command -v maturin &>/dev/null; then
        /opt/python/cp311-cp311/bin/pip install --quiet maturin
    fi
    
    maturin build \
        --locked \
        --interpreter /opt/python/cp311-cp311/bin/python \
        --release \
        --strip \
        --manylinux manylinux_2_28
"

echo "[Step 2] Collecting artifacts..."
cp "rust/target_container_release/release/dsf" "$DIST_DIR/"
if [[ "$("$DIST_DIR/dsf" --version)" != "dsf $VERSION" ]]; then
  echo "ERROR: Built CLI version does not match $VERSION."
  exit 1
fi
cp "rust/target_container_release/wheels/dataspringflow-${VERSION}-cp39-abi3-manylinux_2_28_x86_64.whl" "$DIST_DIR/"
cp README.md LICENSE "$DIST_DIR/" || true

echo "[Step 3] Packing installer script..."
tar -czf payload.tar.gz -C "$DIST_DIR" .
mkdir -p release
cat scripts/install_payload.sh payload.tar.gz >./release/dsf_installer_manylinux_2_28_x86_64.sh
chmod +x ./release/dsf_installer_manylinux_2_28_x86_64.sh

echo "Finished building installer: ./release/dsf_installer_manylinux_2_28_x86_64.sh"

echo "[Step 4] Auditing artifacts for sensitive paths..."

SENSITIVE_PATH="/home/flyingbucket"

echo "--> Checking dsf binary..."
if strings "./dist_payload/dsf" | grep -F "$SENSITIVE_PATH" >/dev/null; then
  echo "ERROR: Sensitive path found in binary!"
  strings "./dist_payload/dsf" | grep "$SENSITIVE_PATH" | head -n 5
  exit 1
fi
echo "--> Checking wheels..."
for wheel in "./dist_payload/"*.whl; do
  if [ -f "$wheel" ]; then
    if ! unzip -l "$wheel" >/dev/null; then
      echo "ERROR: Corrupt wheel file detected: $wheel"
      exit 1
    fi
    if unzip -p "$wheel" | strings | grep -F "$SENSITIVE_PATH" >/dev/null; then
      echo "ERROR: Sensitive path found in wheel: $wheel"
      strings "$wheel" | grep "$SENSITIVE_PATH" | head -n 5
      exit 1
    fi
  fi
done

echo "--> Checking dsf_installer_manylinux_2_28_x86_64.sh..."
if strings "./release/dsf_installer_manylinux_2_28_x86_64.sh" | grep -F "$SENSITIVE_PATH" >/dev/null; then
  echo "ERROR: Sensitive path found in installer script!"
  strings "./release/dsf_installer_manylinux_2_28_x86_64.sh" | grep "$SENSITIVE_PATH" | head -n 5
  exit 1
fi

echo "--> Audit passed: No sensitive paths detected."

echo "[Step 5] Signing release manifest..."
bash scripts/sign_release.sh "$VERSION"
if (( PUBLISH )); then
  gh release create "v$VERSION" --verify-tag --generate-notes \
    release/dsf_installer_manylinux_2_28_x86_64.sh release/SHA256SUMS release/SHA256SUMS.minisig
fi
