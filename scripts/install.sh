#!/bin/sh
# Installs meowNY, or updates it to the latest release. One line in a terminal:
#
#   curl -fsSL https://v1nc3t.github.io/meowNY/install.sh | sh
#
# It installs the app and nothing else: it makes no data, no account and no passphrase. The first time meowNY opens, it walks
# you through the setup and you choose your own passphrase there.
#
# Linux (x86_64): on Debian, Ubuntu and their relatives it installs the .deb with apt (the app, and `meowny` on the PATH);
# anywhere else it puts the AppImage and the command line in ~/.local. Windows (Git Bash, MSYS2, Cygwin): it runs the
# setup and puts `meowny` in %LOCALAPPDATA%\meowNY\bin. From PowerShell use install.ps1 instead.
# Every download is checked against the release's SHA256SUMS before it is used. To remove it all: uninstall.sh.
#
#   MEOWNY_VERSION=1.0.1   install that version instead of the latest
#   MEOWNY_GUI=1           ask for the password in a window (pkexec) instead of the terminal: the update button of the app
#   MEOWNY_APPIMAGE=1      use the AppImage even where apt is available (no sudo, nothing outside your home folder)
set -eu

REPO="v1nc3t/meowNY"
GITHUB="https://github.com/$REPO"
SITE="https://v1nc3t.github.io/meowNY"
STEPS=4

if [ -t 1 ]; then B=$(printf '\033[1m'); D=$(printf '\033[2m'); G=$(printf '\033[32m'); R=$(printf '\033[31m'); N=$(printf '\033[0m')
else B= D= G= R= N=; fi
step() { printf '\n  %s[%s/%s]%s %s%s%s\n' "$D" "$1" "$STEPS" "$N" "$B" "$2" "$N"; }
info() { printf '        %s\n' "$*"; }
ok() { printf '        %sok%s  %s\n' "$G" "$N" "$*"; }
fail() { printf '\n  %serror%s  %s\n\n' "$R$B" "$N" "$*" >&2; exit 1; }
has() { command -v "$1" >/dev/null 2>&1; }

printf '\n  %smeowNY installer%s\n' "$B" "$N"

step 1 "Checking this computer"
has curl || fail "curl is needed"
case "$(uname -s)" in
  Linux) os=linux ;;
  MINGW* | MSYS* | CYGWIN*) os=windows ;;
  Darwin) fail "macOS is not available yet: $SITE/#support" ;;
  *) fail "$(uname -s) is not supported" ;;
esac
case "$(uname -m)" in
  x86_64 | amd64) ;;
  *) fail "only x86_64 builds exist yet (this machine is $(uname -m))" ;;
esac
ok "$os, x86_64"

step 2 "Finding the release"
# The latest release: github.com/.../releases/latest redirects to .../releases/tag/v<version> (no API, no rate limit).
version="${MEOWNY_VERSION:-}"
if [ -z "$version" ]; then
  url=$(curl -fsSLI -o /dev/null -w '%{url_effective}' "$GITHUB/releases/latest") || fail "could not reach GitHub"
  version="${url##*/v}"
fi
version="${version#v}"
case "$version" in
  [0-9]*.[0-9]*.[0-9]*) ;;
  *) fail "could not tell the latest version (got '$version')" ;;
esac
download="$GITHUB/releases/download/v$version"
ok "meowNY $version"

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT INT TERM

sums_fetched=
# fetch FILE: downloads one file of the release into $tmp and checks its checksum.
fetch() {
  info "$1"
  curl -fL --progress-bar -o "$tmp/$1" "$download/$1" || fail "could not download $1"
  if [ -z "$sums_fetched" ]; then
    curl -fsSL -o "$tmp/SHA256SUMS" "$download/SHA256SUMS" || fail "could not download SHA256SUMS"
    sums_fetched=1
  fi
  want=$(awk -v f="$1" '$2 == f || $2 == "*"f { print $1 }' "$tmp/SHA256SUMS")
  [ -n "$want" ] || fail "$1 is not in SHA256SUMS"
  if has sha256sum; then got=$(sha256sum "$tmp/$1" | awk '{ print $1 }')
  else got=$(shasum -a 256 "$tmp/$1" | awk '{ print $1 }'); fi
  [ "$got" = "$want" ] || fail "$1 does not match its checksum: not installing it"
  ok "checksum matches"
}

# up_to_date INSTALLED: stops here when INSTALLED is already this version.
up_to_date() {
  if [ "$1" = "$version" ]; then
    printf '\n  %sDone.%s meowNY %s is already installed and up to date.\n\n' "$B" "$N" "$version"
    exit 0
  fi
  if [ -n "$1" ]; then info "installed: $1, updating to $version"; else info "not installed yet"; fi
  step 3 "Downloading and checking"
}

# finish WHERE_TO_OPEN DATA_DIR: the closing lines. Data from an earlier install is opened as it is, so say so.
finish() {
  printf '\n  %sDone.%s meowNY %s is installed.\n\n' "$B$G" "$N" "$version"
  info "Open it: $1"
  if [ -d "$2" ]; then
    info "meowNY data from an earlier install is in $2: the app opens it."
    info "To start fresh instead, uninstall with all data first:"
    info "  curl -fsSL $SITE/uninstall.sh | sh"
  else
    info "The first time it opens, it walks you through the setup: you choose your own passphrase there."
  fi
  printf '\n'
}

