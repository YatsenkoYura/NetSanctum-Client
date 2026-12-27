# Development

Requirements:

- Node.js 24
- Rust 1.89 (installed automatically by `rust-toolchain.toml`)
- npm
- platform WebView/build dependencies

Ubuntu/Debian dependencies:

```bash
sudo apt-get install build-essential libayatana-appindicator3-dev \
  librsvg2-dev libssl-dev libwebkit2gtk-4.1-dev patchelf
```

Arch-based dependencies:

```bash
sudo pacman -S base-devel webkit2gtk-4.1 libayatana-appindicator librsvg
```

Run the application:

```bash
npm ci
npm run version:check
npm run tauri dev
```

Run checks:

```bash
npm run check
npm run build
npm audit --audit-level=high
cargo fmt --check --manifest-path src-tauri/Cargo.toml
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets --all-features -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml --all-features
```

## Translations

Texts are written in Russian in the code, and the Russian text is the key of its
English translation in `src/lib/en.json`. In the interface, wrap a text in
`$t("…")`, with values as `{name}`. Messages and errors of the Rust core, and
what the Android plugin returns with `reject`, stay plain Russian: the interface
translates them with `$tm`. What the native side shows by itself (the tray,
the bars above a page, Android menus and notifications) takes both languages in
place: `tr("…", "…")`.

`npm run check` fails when a text has no English, or a translation is not used.

## Android

The Android target shares the Rust vault,
connection validation, and library shell with desktop. Live node pages open in
a separate native WebView with no Tauri IPC bridge. Package manifests are
validated and downloaded by the Rust core into app-private Android storage.
Downloaded modules can be opened through the app-private offline runtime.

Install Android Studio with the Android SDK Platform, Platform-Tools, NDK,
Build-Tools, and Command-line Tools. Install `rustup`, then initialize the
generated Android project and build an arm64 release APK:

```bash
rustup target add aarch64-linux-android
npm run tauri -- android init
npm run tauri -- android build --apk --target aarch64
```

The local unsigned APK is written to
`src-tauri/gen/android/app/build/outputs/apk/universal/release/`. The generated
Android Studio project remains untracked and can be recreated with
`npm run tauri -- android init`; `npm run build` copies the tracked native
WebView plugin into it before each Android build.

Tagged GitHub releases publish a signed ARM64 APK. Configure these repository
secrets before pushing a release tag:

- `ANDROID_KEYSTORE_BASE64`: base64-encoded release keystore
- `ANDROID_KEYSTORE_PASSWORD`: keystore password
- `ANDROID_KEY_ALIAS`: signing key alias
- `ANDROID_KEY_PASSWORD`: signing key password

Keep the release keystore backed up securely. Android updates must be signed by
the same key as the installed application.

Optional repository hooks:

```bash
pre-commit install
```

## Releases

All version sources are kept in sync by `scripts/version.mjs`.

```bash
npm run version:set -- 2.0.1
npm run version:check
git commit -am "chore(release): prepare v2.0.1"
git tag -a v2.0.1 -m "Netsanctum Client v2.0.1"
git push origin main v2.0.1
```

A beta is `X.Y.Z-beta.N`. It is published as a pre-release: it does not become
"latest" and does not go to the pacman repository.

The tag must exactly match the version in `package.json`, `package-lock.json`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`, and `src-tauri/tauri.conf.json`. GitHub Actions builds the installers into a draft and publishes the release once Linux, Windows and Android have succeeded. The macOS files are added when they are ready, also after that; if GitHub had no macOS machine, re-run the failed jobs.

## Repository Layout

```text
src/                  Svelte desktop shell
src-tauri/src/        Rust application core
src-tauri/icons/      platform application icons
docs/architecture.md  security and package contracts
.github/workflows/    CI and tagged release automation
```
