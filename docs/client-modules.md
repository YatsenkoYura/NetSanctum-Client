# Client modules

A client module is an optional feature that the rest of the client does not know
by name. It is compiled in, has its own section in the menu, and can be switched
off in «Модули». The first one is `lan`, the exchange between devices on the same
network.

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

## Not there yet

Drive is still part of the shell. There is no shared storage for modules, no
protocol for syncing a module's data with a node, and no way to install a module
without updating the client.
