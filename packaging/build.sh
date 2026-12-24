#!/usr/bin/env bash
# SPDX-FileCopyrightText: MeetCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
# Everything for a release, into dist/<version>/: AppImage, .deb, .tar.gz, the source and one
# bundle of it all. Needs docker, ImageMagick, dpkg-deb, python3, and appimagetool (with its runtime)
# from github.com/AppImage, named by APPIMAGETOOL and APPIMAGE_RUNTIME.
# It builds inside Ubuntu 22.04, so that the programs run on anything as new as that (glibc 2.35).
set -euo pipefail
cd "$(dirname "$0")/.."
: "${APPIMAGETOOL:?path of appimagetool}" "${APPIMAGE_RUNTIME:?path of runtime-x86_64}"
V=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ID=tech.yaya.meetcraft
OUT=$PWD/dist/$V; W=$PWD/target/packaging
rm -rf "$OUT" "$W/stage"; mkdir -p "$OUT" "$W/stage" "$W/build" "$W/cargo"

docker build -q -t meetcraft-build:22.04 - >/dev/null <<'D'
FROM ubuntu:22.04
RUN apt-get update -qq && DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends gcc g++ make cmake pkg-config libasound2-dev libc6-dev ca-certificates >/dev/null
D
cargo fetch --locked
# Neutral paths, so that nothing of the builder's computer ends up in the programs.
docker run --rm --network none --cpus "${CPUS:-$(nproc)}" -u "$(id -u):$(id -g)" \
  -v "$PWD:/src:ro" -v "$W/build:/build" -v "$W/cargo:/cargo" \
  -v "${CARGO_HOME:-$HOME/.cargo}/registry:/cargo/registry:ro" -v "$(rustc --print sysroot):/rust:ro" \
  -e CARGO_HOME=/cargo -e CARGO_TARGET_DIR=/build -e HOME=/tmp -e PATH=/rust/bin:/usr/bin:/bin -w /src \
  meetcraft-build:22.04 cargo build --release --locked --offline --config 'profile.release.strip="symbols"'
BIN=$W/build/release
python3 packaging/licences.py "$W/THIRD-PARTY-LICENCES.txt"

icons() { # into a hicolor folder
  local s
  for s in 48 128 256 512; do
    mkdir -p "$1/${s}x$s/apps"
    convert -background none "apps/meetcraft/desktop/$ID.svg" -resize "${s}x$s" "$1/${s}x$s/apps/$ID.png"
  done
  mkdir -p "$1/scalable/apps"; cp "apps/meetcraft/desktop/$ID.svg" "$1/scalable/apps/"
}

# --- AppImage: the app
A=$W/stage/AppDir
mkdir -p "$A/usr/bin" "$A/usr/share/applications" "$A/usr/share/doc/meetcraft"
install -m755 "$BIN/meetcraft" "$A/usr/bin/"
install -m644 "apps/meetcraft/desktop/$ID.desktop" "$A/usr/share/applications/"
install -m644 LICENSE-MIT LICENSE-APACHE "$W/THIRD-PARTY-LICENCES.txt" "$A/usr/share/doc/meetcraft/"
icons "$A/usr/share/icons/hicolor"
ln -s "usr/share/applications/$ID.desktop" "$A/$ID.desktop"
cp "$A/usr/share/icons/hicolor/256x256/apps/$ID.png" "$A/$ID.png"
ln -s "$ID.png" "$A/.DirIcon"
ln -s usr/bin/meetcraft "$A/AppRun"
ARCH=x86_64 "$APPIMAGETOOL" --appimage-extract-and-run --no-appstream --runtime-file "$APPIMAGE_RUNTIME" "$A" "$OUT/meetcraft-$V-linux-x86_64.AppImage" >"$W/appimage.log" 2>&1 || { cat "$W/appimage.log"; exit 1; }

