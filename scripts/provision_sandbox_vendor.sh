#!/usr/bin/env bash
# Provisions the orphan `sandbox-vendor` branch that the Arena sandbox bootstrap
# (scripts/bootstrap_rust_npm.sh) consumes. RUN THIS OUTSIDE THE SANDBOX, on a
# machine with open network (crates.io + GitHub releases reachable), after
# `cargo`/`rustc` are installed. CI does this on `main` automatically:
# .github/workflows/sandbox-vendor.yml (push to main + workflow_dispatch).
#
# SCOPE: this is the host-side half of the restricted-sandbox tooling. It is
# meant for maintainers/CI on a normal machine; it refuses to run in a
# restricted environment (crates.io unreachable) unless FORCE=1 — inside the
# sandbox `cargo vendor` cannot work anyway. `--help` shows options.
#
# What it publishes (branch layout, protocol v1):
#   vendor.tar.gz            – `cargo vendor --locked` output (top-level dir: vendor/)
#   bin.tar.gz               – flat prebuilt x86_64-unknown-linux-gnu tools -> $PREFIX/bin
#                              (present only if at least one tool is found)
#   cargo-vendor-config.toml – stdout of `cargo vendor` (the [source.*] mappings)
#   sha256sum.txt            – "<sha256>  <file>" per line for the tarballs above
#   Cargo.lock.sha256        – SHA-256 of the Cargo.lock these artifacts came from
#
# Tools packed into bin.tar.gz (override with BIN_NAMES="a b c"):
#   trunk wasm-bindgen wasm-bindgen-test-runner mdbook cargo-nextest
# Each is looked up as a PATH command, or via the cargo/bin/ prefix used by
# `cargo install --root ~/.rust-1.99.0`; see BIN_EXTRA to add explicit paths.
#
# Usage:
#   ./scripts/provision_sandbox_vendor.sh            # vendor + whatever tools are found
#   WITH_BINS=0 ./scripts/provision_sandbox_vendor.sh   # vendor.tar.gz only
#   BIN_NAMES="trunk wasm-bindgen" ./scripts/provision_sandbox_vendor.sh
#   BIN_EXTRA="cargo/trunk cargo/wasm-bindgen" ./scripts/provision_sandbox_vendor.sh
#   REQUIRE_BINS=1 ./scripts/provision_sandbox_vendor.sh  # fail if a tool is missing
#   SKIP_IF_UNCHANGED=1 ./scripts/provision_sandbox_vendor.sh  # no-op if branch is current
#   VENDOR_BRANCH=my-branch VENDOR_REMOTE=origin ./scripts/provision_sandbox_vendor.sh
#   VENDOR_URL="https://x-access-token:$TOKEN@github.com/o/r.git" ./scripts/provision_sandbox_vendor.sh
#   DRY_RUN=1 ./scripts/provision_sandbox_vendor.sh  # build tarballs in ./sandbox-vendor-out/ only
#   ./scripts/provision_sandbox_vendor.sh --help
#
# Environment check: probes crates.io (5 s) and exits 0 with a note if it is
# unreachable (restricted sandbox — nothing to do here). FORCE=1 overrides.
#
# Notes:
#   * Never touches your current branch or working tree (uses a temporary
#     worktree + git push --force to the orphan branch).
#   * wasm-bindgen CLI must match the `wasm-bindgen` crate version in Cargo.lock
#     (checked; the run aborts on a mismatch).
#   * --force republishes even when SKIP_IF_UNCHANGED=1 would skip.
#   * Run from the repository root (or any subdirectory; ROOT is derived).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

BRANCH="${VENDOR_BRANCH:-sandbox-vendor}"
REMOTE="${VENDOR_REMOTE:-origin}"
# Push URL override (CI passes a token URL; the checkout's credential helper
# does not apply to the temporary publish repo).
VENDOR_URL="${VENDOR_URL:-}"
WITH_BINS="${WITH_BINS:-1}"
BIN_NAMES="${BIN_NAMES:-trunk wasm-bindgen wasm-bindgen-test-runner mdbook cargo-nextest}"
BIN_EXTRA="${BIN_EXTRA:-}"
REQUIRE_BINS="${REQUIRE_BINS:-0}"
DRY_RUN="${DRY_RUN:-0}"
FORCE="${FORCE:-0}"
SKIP_IF_UNCHANGED="${SKIP_IF_UNCHANGED:-0}"
# GitHub rejects files >= 100 MB; fail loudly before trying to push.
MAX_FILE_MB="${MAX_FILE_MB:-99}"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --help | -h)
      sed -n '2,46p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    --force)
      FORCE=1
      SKIP_IF_UNCHANGED=0
      ;;
    *)
      echo "provision_sandbox_vendor: unknown option '$1' (try --help)" >&2
      exit 2
      ;;
  esac
  shift
