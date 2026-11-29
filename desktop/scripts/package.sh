#!/usr/bin/env bash
# Builds PinePods Desktop's installers for this platform into desktop/target/dist.
#
#   scripts/package.sh [--version 0.9.3] [--target aarch64-apple-darwin] [--skip-build]
#
# macOS: a .dmg and the updater's .app.tar.gz (the app itself is in target/packages).
# Windows: the NSIS setup .exe and an .msi.  Linux: a .deb and an AppImage.
#
# Needs cargo-packager (`cargo install cargo-packager --locked`). Optional signing,
# each step skipped when its variables are unset:
#   UPDATER_SIGNING_KEY, UPDATER_SIGNING_KEY_PASSWORD   minisign key for the updater
#   APPLE_SIGNING_IDENTITY                              codesign identity (else ad hoc)
#   APPLE_ID, APPLE_PASSWORD, APPLE_TEAM_ID             notarization
#   WINDOWS_CERTIFICATE_THUMBPRINT                      signtool, cert already installed
set -euo pipefail

cd "$(dirname "$0")/.."
DESKTOP=$PWD

version=""
target=""
build=1
while [ $# -gt 0 ]; do
  case $1 in
    --version) version=${2#v}; shift 2 ;;
    --target) target=$2; shift 2 ;;
    --skip-build) build=0; shift ;;
    *) echo "unknown option: $1" >&2; exit 2 ;;
  esac
done

if [ -n "$version" ]; then
  # The workspace version is the app's version (About, updates, package names).
  sed -i.bak -E "1,/^version = /s/^version = \".*\"/version = \"$version\"/" Cargo.toml
  rm -f Cargo.toml.bak
  # Only the workspace's own entries in Cargo.lock change.
  cargo update --workspace --offline 2>/dev/null || cargo update --workspace
fi
version=$(sed -nE 's/^version = "(.*)"/\1/p' Cargo.toml | head -1)

case "$(uname -s)" in
  Darwin) os=macos ;;
  Linux) os=linux ;;
  MINGW* | MSYS* | CYGWIN*) os=windows ;;
  *) echo "unsupported system $(uname -s)" >&2; exit 1 ;;
esac

host_arch=$(uname -m)
arch=${target%%-*}
arch=${arch:-$host_arch}
[ "$arch" = arm64 ] && arch=aarch64
[ "$arch" = amd64 ] && arch=x86_64

target_args=()
release_dir=$DESKTOP/target/release
if [ -n "$target" ]; then
  target_args=(--target "$target")
  release_dir=$DESKTOP/target/$target/release
fi

if [ "$build" = 1 ]; then
  cargo build --release --locked -p pinepods-desktop ${target_args[@]+"${target_args[@]}"}
fi

exe=pinepods
[ "$os" = windows ] && exe=pinepods.exe
echo "binary: $(du -h "$release_dir/$exe" | cut -f1) $release_dir/$exe"

packages=$DESKTOP/target/packages
dist=$DESKTOP/target/dist
rm -rf "$packages" "$dist"
mkdir -p "$dist"
name="PinePods-Desktop_${version}"

# Signs `$1` for the in-app updater, writing `$1.sig`.
sign_update() {
  if [ -z "${UPDATER_SIGNING_KEY:-}" ]; then
    echo "UPDATER_SIGNING_KEY not set; $(basename "$1") is not signed for updates"
    return
  fi
  cargo packager signer sign -k "$UPDATER_SIGNING_KEY" \
    --password "${UPDATER_SIGNING_KEY_PASSWORD:-}" "$1"
}

windows_sign() {
  [ -n "${WINDOWS_CERTIFICATE_THUMBPRINT:-}" ] || return 0
  local signtool
  signtool=$(ls "/c/Program Files (x86)/Windows Kits/10/bin/"*/x64/signtool.exe | sort -V | tail -1)
  "$signtool" sign /fd sha256 /sha1 "$WINDOWS_CERTIFICATE_THUMBPRINT" \
    /tr http://timestamp.digicert.com /td sha256 "$@"
}

packager() {
  cargo packager --release --manifest-path app/Cargo.toml \
    --binaries-dir "$release_dir" --out-dir "$packages" ${target_args[@]+"${target_args[@]}"} "$@"
}

case $os in
  macos)
    packager --formats app
    app=$packages/PinePods.app
    identity=${APPLE_SIGNING_IDENTITY:--}
    if [ "$identity" = - ]; then
      # Ad hoc: enough to run on this Mac, not to pass Gatekeeper elsewhere.
      codesign --force --sign - "$app"
    else
      # Notarization wants the hardened runtime and a secure timestamp.
      codesign --force --options runtime --timestamp --sign "$identity" "$app"
    fi
    codesign --verify --strict "$app"

    dmg=$dist/${name}_${arch}.dmg
    staging=$(mktemp -d)
    cp -R "$app" "$staging/"
    ln -s /Applications "$staging/Applications"
    hdiutil create -volname PinePods -srcfolder "$staging" -fs HFS+ -format UDZO -ov "$dmg" >/dev/null
    rm -rf "$staging"
    if [ "$identity" != - ]; then
      codesign --force --timestamp --sign "$identity" "$dmg"
    fi
    if [ -n "${APPLE_ID:-}" ] && [ -n "${APPLE_PASSWORD:-}" ] && [ -n "${APPLE_TEAM_ID:-}" ]; then
      xcrun notarytool submit "$dmg" --apple-id "$APPLE_ID" --password "$APPLE_PASSWORD" \
        --team-id "$APPLE_TEAM_ID" --wait
      xcrun stapler staple "$dmg"
      xcrun stapler staple "$app" || echo "couldn't staple the app; Gatekeeper will look it up online"
    else
      echo "APPLE_ID/APPLE_PASSWORD/APPLE_TEAM_ID not set; not notarized"
    fi

    update=$dist/${name}_${arch}.app.tar.gz
    tar -C "$packages" -czf "$update" PinePods.app
    sign_update "$update"
    ;;

  windows)
    windows_sign "$release_dir/$exe"
    packager --formats nsis,wix
    setup=$dist/${name}_x64-setup.exe
    cp "$(ls "$packages"/*.exe | head -1)" "$setup"
    cp "$(ls "$packages"/*.msi | head -1)" "$dist/${name}_x64_en-US.msi"
    windows_sign "$setup" "$dist/${name}_x64_en-US.msi"
    sign_update "$setup"
    ;;

  linux)
    deb_arch=$arch
    [ "$arch" = x86_64 ] && deb_arch=amd64
    [ "$arch" = aarch64 ] && deb_arch=arm64
    # linuxdeploy is itself an AppImage; CI runners have no FUSE.
    export APPIMAGE_EXTRACT_AND_RUN=1
    packager --formats deb,appimage
    deb=$dist/${name}_${deb_arch}.deb
    appimage=$dist/${name}_${arch}.AppImage
    cp "$(ls "$packages"/*.deb | head -1)" "$deb"
    cp "$(ls "$packages"/*.AppImage | head -1)" "$appimage"
    sign_update "$deb"
    sign_update "$appimage"
    ;;
esac

echo
echo "Packages in $dist:"
ls -la "$dist"
