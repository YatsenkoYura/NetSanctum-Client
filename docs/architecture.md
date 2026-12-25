# Netsanctum Client Architecture

## Product boundary

Netsanctum Client connects to an existing NetSanctum node. It does not run PostgreSQL, Redis, Celery, Docker, or module Python code locally.

The application has two trust domains:

1. The local shell owns connection setup, the offline library, downloads, and settings.
2. Node-provided HTML runs in a separate sandbox with no filesystem access and no Tauri command capability.

After authentication, a dedicated child WebView replaces the visible local shell in the same native window. Its temporary server session is installed directly as an HttpOnly cookie by Rust. The node page never receives Tauri capabilities; the `main` capability is scoped only to the local `main` WebView label. A guarded document-start script exposes the desktop presence flag and narrow navigation actions, but no credential or generic native IPC.

The Rust core owns credentials, temporary sessions, downloads, NSP parsing, SQLite, and the loopback offline gateway. Secrets are never injected into JavaScript, local storage, page URLs, or logs.

## Credential vault

The master token is stored in an application-owned, cross-platform encrypted envelope:

- Argon2id v1.3 derives a 256-bit key from the user's vault password and a random 128-bit salt.
- Production KDF parameters are 64 MiB memory, three iterations, and one lane.
- XChaCha20-Poly1305 encrypts and authenticates the master token with a random 192-bit nonce.
- Ciphertext is bound to the Netsanctum Client vault format through fixed associated data; modified KDF parameters produce authentication failure.
- KDF parameters read from disk are bounded before allocation to prevent modified-file resource exhaustion.
- The vault file is written through fsync and atomic rename; Unix permissions are `0600` in a `0700` directory.
- Passwords, derived keys, plaintext, and the in-memory master token use zeroizing containers.

No encryption key or password is persisted, so the user unlocks the vault once after each process start. This intentionally avoids platform keyring dependencies and fake machine-ID encryption.

## Sealed offline packages

