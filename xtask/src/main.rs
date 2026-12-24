//! Release tooling for Prismatic. Run as `cargo xtask <command>` (an alias
//! for `cargo run -p xtask --`).
//!
//! ```text
//! latest-json --version V --base-url URL --assets-dir D [--notes-file F] [--out F]
//!     The update manifest for the signed assets in D (default out: D/latest.json).
//! verify <file> <sig> [--public-key F]
//!     Check a signature against packaging/updater.pub (or F).
//! ```

mod latest_json;
mod verify;

use anyhow::{bail, Context, Result};
use std::path::PathBuf;

fn main() {
    if let Err(e) = run(std::env::args().skip(1).collect()) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(args: Vec<String>) -> Result<()> {
    let Some((command, rest)) = args.split_first() else {
        bail!("usage: cargo xtask <latest-json|verify> ... (see xtask/src/main.rs)");
    };
    let mut opts = Opts::parse(rest)?;
    match command.as_str() {
        "verify" => {
            let public_key = opts.take("--public-key").map(PathBuf::from);
            let [file, sig] = opts.positional.as_slice() else {
                bail!("usage: cargo xtask verify <file> <sig> [--public-key F]");
            };
            let (file, sig) = (PathBuf::from(file), PathBuf::from(sig));
            opts.positional.clear();
            opts.finish()?;
            verify::command(&file, &sig, public_key.as_deref())
        }
        "latest-json" => {
            let assets_dir = PathBuf::from(opts.require("--assets-dir")?);
            let args = latest_json::Args {
                version: opts.require("--version")?,
                base_url: opts.require("--base-url")?,
                notes_file: opts.take("--notes-file").map(PathBuf::from),
                out: opts
                    .take("--out")
                    .map(PathBuf::from)
                    .unwrap_or_else(|| assets_dir.join("latest.json")),
                assets_dir,
            };
            opts.finish()?;
            latest_json::command(&args)
        }
        other => bail!("unknown command `{other}`"),
    }
}

/// `--name value` / `--name=value` options and positional arguments.
struct Opts {
    named: Vec<(String, String)>,
    positional: Vec<String>,
}

impl Opts {
    fn parse(args: &[String]) -> Result<Self> {
        let mut named = Vec::new();
        let mut positional = Vec::new();
        let mut it = args.iter();
        while let Some(arg) = it.next() {
            if let Some(flag) = arg.strip_prefix("--").filter(|f| !f.is_empty()) {
                let (name, value) = match flag.split_once('=') {
                    Some((n, v)) => (n.to_string(), v.to_string()),
                    None => {
                        let value = it
                            .next()
                            .with_context(|| format!("--{flag} needs a value"))?;
                        (flag.to_string(), value.clone())
                    }
                };
                named.push((format!("--{name}"), value));
            } else {
                positional.push(arg.clone());
            }
        }
        Ok(Self { named, positional })
    }

    fn take(&mut self, name: &str) -> Option<String> {
        let (mut hits, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.named)
            .into_iter()
            .partition(|(n, _)| n == name);
        self.named = rest;
        hits.pop().map(|(_, v)| v)
    }

    fn require(&mut self, name: &str) -> Result<String> {
        self.take(name)
            .with_context(|| format!("{name} is required"))
    }

    fn finish(self) -> Result<()> {
        if let Some((name, _)) = self.named.first() {
            bail!("unknown option {name}");
        }
        if let Some(arg) = self.positional.first() {
            bail!("unexpected argument {arg}");
        }
        Ok(())
    }
}
