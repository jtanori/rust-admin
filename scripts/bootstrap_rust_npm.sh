#!/usr/bin/env bash
# Installs a working Rust toolchain from npm-hosted official component tarballs.
#
# SCOPE: restricted environments only (the Arena/E2B agent sandbox and similar
#   locked-down containers). On a normal dev machine or CI runner where
#   crates.io is reachable, this script is a NO-OP (it prints a message and
#   exits 0) — use rustup + cargo there. Override with --restricted to run it
#   anyway, or --no-restricted to suppress the toolchain install.
#
# Why this exists
#   Agent sandboxes on this platform expose only github.com, codeload.github.com,
#   api.github.com, registry.npmjs.org and pypi.org. sh.rustup.rs,
#   static.rust-lang.org, crates.io and apt are unreachable, and Rust is NOT
#   preinstalled. The @toolchain-bin/* npm packages are the official rust-lang
#   rust-installer component tarballs (install.sh, components, manifest.in)
#   repacked 1:1, so they install with the same script rustup uses.
#
# What you get
#   rustc, cargo, rust-std (host + wasm32-unknown-unknown), rustfmt, clippy for
#   the pinned version. ~250 MB download, ~715 MB unpacked, ~25 s on 2 vCPUs.
#
# Optional: artifacts from a `sandbox-vendor` orphan branch
#   If the repository has a `sandbox-vendor` branch (created OUTSIDE the sandbox,
#   see docs/src/recipes/agent-sandbox-toolchain.md §2.9), this script fetches it
#   over git (github.com is allowed) and uses two optional tarballs:
#     vendor.tar.gz -> ~/.cargo-vendor-<sha256(Cargo.lock)[:12]>/vendor
#                      + [source.crates-io] replacement in $CARGO_HOME/config.toml
#                      => cargo check/test/clippy --workspace --offline work
#     bin.tar.gz    -> $PREFIX/bin (flat prebuilt host binaries: trunk,
#                      wasm-bindgen, wasm-bindgen-test-runner, mdbook,
#                      cargo-nextest, ...) => trunk build, mdbook build work
#   sha256sum.txt in the branch ("<sha256>  <file>" per line) is verified when
#   present. Cargo.lock.sha256 in the branch is compared with the local lock;
#   a mismatch prints a warning (artifacts were built for a different lock).
#   Missing branch / missing tarball => a note, never a failure.
#   --vendor-only / --branch-only skips the npm toolchain install (useful when
#   the toolchain is already there); --no-vendor / --no-branch skips this part.
#
# Usage
#   eval "$(./scripts/bootstrap_rust_npm.sh --env)"   # normal use: auto-detects, prints PATH export
#   ./scripts/bootstrap_rust_npm.sh                   # same, human-readable
#   ./scripts/bootstrap_rust_npm.sh --branch-only     # branch artifacts only (toolchain present)
#   ./scripts/bootstrap_rust_npm.sh --no-vendor       # toolchain only, skip the branch
#   ./scripts/bootstrap_rust_npm.sh --restricted      # force restricted-mode behavior
#   ./scripts/bootstrap_rust_npm.sh --no-restricted   # never install; exit 0 (useful in CI)
#   RUST_VERSION=1.99.0 RUST_PREFIX=/tmp/rust ./scripts/bootstrap_rust_npm.sh
#   VENDOR_BRANCH=my-vendor-branch ./scripts/bootstrap_rust_npm.sh
#
# Environment detection
#   Auto mode probes crates.io (curl/wget/openssl, 5 s timeout) unless
#   RUST_BOOTSTRAP_FORCE=1. Unreachable => restricted: install from npm.
#   Reachable or unknown => normal: do nothing (rustup/crates.io work there).
#   Explicit flags (--restricted / --no-restricted) always win.
#
# Notes
#   * The version is resolved from rust-toolchain.toml (currently 1.99.1), then
#     falls back through nearby patches/minors; npm publishes 1.99.0 today.
#   * $PREFIX defaults to ~/.rust-<version>, which is outside the repo and is
#     NOT persisted across sandbox snapshots. Re-run this script each session.
#   * bin.tar.gz contents are trusted only after sha256sum.txt verification;
#     they are placed on PATH next to rustc. Only use a branch from a remote
#     you trust.
#   * Full protocol + host-side provisioning script: see
#     docs/src/recipes/agent-sandbox-toolchain.md (section "Provisioning a
#     vendor branch").
set -euo pipefail

