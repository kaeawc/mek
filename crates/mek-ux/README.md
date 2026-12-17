# mek-ux

The app's surfaces and every action on them, as data. The app built with Rune (`app/`) draws its buttons, keys, menus and command palette from this table. Its tests hold three rules: every action is a `mek` command and an MCP tool, every command is reachable from the app, and every surface is its own WebAssembly chunk.

An internal crate of [mek](https://github.com/tinkworks/mek): its API follows what the
rest of the workspace needs and may change
in any release. It is not meant as a standalone library.
