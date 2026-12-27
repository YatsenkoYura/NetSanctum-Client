# Client modules

A client module is an optional feature that the rest of the client does not know
by name. It can be switched off in «Модули». There are two kinds:

| | Compiled in | Installed |
| --- | --- | --- |
| Made of | Rust and Svelte | pages: HTML, CSS, JavaScript |
| Arrives | with a version of the client | as a `.nsp` file, at any time |
| Runs in | the client's own window, trusted | the isolated view, like an offline package |
| Can use | everything | what `/_client/v1/` offers and the person allowed |
| Example | `lan`, the exchange on the local network | the browser, Drive |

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
- **Nothing starts by itself.** `setup` only registers state. `resume` may go on with
  what the person switched on and left running (`devices`), and nothing else. `prepare` runs at
  every start, even when the module is off, and only clears leftovers.
- **Data stays.** Switching a module off does not delete what it saved.
- **The section stays mounted** while the module is on, so its work goes on when
  another section is on screen.
- **Trust does not change.** Modules are part of the client and belong to the
  trusted shell. Pages of a node and of offline packages still get no commands.

## `devices`

A lasting link between the person's own devices, in `src-tauri/src/modules/devices/`:

| File | Holds |
| --- | --- |
| `store.rs` | `devices.json`: this device's key, the trusted ones and what each may do |
| `link.rs` | the handshake, the code at the first meeting, questions and answers |
| `control.rs` | the state of this device, its player and its tabs, for each platform |
| `mirror.js` | runs in a tab that is looked at |
| `mod.rs` | finding the devices, keeping the links, the commands |

- A device is its key (Noise XX, X25519); its id is the hash of the public half. Two
  devices trust each other after both people confirm one code while both are adding a
  device. The code covers the keys. A stranger is hung up on before it is told a name.
- A right is given on the device it is about, to one other device, and is checked
  there at every question (`answer` in `link.rs`), so taking it away works at once.
  To add one: a variant of `Right`, an `Action`, its check in `answer`.
- `tabs` shows a tab of another device as a page, not a picture. `mirror.js` runs in
  that tab and answers questions with its nodes and what changed in them;
  `mirror.ts` builds them again in a sandboxed frame without scripts, handlers and
  addresses, at the width it has here. A press goes back as the number of a node.
  With no questions nothing runs there. Password fields are sent without their
  value; everything else in the page is sent, sealed packages included. Video, canvas
  and frames are left out. The notification on the device names who looks. So far
  only the tabs of Android are shared; any device can look.
- `microphone` and `camera` are for finding a device, so far an Android one
  (`DeviceSenses.kt`). Android gives them to an app out of sight only through a service
  started from the screen, so it starts when some device gets the right and the client is
  open, and its notification stays. Capturing starts with a question and goes on until
  that question asks to stop, none comes for 10 seconds, the right is taken away or the
  service ends. The notification names who listens or looks.
- `speaker` rings and says out loud what a person speaks into another device
  (`DeviceVoice.kt`, `speech.ts`), as an alarm and at full volume. A ring ends after 30
  seconds, a voice 2.5 seconds after its last piece. «Тихо» refuses both for a minute.
  The client's own page may use the microphone for this on Linux (`allow_microphone`).
- The private key is not in the vault: a device has to answer while that is locked.
  Whoever can read the files of the client can pose as the device.
- A device listens on the port of the last time when it is free, and the last address of
  each trusted one is kept, so they meet again without an announcement. One that is heard
  is dialled at once and then every 5 seconds, a silent one every 12. When both dial at
  the same moment, the link made by the smaller id stays (`list_link`).
