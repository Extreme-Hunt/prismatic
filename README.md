<p align="center">
  <img src="packaging/icons/icon.png" alt="Prismatic" width="128" height="128">
</p>

<h1 align="center">Prismatic</h1>

<p align="center">
  A save editor for single-player games on Windows, Linux and macOS.<br>
  Change gold, items, party members, variables and switches, or anything else in the raw save, without losing a save.
</p>

<p align="center">
  <a href="https://github.com/Extreme-Hunt/prismatic/actions/workflows/ci.yml"><img src="https://github.com/Extreme-Hunt/prismatic/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/Extreme-Hunt/prismatic/actions/workflows/build.yml"><img src="https://github.com/Extreme-Hunt/prismatic/actions/workflows/build.yml/badge.svg" alt="Build"></a>
  <a href="https://github.com/Extreme-Hunt/prismatic/releases/latest"><img src="https://img.shields.io/github/v/release/Extreme-Hunt/prismatic?label=release" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/Extreme-Hunt/prismatic" alt="License"></a>
</p>

<p align="center">
  <img src=".github/assets/screenshot.png" alt="The Prismatic editor with an RPG Maker MV save open: three characters side by side in a table, with the changed values in amber and listed in a bar at the bottom" width="800">
</p>

---

Pick the game's engine, or let Prismatic detect it, and point it at the game or save folder. Open a save, edit the structured sections or the raw tree, and see every pending change before you save. Every write is preceded by a backup, and every change can be undone.

## Supported engines

| Engine | Save files | What you can edit | Debug mode |
|---|---|---|---|
| RPG Maker MV / MZ | `.rpgsave`, `.rmmzsave` | Party (stats, level, EXP, equipment), gold, inventory, variables, switches, raw | Adds a debug plugin: F9 variable and switch editor, F8 console |
| RPG Maker VX Ace | `.rvdata2` | Party, gold, inventory, variables, switches, raw | Adds a script that starts the game in test mode: F9, F8 |
| Ren'Py | `.save` | Variables (raw: view only) | Adds a config file: Shift+O developer console, Shift+R reload |
| Wolf RPG Editor | `.sav` | Variables, raw | Adds a script with debug flags: F3 debug window, F10 pause |
| Unity | `.json`, `.xml`, `.es3`; .NET binary (`BinaryFormatter`) in `.dat`, `.save`, `.sav`, `.bin`, `.gd` | Variables, raw (`.xml`: view only) | |
| Unreal Engine | `.sav` (GVAS) | Raw; variables are view only | |
| Pixel Game Maker MV | `.json` | Variables, switches, raw | |
| Flash / AIR | `.sol` | Variables, raw | |
| SugarCube / Twine 2 | `.save` (exported) | Raw; variables are view only | |
| SQLite | `.db`, `.sqlite`, `.sqlite3` | Table rows: edit cells, add and delete rows | |

After you edit a Ren'Py save, the game may ask once whether you trust it, because the game didn't write it itself. Answer Yes to load it. Prismatic removes the save's old signature, because Ren'Py refuses a save whose signature doesn't match.

Debug mode is a switch at the bottom left of the editor. It lists the files it adds, and switching it off removes them again; its state is read from the game's files, so it survives a restart.

## Download and install

