#!/usr/bin/env sh
set -eu

REPO="magic-language/magic"
INSTALL_DIR="${MAGIC_INSTALL_DIR:-$HOME/.magic/bin}"
VERSION="${MAGIC_VERSION:-latest}"
Z3_VERSION="${MAGIC_Z3_VERSION:-4.13.4}"
FROM_SOURCE=0
SKIP_Z3=0
Z3_INSTALLED=0

usage() {
    cat <<'EOF'
Install the Magic (.mg) compiler to ~/.magic/bin

Usage:
  install.sh [--from-source] [--version <tag>] [--prefix <dir>] [--no-z3]

Options:
  --from-source     Build from source with cargo build --release
  --version <tag>   Release tag to download (default: latest)
  --prefix <dir>    Install directory (default: ~/.magic/bin)
  --no-z3           Skip installing bundled Z3 solver alongside magic
  -h, --help        Show this message
EOF
}

while [ "$#" -gt 0 ]; do
    case "$1" in
        --from-source)
            FROM_SOURCE=1
            shift
            ;;
        --no-z3)
            SKIP_Z3=1
            shift
            ;;
        --version)
            if [ "$#" -lt 2 ]; then
                echo "magic install: --version requires an argument" >&2
                exit 2
            fi
            VERSION="$2"
            shift 2
            ;;
        --prefix)
            if [ "$#" -lt 2 ]; then
                echo "magic install: --prefix requires an argument" >&2
                exit 2
            fi
            INSTALL_DIR="$2"
            shift 2
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            echo "magic install: unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
    esac
done

detect_target() {
    os="$(uname -s)"
    arch="$(uname -m)"
    case "${os}:${arch}" in
        Darwin:arm64|Darwin:aarch64)
            echo "aarch64-apple-darwin"
            ;;
        Linux:x86_64|Linux:amd64)
            echo "x86_64-unknown-linux-gnu"
            ;;
        Linux:aarch64|Linux:arm64)
            echo "aarch64-unknown-linux-gnu"
            ;;
        *)
            echo ""
            ;;
    esac
}

detect_z3_asset() {
    os="$(uname -s)"
    arch="$(uname -m)"
    case "${os}:${arch}" in
        Darwin:arm64|Darwin:aarch64)
            echo "z3-${Z3_VERSION}-arm64-osx-13.7.1.zip"
            ;;
        Darwin:x86_64|Darwin:amd64)
            echo "z3-${Z3_VERSION}-x64-osx-13.7.1.zip"
            ;;
        Linux:x86_64|Linux:amd64)
            echo "z3-${Z3_VERSION}-x64-glibc-2.35.zip"
            ;;
        Linux:aarch64|Linux:arm64)
            echo "z3-${Z3_VERSION}-arm64-glibc-2.34.zip"
            ;;
        *)
            echo ""
            ;;
    esac
}

verify_sha256() {
    archive="$1"
    sum_file="$2"
    expected="$(awk '{print $1}' "$sum_file" | head -n 1)"
    if [ -z "$expected" ]; then
        return 0
    fi
    if command -v sha256sum >/dev/null 2>&1; then
        actual="$(sha256sum "$archive" | awk '{print $1}')"
    elif command -v shasum >/dev/null 2>&1; then
        actual="$(shasum -a 256 "$archive" | awk '{print $1}')"
    else
        return 0
    fi
    if [ "$actual" != "$expected" ]; then
        echo "magic install: checksum mismatch for $archive" >&2
        echo "  expected: $expected" >&2
        echo "  actual:   $actual" >&2
        return 1
    fi
    return 0
}

TMP_DIR="$(mktemp -d)"
cleanup() {
    rm -rf "$TMP_DIR"
}
trap cleanup EXIT INT TERM

install_binary() {
    src_bin="$1"
    mkdir -p "$INSTALL_DIR"
    cp "$src_bin" "$INSTALL_DIR/magic"
    chmod 755 "$INSTALL_DIR/magic"
}

install_z3_binary() {
    src_z3="$1"
    mkdir -p "$INSTALL_DIR"
    cp "$src_z3" "$INSTALL_DIR/z3"
    chmod 755 "$INSTALL_DIR/z3"
    Z3_INSTALLED=1
}

extract_z3_zip() {
    zip_path="$1"
    out_dir="$2"
    mkdir -p "$out_dir"
    if command -v unzip >/dev/null 2>&1; then
        unzip -q "$zip_path" "*/bin/z3" -d "$out_dir"
        return 0
    fi
    if command -v python3 >/dev/null 2>&1; then
        python3 -c '
import os, sys, zipfile
zip_path, out_dir = sys.argv[1], sys.argv[2]
with zipfile.ZipFile(zip_path) as zf:
    for name in zf.namelist():
        if name.endswith("/bin/z3"):
            dest = os.path.join(out_dir, "z3")
            with zf.open(name) as src, open(dest, "wb") as dst:
                dst.write(src.read())
            sys.exit(0)
sys.exit(1)
' "$zip_path" "$out_dir"
        return 0
    fi
    if command -v bsdtar >/dev/null 2>&1; then
        bsdtar -xf "$zip_path" -C "$out_dir" "*/bin/z3"
        return 0
    fi
    return 1
}