Sealed packages (`nsp.sealed == true`) are saved as one NSP2 container
(`FLAG_SEALED`, optionally `FLAG_PADDED`) and rest as ciphertext in
`packages/sealed/<container_id>.nsp` (`0600`). The Rust core (`src-tauri/src/nsp2/`)
derives the KEK with Argon2id from the NFC form of the passphrase (the raw
UTF-8 spelling is tried second, only for containers written before that rule),
unwraps the DEK, and reads the index and 64 KiB AEAD chunks on demand. The
loopback gateway decrypts per request under the session's DEK: the start page
comes from the index `root_url` (nested `package.root_url` first, then the flat
one), data is served as `no-store`, and media gets real 206 Range support. It
never writes plaintext back to disk. DEKs live only in the gateway session:
a 15-minute sealed-idle timeout drops them, leaving the viewer hides them
(`show_home`, tray-hide, and the offline viewer's LOCK button all lock), and
after a lock sealed URLs answer 403, never a ciphertext fallback. Byte-level
rules are in `docs/nsp-v2-spec.md`.

The passphrase is asked for by the native side, in its own window
(`passphrase_prompt.rs`, the `view=passphrase` root of the same frontend
bundle). It opens over whatever is on screen: the shell webview is hidden while
a node or an offline package is shown, so a prompt raised there would only
appear after the user went home. The answer goes from that window straight to
the Rust task that asked (download, open, export), which wraps it in `Zeroizing`
and never persists, logs, or caches it; the shell's JavaScript never sees it. A
wrong phrase asks again in the same window with the reason, and only the dialog
window (or, on mobile where there is no second window, the shell hosting the
same dialog as an overlay) may answer. Residual: inside the dialog window the
typed text still lives in JS strings until it is submitted. The mobile overlay
path is implemented but not exercised in tests.

## Authentication

The current NetSanctum compatibility path posts the master token to `POST /auth/ui/login`, captures the resulting HttpOnly-style temporary session identifier inside Rust, and verifies it through `GET /auth/me`. The cookie is not installed into the local shell or exposed to JavaScript. The Rust gateway will attach it to upstream requests.

The preferred versioned contract is:

`POST /auth/desktop/session`

Request:

```json
{
  "master_token": "secret",
  "client": {
    "name": "Netsanctum Client",
    "version": "0.1.0",
    "protocol_version": 1
  }
}
```

Response:

```json
{
  "access_token": "short-lived bearer token",
  "token_type": "bearer",
  "expires_in": 900,
  "node_name": "Home Sanctum"
}
```

Requirements:

- The access token is scoped to desktop API and package downloads.
- Maximum lifetime is 24 hours; 15 minutes is recommended.
- The master token is never returned.
- Invalid master tokens return `401` or `403`.
- Rate limiting applies independently from browser login.
- Future WebView launch uses a single-use, short-lived code exchanged for an HttpOnly cookie. Bearer tokens must not be exposed to node JavaScript.

If the versioned endpoint is absent, Desktop falls back to the existing cookie exchange. This fallback session is refreshed after at most 24 hours even though the server cookie currently lives longer.

## Package manifest v1

The canonical producer and synchronization contract is defined in
`NetSanctum/OFFLINE_PACKAGE_MANIFEST_STANDARD.md`. This section summarizes the client-facing wire
format; implementations must follow the full snapshot, atomic replacement, shared-object, failure,
and concurrency semantics in that standard.

Every offline-capable module provides explicit metadata. Desktop code must never infer a module from URL segments.

```json
{
  "schema_version": 1,
  "package_id": "video_123",
  "package_title": "Example video",
  "module": {
    "id": "video_archiver",
    "title": "Видеоархив",
    "root_url": "/video-archiver/dashboard"
  },
  "root_url": "/video-archiver/dashboard?package_id=video_123",
  "resources": [
    {
      "url": "/api/packages/video_123/nsp",
      "type": "container",
      "size": 12345,
      "sha256": "hex digest"
    },
    {
      "url": "/api/video-archiver/videos/123/stream",
      "type": "binary",
      "size": 987654321,
      "sha256": "hex digest"
    }
  ]
}
```

Resource URLs must be same-origin relative URLs. Downloads reject redirects to another origin. When manifests provide expected sizes and hashes, the client verifies them in addition to always calculating a local SHA-256 content address. Hard resource and package limits protect the device when legacy manifests omit those fields.

Refresh and delete requests receive process-local monotonic operation numbers. After a manifest is
validated, its number is registered against `(node_origin, package_id)` so an older refresh cannot
publish over a newer refresh or a later delete. Exact duplicate manifest URLs remain coalesced.

## Storage

- SQLite stores metadata and resource references.
- `.nsp` containers remain packed and are read by indexed offsets.
- Large binaries use content-addressed files under `objects/<hash-prefix>/<sha256>`.
- Writes use temporary files, hash verification, fsync, and atomic rename.
- The local HTTP gateway binds to a random loopback port and requires an unguessable per-process capability token.
- Range requests stream bounded file regions without loading media into memory.

## Local network exchange

`src-tauri/src/modules/lan/`, a client module (`docs/client-modules.md`), moves `.nsp` containers between two clients without a node.

- Nothing listens until the exchange window is open; closing it stops the TCP
  listener, the discovery socket and any session.
- Discovery is a UDP broadcast on port 47873, sent to 255.255.255.255 and to the
  broadcast address of every local network, carrying a random id, the device
  name and the TCP port. Whoever hears it answers by unicast. Only private,
  link-local and loopback addresses are accepted, for discovery and for
  connections; an address can also be typed in by hand.
- The link is `Noise_XX_25519_ChaChaPoly_BLAKE2s` with fresh keys each time. Both
  screens show six digits derived from the handshake transcript and two random
  values exchanged commit-then-reveal, so a device in the middle gets one blind
  guess in a million. Nothing about a peer is remembered.
- One session and one transfer at a time. A sender offers a single package; the
  receiver accepts or declines it. Sealed packages are sent as they are, still
  sealed, and offered without their title.
- A received file is hashed, validated as a container and imported through the
  same path as a manual import. It never replaces a different package with the
  same identity.

An unsealed package from another device runs in the offline gateway like any
imported file: accept packages only from devices you trust.

## Current limitations

- Releases are not yet code-signed or notarized.
- The application is not yet single-instance; package-operation sequencing and object-store locking
  are process-local, so multiple processes must not share one application data directory.
- Package updates stage a complete resource set and replace SQLite references in one transaction; filesystem and SQLite commits cannot be made as one cross-system transaction.
- The Linux Tauri stack currently carries upstream gtk-rs maintenance and soundness advisories tracked in `README.md` and CI output.
