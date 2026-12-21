# Unlucky Launcher — UI brief

A brief, not a spec. It says **what the launcher must let people do**, and
deliberately says nothing about where any of it goes. Layout, navigation
structure, grouping, and what deserves to be a whole screen versus a panel or a
popover are all open questions — that is the design work, and it should not be
pre-empted here.

---

## What this is

A Minecraft launcher for desktop. People use it to keep several game
installations ("instances") side by side, install mods into them, and launch
them. It is a tool people open every day, often just to press Play, and
occasionally to spend an hour reorganising 200 mods.

**Two things make it different from other launchers**, and both deserve to feel
like first-class ideas rather than menu items:

1. **Forking an instance onto a different game version**, carrying its mods
   across and re-resolving each one against the new version. Some mods will not
   have a version for the target and the user has to resolve those by hand — so
   the *unresolved* case is the normal case, not an error state.
2. **Shared storage across instances.** Identical mod files exist once on disk
   and are shared. This makes storage accounting meaningful and makes it possible
   to delete a mod's files but remember what it was, so it can be restored later.

## Constraints worth designing around

- **Native desktop app**, not a web page. Custom-rendered, so web conventions
  are available but not free.
- **Cold start is a headline feature** (~200 ms to a window). Whatever appears
  first must be renderable before any data has loaded.
- **Light and dark, plus user-supplied themes.** Users will write their own, so
  the system needs a small, legible set of roles rather than hundreds of
  one-off colours.
- **Density matters.** Real users have 30+ instances and 300+ mods in one
  instance. Anything that only looks right with three items is wrong.
- **Long-running background work is constant** — downloads, installs, migrations.
  Progress needs a home that does not trap the user on one screen.
- Keyboard navigation and search should be plausible, not an afterthought.

---

## What people need to be able to do

Grouped by intent, not by screen. Several of these may share a surface, or one
may need several — that is the open question.

### Instances

- See every instance and tell them apart at a glance (name, game version, mod
  loader, icon, when it was last played, whether it is running right now).
- Launch one. Launch a second while the first runs.
- Find one among many: search, filter by version/loader/favourite, sort.
- Create a new one: pick a game version, pick a loader, name it, give it an icon.
- Duplicate, rename, re-icon, delete, open its folder on disk, export it.
- Group or organise them somehow — folders, tags, favourites, pinning. Which of
  these is right is genuinely open.
- **Fork one to a different game version** (see its own section below).

### Inside an instance

- Manage its mods: see what is installed, enable/disable individually, remove,
  see which have updates, update them, see which are dependencies of others
  rather than things the user chose.
- See **where each mod came from** — which site, which project, which version,
  and whether the user installed it deliberately or it arrived as a dependency.
- Add mods: from the browser, or by dropping in a file.
- Manage resource packs, shader packs, worlds/saves, screenshots.
- Change its game version or loader version.
- Override settings for just this instance: memory, Java runtime, JVM arguments,
  window size, things to run before and after launch.
- See how much disk space it uses and what is using it.

### Finding and installing mods

- Search across **two different sites** (Modrinth and CurseForge) and not have to
  care which one a mod lives on, while still being able to tell.
- Narrow results: game version, loader, category, and other facets.
- Sort: relevance, popularity, recently updated.
- Read about a mod before installing: description, images, changelog, its
  versions, what it depends on, links out.
- Pick a specific version rather than always the newest.
- Install into one instance, or several at once.
- Understand and confirm what else gets installed as a dependency.
- See at a glance that something is already installed, and in which instances.
- **Handle mods that cannot be downloaded automatically.** Some CurseForge mods
  are legally undownloadable by third-party launchers; the user must fetch them
  in a browser. This is common, not exotic, and needs to feel like a step rather
  than a failure.

### Modpacks

- Browse and install modpacks from both sites.
- Import a modpack file the user already has.
- Export an instance as a shareable modpack.
- Update an installed modpack **without destroying mods the user added or config
  they edited** — so the user has to be shown what an update will change.

### Forking an instance to a new version ★

The flagship. Roughly: pick a source instance, pick a target game version and
loader, and get a new instance with the mods carried across.

