// SPDX-License-Identifier: GPL-3.0-only
//! The three binaries the app bundles and where they live once unpacked
//! (spec §9.1).
//!
//! They are never linked into the app: `scripts/fetch-components.sh` puts
//! one copy per target in the package's `bin/`, the first launch copies the
//! matching one into `data_dir()/bin/`, and every later run executes that
//! copy as a child process (spec §3.3, §9.1).

/// Version checks and manual downloads for the three binaries (spec §9.2).
pub mod update;

use std::fs;
use std::path::{Path, PathBuf};

/// One binary the app ships: the media resolver, the script engine, or the
/// muxing tool. The UI never names the upstream tool (spec §7.2), so the
/// settings page asks [`Comp::ui_key`] for the label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Comp {
    Ytdlp,
    Qjs,
    Ffmpeg,
}

impl Comp {
    /// Every component, in the order the generated table and the settings
    /// page use.
    pub const fn all() -> [Comp; 3] {
        [Comp::Ytdlp, Comp::Qjs, Comp::Ffmpeg]
    }

    /// The i18n key of this component's display name (spec §7.2, §9.2).
    ///
    /// Named for what it does — resolver, engine, muxer — not for what
    /// upstream ships: the catalogues must not carry a tool's name anywhere in
    /// the file, key included, which is what
    /// `ui::panel::tests::no_copy_key_or_its_wording_names_a_bundled_tool`
    /// holds the page to.
    pub const fn ui_key(self) -> &'static str {
        match self {
            Comp::Ytdlp => "components.resolver",
            Comp::Qjs => "components.engine",
            Comp::Ffmpeg => "components.muxer",
        }
    }

    /// The stem every bundled file for this component starts with
    /// (spec §9.1).
    pub const fn prefix(self) -> &'static str {
        match self {
            Comp::Ytdlp => "yt-dlp",
            Comp::Qjs => "qjs",
            Comp::Ffmpeg => "ffmpeg",
        }
    }

    /// The name of the installed copy in `data_dir()/bin/`; yt-dlp finds
    /// the engine by exactly this name (spec §3.5, §9.1).
    pub const fn bin_name(self) -> &'static str {
        match (self, cfg!(windows)) {
            (Comp::Ytdlp, true) => "yt-dlp.exe",
            (Comp::Qjs, true) => "qjs.exe",
            (Comp::Ffmpeg, true) => "ffmpeg.exe",
            (Comp::Ytdlp, false) => "yt-dlp",
            (Comp::Qjs, false) => "qjs",
            (Comp::Ffmpeg, false) => "ffmpeg",
        }
    }
}

/// One generated entry: the component, the upstream tag it came from, and
/// the SHA-256 of the exact asset (spec §9.1).
pub type CompVer = (Comp, &'static str, &'static str);

// The table `scripts/fetch-components.sh` writes at fetch time (spec §9.1,
// §13.2.2). Included rather than made a module so its entries can name
// `Comp` and `CompVer` in this module's scope without another import.
include!("components_gen.rs");

/// Where every component binary was installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BinPaths {
    pub dir: PathBuf,
    pub ytdlp: PathBuf,
    pub qjs: PathBuf,
    pub ffmpeg: PathBuf,
}

impl BinPaths {
    fn in_dir(dir: PathBuf) -> Self {
        Self {
            ytdlp: dir.join(Comp::Ytdlp.bin_name()),
            qjs: dir.join(Comp::Qjs.bin_name()),
            ffmpeg: dir.join(Comp::Ffmpeg.bin_name()),
            dir,
        }
    }
}

/// What went wrong while installing the bundled binaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompError {
    /// The package has no binary for this component on this OS/architecture.
    Missing(Comp),
    /// A downloaded asset's SHA-256 did not match the release's checksum.
    BadSha(Comp),
    /// The copy exists but could not be made executable.
    NotExecutable(Comp),
}

/// Where a package keeps its bundled binaries: `Contents/Resources/bin` in
/// a macOS `.app`, `bin` beside the executable elsewhere (spec §9.1,
/// §13.2.4).
pub fn bundled_dir(exe_dir: &Path) -> PathBuf {
    if cfg!(target_os = "macos") {
        exe_dir.join("../Resources/bin")
    } else {
        exe_dir.join("bin")
    }
}