- The announcement on the network has the id, so a device can be recognised there.
- On Android `ModuleBackgroundService` keeps the process, with its notification. For
  the titles of other apps' players the person gives access to notifications;
  `MediaTitlesListener` reads none. Without it commands go out as the keys of a headset.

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
  "permissions": {
    "web": "Показывать сайты, которые вы открываете",
    "storage": "Закладки и вкладки прошлого раза"
  }
}
```

`permissions` are names from [the standard](#permissions), each with a reason of up
to 200 characters: the person reads it next to the switch. With `node.read` or
`node.write` the manifest also lists where on the node the module goes, and the
person sees that list: `"node": ["/api/drive/"]`. With `sync` it lists the
collections of records to exchange, `"sync": ["bookmarks"]`, and asks for `storage` too.
With `internet` it lists the sites it reaches, each a plain `https` origin with a
name, up to 8: `"internet": ["https://api.example.com"]`.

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
every one is off; the person switches them on in «Модули», on the module's card.

The standard is one list for the whole client, `STANDARD` in `permissions.rs`: the
names, the groups, the texts the person reads. `needed` next to it says which
requests each one covers. The interface shows what the core says.

| Name | Group | What it gives | |
| --- | --- | --- | --- |
| `node.read` | node | `GET` to the paths in the manifest | |
| `node.write` | node | every other method to the same paths | dangerous |
| `packages.read` | NSP packages | the list and the files | |
| `packages.add` | NSP packages | adding; a new revision in place of an old one also takes `packages.delete`. With `web`, saving files from sites, see [Downloads](#downloads) | |
| `packages.delete` | NSP packages | deleting any of them | dangerous |
| `files.read` | files | choosing folders, reading what is in them | |
| `files.write` | files | changing and deleting in the chosen folders | dangerous |
| `web` | network | web pages in a window below the module's own page | |
| `internet` | network | requests to the sites in the manifest, see [Internet](#internet) | dangerous |
| `lan` | network | messages with copies of the same module on the local network, see [LAN](#lan) | dangerous |
| `microphone` | device | `getUserMedia({ audio: true })` while on the screen | dangerous |
| `camera` | device | `getUserMedia({ video: true })` while on the screen | dangerous |
| `location` | device | `navigator.geolocation` while on the screen | dangerous |
| `notifications` | system | notifications with the module's title | |
| `clipboard.read` | system | reading text from the clipboard while on the screen | dangerous |
| `clipboard.write` | system | writing text to it | |
| `background` | system | a hidden copy that runs while the client does, see [Background](#background) | |
| `storage` | own data | records of its own | |
| `sync` | own data | the named collections on the node and on the person's other devices, see [Sync](#sync) | |

Never given to any module: the access token, passphrases and keys of sealed
packages, the data of other modules, starting programs, the permissions themselves.

A permission marked "not yet" on a platform is part of the standard without
anything behind it there: a module may name it and the person sees that, but there
is no switch to turn on.

- Reading and changing are always two permissions. One that is dangerous, because
  it loses data or shows what is private, is marked.
- The card says when each was last used, to within a minute. A refusal is not a use.
  It is kept in `module-usage.json`, apart from what is allowed.
- To add a permission: a line in `STANDARD` and its requests in `needed`.
- Each is switched by itself, and one never brings another.
- The core checks each request on its own, in one place (`needed`), so switching
  off works at once, on a page already open. The microphone, the camera and the
  location are given when the page opens, so changing one of them ends the page.
- A method missing from `needed` does not exist. A new method has to name its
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
| `GET /_client/v1/module` | | `id`, `version`, `client_version`, `permissions` it asks for, `granted` of them, `platform` (`desktop` or `mobile`), `request`: what it was opened for, or null |
| `GET /_client/v1/records/<collection>` | `storage` | `records`, 500 at a time in the order of ids; `next` is the `?after=` of the following page, or null |
| `GET /_client/v1/records/<collection>/<id>` | `storage` | a record: `id`, `data`, `updated_at` |
| `PUT /_client/v1/records/<collection>/<id>` | `storage` | the saved record; the body is its `data`, any JSON up to 1 MiB |
| `DELETE /_client/v1/records/<collection>/<id>` | `storage` | `{}` |
| `GET /_client/v1/sync` | `storage` and `sync` | `last` exchange that went through (seconds since 1970, or null), `error` of the latest one, `pending`: something is not sent yet, `brought`: a number that grows when something arrives |
| `POST /_client/v1/sync` | `storage` and `sync` | `{}`; asks for an exchange now |
| `GET /_client/v1/sync/lost` | `storage` and `sync` | the last 20 versions that gave way to one from another device: `collection`, `id`, `data`, `updated_at` |
| `GET /_client/v1/packages` | `packages.read` | every package: `id`, `title`, `sealed`, `size`, `added_at`, `module`, `revision` |
| `GET /_client/v1/packages/<id>` | `packages.read` | the `.nsp` file. A sealed one stays encrypted |
| `POST /_client/v1/packages?name=<name>` | `packages.add` | adds the `.nsp` in the body: `id`, and `added`, false if it was here already. `name` is the title of a sealed one |
| `DELETE /_client/v1/packages/<id>` | `packages.delete` | `{}` |
| `GET /_client/v1/web` | `web` | `tabs` (`id`, `url`, `title`, `loading`), the `active` one, `downloads` and `saved`, see [Downloads](#downloads) |
| `POST /_client/v1/web` | `web` | the same, after a command, see below |
| `GET /_client/v1/web/downloads` | `web` and `packages.add` | `packages` made of what the sites gave: `id`, `title`, `size`, `added_at`, `main`, `files` (`id`, `name`, `site`, `size`, `mime`, `at`) |
| `POST /_client/v1/web/downloads` | `web` and `packages.add` | the same, after a command |
| `GET /_client/v1/folders` | `files.read` | the chosen folders: `id`, `name`, `available` |
| `POST /_client/v1/folders` | `files.read` | opens the system dialog; the chosen folder, or null. On a phone there is no dialog: `{"name"}` makes a folder in the app's documents |
| `DELETE /_client/v1/folders/<id>` | `files.read` | forgets the choice, the files stay |
| `GET /_client/v1/folders/<id>` | `files.read` | everything inside: `path`, `kind`, `size`, `sha256` |
| `POST /_client/v1/folders/<id>` | `files.write` | `{"do":"make","path"}`, `{"do":"remove","path"}`, `{"do":"rename","from","to"}` |
| `GET /_client/v1/folders/<id>/file?path=<path>` | `files.read` | the contents of a file |
| `PUT /_client/v1/folders/<id>/file?path=<path>` | `files.write` | writes the body, whole or not at all; its `sha256` |
| `GET /_client/v1/node` | `node.read` | `origin` of the connected node, or null |
| any `/_client/v1/node/<path>` | `node.read`, or `node.write` for anything but `GET` | the node's own answer; the body is JSON up to 16 MiB |
| `POST /_client/v1/transfer/download` | `node.read` and `files.write` | `{"folder","path","node","sha256"}`: a file from the node, `GET`, into a folder. It appears only if it matches `sha256` |
| `POST /_client/v1/transfer/upload` | `files.read` and `node.write` | `{"folder","path","node"}`: a file from a folder to the node, `PUT` |
| `GET /_client/v1/clipboard` | `clipboard.read` | `{"text"}`; `409` unless the module is on the screen |
| `PUT /_client/v1/clipboard` | `clipboard.write` | `{}`; the body is `{"text"}`, up to 1 MiB |
| `POST /_client/v1/notifications` | `notifications` | `{}`; the body is `{"text"}`, 1-500 characters, below the module's title. At most one in 2 seconds |
| any `/_client/v1/internet?url=<url>` | `internet` | the site's own answer, see [Internet](#internet) |
| `GET /_client/v1/lan` | `lan` | `on`, this device's `name`, `peers` (`id`, `name`), `links`, `last`, see [LAN](#lan) |
| `POST /_client/v1/lan` | `lan` | the same, after a command |
| `GET /_client/v1/lan/messages?after=<n>` | `lan` | `messages` (`n`, `link`, `data`) after `n`, and `last` |

Commands of the web window: `{"do":"open","url"}`, `{"do":"go","tab","url"}`,
`back`, `forward`, `reload` and `close` with a `tab`, `{"do":"show","tab","top"}`,
`{"do":"clear"}` and `{"do":"dismiss","download"}`. The sites are drawn over the module's page from `top` CSS
pixels down; `"tab": null` gives the module the whole window. Titles, addresses
and new windows change on their own, so ask for the tabs now and then.

Names of collections and ids are 1-64 letters, digits, `-` and `_`. Make ids with
`crypto.randomUUID()`: two devices must never give one id to different things.
A module keeps up to 256 MiB.

`localStorage` and IndexedDB may be missing and never survive closing the page.
Service workers, pop-ups and downloads of the module's own page are refused.

## Downloads

A file a site gives in the web window goes into an NSP package of the library, one
for all of them, and never lies on the disk as a file the system would open. It
takes `web` and `packages.add`; without the second the file is refused.

`downloads` in the answer of `/web` is what is on its way: `id`, `name`, `site`,
`received` and `total` bytes (`total` is 0 when unknown; on Windows and macOS both
are), `error`, and `packing` once it is whole. `dismiss` stops one or takes a failed
one off the list; on Windows and macOS a stopped one still arrives, and is thrown
away. `saved` grows when the packages have changed by themselves.

Commands to `POST /_client/v1/web/downloads`, with ids of packages and files:

| Command | Does |
| --- | --- |
| `{"do":"move","package","files","to"}` | moves files into another of these packages |
| `{"do":"move","package","files","to":null,"title"}` | splits them off into a new one |
| `{"do":"remove","package","files"}` | deletes them for good; a package goes with its last file |
| `{"do":"export","package","file"}` | asks the person where to save the file; on Android it goes to Download/NetSanctum |

A package is written anew with every change, so its `id` changes, and for that time
it takes its size on the disk twice: very large files are better split off. The
name and the group given in the library stay. A module sees only the packages made
of its own downloads. They hold the host a file came from, not its address, which
may contain a key.

What a site is told about the browser is the engine's own, with two exceptions:
Android's WebView calls itself the Chrome it is made of, and macOS names Safari,
since many sites refuse an unknown embedded view.

## Internet

`/_client/v1/internet?url=https://api.example.com/v1/items` sends the request to
that address with the page's method and body (up to 16 MiB) and only its
`Content-Type`, `Accept` and `Authorization`. The answer comes back with its status
and `Content-Type`, as a download, never as a page. An address outside the
manifest's origins is `400`, and so is a site whose name leads to this device or
the local network: the client resolves the name itself and connects only to public
addresses. A redirect is not followed and no cookie is kept. A failure on the way
is `502` with `{"error"}`.

