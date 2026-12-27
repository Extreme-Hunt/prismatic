# Prismatic: design record (egui 2.0)

The "Ledger" design, chosen and approved 2026-12-27 out of three directions; it replaces the "Obsidian Prism" look of 2026-12-22. The product facts are in `product.md` next to this file. Contrast is checked by the tests in `crates/prismatic/src/theme.rs`: at least 4.5:1 for text, 3:1 for control outlines.

## The idea

A save is a sheet of values, so the editor looks like one: ruled tables, cells that touch, numbers lined up on the right, no cards. The one strong colour is amber, and it always means "changed, not saved yet": in the cell ("was 14", then the new value) and in the bar along the bottom of the window.

- Structure comes from rules: a strong rule starts a table, hairlines separate rows and columns. No gradients, glow, hover lifts or decorative animation.
- Dark is the default; light has the same roles and is in Settings › Appearance.

## Colour roles

| Role | Dark | Light | Used for |
|---|---|---|---|
| canvas | `#14161b` | `#ffffff` | the page, tables, fields |
| panel | `#1c1f26` | `#eef0f5` | top bar, rails, page headers, hovered rows |
| raised | `#252a36` | `#f6f7fa` | bottom bar, dialogs, menus, messages |
| hover | `#2e3446` | `#dde1ea` | the active section, the band with the characters' names, hovered buttons |
| divider | `#333844` | `#d3d8e2` | hairlines (decorative) |
| control outline | `#7a8295` | `#7d8596` | fields, checkboxes, buttons, dialogs |
| text | `#e9ebf1` | `#16181d` | values, labels |
| text secondary | `#a6adbd` | `#4f5665` | column headings, hints, paths, the rule that starts a table |
| faint | `#8b93a4` | `#656c7a` | values with nothing in them: 0, None, No name |
| accent | `#6c5ce7` | `#5b4bd6` | the main button, ticked checkboxes, switches that are ON |
| focus | `#b8aeff` | `#5040c8` | links and the 2 px focus outline |
| modified / tint / ink | `#d9bd6a` / `#4b3b0a` / `#ffe9a8` | `#6a5000` / `#ffe59a` / `#2b2000` | a changed cell or chip: old value / fill / new value |
| danger / tint / fill | `#ff9d94` / `#4a1f20` / `#b3322c` | `#a8231d` / `#fbe1df` / `#b3322c` | errors / a refused cell / a button that destroys something |
| success | `#7fd6ab` | `#046c4e` | a folder that checks out |

Selected rows use the accent mixed into the canvas (27% dark, 14% light). The accent presets and the custom accent stay: a custom accent too light for white text gets near-black text, and links and the focus outline are adjusted until they are readable.

**Meaning never rests on colour alone:** a changed cell says what it was, switches say ON or OFF, errors say what is wrong.

## Typography

**IBM Plex Sans** (Regular, SemiBold) for the interface and **IBM Plex Mono** (Regular, SemiBold) for numbers, raw values and paths. Both are bundled, so rendering doesn't depend on what's installed. Digits all have the same width in each of them.

| Role | Size / weight | Where |
|---|---|---|
| title | 20 / 600 | the heading of a section or page |
| subtitle | 16 / 600 | the lists on the start screen and in the inventory, dialog titles |
| section | 14 / 600 | names, the active section, the changes count |
| body | 14 / 400 | everything else |
| label | 13 / 600 secondary | column headings |
| meta | 13 / 400 secondary | hints |
| numeric | Mono 14 | values; SemiBold when changed |

## Layout

- **Editor, top bar (48 px):** the mark (closes the game), the game and the save as lists to switch from, the search field of the section, Undo, Redo, Settings.
- **Editor, section rail (176 px):** the sections the save has with how much each holds, or a database's tables. At the bottom Compare, Backups, Reload from disk and the debug switch with the keys it adds.
- **Editor, bottom bar (56 px):** "3 unsaved changes", a chip per change ("Gold 1,500 → 99,999") with its own undo, Discard all, Save. Chips that don't fit are in the list behind "2 more". With nothing pending it says when the save was last written.
- **Party:** characters are columns, values are rows; the names stay in view while scrolling. **Inventory:** items, weapons and armors side by side; in a narrow window weapons and armors share the right half.
- **Compare and Backups** are pages next to the sections, not dialogs. Backups says for each one what is different from the open save.
- **Before a save is open** the page lists the saves with size and date.
- **Start:** Open a game folder in the header, then recent games and all engines as two tables.
- **Folder browser and Settings** fill the window. Settings has one row per setting: name and effect on the left, the control on the right.
- **Dialogs** only ask or report: 460 px, title, text, a rule, the buttons at the right.
- **Minimum window 900×600.** At that size party scrolls sideways under the pinned names, and the selection bar moves below the heading.

## Interaction

- Shortcuts (rebindable): Ctrl+S save, Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y undo/redo, Ctrl+R reload, Ctrl+F search, Ctrl+B select all or none, Ctrl+O open a game folder.
- Every list has checkboxes; the bar for changing the selected entries together appears next to the heading while something is selected.
- Text that can't be used stays in its cell, with the reason under it and what the save still holds.
- Every dialog: focus goes to the first useful control, Esc closes, and focus returns to what opened it.
- Confirmation only for consequences: restoring a backup, deleting SQLite rows, discarding all changes, reverting a debug patch. Ordinary edits are undoable and don't ask.
- Buttons that destroy something are red and say what they do ("Delete 3 rows", "Reload and discard"), never just "OK".
- Loading is shown only for file work done off the UI thread, in the place where the result will appear.

## Icons

egui-phosphor (regular weight), only where an icon is clearer or a word doesn't fit: search, undo, redo, settings, close, zoom. Icon-only buttons have a tooltip and an accessible name. The engine logos are the existing SVGs.

**App icon and mark:** one beam goes into a solid floppy and three come out (red, yellow, violet). In the app it has no tile: a light floppy on the dark theme, a dark one on the light theme (`crates/prismatic/assets/logo-dark.svg`, `logo-light.svg`). The app icon is the light floppy on a `#14161b` tile (`logo.svg`); 32 and 16 px have their own drawings in `packaging/icons`, so their edges sit on whole pixels. The PNGs, `icon.ico` and the installer bitmaps are rendered from these files.

## Copy

Plain and specific: "Saved 14:20. Backup kept in save_backups." / "Couldn't read this save: <reason>." No exclamation marks and no reassurance slogans.
