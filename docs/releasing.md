# Releasing

Pushing a `v*` tag builds the Windows installer on GitHub and puts it in a
**draft** release. Nobody gets the update until you publish that draft.

| File | For |
| --- | --- |
| `UnluckyLauncher-Windows-x86_64-Setup.exe` | Installer (NSIS). Installs for the current user, no admin rights. |
| `UnluckyLauncher-Windows-x86_64-Portable.exe` | The bare exe. The in-app updater also downloads this one. |
| `update_manifest_windows.json` | What the launcher reads to see if there is a newer version. |

## One-time setup

### 1. Signing key

The launcher only installs updates signed with our key. **If the private key or
its password is lost, installed launchers can never be updated again.** Keep a
copy in a password manager, and never in the repo.

```powershell
cargo install cargo-packager --version 0.11.8 --locked
cargo packager signer generate --path "$HOME\unlucky-updater.key"
```

This writes `unlucky-updater.key` (private) and `unlucky-updater.key.pub`.

### 2. Secrets and variables

```powershell
Get-Content -Raw "$HOME\unlucky-updater.key" | gh secret set SIGNER_SECRET_KEY
gh secret set SIGNER_PASSWORD
gh secret set UNLUCKY_CURSEFORGE_API_KEY
Get-Content -Raw "$HOME\unlucky-updater.key.pub" | gh variable set UNLUCKY_UPDATE_PUBKEY
gh variable set UNLUCKY_MSA_CLIENT_ID
```

`DISCORD_INVITE` is an optional variable for the Discord button.

`UNLUCKY_MSA_CLIENT_ID` must be our own Azure id, never Pandora's (see
[memories.md](../memories.md)). Until Mojang approves it, builds work but signing
in does not, so don't publish a release before then.

## Making a release

```powershell
git tag v0.1.0
git push origin v0.1.0
```

Download the installer from the draft release, try it, then publish the draft.
Tags with a suffix, like `v0.2.0-beta.1`, become prereleases. The launcher does
not offer those as updates.

To build an installer without a release, run the **Release** workflow by hand on
the Actions tab. The files end up on that run.

## While the repository is private

The launcher downloads updates without signing in, and GitHub answers 404 for
private repositories. So **updates only start working once the repository is
public**; until then the check silently does nothing. Never put a GitHub token in
the launcher to get around this: anyone can read it out of the exe.

To keep the source private for longer, publish the files in a separate public
repository and pass its URL as `GITHUB_REPOSITORY_URL` in `cd.yml`.

## Not done yet

- The exe is not signed with a Windows code-signing certificate, so SmartScreen
  warns on first run.
- Linux and macOS still have build scripts, but the workflow doesn't run them.
