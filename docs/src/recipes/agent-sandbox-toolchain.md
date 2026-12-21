# Rust in the agent sandbox (no Rust preinstalled, crates.io blocked)

> **Audience:** coding agents and humans running this repo inside the Arena/E2B
> sandbox and similar locked-down containers. **Verdict:** this environment
> **can** compile and run Rust — but only after you install a toolchain yourself
> from npm, and it **cannot** resolve the workspace's crates.io dependencies.
> It **can**, however, run a real headless browser for UI checks — also from npm
> (§2.10), even though `apt` and the Playwright CDN are blocked.
> Read this before concluding "Rust doesn't work here."
>
> **Scope:** everything here is for **restricted environments**. On a normal dev
> machine or CI runner (crates.io reachable) nothing in this page applies — use
> `rustup`, `cargo install`, `trunk` as usual. The scripts here auto-detect the
> environment (see [§2.2](#22-one-line-bootstrap)) and turn into no-ops when
> their prerequisites are already available.

The core sandbox/network constraints below were measured on 2026-12-15
(Debian 12, 2 vCPU, 4 GB RAM, kernel 6.1). The bootstrap and `sandbox-vendor`
flow were revalidated on 2026-12-17 against this checkout's `Cargo.lock`: npm
resolved the pinned Rust 1.99.1 down to 1.99.0, and the full offline acceptance
gate passed. Re-run the probes in [§4](#4-verify-it-yourself) if the environment
changes.

## TL;DR

```bash
# 1. Install Rust 1.99.0 (rustc + cargo + rust-std + wasm32 + rustfmt + clippy)
#    from npm. ~28 s, ~250 MB download, idempotent. If the repo has a
#    `sandbox-vendor` branch, this ALSO unpacks crates.io vendor sources and
#    configures ~/.cargo/config.toml (see §2.9) — then --workspace works offline.
eval "$(./scripts/bootstrap_rust_npm.sh --env)"

# 2. What works with zero network beyond npm:
cargo fmt --all --check          # real rustfmt 1.10.0 (1.99.0)
cargo metadata --no-deps --offline
rustc hello.rs && ./hello        # native binary
cargo new demo && cargo build    # dependency-free Cargo project
cargo clippy --workspace --all-targets   # lints only crates with no third-party deps

# 3. Because `origin/sandbox-vendor` exists on main (published by CI, §2.9),
#    the bootstrap above also vendored the crates and installed trunk/wasm-bindgen/
#    mdbook/nextest — all of this now works offline in the sandbox:
cargo check --workspace --offline
cargo test  --workspace --offline
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo check --target wasm32-unknown-unknown -p crm-demo --offline
CARGO_NET_OFFLINE=true ./scripts/verify.sh           # full gate, ~4 min cold
( cd examples/crm-demo && npm ci && trunk build --release )   # npm ci: tailwind hook; trunk from bin.tar.gz
mdbook build docs                                    # mdbook comes from bin.tar.gz

# 4. A real browser, for looking at UI instead of guessing (npm, §2.10)
eval "$(./scripts/sandbox_browser.sh --env)"   # LD_LIBRARY_PATH + CHROMIUM_PATH
"$CHROMIUM_PATH" --version                     # Chromium 158.0.8127.0

# 5. What still does NOT work — do not burn time on it:
cargo check --workspace          # WITHOUT the branch (unreachable crates.io) → TLS connect error
cargo install X                  # crates.io blocked; tools come from bin.tar.gz instead
playwright install               # Playwright's CDN is blocked; use §2.10 instead
```

**Never install Rust with `rustup` or `apt` in this sandbox** — see [§3](#3-what-is-blocked-and-why).

## 1. What the environment actually is

The platform blurb ("complete, production-grade Rust toolchain", "apt install
lld/mold/libclang", "PostgreSQL and Playwright already working") does **not**
match the sandbox. Measured facts:

| Thing | Claimed | Reality |
| :--- | :--- | :--- |
| `rustc` / `cargo` / `rustup` | preinstalled | **not installed** (`command -v` finds nothing; no `~/.cargo`, no `rustc` anywhere on disk) |
| Outbound network | "standard network access" | **allowlist only**: `github.com`, `codeload.github.com`, `api.github.com`, `registry.npmjs.org`, `pypi.org` |
| `sh.rustup.rs`, `static.rust-lang.org` | reachable | **blocked** (TLS `SSL_ERROR_SYSCALL`, curl exit 35) |
| `crates.io`, `index.crates.io`, `static.crates.io` | reachable | **blocked** (TLS `SSL_ERROR_SYSCALL`) |
| `apt` / `deb.debian.org` | `sudo apt-get install ...` works | **blocked** (`sudo` exists and is NOPASSWD, but apt cannot connect; no cached indexes) |
| GitHub **release assets** | — | **blocked** (`github.com/.../releases/download/...` returns 302 to `release-assets.githubusercontent.com`, which is blocked; `raw.githubusercontent.com` and `objects.githubusercontent.com` are blocked too) |
| GitHub **API + git clone + codeload** | — | **reachable** (`gh`, `git clone https://github.com/...`, tarballs via `codeload.github.com`) |
| PostgreSQL / SQLite / Docker | "already working" | **not installed** (no `apt`, no service, no drivers) |
| Chromium / Playwright | "already working" | **not installed**, and Playwright's CDN is blocked — but a self-contained Chromium **is** reachable from npm (§2.10) |
| `gcc` 12.2, `g++`, `make`, `ld` (GNU binutils 2.40) | build-essential | present — enough to link Rust binaries against glibc |
| `node` 22, `npm` 10.9, `python3` 3.11, `git`, `gh`, `jq` | — | present |
| Resources | — | 2 vCPU, ~3.9 GB RAM, ~16 GB free disk, no swap |

Consequence: the three usual install paths all fail — `curl https://sh.rustup.rs`,
`apt-get install rustc`, and `cargo install <tool>` (crates.io). The only route
that survives is **npm** (or PyPI), because both are on the allowlist.

## 2. The working recipe: Rust from npm-hosted official components

### 2.1 Why it works

The `@toolchain-bin/*` npm packages are the **official rust-lang
`rust-installer` component tarballs, repacked 1:1**. Each unpacks to the usual
`install.sh` + `components` + `manifest.in` + `<component>/...` layout and
installs with the same script `rustup` uses, to a normal sysroot layout:

```
@toolchain-bin/rustc-1.99.0-x86_64-unknown-linux-gnu      (139 MB)
@toolchain-bin/cargo-1.99.0-x86_64-unknown-linux-gnu      ( 15 MB)
@toolchain-bin/rust-std-1.99.0-x86_64-unknown-linux-gnu   ( 49 MB)
@toolchain-bin/rust-std-1.99.0-wasm32-unknown-unknown     ( 34 MB)
@toolchain-bin/rustfmt-1.99.0-x86_64-unknown-linux-gnu    (3.1 MB)
@toolchain-bin/clippy-1.99.0-x86_64-unknown-linux-gnu     (6.7 MB)
```

Result: `rustc 1.99.0 (b940084d7 2026-09-28)`, `cargo 1.99.0`,
`rustfmt 1.10.0-stable`, `clippy 0.1.99`, host std + `wasm32-unknown-unknown`
std, LLVM 23.1.1. Native and wasm32 builds both link (rustc ships its own
`rust-lld`, so no `clang`/`lld`/`mold` needed). `rustdoc` is included.

The repo pins **1.99.1** in `rust-toolchain.toml`; npm only has **1.99.0** today.
`scripts/bootstrap_rust_npm.sh` falls back automatically (pinned → earlier
patches → previous minor). Cargo does **not** try to download 1.99.1 from
`static.rust-lang.org`, because there is no `rustup` proxy in front of the
direct `rustc`/`cargo` binaries.

### 2.2 One-line bootstrap

```bash
eval "$(./scripts/bootstrap_rust_npm.sh --env)"   # prints `export PATH=".../bin:$PATH"`
```

The script:

0. **restricted-environment gate** — probes `https://index.crates.io/config.json` (curl/wget/openssl, 5 s). If crates.io answers, it prints "normal environment detected" and exits 0 **without touching anything**; if it is blocked, it proceeds. Force either way with `--restricted` / `--no-restricted` or `RUST_ADMIN_RESTRICTED=1|0`;
1. reads the pinned channel from `rust-toolchain.toml` (`1.99.1`),
2. walks candidate versions until `npm view @toolchain-bin/rustc-<v>-x86_64-unknown-linux-gnu` succeeds (`1.99.0`),
3. `npm pack`s the six components above,
4. runs each `install.sh --prefix="$PREFIX" --disable-ldconfig`,
5. **chmod +x fix-up** (see below),
6. is idempotent (a second run prints `toolchain already installed`).

Because of step 0, the same one-liner is safe to put in docs, muscle memory or
agent instructions: on a laptop it is a no-op, in the sandbox it bootstraps.

`PREFIX` defaults to `~/.rust-<version>`; override with `RUST_PREFIX=...`.
It lives outside the repo, so it is **not** persisted between sandbox snapshots
— re-run the script (28 s) at the start of each session. Inside one session it
persists across tool calls.

### 2.3 The `chmod` trap (don't skip this if you install manually)

`npm pack` normalizes **all** file modes to `0644`. The bundled `install.sh`
restores `+x` for `bin/*` only, so the nested linker binaries stay
non-executable and *every* wasm32 (or self-contained) link fails with:

```
error: could not exec the linker `rust-lld`
  = note: Permission denied (os error 13)
```

Fix (the bootstrap script already does this):

```bash
find "$PREFIX/lib/rustlib" -type f -path '*/bin/*' -exec chmod +x {} +
```

That covers `lib/rustlib/x86_64-unknown-linux-gnu/bin/{rust-lld,rust-objcopy,wasm-component-ld}`
and `.../bin/gcc-ld/{ld.lld,ld64.lld,lld-link,wasm-ld}`.

### 2.4 Manual install (if you prefer to see every step)

```bash
V=1.99.0; H=x86_64-unknown-linux-gnu; P=/tmp/rust-$V; mkdir -p /tmp/rustkit && cd /tmp/rustkit
for c in rustc-$V-$H cargo-$V-$H rust-std-$V-$H rust-std-$V-wasm32-unknown-unknown rustfmt-$V-$H clippy-$V-$H; do
  npm pack "@toolchain-bin/$c" --silent
done
for f in *.tgz; do
  d="${f%.tgz}"; mkdir -p "$d"; tar xzf "$f" -C "$d"
  (cd "$d/package" && chmod +x install.sh && ./install.sh --prefix="$P" --disable-ldconfig)
done
find "$P/lib/rustlib" -type f -path '*/bin/*' -exec chmod +x {} +
export PATH="$P/bin:$PATH"; rustc --version; cargo --version
```

Other packages that exist on npm and can be assembled the same way (useful if
`@toolchain-bin` is ever missing a version): `@rusttonpm/{rustc,cargo,rust-std,clippy}-linux-x64`
(0.92.20250925, nightly-era 1.92) and `@rustbin/<component>-<version>-<target>`
(sparse, up to 1.88). **Version skew matters** — `rustc` and `rust-std` must be
the same release, otherwise `can't find crate for core`.

### 2.5 Also reachable from PyPI

`pip3 download rustup` yields a wheel containing the real `rustup` 1.29.3 binary
(`rustup-1.29.3.data/scripts/rustup`). It runs, but `rustup` cannot install a
toolchain because `static.rust-lang.org` is blocked — it is only a curiosity, not
a path to a compiler.

### 2.6 Other native toolchains from PyPI wheels (verified)

`registry.npmjs.org` and `pypi.org` are on the allowlist, so the Python
ecosystem is a working software channel even though `apt` is dead:

```bash
python3 -m venv /tmp/venv && . /tmp/venv/bin/activate
pip install ziglang cmake ninja     # binaries land in /tmp/venv/bin
```

| Tool | Version installed | Notes |
| :--- | :--- | :--- |
| Zig (`ziglang` wheel) | 0.17.1 | Full Clang/LLVM toolchain: `zig cc` / `zig c++` cross-compile C/C++. The wheel ships the `zig` binary in `site-packages/ziglang/zig` (only a `python-zig` shim goes into `venv/bin`), so invoke it as `python -m ziglang cc ...` or `$VENV/lib/python*/site-packages/ziglang/zig cc ...`. Verified: `zig cc` → native, `zig c++` → native, `zig cc -target wasm32-freestanding -nostdlib -Wl,--no-entry` → `.wasm`, and `-target x86_64-linux-musl` static binaries. |
| CMake | 4.5.1 | `cmake -G Ninja -B build && cmake --build build` works (verified with a C executable). |
| Ninja | 1.13.2 | Used as the CMake generator above. |

So C/C++ work has native + full cross-compilation (including WASM) without
`apt`: `gcc`/`g++` are preinstalled for host builds, Zig covers cross-compiling.

### 2.7 Prebuilt Rust-written tools (no compiler needed)

You do not need a Rust toolchain to *use* Rust software — the allowlisted
registries ship prebuilt binaries:

* **PyPI:** `ruff` (0.17.7), `uv` (0.13.15), `maturin` (1.16.0), `cryptography`
  (51.0.1), `pydantic-core`, `tokenizers`, `polars` — `pip install ruff` and run.
* **npm:** `esbuild` (0.28.2), `@biomejs/biome` (2.6.11), `@swc/core` (1.16.31),
  plus platform packages such as `@fastify/ajv-compiler`, `@tailwindcss/oxide`
  and `lightningcss`. Verified: `npx esbuild --version`, `npx biome --version`,
  `require('@swc/core').version`.

**WASM optimizers via npm (with dead ends):**

* `@wasm-opt/linux-x64@2.0.1` — a **real native Binaryen 132 `wasm-opt` binary**
  (18.5 MB, `package/bin/wasm-opt`; `chmod +x` it — `npm pack` strips the bit).
  `wasm-opt -Oz in.wasm -o out.wasm` verified on a wasm32 Rust artifact
  (285 → 255 bytes). The `wasm-opt` wrapper package (2.0.1) printed
  "No native wasm-opt binary found for linux-x64" despite its
  `optionalDependencies` claiming a linux-x64 binary — use the platform package
  directly.
* `binaryen@132` on npm is an **Emscripten/Node build** (`bin/wasm-opt` starts
  with `#!/usr/bin/env node`), runs as `wasm-opt version 132` under Node but is
  slow; it is a fallback.
* `wasm-opt@1.4.0` tries to download Binaryen from GitHub Releases at install
  time → blocked.
* `trunk`/`wasm-bindgen-cli`/`cargo-nextest`/`mdbook`: no PyPI wheel, no npm
  binary → not installable *directly* (PyPI's `trunk` is an unrelated Postgres
  lib; PyPI's `wasm-tools` is a pure-Python parser, not the Rust CLI). They
  arrive via the `sandbox-vendor` branch's `bin.tar.gz` — see §2.9.

### 2.8 Cargo git and path dependencies (partial)

`github.com` is reachable for `git`, so a crate can depend on a **git** repo
instead of crates.io. Verified in this sandbox with Rust 1.99.0:

```toml
[dependencies]
cfg-if = { git = "https://github.com/rust-lang/cfg-if" }   # builds ✅
```

**Caveat:** Cargo still resolves the whole dependency graph against crates.io
if any crate in it has registry dependencies. `serde = { git = ... }` alone
fails during resolution (`unable to update registry crates-io ... SSL connect
error`) because serde's optional/registry deps get pulled in; a leaf crate with
zero registry deps (like `cfg-if` or `heck` cloned from git) builds fine.
`path = "..."` dependencies work normally. A `[patch.crates-io]` block pointing
a locked crate at its GitHub URL works the same way as a git dep: it helps only
when that crate's graph has no remaining registry deps — so it is not a route
for this workspace, whose `Cargo.lock` pins 336 crates.io packages. Unless vendor
sources are provisioned on a branch (§2.9), those cannot be fetched from inside
the sandbox — see [§3.1](#31-why-cratesio-sources-cannot-be-smuggled-in).

### 2.9 Provisioning the `sandbox-vendor` branch (unlocks `--workspace` and `trunk`)

Cargo already knows how to build without crates.io: `cargo vendor` writes every
dependency into a directory, and `[source.crates-io] replace-with = ...` points
Cargo at it. The *only* missing piece is getting that directory — and optionally
a few prebuilt host tools — into the sandbox. `crates.io` and GitHub **release
assets** are blocked, but **git over `github.com` is allowed** — so artifacts
can ride on a git branch.

**Protocol (`sandbox-vendor` orphan branch, v1):**

```
sandbox-vendor/
├── vendor.tar.gz              # `cargo vendor --locked` tarball (top-level dir: vendor/)    (required for --workspace)
├── cargo-vendor-config.toml   # stdout of `cargo vendor` — the [source."…"] tables it prints  (optional, recommended)
├── bin.tar.gz                 # flat prebuilt host binaries -> $PREFIX/bin                  (optional, for trunk/mdbook/…)
├── sha256sum.txt              # "<sha256>  <file>" per line, for the tarballs               (optional but verified)
└── Cargo.lock.sha256          # SHA-256 of the Cargo.lock these artifacts were built from  (optional; stale-branch warning)
```

`vendor.tar.gz` must have a top-level `vendor/` directory. `cargo-vendor-config.toml`
is the snippet `cargo vendor` prints (one `[source."…"]` table per source —
`crates-io` and any `git+https` repos); the bootstrap rewrites each table's
`directory = "…"` to the local vendor path and installs the whole block. Without
it the bootstrap falls back to `[source.crates-io] → vendored-sources`.
`bin.tar.gz` must be flat (no top-level dir) with files for
`x86_64-unknown-linux-gnu`, because they are extracted straight into
`$PREFIX/bin`. Recommended `bin.tar.gz` contents for this repo: `trunk`,
`wasm-bindgen` (must match the `wasm-bindgen` crate version in `Cargo.lock` —
currently **0.2.130**), `wasm-bindgen-test-runner` (same release as
`wasm-bindgen`; it ships in the same wasm-bindgen GitHub release tarball),
`mdbook`, `cargo-nextest`. The provisioner checks `wasm-bindgen --version`
against `Cargo.lock` and aborts on skew (trunk's bindgen step rejects a
mismatched CLI).

**Automated on `main`: the `sandbox-vendor` GitHub Actions workflow
(`.github/workflows/sandbox-vendor.yml`).** On every push to `main` that touches
`Cargo.lock` or the two scripts (and on manual `workflow_dispatch`, with an
optional `force` input), CI on `ubuntu-latest`:

1. installs the pinned tool set with `taiki-e/install-action@v2` —
   `trunk`, `mdbook`, `cargo-nextest`, and `wasm-bindgen-cli@<version>` where the
   version is read from `Cargo.lock` (`wasm-bindgen-cli`'s release tarball also
   contains `wasm-bindgen-test-runner`);
2. runs `scripts/provision_sandbox_vendor.sh` with `SKIP_IF_UNCHANGED=1`
   (a no-op when the branch already matches `Cargo.lock` and those binaries) and
   `REQUIRE_BINS=1` (a missing tool fails the job instead of shipping a partial
   `bin.tar.gz`), pushing with a token URL through `VENDOR_URL`;
3. verifies the published branch the way the sandbox consumes it: a fresh
   prefix, `bootstrap_rust_npm.sh --branch-only --restricted`, then
   `trunk --version`, `mdbook --version`, `cargo nextest --version`,
   `wasm-bindgen --version` = lock version, and `cargo check --workspace
   --offline --locked` against the vendored sources.

Pull requests that change either script run a `dry-run` job instead: the
provisioner with `DRY_RUN=1`, a checksum verification of the artifacts, and the
same simulated-sandbox install against a throwaway local bare remote. Nothing is
published from PRs. The workflow needs the repository's default
`GITHUB_TOKEN` to have write access (`permissions: contents: write` is declared
on the job, which works for this public repo's standard token settings).

**On any machine with open network — the same provisioning script
(`scripts/provision_sandbox_vendor.sh`):**

```bash
./scripts/provision_sandbox_vendor.sh                      # vendor + bin (if tools on PATH)
WITH_BINS=0 ./scripts/provision_sandbox_vendor.sh          # vendor only
BIN_NAMES="trunk wasm-bindgen" ./scripts/provision_sandbox_vendor.sh
BIN_EXTRA="cargo/trunk cargo/wasm-bindgen" ./scripts/provision_sandbox_vendor.sh
REQUIRE_BINS=1 ./scripts/provision_sandbox_vendor.sh       # fail if a tool is missing
SKIP_IF_UNCHANGED=1 ./scripts/provision_sandbox_vendor.sh  # no-op if the branch is current
VENDOR_URL="https://x-access-token:$TOKEN@github.com/OWNER/REPO.git" ./scripts/provision_sandbox_vendor.sh
DRY_RUN=1 ./scripts/provision_sandbox_vendor.sh            # tarballs in ./sandbox-vendor-out/, no push
```

It runs `cargo vendor --locked`, tars it, captures the source-mapping snippet,
packs whichever tools it finds in `$PATH` / `~/.cargo/bin` (or explicit
`BIN_EXTRA` paths relative to the repo) after checking `wasm-bindgen` against
`Cargo.lock`, writes `sha256sum.txt` and `Cargo.lock.sha256`, refuses to proceed
when a tarball would exceed GitHub's 100 MB file limit (`MAX_FILE_MB`, default
99), commits to a fresh orphan history and `git push --force`es it to
`origin sandbox-vendor` (or `VENDOR_URL`). It never touches your working branch.
`SKIP_IF_UNCHANGED=1` compares `Cargo.lock.sha256` and the SHA-256 of every
packed binary with the published branch, so a pinned tool upgrade also
republishes; `--force` overrides. It is a **host-only** tool: run it in the
sandbox and it probes crates.io, sees it is blocked, prints a note and exits 0
(it cannot vendor crates it cannot reach); `FORCE=1` overrides. (A real
`cargo vendor` of this 336-crate lockfile has not been run in the sandbox — it
needs `static.crates.io` — so the first CI/host run is the smoke test; the
script was verified end-to-end against a small zero-dependency crate with a
local bare remote, including `SKIP_IF_UNCHANGED`, `REQUIRE_BINS`, `VENDOR_URL`,
the version guard and the size guard, and the receiving side is fully tested.)

**In the sandbox, `scripts/bootstrap_rust_npm.sh` does the rest automatically:**

1. `git ls-remote origin sandbox-vendor` — if absent, prints a note and carries on (no failure);
2. `git fetch --depth=1 origin sandbox-vendor`, then `git show FETCH_HEAD:<file>` (nothing checked out; working tree untouched);
3. verifies each tarball against `sha256sum.txt` when present (loud failure on mismatch) and rejects unsafe archive paths (`../`, absolute);
4. **`vendor.tar.gz`** → `$HOME/.cargo-vendor-<lockhash>/vendor/` + a **managed block** in `$CARGO_HOME/config.toml` (default `~/.cargo/config.toml`), leaving the repo clean. With `cargo-vendor-config.toml` present the block mirrors every source mapping (stored next to the vendor dir so re-runs keep it); otherwise it is the crates-io default:

```toml
# >>> rust-admin sandbox vendor (managed by scripts/bootstrap_rust_npm.sh)
[source.crates-io]
replace-with = "vendored-sources"

[source.vendored-sources]
directory = "/home/user/.cargo-vendor-<lockhash>/vendor"
# <<< rust-admin sandbox vendor
```

5. **`bin.tar.gz`** → `$PREFIX/bin/` (the directory with `rustc`/`cargo`, already on `PATH`), `chmod +x`, and the branch commit SHA is recorded in `$PREFIX/.sandbox-bin-sha` so a new branch commit re-extracts the tools while keeping the already-extracted vendor directory.

`Cargo.lock.sha256` (when present) is compared with the local lockfile; a
mismatch prints a warning (`sandbox-vendor was built for a different
Cargo.lock …`) and tells you to re-provision — the artifacts may not match
local sources.

The lock hash is the first 12 hex of `sha256(Cargo.lock)`, so a `Cargo.lock`
change invalidates the pairing automatically. Flags/env: `--branch-only` (skip
the npm toolchain install), `--no-vendor` / `--no-branch` (skip this part),
`VENDOR_BRANCH=`, `VENDOR_REMOTE=`, `VENDOR_DIR=`.

**Then, and only then, the full gate runs offline:**

```bash
eval "$(./scripts/bootstrap_rust_npm.sh --env)"        # installs toolchain + fetches branch artifacts
cargo check --workspace --offline
cargo clippy --workspace --all-targets --offline -- -D warnings
cargo test  --workspace --offline
cargo check --target wasm32-unknown-unknown -p crm-demo --offline
( cd examples/crm-demo && npm ci && trunk build --release )      # trunk from bin.tar.gz; npm ci for the tailwind hook
mdbook build docs                                       # needs mdbook from bin.tar.gz
```

**Caveats (read before trusting it):**

* **It only works once the branch has been provisioned.** Inside the sandbox
  `cargo vendor` cannot create it; the `sandbox-vendor` workflow on `main` (or
  `scripts/provision_sandbox_vendor.sh` on any host with network) does. As
  checked on 2026-12-17, `origin/sandbox-vendor` pointed to `a76f7eb`, published
  by [successful workflow run 49753265698](https://github.com/jtanori/rust-admin/actions/runs/49753265698)
  from `main` @ `a35be4c`. Its `Cargo.lock.sha256` matched this checkout
  (`9994440a08e7…`) and it served all five artifacts. Check the live tip with
  `git ls-remote origin sandbox-vendor`; the bootstrap does this and prints a
  clear note when a branch is missing instead of pretending provisioning worked.
* **`bin.tar.gz` is executable code from a branch you choose to trust** — it is
  hash-checked against `sha256sum.txt`, but the hashes live in the same branch.
  Only point `VENDOR_REMOTE`/`VENDOR_BRANCH` at a repo you control.
* **Version matching for `wasm-bindgen`:** the CLI version must equal the
  `wasm-bindgen` crate version in `Cargo.lock` (0.2.130 here) or trunk's
  bindgen step refuses to run. The provisioner enforces this, and the workflow
  derives the installed `wasm-bindgen-cli@<version>` from the lockfile, so the
  pin follows `Cargo.lock` automatically. `trunk`, `mdbook`, `cargo-nextest`
  have no such pin (the workflow takes their latest release via
  `install-action`); `audit/ENVIRONMENT.md` from the reference setup used trunk
  0.22.2 and Rust 1.99.1. If `Cargo.lock` ever pins a `wasm-bindgen` release
  that `taiki-e/install-action`'s manifest does not list yet, the workflow's
  `fallback: none` fails on purpose — bump the action or install that CLI
  yourself and pass it through `BIN_EXTRA`.
* **`Cargo.lock` is pinned.** Any dependency change invalidates the vendor
  pairing. For an agent that must *add* a crate: use a `git = "https://github.com/..."`
  dep only if the crate has no registry deps (§2.8), or re-provision on the host.
* **`--offline` is recommended** (avoids a 30 s TLS-retry stall per registry
  access). With the replacement in place it is not strictly required.
* The replacement is **global** (`$CARGO_HOME/config.toml`), not repo-local, so
  it affects every cargo run in that sandbox session. That is intentional — it
  keeps the working tree clean.
* `bin.tar.gz` lands in `$PREFIX/bin`, which is **not persisted** between
  sandbox sessions (re-run the bootstrap, ~30 s + branch fetch). The `PATH`
  export printed by `--env` is shell-local: run `eval "$(./scripts/bootstrap_rust_npm.sh --env)"`
  from the repo root in each new terminal. For this sandbox's current npm
  fallback, a PATH-only alternative is `export PATH="$HOME/.rust-1.99.0/bin:$PATH"`.
  If you used a custom `RUST_PREFIX`, set it again in the new shell before
  exporting it, e.g. `export RUST_PREFIX=/tmp/rust; export PATH="$RUST_PREFIX/bin:$PATH"`;
  `PREFIX` is only a variable inside the bootstrap script. If the optional
  GitHub branch probe fails, the bootstrap still prints the Rust `PATH`; vendor
  crates and add-on tools that are not already installed still require a
  reachable, provisioned branch.
* `cargo-vendor-config.toml` is what makes `cargo vendor`'s git-source mappings
  work: if the workspace ever gains a `git = "…"` dependency, a vendor dir
  produced with plain crates-io replacement would not be enough; the snippet
  carries the `[source."git+https://…"]` tables. (Verified with a git-dep crate.)

**Verified mechanics** (simulated end-to-end with local bare remotes):
`provision_sandbox_vendor.sh` producing `vendor.tar.gz` + `bin.tar.gz` +
`cargo-vendor-config.toml` + `sha256sum.txt` + `Cargo.lock.sha256` and pushing
an orphan branch; the `wasm-bindgen` version guard (aborts on 0.2.129 vs
0.2.130), `REQUIRE_BINS=1` failure on a missing tool, `SKIP_IF_UNCHANGED=1`
no-op / re-publish on a new lockfile, a changed binary or a missing
`bin.tar.gz`, `VENDOR_URL` pushing to a different remote, the `MAX_FILE_MB`
guard, vendor-only publishing (previously exited 1 on a `set -e` quirk — fixed),
a zero-dependency lockfile (where `cargo vendor` emits no `vendor/` dir);
bootstrap vendor extraction + config (crates-io and `git+https` mappings, the
latter via the snippet), idempotent re-run preserving the snippet, checksum
mismatch rejection (exit 1), the stale-`Cargo.lock` warning, `bin.tar.gz`
extraction into `$PREFIX/bin` with exec bits (all five tools incl.
`wasm-bindgen-test-runner`), re-extract on a new branch commit
(`.sandbox-bin-sha`), vendor-only branches, missing-branch notes, unsafe-path
archive rejection, and `cargo build --offline` resolving both a registry crate
(hand-built vendor dir with `.cargo-checksum.json`) and a git dependency from
the shipped snippet.

**Revalidated in the restricted sandbox on 2026-12-17:**
`./scripts/bootstrap_rust_npm.sh --restricted --env` installed Rust 1.99.0
(npm fallback from the repo's 1.99.1 pin), fetched `sandbox-vendor` tip
`a76f7eb`, verified the archive checksums and matching `Cargo.lock` hash, and
installed `trunk`, `wasm-bindgen`, `wasm-bindgen-test-runner`, `mdbook`, and
`cargo-nextest`. The branch carries vendored crates and these add-on tools; the
core `rustc`/`cargo` components come from npm, not from the branch. With the
branch's vendor source configured, `CARGO_NET_OFFLINE=true ./scripts/verify.sh`
passed: formatting, clippy with warnings denied, workspace tests (403 passed),
the wasm32 check, and `mdbook build docs`. The phase-0 audit's extra `cargo
metadata --locked --no-deps` and `cargo check --locked --workspace --all-targets`
also passed.

### 2.10 A real browser for UI checks (Chromium from npm)

Reading component source is not the same as looking at a rendered page, and this
sandbox used to offer no way to do the latter: no browser is preinstalled, `apt`
cannot reach `deb.debian.org`, and Playwright's download host is blocked. The npm
registry — which *is* on the allowlist — carries a self-contained build:
`@sparticuz/chromium` ships the Chromium binary **plus** the NSS/NSPR/Expat shared
objects it links against, so nothing has to be installed beyond the glibc and
libgcc runtime this image already has.

```bash
# From the repo root. ~76 MB download, ~320 MB on disk in /tmp; exports what you need.
eval "$(./scripts/sandbox_browser.sh --env)"   # LD_LIBRARY_PATH + CHROMIUM_PATH
"$CHROMIUM_PATH" --version                     # Chromium 158.0.8127.0
```

What the script does, and why each step is necessary:

| Step | Detail |
| :--- | :--- |
| Package | `@sparticuz/chromium` (verified: `158.0.1`) + `puppeteer-core` (verified: `26`) from `registry.npmjs.org` — ~76 MB downloaded, ~320 MB on disk once the binary is decoded |
| Binary | `bin/chromium.br` — Brotli-compressed headless Chromium; decompressed with node's `zlib.brotliDecompressSync` (there is no `brotli` CLI here) |
| Libraries | `bin/al2023.tar.br` → `libnss3`, `libnssutil3`, `libnspr4`, `libplc4`, `libplds4`, `libsoftokn3`, `libfreebl3`, `libfreeblpriv3`, `libexpat` (Amazon Linux 2023 build; runs fine on this Debian 12 image). The directory is *discovered* by locating `libnss3.so`, because the archive's internal layout is not a stable contract |
| `LD_LIBRARY_PATH` | Without it the binary dies with `libnspr4.so: cannot open shared object file` — this is the one step people get wrong |
| Guard | `--version` must always run, and when `ldd` is available it must report **0** missing libraries (if `ldd` is absent or silent, the script says so instead of pretending it checked) — a broken install is never reported as ready |
| Location | `$BROWSER_DIR`, default `/tmp/rust-admin-browser` — outside the repo, **not persisted** across sandbox snapshots, and **owned by the script**: it drops a `.sandbox-browser-dir` marker and refuses to install into a non-empty directory it did not create, so a mistyped `BROWSER_DIR` cannot rewrite another project's `package.json` |
| Idempotent | A warm directory is a ~0 s no-op; `--force` reinstalls; a **working** system Chrome/Chromium on `PATH` wins and nothing is downloaded (one that fails `--version` is ignored with a note) |

Drive it with `puppeteer-core` (a pure-JS client — no browser download, unlike the
`puppeteer` package). It requires an explicit `executablePath`: `puppeteer-core`
does **not** read `PUPPETEER_EXECUTABLE_PATH`, so pass `process.env.CHROMIUM_PATH`
as below — and `NODE_PATH` only affects CommonJS, which is why the example ends in
`.cjs`:

```js
// /tmp/probe.cjs  (CommonJS so NODE_PATH applies; ESM ignores it)
const puppeteer = require('puppeteer-core');

(async () => {
  const browser = await puppeteer.launch({
    executablePath: process.env.CHROMIUM_PATH,
    args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'],
  });
  const page = await browser.newPage();
  await page.setViewport({ width: 1360, height: 900 });
  await page.goto('http://127.0.0.1:8080/orders', { waitUntil: 'networkidle2' });
  await new Promise((r) => setTimeout(r, 1500));         // let Leptos hydrate
  console.log(await page.$$eval('header nav[aria-label] li', (els) =>
    els.map((el) => el.innerText.replace(/\s+/g, ' ').trim())));
  await browser.close();
})().catch((error) => { console.error(error); process.exit(1); });
```

```bash
NODE_PATH=/tmp/rust-admin-browser/node_modules node /tmp/probe.cjs
```

Three things that produce false results if you skip them:

* **Use real input.** `page.mouse.click(x, y)` (or `page.keyboard.press`) exercises
  the actual listeners; `element.click()` inside `page.evaluate` does not reproduce
  pointer behaviour and once produced a false negative on a `<summary>`/disclosure
  widget.
* **Wait for hydration.** A Leptos page is an empty shell until the wasm module
  boots: `waitUntil: 'networkidle2'` plus a short sleep. Assertions that run too
  early see an unstyled, event-less DOM.
* **Icon glyphs pollute `innerText`.** Read `textContent` of leaf nodes, or strip
  `aria-hidden="true"` subtrees, before comparing labels.

This is how #13's navigation work was checked: `trunk build` of `examples/crm-demo`,
served as static files, and 24 scripted DOM/behaviour checks (grouped sidebar,
`aria-expanded`, `aria-current`, collapse persistence, deep-link expansion,
breadcrumbs, role-based hiding, mobile drawer) — the evidence quoted in PR #114.
Re-verified on 2026-12-21 with a fresh `$BROWSER_DIR` from this script: `/orders`
renders `Workspace / Sales / Orders`, and clicking `CATALOG` collapses it while
`SALES` stays open because the active route is inside it.

**Limits — do not fight these:**

* `playwright install` still cannot work (its CDN is blocked), and
  `@playwright/browser-chromium` is a stub that downloads at install time. This
  recipe is independent of Playwright.
* `bin/fonts.tar.br` and `bin/swiftshader.tar.br` are not extracted: fonts only
  matter for pixel-accurate screenshots, swiftshader only for WebGL.
* Nothing here is persisted: the binary and the driver live in `/tmp`, so re-run
  the script in every new sandbox session (measured: ~8 s cold with an empty npm
  cache, ~0 s warm). Budget the ~320 MB on disk when `/tmp` is small.
* **There is no CI job and deliberately no committed browser smoke test.** A
  script that needs a locally provisioned browser would never run in CI, and a
  test that never runs is worse than no test. (The provisioning script *itself* is
  covered by `scripts/check_scripts.sh` — syntax plus its refusals — because those
  checks need no browser and run in the acceptance gate.) What belongs in the repo are the pure helpers the
  checks would drive (for `admin-ui` that is `navigation.rs`, `breadcrumbs.rs`,
  etc.); the browser is for *verifying* them by hand. The better long-term home for
  component behaviour is the `wasm-bindgen-test` harness tracked in #110 — a
  runnable browser is what makes that harness useful locally.

## 3. What is blocked, and why

The failures below are what happens on a **bare sandbox** (no `sandbox-vendor`
branch fetched). With the branch provisioned and the bootstrap run, the first
three rows succeed offline — see §2.9.

| Goal | Command | Failure | Cause |
| :--- | :--- | :--- | :--- |
| Resolve workspace deps | `cargo check --workspace` | `warning: spurious network error ... [35] SSL connect error` then `error: failed to get 'async-trait' as a dependency` | `Cargo.lock` needs **336 packages (316 unique) from crates.io**; `index.crates.io` / `static.crates.io` are blocked. No vendored crates, no cache. |
| Run tests | `cargo test --workspace` | same | same |
| Clippy the workspace | `cargo clippy --workspace --all-targets` | same | needs deps; only dep-free crates compile |
| Build WASM demo | `trunk build --release` | `trunk` not installed | `cargo install trunk` needs crates.io; `@trunkio/launcher` (npm) downloads from `trunk.io/releases` (blocked); GitHub release assets are on the blocked `release-assets.githubusercontent.com`. Trunk would then still need crates.io for the workspace. |
| Toolchain parts | `wasm-bindgen`, `cargo-nextest`, `cargo-watch`, `sccache`, `mold` | not available | all live on blocked hosts (`static.rust-lang.org`, GitHub release assets, crates.io, apt). Note `wasm-bindgen` 0.2.130 is only needed for the **trunk** pipeline, not for plain `rustc --target wasm32-unknown-unknown`. |
| C/C++ toolchain | `clang`, `lld`, `mold`, `libclang`, `pkg-config`, `cmake` via apt | `apt` blocked | **but** `pip install ziglang cmake ninja` gives a full Clang/LLVM (`zig cc`/`zig c++`), CMake 4.5 and Ninja 1.13 — see [§2.6](#26-other-native-toolchains-from-pypi-wheels-verified). |
| Using Rust-written tools | `cargo install ruff` | not needed | prebuilt wheels on PyPI (`ruff`, `uv`, `maturin`, `cryptography`, `pydantic-core`, `polars`) and npm (`esbuild`, `@biomejs/biome`, `@swc/core`, `lightningcss`) — see [§2.7](#27-prebuilt-rust-written-tools-no-compiler-needed). |
| Tailwind step | `npm ci` in `examples/crm-demo` | **works** (registry.npmjs.org is allowed, 73 packages) | only the Rust side is cut off |

### 3.1 Why crates.io sources cannot be smuggled in

We checked the obvious bypasses; none work **from inside the sandbox**:

* GitHub release assets / `raw.githubusercontent.com` / `objects.githubusercontent.com` — blocked.
* PyPI — has no crate mirror. GitHub-hosted "crates.io mirror" repos contain *tooling*, not the ~100 GB of `.crate` files.
* The crates.io index is clonable via `codeload.github.com` (it is just a git repo), but the `.crate` **tarballs** still live on `static.crates.io`.
* There is no `vendor/` directory or `.crate` file anywhere in this repo.

**The one exception is the pre-provisioned vendor branch** (§2.9): a
`sandbox-vendor` branch is delivered over **git**, which is allowed. If that
branch is absent, the acceptance gate (`scripts/verify.sh`: fmt → clippy → test →
wasm check → shell scripts → `mdbook build docs`) cannot be run end-to-end in this sandbox — say so explicitly rather
than pretending a check passed. If the branch exists and the bootstrap has
pulled it, fmt/clippy/test can run with `--offline`; the wasm check
(`cargo check -p crm-demo --target wasm32-unknown-unknown`) can too, and so can
`trunk build` / `mdbook build` when `bin.tar.gz` shipped the tools.

### 3.2 What *does* work despite the block

* `cargo fmt --all --check` — real rustfmt; it parses every crate with rustfmt's own parser, so it catches syntax errors across the whole workspace even though nothing compiles.
* Any **dependency-free** Cargo project (`cargo new`, `cargo build`, `cargo test`, `cargo clippy`) — fully functional, native and wasm32.
* `rustc` directly on any single file (`rustc file.rs`, `rustc --target wasm32-unknown-unknown --crate-type cdylib`).
* `cargo metadata --no-deps --offline` — validates workspace/lockfile structure without resolving crates.

### 3.3 Baseline state

Revalidated on 2026-12-17 against this checkout's `Cargo.lock` and
`sandbox-vendor` tip `a76f7eb`: `cargo fmt --all --check` is **clean** (0
hunks), and `CARGO_NET_OFFLINE=true ./scripts/verify.sh` passes end-to-end
(fmt → clippy `-D warnings` → workspace tests → wasm32 check → shell scripts →
`mdbook build docs`). The phase-0 audit's additional `cargo metadata --locked --no-deps` and
`cargo check --locked --workspace --all-targets` passed too. Treat these as the
known-green baseline for this snapshot; investigate failures after local edits.
CI (`.github/workflows/ci.yml`) runs the same gate plus a dedicated `mdbook
build` job, so a broken `docs/book.toml` or `SUMMARY.md` fails review instead of
shipping.
An earlier snapshot reported 12 fmt hunks in 6 files — that is historical. CI
(`.github/workflows/ci.yml`) still runs the same gate on `ubuntu-latest` with
full network.

## 4. Verify it yourself

```bash
# Toolchain facts (after bootstrap)
rustc --version --verbose        # 1.99.0, host x86_64-unknown-linux-gnu
cargo --version
rustc --print target-list | grep -c wasm32
rustc --print sysroot

# Native + wasm smoke builds
cd /tmp && printf 'fn main(){println!("ok");}\n' > t.rs && rustc t.rs -o t && ./t
printf '#[no_mangle] pub extern "C" fn add(a:i32,b:i32)->i32{a+b}\n' > w.rs
rustc --target wasm32-unknown-unknown --crate-type=cdylib -O w.rs -o w.wasm && ls -l w.wasm

# Browser (UI checks) — see §2.10
eval "$(./scripts/sandbox_browser.sh --env)"
"$CHROMIUM_PATH" --version                                   # Chromium 158.0.8127.0
ldd "$CHROMIUM_PATH" | grep -c 'not found'                   # 0

# Network allowlist
for u in https://github.com https://codeload.github.com https://api.github.com \
         https://registry.npmjs.org https://pypi.org \
         https://sh.rustup.rs https://static.rust-lang.org https://index.crates.io \
         https://static.crates.io https://crates.io http://deb.debian.org/debian; do
  printf '%-38s ' "$u"; curl -sS -o /dev/null -m 6 -w '%{http_code}\n' -I "$u" || true
done
```

Expected: the first five answer (`codeload.github.com` answers `301` to `HEAD /`;
the rest `200`); the remaining hosts exit 35 (TLS) or 52/000.

## 5. Decision guide for an agent

| You need to… | Do this |
| :--- | :--- |
| Format or syntax-check Rust | `eval "$(./scripts/bootstrap_rust_npm.sh --env)"` then `cargo fmt --all --check` |
| Prove a Rust snippet / algorithm compiles & runs | dependency-free `cargo new` project or bare `rustc`, native or `--target wasm32-unknown-unknown` |
| Run `cargo check/test/clippy --workspace` | run the bootstrap (it fetches `origin/sandbox-vendor`, §2.9), then add `--offline`. If the branch is ever missing, not possible — say so. |
| Optimize a `.wasm` | `npm pack @wasm-opt/linux-x64@2.0.1` → `chmod +x package/bin/wasm-opt` → `wasm-opt -Oz` |
| Compile C / C++ (host or cross, incl. wasm) | `gcc`/`g++` are preinstalled; `pip install ziglang cmake ninja` → `python -m ziglang cc` / `zig c++`, CMake 4.5 + Ninja |
| Use a Rust-written tool | `pip install ruff uv maturin ...` or `npm install esbuild @biomejs/biome @swc/core` |
| Use a Rust crate as a dependency | only `path = "..."` or `git = "https://github.com/..."` **if the crate has zero registry deps**; crates.io resolution still fails |
| Edit `Cargo.toml` deps | fine for deps already in the vendor dir, but a **new** crate cannot resolve offline (vendor is pinned to `Cargo.lock`); note it in the PR and let CI run `cargo check` |
| Run the workspace tests / clippy / trunk | run the bootstrap first: branch artifacts make `verify.sh`, `trunk build` and `mdbook build` work offline (add `--offline`). Without the branch, state that it could not run. |
| Install a CLI tool | only if it is on npm (registry) or PyPI; no `cargo install`, no `apt`, no GitHub release binaries |
| Tailwind CSS | `cd examples/crm-demo && npm ci` works |
| Look at a rendered page / verify UI behaviour | `eval "$(./scripts/sandbox_browser.sh --env)"`, then drive it with `puppeteer-core` (§2.10). Do not claim UI behaviour from source reading alone. |

See also: [`scripts/bootstrap_rust_npm.sh`](../../../scripts/bootstrap_rust_npm.sh),
[`scripts/sandbox_browser.sh`](../../../scripts/sandbox_browser.sh) and the root
[`AGENTS.md`](../../../AGENTS.md).
