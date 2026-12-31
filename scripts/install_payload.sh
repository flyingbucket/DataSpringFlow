#!/usr/bin/env bash
set -euo pipefail

NO_INIT=0
if [[ "${1:-}" == --no-init ]]; then
  NO_INIT=1
  shift
  [[ $# -eq 0 ]] || { echo "Unexpected options after --no-init" >&2; exit 2; }
fi

# A rename on the destination filesystem leaves running executables intact.
atomic_install() (
  set -e
  local tmp
  tmp=$(mktemp -- "${2}.tmp.XXXXXXXX")
  trap 'rm -f -- "$tmp"' EXIT
  cat -- "$1" > "$tmp"
  chmod "$3" "$tmp"
  mv -fT -- "$tmp" "$2"
)

# Replace a directory as a whole, so no file of the previous version remains.
install_tree() (
  set -e
  local new="${2}.new" old="${2}.old"
  rm -rf -- "$new" "$old"
  cp -r -- "$1" "$new"
  chmod -R u=rwX,go=rX -- "$new"
  if [[ -e $2 ]]; then mv -T -- "$2" "$old"; fi
  mv -T -- "$new" "$2"
  rm -rf -- "$old"
)

echo "========================================="
echo "    DataSpringFlow (DSF) Setup Wizard"
echo "========================================="

# Identify current user privileges and installation mode
IS_SUDO=0
if [ "$EUID" -eq 0 ]; then
  IS_SUDO=1
  echo "[Mode] root/sudo privileges detected -> Executing System-wide Global Installation"
else
  echo "[Mode] Normal user privileges detected -> Executing User-level Local Installation"
fi

# Prepare temporary extraction directory
TMP_DIR=$(mktemp -d)
trap 'rm -rf "$TMP_DIR"' EXIT

# Locate self-extracting boundary and extract tar.gz data
MATCH=$(grep -a -n '^__ARCHIVE_BELOW__$' "$0" | cut -d ':' -f 1)
PAYLOAD_LINE=$((MATCH + 1))

tail -n +"${PAYLOAD_LINE}" "$0" | tar --no-same-owner -xzf - -C "$TMP_DIR"

#  Execute differential installation logic based on the mode
if [ "$IS_SUDO" -eq 1 ]; then
  # Global Installation
  BIN_DEST="/usr/local/bin/dsf"
  DATA_DIR="/var/lib/dataspringflow"
  PY_DIR="${DATA_DIR}/py"

  echo "--> 1. Copying binary file to system path..."
  atomic_install "$TMP_DIR/dsf" "$BIN_DEST" 0755

  echo "--> 2. Preparing global installation..."
  # Invoke your Rust CLI to establish global directories and internal database
  if (( ! NO_INIT )); then "$BIN_DEST" init --global "$@"; fi

  echo "--> 3. Deploying and sharing global Python Wheel packages..."
  mkdir -p "$PY_DIR"
  for wheel in "$TMP_DIR"/*.whl; do
    atomic_install "$wheel" "$PY_DIR/$(basename "$wheel")" 0644
  done

  version=$("$BIN_DEST" --version)
  printf '%s\n' "${version#dsf }" > "$TMP_DIR/VERSION"
  atomic_install "$TMP_DIR/VERSION" "$DATA_DIR/VERSION" 0644
  # The manual that dsf serve hosts under /docs/, when the payload carries one.
  if [[ -d $TMP_DIR/docs ]]; then install_tree "$TMP_DIR/docs" "$DATA_DIR/docs"; fi

  # Preserve the registry's setgid bit, reader restrictions and inherited ACLs.

  echo ""
  echo "========================================="
  echo "    DSF System-wide Installation Complete!"
  echo "========================================="
  echo "• Administrator CLI Path: $BIN_DEST"
  echo "• Shared Wheel Repository: $PY_DIR"
  echo "• User offline local installation command:"
  echo "  dsf venv-install            # pip in the active virtual environment"
  echo "  dsf venv-install --uv       # uv add in a project"

else
  #  Personal User Installation
  # Follow XDG spec, prioritize env variables, fallback to ~/.local/share
  XDG_DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
  USER_BIN_DIR="$HOME/.local/bin"
  BIN_DEST="${USER_BIN_DIR}/dsf"
  DATA_DIR="${XDG_DATA_HOME}/dataspringflow"
  PY_DIR="${DATA_DIR}/py"

  echo "--> 1. Copying binary file to user-level path..."
  mkdir -p "$USER_BIN_DIR"
  atomic_install "$TMP_DIR/dsf" "$BIN_DEST" 0755

  # Prompt normal user to check their PATH environment variable
  if [[ ":$PATH:" != *":$USER_BIN_DIR:"* ]]; then
    echo "Warning: $USER_BIN_DIR is not in your PATH environment variable."
    echo "         Please append it to your ~/.bashrc or ~/.config/fish/config.fish later."
  fi

  echo "--> 2. Preparing user installation..."
  # Invoke your Rust CLI to establish private configuration and database based on ProjectDirs
  if (( ! NO_INIT )); then "$BIN_DEST" init; fi

  echo "--> 3. Deploying private Python Wheel packages..."
  mkdir -p "$PY_DIR"
  for wheel in "$TMP_DIR"/*.whl; do
    atomic_install "$wheel" "$PY_DIR/$(basename "$wheel")" 0644
  done
  if [[ -d $TMP_DIR/docs ]]; then install_tree "$TMP_DIR/docs" "$DATA_DIR/docs"; fi
  # dsf init handles private permissions and any explicitly enabled audit ACL.

  echo ""
  echo "========================================="
  echo "    DSF User-level Installation Complete!"
  echo "========================================="
  echo "• Personal CLI Path: $BIN_DEST"
  echo "• Local Wheel Backup Path: $PY_DIR"
  echo "• Offline local installation command:"
  echo "  dsf venv-install            # pip in the active virtual environment"
  echo "  dsf venv-install --uv       # uv add in a project"
fi

exit 0

__ARCHIVE_BELOW__
