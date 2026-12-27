<div align="center">

<img src=".github/assets/logo-wordmark.png" alt="Unlucky Launcher" width="560">

**A fast, native Minecraft launcher written in Rust.**

Java, Bedrock, the spin-offs, modpacks, skins and your own servers in one window.<br>
No Electron, no web view: the interface is drawn on the GPU with [GPUI](https://www.gpui.rs/).

[![Download](https://img.shields.io/github/v/release/lucieneth/UnluckyLauncher?style=for-the-badge&label=download&color=ec4899)](https://github.com/lucieneth/UnluckyLauncher/releases/latest)
![Status](https://img.shields.io/badge/status-in%20development-8b5cf6?style=for-the-badge)
![Rust](https://img.shields.io/badge/rust-2024-f97316?style=for-the-badge&logo=rust&logoColor=white)
![Platform](https://img.shields.io/badge/platform-windows-38bdf8?style=for-the-badge)
[![License](https://img.shields.io/badge/license-MIT-22c55e?style=for-the-badge)](LICENSE)

<img src=".github/assets/java.jpg" alt="Java page with worlds, servers and instances" width="100%">

</div>

---

## What is this?

Unlucky Launcher keeps your Minecraft instances, mods, worlds and accounts together and gets you into the game quickly. Pick a world or a server on the first page and you are playing.

It is a fork of [Pandora Launcher](https://github.com/Moulberry/PandoraLauncher) by Moulberry, with our own interface and features on top. See [Credits](#credits).

## Download

**Windows:** [download the installer](https://github.com/lucieneth/UnluckyLauncher/releases/latest/download/UnluckyLauncher-Windows-x86_64-Setup.exe), run it and pick a folder. It doesn't need administrator rights.

**Linux and Steam Deck:** paste this into a terminal. On the Deck, switch to Desktop Mode and open Konsole. If you have Steam, it also adds the launcher to your library.

```bash
curl -fsSL https://unlucky.life/launcher/install.sh | bash
```

It installs for your user only, without `sudo`, and adds the launcher to your application menu. If you would rather not use the script, there is an AppImage under [Releases](https://github.com/lucieneth/UnluckyLauncher/releases/latest).

See what it looks like on [unlucky.life/launcher](https://unlucky.life/launcher/).

> [!WARNING]
> This is an early preview.
> - Windows may show a SmartScreen warning, because the installer isn't code-signed yet.
> - The Microsoft sign-in page says "PandoraLauncher", because we temporarily use Pandora's app ID until ours is approved.
> - From preview 2 on, the launcher checks for new versions at startup and in Settings. If you have preview 1, install the new version over it once. Your instances and accounts stay.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src=".github/assets/server.jpg" alt="Server resources"></td>
    <td width="50%"><img src=".github/assets/skin-editor.jpg" alt="Skin editor"></td>
  </tr>
  <tr>
    <td align="center"><b>Servers</b>: run your hosted servers from the launcher</td>
    <td align="center"><b>Skin editor</b>: paint skins with layers, filters and presets</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/wardrobe.jpg" alt="Wardrobe"></td>
    <td width="50%"><img src=".github/assets/mods.jpg" alt="Mod browser"></td>
  </tr>
  <tr>
    <td align="center"><b>Wardrobe</b>: skins and capes with a 3D preview</td>
    <td align="center"><b>Gameplay</b>: mods and datapacks from Modrinth and CurseForge</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/spinoffs.jpg" alt="Spin-offs"></td>
    <td width="50%"><img src=".github/assets/bedrock.jpg" alt="Bedrock Edition"></td>
  </tr>
  <tr>
    <td align="center"><b>Spin-offs</b>: Dungeons, Dungeons II, Legends and Story Mode</td>
    <td align="center"><b>Bedrock</b>: worlds, servers and add-ons</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/sync.jpg" alt="Syncing"></td>
    <td width="50%"><img src=".github/assets/storage.jpg" alt="Storage settings"></td>
  </tr>
  <tr>
    <td align="center"><b>Syncing</b>: share settings and worlds between instances</td>
    <td align="center"><b>Storage</b>: see what takes up space and clean it up</td>
  </tr>
</table>

<div align="center">
<img src=".github/assets/instance.jpg" alt="Mods in an instance" width="100%">
<br><b>Instance</b>: mods, resource packs, shaders, world backups and logs in one place
</div>

## Highlights

- **Straight into the game.** The Java page lists your worlds and servers, with player counts and ping, and joins them in one click. Your instances are right below.
- **Your servers in the launcher.** Sign in to Unlucky Hosting to get the console, players, mods, files and backups. Play starts a sleeping server, checks that your mods match and joins it.
- **Move to a new Minecraft version safely.** Copy an instance to another version or mod loader. You see which mods have a matching version before anything is created, and the original stays as it was.
- **A skin editor in the Wardrobe.** Paint on layers, add filters and put a Santa hat on any skin. Saving always makes a new skin.
- **World backups.** Back up a world by hand or automatically before playing, and restore it over the current one or next to it.
- **All of Minecraft together.** Java, Bedrock for Windows, Dungeons, Dungeons II, Legends and Story Mode start from the same window.
- **Mods stored once.** Instances share identical mod files instead of keeping a copy each, and files that were already verified aren't checked again on every launch.
- **Unlucky Client built in.** Install and update [our client mod](https://github.com/lucieneth/UnluckyUtilityMod) straight from its GitHub releases.
- **Fits the Steam Deck.** In Gaming Mode it fills the screen, uses larger text and works with the controller.
- **It snows in winter.** From December to February, with a switch in the title bar.

## Features

<details open>
<summary><b>🎮 Instances</b></summary>

| Feature | What it does |
| --- | --- |
| Mod loaders | Vanilla, Fabric, Quilt, Forge and NeoForge |
| Quickplay | Join a world or a server directly |
| Copy to another version | Copy an instance to another Minecraft version or loader, with a report of what fits first |
| World backups | By hand or before playing. Changing the Minecraft version offers a backup too |
| Duplicate and export | Copy an instance, or export it as a zip, Modrinth or CurseForge pack |
| Share with friends | Save an instance as a small `.mrpack` with links to its mods and its configs. Accounts, worlds and screenshots are never included |
| Import | Bring instances from Prism, MultiMC, CurseForge, Modrinth and ATLauncher |
| Playtime | Total time and current session for each instance |
| Logs | Live game output, old logs and log upload |
| Per-instance settings | Memory, JVM flags, Java binary and wrapper command |
| Sandbox | Limits which files and systems the game can reach |

</details>

<details>
<summary><b>🧩 Mods and content</b></summary>

| Feature | What it does |
| --- | --- |
| Gameplay and Visuals | Browse mods, datapacks, resource packs and shaders on Modrinth and CurseForge |
| Datapacks | Install them straight into the world you choose |
| Modpacks | Install packs from Modrinth, CurseForge or an `.mrpack` file, or build your own. Each keeps its own mod settings |
| Pack preview | See what is in a modpack before installing it, with a warning for mods from outside Modrinth and CurseForge |
| Updates | Check installed content, with release, beta or alpha channels |
| Toggles | Turn a mod off without deleting it |

</details>

<details>
<summary><b>🖥️ Servers</b></summary>

These need an account on an Unlucky Hosting server. The password isn't stored, and the sign-in token stays in the system keyring.

| Feature | What it does |
| --- | --- |
| Play | Starts the server if it sleeps, compares your mods with it and joins |
| Console and players | Read the console, send commands and manage players |
| Resources | CPU and memory graphs, disk use and uptime |
| Mods and files | Manage the server's mods and edit its files |
| Unlucky Plugins | Add our own server mods to Fabric servers, downloaded from GitHub |
| Backups and schedules | Automatic backups with a limit you choose, and scheduled tasks |
| New servers | Create a server, import one, or send an instance from your computer |

</details>

<details>
<summary><b>👕 Accounts and skins</b></summary>

| Feature | What it does |
| --- | --- |
| Accounts | Several accounts, with sign-in tokens kept in the system keyring |
| Wardrobe | Add skins from a file, a URL or another player |
| Skin editor | Layers, undo, filters for the whole skin or one part, and presets such as Santa hat, Pumpkin head and Ghost. You can save your own presets |
| Capes | Pick from the capes you own and preview them in 3D |

</details>

<details>
<summary><b>⚔️ Bedrock and spin-offs</b></summary>

These work on Windows only.

| Feature | What it does |
| --- | --- |
| Bedrock | Worlds, servers and add-on import |
| Spin-offs | Dungeons, Dungeons II, Legends and both seasons of Story Mode. Found automatically from Steam and the Microsoft Store, or point the launcher at the `.exe` |

You need to own the games. Story Mode is no longer sold, so it only works if you already have a copy.

</details>

<details>
<summary><b>🔧 Tools</b></summary>

| Feature | What it does |
| --- | --- |
| Syncing | Share options, servers, worlds, configs, screenshots and mod data between instances |
| Settings backups | Game and mod settings are backed up before every launch and can be restored |
| Storage | See what takes up space and remove downloads that no instance uses. Files that can't be downloaded again go to the recycle bin |
| Move the launcher's folder | Move everything to another drive. Files are checked before the old ones are deleted |
| Updates | The launcher checks for signed updates at startup |
| Notifications | A history of what the launcher told you |
| Languages | English and Czech. Polish, German, Hungarian, Swedish, Russian, French, Italian and Turkish are partly translated |

</details>

## Building from source

You need Windows, [Rust](https://rustup.rs/) and the Visual Studio C++ build tools.

```powershell
git clone https://github.com/lucieneth/UnluckyLauncher.git
cd UnluckyLauncher
cargo run -p unlucky_launcher
```

`run.bat` does the same with a double click. `scripts/build_windows.sh` builds the installer.

## Credits

- **[Moulberry](https://github.com/Moulberry)**: author of [Pandora Launcher](https://github.com/Moulberry/PandoraLauncher), which this project is built on. Most of the foundations are Pandora's work, including accounts, instance management, the Modrinth and CurseForge browsers, deduplication, sync and sandboxing. If you like what it does, go give Pandora a star.
- **[Lucien](https://github.com/lucieneth)**: author and maintainer of Unlucky Launcher
- **[Claude](https://claude.com/claude-code)**: pair programmer

Unlucky Launcher is not affiliated with or endorsed by Pandora Launcher or its author.

## Feedback

Found a bug or have an idea? [Open an issue](https://github.com/lucieneth/UnluckyLauncher/issues). Please report Unlucky Launcher bugs here, not to Pandora.

---

<div align="center">
<sub>MIT License, see <a href="LICENSE">LICENSE</a>. Not an official Minecraft product. Not approved by or associated with Mojang or Microsoft.</sub>
</div>
