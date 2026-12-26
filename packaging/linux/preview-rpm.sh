#!/usr/bin/env bash
# Package the x86_64 Linux tarball built from this checkout. Run on Fedora with rpmbuild.
set -euo pipefail
here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(git -C "$here" rev-parse --show-toplevel)"
archive="$(realpath "${1:?Usage: preview-rpm.sh TARBALL PREVIEW_NUMBER OUTPUT_DIR}")"
number="${2:?Preview number required}"
[[ "$number" =~ ^[1-9][0-9]*$ ]] || { echo "Invalid preview number" >&2; exit 1; }
mkdir -p "${3:?Output directory required}"
dist="$(realpath "$3")"
work="$(mktemp -d)"
trap 'rm -r -- "$work"' EXIT
mkdir -p "$work"/{input,SOURCES,RPMS,payload}
tar -xzf "$archive" -C "$work/input" --strip-components=1
input="$work/input"
stage="$work/payload"
sha="$(git -C "$root" rev-parse HEAD)"
version="$(awk -F\" '/^CADCRAFT_VERSION=/{print $2}' "$input/version.env")"
[[ "$version" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]]
[[ "$("$input/bin/axialcad" --version)" == "axialCAD $version ($sha)" ]]
[[ "$(uname -m)" == x86_64 ]]
id=org.axialcad.Preview
install -Dm755 "$input/bin/axialcad" "$stage/usr/libexec/axialcad-preview/axialcad"
install -Dm755 "$input/bin/axialcad-cli" "$stage/usr/libexec/axialcad-preview/axialcad-cli"
[[ -x "$input/libexec/axialcad/occt/occt-helper" ]]
cp -R "$input/libexec/axialcad/occt" "$stage/usr/libexec/axialcad-preview/occt"
install -Dm755 "$here/axialcad-preview" "$stage/usr/bin/axialcad-preview"
install -Dm644 "$here/$id.desktop" "$stage/usr/share/applications/$id.desktop"
mkdir -p "$stage/usr/share/metainfo" "$stage/usr/share/doc/axialcad-preview"
sed -e "s/ai.storyteller.cadcraft/$id/g" -e 's|<name>axialCAD</name>|<name>axialCAD Preview</name>|' \
    "$input/share/metainfo/ai.storyteller.cadcraft.metainfo.xml" > "$stage/usr/share/metainfo/$id.metainfo.xml"
cp -R "$input/share/doc/cadcraft/." "$stage/usr/share/doc/axialcad-preview/"
install -m644 "$input/version.env" "$stage/usr/share/doc/axialcad-preview/version.env"
for icon in "$input"/share/icons/hicolor/*/apps/ai.storyteller.cadcraft.png; do
    size="$(basename "$(dirname "$(dirname "$icon")")")"
    install -Dm644 "$icon" "$stage/usr/share/icons/hicolor/$size/apps/$id.png"
done
desktop-file-validate "$stage/usr/share/applications/$id.desktop"
appstreamcli validate --no-net "$stage/usr/share/metainfo/$id.metainfo.xml"
tar -cf "$work/SOURCES/preview-payload.tar" -C "$stage" .
rpmbuild -bb --define "_binary_payload w6.zstdio" --define "_topdir $work" --define "preview_version $version" \
    --define "preview_release 0.$number.preview" "$here/preview.spec"
for package in "$work"/RPMS/x86_64/*.rpm; do
    asset="$(basename "$package")"
    install -m644 "$package" "$dist/$asset"
    (cd "$dist" && sha256sum "$asset" > "$asset.sha256")
done
