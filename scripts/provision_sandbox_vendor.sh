#!/usr/bin/env bash
# Provisions the orphan `sandbox-vendor` branch that the Arena sandbox bootstrap
# (scripts/bootstrap_rust_npm.sh) consumes. RUN THIS OUTSIDE THE SANDBOX, on a
# machine with open network (crates.io + GitHub releases reachable), after
# `cargo`/`rustc` are installed.
#
# SCOPE: this is the host-side half of the restricted-sandbox tooling. It is
# meant for maintainers/CI on a normal machine; it refuses to run in a
# restricted environment (crates.io unreachable) unless FORCE=1 — inside the
# sandbox `cargo vendor` cannot work anyway. `--help` shows options.
#
# What it publishes (branch layout, protocol v1):
#   vendor.tar.gz  – `cargo vendor` output (top-level dir: vendor/)
#   bin.tar.gz     – flat prebuilt x86_64-unknown-linux-gnu tools -> $PREFIX/bin
#                    (present only if at least one tool is found)
#   sha256sum.txt  – "<sha256>  <file>" per line for the tarballs above
#
# Tools packed into bin.tar.gz (override with BIN_NAMES="a b c"):
#   trunk wasm-bindgen mdbook cargo-nextest
# Each is looked up as a PATH command, or via the cargo/bin/ prefix used by
# `cargo install --root ~/.rust-1.99.0`; see BIN_EXTRA to add explicit paths.
#
# Usage:
#   ./scripts/provision_sandbox_vendor.sh            # vendor + whatever tools are found
#   WITH_BINS=0 ./scripts/provision_sandbox_vendor.sh   # vendor.tar.gz only
#   BIN_NAMES="trunk wasm-bindgen" ./scripts/provision_sandbox_vendor.sh
#   BIN_EXTRA="cargo/trunk cargo/wasm-bindgen" ./scripts/provision_sandbox_vendor.sh
#   VENDOR_BRANCH=my-branch VENDOR_REMOTE=origin ./scripts/provision_sandbox_vendor.sh
#   DRY_RUN=1 ./scripts/provision_sandbox_vendor.sh  # build tarballs in ./sandbox-vendor-out/ only
#   ./scripts/provision_sandbox_vendor.sh --help
#
# Environment check: probes crates.io (5 s) and exits 0 with a note if it is
# unreachable (restricted sandbox — nothing to do here). FORCE=1 overrides.
#
# Notes:
#   * Never touches your current branch or working tree (uses a temporary
#     worktree + gh api / git push --force to the orphan branch).
#   * wasm-bindgen CLI must match the `wasm-bindgen` crate version in Cargo.lock.
#   * Run from the repository root (or any subdirectory; ROOT is derived).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

BRANCH="${VENDOR_BRANCH:-sandbox-vendor}"
REMOTE="${VENDOR_REMOTE:-origin}"
WITH_BINS="${WITH_BINS:-1}"
BIN_NAMES="${BIN_NAMES:-trunk wasm-bindgen mdbook cargo-nextest}"
BIN_EXTRA="${BIN_EXTRA:-}"
DRY_RUN="${DRY_RUN:-0}"
FORCE="${FORCE:-0}"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --help | -h)
      sed -n '2,39p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    --force) FORCE=1 ;;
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

WORK="$(mktemp -d)"
cleanup() { rm -rf "$WORK"; }
trap cleanup EXIT

LOCK_HASH="$(sha256_file Cargo.lock)"
LOCK_HASH="${LOCK_HASH:0:12}"
say "==> vendoring crates for Cargo.lock ${LOCK_HASH} ($(grep -c '^\[\[package\]\]' Cargo.lock) packages in lock)"

# 1. cargo vendor -> vendor.tar.gz (top-level dir: vendor/)
#    The generated config lists every source mapping (crates.io, and any
#    git+https repos); it is published as cargo-vendor-config.toml so the
#    sandbox bootstrap can apply the same replacements.
cargo vendor "$WORK/vendor" >"$WORK/cargo-vendor-config.toml"
tar -C "$WORK" -czf "$WORK/vendor.tar.gz" vendor
rm -rf "$WORK/vendor"
say "    vendor.tar.gz: $(du -h "$WORK/vendor.tar.gz" | awk '{print $1}')"
say "    source mappings recorded: $(grep -c '^\[source\.' "$WORK/cargo-vendor-config.toml")"

