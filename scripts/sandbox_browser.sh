#!/usr/bin/env bash
# Provisions a real headless Chromium in a restricted sandbox, so an agent can
# actually look at a rendered page instead of guessing about it.
#
# SCOPE: restricted environments only (the Arena/E2B agent sandbox and similar
#   locked-down containers) where `apt` and the Playwright CDN are blocked and no
#   browser is preinstalled. On a normal dev machine or CI runner an existing
#   Chrome/Chromium on PATH short-circuits the download. There is deliberately no
#   CI job that runs this.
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
#   Roughly 76 MB of download and ~320 MB on disk (the binary itself is ~211 MB
#   once Brotli is decoded); a cold run takes ~8 s here, a warm re-run ~0 s.
#
# Usage
#   eval "$(./scripts/sandbox_browser.sh --env)"   # exports LD_LIBRARY_PATH + CHROMIUM_PATH
#   ./scripts/sandbox_browser.sh                   # same, human-readable
#   ./scripts/sandbox_browser.sh --force           # re-provision even if it already works
#   ./scripts/sandbox_browser.sh --print-env       # print the exports without provisioning
#   BROWSER_DIR=/tmp/b ./scripts/sandbox_browser.sh
#   CHROMIUM_VERSION=158.0.1 PUPPETEER_VERSION=26 ./scripts/sandbox_browser.sh
#
# Then, from a script in the repo — note that puppeteer-core requires an explicit
# executablePath; it does NOT read PUPPETEER_EXECUTABLE_PATH:
#   import puppeteer from 'puppeteer-core';
#   const browser = await puppeteer.launch({
#     executablePath: process.env.CHROMIUM_PATH,
#     args: ['--no-sandbox', '--disable-dev-shm-usage', '--disable-gpu'],
#   });
#
# Notes
#   * $BROWSER_DIR (default /tmp/rust-admin-browser) is OUTSIDE the repo and is
#     NOT persisted across sandbox snapshots. Re-run this script each session; it
#     is idempotent, and a warm directory costs ~0 s.
#   * The script OWNS that directory. It marks it with a .sandbox-browser-dir file
#     and refuses to install into a non-empty directory it did not create, so a
#     mistyped BROWSER_DIR cannot overwrite someone else's package.json or delete
#     their files. It also refuses "/" and $HOME outright.
#   * Without LD_LIBRARY_PATH the binary dies with
#     "libnspr4.so: cannot open shared object file"; with it `ldd` reports zero
#     missing libraries. The library set is the Amazon Linux 2023 build, which runs
#     fine on this Debian 12 image (Chromium is Chromium; only the libc-adjacent
#     shared objects are bundled).
#   * `playwright install` still cannot work here (its CDN is blocked); this is an
#     independent path, not a Playwright installation.
#   * bin/fonts.tar.br and bin/swiftshader.tar.br are not extracted: fonts only
#     matter for pixel-accurate screenshots, swiftshader only for WebGL. Decode
#     them the same way if a check needs them.
#   * Version resolution: @sparticuz/chromium tracks upstream Chromium releases, so
#     anything reasonably current works; the default below is the pair verified on
#     2026-12-21.
#   * SANDBOX_BROWSER_IGNORE_SYSTEM=1 skips the system-browser shortcut, so the
#     refusal and export checks in scripts/check_scripts.sh are not masked by a
#     Chrome/Chromium that happens to be installed on the machine (CI images have
#     one).
set -euo pipefail

BROWSER_DIR="${BROWSER_DIR:-/tmp/rust-admin-browser}"
CHROMIUM_VERSION="${CHROMIUM_VERSION:-158.0.1}"
PUPPETEER_VERSION="${PUPPETEER_VERSION:-26}"
MARKER=".sandbox-browser-dir"
MODE="human"
FORCE=0

for arg in "$@"; do
  case "$arg" in
    --env) MODE="env" ;;
    --force) FORCE=1 ;;
    --print-env) MODE="print-env" ;;
    --help | -h)
      # Everything above the first non-comment line, so the range never drifts.
      awk 'NR > 1 { if ($0 !~ /^#/) exit; sub(/^# ?/, ""); print }' "${BASH_SOURCE[0]}"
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

# Print the exports a caller needs, quoted so `eval` is safe even for paths with
# spaces.
print_exports() {
  local exe="$1" libs="$2"
  case "$MODE" in
    env | print-env)
      # A system browser needs no private library path; do not export a stray one.
      if [ -n "$libs" ]; then
        printf 'export LD_LIBRARY_PATH=%q\n' "${libs}${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}"
      fi
      printf 'export CHROMIUM_PATH=%q\n' "$exe"
      ;;
    human)
      printf '  executable : %s\n' "$exe"
      if [ -n "$libs" ]; then printf '  libraries  : %s\n' "$libs"; fi
      ;;
  esac
}

# A browser already on PATH wins: no install needed (dev machines, CI images).
# It is verified with --version first, because a stale wrapper script on PATH
# would otherwise be handed back as if it worked.
find_system_browser() {
  local candidate path
  for candidate in google-chrome google-chrome-stable chromium chromium-browser chrome; do
    if path="$(command -v "$candidate" 2>/dev/null)"; then
      if "$path" --version >/dev/null 2>&1; then
        printf '%s\n' "$path"
        return 0
      fi
      say "ignoring unusable system browser at $path"
    fi
  done
  return 1
}

