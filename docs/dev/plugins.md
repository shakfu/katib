# katib plugins

Status: deferred 2026-11-30. Nothing here is built.

A plugin adds behaviour to katib without a katib release: a command, a reaction to a save, or a panel. The reference is Obsidian's community plugins ([directory](https://community.obsidian.md/search?type=plugin)), but not its mechanism: an Obsidian plugin is unsandboxed JavaScript with the whole DOM, and katib has neither a script runtime nor a DOM.

Computed blocks in notes are not plugins. They are Quarto code cells run by a compute service: [computations.md](computations.md). No plugin is needed for them, and this design waits until one is.

## 1. Constraints

- **katib is compiled Rust.** Plugin code needs a runtime: a child process, WASM, or an embedded interpreter.

- **GPUI has no DOM.** A plugin either returns data that katib draws (markdown), or draws through a runtime that binds GPUI.

- **Plugins sync.** A plugin kept in the vault reaches every clone on the next pull. Running it there without asking would let one machine run code on another.

## 2. Two runtimes, split by the direction of the call

| capability | who calls whom | runtime |
|-|-|-|
| a palette command | katib calls the plugin | 1 now; 2 when gpui-shell has `gpui.command` |
| react to a save, move or create | katib notifies the plugin | 1 |
| a panel or view | the plugin reads from katib | 2 |

The split follows from gpui-shell's host module rule: "A script cannot hand a function to a HostModule; the module can only be called" ([host-module](https://gpui-kit.com/shell/host-module)). No documented api calls a script function and returns its value to the host.

### 2.1 Runtime 1: child processes

A long-running process per plugin, speaking JSON-RPC over stdio in the style of `katib mcp` (`crates/katib-agent/src/mcp.rs`). A manifest, `.katib/plugins/<id>/plugin.toml`, names its command, palette entries and events. Its writes go through the guarded operations the agent tools use, so a write to a note that changed since it was read is refused.

### 2.2 Runtime 2: gpui-shell

[gpui-shell](https://gpui-kit.com/shell/) runs JavaScript on QuickJS inside the process and binds GPUI, so a plugin can draw its own interface. Every capability is denied until the host grants it, and two loaded plugins hold separate grants ([docs/gpui-shell.md](https://github.com/longbridge/gpui-kit/blob/main/docs/gpui-shell.md) section 18.3).

- A plugin is `.katib/plugins/<id>/` holding `gpui-shell.json`. gpui-shell's `PluginManager` loads it; katib supplies the authorization callback (section 3).

- katib exposes one host module, `katib`, on the same `katib-core` operations as the agent tools (`crates/katib-agent/src/tools.rs`): `list`, `read`, `search`, `backlinks`, the open note, and `open`.

- No `fs`, `network` or `process` grant by default. A plugin reaches notes through `katib`.

- A plugin's view shows in a side panel, as the agent panel does.

Preconditions, all unmet on 2026-11-30:

1. A plugin with its own interface is wanted.

2. gpui-shell has `gpui.command` and `gpui.keymap` (its section 18.4 lists them as missing).

3. A `ScriptView` under its `ShellRoot` works inside katib's window beside gpui-kit's `Root`. The docs show a `ShellRoot` only at a window's root.

4. katib is on the gpui-kit release the plugin api targets.

Costs: `rquickjs`, `reqwest` and `tungstenite` even without default features; `gpui-base/inspector` in every build (its section 4.4); a script api that "may change between minor releases".

## 3. Trust

- Plugin code syncs; approval does not.

- Approvals live in `dirs::config_dir()/katib/plugins.toml`. Each entry is a vault path, a plugin id and a SHA-256 over every file in the plugin's directory. A changed hash, for example after a pull, needs approval again.

- A child process has the user's full rights, and a command outside the plugin's directory can change without changing the hash. The approval dialog says both.

## 4. Alternatives

| | over | why not |
|-|-|-|
| WASM (wasmtime, as Zed) | runtime 1 | a toolchain for every plugin language, and wasmtime in katib's build |
| Lua or Rhai embedded | both | a third runtime with no GPUI bindings and no sandbox design |
| commands in `.katib/config.toml` | the manifest | committed config would run commands on every clone without approval |
| `dlopen` of Rust plugins | both | no stable Rust ABI, and in-process native code has no sandbox |
