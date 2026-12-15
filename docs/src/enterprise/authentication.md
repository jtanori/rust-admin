# Authentication & sessions

Most admin templates decide permissions from a request header the browser
controls. Rust-Admin does not: authorization is resolved from a server-side
session, and the role header is ignored whenever session auth is on.

## Two modes

`admin-axum` builds a router with one of two auth modes.

| Mode | Role source | Use |
| :--- | :--- | :--- |
| `AuthMode::DevelopmentHeader` (default) | `x-admin-role` request header | the demo, single-user prototyping, documentation |
| `AuthMode::Session` | the signed session cookie | anything with real users |

```rust,ignore
use admin_axum::AdminAxumRouter;

// Development: the demo server does this. The header is trusted by design.
let app = AdminAxumRouter::new().into_router();

// Session mode: the header no longer authorizes anything.
// `secure_auth` panics if the secret is shorter than 32 bytes (fail closed).
let app = AdminAxumRouter::new()
    .secure_auth(session_secret)
    .into_router();

// Or pass a pre-built `AuthService`, or generate an ephemeral key on start:
let app = AdminAxumRouter::new().with_auth_service(auth_service).into_router();
let app = AdminAxumRouter::new().secure_auth_ephemeral().into_router();
```

In session mode the default CORS layer is same-origin (`CorsLayer::new()`), so
session cookies are not exposed to untrusted origins; call `.with_cors(...)` to
allow an explicit frontend origin (with `.allow_credentials(true)` and a
compatible cookie `SameSite` policy). In development mode the default is
`CorsLayer::very_permissive()` so a separate local dev port can send cookies.

`admin-ui::AdminClient` and the SSE helpers in `admin-leptos` (`LiveFeed` and
`use_realtime_sync`) both send credentials (`credentials: include` /
`withCredentials: true`). Note two current limits:

* `admin-rest` CRUD requests do not yet set `credentials: include` (tracked in
  issue #3), so split-origin session deployments only cover control-plane calls
  and SSE until that lands.
* `/api/events/live-stream` checks the session cookie when the stream opens,
  not on each subsequent broadcast event.

In session mode every request resolves the cookie to a user id, then re-reads
the user from the store. Disabling an account or demoting a role takes effect on
the **next** request — there is no cached claim to wait out.

## Passwords

`admin-auth` hashes with Argon2id (`argon2` 0.5) and stores a PHC string, so the
salt and parameters travel with the hash. Verification happens server-side only;
the hash never serializes to the client (`Debug` output is redacted).

Minimum length is 8 characters. A passphrase is fine: there is no character-class
rule, because length is what matters for Argon2id.

## Sessions

A session token is `base64url(payload).base64url(HMAC-SHA256(payload))`. The
cookie is:

```
ra_session=<token>; HttpOnly; SameSite=Lax; Path=/
```

`HttpOnly` means the WASM client cannot read the token — it sends cookies with
`credentials: include` and lets the browser attach them. `SameSite=Lax` blocks
cross-site form posts while keeping normal navigation working.

Expiry is checked on every request against an injectable clock, so tests can
assert the behaviour without sleeping. Calling `logout` clears the session
cookie.

## First-run bootstrap

`POST /api/_admin/auth/bootstrap` creates the first administrator and signs them
in. It succeeds **once**:

* first call → `201 Created`, user + `expires_in_secs`, session cookie set
* second call → `409 Conflict`

`GET /api/_admin/auth/status` reports `setup_required` without exposing whether
any particular email exists.

```bash
curl -s -X POST http://127.0.0.1:3000/api/_admin/auth/bootstrap \
  -H 'content-type: application/json' \
  -d '{"email":"ada@example.com","name":"Ada","password":"correct horse battery"}'
```

## Roles

The RBAC matrix is one predicate set, used by the UI and enforced by handlers:

| Role | read | create | edit | delete | audit |
| :--- | :---: | :---: | :---: | :---: | :---: |
| `Admin` | ✓ | ✓ | ✓ | ✓ | ✓ |
| `Editor` | ✓ | ✓ | ✓ | — | — |
| `Viewer` | ✓ | — | — | — | — |

`Role::can_*` is the only definition; the setup wizard renders its table from the
same methods the guards call, so documentation cannot drift from enforcement.

## What the demo does

The CRM demo starts `crm-server` in development-header mode so the role switcher
in the command palette keeps working. The audit package reports this honestly:
the demo is **not** an example of session authentication. `/api/_admin/setup`
returns `"mode": "development-header"`, and the setup wizard tells you that
there is no user store to create an administrator in, instead of showing a form
that would fail.

## Tests

`crates/admin-axum/src/lib.rs` covers:

* anonymous request → `401`
* `x-admin-role: Admin` ignored in session mode
* second bootstrap → `409`
* wrong password → `401`
* viewer delete → `403`
* `secure_auth` panics on a secret shorter than 32 bytes
* `/api/_admin/connections` and `/api/events/live-stream` require authentication in session mode (and `Admin` for connections)
* CORS defaults are `very_permissive` in development mode and same-origin in session mode

`crates/admin-auth/src/lib.rs` covers:

* demotion applies to the next request
* disabling an account invalidates its session
