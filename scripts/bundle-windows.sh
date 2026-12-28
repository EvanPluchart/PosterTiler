#!/usr/bin/env bash
# Builds the Windows packages into dist/ (Git Bash; needs Inno Setup 6 and 7-Zip, which GitHub's
# runners have):
#   PosterTiler-<version>-windows-x86_64-setup.exe   installer, for this user only
#   PosterTiler-<version>-windows-x86_64.zip         the same files, nothing to install
# On GitHub's runners only, it then installs, updates in place, launches and uninstalls the app
# once. The file names go with src/update.rs and .github/workflows/release.yml.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(sed -n '/^\[package\]/,/^\[/s/^version = "\(.*\)"/\1/p' Cargo.toml)
name=PosterTiler-$version-windows-x86_64
export POSTERTILER_NO_UPDATE_CHECK=1

cargo build --release --locked
exe=${CARGO_TARGET_DIR:-target}/release/postertiler.exe
printed=$("$exe" --version)
[ "$printed" = "postertiler $version" ] || { echo "--version printed \"$printed\"" >&2; exit 1; }

rm -rf dist
mkdir -p "dist/$name"
cp "$exe" "dist/$name/PosterTiler.exe"
cp LICENSE-MIT LICENSE-APACHE README.md "dist/$name/"
(cd dist && 7z a -tzip -bso0 -bsp0 "$name.zip" "$name")
iscc="/c/Program Files (x86)/Inno Setup 6/ISCC.exe"
[ -x "$iscc" ] || iscc=$(command -v iscc || command -v ISCC.exe) || { echo "Inno Setup 6 not found" >&2; exit 1; }
MSYS_NO_PATHCONV=1 "$iscc" /Q "/DAppVersion=$version" "/DSource=$(cygpath -aw "dist/$name")" \
  "/DOutputDir=$(cygpath -aw dist)" "$(cygpath -aw packaging/postertiler.iss)"
rm -r "dist/$name"
ls -la dist

[ "${GITHUB_ACTIONS:-}" = true ] || { echo "install check: only on GitHub's runners"; exit 0; }

fail() { echo "::error::install check: $*" >&2; cat dist/*.log >&2 || true; exit 1; }
app=$(cygpath -u "$LOCALAPPDATA")/Programs/PosterTiler
menu=$(cygpath -u "$APPDATA")/Microsoft/Windows/"Start Menu"/Programs/PosterTiler.lnk
setup=dist/$name-setup.exe
running() { # the Windows process id of the running PosterTiler, or nothing
  powershell -NoProfile -Command "(Get-Process PosterTiler -ErrorAction SilentlyContinue | Select-Object -First 1).Id" | tr -d '\r'
}
stop() { powershell -NoProfile -Command "Stop-Process -Name PosterTiler -Force"; }

MSYS_NO_PATHCONV=1 "$setup" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART \
  "/LOG=$(cygpath -aw dist/install.log)" || fail "the installer failed"
cmp "$exe" "$app/PosterTiler.exe" || fail "the installed app is not the one built"
[ -f "$menu" ] || fail "no Start menu shortcut"

"$app/PosterTiler.exe" &
sleep 8
old=$(running)
[ -n "$old" ] || fail "the app stopped by itself"
powershell -NoProfile -ExecutionPolicy Bypass -File scripts/windows-screenshot.ps1 dist/launch.png

# As an update from the app: Setup waits for the app to quit, then starts the new one.
MSYS_NO_PATHCONV=1 "$setup" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART /NOCLOSEAPPLICATIONS \
  /relaunch=1 "/pid=$old" "/app=$(cygpath -w "$app/PosterTiler.exe")" \
  "/LOG=$(cygpath -aw dist/update.log)" &
updating=$!
sleep 5
[ "$(running)" = "$old" ] || fail "the update did not wait for the app to quit"
stop
wait "$updating" || fail "the update failed"
sleep 5
new=$(running)
[ -n "$new" ] && [ "$new" != "$old" ] || fail "the app was not started again after the update"
stop
sleep 1

MSYS_NO_PATHCONV=1 "$app/unins000.exe" /VERYSILENT /SUPPRESSMSGBOXES /NORESTART || fail "the uninstaller failed"
for _ in $(seq 30); do [ -e "$app" ] || break; sleep 1; done
[ ! -e "$app" ] && [ ! -e "$menu" ] || fail "something is left after uninstalling"
rm -f dist/*.log
echo "install check: installed, launched, updated in place, relaunched, uninstalled"
