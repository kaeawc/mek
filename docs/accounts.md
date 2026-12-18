# Accounts

The owner's decision (2026-12-18): besides sign-in with GitHub, people sign up on mek with an email address
and a password, verify the address, and sign in with two-factor, as GitHub and Cloudflare offer. This
changes "sign-up with GitHub only, for now" in [platform.md](platform.md) and issue #63. Admin sign-in
through Cloudflare Zero Trust is separate work.

## Steps

One pull request each, in this order. Until step 2, `mek serve` serves accounts only with `MEK_ACCOUNTS=on`.

1. **Accounts and password sign-in** (`crates/mek-accounts`, migration `000014_accounts`). Built.
2. **Email**: the verification link, password reset, and emails for a new sign-in, a changed password and
   changed two-factor. Waits on the owner's choice of email provider.
3. **Authenticator app (TOTP) and recovery codes**, and sudo mode: a fresh password or second factor before
   anything sensitive, kept for 2 hours (migration `000015_two_factor`). Built.
4. **Passkeys and security keys** (WebAuthn), as a second factor and for passwordless sign-in. `webauthn-rs`
   needs OpenSSL, which mek doesn't build with, so mek verifies ES256 and Ed25519 itself on `ring`.
5. **Devices and the security log**: every signed-in device with sign-out of one or all, every sign-in,
   failure and security change, and account deletion.
6. **The app and the command line**: the sign-up, sign-in and security screens, and `mek auth login` by a
   device code the person approves in the app (RFC 8628).

## How it is kept safe

- **Passwords** are kept as Argon2id with OWASP's minimum: 19 MiB, 2 passes, 1 lane, a 16-byte salt from
  the system's generator, a 32-byte output, in the PHC string format (`$argon2id$v=19$m=19456,t=2,p=1$...`).
  The string carries its cost, so a sign-in with a hash made at a lower cost writes a new one.
- **The rule for a new password** is GitHub's: 15 characters, or 8 with a digit and a lowercase letter;
  at most 128; never the account's own address. No other composition rule (NIST SP 800-63B).
- **Addresses** are folded to lowercase, so two accounts never differ only in case. Quotes, spaces,
  control characters and a domain without a dot are refused.
- **Sessions** are 32 random bytes, handed to the browser once in the cookie `__Host-mek_session`
  (`Secure`, `HttpOnly`, `SameSite=Lax`, `Path=/`). mek keeps only the token's SHA-256, so a copy of the
  database signs no one in. A session ends after 14 days unused, 90 days in all, or at sign-out, which ends
  it on the server too. Its last use is written at most once a minute.
- **Another site can't act for a signed-in person.** Every `POST` needs `Content-Type: application/json`,
  which a form can't send and which needs a preflight mek never answers, and an `Origin` that is mek's own.
- **No probing for accounts.** A sign-up for an address that has an account answers 202 as for a new one,
  and changes nothing. A sign-in says only "the email address or the password is wrong", after the same
  Argon2id work: an address with no account is checked against a dummy hash.
- **Rate limits**, in memory per process: sign-in 20 tries per network, then one every 30 seconds, and 10
  per address, then one every 5 minutes; sign-up 5 per network, then one every 10 minutes. An IPv6
  network is its /64. A refused try isn't counted, a form refused before hashing costs nothing, and a
  sign-in that succeeds gives its tries back, so guessing at someone's address slows it but never locks
  its owner out. 429 answers carry `Retry-After`.
- **Two-factor**: codes from an authenticator app (RFC 6238: HMAC-SHA-1, 30 seconds, 6 digits, one step
  early or late), never the same step twice, even by two sign-ins at once; or one of ten recovery codes
  (`xxxxx-xxxxx`, 40 random bits each, kept as SHA-256, used once). A sign-in with two-factor on sets a
  `__Host-mek_challenge` cookie instead of a session, good for 5 minutes and 5 codes a minute per account.
- **The app's secret** is sealed with AES-256-GCM under `MEK_ACCOUNTS_KEY`, bound to the account's id. Without
  the key, two-factor can't be turned on, and an account that has it can't finish signing in: it fails closed.
- **Sudo mode**: turning two-factor on or off and new recovery codes need a sign-in, a password or a code
  within the last 2 hours (`POST /api/account/sudo`), as on GitHub.
- **Hashing** runs off the async workers, at most 4 at a time, so a burst of sign-ins slows sign-ins only.
- **Logs** never hold a password, a token, a hash or an address: a sign-in logs the account's id.

## Routes

`GET /api/account`, `POST /api/account/signup`, `POST /api/account/signin` and `POST /api/account/signout`;
the README's API table says what each answers. Every answer is `Cache-Control: no-store`.

## Not yet

- An account starts unverified, and nothing yet depends on that: step 2 decides what an unverified account
  may do. Until then the routes stay off in production.
- The command line and agents: account changes will be person-only operations (`Safety::Person`), and a
  password or code is never a flag, a file or an MCP argument (step 6).
- Breached passwords: step 2 asks Have I Been Pwned's range API, which receives only the first 5 hex digits
  of the password's SHA-1, and accepts the password if it can't be reached.