## LAN

Copies of the same module, on devices of one network, find each other and send
each other JSON. Commands to `POST /_client/v1/lan`:

| Command | Does |
| --- | --- |
| `{"do":"start"}` | announce this device and listen; `peers` fill in within seconds |
| `{"do":"stop"}` | end everything, links and messages included |
| `{"do":"connect","peer"}` | a link to a peer, by its `id` |
| `{"do":"confirm","link"}` | the person saw the same `code` on both screens |
| `{"do":"send","link","data"}` | `data` is any JSON, up to 60 KiB |
| `{"do":"close","link"}` | end one link |

A link (`id`, `name`, `code`, `confirmed`, `trusted`, `open`, `error`) is encrypted
like the client's own exchange. Show its `code` and let the person confirm it;
nothing is carried until both sides have, `trusted`. Links the other device opens
appear by themselves. Messages wait in `/lan/messages`, the last 200; ask with the
`n` of the last one seen. A page learns names and ids, never addresses. Everything
stops when the page is closed, and within seconds of the permission being taken away.

## Background

With `background` the client opens a hidden copy of the module when it starts, and
when the person allows it. It runs as long as the client does, the window hidden or
not, next to the page on the screen if that is open too: they share the records and
nothing else. The copy finds `{"background": true}` in `request`. It has what the
module was allowed except what only the screen may have: the microphone, the camera,
the location, reading the clipboard, the web window and the folder dialog. Switching
the permission or the module off, an update and removal end it.

