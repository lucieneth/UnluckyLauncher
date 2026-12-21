#!/bin/bash
set -e

if [ -z "$1" ]; then
    echo "Missing version argument"
    exit 1
fi

version=${1#v}
export UNLUCKY_RELEASE_VERSION=$version

cargo build --release --frozen --target x86_64-pc-windows-msvc
strip target/x86_64-pc-windows-msvc/release/unlucky_launcher.exe

mkdir -p dist

mv target/x86_64-pc-windows-msvc/release/unlucky_launcher dist/UnluckyLauncher-Windows-x86_64.exe

cargo install cargo-packager
env -u CARGO_PACKAGER_SIGN_PRIVATE_KEY cargo packager --config '{'\
'  "name": "unlucky-launcher",'\
'  "outDir": "./dist",'\
'  "productName": "Unlucky Launcher",'\
'  "version": "'"$version"'",'\
'  "identifier": "life.unlucky.launcher",'\
'  "resources": [],'\
'  "authors": ["Unlucky"],'\
'  "binaries": [{ "path": "UnluckyLauncher-Windows-x86_64.exe", "main": true }],'\
'  "icons": ["package/windows.ico"]'\
'}'

mv -f dist/UnluckyLauncher-Windows-x86_64.exe dist/UnluckyLauncher-Windows-x86_64-Portable.exe
mv -f 'dist/UnluckyLauncher-Windows-x86_64_'$version'_x64-setup.exe' dist/UnluckyLauncher-Windows-x86_64-Setup.exe

if [[ -n "$CARGO_PACKAGER_SIGN_PRIVATE_KEY" ]]; then
    cargo packager signer sign dist/UnluckyLauncher-Windows-x86_64-Portable.exe

    echo "{
    \"version\": \"$version\",
    \"downloads\": {
        \"x86_64\": {
            \"executable\": {
                \"download\": \"https://github.com/$GITHUB_REPOSITORY/releases/download/v$version/UnluckyLauncher-Windows-x86_64-Portable.exe\",
                \"size\": $(wc -c < dist/UnluckyLauncher-Windows-x86_64-Portable.exe),
                \"sha1\": \"$(sha1sum dist/UnluckyLauncher-Windows-x86_64-Portable.exe | cut -d ' ' -f 1)\",
                \"sig\": \"$(cat dist/UnluckyLauncher-Windows-x86_64-Portable.exe.sig)\"
            }
        }
    }
}" > dist/update_manifest_windows.json

    rm dist/*.sig
fi
