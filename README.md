# Unlucky Launcher

A fast, native Minecraft launcher written in Rust (GPUI), with two things other
launchers don't do properly:

- **Forking an instance onto a different Minecraft version**, carrying its mods
  across and re-resolving each one against the new version.
- **Shared, content-addressed mod storage** with full provenance, so storage can
  be accounted for, cleaned, and restored later.

Work in progress. See [plan.md](plan.md) for what is being built and
[memories.md](memories.md) for the project rules.

## Built on Pandora Launcher

Unlucky Launcher is a fork of [Pandora Launcher](https://github.com/Moulberry/PandoraLauncher)
by Moulberry, used under the MIT License (see [LICENSE](LICENSE)). Most of the
launcher's foundations are Pandora's work, including accounts, instance
management, the Modrinth and CurseForge browsers, deduplication, sync and
sandboxing. If you like what it does, go give Pandora a star.

Unlucky Launcher is not affiliated with or endorsed by Pandora Launcher or its
author. Please report Unlucky Launcher bugs to us, not upstream.