install_deb() {
  # A package that was removed but kept its settings still has a version: only one that is installed counts.
  installed=$(dpkg-query -W -f='${Status}|${Version}' meow-ny 2>/dev/null || true)
  case "$installed" in
    "install ok installed|"*) installed="${installed#*|}" ;;
    *) installed= ;;
  esac
  up_to_date "$installed"
  fetch "meowNY_${version}_amd64.deb"
  step 4 "Installing"
  sudo=
  if [ "$(id -u)" != 0 ]; then
    sudo=sudo
    [ -z "${MEOWNY_GUI:-}" ] || sudo=pkexec
    has "$sudo" || fail "installing the .deb needs root or $sudo (or run with MEOWNY_APPIMAGE=1 to install in your home folder)"
    info "apt needs administrator rights, so $sudo may ask for this computer's password."
    info "That password is only for apt: meowNY never sees it or uses it."
  fi
  # apt installs a new package and updates an installed one the same way, and pulls in the libraries it needs.
  chmod 644 "$tmp/meowNY_${version}_amd64.deb"
  $sudo apt-get install -y -q "$tmp/meowNY_${version}_amd64.deb" >"$tmp/apt.log" 2>&1 || { cat "$tmp/apt.log" >&2; fail "apt could not install the package"; }
  ok "meowNY, and the meowny command line"
  finish "meowNY in your app menu, or run meowny-desktop" "${XDG_DATA_HOME:-$HOME/.local/share}/org.meowny.app"
}

install_appimage() {
  share="${XDG_DATA_HOME:-$HOME/.local/share}"
  app="$share/meowny"
  bin="$HOME/.local/bin"
  installed=$(cat "$app/VERSION" 2>/dev/null || true)
  up_to_date "$installed"
  fetch "meowNY_${version}_amd64.AppImage"
  fetch "meowny-${version}-linux-x86_64"
  step 4 "Installing"
  mkdir -p "$app" "$bin" "$share/applications"
  install -m 755 "$tmp/meowNY_${version}_amd64.AppImage" "$app/meowNY.AppImage"
  install -m 755 "$tmp/meowny-${version}-linux-x86_64" "$bin/meowny"
  ln -sf "$app/meowNY.AppImage" "$bin/meowny-desktop"
  cat > "$share/applications/meowNY.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=meowNY
Comment=A local-first budget app
Exec=$app/meowNY.AppImage
Terminal=false
Categories=Office;Finance;
EOF
  printf '%s\n' "$version" > "$app/VERSION"
  ok "meowNY in $app"
  ok "meowny and meowny-desktop in $bin"
  case ":$PATH:" in
    *":$bin:"*) ;;
    *) info "add $bin to your PATH to run meowny and meowny-desktop from a terminal" ;;
  esac
  has fusermount || has fusermount3 || info "the AppImage needs FUSE: install libfuse2 (or fuse) if it does not start"
  finish "meowNY in your app menu, or run meowny-desktop" "$share/org.meowny.app"
}

install_windows() {
  # Where the setup records the installed version.
  installed=$(powershell.exe -NoProfile -Command \
    "Get-ItemProperty 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\*','HKLM:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\*' -ErrorAction SilentlyContinue | Where-Object { \$_.DisplayName -eq 'meowNY' } | Select-Object -First 1 -ExpandProperty DisplayVersion" \
    2>/dev/null | tr -d '\r' || true)
  up_to_date "$installed"
  fetch "meowNY_${version}_x64-setup.exe"
  fetch "meowny-${version}-windows-x86_64.exe"
  step 4 "Installing"
  info "running the setup (Windows may ask to allow it)"
  chmod +x "$tmp/meowNY_${version}_x64-setup.exe"
  "$tmp/meowNY_${version}_x64-setup.exe" /S || fail "the setup did not finish"
  ok "meowNY"
  local_app=$(cygpath -u "$(cmd.exe /c 'echo %LOCALAPPDATA%' 2>/dev/null | tr -d '\r')")
  mkdir -p "$local_app/meowNY/bin"
  cp "$tmp/meowny-${version}-windows-x86_64.exe" "$local_app/meowNY/bin/meowny.exe"
  if powershell.exe -NoProfile -Command \
    "\$d = Join-Path \$env:LOCALAPPDATA 'meowNY\\bin'; \$p = [Environment]::GetEnvironmentVariable('Path','User'); if ((\$p -split ';') -notcontains \$d) { [Environment]::SetEnvironmentVariable('Path', ((@(\$p, \$d) | Where-Object { \$_ }) -join ';'), 'User') }"; then
    ok "meowny command line (in a new terminal)"
  else
    info "could not add meowny to your PATH"
  fi
  finish "meowNY in the Start menu" "$(cygpath -u "$(cmd.exe /c 'echo %APPDATA%' 2>/dev/null | tr -d '\r')")/org.meowny.app"
}

if [ "$os" = windows ]; then
  install_windows
elif [ -z "${MEOWNY_APPIMAGE:-}" ] && has apt-get && has dpkg-query; then
  install_deb
else
  install_appimage
fi
