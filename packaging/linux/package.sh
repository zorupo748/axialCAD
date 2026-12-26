#!/usr/bin/env bash
# Build and package CADCraft for Linux (<arch> is x86_64 or aarch64, or riscv64 when cross-compiling):
#
#   $DIST/cadcraft-<version>-linux-<arch>.AppImage  any distro with glibc >= the build host's
#   $DIST/cadcraft-<version>-linux-<arch>.AppImage.zsync  delta updates (needs zsyncmake)
#   $DIST/cadcraft-<version>-linux-<arch>.deb       Debian, Ubuntu, Mint, Pop!_OS, ...
#   $DIST/cadcraft-<version>-linux-<arch>.rpm       Fedora, openSUSE, RHEL, ...
#   $DIST/cadcraft-<version>-linux-<arch>.tar.gz    plain FHS-style tree (bin/, share/)
#
# Usage: packaging/linux/package.sh [--skip-build] [--without-occt] [--formats "appimage deb rpm tar"]
#
# Every package carries the solid kernel: the OCCT helper process and the OCCT libraries it loads,
# in libexec/axialcad/occt. OCCT_ROOT is the OCCT to take them from (default /usr); build one with
# geom/occt-helper/build-occt.sh where the distro has none or an old one. --without-occt leaves the
# kernel out: 3D solids then report that it is missing.
#
# Needs: cargo; nfpm for deb/rpm (https://nfpm.goreleaser.com); appimagetool for the AppImage
# (downloaded into $CARGO_TARGET_DIR if missing). Build on an old distro (CI: Ubuntu 22.04,
# glibc 2.35) so the binaries run on newer ones. Optional: desktop-file-validate, appstreamcli,
# zsyncmake (the zsync package) for the AppImage's .zsync.
set -euo pipefail
# shellcheck source=../env.sh
. "$(dirname "${BASH_SOURCE[0]}")/../env.sh"
HERE="$ROOT/packaging/linux"
APP_ID=ai.storyteller.cadcraft

SKIP_BUILD=0
WITH_OCCT=1
FORMATS="appimage deb rpm tar"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --skip-build) SKIP_BUILD=1; shift ;;
    --without-occt) WITH_OCCT=0; shift ;;
    --formats) FORMATS="$2"; shift 2 ;;
    -h | --help) sed -n '2,22p' "$0"; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

# Cross builds (CI's riscv64 job) set CROSS_ARCH, CROSS_TARGET (the Rust target), CROSS_COMPILE
# (the binutils prefix, for strip) and optionally EMULATOR (e.g. qemu-riscv64, for the smoke test).
ARCH="${CROSS_ARCH:-$(uname -m)}"
case "$ARCH" in
  riscv64) DEB_ARCH=riscv64 ;;
  x86_64) DEB_ARCH=amd64 ;;
  aarch64 | arm64) ARCH=aarch64; DEB_ARCH=arm64 ;;
  *) echo "unsupported architecture $ARCH" >&2; exit 2 ;;
esac
export CADCRAFT_MAINTAINER="${CADCRAFT_MAINTAINER:-axialCAD contributors}"
BASENAME="axialcad-$VERSION-linux-$ARCH"

echo "==> axialCAD $VERSION for Linux $ARCH ($FORMATS)"

if [[ "$SKIP_BUILD" = 0 ]]; then
  if [[ -n "${CROSS_TARGET:-}" ]]; then
    (cd "$ROOT" && cargo build --release --locked -p cadcraft -p cadcraft-cli --target "$CROSS_TARGET")
  else
    (cd "$ROOT" && cargo build --release --locked -p cadcraft -p cadcraft-cli)
  fi
fi
BIN="$CARGO_TARGET_DIR/${CROSS_TARGET:+$CROSS_TARGET/}release"
WORK="$CARGO_TARGET_DIR/linux-package"
STAGE="$WORK/root"
rm -rf "$WORK"