install_z3_from_release() {
    z3_asset="$(detect_z3_asset)"
    if [ -z "$z3_asset" ]; then
        echo "No prebuilt Z3 release for $(uname -s)/$(uname -m); skipping bundled Z3." >&2
        return 0
    fi
    if ! command -v curl >/dev/null 2>&1; then
        echo "curl not found; skipping bundled Z3." >&2
        return 0
    fi
    z3_url="https://github.com/Z3Prover/z3/releases/download/z3-${Z3_VERSION}/${z3_asset}"
    z3_zip="$TMP_DIR/$z3_asset"
    z3_extract="$TMP_DIR/z3-extract"
    echo "Downloading ${z3_url} ..."
    if curl -fsSL "$z3_url" -o "$z3_zip"; then
        if extract_z3_zip "$z3_zip" "$z3_extract"; then
            z3_bin="$(find "$z3_extract" -type f -name z3 | head -n 1)"
            if [ -n "$z3_bin" ] && [ -f "$z3_bin" ]; then
                install_z3_binary "$z3_bin"
                return 0
            fi
        else
            echo "magic install: unzip, python3, or bsdtar is required to extract Z3; skipping bundled Z3." >&2
            return 0
        fi
    fi
    echo "magic install: failed to install bundled Z3; install Z3 manually or re-run install.sh." >&2
    return 0
}

build_from_source() {
    if ! command -v cargo >/dev/null 2>&1; then
        echo "magic install: cargo is required for --from-source (install Rust via https://rustup.rs)" >&2
        exit 1
    fi
    if [ -f "./Cargo.toml" ] && grep -q 'name = "magic"' ./Cargo.toml 2>/dev/null; then
        src_dir="$PWD"
    else
        if ! command -v git >/dev/null 2>&1; then
            echo "magic install: git is required to clone ${REPO}" >&2
            exit 1
        fi
        src_dir="$TMP_DIR/magic"
        echo "Cloning https://github.com/${REPO}.git ..."
        git clone --depth 1 "https://github.com/${REPO}.git" "$src_dir"
    fi
    echo "Building magic from source with cargo build --release ..."
    (cd "$src_dir" && cargo build --release --locked)
    install_binary "$src_dir/target/release/magic"
}

TARGET="$(detect_target)"
INSTALLED=0

if [ "$FROM_SOURCE" -eq 0 ] && [ -n "$TARGET" ]; then
    if command -v curl >/dev/null 2>&1; then
        ARCHIVE_NAME="magic-${TARGET}.tar.gz"
        if [ "$VERSION" = "latest" ]; then
            BASE_URL="https://github.com/${REPO}/releases/latest/download"
        else
            BASE_URL="https://github.com/${REPO}/releases/download/${VERSION}"
        fi
        ARCHIVE_PATH="$TMP_DIR/$ARCHIVE_NAME"
        SUM_PATH="$TMP_DIR/${ARCHIVE_NAME}.sha256"
        echo "Downloading ${BASE_URL}/${ARCHIVE_NAME} ..."
        if curl -fsSL "${BASE_URL}/${ARCHIVE_NAME}" -o "$ARCHIVE_PATH"; then
            if curl -fsSL "${BASE_URL}/${ARCHIVE_NAME}.sha256" -o "$SUM_PATH" 2>/dev/null; then
                verify_sha256 "$ARCHIVE_PATH" "$SUM_PATH"
            fi
            tar -xzf "$ARCHIVE_PATH" -C "$TMP_DIR"
            if [ -f "$TMP_DIR/magic/magic" ]; then
                install_binary "$TMP_DIR/magic/magic"
                if [ "$SKIP_Z3" -eq 0 ] && [ ! -f "$INSTALL_DIR/z3" ] && [ -f "$TMP_DIR/magic/z3" ]; then
                    install_z3_binary "$TMP_DIR/magic/z3"
                fi
                INSTALLED=1
            elif [ -f "$TMP_DIR/magic" ]; then
                install_binary "$TMP_DIR/magic"
                if [ "$SKIP_Z3" -eq 0 ] && [ ! -f "$INSTALL_DIR/z3" ] && [ -f "$TMP_DIR/z3" ]; then
                    install_z3_binary "$TMP_DIR/z3"
                fi
                INSTALLED=1
            else
                echo "magic install: release archive did not contain a magic binary" >&2
                exit 1
            fi
        else
            echo "Prebuilt release not available for ${TARGET}; falling back to --from-source." >&2
        fi
    else
        echo "curl not found; falling back to --from-source." >&2
    fi
fi

if [ "$INSTALLED" -eq 0 ]; then
    if [ "$FROM_SOURCE" -eq 0 ] && [ -z "$TARGET" ]; then
        echo "No prebuilt release for $(uname -s)/$(uname -m); building from source." >&2
    fi
    build_from_source
fi

if [ "$SKIP_Z3" -eq 0 ] && [ ! -f "$INSTALL_DIR/z3" ]; then
    install_z3_from_release
fi

echo ""
echo "Installed magic to ${INSTALL_DIR}/magic"
"$INSTALL_DIR/magic" --version || true
if [ "$Z3_INSTALLED" -eq 1 ]; then
    echo "Installed z3 to ${INSTALL_DIR}/z3"
    "$INSTALL_DIR/z3" --version || true
fi

case ":${PATH}:" in
    *":${INSTALL_DIR}:"*)
        ;;
    *)
        echo ""
        echo "Add Magic to your PATH:"
        echo "  export PATH=\"${INSTALL_DIR}:\$PATH\""
        echo ""
        echo "To persist it, add that line to ~/.zshrc (macOS) or ~/.bashrc (Linux)."
        ;;
esac

echo ""
echo "Get started:"
echo "  magic init hello && cd hello"
echo "  magic check main.mg && magic test main.mg && magic run main.mg"
