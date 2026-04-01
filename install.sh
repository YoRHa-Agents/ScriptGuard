#!/usr/bin/env bash
set -euo pipefail

REPO="YoRHa-Agents/ScriptGuard"
INSTALL_DIR="${HOME}/.local/bin"

detect_platform() {
    local os arch
    os="$(uname -s | tr '[:upper:]' '[:lower:]')"
    arch="$(uname -m)"

    case "$os" in
        linux)  os="linux" ;;
        darwin) os="macos" ;;
        *)      echo "Unsupported OS: $os" >&2; exit 1 ;;
    esac

    case "$arch" in
        x86_64|amd64)   arch="x86_64" ;;
        aarch64|arm64)   arch="aarch64" ;;
        *)               echo "Unsupported architecture: $arch" >&2; exit 1 ;;
    esac

    if [ "$os" = "linux" ] && [ "$arch" = "x86_64" ]; then
        echo "scriptguard-linux-x86_64"
    elif [ "$os" = "linux" ] && [ "$arch" = "aarch64" ]; then
        echo "scriptguard-linux-aarch64"
    elif [ "$os" = "macos" ] && [ "$arch" = "aarch64" ]; then
        echo "scriptguard-macos-aarch64"
    else
        echo "Unsupported platform: ${os}-${arch}" >&2
        exit 1
    fi
}

main() {
    local artifact version url tmpdir

    artifact="$(detect_platform)"
    echo "Detected platform: ${artifact}"

    version="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" | grep '"tag_name"' | head -1 | cut -d'"' -f4)"
    if [ -z "$version" ]; then
        echo "Failed to detect latest version" >&2
        exit 1
    fi
    echo "Latest version: ${version}"

    url="https://github.com/${REPO}/releases/download/${version}/${artifact}.tar.gz"
    echo "Downloading: ${url}"

    tmpdir="$(mktemp -d)"
    trap 'rm -rf "$tmpdir"' EXIT

    curl -fsSL "$url" | tar xz -C "$tmpdir"

    mkdir -p "$INSTALL_DIR"
    mv "${tmpdir}/${artifact}" "${INSTALL_DIR}/scriptguard"
    chmod +x "${INSTALL_DIR}/scriptguard"

    echo ""
    echo "ScriptGuard ${version} installed to ${INSTALL_DIR}/scriptguard"
    echo ""

    if ! echo "$PATH" | tr ':' '\n' | grep -qx "$INSTALL_DIR"; then
        echo "Add ${INSTALL_DIR} to your PATH:"
        echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
    fi
}

main "$@"
