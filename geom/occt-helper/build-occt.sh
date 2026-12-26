#!/usr/bin/env bash
# Build the part of Open CASCADE the helper needs, from the official sources.
#
# Only the modelling toolkits: no visualization, no data exchange, no third-party
# libraries. Used where the system has no OCCT, or an older one (packages are
# built on Ubuntu 22.04, which ships 7.5).
#
# Usage: ./build-occt.sh <install-prefix>
# Then:  OCCT_ROOT=<install-prefix> ./build.sh
set -euo pipefail

VERSION=7.9.3
TAG="V${VERSION//./_}"
SHA256=5ecf094ec6b12d5413dfb851d8c3590c354058aee556e32e408bdfbf8c357d57
URL="https://github.com/Open-Cascade-SAS/OCCT/archive/refs/tags/$TAG.tar.gz"

PREFIX="${1:?usage: build-occt.sh <install-prefix>}"
if [[ -e "$PREFIX/lib/libTKernel.so" || -e "$PREFIX/lib/libTKernel.dylib" ]]; then
  echo "OCCT already installed in $PREFIX"
  exit 0
fi
mkdir -p "$PREFIX"
PREFIX="$(cd "$PREFIX" && pwd)"
JOBS="${JOBS:-$(getconf _NPROCESSORS_ONLN)}"
WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT

curl --fail --location --silent --show-error --retry 3 -o "$WORK/occt.tar.gz" "$URL"
if command -v sha256sum >/dev/null; then sum=(sha256sum); else sum=(shasum -a 256); fi
echo "$SHA256  $WORK/occt.tar.gz" | "${sum[@]}" -c -
tar -xzf "$WORK/occt.tar.gz" -C "$WORK"

cmake -S "$WORK/OCCT-${TAG#V}" -B "$WORK/build" \
  -DCMAKE_BUILD_TYPE=Release \
  -DCMAKE_INSTALL_PREFIX="$PREFIX" \
  -DINSTALL_DIR="$PREFIX" \
  -DINSTALL_DIR_LAYOUT=Unix \
  -DBUILD_LIBRARY_TYPE=Shared \
  -DBUILD_MODULE_FoundationClasses=ON \
  -DBUILD_MODULE_ModelingData=ON \
  -DBUILD_MODULE_ModelingAlgorithms=ON \
  -DBUILD_MODULE_Visualization=OFF \
  -DBUILD_MODULE_ApplicationFramework=OFF \
  -DBUILD_MODULE_DataExchange=OFF \
  -DBUILD_MODULE_DETools=OFF \
  -DBUILD_MODULE_Draw=OFF \
  -DBUILD_DOC_Overview=OFF \
  -DUSE_FREETYPE=OFF -DUSE_TK=OFF -DUSE_TBB=OFF -DUSE_OPENGL=OFF -DUSE_XLIB=OFF
cmake --build "$WORK/build" --parallel "$JOBS"
cmake --install "$WORK/build"
# The licence and its exception travel with the libraries.
cp "$WORK/OCCT-${TAG#V}/LICENSE_LGPL_21.txt" "$WORK/OCCT-${TAG#V}/OCCT_LGPL_EXCEPTION.txt" "$PREFIX/"
echo "installed OCCT $VERSION in $PREFIX"
