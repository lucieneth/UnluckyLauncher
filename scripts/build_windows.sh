#!/bin/bash
# Builds the Windows release: installer, portable exe and (when a signing key is
# set) the update manifest the launcher reads. See docs/releasing.md.
# Usage: scripts/build_windows.sh v0.1.0
set -euo pipefail

if [[ ! "${1:-}" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
    echo "Usage: $0 <version>, for example v0.1.0 or v0.2.0-beta.1" >&2
    exit 1
fi
version=${1#v}
export UNLUCKY_RELEASE_VERSION=$version

# GitHub passes unset secrets as empty strings, and option_env! counts an empty
# string as set, so the checks in the code would not catch these.
for name in UNLUCKY_MSA_CLIENT_ID UNLUCKY_CURSEFORGE_API_KEY; do
    if [[ -z "${!name:-}" ]]; then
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

target=x86_64-pc-windows-msvc
packager_version=0.11.8
portable=dist/UnluckyLauncher-Windows-x86_64-Portable.exe
setup=dist/UnluckyLauncher-Windows-x86_64-Setup.exe
manifest=dist/update_manifest_windows.json

cargo build --release --frozen --target "$target" -p unlucky_launcher

mkdir -p dist
rm -f "$portable" "$portable.sig" "$setup" "$manifest"

# This is the file name users get in the install folder. The updater replaces that
# file in place, so the name must stay the same between versions.
cp "${CARGO_TARGET_DIR:-target}/$target/release/unlucky_launcher.exe" dist/UnluckyLauncher.exe

if [[ "$(cargo packager --version 2>/dev/null || true)" != *"$packager_version"* ]]; then
    cargo install cargo-packager --version "$packager_version" --locked
fi

# currentUser installs to %LOCALAPPDATA% without admin rights, which also lets
# the launcher update itself without asking for them.
env -u CARGO_PACKAGER_SIGN_PRIVATE_KEY cargo packager --formats nsis --config '{
  "name": "unlucky-launcher",
  "outDir": "./dist",
  "productName": "Unlucky Launcher",
  "version": "'"$version"'",
  "identifier": "life.unlucky.launcher",
  "publisher": "Unlucky",
  "authors": ["Unlucky"],
  "homepage": "https://unlucky.life",
  "resources": ["LICENSE"],
  "binaries": [{ "path": "UnluckyLauncher.exe", "main": true }],
  "icons": ["package/windows.ico"],
  "nsis": { "installMode": "currentUser" }
}'

mv "dist/UnluckyLauncher_${version}_x64-setup.exe" "$setup"
mv dist/UnluckyLauncher.exe "$portable"

if $signing; then
    cargo packager signer sign "$portable"

    cat > "$manifest" <<JSON
{
    "version": "$version",
    "downloads": {
        "x86_64": {
            "executable": {
                "download": "$GITHUB_REPOSITORY_URL/releases/download/v$version/$(basename "$portable")",
                "size": $(wc -c < "$portable"),
                "sha1": "$(sha1sum "$portable" | cut -d ' ' -f 1)",
                "sig": "$(cat "$portable.sig")"
            }
        }
    }
}
JSON
    rm "$portable.sig"
fi

ls -l dist
