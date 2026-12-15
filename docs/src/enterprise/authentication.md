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

`admin_axum::session_cors(["http://127.0.0.1:8080"])` builds that explicit layer
for a split-origin session deployment: it echoes only the listed origins
(never a wildcard or a reflected arbitrary origin), allows credentials, the
methods the admin UI uses, and the `content-type` / `x-admin-role` /
`x-simulate-error` headers.

`admin-ui::AdminClient`, `admin-rest::RestDataProvider` (`.with_credentials(true)`
or a reactive `.with_credentials_signal(...)`), and the SSE helpers in
`admin-leptos` (`LiveFeed` and `use_realtime_sync`) all send credentials
(`credentials: include` / `withCredentials: true`), so CRUD, control-plane and
SSE calls all carry the `HttpOnly` cookie from a split origin.

One current limit remains: `/api/events/live-stream` checks the session cookie
when the stream opens, not on each subsequent broadcast event (the stream ends
when the client disconnects or the session expires on a new connection).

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

By default the CRM demo starts `crm-server` in development-header mode so the
role switcher in the command palette keeps working. `/api/_admin/setup` returns
`"mode": "development-header"`, and the setup wizard says there is no user store
to create an administrator in instead of showing a form that would fail.

### Running the demo in session mode

Set `ADMIN_SESSION_SECRET` (at least 32 bytes) when starting the backend:

```bash
ADMIN_SESSION_SECRET='correct horse battery staple 42 bytes!!' cargo run --release -p crm-server
```

`crm-server` then calls `AdminAxumRouter::secure_auth(secret)` (fail-closed: a
shorter secret panics at start) and installs a `session_cors` allowlist for the
trunk demo origin, overridable with `ADMIN_CORS_ORIGINS`:

```bash
ADMIN_SESSION_SECRET='…' ADMIN_CORS_ORIGINS='http://127.0.0.1:8080,http://localhost:8080'   cargo run --release -p crm-server
```

The startup banner prints the active auth mode and allowed origins. On the
frontend, `crm-demo` discovers the mode at boot:

* `GET /api/_admin/auth/status` answers with a session-mode body → the demo
  shows the real email/password form (`admin-ui::SessionAuthScreen`). With no
  users it POSTs `/api/_admin/auth/bootstrap` to create the first admin;
  afterwards it POSTs `/api/_admin/auth/login`.
* `404` (auth routes not mounted) → development-header mode, demo personas as
  before.

In session mode the demo turns on `credentials: include` for `RestDataProvider`,
hides the client-side role switcher (the server ignores `x-admin-role`), opens
the SSE stream only after sign-in, and calls `POST /api/_admin/auth/logout` on
sign-out. The `/settings` panel shows the server's auth mode and the signed-in
role.

An optional same-origin alternative is documented in
`examples/crm-demo/Trunk.toml`: uncomment the `[[proxy]]` block to serve the API
under `http://127.0.0.1:8080/api/*`, which removes the cross-origin hop entirely,
and point the demo's `API_BASE` at the proxy path.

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
* `session_cors` echoes only listed origins with credentials; an unlisted origin and an empty allowlist get no `Access-Control-Allow-Origin`

`crates/admin-auth/src/lib.rs` covers:

* demotion applies to the next request
* disabling an account invalidates its session