/// Copies the binaries chosen for this machine from the package into
/// `data_dir()/bin/`, skipping any already installed at the same version
/// (spec §9.1). A component missing for this target does not stop the
/// others from being installed.
pub fn ensure_installed(bundle: &Path, data: &Path) -> Result<BinPaths, CompError> {
    let dir = data.join("bin");
    let mut first_error = None;

    for comp in Comp::all() {
        if let Err(err) = install_one(comp, bundle, &dir)
            && first_error.is_none()
        {
            first_error = Some(err);
        }
    }

    match first_error {
        Some(err) => Err(err),
        None => Ok(BinPaths::in_dir(dir)),
    }
}

fn install_one(comp: Comp, bundle: &Path, dir: &Path) -> Result<(), CompError> {
    let target = dir.join(comp.bin_name());
    let version = bundled_version(comp, bundle);
    let marker = dir.join(format!("{}.version", comp.bin_name()));

    // An installed copy that is not older than the package's is left alone.
    // §9.2's download writes a newer `.version` marker beside the binary, so an
    // equality test here would re-copy the packaged build over a downloaded
    // update at the next launch (and over the panel's repair press): spec §9.1
    // lays the package once, after which `dataDir/bin` is the only version that
    // matters. `is_newer` compares each component's own tag shape, so a nightly
    // `2026.12.12.235104` installed against a packaged `2026.12.10.232943` stays.
    if target.is_file()
        && read_trimmed(&marker)
            .is_some_and(|installed| !update::is_newer(comp, &installed, &version))
    {
        return Ok(());
    }

    let source = asset_candidates(comp)
        .into_iter()
        .map(|name| bundle.join(name))
        .find(|path| path.is_file())
        .ok_or(CompError::Missing(comp))?;

    fs::create_dir_all(dir).map_err(|_| CompError::Missing(comp))?;
    fs::copy(&source, &target).map_err(|_| CompError::Missing(comp))?;
    make_executable(&target).map_err(|_| CompError::NotExecutable(comp))?;
    fs::write(&marker, version.as_bytes()).map_err(|_| CompError::Missing(comp))?;
    Ok(())
}

fn read_trimmed(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|text| text.trim().to_owned())
}

/// The version the package advertises for a component: the fetch script's
/// `.version` marker beside the binary, else the compiled `COMPONENTS`
/// entry.
fn bundled_version(comp: Comp, bundle: &Path) -> String {
    asset_candidates(comp)
        .into_iter()
        .filter_map(|name| read_trimmed(&bundle.join(format!("{name}.version"))))
        .find(|version| !version.is_empty())
        .or_else(|| {
            COMPONENTS
                .iter()
                .find(|(entry, _, _)| *entry == comp)
                .map(|(_, tag, _)| (*tag).to_owned())
        })
        .unwrap_or_default()
}

/// The in-package names, best first, for this machine: the architecture
/// specific asset and then an architecture neutral one (spec §9.1). The
/// bare `yt-dlp` zipimport build is never among them.
fn asset_candidates(comp: Comp) -> Vec<String> {
    asset_candidates_for(comp, std::env::consts::OS, std::env::consts::ARCH)
}

fn asset_candidates_for(comp: Comp, os: &str, arch: &str) -> Vec<String> {
    let ext = if os == "windows" { ".exe" } else { "" };
    // Both tables key off the OS name `std::env::consts::OS` reports, so the
    // architecture must be resolved before `package_os` rewrites `macos`
    // into `darwin` (Apple Silicon would else ask for `qjs-darwin-aarch64`).
    let arch = package_arch(comp, os, arch);
    let os = package_os(comp, os);
    vec![
        format!("{}-{}-{}{}", comp.prefix(), os, arch, ext),
        format!("{}-{}{}", comp.prefix(), os, ext),
    ]
}

