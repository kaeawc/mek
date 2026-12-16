# Owner tasks

Steps only the owner can do, because they create or hold a secret. Each says what is ready and what is
left. Nothing here holds a secret; never paste one into an issue, a commit or a log.

## Operator key (#80)

Decided in [platform.md](platform.md): one operator, a private key kept in 1Password, every operator
action signed with it, hardware keys (WebAuthn) later. The key never touches mek's server; only the
public half does.

Ready: nothing in code yet (#80 is open). Proposed, for the owner to accept or change:

1. In 1Password, create an SSH key item (Ed25519) named `mek operator`, in a vault only the owner
   uses. 1Password generates it; the private half never leaves it.
2. Sign with the 1Password SSH agent (`ssh-keygen -Y sign`), so the key is never written to disk.
3. Give mek the public half only, as a Fly secret once the variable exists (its name is #80's to
   choose, with no default in the source).
4. Keep a second recovery item (a printed copy in a safe place) before the first action is signed.

Left for the owner: step 1, and the choice of key type if not Ed25519.

## Homebrew token (reseetz)

Done 2026-12-16: `tinkworks/homebrew-tap` exists (public, created 2026-12-15) and the secret
`HOMEBREW_TAP_TOKEN` is in reseetz's `release` environment (`gh api
repos/tinkworks/reseetz/environments/release/secrets` lists it; the value was never seen). It is a
fine-grained token, resource owner `tinkworks`, `homebrew-tap` only, Contents read and write.

Left: it expires, so renew it before then. Whether it works is first known on reseetz's next stable
release, when `release.yml`'s `homebrew` job pushes `Formula/reseetz.rb`.

## Terms of service (#66)

Parked by the owner as legal work. What the terms must cover is in the issue: the redaction
disclaimer, what a tenant's data is used for (never training), the transparency log and the
irreversible actions; published, accepted at sign-up, versioned so a change asks again.
