<p align="center">
  <img src="apps/desktop/src-tauri/icons/icon.png" alt="Prismatic" width="128" height="128">
</p>

<h1 align="center">Prismatic</h1>

<p align="center">
  A cross-platform game save editor.<br>
  Edit party stats, inventory, variables, switches, and raw save data through a unified interface.
</p>

<p align="center">
  <a href="https://github.com/Extreme-Hunt/prismatic/actions/workflows/ci.yml"><img src="https://github.com/Extreme-Hunt/prismatic/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/Extreme-Hunt/prismatic/actions/workflows/build.yml"><img src="https://github.com/Extreme-Hunt/prismatic/actions/workflows/build.yml/badge.svg" alt="Build"></a>
  <a href="https://github.com/Extreme-Hunt/prismatic/releases/latest"><img src="https://img.shields.io/github/v/release/Extreme-Hunt/prismatic?label=release" alt="Release"></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/Extreme-Hunt/prismatic" alt="License"></a>
</p>

---

## Supported Engines

| Engine | Extensions | Debug Patches |
|--------|-----------|:---:|
| RPG Maker MV/MZ | `.rpgsave`, `.rmmzsave` | Yes |
| RPG Maker VX Ace | `.rvdata2` | Yes |
| Ren'Py | `.save` | Yes |
| Wolf RPG Editor | `.sav` | Yes |
| Unity | `.json`, `.xml`, `.es3` | |
| Unreal Engine | `.sav` | |
| Pixel Game Maker MV | `.json` | |
| Flash / AIR | `.sol` | |
| SugarCube / Twine 2 | `.save` | |
| SQLite | `.db`, `.sqlite`, `.sqlite3` | |

## Features

- **Structured editing** — party, inventory, currency, variables, switches
- **Raw JSON editor** — edit any value in the save data directly
- **Save comparison** — diff two saves with patience diff algorithm
- **Debug patches** — inject in-game debug consoles for supported engines
- **File watching** — auto-detect save changes
- **Backup manager** — automatic backups before writes
- **Cross-platform** — Windows and Linux with platform-specific save directory hints

## Tech Stack

- **Frontend:** Svelte 5, SvelteKit, TypeScript, Vite
- **Backend:** Rust, Tauri v2
- **Build:** pnpm, Turborepo
- **Testing:** Vitest (frontend), `cargo test` (backend)

## Development

```bash
pnpm install

# Run the desktop app with hot-reload
cd apps/desktop
pnpm tauri dev

# Lint
pnpm lint

# Test
pnpm test
cd src-tauri && cargo test
```

## Building

```bash
cd apps/desktop

# Windows (MSI + NSIS installer)
pnpm tauri build --bundles msi
pnpm tauri build --bundles nsis

# Linux
pnpm tauri build --bundles deb
pnpm tauri build --bundles rpm
pnpm tauri build --bundles appimage
```

## Releasing

Releases are built, signed and published by [`.github/workflows/release.yml`](.github/workflows/release.yml) when a version tag is pushed. The same steps run locally as `cargo xtask bundle`, `cargo xtask sign`, `cargo xtask latest-json` and `cargo xtask verify` (see [`xtask/src/main.rs`](xtask/src/main.rs)).

One-time setup (repository owner): under **Settings → Secrets and variables → Actions**, add two repository secrets:

- `TAURI_SIGNING_PRIVATE_KEY`: the content of the updater private key file, the key with ID `7E925295FA6C13FA`. Its public key is in [`packaging/updater.pub`](packaging/updater.pub) and built into every release since 1.0.0.
- `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`: the key's password (an empty value if it has none).

The release fails if the key is missing, and checks every signature against `packaging/updater.pub` before publishing, so a wrong key can't reach users.

To release:

1. Set `version` in [`crates/prismatic/Cargo.toml`](crates/prismatic/Cargo.toml), for example `2.0.0`, and add a `## [2.0.0]` section to `CHANGELOG.md`; it becomes the release notes.
2. Tag and push: `git tag v2.0.0 && git push origin v2.0.0`. The tag must match the version.

The workflow builds the MSI, the NSIS setup and the standalone exe on Windows and the deb, rpm and AppImage on Linux, signs them, publishes the release as the latest one, and uploads `latest.json` last.

**Updating from 1.0.0:** 1.0.0 looks for updates only when you click **Check for updates**; it then installs 2.0.0 over itself. From 2.0.0 on, Prismatic checks at startup, following the update setting (Automatic, Notify or Off).

## Project Structure

```
prismatic/
├── apps/desktop/           # Tauri desktop application
│   ├── src/                # SvelteKit frontend
│   │   ├── lib/            # Shared modules, stores, components
│   │   └── routes/         # Page routes (home, editor)
│   └── src-tauri/          # Rust backend
│       └── src/engines/    # 10 engine plugins
├── crates/marshal-rs/      # Ruby Marshal serialization library
├── packages/
│   ├── eslint-config/      # Shared ESLint config
│   └── prettier-config/    # Shared Prettier config
└── .github/workflows/      # CI/CD pipelines
```

## License

[GPL-3.0](LICENSE)
