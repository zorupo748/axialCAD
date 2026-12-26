Name:           axialcad-preview
Version:        %{preview_version}
Release:        %{preview_release}%{?dist}
Summary:        Installable preview of axialCAD
License:        MIT OR Apache-2.0
URL:            https://github.com/zorupo748/axialCAD
Source0:        preview-payload.tar
ExclusiveArch:  x86_64
Requires:       desktop-file-utils
Requires:       hicolor-icon-theme
Requires:       libxkbcommon
Requires:       libxkbcommon-x11
Requires:       libwayland-client
Requires:       libwayland-cursor
Requires:       libX11
Requires:       libX11-xcb
Requires:       libXcursor
Requires:       libXi
Requires:       libXrandr
Requires:       (vulkan-loader or libglvnd-egl)
Recommends:     mesa-vulkan-drivers
Recommends:     xdg-desktop-portal
%global debug_package %{nil}
%global _build_id_links none
# OCCT travels inside the package, for its helper alone.
%global __requires_exclude ^libTK
%global __provides_exclude ^libTK

%description
axialCAD Preview opens, edits and saves DXF and DWG drawings.
It has its own desktop entry, window identity and per-user profile.

%install
mkdir -p "%{buildroot}"
tar -xf "%{SOURCE0}" -C "%{buildroot}"

%files
%{_bindir}/axialcad-preview
%{_libexecdir}/axialcad-preview/
%{_datadir}/applications/org.axialcad.Preview.desktop
%{_datadir}/metainfo/org.axialcad.Preview.metainfo.xml
%{_datadir}/icons/hicolor/*/apps/org.axialcad.Preview.png
%{_datadir}/doc/axialcad-preview/
