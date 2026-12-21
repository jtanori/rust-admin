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
the sandbox unless `FORCE=1`); on `main`, `.github/workflows/sandbox-vendor.yml`
runs it in CI to keep the `sandbox-vendor` branch current (push to `main` /
`workflow_dispatch`).

Full write-up, evidence, and workarounds: [`docs/src/recipes/agent-sandbox-toolchain.md`](docs/src/recipes/agent-sandbox-toolchain.md).

### Fresh-sandbox baseline (measured 2026-12-15, Debian 12, 2 vCPU, 4 GB)

* **Installed:** `gcc`/`g++`/`make`, `node` 22, `npm`, `python3`, `git`, `gh`, `jq`. `sudo` is NOPASSWD.
* **NOT installed:** `rustc`, `cargo`, `rustup`, `trunk`, `clang`, `lld`, `mold`, `pkg-config`, `cmake`, `docker`, `psql`, `sqlite3`, Chromium/Playwright. The platform prompt that claims these are available is wrong — but a self-contained Chromium **is** reachable from npm, see the browser bullet below and the recipe's §2.10.
* **Network allowlist (only these hosts work):** `github.com`, `codeload.github.com`, `api.github.com`, `registry.npmjs.org`, `pypi.org`.
* **Blocked:** `sh.rustup.rs`, `static.rust-lang.org`, `crates.io`, `index.crates.io`, `static.crates.io`, `deb.debian.org` (so `apt-get` fails), and GitHub **release asset** downloads (`release-assets.githubusercontent.com`). `git clone https://github.com/...` and the GitHub API do work.
* `tailwind.css` / demo assets: `cd examples/crm-demo && npm ci` works (npm registry is allowed).

### Other languages and prebuilt tools (the allowlist is enough)

* **Browser (UI checks):** `eval "$(./scripts/sandbox_browser.sh --env)"` provisions a headless Chromium from npm (`@sparticuz/chromium` ships the binary plus the NSS/NSPR libs it needs) and exports `LD_LIBRARY_PATH` + `CHROMIUM_PATH`; drive it with `puppeteer-core`. `apt` and `playwright install` stay blocked. Recipe, verified version, false-negative traps and limits: [`docs/src/recipes/agent-sandbox-toolchain.md`](docs/src/recipes/agent-sandbox-toolchain.md) §2.10.
* **C/C++:** `gcc`/`g++`/`make` are preinstalled. No `clang`/`lld`/`cmake` via apt, but `pip install ziglang cmake ninja` gives Zig 0.17 (full `zig cc` / `zig c++` cross-compiler, incl. `-target wasm32-freestanding`) plus CMake 4.5 and Ninja 1.13 in a venv. The `zig` binary lives at `<venv>/lib/python*/site-packages/ziglang/zig`; use `python -m ziglang cc ...`.
* **Rust-written tools without a Rust compiler:** install from PyPI (`ruff`, `uv`, `maturin`, `cryptography`, `pydantic-core`, `polars`, `tokenizers`) or npm (`esbuild`, `@biomejs/biome`, `@swc/core`, `lightningcss`).
* **Cargo deps:** `path = ...` works; `git = "https://github.com/..."` works **only if the crate (and its transitive graph) has no crates.io dependencies** (Cargo still resolves the whole graph against crates.io). Verified with `cfg-if`; `serde` from git fails on resolution.

### What works vs. what cannot work here

| Task | Status in sandbox |
| :--- | :--- |
| `cargo fmt --all --check` | ✅ real rustfmt (also syntax-checks every `.rs`) |
| Dep-free Cargo project: `cargo new/build/test/clippy`, `rustc file.rs` | ✅ native and `--target wasm32-unknown-unknown` |
| `cargo metadata --no-deps --offline` | ✅ |
| `cargo check/test/clippy --workspace` | ✅ **once the bootstrap has fetched `origin/sandbox-vendor`** (it exists on `main`; see below) — run the bootstrap, then add `--offline`. Without the branch ❌: `Cargo.lock` needs 336 crates from crates.io → `SSL connect error`. |
| `trunk build` / `trunk serve`, `mdbook build docs`, `cargo nextest` | ✅ with the branch (`bin.tar.gz` supplies `trunk` 0.22.2, `wasm-bindgen` 0.2.130, `wasm-bindgen-test-runner`, `mdbook` 0.5.4, `cargo-nextest` 0.9.152); otherwise ❌ — not installable here (crates.io + GitHub releases blocked) |
| Look at a rendered page / verify UI behaviour | ✅ via npm: `eval "$(./scripts/sandbox_browser.sh --env)"` provisions Chromium 158 + `puppeteer-core` (~76 MB download / ~320 MB on disk in `/tmp`, not persisted; ~8 s cold, ~0 s warm). Not available in CI — no browser job exists. |
| `scripts/verify.sh` (the acceptance gate) | ✅ **in-sandbox, offline**, after the bootstrap fetched `sandbox-vendor` (`CARGO_NET_OFFLINE=true ./scripts/verify.sh`): fmt → clippy → test → wasm32 check → shell scripts (syntax + `sandbox_browser.sh` refusals, `scripts/check_scripts.sh`) → `mdbook build docs` (mdbook is skipped with a note if not on `PATH`). CI (`.github/workflows/ci.yml`) also runs it on `ubuntu-latest`, plus a dedicated `mdbook build` job. |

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
  `wasm-bindgen-test-runner` (same release), `mdbook`, `cargo-nextest`. Then
  `trunk build`, `cargo nextest`, `mdbook build` work.