What the design has to carry:

- This never modifies the source. That should be obvious without being told.
- Nothing is written until the user agrees — there is a preview/dry-run step.
- The result is a **report**, not a yes/no: for 150 mods, expect most to resolve
  automatically and a meaningful minority not to. Reasons differ and matter:
  *no version exists for the target yet* · *only exists for the other loader* ·
  *the project was abandoned and something else replaces it* · *it was renamed
  or absorbed into another mod*.
- Each unresolved mod needs a way forward: search for a replacement, keep the
  old file anyway, or drop it.
- The user needs to be able to work through a long list of these without losing
  their place, and to leave and come back.

### Accounts

- Sign in with a Microsoft account. The sign-in happens in the user's browser,
  so there is a "waiting for you to finish in the browser" state.
- Hold several accounts and switch between them.
- See which is active, remove one, and be told when one needs signing in again.
- Sign-in fails in specific, explicable ways (no Xbox profile, child account,
  region) — these need real messages, not an error code.

### Skins and capes

- Preview the current character in 3D, rotatable, with an animation toggle, and
  a Classic/Slim model switch.
- Choose from the capes the account actually owns, including no cape.
- Keep a personal library of skins: add from a file, from a URL, or copied from
  another player's account; open the folder; swap between viewing a skin as a
  character or as a flat texture.
- **Stage changes and apply them together**, with a way to reset — changing a
  skin and a cape should be one action, not two.

### Skin editing (later, but design for its existence)

- Edit a skin per body part, on both layers.
- Preview edits live on the 3D model.
- Apply **preset transformations** — e.g. a seasonal hat overlay, a
  greyscale filter — as one click, and remove them again as one click. These
  stack; the original is never destroyed.

### Java runtimes

- See which Java runtimes are installed and which instance uses which.
- Have the right one fetched automatically, and be able to override it.
- Set how much memory a game gets.

### Storage

- See total disk usage broken down into meaningful categories.
- See which instances are the expensive ones.
- Reclaim space: unused mod files, old game versions, caches.
- **Delete mod files but keep the record**, so an instance can be restored later.
  The user needs to understand this is reversible — that is the entire point.

### Running games

- See a game's console output **inside the launcher**, not in a separate window.
- Several games running at once, each with its own output.
- Filter by severity, search the output, follow the tail or scroll back through
  tens of thousands of lines.
- Copy it, save it, open the log folder.
- Kill a stuck game.
- When a game crashes, get told clearly, with the crash report to hand.

### Sharing settings across instances

- Choose that certain things — game options, keybinds, saves, resource packs —
  are shared between instances rather than duplicated per instance.
- Set this per item, and override it for an individual instance.

### Launcher settings

- Theme, including user-supplied ones.
- Defaults for memory, Java, download concurrency, console history.
- What the launcher does when a game starts (stay open, minimise, close).
- **Save and switch between named configuration profiles** — a whole settings
  set, not individual values.
- Language.

### Always present, wherever the user is

- Background work in progress, with enough detail to know what and how far,
  reachable from anywhere and not trapping the user on one screen.
- Things that need attention: an account needing re-auth, a failed download, a
  launcher update available.
- Which account is active, and a fast way to switch.

---

## States that need designing

These are where launchers usually fall apart, and they are not edge cases:

- **Nothing yet** — no instances, no accounts, first ever run.
- **Nothing found** — a search with no results, a filter that excludes everything.
- **Loading**, and specifically: the window is open but no data has arrived yet.
  This is the *first* thing every user sees, every time.
- **Offline** — browsing and launching should still work; installing cannot.
- **Partially failed** — 148 of 150 mods installed. Not success, not failure.
- **Needs the user** — blocked download, expired sign-in, unresolved fork.
- **Busy** — a long install running while the user wants to do something else.

## Deliberately not specified

Navigation model, information hierarchy, what is a page versus a panel versus a
dialog, how the two mod sites are visually distinguished, whether instances are
cards or rows, and where background progress lives. Those are the questions
worth answering, and answering them here would be guessing ahead of the design.