done

die() { echo "provision_sandbox_vendor: $*" >&2; exit 1; }
say() { echo "$*"; }
have() { command -v "$1" >/dev/null 2>&1; }

# Host-side tool: refuse to run where crates.io is blocked (the Arena sandbox),
# unless FORCE=1. Probe mirrors bootstrap_rust_npm.sh (curl/wget/openssl, 5 s).
probe_crates_io() {
  local url="https://index.crates.io/config.json"
  if have curl; then
    curl -fsS -m 5 -o /dev/null "$url" 2>/dev/null && return 0
    return 1
  elif have wget; then
    wget -q -T 5 -t 1 -O /dev/null "$url" 2>/dev/null && return 0
    return 1
  elif have openssl; then
    timeout 5 openssl s_client -connect index.crates.io:443 -servername index.crates.io </dev/null >/dev/null 2>&1 && return 0
    return 1
  fi
  return 2
}

if [ "$FORCE" != 1 ] && ! probe_crates_io; then
  say "provision_sandbox_vendor: crates.io unreachable — this looks like a restricted environment."
  say "  Run this on a normal machine or CI with open network (or FORCE=1 to try anyway)."
  exit 0
fi

have cargo || die "cargo is required (run on the host, not in the sandbox)"
have git || die "git is required"
have tar || die "tar is required"
[ -f Cargo.lock ] || die "no Cargo.lock in $ROOT — run from the repository root on the branch you want to provision"

sha256_file() {
  if have sha256sum; then sha256sum "$1" | awk '{print $1}'
  elif have shasum; then shasum -a 256 "$1" | awk '{print $1}'
  else die "sha256sum/shasum not found"; fi
}

# Version of a package pinned in Cargo.lock (e.g. `lock_version wasm-bindgen`).
lock_version() {
  awk -v name="$1" '
    /^\[\[package\]\]/ { n = ""; v = "" }
    /^name = "/ { n = $0; sub(/^name = "/, "", n); sub(/"$/, "", n) }
    /^version = "/ { v = $0; sub(/^version = "/, "", v); sub(/"$/, "", v) }
    n == name && v != "" { print v; exit }
  ' Cargo.lock
}

REMOTE_URL=""
resolve_remote_url() {
  if [ -n "$VENDOR_URL" ]; then
    REMOTE_URL="$VENDOR_URL"
  else
    REMOTE_URL="$(git -C "$ROOT" remote get-url "$REMOTE" 2>/dev/null)" ||
      die "could not resolve remote '$REMOTE' (git remote get-url failed); set VENDOR_URL"
  fi
}
export GIT_TERMINAL_PROMPT=0

WORK="$(mktemp -d)"
cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT

LOCK_SHA="$(sha256_file Cargo.lock)"
LOCK_HASH="${LOCK_SHA:0:12}"

# Locate a tool the same way make_bin_tarball does (PATH, then ~/.cargo/bin).
find_tool() {
  if have "$1"; then
    command -v "$1"
  elif [ -x "$HOME/.cargo/bin/$1" ]; then
    printf '%s\n' "$HOME/.cargo/bin/$1"
  fi
}

