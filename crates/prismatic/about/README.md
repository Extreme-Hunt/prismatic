# Third-party licence list

`../assets/licenses/rust-crates.txt` lists the licences of the Rust crates
compiled into Prismatic, shown in Settings › About. It is generated; after
changing dependencies, regenerate it from the repository root. It names no versions, so an update that brings in
no new crate leaves it right:

```sh
cargo about generate -c crates/prismatic/about/about.toml \
  --manifest-path crates/prismatic/Cargo.toml \
  -o crates/prismatic/assets/licenses/rust-crates.txt \
  crates/prismatic/about/licenses.hbs
```

Needs `cargo install cargo-about --locked` (0.9 or later).
