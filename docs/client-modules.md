# Client modules

A client module is an optional feature that the rest of the client does not know
by name. It can be switched off in «Модули». There are two kinds:

| | Compiled in | Installed |
| --- | --- | --- |
| Made of | Rust and Svelte | pages: HTML, CSS, JavaScript |
| Arrives | with a version of the client | as a `.nsp` file, at any time |
| Runs in | the client's own window, trusted | the isolated view, like an offline package |
| Can use | everything | what `/_client/v1/` offers and the person allowed |
| Example | `lan`, the exchange on the local network | |

# Compiled in

## Layout

| Path | Holds |
| --- | --- |
| `src-tauri/src/modules/mod.rs` | the `ClientModule` trait, the list, the command router, the on/off setting |
| `src-tauri/src/modules/<id>/` | the module's Rust side |
| `src/modules/types.ts` | what a module gives the interface and what it gets |
| `src/modules/index.ts` | the list, in menu order |
| `src/modules/<id>/` | the module's section, its state and its command wrappers |

## Adding one

1. Pick an id of lowercase letters and digits. It is the same on both sides.
2. Rust: implement `ClientModule` in `src-tauri/src/modules/<id>/` and add it to
   `MODULES`. Name every command `<id>_*` and list it in the module's `handle`.
3. Interface: export a `ClientModule` from `src/modules/<id>/index.ts` and add it
   to `clientModules`.

`App.svelte` and `lib.rs` do not change. No command of the client itself may
start with a module's id and an underscore: the router would send it there.

## Rules

- **Off means off.** The router refuses every command of a module that is
  switched off, and `stop` ends what it was doing. A command that takes time to
  start something checks `modules::is_enabled` once more when it is done.
- **Nothing starts by itself.** `setup` only registers state. `prepare` runs at
  every start, even when the module is off, and only clears leftovers.
- **Data stays.** Switching a module off does not delete what it saved.
- **The section stays mounted** while the module is on, so its work goes on when
  another section is on screen.
- **Trust does not change.** Modules are part of the client and belong to the
  trusted shell. Pages of a node and of offline packages still get no commands.

Only modules that are off are stored, in `modules.json` in the data directory,
so a module that arrives with an update is on.

# Installed

## The package

A directory with the pages and a `module.json`:

```json
{
  "id": "browser",
  "title": "Браузер",
  "description": "Небольшое окно в интернет",
  "version": "1.0.0",
  "entry": "/index.html",
  "permissions": ["storage"]
}
```

`id` is 2-32 lowercase letters, digits and hyphens, and never changes: a package
with the same id is an update. Pack it with

```bash
node scripts/build-module.mjs <directory> <output.nsp>
```

The result is an ordinary unsealed NSP2 container with this object, plus
`"format": 1`, under `client_module` in the index. The client reads every file
and checks its hash before it offers to install. A permission it does not know,
or another `format`, is refused: the module needs a newer client.

## Permissions

`permissions` in `module.json` is a request, not a right. After installation
every one is off; the person switches them on in «Модули» → «Настройки».

- The core checks each request on its own, in one place (`needs` in `api.rs`),
  so switching off works at once, on a page already open.
- A method missing from `needs` does not exist. A new method has to name its
  permission there.
- A grant is for one exact file, by the hash of its index. An update, a new
  installation or a file put in place of the old one starts with everything off.
- What the module does not ask for cannot be switched on, and grants that cannot
  be read count as none.

Without a permission the answer is `403` with
`{"error": "...", "permission": "storage"}`: tell the person what to switch on.
Read `granted` at the start, and be ready for it to change.

## What a page can call

Requests go to the page's own origin. Errors are `{"error": "..."}` with a
matching status.

| Request | Permission | Answer |
| --- | --- | --- |
| `GET /_client/v1/module` | | `id`, `version`, `client_version`, `permissions` it asks for, `granted` of them |
| `GET /_client/v1/records/<collection>` | `storage` | `records`, 500 at a time in the order of ids; `next` is the `?after=` of the following page, or null |
| `GET /_client/v1/records/<collection>/<id>` | `storage` | a record: `id`, `data`, `updated_at` |
| `PUT /_client/v1/records/<collection>/<id>` | `storage` | the saved record; the body is its `data`, any JSON up to 1 MiB |
| `DELETE /_client/v1/records/<collection>/<id>` | `storage` | `{}` |

Names of collections and ids are 1-64 letters, digits, `-` and `_`. Make ids with
`crypto.randomUUID()`: two devices must never give one id to different things.
A module keeps up to 256 MiB.

`localStorage` and IndexedDB may be missing and never survive closing the page.
Service workers, pop-ups and downloads are refused.

## Boundaries

- A page has no Tauri command and does not learn the node's address or token.
- The content policy lets it load from and connect to its own origin only, and
  links to other sites are not followed.
- Each opening has an address (port) of its own, so nothing a browser engine
  keeps by origin is shared between modules or found again.
- Camera, microphone and location are refused, even if the client has them.
- It can press the buttons of the desktop header: go home, minimise, hide.
- The content policy does not cover `<link rel="preconnect">`, which is enough to
  carry data out in a host name. So on Linux and Android the view has the
  module's own address as its proxy, and the gateway refuses anything meant for
  another one. **On Windows and macOS this is not closed yet.**
- The session decides whose records are read, so one module cannot name another.
- Records are not encrypted on disk. The database is readable by the user alone.
- **Packages are not signed.** A file with the id of an installed module replaces
  it, and gets its data once the person allows `storage` again.
- A module package is refused by the package library, so it does not arrive over
  the LAN exchange or run as an offline package.

On disk a module is `modules/<id>/module.nsp`, and what it keeps is
`modules/<id>/data.sqlite`. Deletions leave a mark and every change is numbered,
which is what syncing with a node will need.

# Not there yet

Drive is still part of the shell. An installed module cannot open web pages, use
folders or sync its records with a node.
