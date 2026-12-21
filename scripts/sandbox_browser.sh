#!/usr/bin/env bash
# Provisions a real headless Chromium in a restricted sandbox, so an agent can
# actually look at a rendered page instead of guessing about it.
#
# SCOPE: restricted environments only (the Arena/E2B agent sandbox and similar
#   locked-down containers) where `apt` and the Playwright CDN are blocked and no
#   browser is preinstalled. On a normal dev machine or CI runner this script is a
#   NO-OP when it finds an existing Chrome/Chromium; there is deliberately no CI
#   job that runs it.
#
# Why this exists
#   The sandbox exposes only github.com, codeload.github.com, api.github.com,
#   registry.npmjs.org and pypi.org. That rules out `apt install chromium`, the
#   Playwright download host, and every GitHub release asset — which used to leave
#   UI work with no way to verify behaviour, only source reading. The npm registry
#   does carry a self-contained build: @sparticuz/chromium ships the Chromium
#   binary plus the NSS/NSPR/Expat shared libraries it links against.
#
# What you get
#   <dir>/chromium      headless Chrome binary (executable)
#   <dir>/al2023/lib    the shared libraries it needs (LD_LIBRARY_PATH)
#   <dir>/node_modules  @sparticuz/chromium + puppeteer-core (a pure-JS driver —
#                       nothing else is downloaded, unlike `npm i puppeteer`)
#
# Usage
#   eval "$(./scripts/sandbox_browser.sh --env)"   # exports LD_LIBRARY_PATH + CHROMIUM_PATH
#   ./scripts/sandbox_browser.sh                   # same, human-readable
#   ./scripts/sandbox_browser.sh --force           # re-provision even if it already works
#   ./scripts/sandbox_browser.sh --print-env       # print the exports without provisioning
#   BROWSER_DIR=/tmp/b ./scripts/sandbox_browser.sh
#   CHROMIUM_VERSION=158.0.1 PUPPETEER_VERSION=26 ./scripts/sandbox_browser.sh
#
# Then, from a script in the repo:
#   import puppeteer from 'puppeteer-core';
#   const browser = await puppeteer.launch({
#     executablePath: process.env.CHROMIUM_PATH,   // or the path printed above
#     args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'],
#   });
#
# Notes
#   * Everything lands under $BROWSER_DIR (default /tmp/rust-admin-browser), which
#     is OUTSIDE the repo and is NOT persisted across sandbox snapshots. Re-run this
#     script each session; it is idempotent, and a warm directory costs ~0 s.
#   * Without LD_LIBRARY_PATH the binary dies with
#     "libnspr4.so: cannot open shared object file"; with it `ldd` reports zero
#     missing libraries. The library set is the Amazon Linux 2023 build, which runs
#     fine on this Debian 12 image (Chromium is Chromium; only the libc-adjacent
#     shared objects are bundled).
#   * `playwright install` still cannot work here (its CDN is blocked); this is an
#     independent path, not a Playwright installation.
#   * bin/fonts.tar.br and bin/swiftshader.tar.br are not extracted: fonts only
#     matter for pixel-accurate screenshots, swiftshader only for WebGL. Decode them
#     the same way if a check needs them.
#   * Version resolution: @sparticuz/chromium tracks upstream Chromium releases, so
#     anything reasonably current works; the default below is the pair verified on
#     2026-12-21.
set -euo pipefail

BROWSER_DIR="${BROWSER_DIR:-/tmp/rust-admin-browser}"
CHROMIUM_VERSION="${CHROMIUM_VERSION:-158.0.1}"
PUPPETEER_VERSION="${PUPPETEER_VERSION:-26}"
MODE="human"
FORCE=0

for arg in "$@"; do
  case "$arg" in
    --env) MODE="env" ;;
    --force) FORCE=1 ;;
    --print-env) MODE="print-env" ;;
    --help | -h)
      sed -n '2,55p' "${BASH_SOURCE[0]}" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "unknown argument: $arg (try --help)" >&2
      exit 2
      ;;
  esac
done

say() { [ "$MODE" = "human" ] && echo "$@" >&2 || true; }
die() {
  echo "sandbox_browser: $*" >&2
  exit 1
}

# Print the exports a caller needs. LC_ALL keeps the path printable if it ever
# contains unusual characters; quoting is handled below.
print_exports() {
  local exe="$1" libs="$2"
  case "$MODE" in
    env | print-env)
      # A system browser needs no private library path; do not export a stray one.
      if [ -n "$libs" ]; then
        printf 'export LD_LIBRARY_PATH=%q\n' "${libs}${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
      fi
      printf 'export CHROMIUM_PATH=%q\n' "$exe"
      printf 'export PUPPETEER_EXECUTABLE_PATH=%q\n' "$exe"
      ;;
    human)
      printf '  executable : %s\n' "$exe"
      if [ -n "$libs" ]; then printf '  libraries  : %s\n' "$libs"; fi
      ;;
  esac
}

