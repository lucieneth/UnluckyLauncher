<div align="center">

<img src=".github/assets/logo-wordmark.png" alt="Unlucky Launcher" width="560">

**A fast, native Minecraft launcher written in Rust.**

Java instances, Bedrock, spin-offs, mods, skins and servers in one window.<br>
No Electron, no web view: the interface is drawn on the GPU with [GPUI](https://www.gpui.rs/).

[![Download](https://img.shields.io/github/v/release/lucieneth/UnluckyLauncher?style=for-the-badge&label=download&color=ec4899)](https://github.com/lucieneth/UnluckyLauncher/releases/latest)
![Status](https://img.shields.io/badge/status-in%20development-8b5cf6?style=for-the-badge)
![Rust](https://img.shields.io/badge/rust-2024-f97316?style=for-the-badge&logo=rust&logoColor=white)
![Platform](https://img.shields.io/badge/platform-windows-38bdf8?style=for-the-badge)
[![License](https://img.shields.io/badge/license-MIT-22c55e?style=for-the-badge)](LICENSE)

<img src=".github/assets/quickplay.jpg" alt="Java page with worlds and servers" width="100%">

</div>

---

## What is this?

Unlucky Launcher keeps your Minecraft instances, mods, worlds and accounts together and gets you into the game quickly. Pick a world or a server on the first page and you are playing.

It is a fork of [Pandora Launcher](https://github.com/Moulberry/PandoraLauncher) by Moulberry, with our own interface and features on top. See [Credits](#credits).

## Download

**[Download the latest version for Windows](https://github.com/lucieneth/UnluckyLauncher/releases/latest)**, run the `Setup.exe` and pick a folder. It doesn't need administrator rights.

> [!WARNING]
> This is an early preview.
> - Windows may show a SmartScreen warning, because the installer isn't code-signed yet.
> - The Microsoft sign-in page says "PandoraLauncher", because we temporarily use Pandora's app ID until ours is approved.
> - From preview 2 on, the launcher checks for new versions at startup and in Settings. If you have preview 1, install the new version over it once. Your instances and accounts stay.

## Screenshots

<table>
  <tr>
    <td width="50%"><img src=".github/assets/java.jpg" alt="Java instances"></td>
    <td width="50%"><img src=".github/assets/bedrock.jpg" alt="Bedrock Edition"></td>
  </tr>
  <tr>
    <td align="center"><b>Java</b>: your instances, last played on top</td>
    <td align="center"><b>Bedrock</b>: worlds, servers and add-ons</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/mods.jpg" alt="Mod browser"></td>
    <td width="50%"><img src=".github/assets/wardrobe.jpg" alt="Wardrobe"></td>
  </tr>
  <tr>
    <td align="center"><b>Mods</b>: Modrinth and CurseForge</td>
    <td align="center"><b>Wardrobe</b>: skins and capes with a 3D preview</td>
  </tr>
  <tr>
    <td width="50%"><img src=".github/assets/sync.jpg" alt="Shared files"></td>
    <td width="50%"><img src=".github/assets/import.jpg" alt="Import instances"></td>
  </tr>
  <tr>
    <td align="center"><b>Sync</b>: share settings and worlds between instances</td>
    <td align="center"><b>Import</b>: bring instances from other launchers</td>
  </tr>
</table>

<div align="center">
<img src=".github/assets/instance.jpg" alt="Mods in an instance" width="100%">
<br><b>Instance</b>: mods, resource packs, shaders and logs in one place
</div>

## Highlights

- **Straight into the game.** The Java page lists your worlds and servers, with player counts and ping, and joins them in one click.
- **Java and Bedrock together.** Bedrock for Windows has its own page with worlds, servers and add-on import.
- **The spin-offs too.** Minecraft Dungeons, Dungeons II and Legends start from the same window, whether they came from Steam or the Microsoft Store (Windows only).
- **Mods stored once.** Instances share identical mod files instead of keeping a copy each.
- **Less work on every launch.** Files that were already verified and mods that didn't change are reused.
- **Unlucky Client built in.** Install and update [our client mod](https://github.com/lucieneth/UnluckyUtilityMod) straight from its GitHub releases.

## Features

<details open>
<summary><b>🎮 Instances</b></summary>

| Feature | What it does |
| --- | --- |
| Mod loaders | Vanilla, Fabric, Forge and NeoForge |
| Quickplay | Join a world or a server directly |
| Duplicate and export | Copy an instance, or export it as a zip, Modrinth or CurseForge pack |
| Playtime | Total time and current session for each instance |
| Logs | Live game output, old logs and log upload |
| Per-instance settings | Memory, JVM flags, Java binary and wrapper command |
| Sandbox | Limits which files and systems the game can reach |

</details>

<details>
<summary><b>🧩 Mods and content</b></summary>

| Feature | What it does |
| --- | --- |
| Modrinth and CurseForge | Browse mods, modpacks, resource packs and shaders |
| Updates | Check installed content, with release, beta or alpha channels |
| Toggles | Turn a mod off without deleting it |
| Modpacks | Install packs, including `.mrpack` files, each with its own mod settings |
| Share with friends | Save an instance as a small file with its mod list and configs. Mods from Modrinth and CurseForge are downloaded again, not copied |

</details>

<details>
<summary><b>👕 Accounts and skins</b></summary>

| Feature | What it does |
| --- | --- |
| Accounts | Several accounts, with sign-in tokens kept in the system keyring |
| Wardrobe | Add skins from a file, a URL or another player |
| Capes | Pick from the capes you own and preview them in 3D |

</details>

<details>
<summary><b>🔧 Tools</b></summary>

| Feature | What it does |
| --- | --- |
| Import | Prism, MultiMC, CurseForge, Modrinth and ATLauncher |
| Sync | Share options, servers, worlds, configs, screenshots and mod data between instances |
| Backups | Game and mod settings are backed up before every launch and can be restored |
| Notifications | A history of what the launcher told you |
| Languages | English, Czech, Polish, German, Hungarian, Swedish, Russian, French, Italian and Turkish |

</details>

## Planned

These are **not** in the launcher yet:

- **Fork an instance onto another Minecraft version**, finding the right version of each mod for it.
- **Storage cleaner** that shows what takes up space and can restore what it removed.
- **Skin editor** inside the Wardrobe.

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
