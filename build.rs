// SPDX-License-Identifier: GPL-3.0-only
//! Writes the app's translation table from `locales/` before the crate builds.
//!
//! `t!` reads `.nsh/rust/translations.json`, and **no ordinary build of the
//! crate writes it**: `nsh check` and `nsh build` leave whatever is there
//! (deleting the file and running `nsh check` produced no new one), and only
//! `nsh test` / `nsh run` regenerate it as part of their own pipeline. A
//! checkout whose last table predated a new screen therefore rendered raw
//! keys — `zh-Hans-VN.shell.nav.back` on the owner's Mac, from a table built
//! when `locales/` had 10 keys — with every test in the suite green, because
//! nothing read the file. This script removes the failure mode: every path
//! that compiles the crate (`cargo run`, `cargo test`, `nsh run`,
//! `nsh package`) writes the table from `locales/` first.
//!
//! The reader is `rust-i18n-support`'s, the one `nsh` itself uses, so the
//! file the app reads is byte-for-byte the format nsh writes (flat dotted
//! keys, `_version` included). A malformed `locales/` file fails the build
//! here instead of rendering keys at runtime.

use std::path::{Path, PathBuf};

fn main() {
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let locales = manifest.join("locales");
    println!("cargo:rerun-if-changed=locales");
    if let Ok(entries) = std::fs::read_dir(&locales) {
        for entry in entries.flatten() {
            println!("cargo:rerun-if-changed={}", entry.path().display());
        }
    }

    let table =
        match rust_i18n_support::try_load_locales(&locales.to_string_lossy(), |_| false, true) {
            Ok(table) if !table.is_empty() => table,
            Ok(_) => {
                println!("cargo:warning=locales/ is empty: the UI would show translation keys");
                return;
            }
            Err(error) => panic!(
                "{} does not parse as rust-i18n's YAML: {error}",
                locales.display()
            ),
        };
    let json = serde_json::to_string(&table).expect("a translation table serializes");

    // The table is both this script's output and one of its inputs: declaring
    // it means deleting the file re-runs the script, and writing only what
    // changed (below) means that re-run does not trigger another one.
    write_table(&manifest.join(".nsh/rust/translations.json"), &json);
    println!("cargo:rerun-if-changed=.nsh/rust/translations.json");
}

/// Write the table only when its bytes differ.
///
/// The script declares its own output as an input, so an unconditional write
/// would make every build dirty the next one: skipping the equal write is what
/// keeps "the file was deleted" recoverable without a rebuild loop.
fn write_table(path: &Path, body: &str) {
    if std::fs::read_to_string(path).ok().as_deref() == Some(body) {
        return;
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create .nsh/rust");
    }
    std::fs::write(path, body).expect("write the translation table");
}