/// The upstream release asset that becomes this component's installed copy
/// on `os`/`arch` (spec §9.1, §9.2), mirroring
/// `scripts/fetch-components.sh`'s mapping.
///
/// Deliberately not [`asset_candidates`]: those are the *package's* internal
/// names, and two upstreams spell things differently. yt-dlp ships one
/// universal2 `yt-dlp_macos` for both Mac architectures (the package keeps an
/// architecture-suffixed copy of it), and ffmpeg's Windows asset has no
/// `.exe` extension. `None` means the upstream publishes no build for this
/// machine, which the settings row reports as「此平台暂无发布版本」rather
/// than claiming an update with no file behind it.
pub fn release_asset(comp: Comp, os: &str, arch: &str) -> Option<String> {
    let name = match (comp, os, arch) {
        (Comp::Ytdlp, "macos", "aarch64" | "x86_64") => "yt-dlp_macos",
        (Comp::Ytdlp, "windows", "x86_64") => "yt-dlp.exe",
        (Comp::Ytdlp, "linux", "x86_64") => "yt-dlp_linux",
        (Comp::Ytdlp, "linux", "aarch64") => "yt-dlp_linux_aarch64",
        (Comp::Qjs, "macos", "aarch64") => "qjs-darwin-arm64",
        (Comp::Qjs, "macos", "x86_64") => "qjs-darwin-x86_64",
        (Comp::Qjs, "windows", "x86_64") => "qjs-windows-x86_64.exe",
        (Comp::Qjs, "linux", "x86_64") => "qjs-linux-x86_64",
        (Comp::Qjs, "linux", "aarch64") => "qjs-linux-aarch64",
        (Comp::Ffmpeg, "macos", "aarch64") => "ffmpeg-darwin-arm64",
        (Comp::Ffmpeg, "macos", "x86_64") => "ffmpeg-darwin-x64",
        (Comp::Ffmpeg, "windows", "x86_64") => "ffmpeg-win32-x64",
        (Comp::Ffmpeg, "linux", "x86_64") => "ffmpeg-linux-x64",
        (Comp::Ffmpeg, "linux", "aarch64") => "ffmpeg-linux-arm64",
        _ => return None,
    };
    Some(name.to_owned())
}

/// The OS token each upstream uses in its asset names; the fetch script
/// keeps those names inside the package (spec §9.1).
fn package_os(comp: Comp, os: &str) -> String {
    match (comp, os) {
        (_, "linux") => "linux".to_owned(),
        (Comp::Ytdlp, "macos") => "macos".to_owned(),
        (Comp::Qjs | Comp::Ffmpeg, "macos") => "darwin".to_owned(),
        (Comp::Ytdlp, "windows") => "win".to_owned(),
        (Comp::Qjs, "windows") => "windows".to_owned(),
        (Comp::Ffmpeg, "windows") => "win32".to_owned(),
        _ => os.to_owned(),
    }
}

fn package_arch(comp: Comp, os: &str, arch: &str) -> String {
    match (comp, os, arch) {
        (Comp::Ffmpeg, _, "aarch64") => "arm64".to_owned(),
        (Comp::Ffmpeg, _, "x86_64") => "x64".to_owned(),
        (_, "linux", "aarch64") => "aarch64".to_owned(),
        (_, "macos", "aarch64") => "arm64".to_owned(),
        _ => arch.to_owned(),
    }
}

/// The argv pair that points yt-dlp at the bundled engine (spec §3.5,
/// §7.2).
pub fn js_runtime_arg(paths: &BinPaths) -> Vec<String> {
    vec![
        "--js-runtimes".to_owned(),
        format!("quickjs:{}", paths.qjs.display()),
    ]
}

#[cfg(unix)]
fn make_executable(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;

    let mut permissions = fs::metadata(path)?.permissions();
    permissions.set_mode(0o755);
    fs::set_permissions(path, permissions)
}

