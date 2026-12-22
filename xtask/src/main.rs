//! Release tooling for Prismatic. Run as `cargo xtask <command>` (an alias
//! for `cargo run -p xtask --`).
//!
//! ```text
//! bundle --target <msi|nsis|deb|rpm|appimage|all-for-host>[,...] [--binary-dir D] [--out-dir D]
//!     Installers for target/release/prismatic (build it first).
//! sign <file>...
//!     Write <file>.sig like `tauri signer sign`. Reads TAURI_SIGNING_PRIVATE_KEY
//!     and TAURI_SIGNING_PRIVATE_KEY_PASSWORD (empty for none) from the environment.
//! latest-json --version V --base-url URL --assets-dir D [--notes-file F] [--out F]
//!     The update manifest for the signed assets in D (default out: D/latest.json).
//! verify <file> <sig>
//!     Check a signature against packaging/updater.pub.
//! ```
//!
//! `XTASK_LOG=debug` also prints the output of the tools the bundler runs
//! (WiX, NSIS, linuxdeploy).

mod bundle;
mod latest_json;
mod sign;

use anyhow::{bail, Context, Result};
use std::path::PathBuf;

fn main() {
    let level = match std::env::var("XTASK_LOG").as_deref() {
        Ok("debug") => log::LevelFilter::Debug,
        _ => log::LevelFilter::Info,
    };
    log::set_logger(&LOGGER).ok();
    log::set_max_level(level);
    if let Err(e) = run(std::env::args().skip(1).collect()) {
        eprintln!("error: {e:#}");
        std::process::exit(1);
    }
}

fn run(args: Vec<String>) -> Result<()> {
    let Some((command, rest)) = args.split_first() else {
        bail!("usage: cargo xtask <bundle|sign|latest-json|verify> ... (see xtask/src/main.rs)");
    };
    let mut opts = Opts::parse(rest)?;
    match command.as_str() {
        "bundle" => {
            let args = bundle::Args {
                targets: opts.all("--target"),
                binary_dir: opts.take("--binary-dir").map(PathBuf::from),
                out_dir: opts.take("--out-dir").map(PathBuf::from),
            };
            opts.finish()?;
            bundle::command(&args)
        }
        "sign" => {
            let files: Vec<PathBuf> = opts.positional.drain(..).map(PathBuf::from).collect();
            opts.finish()?;
            sign::sign_command(&files)
        }
        "verify" => {
            let [file, sig] = opts.positional.as_slice() else {
                bail!("usage: cargo xtask verify <file> <sig>");
            };
            let (file, sig) = (PathBuf::from(file), PathBuf::from(sig));
            opts.positional.clear();
            opts.finish()?;
            sign::verify_command(&file, &sig)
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

    fn all(&mut self, name: &str) -> Vec<String> {
        let (hits, rest) = std::mem::take(&mut self.named)
            .into_iter()
            .partition(|(n, _)| n == name);
        self.named = rest;
        hits.into_iter().map(|(_, v)| v).collect()
    }

    fn take(&mut self, name: &str) -> Option<String> {
        self.all(name).pop()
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

/// Prints the bundler's progress (it logs through `log`).
struct Logger;
static LOGGER: Logger = Logger;

impl log::Log for Logger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::max_level()
    }
    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("[{}] {}", record.level(), record.args());
        }
    }
    fn flush(&self) {}
}