HOST="${RUST_HOST:-x86_64-unknown-linux-gnu}"
WASM_TARGET="wasm32-unknown-unknown"
ENV_ONLY=0
DO_BRANCH=1
DO_TOOLCHAIN=1
# restricted mode: auto | on | off   (env override: RUST_ADMIN_RESTRICTED=1|0)
RESTRICTED="${RUST_ADMIN_RESTRICTED:-auto}"
while [ "$#" -gt 0 ]; do
  case "$1" in
    --env) ENV_ONLY=1 ;;
    --vendor-only | --branch-only) DO_TOOLCHAIN=0 ;;
    --no-vendor | --no-branch) DO_BRANCH=0 ;;
    --restricted) RESTRICTED=on ;;
    --no-restricted) RESTRICTED=off ;;
    --help | -h)
      sed -n '2,65p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "bootstrap_rust_npm: unknown option '$1' (try --help)" >&2
      exit 2
      ;;
  esac
  shift
done

die() { echo "bootstrap_rust_npm: $*" >&2; exit 1; }
say() { if [ "$ENV_ONLY" = 1 ]; then echo "$*" >&2; else echo "$*"; fi; }
have() { command -v "$1" >/dev/null 2>&1; }

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

# ---------------------------------------------------------------------------
# Restricted-environment gate.
# This script exists for sandboxes where crates.io is firewalled and rustup is
# unavailable. On a normal machine (crates.io reachable) it must stay out of
# the way: print a note and exit 0 without touching anything.
#
# Detection order: --restricted/--no-restricted > RUST_ADMIN_RESTRICTED > probe.
# Probe result: 0 = crates.io reachable (normal), 1 = blocked (restricted),
# 2 = couldn't tell (curl/wget/openssl missing) -> treated as normal.
# ---------------------------------------------------------------------------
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

# is_restricted -> 0 when this is a locked-down environment (or forced), 1 otherwise.
is_restricted() {
  case "$RESTRICTED" in
    on | 1 | true | yes) return 0 ;;
    off | 0 | false | no) return 1 ;;
  esac
  [ "${RUST_BOOTSTRAP_FORCE:-0}" = 1 ] && return 0
  local rc=0
  probe_crates_io || rc=$?
  [ "$rc" = 1 ]
}

restricted_gate() {
  if is_restricted; then
    return 0
  fi
  # Not a restricted environment: do nothing, leave the machine alone.
  say "bootstrap_rust_npm: crates.io is reachable — normal environment detected."
  say "  Restricted-sandbox tooling skipped (use rustup + cargo here)."
  say "  Force with --restricted or RUST_ADMIN_RESTRICTED=1."
  if [ "$ENV_ONLY" = 1 ]; then
    # Keep the caller's PATH intact; print a comment only.
    printf '# bootstrap_rust_npm: no-op (crates.io reachable)\n'
  fi
  exit 0
}

# ---------------------------------------------------------------------------
# Optional branch-delivered artifacts from a `sandbox-vendor` orphan branch.
# Protocol (v1): the branch holds
#   vendor.tar.gz   – `cargo vendor` output (top-level dir: vendor/)   [crates]
#   bin.tar.gz      – flat set of prebuilt host binaries (extracted to $PREFIX/bin)
#   sha256sum.txt   – "<sha256>  <filename>" lines for either/both tarballs
# The branch is fetched shallowly over git over https://github.com (allowed).
# ---------------------------------------------------------------------------
sha256_of() {
  if have sha256sum; then sha256sum "$1" | awk '{print $1}'
  elif have shasum; then shasum -a 256 "$1" | awk '{print $1}'
  else return 1; fi
}

