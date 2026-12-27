#!/bin/bash
# Builds the Linux release: an AppImage and (when a signing key is set) the
# update manifest the launcher reads. See docs/releasing.md.
# Usage: scripts/build_linux.sh v0.1.0
#        scripts/build_linux.sh preview 2    second public preview, tag preview-2
# On Ubuntu it needs these packages:
#   libssl-dev libdbus-1-dev libx11-xcb-dev libxkbcommon-x11-dev pkg-config libseccomp-dev libfontconfig-dev libudev-dev
set -euo pipefail

preview_build=false
profile=release
out=dist
if [[ "${1:-}" == preview ]]; then
    # Uses the borrowed keys, but has a version and updates itself
    if [[ ! "${2:-}" =~ ^[1-9][0-9]*$ ]]; then
        echo "Usage: $0 preview <number>, for example preview 2" >&2
        exit 1
    fi
    preview_build=true
    profile=local
    tag=preview-$2
    set -- "0.1.0-preview.$2"
fi

if [[ ! "${1:-}" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
    echo "Usage: $0 <version>, for example v0.1.0 or v0.2.0-beta.1" >&2
    exit 1
fi
version=${1#v}
tag=${tag:-v$version}
export UNLUCKY_RELEASE_VERSION=$version

# GitHub passes unset secrets as empty strings, and option_env! counts an empty
# string as set, so the checks in the code would not catch these.
for name in UNLUCKY_MSA_CLIENT_ID UNLUCKY_CURSEFORGE_API_KEY; do
    if ! $preview_build && [[ -z "${!name:-}" ]]; then
        echo "$name is not set. Release builds need it, see docs/releasing.md" >&2
        exit 1
    fi
done

signing=false
if [[ -n "${CARGO_PACKAGER_SIGN_PRIVATE_KEY:-}" ]]; then
    signing=true
    for name in UNLUCKY_UPDATE_PUBKEY GITHUB_REPOSITORY_URL; do
        if [[ -z "${!name:-}" ]]; then
            echo "$name is not set, but it is needed to publish updates" >&2
            exit 1
        fi
    done
    # The launcher decodes this as is, so a stray newline would break every update
    export UNLUCKY_UPDATE_PUBKEY="${UNLUCKY_UPDATE_PUBKEY//[[:space:]]/}"
else
    echo "No signing key: building without an update manifest"
    # Without a public key the launcher skips its update check
    unset UNLUCKY_UPDATE_PUBKEY
fi

target=x86_64-unknown-linux-gnu
packager_version=0.11.8
# website/install.sh and website/showcase.js look for this name
appimage=$out/UnluckyLauncher-Linux-x86_64.AppImage
manifest=$out/update_manifest_linux.json

cargo build --profile "$profile" --frozen --target "$target" -p unlucky_launcher

mkdir -p "$out"
rm -f "$appimage" "$appimage.sig" "$manifest"
cp "${CARGO_TARGET_DIR:-target}/$target/$profile/unlucky_launcher" "$out/UnluckyLauncher"
strip "$out/UnluckyLauncher"

if [[ "$(cargo packager --version 2>/dev/null || true)" != *"$packager_version"* ]]; then
    cargo install cargo-packager --version "$packager_version" --locked
fi

# The packager would save this file so that only its owner can run it, and
# appimagetool refuses that. It leaves a file that is already there alone.
apprun=${XDG_CACHE_HOME:-$HOME/.cache}/.cargo-packager/AppImage/AppRun-x86_64
mkdir -p "${apprun%/*}"
curl -fsSL --retry 3 -o "$apprun" https://github.com/tauri-apps/binary-releases/releases/download/apprun-old/AppRun-x86_64
chmod 755 "$apprun"

# The tools that make the AppImage are AppImages too, and build machines have no FUSE
env -u CARGO_PACKAGER_SIGN_PRIVATE_KEY APPIMAGE_EXTRACT_AND_RUN=1 cargo packager --formats appimage --config '{
  "name": "unlucky-launcher",
  "outDir": "./'"$out"'",
  "productName": "Unlucky Launcher",
  "version": "'"$version"'",
  "identifier": "life.unlucky.launcher",
  "publisher": "Unlucky",
  "authors": ["Unlucky"],
  "homepage": "https://unlucky.life",
  "binaries": [{ "path": "UnluckyLauncher", "main": true }],
  "icons": ["package/windows_icons/icon_16x16.png", "package/windows_icons/icon_32x32.png", "package/windows_icons/icon_48x48.png", "package/windows_icons/icon_256x256.png"]
}'

mv "$out/UnluckyLauncher_${version}_x86_64.AppImage" "$appimage"
rm "$out/UnluckyLauncher"

if $signing; then
    cargo packager signer sign "$appimage"

    cat > "$manifest" <<JSON
{
    "version": "$version",
    "downloads": {
        "x86_64": {
            "appimage": {
                "download": "$GITHUB_REPOSITORY_URL/releases/download/$tag/$(basename "$appimage")",
                "size": $(wc -c < "$appimage"),
                "sha1": "$(sha1sum "$appimage" | cut -d ' ' -f 1)",
                "sig": "$(cat "$appimage.sig")"
            }
        }
    }
}
JSON
    rm "$appimage.sig"
fi

ls -l "$out"