# SKIP_IF_UNCHANGED=1: exit 0 before downloading/vendoring anything when the
# remote branch already serves artifacts for this exact Cargo.lock AND (when
# WITH_BINS=1) its bin.tar.gz matches every currently requested tool: all tools
# must be present (REQUIRE_BINS=1 makes a missing one fail later anyway) and
# every locally available tool must be byte-identical to the published one, so
# a pinned tool upgrade re-publishes. CI runs on every push to main; this makes
# lockfile- and tool-neutral pushes cheap no-ops.
if [ "$SKIP_IF_UNCHANGED" = 1 ]; then
  resolve_remote_url
  CHECK="$WORK/check"
  mkdir -p "$CHECK"
  git -C "$CHECK" init -q
  if git -C "$CHECK" fetch -q --depth=1 "$REMOTE_URL" "$BRANCH" 2>/dev/null; then
    served_lock="$(git -C "$CHECK" show FETCH_HEAD:Cargo.lock.sha256 2>/dev/null | tr -d '[:space:]' || true)"
    if [ "$served_lock" = "$LOCK_SHA" ]; then
      bins_ok=1
      if [ "$WITH_BINS" = 1 ]; then
        staged="$WORK/check-bins"
        mkdir -p "$staged"
        if git -C "$CHECK" show FETCH_HEAD:bin.tar.gz >"$WORK/check-bin.tar.gz" 2>/dev/null; then
          tar -xzf "$WORK/check-bin.tar.gz" -C "$staged" 2>/dev/null || bins_ok=0
        fi
        for name in $BIN_NAMES; do
          local_path="$(find_tool "$name" || true)"
          if [ ! -f "$staged/$name" ]; then
            bins_ok=0
          elif [ -n "$local_path" ] && [ "$(sha256_file "$local_path")" != "$(sha256_file "$staged/$name")" ]; then
            bins_ok=0
          fi
        done
      fi
      if [ "$bins_ok" = 1 ]; then
        say "==> $REMOTE/$BRANCH already serves artifacts for Cargo.lock ${LOCK_HASH} — nothing to do (SKIP_IF_UNCHANGED=1)"
        exit 0
      fi
    fi
  fi
  say "==> $REMOTE/$BRANCH is missing or out of date for Cargo.lock ${LOCK_HASH} — provisioning"
fi

say "==> vendoring crates for Cargo.lock ${LOCK_HASH} ($(grep -c '^\[\[package\]\]' Cargo.lock) packages in lock)"

# 1. cargo vendor -> vendor.tar.gz (top-level dir: vendor/)
#    The generated config lists every source mapping (crates.io, and any
#    git+https repos); it is published as cargo-vendor-config.toml so the
#    sandbox bootstrap can apply the same replacements.
#    --locked: fail rather than silently rewrite Cargo.lock (CI must publish
#    artifacts that match the committed lockfile).
cargo vendor --locked "$WORK/vendor" >"$WORK/cargo-vendor-config.toml"
if [ ! -d "$WORK/vendor" ]; then
  # `cargo vendor` exits 0 but writes nothing when the lockfile has no
  # third-party packages ("There is no dependency to vendor in this project.")
  say "    note: cargo vendor produced no vendor/ directory (no external deps in Cargo.lock)"
  mkdir -p "$WORK/vendor"
  [ -s "$WORK/cargo-vendor-config.toml" ] ||
    printf '# no external dependencies were vendored for Cargo.lock %s\n' "$LOCK_HASH" >"$WORK/cargo-vendor-config.toml"
fi
tar -C "$WORK" -czf "$WORK/vendor.tar.gz" vendor
rm -rf "$WORK/vendor"
say "    vendor.tar.gz: $(du -h "$WORK/vendor.tar.gz" | awk '{print $1}')"
say "    source mappings recorded: $(grep -c '^\[source\.' "$WORK/cargo-vendor-config.toml" || true)"