# Extract a tar archive after rejecting absolute paths, parent traversal and
# symlinks/hardlinks that point outside (defence in depth for downloaded data).
safe_extract() {
  local archive="$1" dest="$2"
  local bad
  bad="$(tar tzf "$archive" 2>/dev/null | grep -E '(^/|(^|/)\.\.(/|$))' | head -n 1 || true)"
  [ -z "$bad" ] || die "refusing to extract $archive: unsafe path '$bad'"
  tar xzf "$archive" -C "$dest"
}

setup_branch_artifacts() {
  [ "$DO_BRANCH" = 1 ] || return 0
  [ -f "$ROOT/Cargo.lock" ] || { say "no Cargo.lock in $ROOT; skipping sandbox-vendor branch"; return 0; }
  have git || { say "git not found; skipping sandbox-vendor branch"; return 0; }

  local branch="${VENDOR_BRANCH:-sandbox-vendor}"
  local remote="${VENDOR_REMOTE:-origin}"
  local lockhash
  lockhash="$(sha256_of "$ROOT/Cargo.lock" || echo unknown)"
  lockhash="${lockhash:0:12}"
  local dest="${VENDOR_DIR:-$HOME/.cargo-vendor-$lockhash}"

  local have_vendor=0 have_bins=0
  [ -d "$dest/vendor" ] && have_vendor=1
  local bin_marker=""
  if [ -n "${PREFIX:-}" ]; then
    bin_marker="$PREFIX/.sandbox-bin-sha"
    [ -f "$bin_marker" ] && have_bins=1
  fi

  # Probe the branch without touching the working tree. This is an optional
  # refresh: a network failure must not prevent the already-installed toolchain
  # from being made available through the PATH export below.
  local branch_sha="" branch_probe_failed=0
  if ! branch_sha="$(git -C "$ROOT" ls-remote --heads "$remote" "$branch" 2>/dev/null | awk 'NR==1{print $1}')"; then
    branch_sha=""
    branch_probe_failed=1
  fi
  if [ -z "$branch_sha" ]; then
    if [ "$have_vendor" = 1 ]; then
      write_cargo_config "$dest/vendor" "$dest/cargo-vendor-config.toml" || true
      say "crates.io sources already vendored at $dest/vendor"
    fi
    if [ "$have_bins" = 1 ]; then
      say "prebuilt tools already installed in $PREFIX/bin"
    fi
    if [ "$branch_probe_failed" = 1 ]; then
      say "note: could not query '$branch' on '$remote'; skipping optional branch-artifact refresh"
      say "      (Rust itself remains usable; uncached vendor/add-on tools require a reachable branch)"
    else
      say "note: no '$branch' branch on '$remote' — workspace crates/tools unavailable"
      say "      (crates.io and GitHub releases are blocked; see docs/src/recipes/agent-sandbox-toolchain.md)"
    fi
    return 0
  fi

  local need_fetch=0
  [ "$have_vendor" = 1 ] || need_fetch=1
  if [ -n "$bin_marker" ] && { [ "$have_bins" = 0 ] || [ "$(cat "$bin_marker" 2>/dev/null)" != "$branch_sha" ]; }; then
    need_fetch=1
  fi

  if [ "$need_fetch" = 0 ]; then
    if [ "$have_vendor" = 1 ]; then
      write_cargo_config "$dest/vendor" "$dest/cargo-vendor-config.toml" || true
      say "crates.io sources already vendored at $dest/vendor"
    fi
    say "prebuilt tools already up to date in $PREFIX/bin"
    return 0
  fi

  local tmp
  tmp="$(mktemp -d)"
  say "fetching sandbox-vendor artifacts from $remote/$branch ($branch_sha)"
  if ! git -C "$ROOT" fetch --depth=1 --no-tags "$remote" "$branch" >/dev/null 2>&1; then
    say "warning: could not fetch $remote/$branch; continuing without branch artifacts"
    rm -rf "$tmp"
    return 0
  fi

  # Optional lockfile fingerprint: warn when the branch was provisioned for a
  # different Cargo.lock (the artifacts may not match local sources).
  local served_lock local_lock
  served_lock="$(git -C "$ROOT" show "FETCH_HEAD:Cargo.lock.sha256" 2>/dev/null | tr -d '[:space:]' || true)"
  if [ -n "$served_lock" ]; then
    local_lock="$(sha256_of "$ROOT/Cargo.lock" || echo unknown)"
    if [ "$served_lock" != "$local_lock" ]; then
      say "warning: $branch was built for a different Cargo.lock ($(printf '%s' "$served_lock" | cut -c1-12) vs local $(printf '%s' "$local_lock" | cut -c1-12))"
      say "         re-provision it (scripts/provision_sandbox_vendor.sh on a host / the sandbox-vendor workflow on main)"
    fi
  fi

  # Optional source-mapping snippet generated by `cargo vendor` on the host.
  local snippet=""
  if git -C "$ROOT" show "FETCH_HEAD:cargo-vendor-config.toml" >"$tmp/cargo-vendor-config.toml" 2>/dev/null; then
    snippet="$tmp/cargo-vendor-config.toml"
  fi

  # Optional checksum manifest: "<sha256>  <filename>" per line.
  declare -A sums=()
  if git -C "$ROOT" show "FETCH_HEAD:sha256sum.txt" >"$tmp/sha256sum.txt" 2>/dev/null; then
    while read -r h f; do
      [ -n "${h:-}" ] && [ -n "${f:-}" ] && sums["$f"]="$h"
    done <"$tmp/sha256sum.txt"
  fi
  verify_sum() {
    local file="$1" expected actual
    expected="${sums[$file]:-}"
    [ -n "$expected" ] || return 0
    actual="$(sha256_of "$tmp/$file" || true)"
    [ "$expected" = "$actual" ] || die "$file checksum mismatch (expected $expected, got $actual)"
  }

  # --- vendor.tar.gz -> crates.io sources + cargo source replacement ---------
  if [ "$have_vendor" = 0 ]; then
    if git -C "$ROOT" show "FETCH_HEAD:vendor.tar.gz" >"$tmp/vendor.tar.gz" 2>/dev/null; then
      verify_sum vendor.tar.gz
      mkdir -p "$dest"
      safe_extract "$tmp/vendor.tar.gz" "$dest"
      [ -d "$dest/vendor" ] || die "$dest/vendor missing after extraction (unexpected archive layout)"
      if [ -n "$snippet" ]; then cp "$snippet" "$dest/cargo-vendor-config.toml"; fi
      if write_cargo_config "$dest/vendor" "$snippet"; then
        say "vendored sources ready at $dest/vendor (source replacement configured)"
      else
        say "vendored sources ready at $dest/vendor (existing crates-io config left untouched)"
      fi
    else
      say "note: $branch has no vendor.tar.gz — workspace deps cannot be resolved"
    fi
  else
    if [ -n "$snippet" ] && [ ! -f "$dest/cargo-vendor-config.toml" ]; then
      cp "$snippet" "$dest/cargo-vendor-config.toml"
    fi
    write_cargo_config "$dest/vendor" "$snippet" || true
    say "crates.io sources already vendored at $dest/vendor"
  fi

  # --- bin.tar.gz -> prebuilt host tools (trunk, wasm-bindgen, mdbook, ...) --
  if [ -n "$bin_marker" ]; then
    if git -C "$ROOT" show "FETCH_HEAD:bin.tar.gz" >"$tmp/bin.tar.gz" 2>/dev/null; then
      verify_sum bin.tar.gz
      local members
      members="$(tar tzf "$tmp/bin.tar.gz" | tr '\n' ' ')"
      mkdir -p "$PREFIX/bin"
      safe_extract "$tmp/bin.tar.gz" "$PREFIX/bin"
      find "$PREFIX/bin" -maxdepth 1 -type f -exec chmod +x {} +
      printf '%s\n' "$branch_sha" >"$bin_marker"
      say "prebuilt tools installed into $PREFIX/bin: $members"
    else
      say "note: $branch has no bin.tar.gz — prebuilt tools (trunk/wasm-bindgen/mdbook) not installed"
    fi
  fi

  rm -rf "$tmp"
  # Drop objects fetched during the probe; the working tree was never touched.
  git -C "$ROOT" update-ref -d FETCH_HEAD >/dev/null 2>&1 || true
}

