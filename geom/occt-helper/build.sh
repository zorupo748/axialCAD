#!/usr/bin/env bash
# Build the OCCT geometric helper process.
#
# OCCT location: set OCCT_ROOT to a prefix containing include/opencascade and
# lib/libTK*.so (e.g. a system install /usr, or an extracted package). Defaults
# to /usr. The helper links dynamically against OCCT (LGPL-2.1 with exception):
# the component stays replaceable/rebuildable per its license.
#
# OCCT_RPATH overrides where the binary looks for the libraries at run time
# (default: the libraries it was linked with); packages pass '$ORIGIN/lib'.
#
# Usage: ./build.sh [output-path]
set -euo pipefail
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
OCCT_ROOT="${OCCT_ROOT:-/usr}"
OUT="${1:-$HERE/occt-helper}"

INC="$OCCT_ROOT/include/opencascade"
LIB="$OCCT_ROOT/lib"
if [[ ! -d "$INC" ]]; then
  # multiarch / other layouts
  for cand in "$OCCT_ROOT/include/opencascade" "$OCCT_ROOT/inc" "$OCCT_ROOT/include"; do
    [[ -d "$cand" ]] && INC="$cand" && break
  done
fi
if [[ ! -d "$INC" ]]; then
  echo "error: OCCT headers not found under OCCT_ROOT=$OCCT_ROOT (set OCCT_ROOT)" >&2
  exit 1
fi
LIBDIR=""
for cand in "$LIB" "$OCCT_ROOT/lib64" "$OCCT_ROOT/lib/$(uname -m)-linux-gnu"; do
  [[ -d "$cand" && ( -e "$cand/libTKernel.so" || -e "$cand/libTKernel.dylib" ) ]] && LIBDIR="$cand" && break
done
if [[ -z "$LIBDIR" ]]; then
  echo "error: OCCT libraries not found under OCCT_ROOT=$OCCT_ROOT" >&2
  exit 1
fi

RPATH="${OCCT_RPATH:-$LIBDIR}"
LINK_FLAGS=()
# DT_RPATH also covers the libraries OCCT itself loads; Apple's linker has only
# the one kind.
[[ "$(uname -s)" == Darwin ]] || LINK_FLAGS+=(-Wl,--disable-new-dtags)

"${CXX:-g++}" -O2 -std=c++17 -Wall -Wextra \
  -I"$INC" \
  "$HERE/occt_helper.cpp" \
  -o "$OUT" \
  -L"$LIBDIR" \
  -lTKernel -lTKMath -lTKG3d -lTKBRep -lTKTopAlgo -lTKPrim -lTKBO -lTKBool \
  -lTKGeomBase -lTKG2d -lTKMesh -lTKShHealing -lTKGeomAlgo \
  "${LINK_FLAGS[@]}" -Wl,-rpath,"$RPATH"
echo "built $OUT (OCCT at $OCCT_ROOT)"