# --- .deb: the app, the command line and the server
D=$W/stage/deb
mkdir -p "$D/DEBIAN" "$D/usr/bin" "$D/usr/share/applications" "$D/usr/share/doc/meetcraft/examples"
install -m755 "$BIN"/{meetcraft,meetcraft-cli,meetcraft-server,meetcraft-node} "$D/usr/bin/"
install -m644 "apps/meetcraft/desktop/$ID.desktop" "$D/usr/share/applications/"
install -m644 README.md "$W/THIRD-PARTY-LICENCES.txt" "$D/usr/share/doc/meetcraft/"
cat LICENSE-MIT - LICENSE-APACHE > "$D/usr/share/doc/meetcraft/copyright" <<< $'\nor, at your option:\n'
install -m644 packaging/meetcraft-server.service "$D/usr/share/doc/meetcraft/examples/"
icons "$D/usr/share/icons/hicolor"
cat > "$D/DEBIAN/control" <<C
Package: meetcraft
Version: $V
Architecture: amd64
Maintainer: yaya.tech <${MAINTAINER_EMAIL:-noreply@yaya.tech}>
Homepage: https://yaya.tech
Installed-Size: $(du -sk "$D/usr" | cut -f1)
Depends: libc6 (>= 2.35), libgcc-s1, libasound2t64 | libasound2 (>= 1.2), libgl1, libegl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0
Section: net
Priority: optional
Description: Free video meetings, self-hosted
 A native meeting app with audio, video, screen sharing, remote control and
 chat, a server to run yourself, and a page guests join on from a browser.
C
find "$D" -type d -exec chmod 755 {} +
dpkg-deb --root-owner-group --build "$D" "$OUT/meetcraft-$V-linux-x86_64.deb" >/dev/null

# --- .tar.gz: the programs alone
T=$W/stage/meetcraft-$V-linux-x86_64
mkdir -p "$T"
install -m755 "$BIN"/{meetcraft,meetcraft-cli,meetcraft-server,meetcraft-node} "$T/"
install -m644 README.md LICENSE-MIT LICENSE-APACHE "$W/THIRD-PARTY-LICENCES.txt" packaging/meetcraft-server.service "apps/meetcraft/desktop/$ID.desktop" "apps/meetcraft/desktop/$ID.svg" "$T/"
tar --owner=0 --group=0 --numeric-owner -C "$W/stage" -czf "$OUT/meetcraft-$V-linux-x86_64.tar.gz" "meetcraft-$V-linux-x86_64"

# --- the source, by name: whatever else lies in the folder stays out
S=$W/stage/meetcraft-$V-source
mkdir -p "$S"
cp -r .gitignore AGENTS.md CLAUDE.md HANDOFF.md Cargo.lock Cargo.toml LICENSE-MIT LICENSE-APACHE README.md ROADMAP.md rustfmt.toml apps crates docs packaging "$S/"
find "$S" -name __pycache__ -prune -exec rm -r {} +
tar --owner=0 --group=0 --numeric-owner -C "$W/stage" -czf "$OUT/meetcraft-$V-source.tar.gz" "meetcraft-$V-source"
(cd "$OUT" && sha256sum -- * > ../SHA256SUMS.txt && mv ../SHA256SUMS.txt .)

# --- one bundle of it all, the source unpacked
B=$W/stage/meetcraft-$V
mkdir -p "$B/packages"
cp "$OUT"/* "$B/packages/"; cp -r "$S" "$B/source"; cp HANDOFF.md "$B/START-HERE.md"; cp LICENSE-MIT LICENSE-APACHE "$B/"
rm -f "$OUT/../meetcraft-$V-bundle.zip"
python3 - "$W/stage" "meetcraft-$V" "$OUT/../meetcraft-$V-bundle.zip" <<'P'
import pathlib, sys, zipfile
root, name, out = pathlib.Path(sys.argv[1]), sys.argv[2], sys.argv[3]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
    for f in sorted((root / name).rglob("*")):  # keeps which files may be run
        if f.is_file():
            z.write(f, f.relative_to(root))
P
ls -lh "$OUT" "$OUT/../meetcraft-$V-bundle.zip"
