# Prismatic: product record

Recorded 2026-12-22 for the egui rewrite. The product reading below is user-confirmed unless marked as a repository observation.

## Purpose and audience

Prismatic is a desktop save editor for players who want to change their own single-player game saves: gold, items, party members, variables, switches, or the raw save tree. *(confirmed)*

The core promise is that a save is never lost. Every write is preceded by a backup, edits can be undone, and the user can see a diff of what changed. *(confirmed)*

## Platforms and stack

- Windows, Linux and macOS desktop. *(macOS since the user request of 2026-12-27)*
- Being rewritten from Tauri + Svelte to native Rust with egui. The Rust engine code is kept. *(confirmed, user request)*

## Supported engines

RPG Maker MV/MZ, RPG Maker VX Ace, Ren'Py, Wolf RPG Editor, Unity (JSON/XML/ES3, .NET binary), Unreal (GVAS), Pixel Game Maker MV, Flash/AIR (.sol), SugarCube/Twine 2, SQLite. Debug-mode patches exist for MV, VX Ace, Ren'Py and Wolf. *(confirmed)*

## Prioritized tasks

1. Pick the game's engine (or auto-detect it) and point Prismatic at the save folder.
2. Open a save and edit structured sections: party, inventory, gold, variables, switches.
3. Edit anything else through the raw tree, or SQLite tables directly.
4. Save safely: backup first, undo/redo, see what changed, restore a backup, compare two saves.
5. Turn an engine's debug mode on or off in the game.

*(repository observation, consistent with the confirmed reading)*

## Scope of the rewrite

- Full feature parity with the Tauri version, including settings, themes and accent colour, rebindable shortcuts, engine-card reordering, batch edits, save comparison and the SQLite grid. *(confirmed)*
- Known bugs are fixed during the port. *(confirmed)*

## Delivery constraints

- Keep the installers (MSI, deb, rpm, AppImage) and the standalone Windows exe; no setup.exe. *(confirmed, user request 2026-12-24)* The same releases as ReasonCraft besides: portable zip, tar.gz, Flatpak, universal macOS DMG, and the ARM and 32-bit Windows builds. *(user request 2026-12-27)*
- Keep auto-update: existing 1.0.0 installs must be able to update to the egui version through the published `latest.json` and its minisign signature. *(confirmed)*
- App identifier `com.extremehunt.prismatic`, product name "Prismatic", GPL-3.0. *(repository observation)*

## Binding facts

- The UI is English only; there is no i18n today. *(repository observation)*
- No user's personal data, real save files or game titles may be committed; tests use synthetic fixtures. *(confirmed by the owner's privacy instruction)*

## Decisions

- 2.0.0 starts with fresh settings; nothing is migrated from the 1.0.0 WebView storage. *(confirmed 2026-12-22)*