# The library directory is discovered rather than assumed: the package layout has
# changed before (it once shipped a bare `lib/` tree, and the docs' first draft
# assumed an `al2023/` prefix), and a wrong guess would leave an install that
# re-provisions forever instead of failing clearly.
locate_libs() {
  local found
  [ -d "$1/al2023" ] || return 0
  found="$(find "$1/al2023" -name libnss3.so -print -quit 2>/dev/null || true)"
  if [ -n "$found" ]; then dirname "$found"; fi
}

# Refuse to write into anything this script does not own (see Notes above).
guard_browser_dir() {
  case "$BROWSER_DIR" in
    "" | "/" | "${HOME:-/nonexistent}")
      die "refusing to use '$BROWSER_DIR' as BROWSER_DIR; pick a dedicated directory (default /tmp/rust-admin-browser)"
      ;;
  esac
  [ -d "$BROWSER_DIR" ] || return 0
  [ -r "$BROWSER_DIR" ] ||
    die "'$BROWSER_DIR' exists but is not readable by this user; pick a directory you own"
  [ -f "$BROWSER_DIR/$MARKER" ] && return 0
  # Empty directory: fine, it is ours to use. `find` is used rather than `ls | -z`
  # so that an unreadable directory cannot masquerade as an empty one.
  [ -z "$(find "$BROWSER_DIR" -mindepth 1 -maxdepth 1 -print -quit 2>/dev/null || true)" ] && return 0
  # Adopt a directory that is unmistakably a previous install from an older
  # version of this script (before the marker existed).
  if [ -x "$BROWSER_DIR/chromium" ] && [ -d "$BROWSER_DIR/al2023" ]; then
    say "adopting existing browser directory $BROWSER_DIR"
    return 0
  fi
  die "'$BROWSER_DIR' is not empty and was not created by this script; refusing to touch it. Use a fresh directory (the default is /tmp/rust-admin-browser) or delete it first."
}

# Fail loudly here rather than inside the caller's first page load.
verify_install() {
  local exe="$1" libs="$2" fields version
  [ -x "$exe" ] || die "expected an executable at $exe"
  [ -d "$libs" ] || die "expected shared libraries under $(dirname "$libs")"

  if command -v ldd >/dev/null 2>&1; then
    fields="$(LD_LIBRARY_PATH="$libs" ldd "$exe" 2>/dev/null || true)"
    if [ -z "$fields" ]; then
      say "note: ldd produced no output; relying on the --version check"
    else
      local missing
      missing="$(printf '%s\n' "$fields" | grep -c 'not found' || true)"
      [ "${missing:-0}" -eq 0 ] ||
        die "$missing shared libraries are still missing with LD_LIBRARY_PATH=$libs"
    fi
  else
    say "note: ldd is not installed; relying on the --version check"
  fi

  version="$(LD_LIBRARY_PATH="$libs" "$exe" --version 2>&1)" ||
    die "the browser does not start: $version"
  printf '%s\n' "$version"
}

if [ "$MODE" = "print-env" ]; then
  libs="$(locate_libs "$BROWSER_DIR")"
  if [ -x "$BROWSER_DIR/chromium" ] && [ -n "$libs" ]; then
    print_exports "$BROWSER_DIR/chromium" "$libs"
  else
    die "$BROWSER_DIR is not provisioned yet; run this script without --print-env first"
  fi
  exit 0
fi

if [ "${SANDBOX_BROWSER_IGNORE_SYSTEM:-0}" != "1" ] &&
  system_browser="$(find_system_browser)" && [ "$FORCE" -eq 0 ]; then
  say "system browser found, nothing to provision:"
  print_exports "$system_browser" ""
  exit 0
fi

# Fast path: a working binary from a previous run. `--version` is the only honest
# check — the files can exist and still be unusable without LD_LIBRARY_PATH.
libs="$(locate_libs "$BROWSER_DIR")"
if [ "$FORCE" -eq 0 ] && [ -x "$BROWSER_DIR/chromium" ] && [ -n "$libs" ]; then
  if LD_LIBRARY_PATH="$libs${LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}" \
    "$BROWSER_DIR/chromium" --version >/dev/null 2>&1; then
    say "already provisioned (use --force to reinstall):"
    print_exports "$BROWSER_DIR/chromium" "$libs"
    exit 0
  fi
  say "existing install is unusable; reprovisioning"
fi

guard_browser_dir

command -v npm >/dev/null 2>&1 ||
  die "npm is not on PATH; this recipe needs the npm registry (the sandbox has it)"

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

# The archive may hold a bare `lib/` tree or an `al2023/`-prefixed one depending on
# the package version; locating libnss3.so afterwards makes either work.
rm -rf "$BROWSER_DIR/al2023"
mkdir -p "$BROWSER_DIR/al2023"
tar xf "$BROWSER_DIR/al2023.tar" -C "$BROWSER_DIR/al2023"
rm -f "$BROWSER_DIR/al2023.tar"

libs="$(locate_libs "$BROWSER_DIR")"
[ -n "$libs" ] ||
  die "no libnss3.so under $BROWSER_DIR/al2023 after unpacking; the @sparticuz/chromium layout changed"

version="$(verify_install "$BROWSER_DIR/chromium" "$libs")"
: >"$BROWSER_DIR/$MARKER"

say "ready: $version"
print_exports "$BROWSER_DIR/chromium" "$libs"
