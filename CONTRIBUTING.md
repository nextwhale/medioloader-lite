# Contributing

Thanks for helping MedioLoader Lite. This project is Apache-2.0, has no backend and no telemetry, and its scope is
deliberately narrow: seven video sites, one video at a time, no transcoding. Changes that widen that scope (a new
site, batch downloads, a hosted service) belong to the commercial edition and need the maintainer's agreement first.

## Development setup

You need:

- Rust 1.97 or newer (the crate uses edition 2024);
- nsh 0.9.x, matching the `nsh` range in `nsh.json`. Install it with
  `curl -fsSL https://nsh.dev/install.sh | sh` on macOS/Linux, or `irm https://nsh.dev/install.ps1 | iex` in
  PowerShell on Windows;
- the platform's development libraries: Xcode command line tools on macOS; Visual Studio Build Tools with the
  "Desktop development with C++" workload on Windows; `libgtk-4-dev`, `libwebkitgtk-6.0-dev`, `pkg-config` and
  `clang` on Ubuntu 24.04.

Fetch the three bundled programs for your machine, then run the app:

```sh
bash scripts/fetch-components.sh --os macos --arch arm64   # macos|windows|linux, arm64|x86_64
nsh run
```

`scripts/fetch-components.sh` writes `build/bin/` (ignored by Git), `build/vendor/`,
`THIRD_PARTY_LICENSES.md` and `src/components_gen.rs`. Do not edit the two generated files by hand; rerun the
script instead. The macOS release builds both architectures, with a separate fetch for each.

Tests and checks:

```sh
cargo test
nsh test
cargo clippy --all-targets
rustfmt --edition 2024 --check
```

`nsh test` runs the headless app tests; Rust tests alone are enough for pure logic. A change to the UI should also
be looked at with `nsh run` on a real window.

## Code rules

- **No site list from the Pro edition.** The seven allowed sites live in `src/sites.rs`; the promotion deny list is
  `assets/promo-deny.txt`. Never add a Pro site list or Pro-only capabilities to this repository.
- **No telemetry, no backend, no third-party requests.** The app talks only to the sites the user visits, GitHub for
  updates and the Pro site when a link is clicked. Promotion links carry UTM parameters.
- **All user-visible text goes through `t!`**, including errors produced on background threads. Add the key to both
  `locales/en.yml` and `locales/zh-CN.yml`; English is the default and the fallback.
- **Never name the bundled tools in the UI.** Say "媒体解析库 / 脚本引擎 / 合并工具" (and their English equivalents in
  `en.yml`), never the upstream executable names.
- **Colors and spacing:** theme tokens or `AdaptiveColor`, spacing in multiples of 4, no bundled fonts and no
  decorative shadows or gradients.
- **No transcoding.** There is no remux or MP4-compatibility path in this edition; the UI must say so honestly and
  point to the Pro edition.

## Pull requests

Keep a pull request to one concern, and say what you observed, not only what compiles. Before opening it:

1. `cargo test` passes;
2. `cargo clippy --all-targets` has no new warnings in the files you changed;
3. `rustfmt --edition 2024 --check` is clean for new files;
4. user-visible changes are checked in `nsh run`, in both light and dark appearance, and in `en` and `zh-CN`.

Do not commit `build/bin/`, `build/vendor/`, `target/`, `.nsh/` or any private key.

## Release signing keys

The application verifies `latest.json` with the Ed25519 public key in `nsh.json` under `updater.publicKey`. The
matching secret key signs the manifest; without it, the app refuses every update.

### The current key

- Public key: `RzjesGOnZkWU8chXnkA3BJbCsZzDqB46CT2LwcwVqQs=`
- Fingerprint: `bd85a5774badaee4`
- The public key is committed both in `keys/update.pub` and in `nsh.json`'s `updater.publicKey`; the two must match.

### Generate a key pair

```sh
nsh keygen keys/update
```

This writes `keys/update.secret` (private) and `keys/update.pub` (public). `keys/*.secret` is in `.gitignore`;
never remove that rule. Copy the **public** file's contents into `nsh.json`'s `updater.publicKey` and commit only
that. The private file is used by `nsh update-manifest --key <path>`; `nsh update-manifest` also checks that the
secret matches `nsh.json`'s public key and fails when it does not.

### Store the private key

- Keep the only copy in a password manager or offline medium, and one copy in the GitHub Actions secret
  **`UPDATE_SIGNING_KEY`** (repository Settings → Secrets and variables → Actions).
- The release workflow passes the secret to `nsh update-manifest` through a file in `$RUNNER_TEMP` (outside the
  checkout), created with mode 600 and deleted in the same step. It is never written into the repository, an
  artifact or a release.
- Never paste the secret into an issue, a pull request, a log or a chat. If it leaks, treat the key as compromised
  and rotate it using the procedure below.

To release locally, export the secret into a temporary file with the same precautions; never create
`keys/update.secret` in a checkout you intend to commit from.

### Rotating the key

The public key is compiled into each installed app, so rotation is a two-release procedure:

1. Generate a new pair offline (`nsh keygen keys/update-next`). Keep the old private key until step 4.
2. Put the **new** public key into `nsh.json`'s `updater.publicKey`, and cut a release whose `latest.json` is signed
   with the **old** private key. That release ships the new public key to users.
3. Users must install that release once. After it, manifests signed with the new key verify; before it, only the old
   key does. There is no way around this one manual step for users who skip the transition release.
4. After the adoption window, put the new private key into `UPDATE_SIGNING_KEY` and retire the old one. Releases
   signed by the old key are no longer accepted by updated apps.

Rotate only together with a release, and record the date and the new fingerprint in this file.

## Release process

Releases are cut by pushing a tag `v<version>` (for example `v0.1.0`). The release workflow:

1. builds on `macos-13` (x86_64), `macos-14` (arm64), `windows-latest` and `ubuntu-latest`;
2. fetches the components, packages the app, copies the components into the bundle and re-signs the macOS app;
3. creates `MedioLoaderLite-<version>-<os>-<arch>.{dmg,tar.gz,zip}`, the signed `latest.json` and
   `latest.json.sig`;
4. runs `scripts/check-artifacts.sh` over the staging directory and only then uploads the assets to the GitHub
   Release.

The version in `nsh.json` must be semver and must be bumped before tagging; `build` must increase with every
release. Before the first public release, the same workflow is run once on a throwaway tag to prove the update
path end to end.
