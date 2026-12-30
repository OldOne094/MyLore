# Security Notes — secrets policy (open-source contract)

MyLore is fully open source. This document is the binding rule for how any
credential is handled, so the answer to "could this leak?" is always
structural, never hopeful.

## 1. Classification

| Credential | Class | Storage | In git? |
|---|---|---|---|
| AniList **OAuth client secret** | App identity — public-knowledge for desktop apps (RFC 8252 §8.4) | `{app_data_dir}/anilist.client-secret` (one line) or `ANILIST_CLIENT_SECRET` env. Never in source. | ❌ never |
| User **access tokens** (AniList etc.) | User data — highly sensitive | `FileSecretStore` JSON map at `{app_data_dir}/api_keys.json`. On Windows every value is sealed with DPAPI (`CryptProtectData`) for the current Windows account; on macOS/Linux the value is kept in the OS secret service (Keychain / Secret Service via `security` / `secret-tool`) when reachable and the file holds only an `osvault:` marker — falling back to the owner-only file when no service exists. Never sent to the frontend, never logged. | ❌ never |
| Database passphrase (`db.encryption`, optional at-rest encryption) | Unlocks the whole library | `MYLORE_DB_KEY` env at launch takes precedence (never logged); otherwise the passphrase saved from Settings lives in the same `FileSecretStore` (`db.encryption` entry — DPAPI-sealed on Windows, OS vault elsewhere). Lose it = lose the data. | ❌ never |
| TMDB / Google Books keys | Per-user, user-entered in Settings | Same secret pipeline as above | ❌ never |

## 2. The rules (enforced)

1. **No credential literals in source.** A unit guard test fails the build if
   a `CLIENT_SECRET` literal reappears (`oauth.rs` tests).
2. Runtime loading order: app-data file → environment variable → feature
   degrades with a clear error message (manual paste path keeps working).
3. Tokens are write-only from the UI's perspective: settings rows expose
   `has_key`, never the value.
4. Logs must never carry tokens or secrets; coordinator/bridge logs carry
   lengths and booleans only.
5. **The secret file is never half-written or overwritten blind.** Flushes go
   to a `.json.partial` sibling and are renamed into place (`0600` on Unix); a
   damaged file is moved aside as `*.corrupt.json`; and if an existing file
   could not be read, every write is refused instead of replacing keys the
   store never saw (`infrastructure/keyring.rs` tests).

## 3. Why the client secret being public is acceptable — and still rotated

For native/OSS apps the client secret only authenticates *the application*
to the provider, not the user. Worst case of exposure is impersonating the
app's registration (phishing look-alikes, rate-limit abuse on its quota).
The user's account stays protected by their own token + AniList auth.

Rotation procedure (maintainers): delete & recreate the API client on
anilist.co/settings/developer → update your local
`anilist.client-secret` file → done. Users are unaffected.

## 4. If you find a leaked credential

Open a minimal issue referencing this file (no value), or contact the
maintainer privately; rotate first, commit explanations after.