Get the latest release from the [Releases page](https://github.com/Extreme-Hunt/prismatic/releases/latest).

**Windows** 10 or later. Most computers need the `x64` files; `arm64` is for Windows on ARM and `x86` for 32-bit Windows.

- `….msi`: installer. Installs for you alone (no administrator rights) or for everyone.
- `…-standalone.exe`: no installation; run it from any folder. `…-portable.zip` holds the same exe with the licences.

**Linux** on `x86_64` or `aarch64` (64-bit ARM), with glibc 2.35 or later:

- `….deb` for Debian, Ubuntu and derivatives: `sudo apt install ./prismatic-*.deb`
- `….rpm` for Fedora, openSUSE and derivatives: `sudo dnf install ./prismatic-*.rpm`
- `….AppImage` for any distribution: `chmod +x prismatic-*.AppImage`, then run it.
- `….flatpak`: `flatpak install --user ./prismatic-*.flatpak`. It can read and change all your files, as games keep saves anywhere.
- `….tar.gz`: unpack it anywhere and run `bin/prismatic`.

**macOS** 11 or later, Apple silicon and Intel:

- `…-macos-universal.dmg`: open it and drag Prismatic to Applications. The app isn't notarized by Apple, so macOS blocks it the first time. On macOS 15 and later, allow it under **System Settings → Privacy & Security → Open Anyway**; on macOS 11 to 14, right-click the app and choose **Open**.

`SHA256SUMS.txt` lists the checksums, and `gh attestation verify <file> --repo Extreme-Hunt/prismatic` shows that GitHub built a file from this repository.

Prismatic checks for updates at startup and verifies each download against the release signature. **Settings → General → Updates** chooses Automatic (download in the background, then offer to restart), Notify (offer the update) or Off. The Flatpak, the tar.gz and the macOS app don't replace themselves: they tell you about a new version and link to it.

**Updating from 1.0.0:** on Linux, use **Settings → Check for updates** once and 1.0.0 installs 2.0.0 over itself. On Windows, download the MSI and open it: it replaces a 1.0.0 installed with the MSI (choose *Everyone*), and asks you to uninstall one installed with `setup.exe` first. From 2.0.0 on, Prismatic checks for updates on its own. Settings from 1.x are not carried over. See the [changelog](CHANGELOG.md).

## Where saves usually live

Engines marked *game folder* want the folder the game is installed in and find the saves inside it; the others want the folder holding the saves.

| Engine | Choose | Saves are read from |
|---|---|---|
| RPG Maker MV / MZ | game folder (with `Game.exe`) | `www/save` (MV) or `save` (MZ) |
| RPG Maker VX Ace | game folder (with `Game.exe` and `Data`) | `Save*.rvdata2` in the game folder |
| Ren'Py | game folder (with `game` and `renpy`) | `game/saves`, and `%APPDATA%\RenPy\<game>` on Windows `~/.renpy/<game>` on Linux or `~/Library/RenPy/<game>` on macOS |
| Wolf RPG Editor | game folder (with `Game.exe` and `Data`) | `Save` |
| Pixel Game Maker MV | game folder (with `Resources`) | `Resources/save` |
| Unity | save folder | Windows: `%USERPROFILE%\AppData\LocalLow\<company>\<game>`; Linux: `~/.config/unity3d/<company>/<game>`; macOS: `~/Library/Application Support/<company>/<game>` |
| Unreal Engine | save folder | Usually `%LOCALAPPDATA%\<game>\Saved\SaveGames` |
| Flash / AIR | save folder | Windows: `%APPDATA%\Macromedia\Flash Player\#SharedObjects`; Linux: `~/.macromedia/Flash_Player/#SharedObjects`; macOS: `~/Library/Preferences/Macromedia/Flash Player/#SharedObjects` |
| SugarCube / Twine 2 | save folder | Wherever you exported the `.save` files (often Downloads) |
| SQLite | save folder | Next to the game's data; depends on the game |

On Linux, Windows games run through Wine or Proton keep their saves inside the prefix, under the Windows paths above.

## Your saves are safe

- **Backup before every write.** Saving, restoring and SQLite edits first copy the file to a `save_backups` folder next to it, named after the save and the time.
- **See before you save.** A changed value says what it was, and the bar at the bottom lists every pending edit as before → after, and each one has its own undo. Ctrl+Z and Ctrl+Y undo and redo across sections and the raw tree.
- **Compare.** Compare the open save with another save or a backup, section by section or as a line diff of the raw data.
- **Restore.** The Backups page lists a save's backups with what is different in them, and restores any of them; the current file is backed up first.
- **Nothing is lost by accident.** Switching saves, leaving the game or closing the window with unsaved edits asks first, and Reload shows what changed on disk.

## Build from source

You need [Rust](https://rustup.rs/) (stable).

```sh
cargo run -p prismatic --release
```

On Linux, install the headers eframe needs first (Debian/Ubuntu names):

```sh
sudo apt-get install libwayland-dev libxkbcommon-dev libxcb-render0-dev \
  libxcb-shape0-dev libxcb-xfixes0-dev libgl1-mesa-dev
```

On Windows, the MSVC toolchain (Visual Studio Build Tools) is the default; the GNU toolchain works too, with MSYS2's `windres` on the `PATH` for the exe's icon.

Checks, as CI runs them:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

The UI tests run headless. Rendered screenshots of every screen are behind a feature and need a GPU or a software adapter:

```sh
PRISMATIC_SHOTS_DIR=shots cargo test -p prismatic --features screenshots --test screenshots
```

All test saves are synthetic and generated by the tests.

## Project layout

```
prismatic/
├── crates/
│   ├── prismatic/        # The app (eframe/egui): screens, editor, dialogs, preferences, updater
│   ├── prismatic-core/   # No UI: the ten engines, debug patches, backups, diff, folder scan, SQLite
│   └── marshal-rs/       # Ruby Marshal reader and writer (vendored, WTFPL)
├── xtask/                # cargo xtask: latest.json and signature checks
├── packaging/            # Installer scripts and artwork, icons, updater public key
└── .github/              # CI, build and release workflows
```

## Releasing

Releases are built, signed and published by [`.github/workflows/release.yml`](.github/workflows/release.yml) when a version tag is pushed. The packages are built and tested by [`build.yml`](.github/workflows/build.yml), the workflow that also checks every pull request (macOS only for a release or when started by hand), with [`packaging/windows/package.ps1`](packaging/windows/package.ps1) (WiX 5), [`packaging/linux/package.sh`](packaging/linux/package.sh) (nfpm and appimagetool), [`packaging/linux/flatpak-bundle.sh`](packaging/linux/flatpak-bundle.sh) and [`packaging/macos/package.sh`](packaging/macos/package.sh), which also run locally. A separate job signs them with [`sign.sh`](.github/scripts/sign.sh); it is the only one that gets the key, and it compiles nothing. Then come `cargo xtask latest-json` and `cargo xtask verify` (see [`xtask/src/main.rs`](xtask/src/main.rs)).

One-time setup (repository owner): under **Settings → Secrets and variables → Actions**, add two repository secrets:

- `UPDATER_SIGNING_KEY`: the content of the updater private key file, the key with ID `7E925295FA6C13FA`. Its public key is in [`packaging/updater.pub`](packaging/updater.pub) and built into every release since 1.0.0.
- `UPDATER_SIGNING_KEY_PASSWORD`: the key's password (leave it out if it has none).

To check them, run the [Test the signing key](.github/workflows/test-signing-key.yml) workflow from the Actions tab. It signs a dummy file and publishes nothing.

The release fails if the key is missing, and checks every signature against `packaging/updater.pub` before publishing, so a wrong key can't reach users.

To release:

1. Set `version` in [`crates/prismatic/Cargo.toml`](crates/prismatic/Cargo.toml), for example `2.0.0`, and make sure `CHANGELOG.md` has a `## [2.0.0]` section; it becomes the release notes.
2. Tag and push: `git tag v2.0.0 && git push origin v2.0.0`. The tag must match the version.

The workflow builds every package under [Download and install](#download-and-install), signs those that update themselves, adds `SHA256SUMS.txt`, and uploads everything, `latest.json` included, to a draft that it then publishes as the latest release. A tag with a suffix, such as `v2.1.0-rc.1`, becomes a pre-release that installed copies aren't offered. A published version can't be released again.

## Licence

Prismatic is licensed under the [GNU General Public License v3.0 only](LICENSE) (GPL-3.0-only).

Third-party components keep their own licences, listed in the app under **Settings → About**:

- the Rust crates compiled into Prismatic ([`crates/prismatic/assets/licenses/rust-crates.txt`](crates/prismatic/assets/licenses/rust-crates.txt), generated with cargo-about; see [`crates/prismatic/about/README.md`](crates/prismatic/about/README.md));
- [IBM Plex Sans and IBM Plex Mono](crates/prismatic/assets/fonts/IBMPlex-OFL.txt), under the SIL Open Font License 1.1;
- [marshal-rs](crates/marshal-rs/LICENSE.md), under the WTFPL.
