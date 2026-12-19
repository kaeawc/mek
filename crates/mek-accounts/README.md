# mek-accounts

People's accounts on mek: sign-up and sign-in with an email address and a password, passwords kept as Argon2id hashes, server sessions whose tokens are stored only as SHA-256 digests, rate limits per network and per address, two-factor, passkeys (WebAuthn verified on ring), the links mailed to verify an address and reset a password, the signed-in devices, a security log, and account deletion. What it does and why: [docs/accounts.md](../../docs/accounts.md).

An internal crate of [mek](https://github.com/tinkworks/mek): its API follows what the
rest of the workspace needs and may change
in any release. It is not meant as a standalone library.
