# Unlucky Launcher — Work Plan

**Open work only.** Finished items move to `done.md`. Rules live in
[memories.md](memories.md); read that first.

---

## What changed (2026-12-21)

Unlucky Launcher is now a **hard fork of [PandoraLauncher](https://github.com/Moulberry/PandoraLauncher)**
(MIT, © Moulberry), taken at upstream `8f0bb0833` on branch `unlucky`.
`upstream` is the git remote for Moulberry's repo.

Our own from-scratch code (phase 0–1: vanilla launch, ~13k lines) is parked in
`legacy/`, outside git. It is a reference only: take tests and ideas from it,
never the whole thing back.

**Why:** Pandora already ships most of what our phases 1–6 and 8–11 were going
to build: accounts in the keyring, log redaction, Modrinth + CurseForge, mod
dedup via hard links and reflinks, Fabric/NeoForge/Forge (no Quilt yet), modpacks,
cross-instance sync, instance import from MultiMC/Prism, ATLauncher, CF and Modrinth,
a skins page, and a sandbox. Rebuilding all of that would have taken months.

**What we bring that Pandora doesn't have:**
1. **Forking an instance onto another MC version**, with mods re-resolved.
2. **Full provenance per installed file**, plus a storage cleaner that can
   restore what it deleted.
3. Our skins workflow from UnluckyClient (staged Apply, cape grid) and later
   the skin editor.
4. Performance work: Pandora is fast, and we want to be measurably faster.

---

## Phase F0 — Make the fork ours ✅ in progress

- [x] Clone the repo, add the `upstream` remote, create the `unlucky` branch, park legacy code.
- [x] Rename everything that could collide with an installed Pandora: data dir
      (`%APPDATA%\UnluckyLauncher`), keyring entries, Windows socket name,
      AppContainer sandbox name and capability, window `app_id`, macOS
      keychain service, shortcut bundle id.
- [x] Rename user-facing name, User-Agent, and `UNLUCKY_*` build env vars.
- [x] Borrowed MSA client id and CurseForge key: dev-only, overridable by
      `UNLUCKY_MSA_CLIENT_ID` / `UNLUCKY_CURSEFORGE_API_KEY`, release build
      fails without them (`crates/auth/src/constants.rs`,
      `crates/schema/src/curseforge.rs`).
- [ ] **Our own icon and logo.** `package/windows.ico`, `package/*.svg`,
      `package/mac.icns`, and anything under `assets/` that carries Pandora's mark.
- [ ] README: our own, with clear credit to Pandora and its MIT license.
- [ ] `scripts/build_*.sh` and `.github/workflows/cd.yml`: they still build
      `PandoraLauncher-*` and point the update manifest at Moulberry's releases.
      Rewrite them before our first release; don't push a branch with CI
      enabled until this is done.
- [ ] Discord / bug-report links: both come from build env (`DISCORD_INVITE`,
      `GITHUB_REPOSITORY_URL`). The Discord fallback still points at
      Pandora's server, so either hide the button without the env var or
      point it at ours.
- [ ] Internal names (`PandoraIcon`, `PandoraSandbox`, the Java
      `com.moulberry.pandora.LaunchWrapper`) stay as they are for now:
      renaming them only adds conflicts with upstream. Revisit once we stop
      merging from upstream.
- [ ] Smoke test: sign in, create a Fabric instance, install a mod from
      Modrinth, launch, quit. With Pandora installed next to it, confirm the
      two don't share data or accounts.

## Phase F1 — Get to know the codebase and measure it

- [ ] Write an architecture map (crates, the backend ↔ frontend `bridge`
      messages, how install and launch flow) to `docs/architecture.md`.
- [ ] Baseline: cold start to first paint, RAM at idle, RAM with 30
      instances / 300 mods, binary size, clean and incremental build times.
      Compare against legacy `done.md` (bare GPUI floor ~165 ms, Pandora
      ~203 ms to window handle).
- [ ] Where Pandora breaks our rules (memories.md) and whether it's worth
      fixing: GPUI isn't pinned to a rev in `Cargo.toml`, only in
      `Cargo.lock`; the CF key is in source; and so on.

## Phase F2 — Provenance gap

Pandora already stores `ContentSource` (Modrinth/CF project id, manual) and
`ContentInstallReason` (standalone/dependency/modpack/update). For forking and
the cleaner we're missing **version_id, sha512, size, loader, mc_version,
installed_at**.

- [ ] Find **every** path that writes content: `install_content.rs`,
      modpacks, import from other launchers, manual drag-and-drop, update,
      `duplicate.rs`. None of them may skip the record.
- [ ] Extend the record, with a migration for existing instances (hash the
      files and look the versions up on Modrinth/CF; anything not found
      becomes `local`).

## Phase F3 — Instance fork onto another version ★

The headline feature. Spec unchanged from legacy plan phase 7:

- [ ] Resolver: for each **explicit** mod, find a version for (target MC, target
      loader), preferring release > beta > alpha.
- [ ] Build the dependency closure from scratch on the target. Never carry
      old dependencies over.
- [ ] Classify what doesn't resolve (*no version*, *only for another loader*,
      *deprecated/successor*, *renamed*). That UX **is** the feature; expect
      15–30% of a 150-mod pack to land there.
- [ ] Per-mod resolution UI: search a replacement, keep the old file, drop it.
- [ ] Non-destructive: a new instance, the source untouched. Dry-run report first.

## Phase F4 — Storage cleaner

- [ ] Storage accounting across the content library (Pandora already
      deduplicates; what's missing is a view of "what takes how much space").
- [ ] "Clean and restore later": delete the files, keep the provenance
      record, restore with one click. Dry run first.

## Phase F5 — Skins (port from UnluckyClient) and editor

- [ ] Compare Pandora's `skins_page.rs` with UnluckyClient's `SkinsScreen`; add
      what's missing (staged Apply skin → cape → re-fetch, owned capes grid).
- [ ] Skin editor as its own tab, as a non-destructive operation stack (spec
      in `legacy/plan.md`, phase 12).

---

## Backlog (deferred by choice — do not start unprompted)

- Server browser beyond what Pandora has.
- Modpack *authoring* tools.
- Linux/macOS packaging (keep the code portable).
- Plugin/extension API.
- Renaming internal `Pandora*` identifiers.
