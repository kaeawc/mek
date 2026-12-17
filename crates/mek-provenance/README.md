# mek-provenance

Which lines of a push an agent wrote, as far as mek can prove it. A hook signs each edit record; mek appends it to an append-only Merkle log (RFC 9162) and gives back a receipt in a checkpoint the witnesses cosigned; a record counts only when a provider proof covers its tool call, once; at the push, mek replays the proven edits and labels every other line unaccounted. The design and its TLA+ and Lean checks: [docs/verification/provenance.md](../../docs/verification/provenance.md).

An internal crate of [mek](https://github.com/tinkworks/mek): its API follows what the
rest of the workspace needs and may change
in any release. It is not meant as a standalone library.