# Writes/refreshes the managed source-replacement block in $CARGO_HOME/config.toml.
# Args: <vendor_dir> [<host-generated config snippet>]
#
# The snippet (cargo-vendor-config.toml from the branch) holds one [source."…"]
# table per source (crates.io and any git+https repos), each with its own
# replace-with and a `directory = "…"` line. Every such table is rewritten to
# point at our local vendor directory (the host path is not ours). Without a
# snippet, fall back to the crates-io mapping — what plain `cargo vendor` emits.
write_cargo_config() {
  local vendor_dir="$1" snippet="${2:-}"
  local cargo_home="${CARGO_HOME:-$HOME/.cargo}"
  mkdir -p "$cargo_home"
  local cfg="$cargo_home/config.toml"
  local block_file
  block_file="$(mktemp)"

  if [ -n "$snippet" ] && [ -f "$snippet" ] && grep -q '^\[source\.' "$snippet" 2>/dev/null; then
    python3 - "$snippet" "$vendor_dir" >"$block_file" <<'PYEOF'
import re, sys

snippet_path, vendor_dir = sys.argv[1], sys.argv[2]
text = open(snippet_path).read()
# cargo vendor prints a short prose intro; keep only table blocks.
blocks = re.split(r"(?m)^(?=\[)", text)
seen, out = set(), []
for block in blocks:
    m = re.match(r"\[([^\]]+)\]", block)
    if not m:
        continue
    name = m.group(1).strip()
    if name in seen:
        continue
    seen.add(name)
    if name == "source.vendored-sources":
        block = '[source.vendored-sources]\ndirectory = "%s"\n' % vendor_dir
    else:
        block = re.sub(r'(?m)^(\s*directory\s*=\s*).*$', r'\1"%s"' % vendor_dir, block)
    out.append(block.rstrip("\n"))
print("\n\n".join(out))
PYEOF
  else
    printf '[source.crates-io]\nreplace-with = "vendored-sources"\n\n[source.vendored-sources]\ndirectory = "%s"\n' "$vendor_dir" >"$block_file"
  fi

  # Keep anything the user already put there, but replace our own block.
  if [ -f "$cfg" ]; then
    if grep -q '^\[source\.' "$cfg" && ! grep -q '# >>> rust-admin sandbox vendor' "$cfg"; then
      say "warning: $cfg already configures a source replacement; leaving it untouched"
      rm -f "$block_file"
      return 1
    fi
    python3 - "$cfg" <<'PYEOF' 2>/dev/null || true
import re, sys
path = sys.argv[1]
text = open(path).read()
text = re.sub(r"\n?# >>> rust-admin sandbox vendor.*?# <<< rust-admin sandbox vendor\n?", "\n", text, flags=re.S)
open(path, "w").write(text)
PYEOF
  fi
  {
    printf '# >>> rust-admin sandbox vendor (managed by scripts/bootstrap_rust_npm.sh)\n'
    cat "$block_file"
    printf '# <<< rust-admin sandbox vendor\n'
  } >>"$cfg"
  rm -f "$block_file"
}

