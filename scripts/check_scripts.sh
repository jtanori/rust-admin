#!/usr/bin/env bash
# Checks the scripts in this directory without network access and without
# downloading anything.
#
#   * `bash -n` on every scripts/*.sh — catches the syntax errors that would
#     otherwise surface the first time somebody runs a script.
#   * Safety behaviour of scripts/sandbox_browser.sh: it provisions into a
#     directory it is pointed at, so a mistyped BROWSER_DIR must be refused and
#     nothing outside its own subtree may be deleted. Those refusals, the export
#     format and the completeness of --help are asserted here. No browser is
#     installed, no npm package is fetched, and no page is loaded — the whole run
#     takes well under a second.
#
# Used by scripts/verify.sh and by CI (.github/workflows/ci.yml). See issue #117.
#
# Portability: POSIX tools only (find, awk, grep -E, cksum). Exercised on Linux
# here; the macOS path is untested.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

failures=0
pass() { printf '  ✓ %s\n' "$1"; }
bad() {
  printf '  ✗ %s\n' "$1" >&2
  failures=$((failures + 1))
}

tmp="$(mktemp -d)"
cleanup() {
  chmod -R u+rwX "$tmp" 2>/dev/null || true
  rm -rf "$tmp"
}
trap cleanup EXIT

last_line() { printf '%s\n' "$1" | tail -1; }

# Run a command, capture combined output and status without tripping `set -e`.
run() {
  set +e
  OUT="$("$@" 2>&1)"
  RC=$?
  set -e
}

assert_rc() { # want, description
  if [ "$RC" -eq "$1" ]; then
    pass "$2"
  else
    bad "$2 (want rc $1, got $RC): $(last_line "$OUT")"
  fi
}

assert_contains() { # needle, description
  case "$OUT" in
    *"$1"*) pass "$2" ;;
    *) bad "$2 (output does not mention '$1'): $(last_line "$OUT")" ;;
  esac
}

assert_lacks() { # needle, description
  case "$OUT" in
    *"$1"*) bad "$2 (output unexpectedly mentions '$1')" ;;
    *) pass "$2" ;;
  esac
}