# Copy the OCCT libraries the helper in directory $1 needs, and those they need, into $1/lib (under
# the names the loader asks for), and set OCCT_VERSION.
copy_occt_libraries() {
  local dir="$1" libdir="" cand name found=1
  for cand in "$OCCT_ROOT/lib" "$OCCT_ROOT/lib64" "$OCCT_ROOT/lib/$(uname -m)-linux-gnu"; do
    if [[ -e "$cand/libTKernel.so" ]]; then libdir="$cand"; break; fi
  done
  [[ -n "$libdir" ]] || { echo "error: no OCCT libraries under $OCCT_ROOT" >&2; return 1; }
  while [[ "$found" = 1 ]]; do
    found=0
    while read -r name; do
      if [[ ! -e "$dir/lib/$name" ]]; then
        install -m755 "$(readlink -f "$libdir/$name")" "$dir/lib/$name"
        strip --strip-unneeded "$dir/lib/$name"
        found=1
      fi
    done < <(find "$dir" -type f \( -name occt-helper -o -name '*.so.*' \) -exec readelf -d {} + | sed -n 's/.*(NEEDED).*\[\(libTK[^]]*\)\].*/\1/p' | sort -u)
  done
  OCCT_VERSION="$(basename "$(readlink -f "$libdir/libTKernel.so")")"
  OCCT_VERSION="${OCCT_VERSION#libTKernel.so.}"
  return
}

# ---- stage an FHS tree (shared by every format) -------------------------------------------------
install -Dm755 "$BIN/cadcraft" "$STAGE/usr/bin/axialcad"
install -Dm755 "$BIN/cadcraft-cli" "$STAGE/usr/bin/axialcad-cli"
ln -s axialcad "$STAGE/usr/bin/cadcraft"
ln -s axialcad-cli "$STAGE/usr/bin/cadcraft-cli"
"${CROSS_COMPILE:-}strip" "$STAGE/usr/bin/axialcad" "$STAGE/usr/bin/axialcad-cli" 2>/dev/null || true

# The solid kernel. The helper finds its libraries in lib/ beside it, so replacing them there is
# enough to run a modified OCCT (LGPL).
if [[ "$WITH_OCCT" = 1 ]]; then
  if [[ -n "${CROSS_TARGET:-}" ]]; then
    echo "error: a cross build can't include OCCT; pass --without-occt" >&2
    exit 1
  fi
  OCCT_ROOT="${OCCT_ROOT:-/usr}"
  export OCCT_ROOT
  OCCT_DIR="$STAGE/usr/libexec/axialcad/occt"
  mkdir -p "$OCCT_DIR/lib"
  # shellcheck disable=SC2016 # $ORIGIN is for the dynamic loader
  OCCT_RPATH='$ORIGIN/lib' "$ROOT/geom/occt-helper/build.sh" "$OCCT_DIR/occt-helper"
  strip "$OCCT_DIR/occt-helper"
  copy_occt_libraries "$OCCT_DIR"
  install -m644 "$ROOT/geom/occt-helper/LICENSE-OCCT.txt" "$ROOT/geom/occt-helper/OCCT-LGPL-EXCEPTION.txt" "$OCCT_DIR/"
  cat >"$OCCT_DIR/README.txt" <<EOF
axialCAD computes 3D solids with Open CASCADE Technology $OCCT_VERSION (https://dev.opencascade.org),
used unmodified under the GNU LGPL 2.1 with the Open CASCADE exception (see the two licence files).

Sources of this version: https://github.com/Open-Cascade-SAS/OCCT/archive/refs/tags/V${OCCT_VERSION//./_}.tar.gz
Build script and helper: https://github.com/zorupo748/axialCAD/tree/main/geom/occt-helper

To run your own build of OCCT, replace the libraries in lib/ (same version), or point
AXIALCAD_OCCT_HELPER at a helper you built.
EOF
  # It must start with nothing but what is packaged here and the C and C++ runtimes: a library
  # found elsewhere on this machine would be missing on the user's.
  LINKED="$(env -u LD_LIBRARY_PATH ldd "$OCCT_DIR/occt-helper")"
  OUTSIDE="$(grep -v -e "=> $OCCT_DIR/" <<<"$LINKED" \
    | grep -vE '^[[:space:]]*(linux-vdso|/lib[^ ]*/ld-linux|lib(c|m|dl|rt|pthread|stdc\+\+|gcc_s)\.so)' || true)"
  if [[ -n "$OUTSIDE" ]]; then
    echo "error: the OCCT helper needs libraries that are not packaged:" >&2
    echo "$OUTSIDE" >&2
    exit 1
  fi
  env -u LD_LIBRARY_PATH "$OCCT_DIR/occt-helper" </dev/null
else
  warn "packaging without the OCCT solid kernel (--without-occt): 3D solids will not work"
fi

install -Dm644 "$HERE/$APP_ID.desktop" "$STAGE/usr/share/applications/$APP_ID.desktop"
install -Dm644 "$HERE/$APP_ID.mime.xml" "$STAGE/usr/share/mime/packages/$APP_ID.xml"
mkdir -p "$STAGE/usr/share/metainfo"
sed -e "s/@VERSION@/$VERSION/g" -e "s/@DATE@/$CADCRAFT_BUILD_DATE/g" \
  "$HERE/$APP_ID.metainfo.xml.in" >"$STAGE/usr/share/metainfo/$APP_ID.metainfo.xml"
mkdir -p "$STAGE/usr/share/icons"
cp -R "$ROOT/assets/app-icon/hicolor" "$STAGE/usr/share/icons/"
mkdir -p "$STAGE/usr/share/doc/cadcraft"
copy_docs "$STAGE/usr/share/doc/cadcraft"

if command -v desktop-file-validate >/dev/null; then
  desktop-file-validate "$STAGE/usr/share/applications/$APP_ID.desktop"
fi
if command -v appstreamcli >/dev/null; then
  appstreamcli validate --no-net --explain "$STAGE/usr/share/metainfo/$APP_ID.metainfo.xml"
fi

has() { local format="$1"; case " $FORMATS " in *" $format "*) return 0 ;; *) return 1 ;; esac; }

