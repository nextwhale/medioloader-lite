// SPDX-License-Identifier: GPL-3.0-only
//! Runs the Rust application directly on the machine's native backend.
//!
//! Every entry mounts the same root with the app's translation table
//! attached: nsh's generated one compiles `.nsh/rust/translations.json` in
//! with `include_str!`, and this one — used by `cargo run`, which nsh does not
//! rebuild — reads that same file at startup through
//! [`translations`](nsh_app_medioloader_lite::translations) and prints what is
//! wrong when it is missing or older than `locales/`, because `t!` then falls
//! back to showing raw keys. `build.rs` regenerates the file on every build,
//! so a checkout cannot be left with a table from before the last copy change.

#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::path::PathBuf;

#[cfg(target_os = "linux")]
use nsh_platform_linux as platform;
#[cfg(target_os = "macos")]
use nsh_platform_macos as platform;
#[cfg(target_os = "windows")]
use nsh_platform_windows as platform;

#[cfg(any(target_os = "linux", target_os = "macos", target_os = "windows"))]
fn main() -> impl std::process::Termination {
    env_logger::init();
    let mut root = platform::Root::of::<nsh_app_medioloader_lite::App>()
        .app_id(nsh_app_medioloader_lite::cfg::APP_ID);
    let start = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    match nsh_app_medioloader_lite::translations::load(&start) {
        Some(table) => {
            if let Some(warning) = table.warning {
                eprintln!("medioloader: {warning}");
            }
            root = root.translations_json(&table.json);
        }
        None => eprintln!(
            "medioloader: no generated translation table yet: run `nsh run` or `nsh test` once, \
             or the UI shows translation keys."
        ),
    }
    // The app keeps its files in its own directory, not in the one the
    // engine's default gives it: the apps-data folder under the bundle id,
    // which is the professional edition's name with `.lite` under it. A
    // first run after the rename moves the old directory across, so the
    // settings, the task list and the downloaded components come along.
    let data_dir = nsh_app_medioloader_lite::datadir::data_dir();
    if let (Some(new_dir), Some(legacy_dir)) = (
        data_dir.as_deref(),
        nsh_app_medioloader_lite::datadir::legacy_data_dir(),
    ) {
        match nsh_app_medioloader_lite::datadir::migrate_legacy_data_dir(new_dir, &legacy_dir) {
            Ok(true) => log::info!(
                "moved the data dir from {} to {}",
                legacy_dir.display(),
                new_dir.display()
            ),
            Ok(false) => {}
            Err(error) => log::warn!("could not move the data dir: {error}"),
        }
    }

    platform::run_app(
        platform::AppSource::Rust(root),
        platform::AppOptions {
            title: nsh_app_medioloader_lite::cfg::APP_NAME.to_owned(),
            size: (1280, 800),
            app_id: nsh_app_medioloader_lite::cfg::APP_ID.to_owned(),
            data_dir,
            ..Default::default()
        },
    )
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
compile_error!(
    "Run this binary on macOS, Windows or Linux; use the TSX entry with nsh run for iOS and Android."
);
