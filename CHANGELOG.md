# Changelog

All notable changes to Prismatic are listed here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and versions follow
[Semantic Versioning](https://semver.org/).

## [2.0.0] - Unreleased

### Updating from 1.0.0

- **Linux:** open **Settings → Check for updates** once and 1.0.0 installs 2.0.0
  over itself.
- **Windows, installed with the MSI:** download the 2.0.0 MSI, open it and
  choose Everyone; it replaces 1.0.0.
- **Windows, installed with `setup.exe`:** uninstall 1.0.0 in Settings › Apps,
  then install the 2.0.0 MSI.
- **Windows, standalone exe:** download the new standalone exe.

From 2.0.0 on, Prismatic checks for updates on its own.

### Changed

- Prismatic is now a native app written in Rust (egui) instead of a web view,
  and no longer needs the WebView2 runtime on Windows.
- A new design: the editor is a sheet of ruled tables. The sections are on the
  left, the game and the save are lists in the top bar, and the party shows
  the characters side by side. Dark is the default; a light theme is in
  Settings › Appearance.
- A new, simpler app icon that stays clear at small sizes.
- Changed values turn amber and say what they were. A bar along the bottom
  lists every edit as before → after before you save, each with its own undo.
- The start screen leads with Open a game folder (with engine detection) and
  your recent games; the engines sit below and can be reordered with the
  mouse or the keyboard.
- The MSI installs for you alone, without administrator rights, or for
  everyone.
- The Linux packages need glibc 2.35 or later (Ubuntu 22.04, Debian 12).
- Settings start fresh: settings from 1.x (theme, shortcuts, engine order,
  remembered folders) are not carried over.

### Added

- Compare saves: compare the open save with another file or a backup, section
  by section or as a line diff of the raw data.
- Backups page: lists a save's backups with their time, their size and what is
  different in them, and compares or restores them. Restoring backs up the current file first.
- Batch edits for party, inventory, variables and switches (tick the entries,
  or all of them with Ctrl+B), such as
  setting every selected item's quantity in one undo step.
- A fast raw tree that stays responsive on large saves, with background
  search, keyboard navigation and copy of a value or its path.
- Keyboard control of the SQLite grid: arrow keys move between cells, Enter
  edits, Tab moves on, Esc cancels.
- Rebindable shortcuts with conflict checks, and a shortcuts overlay (F1 or
  Ctrl+/).
- A "System font" choice for the interface and value fonts, next to the
  bundled IBM Plex Sans and IBM Plex Mono.
- Downloads for more systems: Windows on ARM and 32-bit Windows, 64-bit ARM
  Linux, and macOS 11 or later (one app for Apple silicon and Intel).
- More kinds of download: a portable zip for Windows, and a Flatpak and a tar.gz
  for Linux. Every release lists its checksums in `SHA256SUMS.txt`.
- Ren'Py saves can be edited: numbers, texts and yes/no values, also those inside
  objects and dictionaries. After an edit the game may ask once whether you trust
  the save.
- Unity saves in .NET's binary format (`BinaryFormatter`) can be opened and
  edited.
- Update checks at startup, with a setting: Automatic (download and verify in
  the background, then offer to restart), Notify (offer the update) or Off.
  Updates are checked against the release signature, and the standalone exe
  updates itself in place. The Flatpak, the tar.gz and the macOS app link to a
  new version instead.

### Fixed

- A crash or a full disk while saving can no longer leave a half-written save:
  the new file is written next to the old one and then takes its place.
- Restoring the oldest of ten backups no longer deletes it instead.
- Wolf RPG Editor games were never auto-detected.
- The folder picker accepted folders the engine could not read: RPG Maker
  MV/MZ, VX Ace, Ren'Py, Pixel Game Maker MV and Wolf now ask for the game
  folder, the other engines for the save folder, and a wrong choice is
  explained.
- RPG Maker MZ saves (`.rmmzsave`, zlib-compressed) could not be opened.
- RPG Maker MZ's `config` and `global` files were listed as save slots.
- RPG Maker MV/MZ and VX Ace: permanent stat bonuses were labelled as if they
  were the characters' stats.
- RPG Maker MV/MZ: EXP edits were not written, and whole-number stats were
  saved as decimals.
- SQLite table and column names containing quotes broke queries; names are now
  quoted and checked against the database.
- Adding a SQLite row took no backup, and deleting rows asked for no
  confirmation.
- Undo in the inventory could change the wrong item while a search was active.
- Edits made in the raw tree were not counted as unsaved changes.
- Debug mode was forgotten after a restart, so it could not be switched off;
  its state is now read from the game's files.
- Switching Ren'Py debug mode off left the compiled patch behind, so debug mode
  stayed on; the RPG Maker MV/MZ plugin list kept a stray comma.
- Two backups taken within the same second overwrote each other.
- Backups of `save.dat2` were listed (and could be pruned) as backups of
  `save.dat`.
- The update behaviour setting was stored but never used.
- A failed update check was reported as "You're on the latest version".
- An update that failed could leave no Prismatic installed; now the old version
  stays. Unsaved edits are asked about right before an update restarts the app,
  a download that stops receiving data reports an error, and an update is
  accepted only if it was signed as that version for your system.
- RPG Maker VX Ace: saving lost links between the game's objects and damaged
  some numbers. Now only the values you edited change, large numbers, decimals,
  EXP and equipment are saved correctly, and a save that can't be written back
  exactly is refused and left as it is.
- Wolf RPG Editor: Japanese text is shown and saved correctly, and editing a
  variable in a large database no longer changes another one.
- RPG Maker MV/MZ: saving left out item list details and relabelled empty
  equipment slots. EXP edits apply to the actor's current class.
- Debug mode for VX Ace and Wolf adds a `Debug Mode.cmd` script, which works in
  a folder with any name. Prismatic no longer replaces or removes debug files
  it didn't make.
- Damaged saves of these engines could use up all memory; now they give an
  error.
- Text you are typing is kept when you scroll away, close the window, reload or
  switch saves. Text that can't be used counts as an unsaved change, and the app
  says what is wrong with it.
- Prismatic asks before saving over a file that the game changed since you opened
  it, and switching saves while one is being written no longer mixes them up.
- Text that looks like a number stays text when you edit it in the raw data.
- Database backups include changes that SQLite keeps in its WAL file, and
  database edits are saved completely or not at all.
- Japanese, Chinese and Korean text is shown, with your system's fonts.
- Large saves, long lists of changes and long values are much faster.
- Opening a folder without a supported engine keeps the open game open.
- The deep folder scan stops when you cancel it and doesn't follow links.
- A preferences file that can't be read is no longer overwritten.
- Crashes are recorded in `crash.log` in the settings folder. Nothing is sent.
- Flash: saving an edit changed the type of other values and damaged numbers
  above 268 million.
- Ren'Py: the save's variables are listed instead of its internal data.
- SugarCube: the variables are those of the current turn, not the oldest one in
  the save.
- Unity: XML saves are view only, JSON files with a byte order mark open, and
  JSON files keep their one-line or multi-line form.
- Pixel Game Maker MV: saves that aren't encrypted stay that way.
- A save that can't be written back exactly, such as one with numbers beyond 64
  bits, opens read-only. Damaged saves give an error instead of a crash or using
  up all memory.

### Removed

- The Windows `setup.exe`; use the MSI or the standalone exe.
- The Tauri/WebView app and its Svelte front end.
- The Node.js toolchain (pnpm, Turborepo, ESLint, Prettier); building needs
  only Rust.

## 1.0.0

First release, built with Tauri and Svelte (2026-03-21). Its release was removed after the move to egui; see 2.0.0 for how to update.

[2.0.0]: https://github.com/Extreme-Hunt/prismatic/releases/tag/v2.0.0
