#!/bin/bash
set -e

if [ -z "$1" ]; then
    echo "Missing version argument"
    exit 1
fi

version=${1#v}
export UNLUCKY_RELEASE_VERSION=$version

cargo build --release --frozen --target aarch64-apple-darwin
cargo build --release --frozen --target x86_64-apple-darwin

strip target/aarch64-apple-darwin/release/unlucky_launcher
strip target/x86_64-apple-darwin/release/unlucky_launcher

mkdir -p dist

lipo -create -output dist/UnluckyLauncher-macOS-Universal target/x86_64-apple-darwin/release/unlucky_launcher target/aarch64-apple-darwin/release/unlucky_launcher

cargo install cargo-packager
env -u CARGO_PACKAGER_SIGN_PRIVATE_KEY cargo packager --config '{'\
'  "name": "unlucky-launcher",'\
'  "outDir": "./dist",'\
'  "formats": ["dmg", "app"],'\
'  "productName": "UnluckyLauncher",'\
'  "version": "'"$version"'",'\
'  "identifier": "life.unlucky.launcher",'\
'  "resources": [],'\
'  "authors": ["Unlucky"],'\
'  "binaries": [{ "path": "UnluckyLauncher-macOS-Universal", "main": true }],'\
'  "icons": ["package/mac.icns"],'\
'  "macos": {"entitlements": "package/mac/entitlements.plist", "infoPlistPath": "package/mac/Info.plist"}'\
'}'

mv -f dist/UnluckyLauncher-macOS-Universal dist/UnluckyLauncher-macOS-Universal-Portable
mv -f dist/UnluckyLauncher*.dmg dist/UnluckyLauncher.dmg
tar -czf dist/UnluckyLauncher.app.tar.gz -C dist UnluckyLauncher.app
rm -r dist/UnluckyLauncher.app

if [[ -n "$CARGO_PACKAGER_SIGN_PRIVATE_KEY" ]]; then
    cargo packager signer sign dist/UnluckyLauncher-macOS-Universal-Portable
    cargo packager signer sign dist/UnluckyLauncher.dmg
    cargo packager signer sign dist/UnluckyLauncher.app.tar.gz

    echo "{
    \"version\": \"$version\",
    \"downloads\": {
        \"universal\": {
            \"executable\": {
                \"download\": \"https://github.com/$GITHUB_REPOSITORY/releases/download/v$version/UnluckyLauncher-macOS-Universal-Portable\",
                \"size\": $(wc -c < dist/UnluckyLauncher-macOS-Universal-Portable),
                \"sha1\": \"$(sha1sum dist/UnluckyLauncher-macOS-Universal-Portable | cut -d ' ' -f 1)\",
                \"sig\": \"$(cat dist/UnluckyLauncher-macOS-Universal-Portable.sig)\"
            },
            \"app\": {
                \"download\": \"https://github.com/$GITHUB_REPOSITORY/releases/download/v$version/UnluckyLauncher.app.tar.gz\",
                \"size\": $(wc -c < dist/UnluckyLauncher.app.tar.gz),
                \"sha1\": \"$(sha1sum dist/UnluckyLauncher.app.tar.gz | cut -d ' ' -f 1)\",
                \"sig\": \"$(cat dist/UnluckyLauncher.app.tar.gz.sig)\"
            }
        }
    }
}" > dist/update_manifest_macos.json

    rm dist/*.sig
fi