* `Cargo.lock.sha256` is compared with the local lock; a mismatch prints a
  warning (the branch is stale — artifacts were built for another lockfile).

The branch is produced **outside** the sandbox by
`scripts/provision_sandbox_vendor.sh` (host with open network) — and on `main`
automatically by `.github/workflows/sandbox-vendor.yml` (push to `main` that
touches `Cargo.lock` / the scripts, or manual `workflow_dispatch`). The
workflow installs the pinned tools with `taiki-e/install-action@v2`, runs the
provisioner with `SKIP_IF_UNCHANGED=1`/`REQUIRE_BINS=1`, then re-installs the
published branch in a simulated sandbox and runs `cargo check --workspace
--offline --locked`. As checked 2026-12-17, `sandbox-vendor` tip `a76f7eb`
(published by successful workflow run 49753265698 from `main` @ `a35be4c`)
had a `Cargo.lock.sha256` matching this checkout (`9994440a08e7…`). It serves
`vendor.tar.gz` (49.6 MB, 319 crates), `bin.tar.gz` (39.2 MB, all five
add-on tools), `cargo-vendor-config.toml`, `sha256sum.txt` and
`Cargo.lock.sha256`. The branch does **not** contain `rustc`/`cargo`; the
bootstrap installs those from npm, then uses the branch for vendored crates and
add-on binaries. If the branch is missing the bootstrap says so and nothing
else changes. Note: vendoring is pinned to `Cargo.lock` — if you edit
dependencies, the pairing is invalid and you are back to needing CI (or a
`workflow_dispatch` of `sandbox-vendor` once the change is on `main`). Full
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
* The install lives in `~/.rust-<version>` (override with `RUST_PREFIX=...`) — **outside the repo, so it is not persisted between sandbox sessions.** Bootstrap at the start of each session (~30 s, re-downloads ~250 MB). The `eval`-printed `PATH` applies only to its current shell: run it from the repo root in every new terminal/shell, or for the current npm fallback use `export PATH="$HOME/.rust-1.99.0/bin:$PATH"`. If you installed with a custom `RUST_PREFIX`, set it again in the new shell before adding it to `PATH`, e.g. `export RUST_PREFIX=/tmp/rust; export PATH="$RUST_PREFIX/bin:$PATH"`. The installed files remain available across shells within the same sandbox session.
* Last verified baseline (2026-12-17): `sandbox-vendor` tip `a76f7eb` matched the lockfile; `CARGO_NET_OFFLINE=true ./scripts/verify.sh` and the phase-0 audit's extra metadata/workspace check passed, with `cargo fmt --all --check` clean (0 hunks). If fmt reports hunks after an edit, investigate them as part of that change.

## PR and review scope discipline

Every PR must stay bound to the acceptance criteria of its linked issue (see
`.github/PULL_REQUEST_TEMPLATE.md`).

* Before coding, read the linked issue's checkboxes and write down the declared
  in-scope files/areas in the PR body.
* Triage every review finding into one of three buckets:
  1. **In-scope defect** — fix in this PR.
  2. **Regression caused by this PR** — fix in this PR.
  3. **Out-of-scope or pre-existing outside the linked issue scope** — open/link
     a follow-up issue and defer it. Do not expand the PR to fix it here.
     Pre-existing defects that the linked issue requires fixing remain in
     scope and must not be deferred.
* After **2 review/fix rounds**, pause and do a maintainer scope review instead
  of continuing round-by-round hardening. Only fix in-scope defects or PR
  regressions after that point.
* Avoid touching shared infrastructure (preferences/i18n/grid replay machinery,
  storage migrations, cross-tab preference merge/rebase logic, etc.) unless the
  linked issue explicitly requires it or the change is necessary for in-scope
  work or a PR regression (including required translation-catalog updates).
  When such a change is necessary, keep it minimal, isolated, and tested.
* Before each push, compare the changed files against the declared scope. If
  unrelated areas appeared, split them into a separate issue/PR.
* Keep one issue per PR; no opportunistic refactors or speculative hardening.
* In PR review replies, record the disposition of every finding
  (fixed / deferred to follow-up issue / rejected with rationale) rather than
  silently chasing or ignoring it.
