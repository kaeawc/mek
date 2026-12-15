# mek-settings

Settings for every feature that has one: a default on mek's server, a file in the repository (`mek.toml`) that overrides it, and a CR (trailers such as `Mek-Trust: remote`) that overrides both. Reading a setting returns its value and where it came from.

An internal crate of [mek](https://github.com/tinkworks/mek): its API follows what the
rest of the workspace needs and may change
in any release. It is not meant as a standalone library.
