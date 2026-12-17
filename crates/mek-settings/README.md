# mek-settings

Settings for every feature that has one: a default on mek's server, values stored on the server for a tenant and for a repository that override it, and a CR (`Mek-*` trailers) that overrides those for the settings it may set. Each setting says which layers may set it. Every write to a stored value goes in an audit log with who made it, in the same transaction. Reading a setting returns its value and where it came from.

An internal crate of [mek](https://github.com/tinkworks/mek): its API follows what the
rest of the workspace needs and may change
in any release. It is not meant as a standalone library.