# ---- .tar.gz ------------------------------------------------------------------------------------
if has tar; then
  TAR_DIR="$WORK/tar/$BASENAME"
  mkdir -p "$TAR_DIR"
  cp -R "$STAGE/usr/"* "$TAR_DIR/"
  install -m 755 "$HERE/install.sh" "$TAR_DIR/install.sh"
  install -m 755 "$HERE/uninstall.sh" "$TAR_DIR/uninstall.sh"

  cat > "$TAR_DIR/version.env" <<EOF
CADCRAFT_VERSION="$VERSION"
CADCRAFT_BUILD_SHA="$CADCRAFT_BUILD_SHA"
CADCRAFT_BUILD_DATE="$CADCRAFT_BUILD_DATE"
CADCRAFT_ARCH="$ARCH"
EOF

  cat > "$TAR_DIR/README.txt" <<EOF
axialCAD for Linux ($ARCH)
Version: $VERSION ($CADCRAFT_BUILD_SHA)
Date:    $CADCRAFT_BUILD_DATE

INSTALLATION (Per-User, No Root Required):
1. Open a terminal in this extracted directory.
2. Run the installer:
     ./install.sh

   By default, this installs to: \$HOME/.local
   - Binaries: ~/.local/bin/axialcad, ~/.local/bin/axialcad-cli (and compatibility symlinks cadcraft, cadcraft-cli)
   - Desktop launcher: ~/.local/share/applications/$APP_ID.desktop
   - Icons: ~/.local/share/icons/hicolor/...
   - MIME / file associations: ~/.local/share/mime/packages/...
   - Documentation: ~/.local/share/doc/cadcraft/...
   - Solid kernel (Open CASCADE, LGPL): libexec/axialcad/occt inside each installed version

   Custom prefix (optional):
     ./install.sh --prefix /path/to/custom/prefix

LAUNCHING:
- Desktop Menu: Search for "axialCAD" in your desktop application menu.
- File Manager: Right-click any DWG or DXF file and choose "Open With -> axialCAD".
- Terminal:     ~/.local/bin/axialcad [drawing.dwg|drawing.dxf]
  (Ensure ~/.local/bin is in your PATH to run 'axialcad' directly; 'cadcraft' also works)

UPDATING:
To update axialCAD while keeping all your drawings, templates, and preferences intact:
1. Extract the new version package.
2. Run:
     ./install.sh --update

ROLLBACK:
To roll back to the previously installed version at any time:
     ~/.local/share/axialcad/install.sh --rollback
   or run './install.sh --rollback' from any extracted axialCAD package.

   Notice: Rolling back the binary executable does not revert configuration
   or drawing schema migrations made by a newer version.

UNINSTALLATION:
To cleanly remove axialCAD (preserving personal preferences and drawings):
     ~/.local/share/axialcad/uninstall.sh
   or run './uninstall.sh' from this package directory.
EOF

  tar -C "$WORK/tar" -czf "$DIST/$BASENAME.tar.gz" "$BASENAME"
  (cd "$DIST" && echo "$(sha256 "$BASENAME.tar.gz")  $BASENAME.tar.gz" > "$BASENAME.tar.gz.sha256")
  tar -ztvf "$DIST/$BASENAME.tar.gz" > "$DIST/$BASENAME.manifest.txt"
  echo "wrote $DIST/$BASENAME.tar.gz"
  echo "wrote $DIST/$BASENAME.tar.gz.sha256"
  echo "wrote $DIST/$BASENAME.manifest.txt"
