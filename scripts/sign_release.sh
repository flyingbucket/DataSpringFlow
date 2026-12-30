#!/usr/bin/env bash
set -euo pipefail
version=${1:?Supply the release version without a leading v}
key=$(realpath "${DSF_SIGNING_KEY:?Missing signing key}")
: "${DSF_UPDATE_PUBLIC_KEY:?Missing public key}"
cd release
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
sha256sum dsf_installer_manylinux_2_28_x86_64.sh > "$tmp/SHA256SUMS"
if command -v minisign >/dev/null; then
  minisign -S -s "$key" -m "$tmp/SHA256SUMS" -t "dsf v$version"
  minisign -V -P "$DSF_UPDATE_PUBLIC_KEY" -m "$tmp/SHA256SUMS"
else
  rsign sign -s "$key" -P "$DSF_UPDATE_PUBLIC_KEY" -t "dsf v$version" "$tmp/SHA256SUMS"
  rsign verify -P "$DSF_UPDATE_PUBLIC_KEY" "$tmp/SHA256SUMS"
fi
mv -f "$tmp/SHA256SUMS" "$tmp/SHA256SUMS.minisig" .