# ---------------------------------------------------------------------------
# 1. Syntax of every script
# ---------------------------------------------------------------------------
shopt -s nullglob
scripts=(scripts/*.sh)
shopt -u nullglob
if [ ${#scripts[@]} -eq 0 ]; then
  bad "no scripts found under scripts/"
fi
for script in "${scripts[@]}"; do
  if OUT="$(bash -n "$script" 2>&1)"; then
    pass "syntax: $script"
  else
    bad "syntax: $script — $(last_line "$OUT")"
  fi
done

browser="$ROOT/scripts/sandbox_browser.sh"
if [ ! -x "$browser" ]; then
  bad "scripts/sandbox_browser.sh is missing or not executable"
  printf '\n%d check(s) failed\n' "$failures" >&2
  exit 1
fi

# A system Chrome must never short-circuit these checks: CI images have one, and it
# would answer the refusal cases with an install short-circuit instead of a refusal.
sb_env() { env -u LD_LIBRARY_PATH -u CHROMIUM_PATH -u PUPPETEER_EXECUTABLE_PATH \
  SANDBOX_BROWSER_IGNORE_SYSTEM=1 "$@"; }

# ---------------------------------------------------------------------------
# 2. --help is complete (it once printed a fixed line range and ended
#    mid-sentence when the header grew)
# ---------------------------------------------------------------------------
header_block="$(awk 'NR > 1 { if ($0 !~ /^#/) exit; sub(/^# ?/, ""); print }' "$browser")"
run sb_env "$browser" --help
assert_rc 0 "--help exits 0"
if [ -n "$header_block" ] && [ "$OUT" = "$header_block" ]; then
  pass "--help prints the header comment in full"
else
  bad "--help does not match the header comment ($(printf '%s\n' "$OUT" | wc -l) vs $(printf '%s\n' "$header_block" | wc -l) lines)"
fi

# ---------------------------------------------------------------------------
# 3. Argument and refusal behaviour
# ---------------------------------------------------------------------------
run sb_env "$browser" --definitely-not-a-flag
assert_rc 2 "an unknown flag exits 2"

run sb_env BROWSER_DIR=/ "$browser"
assert_rc 1 "BROWSER_DIR=/ is refused"
assert_contains "refusing to use" "…and the refusal names the path"

mkdir -p "$tmp/home"
run sb_env BROWSER_DIR="$tmp/home" HOME="$tmp/home" "$browser"
assert_rc 1 "BROWSER_DIR=\$HOME is refused"

# Unreadable directories must not be mistaken for empty ones. Running as root
# bypasses permissions, so the check is skipped there rather than lying.
if [ "$(id -u)" -ne 0 ]; then
  mkdir -p "$tmp/unreadable"
  chmod 000 "$tmp/unreadable"
  run sb_env BROWSER_DIR="$tmp/unreadable" "$browser"
  assert_rc 1 "an unreadable BROWSER_DIR is refused"
  chmod 700 "$tmp/unreadable"
else
  printf '  · skipped unreadable-directory check (running as root)\n'
fi

# The regression this file exists for: pointing the script at somebody else's
# directory must fail *and* leave that directory untouched.
foreign="$tmp/foreign"
mkdir -p "$foreign/lib" "$foreign/node_modules"
printf 'do not delete me\n' >"$foreign/lib/keepme.txt"
printf '{"name":"someone-elses-project"}\n' >"$foreign/package.json"
# cksum is POSIX, so this also works on a macOS dev machine (md5sum does not).
before="$(cd "$foreign" && find . -type f -exec cksum {} + | sort)"
run sb_env BROWSER_DIR="$foreign" "$browser"
assert_rc 1 "a non-empty directory the script did not create is refused"
assert_contains "not created by this script" "…with a message that explains why"
after="$(cd "$foreign" && find . -type f -exec cksum {} + | sort)"
if [ "$before" = "$after" ]; then
  pass "the refused directory is byte-identical afterwards"
else
  bad "the refused directory changed while being refused"
fi

run sb_env BROWSER_DIR="$foreign" "$browser" --force
assert_rc 1 "--force does not override the ownership refusal"

# ---------------------------------------------------------------------------
# 4. --print-env contract
# ---------------------------------------------------------------------------
run sb_env BROWSER_DIR="$tmp/never" "$browser" --print-env
assert_rc 1 "--print-env refuses an unprovisioned directory"
assert_contains "not provisioned" "…and says so"

fake="$tmp/fake"
mkdir -p "$fake/al2023/lib"
printf '#!/bin/sh\necho "Chromium 0.0.0.0 (stub)"\n' >"$fake/chromium"
chmod +x "$fake/chromium"
: >"$fake/al2023/lib/libnss3.so"
run sb_env BROWSER_DIR="$fake" "$browser" --print-env
assert_rc 0 "--print-env works on a provisioned directory"
assert_contains "export LD_LIBRARY_PATH=" "…exports LD_LIBRARY_PATH"
assert_contains "export CHROMIUM_PATH=" "…exports CHROMIUM_PATH"
assert_lacks "PUPPETEER_EXECUTABLE_PATH" "…and does not export a variable puppeteer-core ignores"

run sb_env BROWSER_DIR="$fake" "$browser" --env
assert_rc 0 "--env works on a provisioned directory"
assert_contains "export LD_LIBRARY_PATH=" "…exports LD_LIBRARY_PATH there too"
assert_contains "export CHROMIUM_PATH=" "…exports CHROMIUM_PATH there too"

# ---------------------------------------------------------------------------
# 5. No delete outside the script's own subtree
#
# Scoped to sandbox_browser.sh — the other scripts are only syntax-checked here.
# This script provisions into a caller-supplied directory, so its deletes are the
# ones that can reach somebody else's files. Two rules, because one pattern cannot
# express both constraints:
#   A. an rm that mentions $BROWSER_DIR may only reach $BROWSER_DIR/al2023;
#   B. a recursive rm (short flags or --recursive) may only reach that subtree.
# Rule A catches non-recursive deletes of the caller's files; rule B catches
# recursive deletes anywhere else.
# ---------------------------------------------------------------------------
rm_lines="$(grep -nE '(^|[^#[:alnum:]_])rm[[:space:]]' "$browser" | grep -vE '^[0-9]+:[[:space:]]*#' || true)"

if [ -z "$rm_lines" ]; then
  # A canary: if the scan finds nothing, the pattern is broken and the guards
  # below would pass vacuously. That silent-nothing is how this hole survived the
  # first review round.
  bad "found no rm commands in sandbox_browser.sh — the source scan is broken"
else
  outside="$(printf '%s\n' "$rm_lines" | grep '\$BROWSER_DIR' \
    | sed 's|\$BROWSER_DIR/al2023||g' | grep '\$BROWSER_DIR' || true)"
  if [ -z "$outside" ]; then
    pass "no rm reaches the caller's files outside \$BROWSER_DIR/al2023"
  else
    bad "rm reaches the caller's files: $(printf '%s\n' "$outside" | head -1)"
  fi

  recursive_deletes="$(printf '%s\n' "$rm_lines" | grep -E '(-[[:alpha:]]*[rR]|--recursive)' || true)"
  undirected="$(printf '%s\n' "$recursive_deletes" | grep -v '\$BROWSER_DIR/al2023' || true)"
  if [ -z "$undirected" ]; then
    pass "every recursive delete stays inside \$BROWSER_DIR/al2023"
  else
    bad "recursive delete outside \$BROWSER_DIR/al2023: $(printf '%s\n' "$undirected" | head -1)"
  fi

  # Second canary: the recursive pattern must still match the cleanup we ship.
  if printf '%s\n' "$recursive_deletes" | grep -q '\$BROWSER_DIR/al2023'; then
    pass "the recursive-delete pattern matches the cleanup this script ships"
  else
    bad "the recursive-delete pattern misses the cleanup this script ships — the guard is not working"
  fi
fi

if [ "$failures" -ne 0 ]; then
  printf '\n%d check(s) failed\n' "$failures" >&2
  exit 1
fi
printf '  checks passed\n'
