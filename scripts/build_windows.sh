#!/bin/bash
# Builds the Windows release: installer, portable exe and (when a signing key is
# set) the update manifest the launcher reads. See docs/releasing.md.
# Usage: scripts/build_windows.sh v0.1.0
#        scripts/build_windows.sh preview 2    second public preview, tag preview-2
#        scripts/build_windows.sh local    installer for this PC only, into dist/local
set -euo pipefail

local_build=false
preview_build=false
profile=release
out=dist
if [[ "${1:-}" == local ]]; then
    # Uses the borrowed development keys, so the result must never be given to anyone
    local_build=true
    profile=local
    out=dist/local
    # Lower than any real release, so a real installer upgrades it
    set -- 0.0.1
elif [[ "${1:-}" == preview ]]; then
    # Uses the borrowed keys too, but has a version and updates itself
    if [[ ! "${2:-}" =~ ^[1-9][0-9]*$ ]]; then
        echo "Usage: $0 preview <number>, for example preview 2" >&2
        exit 1
    fi
    preview_build=true
    profile=local
    tag=preview-$2
    set -- "0.1.0-preview.$2"

    key_file=${UNLUCKY_UPDATE_KEY_FILE:-$HOME/unlucky-updater.key}
    if [[ -z "${CARGO_PACKAGER_SIGN_PRIVATE_KEY:-}" ]]; then
        if [[ ! -f "$key_file" || ! -f "$key_file.pub" ]]; then
            echo "$key_file and $key_file.pub are needed to sign the update" >&2
            exit 1
        fi
        CARGO_PACKAGER_SIGN_PRIVATE_KEY=$(cat "$key_file")
        UNLUCKY_UPDATE_PUBKEY=$(cat "$key_file.pub")
        export CARGO_PACKAGER_SIGN_PRIVATE_KEY UNLUCKY_UPDATE_PUBKEY
        # Set even when empty, or the signer may ask for it
        export CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD=${CARGO_PACKAGER_SIGN_PRIVATE_KEY_PASSWORD:-}
    fi
    export GITHUB_REPOSITORY_URL=${GITHUB_REPOSITORY_URL:-https://github.com/lucieneth/UnluckyLauncher}
fi

if [[ ! "${1:-}" =~ ^v?[0-9]+\.[0-9]+\.[0-9]+(-[0-9A-Za-z.]+)?$ ]]; then
    echo "Usage: $0 <version>, for example v0.1.0 or v0.2.0-beta.1" >&2
    exit 1
fi
version=${1#v}
tag=${tag:-v$version}
if $local_build; then
    # No version and no public key: the launcher says "Dev" and never updates itself
    unset UNLUCKY_RELEASE_VERSION CARGO_PACKAGER_SIGN_PRIVATE_KEY
else
    export UNLUCKY_RELEASE_VERSION=$version
fi

# GitHub passes unset secrets as empty strings, and option_env! counts an empty
# string as set, so the checks in the code would not catch these.
for name in UNLUCKY_MSA_CLIENT_ID UNLUCKY_CURSEFORGE_API_KEY; do
    if ! $local_build && ! $preview_build && [[ -z "${!name:-}" ]]; then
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
portable=$out/UnluckyLauncher-Windows-x86_64-Portable.exe
setup=$out/UnluckyLauncher-Windows-x86_64-Setup.exe
manifest=$out/update_manifest_windows.json
if $local_build; then
    portable=$out/UnluckyLauncher-LocalOnly-Portable.exe
    setup=$out/UnluckyLauncher-LocalOnly-Setup.exe
fi

cargo build --profile "$profile" --frozen --target "$target" -p unlucky_launcher

mkdir -p "$out"
rm -f "$portable" "$portable.sig" "$setup" "$manifest"

# This is the file name users get in the install folder. The updater replaces that
# file in place, so the name must stay the same between versions.
cp "${CARGO_TARGET_DIR:-target}/$target/$profile/unlucky_launcher.exe" "$out/UnluckyLauncher.exe"

if [[ "$(cargo packager --version 2>/dev/null || true)" != *"$packager_version"* ]]; then
    cargo install cargo-packager --version "$packager_version" --locked
fi

# currentUser installs to %LOCALAPPDATA% without admin rights, which also lets
# the launcher update itself without asking for them.
env -u CARGO_PACKAGER_SIGN_PRIVATE_KEY cargo packager --formats nsis --config '{
  "name": "unlucky-launcher",
  "outDir": "./'"$out"'",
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

mv "$out/UnluckyLauncher_${version}_x64-setup.exe" "$setup"
mv "$out/UnluckyLauncher.exe" "$portable"

if $signing; then
    cargo packager signer sign "$portable"

    cat > "$manifest" <<JSON
{
    "version": "$version",
    "downloads": {
        "x86_64": {
            "executable": {
                "download": "$GITHUB_REPOSITORY_URL/releases/download/$tag/$(basename "$portable")",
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

ls -l "$out"