#[cfg(not(unix))]
fn make_executable(_path: &Path) -> std::io::Result<()> {
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    /// A throwaway directory that removes itself; no `tempfile` dependency
    /// for three tests.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("system clock before 1970")
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "medioloader-components-{tag}-{}-{nanos}",
                std::process::id()
            ));
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// The name `scripts/fetch-components.sh` gives each upstream asset
    /// inside the package (spec §9.1). These are literals on purpose: the
    /// mapping under test must not grade its own homework, and the packaged
    /// name is not always the upstream asset name (yt-dlp's Windows asset is
    /// `yt-dlp.exe`, ffmpeg's Windows asset is `ffmpeg-win32-x64`).
    const SHIPPED_ASSETS: [(&str, &str, Comp, &str); 15] = [
        ("macos", "aarch64", Comp::Ytdlp, "yt-dlp-macos-arm64"),
        ("macos", "aarch64", Comp::Qjs, "qjs-darwin-arm64"),
        ("macos", "aarch64", Comp::Ffmpeg, "ffmpeg-darwin-arm64"),
        ("macos", "x86_64", Comp::Ytdlp, "yt-dlp-macos-x86_64"),
        ("macos", "x86_64", Comp::Qjs, "qjs-darwin-x86_64"),
        ("macos", "x86_64", Comp::Ffmpeg, "ffmpeg-darwin-x64"),
        ("windows", "x86_64", Comp::Ytdlp, "yt-dlp-win-x86_64.exe"),
        ("windows", "x86_64", Comp::Qjs, "qjs-windows-x86_64.exe"),
        ("windows", "x86_64", Comp::Ffmpeg, "ffmpeg-win32-x64.exe"),
        ("linux", "x86_64", Comp::Ytdlp, "yt-dlp-linux-x86_64"),
        ("linux", "x86_64", Comp::Qjs, "qjs-linux-x86_64"),
        ("linux", "x86_64", Comp::Ffmpeg, "ffmpeg-linux-x64"),
        ("linux", "aarch64", Comp::Ytdlp, "yt-dlp-linux-aarch64"),
        ("linux", "aarch64", Comp::Qjs, "qjs-linux-aarch64"),
        ("linux", "aarch64", Comp::Ffmpeg, "ffmpeg-linux-arm64"),
    ];

    /// The packaged name of a component on this test host.
    fn shipped_asset(comp: Comp) -> &'static str {
        SHIPPED_ASSETS
            .iter()
            .find(|(os, arch, entry, _)| {
                *entry == comp && *os == std::env::consts::OS && *arch == std::env::consts::ARCH
            })
            .map(|(_, _, _, name)| *name)
            .unwrap_or_else(|| {
                panic!(
                    "{} is not a shipped target on {}/{}",
                    comp.prefix(),
                    std::env::consts::OS,
                    std::env::consts::ARCH
                )
            })
    }

    /// A package `bin/` holding the files the fetch script would put there
    /// for this machine, each with its version marker.
    fn fake_bundle(comps: &[Comp], tag: &str) -> (TempDir, PathBuf) {
        let bundle = TempDir::new("bundle");
        for &comp in comps {
            let name = shipped_asset(comp);
            fs::write(bundle.path().join(name), format!("fake {name}")).expect("write asset");
            fs::write(
                bundle.path().join(format!("{name}.version")),
                format!("{tag}\n"),
            )
            .expect("write version marker");
        }
        let path = bundle.path().to_path_buf();
        (bundle, path)
    }

    #[test]
    fn maps_asset_names_for_every_shipped_target() {
        for (os, arch, comp, packaged) in SHIPPED_ASSETS {
            let candidates = asset_candidates_for(comp, os, arch);
            assert_eq!(
                candidates.first().map(String::as_str),
                Some(packaged),
                "{} on {os}/{arch} must look for the packaged asset name",
                comp.prefix()
            );
            for candidate in &candidates {
                assert_ne!(
                    candidate, "yt-dlp",
                    "the zipimport asset is never a candidate"
                );
            }
        }
    }

    /// The upstream asset each packaged copy comes from, as
    /// `scripts/fetch-components.sh` maps it and as the release page lists it
    /// (spec §9.2). These are literals too, for the same reason: the update
    /// flow downloads under these names, and two of the three differ from the
    /// packaged one — yt-dlp's macOS build is a single universal2 `yt-dlp_macos`
    /// behind two architecture-suffixed copies, and ffmpeg's Windows asset
    /// carries no `.exe`.
    const RELEASE_ASSETS: [(&str, &str, Comp, &str); 15] = [
        ("macos", "aarch64", Comp::Ytdlp, "yt-dlp_macos"),
        ("macos", "aarch64", Comp::Qjs, "qjs-darwin-arm64"),
        ("macos", "aarch64", Comp::Ffmpeg, "ffmpeg-darwin-arm64"),
        ("macos", "x86_64", Comp::Ytdlp, "yt-dlp_macos"),
        ("macos", "x86_64", Comp::Qjs, "qjs-darwin-x86_64"),
        ("macos", "x86_64", Comp::Ffmpeg, "ffmpeg-darwin-x64"),
        ("windows", "x86_64", Comp::Ytdlp, "yt-dlp.exe"),
        ("windows", "x86_64", Comp::Qjs, "qjs-windows-x86_64.exe"),
        ("windows", "x86_64", Comp::Ffmpeg, "ffmpeg-win32-x64"),
        ("linux", "x86_64", Comp::Ytdlp, "yt-dlp_linux"),
        ("linux", "x86_64", Comp::Qjs, "qjs-linux-x86_64"),
        ("linux", "x86_64", Comp::Ffmpeg, "ffmpeg-linux-x64"),
        ("linux", "aarch64", Comp::Ytdlp, "yt-dlp_linux_aarch64"),
        ("linux", "aarch64", Comp::Qjs, "qjs-linux-aarch64"),
        ("linux", "aarch64", Comp::Ffmpeg, "ffmpeg-linux-arm64"),
    ];

    #[test]
    fn release_assets_are_the_upstream_names() {
        for (os, arch, comp, upstream) in RELEASE_ASSETS {
            assert_eq!(
                release_asset(comp, os, arch).as_deref(),
                Some(upstream),
                "{} on {os}/{arch} must download the upstream asset",
                comp.prefix()
            );
        }
        // A target the app ships nothing for: no name, so no claim of an update.
        assert_eq!(release_asset(Comp::Ytdlp, "windows", "aarch64"), None);
        assert_eq!(release_asset(Comp::Ffmpeg, "linux", "armv7"), None);
        assert_eq!(release_asset(Comp::Qjs, "freebsd", "x86_64"), None);
    }

    #[test]
    fn picks_arch_specific_asset() {
        let (bundle, bundle_path) = fake_bundle(&Comp::all(), "test-tag");
        let data = TempDir::new("data");

        let paths = ensure_installed(&bundle_path, data.path()).expect("all three install");

        assert_eq!(paths.dir, data.path().join("bin"));
        for (comp, path) in [
            (Comp::Ytdlp, &paths.ytdlp),
            (Comp::Qjs, &paths.qjs),
            (Comp::Ffmpeg, &paths.ffmpeg),
        ] {
            assert!(path.is_file(), "{} was not copied", comp.bin_name());
            assert_eq!(
                path.file_name().and_then(|n| n.to_str()),
                Some(comp.bin_name())
            );

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = fs::metadata(path).expect("stat copy").permissions().mode();
                assert_ne!(mode & 0o111, 0, "{} is not executable", comp.bin_name());
            }
        }
        drop(bundle);
    }

    #[test]
    fn skips_recopy_when_version_marker_matches() {
        let (bundle, bundle_path) = fake_bundle(&Comp::all(), "test-tag");
        let data = TempDir::new("data");

        let paths = ensure_installed(&bundle_path, data.path()).expect("all three install");
        let marker = fs::read_to_string(data.path().join("bin/yt-dlp.version")).expect("marker");
        assert_eq!(marker.trim(), "test-tag");

        fs::write(&paths.ytdlp, b"locally changed").expect("mutate installed copy");
        let again = ensure_installed(&bundle_path, data.path()).expect("second install skips");

        assert_eq!(
            fs::read(&again.ytdlp).expect("read installed copy"),
            b"locally changed",
            "a matching version marker must skip the copy"
        );
        drop(bundle);
    }

    #[test]
    fn rejects_universal_needing_python_asset() {
        let (bundle, bundle_path) = fake_bundle(&[Comp::Qjs, Comp::Ffmpeg], "test-tag");
        // The bare `yt-dlp` asset is the zipimport build: without a Python
        // interpreter it cannot run, so it must never be a candidate
        // (spec §9.1).
        fs::write(bundle.path().join("yt-dlp"), "zipimport build").expect("write bare asset");

        let data = TempDir::new("data");
        let err = ensure_installed(&bundle_path, data.path()).expect_err("yt-dlp is missing");

        assert_eq!(err, CompError::Missing(Comp::Ytdlp));
        // The other components still install despite the missing one.
        assert!(data.path().join("bin/qjs").is_file());
        assert!(data.path().join("bin/ffmpeg").is_file());
        drop(bundle);
    }
}