On Android a foreground service keeps the app's process while a copy runs, with a
notification that names the modules and a button that stops them until the client
starts again or the permission is switched anew. The copies live apart from the
activity, in views of their own that the engine is kept from slowing down. With the
screen off the system may still pause them, and some vendors end the process anyway;
excluding the client from battery optimisation helps. The app has one proxy for all
its views: the copies are held to their own addresses while the shell or an isolated
module is on the screen, and have only their content policy while the node or a
module with `web` is.

## Sync

The client exchanges the records itself: a second after a change, on
connecting to the node, when a module opens and once a minute, also for modules that are not open. The module reads and
writes `records` as before and needs no connection. To show what arrives, ask
`GET /_client/v1/sync` now and then and read the records again when `brought`
differs. Put in `sync` only what belongs on every device: open tabs do not.

The node needs its module `client_sync`. The whole of a record is replaced, there is
no merging inside `data`: make records small, one per thing. If two devices changed
one record,

- an edit outlives a deletion, and of two edits the later one stays, by the clocks
  of the devices;
- the other version is kept in `/sync/lost` of the device that learned of it.

Connected to another node, or to one with a new database, the client sends it
everything the module has: the collections of both sides end up joined. Deleting a
module here with its data deletes nothing on the node; there is no way to erase it
there yet. A node restored from a backup may miss what changed in between, until the
record is changed again.

