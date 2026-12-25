# Netsanctum Client

**The app for your [NetSanctum](https://github.com/YatsenkoYura/NetSanctum) server, on Linux, Windows, macOS and Android.**

It opens your server in its own window and saves what you choose to the device, so music, notes and
other content stay available without a connection.

![Saved packages with the details of one open](docs/screenshots/packages.webp)

> [!NOTE]
> The client needs a running NetSanctum server (a "node"); it does not contain one. All
> screenshots use invented data.

[What it can do](#what-it-can-do) · [Download](#download) · [First start](#first-start) · [Security](#security) · [Documentation](#documentation)

## What it can do

- **Open your server** with all its modules, in the theme you chose there.
- **Work offline.** Save an album or a workspace as a package and open it without a connection,
  including audio and video.
- **Keep packages in order.** Groups, search, sorting, and import and export as `.nsp` files. An
  exported copy can be protected with a password.
- **Send files between devices** on the same network, without the server or the internet.
- **Get anywhere from the keyboard** with <kbd>Ctrl</kbd>+<kbd>K</kbd>.
- **Stay out of the way** in the system tray (desktop).
- **English or Russian**, switched by the button at the top. *New in the 4.0 beta; 3.5.0 is only in
  Russian.*

### Exchange on the local network

Turn on **Network exchange** on both devices, compare the six digits, and send packages, files or whole
folders. The transfer is encrypted.

![Pairing two devices by comparing a code](docs/screenshots/lan-code.webp)

### On Android

The same sections, as tabs at the bottom.

<p>
  <img src="docs/screenshots/android-packages.webp" width="30%" alt="Saved packages on a phone">
  <img src="docs/screenshots/android-node.webp" width="30%" alt="Connected server on a phone">
  <img src="docs/screenshots/android-lan.webp" width="30%" alt="Pairing with a laptop on a phone">
</p>

### Modules

*New in the 4.0 beta.*

Extra features can be installed from a file without updating the client. A new module has no
permissions: you see what it asks for and why, and switch each one on yourself.

![Permissions of an installed module](docs/screenshots/modules.webp)

## Download

Get the newest stable version from [**Releases**](https://github.com/YatsenkoYura/NetSanctum-Client/releases/latest).
The 4.0 beta is in the [full list](https://github.com/YatsenkoYura/NetSanctum-Client/releases), marked as
a pre-release.

| System | File |
| --- | --- |
| Windows x86_64 | `.exe` (installer) or `.msi` |
| macOS, Apple Silicon | `darwin_aarch64` `.dmg` |
| macOS, Intel | `darwin_x64` `.dmg` |
| Linux x86_64 | `.AppImage`, `.deb` or `.rpm` |
| Android, ARM64 | `.apk` |

The desktop builds are not code-signed yet, so Windows may show a SmartScreen warning, and macOS may
ask you to allow the app in Privacy & Security. Download only from this repository.

<details>
<summary><b>Arch Linux: install and update with pacman</b></summary>

Add to `/etc/pacman.conf`:

```ini
[netsanctum]
SigLevel = Never
Server = https://github.com/YatsenkoYura/NetSanctum-Client/releases/download/arch-repo
```

Then install it together with a full system upgrade:

```bash
sudo pacman -Syu netsanctum-desktop
```

Later versions arrive with the usual `sudo pacman -Syu`. The repository is served over HTTPS and
pacman checks package hashes from its database, but the packages are not signed.

</details>

## First start

![Connection form](docs/screenshots/connect.webp)

1. Open **Node** and enter the address of your server and its master token.
2. Choose a password of at least 10 characters for the local vault that will hold the token. On
   Android you can let the system keystore protect it instead.
3. Press **Connect**, then **Open node**.
4. To keep something offline, press **Save to device** in a module that supports it. It will
   appear in **Packages**.

The desktop app asks for the vault password after every restart. It is not stored anywhere: if you
forget it, reset the vault and connect again with the token. Saved packages and data on the server
are not affected.

Use HTTPS. **Allow HTTP** sends the token unprotected and is only for a local network you trust.

## Security

- The master token is encrypted on the device (Argon2id and XChaCha20-Poly1305).
- Pages of the server and of offline packages run in isolation, without access to your files or to
  the app's commands.
- Packages are downloaded only from your own server and checked by SHA-256.
- Packages without a password are not encrypted on the device. Open packages from other people only
  if you trust them.

Details are in the [architecture document](docs/architecture.md). To report a problem, see the
[security policy](SECURITY.md).

## Documentation

| Document | Read it to |
| --- | --- |
| [Development](docs/development.md) | build the client, including for Android, and make releases |
| [Client modules](docs/client-modules.md) | write a module and learn the permissions |
| [Architecture](docs/architecture.md) | see how the token, packages and exchange work |
| [NSP v2 format](docs/nsp-v2-spec.md) | read or write `.nsp` files |
| [Contributing](CONTRIBUTING.md) | send a change |
| [Changelog](CHANGELOG.md) | see what is new |

To run it from source: `npm ci`, then `npm run tauri dev`. The required packages are listed in
[Development](docs/development.md).

## License

[Mozilla Public License 2.0](LICENSE)
