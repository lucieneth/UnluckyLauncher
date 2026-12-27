#!/bin/bash
# Installs Unlucky Launcher for the current user on Arch, SteamOS and other
# 64-bit Linux systems. Needs no root. The launcher updates itself afterwards;
# running this again installs the latest version over the old one.
#
# Remove it with:
#   rm -f ~/.local/bin/unlucky-launcher ~/.local/bin/unlucky-launcher-start
#   rm -f ~/.local/share/applications/unlucky-launcher.desktop
# and in Steam with a right click on it, Manage, Remove non-Steam game.
set -euo pipefail

fail() { echo "$1" >&2; exit 1; }

# Prints the Steam user folders that have the launcher in their library, with
# the id Steam gave it: "<folder> <id>". Only reads Steam's file.
in_steam() {
    local list hex name entry id
    name=$(printf 'Unlucky Launcher' | od -An -v -tx1 | tr -d ' \n')
    # appid, 4 bytes of id, then AppName and the name
    entry="026170706964""00(..)(..)(..)(..)01(4170704e616d65|6170706e616d65)00${name}00"
    for list in "$1"/userdata/*/config/shortcuts.vdf; do
        [[ -f "$list" ]] || continue
        hex=$(od -An -v -tx1 "$list" | tr -d ' \n')
        [[ $hex =~ $entry ]] || continue
        id=$((16#${BASH_REMATCH[4]}${BASH_REMATCH[3]}${BASH_REMATCH[2]}${BASH_REMATCH[1]}))
        echo "$id ${list%/*}"
    done
}

# Adds the launcher to the Steam library. Steam takes the name and the icon
# from the menu entry, the library pictures are put next to its settings.
add_to_steam() {
    local entry="$1" art="$2" steam="" dir found url="" byte id config name picture try
    for dir in "$HOME/.local/share/Steam" "$HOME/.steam/steam"; do
        if [[ -d "$dir/userdata" ]]; then steam="$dir"; break; fi
    done
    [[ -n "$steam" ]] && command -v steam >/dev/null || return 0

    found=$(in_steam "$steam")
    if [[ -z "$found" ]]; then
        if [[ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}" ]]; then
            echo "To add it to Steam, run this again from your desktop."
            return 0
        fi
        echo "Adding it to Steam..."
        # Same as "Add to Steam" on SteamOS. Steam may keep running after this,
        # so it must not hold the terminal or read the rest of this script.
        if command -v steamos-add-to-steam >/dev/null; then
            nohup steamos-add-to-steam "$entry" </dev/null >/dev/null 2>&1 &
        else
            for byte in $(printf '%s' "$entry" | od -An -v -tx1); do url+="%$byte"; done
            touch /tmp/addnonsteamgamefile
            nohup steam "steam://addnonsteamgame/$url" </dev/null >/dev/null 2>&1 &
        fi
        for ((try = 0; try < ${STEAM_WAIT:-45}; try++)); do
            sleep 1
            found=$(in_steam "$steam")
            [[ -z "$found" ]] || break
        done
    fi
    if [[ -z "$found" ]]; then
        echo "Steam has not confirmed it yet. If Unlucky Launcher is not in your library,"
        echo "open Steam, sign in and run this again."
        return 0
    fi

    while read -r id config; do
        mkdir -p "$config/grid"
        for picture in portrait.jpg wide.jpg hero.jpg logo.png; do
            case $picture in
                portrait.jpg) name="${id}p" ;;
                wide.jpg) name="$id" ;;
                hero.jpg) name="${id}_hero" ;;
                logo.png) name="${id}_logo" ;;
            esac
            # Keep a picture the user chose
            [[ -z "$(compgen -G "$config/grid/$name.*")" ]] || continue
            curl -fsSL -o "$config/grid/$name.${picture##*.}" "$art/$picture" ||
                echo "A Steam library picture could not be downloaded."
        done
    done <<< "$found"
    echo "It is in your Steam library as Unlucky Launcher, also in Gaming Mode."
    echo "If its pictures are missing there, restart Steam."
}

# Everything is in a function, so a download that breaks off runs nothing
main() {
    local repo=lucieneth/UnluckyLauncher
    local file=UnluckyLauncher-Linux-x86_64.AppImage
    local data="${XDG_DATA_HOME:-$HOME/.local/share}"
    local app="$HOME/.local/bin/unlucky-launcher"
    local entry="$data/applications/unlucky-launcher.desktop"
    local icon="$data/icons/hicolor/256x256/apps/unlucky-launcher.png"
    local raw="https://raw.githubusercontent.com/$repo/unlucky"
    local start="$app-start" run ldconfig

    [[ "$(uname -s)" == Linux && "$(uname -m)" == x86_64 ]] || fail "Unlucky Launcher needs 64-bit Linux (x86_64)."
    [[ "$(id -u)" != 0 ]] || fail "Run this as your normal user, without sudo."
    mkdir -p "${app%/*}" "${entry%/*}" "${icon%/*}"

    echo "Downloading Unlucky Launcher..."
    trap 'rm -f "$HOME/.local/bin/unlucky-launcher.part"' EXIT
    curl -fL --progress-bar -o "$app.part" "https://github.com/$repo/releases/latest/download/$file" ||
        fail "The download failed. See https://github.com/$repo/releases for the available files."
    [[ "$(head -c 4 "$app.part")" == $'\x7fELF' ]] || fail "The downloaded file is not a program."
    chmod +x "$app.part"
    mv -f "$app.part" "$app"
    curl -fsSL -o "$icon" "$raw/package/windows_icons/icon_256x256.png" ||
        echo "The icon could not be downloaded, the launcher works without it."

    # An AppImage needs FUSE 2, which Arch does not install by default
    run="\"$app\""
    ldconfig=$(command -v ldconfig || echo /sbin/ldconfig)
    if [[ "$("$ldconfig" -p 2>/dev/null)" != *libfuse.so.2* ]]; then
        # A small script, because Steam needs a plain program to start.
        # APPIMAGE tells the launcher which file to replace when it updates itself.
        cat > "$start" <<'START'
#!/bin/sh
app="$HOME/.local/bin/unlucky-launcher"
export APPIMAGE_EXTRACT_AND_RUN=1 APPIMAGE="$app"
exec "$app" "$@"
START
        chmod +x "$start"
        run="\"$start\""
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
    add_to_steam "$entry" "$raw/website/assets/steam"
}

main
