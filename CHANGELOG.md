# Changelog

All notable changes will be documented here. The project follows Semantic Versioning.

## [Unreleased]

## [4.0.0-beta.9] - 2026-12-27

### Fixed

- «Мои устройства»: devices that know each other connect again sooner after a restart.
  The last address is kept, and one that has just appeared is tried at once.
- «Мои устройства»: an offline device says whether it is looked for, being connected or
  refused, and has a «Искать сейчас» button.

## [4.0.0-beta.8] - 2026-12-27

### Added

- «Мои устройства»: find an Android device by its microphone and camera, from any other
  one. Each is allowed apart, on the device itself, and is off at first. A notification
  stays while they are ready and names who listens or looks. Works on one network, as the link does.
- «Мои устройства»: ring an Android device, or speak through it from another one. Loud
  even in silent mode and from the loudspeaker with headphones on, when allowed there;
  the notification says who calls and has a «Тихо» button.

## [4.0.0-beta.7] - 2026-12-27

### Added

- Modules with `web` can save files from sites, if `packages.add` is allowed too. All
  of them go into one NSP package of the library; files can be split off into other
  packages, moved between them and saved to the disk one by one.
- Sites in the web window are asked for pages in all languages of the system (Linux),
  and see a full browser rather than an embedded view (Android, macOS).

## [4.0.0-beta.6] - 2026-12-27

### Added

- Desktop: tabs. The node (in as many tabs as you like), an offline package and each
  installed module open in tabs of their own, in a strip at the top of the window
  that the client draws instead of each page's header. Ctrl+Tab, Ctrl+Shift+Tab,
  Ctrl+PageUp/PageDown, Ctrl+1…9 and Ctrl+W work in any page, a middle click
  closes a tab, Ctrl+T and + go home, where the open tabs are listed too. A module
  that may use the microphone, the camera or the location closes when it is left.

## [4.0.0-beta.5] - 2026-12-27

### Added

- «Мои устройства»: the tabs open on an Android device, with its permission. They can
  be shown, closed, and opened here as a live copy of the page: pressing, typing and
  scrolling happen in the tab itself. Video, canvas and other apps are not copied.

## [4.0.0-beta.4] - 2026-12-27

### Added

- «Мои устройства»: a lasting link between your own devices on one network. They
  meet once, by a code on both screens, and then find each other by themselves.
  Each can see the other's battery and free space and control what plays there
  (pause, tracks, position, volume), as far as the other one allows; everything is
  off at first. On Android it goes on with the screen off and reaches the players
  of other apps too; on Linux any player with MPRIS. Players on Windows and macOS
  cannot be controlled yet.

## [4.0.0-beta.3] - 2026-12-26

### Added

- Android: tabs. A section of the node, an offline package and an installed module
  each open in a tab that keeps its page while you are elsewhere. The square with
  the number in the bar above a page lists them as cards (tap to show, × or a
  swipe to close, a long press to close the others); a swipe along the bar goes
  to the next tab, and the home screen shows what is open. Up to 8 tabs, 3 of them
  loaded: the others sleep and load again when shown. A module held to its own
  address, or one that may use the microphone, the camera or the location, sleeps
  as soon as it is left.

### Fixed

- Android: the client no longer runs under the status bar and the navigation bar.

## [4.0.0-beta.2] - 2026-12-26

### Added

- Every permission of the standard now works: `internet` (requests to the sites in
  the manifest, public addresses only), `lan` (encrypted messages between copies of
  a module, after both people compare a code), `camera` and `location` (like the
  microphone, while on the screen), `notifications`, `clipboard.read` and
  `clipboard.write` (text, read only while on the screen) and `background` (a
  hidden copy that runs while the client does; on Android with a notification
  that can stop it).

## [4.0.0-beta.1] - 2026-12-26

### Added

- English. The client starts in the system's language and is switched between English
  and Russian by the button in the header. This covers the interface, messages, the
  tray, the bars above a page and, on Android, the menus and notifications.
- A Modules section where optional parts of the client are switched on and off.
  LAN exchange is the first module; while it is off it does not run, answer or
  appear in the menu. Modules are described in `docs/client-modules.md`.
- Modules can be installed from a file, updated and removed without updating the
  client. Such a module is a set of pages in the isolated view: it has no
  network access and no commands. Everything it asks for is off until switched
  on in the module's settings, and off again after an update.
- A standard of permissions for modules, in groups: the node, NSP packages, files,
  the network, the device, the system, the module's own data. Reading and changing
  are separate, each has a switch of its own, and the card shows why the module
  wants it, whether it is dangerous and when it was last used.
- A module's records can be synced through the node with the person's other devices.
  The client does it, also after time without a connection, once the person allows it.
  The node needs its `client_sync` module.
- **Drive is no longer part of the client.** It is a module to install from a
  file. Folders have to be chosen again; their files and the node's are untouched.

### Fixed

- LAN exchange: two Android devices find each other by themselves. Android drops
  incoming broadcasts unless the app asks for them, and the app now does while
  the exchange is on. A device that shares its own connection is found too.

## [3.5.0] - 2026-12-17

### Added

- The vault can be locked from the client without disconnecting the node
  (desktop).
- A Downloads section with the current download and this run's log.
- LAN exchange sends plain files and whole folders, not only packages. A batch
  of any size is one offer and one stream: the receiver sees how many files
  and how much, accepts once, and each file is checked by its SHA-256 before
  it is put in place. Files land in Downloads/NetSanctum (on the desktop, or
  in a folder of the receiver's choosing) and never replace an existing file.
  On Android the picked documents are read in place, without a copy. A device
  on an older version is still sent packages, and is not offered files.
- The node's theme can be switched from the client header (on Android, from
  the SET menu), and the header follows the theme's typeface, letter case and
  corners as well as its colours. The offline viewer, the Android toolbar and
  the Android connection screen wear the node's last theme too.

