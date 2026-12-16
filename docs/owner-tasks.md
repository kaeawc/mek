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

`release.yml` in tinkworks/reseetz publishes the formula for stable versions with the secret
`HOMEBREW_TAP_TOKEN` in the `release` environment.

Ready: the workflow, and `HOMEBREW_TAP=false` skips the job meanwhile.
Not found on 2026-12-15 (`gh api repos/tinkworks/homebrew-tap`: 404): the repository
`tinkworks/homebrew-tap`. Create it first, or the token has nothing to point at.

Left for the owner:

1. Create `tinkworks/homebrew-tap` if it doesn't exist.
2. Settings → Developer settings → Fine-grained tokens: resource owner `tinkworks`, only the
   repository `homebrew-tap`, permission Contents: read and write, the shortest expiry you will renew.
3. Add it as `HOMEBREW_TAP_TOKEN` in reseetz's `release` environment (Settings → Environments →
   release → Environment secrets). Paste it there and nowhere else.

## Terms of service (#66)

Parked by the owner as legal work. What the terms must cover is in the issue: the redaction
disclaimer, what a tenant's data is used for (never training), the transparency log and the
irreversible actions; published, accepted at sign-up, versioned so a change asks again.