Records on the node are plain JSON in its database.

## Boundaries

- A page has no Tauri command and does not learn the node's address or token.
- The content policy lets it load from and connect to its own origin only, and
  links to other sites are not followed.
- Each opening has an address (port) of its own, so nothing a browser engine
  keeps by origin is shared between modules or found again.
- The microphone, the camera and the location are refused, even if the client has
  them, unless the module has the permission for each. A request for the camera
  and the microphone together is refused whole unless both are allowed. Leaving a
  module that has any of them ends its page, so it never listens from behind.
  Windows, macOS and Android ask the person as well; on Linux the location needs
  GeoClue.
- The clipboard is never the engine's: only `/_client/v1/clipboard`, and only text.
- It can press the buttons of the desktop header: go home, minimise, hide.
- The content policy does not cover `<link rel="preconnect">`, which is enough to
  carry data out in a host name. So on Linux and Android the view has the
  module's own address as its proxy, and the gateway refuses anything meant for
  another one. **On Windows and macOS this is not closed yet.**
- The session decides whose records are read, so one module cannot name another.
- A site in the web window has no command of the client either, and cookies
  apart from the node's: `modules/<id>/web`, or a profile of its own on Android.
  It gets no camera or microphone, and its files go only into a package. The module learns its address and
  title only. But **a module with `web` can send out what it knows**, in an
  address. On Android the proxy above covers the whole app, so a module with
  `web` is not behind it.
- On the desktop each module has a tab, and a view, of its own; its web window
  belongs to that tab and is shown only with it. Only one module's web pages are
  open at a time.
- On Android a module opens in a tab, which stays loaded while the person looks
  at something else. Because the proxy is one for the app, a module held to its
  own address and a page that needs the network (the node, a module with `web`)
  are never loaded at once: showing one puts the others to sleep, and they load
  again when shown. A module held to its address that is loaded next to another
  one is behind the same proxy, which lets it reach that one's address too; the
  content policy still holds it to its own. A tab that sleeps loses what its page
  kept, as a new opening would.
- A page never learns where a chosen folder is. Links in it are not listed or
  followed, and a folder that holds the client's own data cannot be chosen.
- A request to the node is checked after its address is resolved, the client
  adds the token, and a redirect is not followed.
- `/api/client-sync/` on the node holds the records of every module. The client goes
  there itself and refuses the address to any module, whatever its manifest names.
- Records are not encrypted on disk. The database is readable by the user alone.
- **Packages are not signed.** A file with the id of an installed module replaces
  it, and gets its data once the person allows `storage` again.
- A module package is refused by the package library, so it does not arrive over
  the LAN exchange or run as an offline package.

On disk a module is `modules/<id>/module.nsp`; what it keeps is in the same
directory: `data.sqlite`, `folders.json` and `web/`.