### Changed

- The client window is redesigned as a workbench. On the desktop a side rail
  holds the node, the package groups and the sections (Packages, Downloads,
  Drive, LAN exchange, Node); phones get the same sections as bottom tabs.
  Packages are a searchable, sortable table with a properties panel holding
  every action: open, rename and regroup, export, export with a password,
  send over the LAN, shortcut, delete. Several packages can be selected to
  regroup, export or delete them together. Ctrl+K opens a palette of sections,
  groups, packages and commands. Confirmations and questions are asked inside
  the window rather than in browser dialogs.
- LAN exchange is a section instead of a modal: it stays on while you work in
  other sections and flags an incoming package.

### Fixed

- Phones: the connection and library screens are as wide as the screen instead
  of scrolling sideways.
- The language button in the desktop header submits the node's own form, which
  is the request the node accepts.

## [3.4.0] - 2026-12-16

### Added

- The client window now wears the theme of the last node it connected to, and
  follows it when the theme is changed on the node.
- Saved packages can be renamed and sorted into groups. Groups can be renamed,
  and a package moves between groups from the library manager.

### Fixed

- Android: saving a package keeps going when the app is in the background or
  the screen is off. A cancelled save no longer leaves its notification behind.

## [3.3.1] - 2026-12-04

### Fixed

- Android: tapping the media or download notification returns to the open page
  instead of closing it and showing the node connection screen.

## [3.3.0] - 2026-12-04

### Added

- Exchange of saved offline packages between devices on the same local network:
  devices find each other while the exchange window is open, confirm the same
  six-digit code on both screens, and each package is sent only after the
  receiver accepts it.

## [3.2.0] - 2026-12-04

### Added

- Android: import `.nsp` packages through the system file picker, open `.nsp`
  files shared from other apps, export packages to `Downloads/NetSanctum`, and
  upload files from node pages.

### Removed

- The voice capture and openWakeWord (ONNX) wake-word engine, with the `ort`
  dependency. MIKU is frozen; the code is kept on branch `archive/miku-voice`.
  Node pages can still use the microphone for Vault voice notes.

### Changed

- macOS builds are back in CI and in releases (Apple Silicon and Intel
  `.dmg`): they were dropped only because the wake-word engine's onnxruntime
  had no Intel macOS binary.

## [2.1.0] - 2026-10-05

### Added

- Sealed offline packages (transfer v1): Vault collections download as
  ciphertext and open offline with decrypt-on-serve — the items snapshot as
  `no-store` JSON, media as a tag-verified chunk stream with real 206 Range
  support. Package keys unwrap from the manifest `sealing` descriptor with the
  collection passphrase and live only in the gateway session.
- Sealed idle lock: unwrapped package keys drop after 15 minutes without
  sealed requests, hiding the views or pressing LOCK in the offline viewer
  locks immediately, and locked sealed URLs answer 403 — never a ciphertext
  fallback. Sealed packages stay unavailable on Android (fail-closed).

## [2.0.6] - 2026-09-19

### Fixed

- Routed headset and system previous/next commands to the active NetSanctum module player.
- Refreshed Android media metadata immediately when tracks, videos, or episodes change.

## [2.0.5] - 2026-09-16

### Fixed

- Prevented Android WebView from suspending active module media when the screen is locked.
- Retried interrupted background video playback without overriding system media pause commands.

## [2.0.4] - 2026-09-16

### Added

- Added automatic Android picture-in-picture for playing module videos when leaving the app.

### Fixed

- Kept module video playback active with the same background service and wake lock used for audio.

## [2.0.3] - 2026-09-16

### Changed

- Restyled Android media artwork with a dark matte background and turquoise neo-brutalist accents.

### Fixed

- Added Android media controls for detached and autoplaying audio players.
- Prevented native audio focus handling from repeatedly pausing WebView video playback.

## [2.0.2] - 2026-09-16

### Added

- Android media controls with shared audio and video metadata, artwork, seeking, audio focus, and background playback.

### Changed

- Replaced module-specific Android player styling with generic responsive media handling.

### Fixed

- Prevented missing temporary or stale object files from breaking offline package saves and playback.

## [2.0.1] - 2026-09-15

### Added

- Smart Android module shortcuts with customizable names and icons.
- Online session validation, vault unlock, and per-package offline fallback for shortcuts.
- Background media playback support in the Android node WebView.

### Changed

- Renamed the product to Netsanctum Client and updated release artifact names.
- Added immersive Android video fullscreen with dynamic system-bar insets.

### Fixed

- Preserved access to credential vaults created under the previous product name.

## [2.0.0] - 2026-09-15

### Added

- Android native authentication, isolated node WebView, and offline package runtime.
- Android package progress, notifications, library management, and launcher shortcuts.
- Optional passwordless Android vault unlock backed by the system Keystore.

### Changed

- Added safe-area-aware Android navigation, settings, language controls, and native menus.
- Added signed Android ARM64 APK builds to tagged GitHub releases.

### Fixed

- Resolved offline NSP asset lookups containing cache query parameters.

## [1.0.0] - 2026-08-13

### Changed

- Licensed the public desktop client under MPL-2.0.

### Added

- Secure connection to an existing NetSanctum node.
- Password-protected local credential vault.
- Sandboxed node WebView with desktop bridge detection.
- Versioned NSP package downloads and SQLite-backed offline library.
- Authenticated loopback runtime with media Range support.
- Linux tray integration and custom flat desktop chrome.
