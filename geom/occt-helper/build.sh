#!/usr/bin/env bash
# Build the OCCT geometric helper process.
#
# OCCT location: set OCCT_ROOT to a prefix containing include/opencascade and
# lib/libTK*.so (e.g. a system install /usr, or an extracted package). Defaults
# to /usr. The helper links dynamically against OCCT (LGPL-2.1 with exception):
# the component stays replaceable/rebuildable per its license.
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
for cand in "$LIB" "$OCCT_ROOT/lib64" "$OCCT_ROOT/lib/x86_64-linux-gnu"; do
  [[ -d "$cand" && -e "$cand/libTKernel.so" ]] && LIBDIR="$cand" && break
done
if [[ -z "$LIBDIR" ]]; then
  echo "error: OCCT libraries not found under OCCT_ROOT=$OCCT_ROOT" >&2
  exit 1
fi

g++ -O2 -std=c++17 -Wall -Wextra \
  -I"$INC" \
  "$HERE/occt_helper.cpp" \
  -o "$OUT" \
  -L"$LIBDIR" \
  -lTKernel -lTKMath -lTKG3d -lTKBRep -lTKTopAlgo -lTKPrim -lTKBO -lTKBool \
  -lTKGeomBase -lTKG2d -lTKMesh -lTKShHealing -lTKGeomAlgo \
  -Wl,--disable-new-dtags -Wl,-rpath,"$LIBDIR"
echo "built $OUT (OCCT at $OCCT_ROOT)"