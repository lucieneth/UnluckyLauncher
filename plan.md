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
- [x] README: our own, with clear credit to Pandora and its MIT license.
- [x] `scripts/build_windows.sh` and the GitHub workflows build our installer
      and update manifest. How to release: [docs/releasing.md](docs/releasing.md).
- [ ] Before the first release: signing key and secrets in the GitHub repo,
      Mojang approval of our client id, and the repo public (the update check
      can't read a private one).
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

### Optimizations found (code review 2026-12-21, not measured yet)

Measure before and after each one (baseline above). Order = expected impact.

- [x] **O1 Backend stalls on long handlers.** `backend.rs` `handle()` awaits
      `handle_message` inline in the `select!` loop, so StartInstance,
      StartQuickplayInstance, login_flow (waits minutes for OAuth),
      UpdateCheck, UpdateContent, UnzipModpack, DownloadAllMetadata,
      UploadLogFile, Set skin/cape, ImportFromOtherLauncher, RenameInstance
      block watcher events and the 1s tick. `tokio::spawn` them like
      InstallContent already is; add a per-instance guard against double launch.
      Done: `is_long_running` in `backend.rs` spawns them (launch is already
      guarded by `launch_keepalive`); main runtime now has 2-4 workers.
- [x] **O2 Every launch re-hashes Java runtime, assets and libraries**
      (`launch/mod.rs` ~1421-1844, `check_sha1_hash`). Store a "verified"
      marker per asset index / library set / runtime and check only existence
      and size; full SHA1 only on first install or "Repair instance". Create
      the 256 asset prefix dirs once; stream downloads to disk instead of
      `response.bytes()`.
      Done: `verify_cache.rs` keeps (path, size, mtime) → sha1 in
      `verified_files.json`. Still open: stream downloads, asset prefix dirs.
- [x] **O3 Mod jars hashed and parsed serially on each scan, no persisted
      cache** (`instance.rs` `load_content_all` has `// todo: multithread?`;
      `mod_metadata.rs` `get_file`). Persist (path, size, mtime) → sha1,
      parallelize with rayon, 256 KB read buffer. Also `get_file` does
      `std::io::copy(..).ok().unwrap()`: a read error panics.
      Done: hashes go through `verify_cache`, rayon in `load_content_all`,
      read error returns the unknown summary.
- [ ] **O4 Startup blocks before first window**: `main.rs` runs
      `backend::start` (config, keyring, whole CurseForge cache, all instances
      incl. icon.png) before `frontend::start`; tokio has `worker_threads(1)`
      while lots of std::fs runs in async code. Show window first, load lazily,
      2-4 workers or move fs work to spawn_blocking.
- [x] **O5 Prelaunch renames and copies the whole mods folder every launch**
      (`backend.rs` `prelaunch_setup_mods`), reading non-library mods into RAM
      (`FromBytes`). Copy from path or hardlink/reflink, skip when nothing
      changed, run in spawn_blocking.
      Done: copies of the last session are kept in `.unlucky_kept_mods` and moved
      back when unchanged (`mods_session.rs`), not for sandboxed instances. Not
      hard linked, a game writing to a mod would damage the content library.
      Copies from path, `block_in_place` so cancelling can't restore mid-copy.
- [ ] **O6 Content install**: blocking `File::create`/`write_all` in the async
      download loop and a second hash via `get_path` right after download
      (`install_content.rs`). Reuse the known hash.
- [x] **O7 Icons decoded on the UI thread, cache expiry 1 s**
      (`png_render_cache.rs` `EXPIRY_SECONDS = 1`). Decode on the background
      executor, size-bounded LRU, cheaper resize filter.
      Done: background decode with blank placeholder, 30 s expiry, CatmullRom.
      No size bound yet (entries still expire after 30 s unused).
- [ ] **O8 Release profile**: `lto = "fat"`, strip debug info for shipping.
      `panic = "abort"` only after checking `catch_unwind` in `log_reader.rs`.
- [ ] **O9 1 s tick**: `check_child_processes` stats `original_mods` for
      every instance; playtime update + `cx.notify()` every second per
      running instance.
- [ ] **O10 Small stuff**: ~~`fs.rs` `get_sha1_hash` 8 KB buffer~~ (now 256 KB); content list
      re-lowercases and clones on update (`content_list.rs`); instance cards
      regrouped every render (`instance_list.rs`); interface config serialized
      on the main thread.
- [ ] Possible upstream bug: `scripts/build_windows.sh` moves
      `release/unlucky_launcher` without `.exe`.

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
