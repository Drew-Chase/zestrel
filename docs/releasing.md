# Releasing

A tag such as `v0.2.0` makes a release on GitHub, with its part of the changelog and these files:

| File | For |
|---|---|
| `zestrel-v0.2.0-windows-x86_64-setup.exe` | Windows, made with NSIS |
| `zestrel-v0.2.0-windows-x86_64-setup.msi` | Windows, made with WiX, for managed computers |
| `zestrel-v0.2.0-windows-x86_64-portable.zip` | Windows, without installing |
| `installer.sh` | Linux. Downloads the archive below and sets it up |
| `zestrel-v0.2.0-linux-x86_64-portable.tar.gz` | Linux, without installing |
| `SHA256SUMS.txt`, `SHA256SUMS.txt.sig` | Checksums, and the signature that updates are checked with |

## Once, before the first release

```sh
just update-key
```

It makes the key that signs updates, puts the public half into `crates/update/key.pub` and the private half into the
repository's secret `UPDATE_SIGNING_KEY`. Commit `key.pub`, and move the file it names into a password manager. Whoever
has that file can install anything on every computer with Zestrel. Without it, installed copies never update again.

Releases can't be made while `key.pub` is empty.

## Every release

Write what changed since the last version into [CHANGELOG.md](../CHANGELOG.md) first, under "Unreleased". That goes for
betas too. A version that ends its betas sums up what they brought, because most people never saw them.

```sh
just publish 0.2.0
```

This moves the unreleased notes to the new version, sets the version in `Cargo.toml`, commits, tags and pushes. It stops
when there are no notes. A tag made by hand works too, when it matches the version in `Cargo.toml` and has notes: `just check-release v0.2.0` tells. The first release can simply be the tag `v0.1.0`.

The workflow [release.yml](../.github/workflows/release.yml) then runs the tests, builds, installs, updates and removes
each installer on GitHub's computers, and publishes only when all of that works. Tags with a hyphen, such as
`v0.2.0-beta.1`, become prereleases, which nobody is updated to. Started by hand on GitHub, the workflow builds and
tests without publishing.

A release only recompiles Zestrel itself. [release-cache.yml](../.github/workflows/release-cache.yml) compiles everything
else on `master` whenever dependencies change. Without that cache releases still work, but take longer.

The website needs nothing: it asks the API, which looks at GitHub every ten minutes. Notes changed later on the release's
page on GitHub reach the [changelog](https://zestrel.app/changelog/) the same way. It lists prereleases too, marked as previews.

People never have to visit GitHub: the API passes the files on, under `https://api.zestrel.app/releases/VERSION/FILE`. The version
may be `latest`, and the file may leave out `zestrel-vVERSION-`, so those links never change. `https://zestrel.app/install.sh` is
`installer.sh` from `master`. The app itself still updates from GitHub, where it checks the signature.

## What gets installed

**Windows** asks for an admin once. Zestrel goes to `Program Files\Zestrel` with a shortcut in the start menu. A service
named Zestrel starts the app in the background for everyone who signs in, unless they turned that off, and starts it
again if it crashes. The installers aren't signed yet, so Windows warns about an unknown publisher.

**Linux** needs no admin. `installer.sh` puts everything into the home folder: the program into `~/.local/lib/zestrel`,
the command `zestrel` into `~/.local/bin`, a `.desktop` file, an icon, and a systemd service of the user. The service
starts with the desktop. `installer.sh --uninstall` removes it all and keeps the settings and the
sign-in. With `--purge` those go too: the folder `~/.config/zestrel` and the entries in the keychain.

**Portable** versions install nothing and keep everything in the folder `data` beside the program: the settings, the
sign-in and the computer's key. Whoever gets a copy of that folder is signed in too, because the system's keychain
doesn't protect it. In a folder they can't write to, they forget the sign-in when they end. They only start when you
sign in if you turn that on, which writes the one thing outside the folder: the `Run` key or an autostart file.
Next to an installed copy, they count as a computer of their own, but only one of the two runs at a time.

## Updates

The app looks for a newer release after it starts and every six hours. It only trusts a list of checksums signed with
the key above, and only installs a newer version than its own.

- While nobody would notice, it updates by itself: no window is open, nobody is connected, and it isn't connected to
  another computer.
- Otherwise the settings show a dot, and a button to update now.
- With an installer on Windows, the service downloads and installs, because the app may not write to `Program Files`.
  What it did is in `Program Files\Zestrel\update\service.log`.
- On Linux, the new version's `installer.sh` replaces the old one, and the service starts again.
- Portable versions replace their own program.

Development builds never update, unless `ZESTREL_UPDATES` and `ZESTREL_UPDATE_KEY` point them to a release of your own.

## Building installers yourself

`just setup-packaging` installs the tools, apart from [NSIS](https://nsis.sourceforge.io), and `just package` writes to
`dist/`. The `.msi` needs the .NET SDK. `SKIP_MSI=1` leaves it out.
`just test-installers` really installs and removes Zestrel on Windows, so it is meant for CI. On Linux it uses a
temporary home folder.
