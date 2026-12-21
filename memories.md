# Unlucky Launcher — Rules

Read before touching the repo. Short on purpose: every line is here because
getting it wrong costs a rewrite, a security incident, or someone's modpack.
Work items live in [plan.md](plan.md); this file is only rules.

---

## Fork of PandoraLauncher (since 2026-12-21)

- **Credit stays.** Moulberry's copyright in `LICENSE` must never be removed
  (MIT). The README says plainly that we're built on Pandora.
- **Never touch Pandora's data.** Users will have both launchers installed.
  Every name either app keeps on disk or in the system (data dir, keyring
  entries, socket, AppContainer, app_id, bundle id) carries our name. A new
  identifier of that kind gets a `Unlucky`/`unlucky` prefix from the start.
- **User-facing name: Unlucky Launcher. Internal names (`PandoraIcon`,
  `PandoraSandbox`, …) stay** until we stop merging from upstream. Mass
  renames only create conflicts.
- **Upstream sync is deliberate.** `git fetch upstream` and merge into
  `unlucky` on a separate branch, with a smoke test. Our features go into
  their own modules/files where possible, so merges stay cheap.
- **Fixes for general Pandora bugs are worth sending upstream**, unless they
  touch what makes Unlucky different. Ask the user before every PR to upstream.
- `legacy/` is our original code, outside git. Reference only.

---

## Non-negotiable

1. **No install path writes a file without provenance.**
   `(platform, project_id, version_id, sha512, size, explicit|dependency, loader,
   mc_version, installed_at)` — every time, no exceptions, including manual
   drag-and-drop (record it as `local`). The fork feature, the storage cleaner and
   dedup are all this one record. A single install path that skips it silently
   breaks all three, and the damage isn't visible until phase F3 (fork).

2. **Redaction happens at the log sink, never at the call site.**
   A `tracing` layer that scrubs access tokens, refresh tokens, XSTS tokens and
   client secrets from every event. Call-site redaction is a rule that gets
   forgotten exactly once, and once is enough. Never log a whole auth response,
   even at trace. Test it: assert a known token string cannot appear in output.

3. **No secrets in the repo.** No CurseForge key, no Azure client secret, no
   signing material. Keys come from build-time env or the user. Credentials live
   in the platform keyring, never in config files, never in the data dir.
   UnluckyClient's plaintext `alts.json` is the anti-pattern, not the model.

4. **Develop on the borrowed Azure client id; never ship it.**
   Ours (`de9f4927-…`) is not approved by Mojang yet, so local builds sign in
   with PandoraLauncher's (`e5226706-…`). That is fine for development — a
   client id is a public identifier and we are signing into our own accounts.
   It must never reach users: the consent screen reads "PandoraLauncher", which
   is indistinguishable from phishing, and one revocation upstream kills both
   products at once.

   **This is enforced, not remembered.** `crates/auth/src/constants.rs` fails
   the *release* build unless `UNLUCKY_MSA_CLIENT_ID` is set. When approval
   lands, set that one variable — no code change. The same applies to
   Pandora's CurseForge key: `crates/schema/src/curseforge.rs` requires
   `UNLUCKY_CURSEFORGE_API_KEY` in release.

5. **Never touch the user's existing `.minecraft`.** Not to read, not to migrate,
   not "just to import their options". Ask, copy, never move, never write.

6. **Verify every download by hash before it enters the store.** A corrupt entry
   in a content-addressed store poisons every instance hard-linked to it, and
   the symptom appears in a different instance than the cause.

7. **Atomic writes for anything that matters** — temp file, fsync, rename.
   Manifests, configs, instance state. Crash-during-write must not eat a pack.

8. **Destructive operations are opt-in, dry-run first, and never touch the
   source.** Fork creates a new instance. Clean deletes links, keeps the
   manifest. A skin edit never modifies the source PNG — it stacks operations
   and flattens on Apply. Anything that removes user data shows exactly what it
   will remove before it removes it.

9. **Never bundle or redistribute Mojang cape or skin textures.** Stream them
   from Mojang and cache locally, same rule UnluckyClient already follows.

## Working rules

- **Before writing new code, look for it in Pandora.** It probably already
  exists (components in `crates/frontend/src/component`, backend helpers).
- **Don't hand-roll widgets gpui-component already has.** Check its component
  list before writing a picker, table, dropdown or dock. Same rule that keeps
  UnluckyClient's settings consistent.
- **GPUI and gpui-component are pinned.** Upstream pins GPUI only through
  `Cargo.lock`, so never run `cargo update` on gpui without its own task.
  An upgrade is its own task, with its own smoke test, on its own branch.
- **Keep `frontend` out of the dependency path of `backend`.** GPUI dominates
  compile time; a backend change that rebuilds it kills the iteration loop.
- **One HTTP client, from `reqwest_client`/backend, with retry and rate limiting.** No `reqwest::get`
  at a call site. Set a real `User-Agent` with contact info — Modrinth blocks
  generic ones.
- **Network is never on the UI thread.** Anything that can take 10ms is async
  with a visible progress state. "Super quick to load" is a promise about the
  UI thread specifically.
- **No network calls at startup on the critical path.** Render the window from
  cached state, then refresh. Cold start is the feature people notice first.
- **Never scrape NameMC.** No public API, Cloudflare-fronted, ToS-adjacent.
  Skins and capes go through `api.minecraftservices.com`; lookups through the
  session server. Build the feature, not the dependency.
- **Port from UnluckyClient rather than reinventing.** The MSA→Xbox→XSTS→MC
  chain, the XErr message table, the skins/capes API surface and the staged
  Apply flow are all written and proven there. Read the Java first; only the
  client id and the token storage should change.
- **Respect mod authors.** No bypassing CurseForge's third-party-download flag,
  no re-hosting, no stripping attribution. The blocked-download path opens a
  browser and asks the user — that's the correct behaviour, not a workaround
  to be engineered around.
- **Errors are shown, not swallowed.** Every failure the user can act on gets a
  message that says what failed and what to do. XSTS codes get human text.
- **Windows first, portable by construction.** Develop and test on Windows; keep
  paths, process handling and filesystem assumptions platform-neutral so Linux
  isn't a rewrite. Don't spend time testing other platforms yet.

## Process

- **Every phase ends with**: `cargo clippy` clean, build, and a real launch
  smoke-test. "It compiles" is not a gate.
- **Finished work moves to `done.md`.** plan.md holds open work only — a plan
  full of ticks stops being read, and stale entries get quoted back as if true.
- **Don't start backlog items unprompted.** The backlog in plan.md is deferred
  by choice, not by oversight.
- **Ask before adding a dependency that pulls a runtime** (webview, node, python).
  The point of this project is one fast binary.
- **PowerShell 5.1 `-Encoding utf8` writes a BOM.** For files a parser will read,
  use `[System.IO.File]::WriteAllText(path, text, UTF8Encoding($false))`.

## Scope guards

- Forge works because Pandora has it. We don't invest in it beyond what we get from upstream.
- The Skins tab manages **your own account** and nothing else. The editor is a
  separate tab and a separate step; it does not get built inside the skins port (F5).
- Feature parity with Prism is not the goal. The fork feature and the content
  store are the reasons this exists; everything else is table stakes and should
  cost as little time as table stakes deserve.