# 2. bin.tar.gz – flat prebuilt host tools
make_bin_tarball() {
  local stage="$WORK/bin"
  mkdir -p "$stage"
  local found="" name path
  for name in $BIN_NAMES; do
    path=""
    if have "$name"; then
      path="$(command -v "$name")"
    elif [ -x "$HOME/.cargo/bin/$name" ]; then
      path="$HOME/.cargo/bin/$name"
    fi
    if [ -n "$path" ] && [ -f "$path" ]; then
      cp "$path" "$stage/$name"
      found="$found $name"
    else
      say "    note: tool '$name' not found on PATH or ~/.cargo/bin — not packaged"
    fi
  done
  # BIN_EXTRA: whitespace-separated paths relative to ROOT, e.g. "cargo/trunk"
  for path in $BIN_EXTRA; do
    [ -f "$ROOT/$path" ] || { say "    note: BIN_EXTRA path '$path' not found — skipped"; continue; }
    cp "$ROOT/$path" "$stage/$(basename "$path")"
    found="$found $(basename "$path")"
  done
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
fi

# 3. sha256sum.txt
(
  cd "$WORK"
  : >sha256sum.txt
  for f in vendor.tar.gz bin.tar.gz; do
    [ -f "$f" ] && printf '%s  %s\n' "$(sha256_file "$f")" "$f" >>sha256sum.txt
  done
)
say "==> sha256sum.txt:"
sed 's/^/    /' "$WORK/sha256sum.txt"

# 4. publish
if [ "$DRY_RUN" = 1 ]; then
  mkdir -p "$ROOT/sandbox-vendor-out"
  cp "$WORK/vendor.tar.gz" "$WORK/sha256sum.txt" "$WORK/cargo-vendor-config.toml" "$ROOT/sandbox-vendor-out/"
  [ -f "$WORK/bin.tar.gz" ] && cp "$WORK/bin.tar.gz" "$ROOT/sandbox-vendor-out/"
  say "==> DRY_RUN=1: artifacts written to $ROOT/sandbox-vendor-out/ (not pushed)"
  exit 0
fi

say "==> publishing orphan branch $BRANCH to $REMOTE"
STAGE="$WORK/branch"
mkdir -p "$STAGE"
cp "$WORK/vendor.tar.gz" "$WORK/sha256sum.txt" "$WORK/cargo-vendor-config.toml" "$STAGE/"
[ -f "$WORK/bin.tar.gz" ] && cp "$WORK/bin.tar.gz" "$STAGE/"

# Build a fresh orphan history in a temporary directory, then push.
PUB="$WORK/publish"
mkdir -p "$PUB"
git -C "$PUB" init -q -b "$BRANCH"
cp "$STAGE"/* "$PUB/"
git -C "$PUB" add -A
git -C "$PUB" -c user.name="sandbox-provisioner" -c user.email="noreply@github.com" \
  commit -q -m "chore: sandbox-vendor artifacts for Cargo.lock ${LOCK_HASH}

Cargo.lock sha256: $(sha256_file Cargo.lock)
Branch: ${BRANCH}
Produced by scripts/provision_sandbox_vendor.sh"

REMOTE_URL="$(git -C "$ROOT" remote get-url "$REMOTE" 2>/dev/null)" ||
  die "could not resolve remote '$REMOTE' (git remote get-url failed)"
git -C "$PUB" remote add origin "$REMOTE_URL"
git -C "$PUB" push -q --force origin "$BRANCH:$BRANCH"

say "==> done: $REMOTE/$BRANCH now serves:"
git -C "$PUB" ls-tree --name-only HEAD | sed 's/^/    /'
say "    (in the sandbox: eval \"\$(./scripts/bootstrap_rust_npm.sh --env)\" will pick it up)"
