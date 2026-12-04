#!/usr/bin/env bash
set -euo pipefail

VERSION="0.8.0"
BASE_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$BASE_DIR"
DIST_DIR="$BASE_DIR/dist"

echo "=== Building Kotlin3 v$VERSION Distribution Packages ==="
mkdir -p "$DIST_DIR"
rm -rf "$DIST_DIR"/*

ZIG_BIN="$BASE_DIR/zigk3/zig-out/bin/k3"
echo "--> Compiling Linux x86_64 release binary (Zig .fast)..."
(cd "$BASE_DIR/zigk3" && zig build -Doptimize=fast)

if [[ "${BUILD_WINDOWS:-0}" == "1" ]]; then
    echo "--> Cross-compiling Windows x86_64 release binary (Zig .fast)..."
    (cd "$BASE_DIR/zigk3" && zig build -Dtarget=x86_64-windows-gnu -Doptimize=fast)
    if command -v wixl >/dev/null 2>&1; then
        wixl -o "$DIST_DIR/kotlin3-v$VERSION-windows-x64.msi" "$BASE_DIR/installer/windows/k3.wxs"
    fi
    if command -v zip >/dev/null 2>&1 && [[ -f "$BASE_DIR/zigk3/zig-out/bin/k3.exe" ]]; then
        zip -j "$DIST_DIR/kotlin3-v$VERSION-windows-x64.zip" "$BASE_DIR/zigk3/zig-out/bin/k3.exe"
    fi
fi

if command -v dpkg-deb >/dev/null 2>&1; then
    echo "--> Building Debian / Ubuntu .deb package..."
    DEB_ROOT="$DIST_DIR/deb_root"
    rm -rf "$DEB_ROOT"
    mkdir -p "$DEB_ROOT/DEBIAN" "$DEB_ROOT/usr/local/bin"
    chmod 755 "$DEB_ROOT" "$DEB_ROOT/DEBIAN" "$DEB_ROOT/usr" "$DEB_ROOT/usr/local" "$DEB_ROOT/usr/local/bin"
    cat << EOF > "$DEB_ROOT/DEBIAN/control"
Package: kotlin3
Version: $VERSION
Section: devel
Priority: optional
Architecture: amd64
Maintainer: Kotlin3 Project <https://github.com/babar-xagi/kotlin3>
Description: Fast, zero-Gradle, zero-Maven Kotlin CLI, package manager, and runtime in Zig & Kotlin
EOF
    chmod 644 "$DEB_ROOT/DEBIAN/control"
    cp "$ZIG_BIN" "$DEB_ROOT/usr/local/bin/k3"
    chmod 755 "$DEB_ROOT/usr/local/bin/k3"
    dpkg-deb --build --root-owner-group "$DEB_ROOT" "$DIST_DIR/kotlin3_${VERSION}_amd64.deb"
    rm -rf "$DEB_ROOT"
fi

echo "--> Packaging Linux tar.gz archive..."
tar -czf "$DIST_DIR/kotlin3-v$VERSION-linux-x86_64.tar.gz" -C "$BASE_DIR/zigk3/zig-out/bin" k3

echo "=== Distribution Packages Created in $DIST_DIR ==="
ls -lh "$DIST_DIR"