fi

# ---- .deb / .rpm --------------------------------------------------------------------------------
if has deb || has rpm; then
  command -v nfpm >/dev/null || { echo "error: nfpm not found (https://nfpm.goreleaser.com/install/)" >&2; exit 1; }
  export VERSION
  export NFPM_ARCH="$DEB_ARCH"
  # nfpm expands env vars in fields like `version` and `arch`, but not in `contents[].src`.
  sed "s|\${STAGE}|$STAGE|g" "$HERE/nfpm.yaml" >"$WORK/nfpm.yaml"
  for fmt in deb rpm; do
    if has "$fmt"; then (cd "$ROOT" && nfpm package -f "$WORK/nfpm.yaml" -p "$fmt" -t "$DIST/$BASENAME.$fmt"); fi
  done
fi

# ---- AppImage -----------------------------------------------------------------------------------
if has appimage; then
  APPDIR="$WORK/CADCraft.AppDir"
  cp -R "$STAGE" "$APPDIR"
  mv "$APPDIR/usr/share/doc" "$WORK/doc-unused"
  ln -s usr/bin/axialcad "$APPDIR/AppRun"
  cp "$HERE/$APP_ID.desktop" "$APPDIR/$APP_ID.desktop"
  cp "$ROOT/assets/app-icon/hicolor/256x256/apps/$APP_ID.png" "$APPDIR/$APP_ID.png"
  ln -s "$APP_ID.png" "$APPDIR/.DirIcon"

  TOOL="${APPIMAGETOOL:-$(command -v appimagetool || true)}"
  if [[ -z "$TOOL" ]]; then
    TOOL="$CARGO_TARGET_DIR/appimagetool-$ARCH.AppImage"
    if [[ ! -x "$TOOL" ]]; then
      curl --proto '=https' -fsSL -o "$TOOL" "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$ARCH.AppImage"
      chmod +x "$TOOL"
    fi
  fi
  # Absolute, because appimagetool runs in $DIST below (CARGO_TARGET_DIR or APPIMAGETOOL may be
  # relative).
  OUT="$(cd "$DIST" && pwd)/$BASENAME.AppImage"
  APPDIR="$(cd "$APPDIR" && pwd)"
  TOOL="$(cd "$(dirname "$TOOL")" && pwd)/$(basename "$TOOL")"
  # A .zsync left by an earlier run would hide a missing zsyncmake and describe another file.
  rm -f "$OUT.zsync"
  # Update information: AppImageUpdate, AppImageLauncher and the like read it from the file and
  # fetch only the blocks that changed in a newer release, through the .zsync published next to
  # each AppImage on GitHub Releases. `latest` is the newest published release that is not a
  # pre-release. A fork's builds point at its own releases through GITHUB_REPOSITORY.
  REPO="${GITHUB_REPOSITORY:-zorupo748/axialCAD}"
  UPDATE_INFO="gh-releases-zsync|${REPO%%/*}|${REPO#*/}|latest|axialcad-*-linux-$ARCH.AppImage.zsync"
  # Extract-and-run: works without FUSE (containers, CI). The output embeds the static runtime,
  # so users don't need libfuse2 either. With zsyncmake on the host (CI installs the zsync
  # package) appimagetool also writes the .zsync, into its working directory, hence the cd.
  (cd "$DIST" && ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$TOOL" --no-appstream -u "$UPDATE_INFO" "$APPDIR" "$OUT")
  (cd "$DIST" && echo "$(sha256 "$(basename "$OUT")")  $(basename "$OUT")" > "$(basename "$OUT").sha256")
  echo "wrote $OUT"
  echo "wrote $OUT.sha256"
  if [[ -s "$OUT.zsync" ]]; then
    echo "wrote $OUT.zsync"
  else
    warn "zsyncmake not found, so $OUT.zsync was not written; AppImage delta updates need it"
  fi
fi

if [[ -z "${CROSS_TARGET:-}" ]]; then
  "$STAGE/usr/bin/axialcad-cli" --version
elif [[ -n "${EMULATOR:-}" ]]; then
  "$EMULATOR" "$STAGE/usr/bin/axialcad-cli" --version
fi
echo "==> done"
ls -lh "$DIST"
