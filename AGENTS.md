# AGENTS.md — notes for coding agents working in this repository

## This sandbox can run Rust — but Rust is not preinstalled and crates.io is blocked

Do **not** conclude "Rust isn't available here" or try `rustup`/`apt`. Install a
working toolchain from npm in ~30 seconds:

```bash
eval "$(./scripts/bootstrap_rust_npm.sh --env)"   # Rust 1.99.0 + wasm32 + rustfmt + clippy
rustc --version && cargo --version
```

**The script is restricted-environment-only and self-gating:** it probes
crates.io first. In the sandbox (blocked) it proceeds; on a normal dev machine
or CI (reachable) it prints "normal environment detected" and exits 0 without
changing anything — there, use `rustup` + `cargo` as usual. Override with
`--restricted` / `--no-restricted` or `RUST_ADMIN_RESTRICTED=1|0`. The host-side
`scripts/provision_sandbox_vendor.sh` has the inverse guard (refuses to run in
the sandbox unless `FORCE=1`).

Full write-up, evidence, and workarounds: [`docs/src/recipes/agent-sandbox-toolchain.md`](docs/src/recipes/agent-sandbox-toolchain.md).

### Environment facts (measured 2026-12-15, Debian 12, 2 vCPU, 4 GB)

* **Installed:** `gcc`/`g++`/`make`, `node` 22, `npm`, `python3`, `git`, `gh`, `jq`. `sudo` is NOPASSWD.
* **NOT installed:** `rustc`, `cargo`, `rustup`, `trunk`, `clang`, `lld`, `mold`, `pkg-config`, `cmake`, `docker`, `psql`, `sqlite3`, Chromium/Playwright. The platform prompt that claims these are available is wrong.
* **Network allowlist (only these hosts work):** `github.com`, `codeload.github.com`, `api.github.com`, `registry.npmjs.org`, `pypi.org`.
* **Blocked:** `sh.rustup.rs`, `static.rust-lang.org`, `crates.io`, `index.crates.io`, `static.crates.io`, `deb.debian.org` (so `apt-get` fails), and GitHub **release asset** downloads (`release-assets.githubusercontent.com`). `git clone https://github.com/...` and the GitHub API do work.
* `tailwind.css` / demo assets: `cd examples/crm-demo && npm ci` works (npm registry is allowed).

### Other languages and prebuilt tools (the allowlist is enough)

* **C/C++:** `gcc`/`g++`/`make` are preinstalled. No `clang`/`lld`/`cmake` via apt, but `pip install ziglang cmake ninja` gives Zig 0.17 (full `zig cc` / `zig c++` cross-compiler, incl. `-target wasm32-freestanding`) plus CMake 4.5 and Ninja 1.13 in a venv. The `zig` binary lives at `<venv>/lib/python*/site-packages/ziglang/zig`; use `python -m ziglang cc ...`.
* **Rust-written tools without a Rust compiler:** install from PyPI (`ruff`, `uv`, `maturin`, `cryptography`, `pydantic-core`, `polars`, `tokenizers`) or npm (`esbuild`, `@biomejs/biome`, `@swc/core`, `lightningcss`).
* **Cargo deps:** `path = ...` works; `git = "https://github.com/..."` works **only if the crate (and its transitive graph) has no crates.io dependencies** (Cargo still resolves the whole graph against crates.io). Verified with `cfg-if`; `serde` from git fails on resolution.

### What works vs. what cannot work here

| Task | Status in sandbox |
| :--- | :--- |
| `cargo fmt --all --check` | ✅ real rustfmt (also syntax-checks every `.rs`) |
| Dep-free Cargo project: `cargo new/build/test/clippy`, `rustc file.rs` | ✅ native and `--target wasm32-unknown-unknown` |
| `cargo metadata --no-deps --offline` | ✅ |
| `cargo check/test/clippy --workspace` | ⚠️ works **only if** the repo has a `sandbox-vendor` branch (see below). Otherwise ❌: `Cargo.lock` needs 336 crates from crates.io → `SSL connect error`. |
| `trunk build` / `trunk serve` | ⚠️ works only with the `sandbox-vendor` branch (`bin.tar.gz` supplies `trunk`); otherwise ❌ — trunk is not installable (crates.io + GitHub releases blocked) |
| `scripts/verify.sh` (the acceptance gate) | ❌/⚠️ cannot run end-to-end without vendored sources; CI (`.github/workflows/ci.yml`) runs it on `ubuntu-latest` |

### Vendored crates and prebuilt tools (optional `sandbox-vendor` branch)

If `origin/sandbox-vendor` exists, `scripts/bootstrap_rust_npm.sh` (run it with
`--env`) fetches it over git (git over github.com is allowed), verifies
`sha256sum.txt`, and:

* `vendor.tar.gz` → `~/.cargo-vendor-<hash(Cargo.lock)>/vendor` + a managed
  source-replacement block in `~/.cargo/config.toml` (repo stays clean). With
  `cargo-vendor-config.toml` (the `cargo vendor` output) it mirrors every source
  mapping, including `git+https` ones. Then `cargo check/test/clippy --workspace
  --offline` work.
* `bin.tar.gz` → `$PREFIX/bin` (next to `rustc`): prebuilt `trunk`,
  `wasm-bindgen` (must equal the crate version in `Cargo.lock`, 0.2.130),
  `mdbook`, `cargo-nextest`. Then `trunk build`, `mdbook build` work.

Created **outside** the sandbox by `scripts/provision_sandbox_vendor.sh` (on a
host with open network). If the branch is missing the script says so and nothing
else changes. Note: vendoring is pinned to `Cargo.lock` — if you edit
dependencies, the pairing is invalid and you are back to needing CI. Full
protocol and caveats: `docs/src/recipes/agent-sandbox-toolchain.md` §2.9.

**Do not claim a check passed if it couldn't run.** If you changed code that
needs compilation against third-party crates, say "not verified locally;
crates.io is blocked in this sandbox — CI will run it," and use
`cargo fmt --all --check` + careful review as your local evidence.

### The one non-obvious fix

`npm pack` strips executable bits (all files become 0644), so after installing
the `@toolchain-bin/*` component tarballs, `rust-lld`/`wasm-ld` under
`lib/rustlib/<host>/bin/` are not executable and wasm32 links fail with
`could not exec the linker rust-lld: Permission denied`. The bootstrap script
runs `find "$PREFIX/lib/rustlib" -type f -path '*/bin/*' -exec chmod +x {} +`
for you; do the same if you install by hand.

### Caveats when using the npm toolchain

* The repo pins Rust **1.99.1** in `rust-toolchain.toml`; npm publishes **1.99.0**. The script auto-falls back. `cargo` here is a direct binary (no rustup shim), so it will not try to download the pinned version.
* The install lives in `~/.rust-<version>` (override with `RUST_PREFIX=...`) — **outside the repo, so it is not persisted between sandbox sessions.** Re-run the bootstrap at the start of each session (~30 s, re-downloads ~250 MB); within a session it persists across tool calls.
* Known baseline: `cargo fmt --all --check` currently reports 12 hunks in 6 files (`admin-core/{i18n,query_dsl,schema,theme}.rs`, `admin-ui/{lib,visual_filter}.rs`) — pre-existing on this branch, not caused by you.