restricted_gate

have tar || die "tar is required"

pinned=""
if [ -f "$ROOT/rust-toolchain.toml" ]; then
  pinned="$(sed -n 's/^ *channel *= *"\([^"]*\)".*/\1/p' "$ROOT/rust-toolchain.toml" | head -n 1)"
fi

# Candidate versions, in preference order: RUST_VERSION override, the pinned
# channel, then earlier patches and the previous minor.
candidates() {
  local v="${RUST_VERSION:-$pinned}"
  [ -n "$v" ] || v="1.99.0"
  echo "$v"
  if [[ "$v" =~ ^([0-9]+)\.([0-9]+)\.([0-9]+)$ ]]; then
    local maj="${BASH_REMATCH[1]}" min="${BASH_REMATCH[2]}" pat="${BASH_REMATCH[3]}"
    local d
    for d in 1 2 3 4; do
      [ "$pat" -ge "$d" ] && echo "$maj.$min.$((pat - d))"
    done
    [ "$min" -ge 1 ] && echo "$maj.$((min - 1)).0"
  fi
}

resolve_version() {
  local v
  while read -r v; do
    [ -n "$v" ] || continue
    if npm view "@toolchain-bin/rustc-$v-$HOST" version >/dev/null 2>&1; then
      echo "$v"
      return 0
    fi
  done < <(candidates)
  return 1
}

VERSION=""
PREFIX="${RUST_PREFIX:-}"
if [ "$DO_TOOLCHAIN" = 1 ]; then
  have npm || die "npm is required (node/npm are preinstalled in the sandbox)"
  VERSION="$(resolve_version)" ||
    die "no @toolchain-bin/rustc-* package on npm for $HOST (tried: $(candidates | tr '\n' ' '))"
  PREFIX="${RUST_PREFIX:-$HOME/.rust-$VERSION}"
elif [ -z "$PREFIX" ] && have npm; then
  # --branch-only: locate an existing toolchain prefix so bin.tar.gz can land there.
  VERSION="$(resolve_version || true)"
  [ -n "$VERSION" ] && PREFIX="$HOME/.rust-$VERSION"
fi
[ -n "$PREFIX" ] || say "note: toolchain prefix unknown (no npm/RUST_PREFIX) — prebuilt tools cannot be installed"

if [ "$DO_TOOLCHAIN" = 0 ]; then
  setup_branch_artifacts
  exit 0
fi

COMPONENTS=(
  "rustc-$VERSION-$HOST"
  "cargo-$VERSION-$HOST"
  "rust-std-$VERSION-$HOST"
  "rust-std-$VERSION-$WASM_TARGET"
  "rustfmt-$VERSION-$HOST"
  "clippy-$VERSION-$HOST"
)

is_complete() {
  [ -x "$PREFIX/bin/rustc" ] &&
    [ -x "$PREFIX/bin/cargo" ] &&
    [ -x "$PREFIX/lib/rustlib/$HOST/bin/rust-lld" ] &&
    [ -d "$PREFIX/lib/rustlib/$WASM_TARGET" ]
}

if is_complete; then
  say "toolchain already installed at $PREFIX"
else
  WORK="$(mktemp -d)"
  trap 'rm -rf "$WORK"' EXIT
  say "installing Rust $VERSION into $PREFIX (npm-hosted rust-installer components)"
  for component in "${COMPONENTS[@]}"; do
    pkg="@toolchain-bin/$component"
    say "» fetching $pkg"
    tgz="$(cd "$WORK" && npm pack "$pkg" --silent | tail -n 1)"
    [ -f "$WORK/$tgz" ] || die "npm pack $pkg did not produce a tarball"
    dir="$WORK/${tgz%.tgz}"
    mkdir -p "$dir"
    tar xzf "$WORK/$tgz" -C "$dir"
    [ -f "$dir/package/install.sh" ] || die "$pkg is not a rust-installer tarball"
    (cd "$dir/package" && chmod +x install.sh && ./install.sh --prefix="$PREFIX" --disable-ldconfig >/dev/null)
  done
  # `npm pack` normalizes every file mode to 0644. install.sh restores +x for
  # bin/* only, so the nested linkers stay non-executable and wasm32 builds die
  # with: could not exec the linker `rust-lld`: Permission denied (os error 13).
  find "$PREFIX/lib/rustlib" -type f -path '*/bin/*' -exec chmod +x {} +
fi

say "$("$PREFIX/bin/rustc" --version)"
say "$("$PREFIX/bin/cargo" --version)"

setup_branch_artifacts

if [ "$ENV_ONLY" = 1 ]; then
  printf 'export PATH="%s/bin:$PATH"\n' "$PREFIX"
else
  echo "add to PATH:  export PATH=\"$PREFIX/bin:\$PATH\""
fi