# 2. bin.tar.gz – flat prebuilt host tools
make_bin_tarball() {
  local stage="$WORK/bin"
  mkdir -p "$stage"
  local found="" missing="" name path
  local want_wasm_bindgen
  want_wasm_bindgen="$(lock_version wasm-bindgen)"
  for name in $BIN_NAMES; do
    path="$(find_tool "$name" || true)"
    if [ -n "$path" ] && [ -f "$path" ]; then
      # A wasm-bindgen CLI that does not match the locked crate version makes
      # trunk's bindgen step fail in the sandbox — catch it here, loudly.
      if [ "$name" = "wasm-bindgen" ] && [ -n "$want_wasm_bindgen" ]; then
        local got
        got="$("$path" --version 2>/dev/null | awk '{print $2}' || true)"
        if [ -z "$got" ]; then
          say "    warning: could not read 'wasm-bindgen --version' — version not checked against Cargo.lock ($want_wasm_bindgen)"
        elif [ "$got" != "$want_wasm_bindgen" ]; then
          die "wasm-bindgen CLI is $got but Cargo.lock pins wasm-bindgen $want_wasm_bindgen (install wasm-bindgen-cli@$want_wasm_bindgen; trunk rejects a mismatch)"
        fi
      fi
      cp "$path" "$stage/$name"
      found="$found $name"
    else
      say "    note: tool '$name' not found on PATH or ~/.cargo/bin — not packaged"
      missing="$missing $name"
    fi
  done
  # BIN_EXTRA: whitespace-separated paths relative to ROOT, e.g. "cargo/trunk"
  for path in $BIN_EXTRA; do
    [ -f "$ROOT/$path" ] || { say "    note: BIN_EXTRA path '$path' not found — skipped"; continue; }
    cp "$ROOT/$path" "$stage/$(basename "$path")"
    found="$found $(basename "$path")"
  done
  if [ "$REQUIRE_BINS" = 1 ] && [ -n "$missing" ]; then
    die "REQUIRE_BINS=1 but these tools were not found:$missing (install them or drop them from BIN_NAMES)"
  fi
  if [ -z "$found" ]; then
    say "    no tools found — bin.tar.gz not created (vendor-only branch)"
    return 0
  fi
  chmod +x "$stage"/*
  ( cd "$stage" && tar czf "$WORK/bin.tar.gz" * )
  say "    bin.tar.gz: $(du -h "$WORK/bin.tar.gz" | awk '{print $1}') ($found )"
}

if [ "$WITH_BINS" = 1 ]; then
  make_bin_tarball
else
  say "    WITH_BINS=0 — skipping bin.tar.gz"
  if [ "$REQUIRE_BINS" = 1 ]; then
    die "REQUIRE_BINS=1 conflicts with WITH_BINS=0"
  fi
fi

# GitHub rejects files of 100 MB or more; fail before pushing, not after.
for f in vendor.tar.gz bin.tar.gz; do
  [ -f "$WORK/$f" ] || continue
  bytes="$(wc -c <"$WORK/$f" | tr -d ' ')"
  if [ "$bytes" -ge $(( MAX_FILE_MB * 1024 * 1024 )) ]; then
    die "$f is $(( bytes / 1024 / 1024 )) MB, at/above the ${MAX_FILE_MB} MB limit GitHub accepts per file — cannot publish (see docs/src/recipes/agent-sandbox-toolchain.md §2.9)"
  fi
done

# 3. sha256sum.txt
(
  cd "$WORK"
  : >sha256sum.txt
  for f in vendor.tar.gz bin.tar.gz; do
    if [ -f "$f" ]; then printf '%s  %s\n' "$(sha256_file "$f")" "$f" >>sha256sum.txt; fi
  done
)
say "==> sha256sum.txt:"
sed 's/^/    /' "$WORK/sha256sum.txt"

# 4. Cargo.lock.sha256 — lets the sandbox bootstrap flag a stale branch, and
#    lets SKIP_IF_UNCHANGED=1 recognise an up-to-date branch.
printf '%s\n' "$LOCK_SHA" >"$WORK/Cargo.lock.sha256"

# 5. publish
if [ "$DRY_RUN" = 1 ]; then
  mkdir -p "$ROOT/sandbox-vendor-out"
  cp "$WORK/vendor.tar.gz" "$WORK/sha256sum.txt" "$WORK/cargo-vendor-config.toml" "$WORK/Cargo.lock.sha256" "$ROOT/sandbox-vendor-out/"
  [ -f "$WORK/bin.tar.gz" ] && cp "$WORK/bin.tar.gz" "$ROOT/sandbox-vendor-out/"
  say "==> DRY_RUN=1: artifacts written to $ROOT/sandbox-vendor-out/ (not pushed)"
  exit 0
fi

say "==> publishing orphan branch $BRANCH to $REMOTE"
STAGE="$WORK/branch"
mkdir -p "$STAGE"
cp "$WORK/vendor.tar.gz" "$WORK/sha256sum.txt" "$WORK/cargo-vendor-config.toml" "$WORK/Cargo.lock.sha256" "$STAGE/"
[ -f "$WORK/bin.tar.gz" ] && cp "$WORK/bin.tar.gz" "$STAGE/"

# Build a fresh orphan history in a temporary directory, then push.
PUB="$WORK/publish"
mkdir -p "$PUB"
git -C "$PUB" init -q -b "$BRANCH"
cp "$STAGE"/* "$PUB/"
git -C "$PUB" add -A
git -C "$PUB" -c user.name="sandbox-provisioner" -c user.email="noreply@github.com" \
  commit -q -m "chore: sandbox-vendor artifacts for Cargo.lock ${LOCK_HASH}

Cargo.lock sha256: ${LOCK_SHA}
Branch: ${BRANCH}
Produced by scripts/provision_sandbox_vendor.sh"

[ -n "$REMOTE_URL" ] || resolve_remote_url
git -C "$PUB" remote add origin "$REMOTE_URL"
git -C "$PUB" push -q --force origin "$BRANCH:$BRANCH"

say "==> done: $REMOTE/$BRANCH now serves:"
git -C "$PUB" ls-tree --name-only HEAD | sed 's/^/    /'
say "    (in the sandbox: eval \"\$(./scripts/bootstrap_rust_npm.sh --env)\" will pick it up)"
