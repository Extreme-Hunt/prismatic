# Prismatic: design record (egui 2.0)

Decided 2026-12-22 for the egui rewrite, following the approved plan (`docs/plans/2026-12-22-egui-rewrite.md`). The product facts are in `product.md` next to this file. Contrast ratios below were measured on the actual colour pairs (WCAG formula); the rendered result still has to be checked in the running app.

## Identity kept from 1.x

1.x had a recognisable look, called "Obsidian Prism" in its CSS: near-black blue surfaces, a violet accent, and a thin spectral gradient line. It stays. The changes are for legibility and meaning, not a new brand.

- **Spectral line:** a 1 px violet → blue gradient (transparent at both ends), used in **one place only**, under the top bar. It's the app's signature, not a decoration for every panel.
- **No glow, no hover lifts, no decorative animation.** egui's short default transitions are enough.

## Colour roles

| Role | Dark | Light | Used for |
|---|---|---|---|
| canvas | `#08080f` | `#f6f6fa` | window background, central pane |
| panel | `#0e0e16` | `#ffffff` | side panes, top bar |
| raised | `#131320` | `#eeeef5` | dialogs, menus, table header, cards |
| hover | `#1a1a28` | `#e6e6f0` | row and button hover |
| divider | `#2c2c40` | `#d6d6e2` | separators (decorative, no contrast requirement) |
| control outline | `#62627e` (3.3:1 on panel) | `#85859e` (3.6:1) | text fields, checkboxes, dropdowns, so editable fields read as editable |
| text | `#d0d0e0` (12.6:1) | `#1b1b2a` (17:1) | values, labels |
| text secondary | `#808098` (4.8:1 on raised) | `#55556e` (6.3:1) | metadata, column headers, hints |
| accent | `#6c5ce7` fill, white text 4.9:1 | `#5b4bd6` fill, white 6.1:1 | primary button (Save), selection fill |
| accent text / focus | `#9d8ff5` (7:1) | `#5b4bd6` (6.1:1) | links, the focus ring (2 px), the active tab underline |
| modified | `#f59e0b` on tint `#2a2110` (7.4:1) | `#b45309` (4.7:1) | unsaved values: an amber bar in the left margin of the row, plus a "Changed" label in the changes panel |
| danger | `#f87171` (7:1) | `#c62828` (5.2:1) | destructive buttons, errors |
| success | `#10b981` (7.6:1) | `#047857` (5.1:1) | "Saved" status |

1.x's muted text `#505068` measured 2.6:1 and is gone; metadata uses "text secondary".

The accent presets from 1.x stay. A custom accent is checked when picked: if white text on it drops below 4.5:1, the button text switches to near-black. The focus ring always uses the role's accessible colour, never the raw custom colour.

**Meaning never rests on colour alone:** modified values also get the margin bar and the changes-panel entry; ON/OFF switches show the words; errors carry a message.

## Typography

Bundled fonts, so rendering doesn't depend on what's installed:

- **Inter** (Regular 400, SemiBold 600) for the interface, with tabular figures turned on wherever numbers are compared.
- **JetBrains Mono** (Regular) for raw values, paths, JSON keys and the raw tree. Its 0/O and 1/l/I are distinct.

| Role | Size / weight | Where |
|---|---|---|
| title | 18 / 600 | save name in the editor header, dialog titles |
| section | 14 / 600 | pane headings, character names |
| body | 14 / 400 | rows, fields, values |
| label | 12.5 / 600 secondary | field labels, column headers |
| meta | 12.5 / 400 secondary | sizes, dates, paths |
| mono | 13 / 400 | raw tree, JSON values, paths |

The base is 14 pt and follows the user's egui zoom (Ctrl + / Ctrl − / Ctrl 0, stored in preferences). Layouts are checked at 100% and 150% zoom.

## Layout

- **Top bar (panel):** app mark, breadcrumb `Engine › Game folder › Save`, then on the right: Undo, Redo, Reload, Compare, Backups, a "N changes" button (shown when the changes pane is collapsed), and Save (accent, disabled when nothing is pending). The spectral line sits under it.
- **Left pane (panel, 240 px, resizable 200–360):** game card (engine logo 24 px, game folder, Change folder, Debug mode switch with its in-game hotkeys under it), then the save list (name, size, modified time) with keyboard selection.
- **Centre (canvas):** section tabs (Party, Inventory, Variables, Switches, Raw; only those the engine fills) with a search field that stays put when switching tabs. Lists are virtualized tables. Numeric columns are right-aligned with tabular figures. Editable cells look like fields on hover or focus.
- **Right pane, changes (panel, 300 px, resizable):** "Unsaved changes (N)", rows of `label: old → new`, each with its own undo icon button (named "Undo change to …"). Under them: Save and Discard all. Empty state: "No unsaved changes. Edits you make appear here before you save." Below 1100 px window width it collapses into the top-bar button and opens as an overlay.
- **Start screen:** "Open a game folder…" (primary, auto-detect) and *Recent games* (engine logo, game name, folder, last opened) lead. The engine grid comes under "Or choose the engine yourself": cards with logo, name, save formats and a debug-mode note. Reorder mode offers drag and keyboard Move up/down.
- **Status:** a status line at the bottom of the window for the persistent state (engine, save, N unsaved, last saved time). Short confirmations go there; only errors that need action get a toast, which stays until dismissed if it carries an action.
- **Minimum window 900×600.** At 900 px the left pane narrows to 200 and the changes pane collapses.

## Interaction

- Shortcuts (rebindable): Ctrl+S save, Ctrl+Z / Ctrl+Shift+Z / Ctrl+Y undo/redo, Ctrl+R reload, Ctrl+F focus search, Ctrl+B batch mode, Ctrl+O open game folder. Shown in tooltips and in the Settings list. Text fields keep their own editing shortcuts.
- Every dialog: focus goes to the first useful control, Esc closes, and focus returns to the control that opened it.
- Confirmation only for consequences: restoring a backup, deleting SQLite rows, discarding all changes, reverting a debug patch. Ordinary edits are undoable and don't ask.
- Destructive buttons say what they do ("Delete 3 rows", "Restore this backup"), never just "OK".
- Loading is real only for file work done off the UI thread (parsing a large save, deep scan, saving): an inline spinner with text in the affected pane. The rest of the window stays usable.

## Icons

egui-phosphor (regular weight). Icons sit next to text labels in the top bar; icon-only buttons get a tooltip and an accessible name. The engine logos are the existing SVGs, rasterized at build time to 24/48 px.

## Copy

Plain and specific: "Saved. Backup kept in save_backups." / "Couldn't read this save: <reason>." / "No saves found in this folder. Saves for RPG Maker MV are usually in www/save." No exclamation marks and no reassurance slogans.
