#!/bin/bash
# Installs Unlucky Launcher for the current user on Arch, SteamOS and other
# 64-bit Linux systems. Needs no root. The launcher updates itself afterwards;
# running this again installs the latest version over the old one.
#
# Remove it with:
#   rm ~/.local/bin/unlucky-launcher ~/.local/share/applications/unlucky-launcher.desktop
set -euo pipefail

fail() { echo "$1" >&2; exit 1; }

# Everything is in a function, so a download that breaks off runs nothing
main() {
    local repo=lucieneth/UnluckyLauncher
    local file=UnluckyLauncher-Linux-x86_64.AppImage
    local data="${XDG_DATA_HOME:-$HOME/.local/share}"
    local app="$HOME/.local/bin/unlucky-launcher"
    local entry="$data/applications/unlucky-launcher.desktop"
    local icon="$data/icons/hicolor/256x256/apps/unlucky-launcher.png"
    local first=yes run ldconfig

    [[ "$(uname -s)" == Linux && "$(uname -m)" == x86_64 ]] || fail "Unlucky Launcher needs 64-bit Linux (x86_64)."
    [[ "$(id -u)" != 0 ]] || fail "Run this as your normal user, without sudo."
    [[ ! -e "$entry" ]] || first=no
    mkdir -p "${app%/*}" "${entry%/*}" "${icon%/*}"

    echo "Downloading Unlucky Launcher..."
    trap 'rm -f "$HOME/.local/bin/unlucky-launcher.part"' EXIT
    curl -fL --progress-bar -o "$app.part" "https://github.com/$repo/releases/latest/download/$file" ||
        fail "The download failed. See https://github.com/$repo/releases for the available files."
    [[ "$(head -c 4 "$app.part")" == $'\x7fELF' ]] || fail "The downloaded file is not a program."
    chmod +x "$app.part"
    mv -f "$app.part" "$app"
    curl -fsSL -o "$icon" "https://raw.githubusercontent.com/$repo/unlucky/package/windows_icons/icon_256x256.png" ||
        echo "The icon could not be downloaded, the launcher works without it."

    # An AppImage needs FUSE 2, which Arch does not install by default
    run="\"$app\""
    ldconfig=$(command -v ldconfig || echo /sbin/ldconfig)
    if [[ "$("$ldconfig" -p 2>/dev/null)" != *libfuse.so.2* ]]; then
        # APPIMAGE tells the launcher which file to replace when it updates itself
        run="env APPIMAGE_EXTRACT_AND_RUN=1 \"APPIMAGE=$app\" $run"
    fi

    cat > "$entry" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Unlucky Launcher
Comment=Minecraft launcher
Exec=$run
Icon=$icon
Terminal=false
Categories=Game;
StartupWMClass=UnluckyLauncher
DESKTOP
    chmod +x "$entry"

    echo "Done. Open Unlucky Launcher from your application menu."
    # Steam Deck: Gaming Mode only shows what is in the Steam library
    if [[ $first == yes ]] && command -v steamos-add-to-steam >/dev/null; then
        if steamos-add-to-steam "$entry" >/dev/null 2>&1; then
            echo "It was also added to Steam, so you can start it in Gaming Mode."
        else
            echo "To use it in Gaming Mode, right-click it in the menu and choose Add to Steam."
        fi
    fi
}

main