# A browser already on PATH wins: no install needed (dev machines, CI images).
find_system_browser() {
  local candidate
  for candidate in google-chrome google-chrome-stable chromium chromium-browser chrome; do
    if command -v "$candidate" >/dev/null 2>&1; then
      command -v "$candidate"
      return 0
    fi
  done
  return 1
}

if [ "$MODE" = "print-env" ]; then
  if [ -x "$BROWSER_DIR/chromium" ]; then
    print_exports "$BROWSER_DIR/chromium" "$BROWSER_DIR/al2023/lib"
  else
    die "$BROWSER_DIR/chromium is not provisioned yet; run without --print-env first"
  fi
  exit 0
fi

if system_browser="$(find_system_browser)" && [ "$FORCE" -eq 0 ]; then
  say "system browser found, nothing to provision:"
  print_exports "$system_browser" "${LD_LIBRARY_PATH:-}"
  exit 0
fi

command -v npm >/dev/null 2>&1 ||
  die "npm is not on PATH; this recipe needs the npm registry (the sandbox has it)"

# Fast path: a working binary from a previous run. `--version` is the only honest
# check — the files can exist and still be unusable without LD_LIBRARY_PATH.
if [ "$FORCE" -eq 0 ] && [ -x "$BROWSER_DIR/chromium" ] && [ -d "$BROWSER_DIR/al2023/lib" ]; then
  if LD_LIBRARY_PATH="$BROWSER_DIR/al2023/lib${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
    "$BROWSER_DIR/chromium" --version >/dev/null 2>&1; then
    say "already provisioned (use --force to reinstall):"
    print_exports "$BROWSER_DIR/chromium" "$BROWSER_DIR/al2023/lib"
    exit 0
  fi
  say "existing install is unusable; reprovisioning"
fi

mkdir -p "$BROWSER_DIR"

say "installing @sparticuz/chromium@$CHROMIUM_VERSION + puppeteer-core@$PUPPETEER_VERSION into $BROWSER_DIR"
npm install \
  --prefix "$BROWSER_DIR" \
  --no-audit --no-fund --no-package-lock --loglevel=error \
  "@sparticuz/chromium@$CHROMIUM_VERSION" "puppeteer-core@$PUPPETEER_VERSION" >/dev/null

pkg="$BROWSER_DIR/node_modules/@sparticuz/chromium"
[ -d "$pkg/bin" ] || die "unexpected package layout: $pkg/bin is missing"

# Decompress the Brotli payloads with node's zlib (the repo cannot assume a
# `brotli` CLI exists).
say "unpacking chromium.br + al2023.tar.br"
node -e '
  const fs = require("fs");
  const path = require("path");
  const zlib = require("zlib");
  const [bin, out] = process.argv.slice(1);
  const decode = (name) =>
    zlib.brotliDecompressSync(fs.readFileSync(path.join(bin, name)));
  fs.writeFileSync(path.join(out, "chromium"), decode("chromium.br"), { mode: 0o755 });
  fs.writeFileSync(path.join(out, "al2023.tar"), decode("al2023.tar.br"));
' "$pkg/bin" "$BROWSER_DIR"

# The archive holds a bare `lib/` tree (no top-level directory), so it is unpacked
# into a directory of our own naming.
rm -rf "$BROWSER_DIR/al2023"
mkdir -p "$BROWSER_DIR/al2023"
tar xf "$BROWSER_DIR/al2023.tar" -C "$BROWSER_DIR/al2023"
rm -f "$BROWSER_DIR/al2023.tar"
rm -rf "$BROWSER_DIR/lib"

exe="$BROWSER_DIR/chromium"
libs="$BROWSER_DIR/al2023/lib"
[ -x "$exe" ] || die "expected an executable at $exe"
[ -d "$libs" ] || die "expected shared libraries at $libs"

# Fail loudly here rather than inside the caller's first page load.
missing="$(LD_LIBRARY_PATH="$libs" ldd "$exe" 2>/dev/null | grep -c 'not found' || true)"
[ "${missing:-0}" -eq 0 ] ||
  die "$missing shared libraries are still missing with LD_LIBRARY_PATH=$libs"

version="$(LD_LIBRARY_PATH="$libs" "$exe" --version 2>&1)" ||
  die "the browser does not start: $version"

say "ready: $version"
print_exports "$exe" "$libs"
