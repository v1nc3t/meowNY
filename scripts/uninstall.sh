#!/bin/sh
# Removes meowNY from this computer, with all of its data. One line in a terminal:
#
#   curl -fsSL https://v1nc3t.github.io/meowNY/uninstall.sh | sh
#
# It removes the app (the .deb, or the AppImage in ~/.local), the meowny command line and its saved token, the data folder
# (the encrypted database, documents and settings), the app's caches and the key it kept in the system keychain.
# Nothing can bring the data back afterwards, so it asks you to type DELETE first. Make a backup in the app before, if you
# may want the data again. On Windows use uninstall.ps1 in PowerShell.
#
#   MEOWNY_YES=1   do not ask (for scripts)
set -eu

SITE="https://v1nc3t.github.io/meowNY"
STEPS=3

if [ -t 1 ]; then B=$(printf '\033[1m'); D=$(printf '\033[2m'); G=$(printf '\033[32m'); R=$(printf '\033[31m'); N=$(printf '\033[0m')
else B= D= G= R= N=; fi
step() { printf '\n  %s[%s/%s]%s %s%s%s\n' "$D" "$1" "$STEPS" "$N" "$B" "$2" "$N"; }
info() { printf '        %s\n' "$*"; }
ok() { printf '        %sok%s  %s\n' "$G" "$N" "$*"; }
fail() { printf '\n  %serror%s  %s\n\n' "$R$B" "$N" "$*" >&2; exit 1; }
has() { command -v "$1" >/dev/null 2>&1; }

printf '\n  %smeowNY uninstaller%s\n' "$B" "$N"

case "$(uname -s)" in
  Linux) ;;
  MINGW* | MSYS* | CYGWIN*) fail "on Windows, run this in PowerShell instead: irm $SITE/uninstall.ps1 | iex" ;;
  *) fail "$(uname -s) is not supported" ;;
esac

share="${XDG_DATA_HOME:-$HOME/.local/share}"
config="${XDG_CONFIG_HOME:-$HOME/.config}"
cache="${XDG_CACHE_HOME:-$HOME/.cache}"
bin="$HOME/.local/bin"
# Everything meowNY writes in the home folder: the data, the webview's own files, the command line's token, the AppImage install.
# Kept as the script's arguments, sh's only list: a home folder may have a space in its name.
set -- "$share/org.meowny.app" "$cache/org.meowny.app" "$config/org.meowny.app" "$config/meowny" "$share/meowny" \
  "$share/applications/meowNY.desktop" "$bin/meowny" "$bin/meowny-desktop"

step 1 "Finding meowNY"
deb=
if has dpkg-query && dpkg-query -W -f='${Status}' meow-ny 2>/dev/null | grep -q 'ok installed\|config-files'; then
  deb=1
  info "the meow-ny package (apt)"
fi
found=
for p in "$@"; do
  if [ -e "$p" ] || [ -L "$p" ]; then info "$p"; found=1; fi
done
keychain=
has secret-tool && secret-tool lookup service org.meowny.app username database-key >/dev/null 2>&1 && { keychain=1; info "its key in the system keychain"; }
if [ -z "$deb$found$keychain" ]; then
  printf '\n  %sDone.%s meowNY is not on this computer: nothing to remove.\n\n' "$B" "$N"
  exit 0
fi

step 2 "Confirming"
info "${R}This deletes every meowNY record, document and setting on this computer.${N}"
info "It cannot be undone. Data synced to a phone stays on the phone."
if [ "${MEOWNY_YES:-}" != 1 ]; then
  # Under `curl | sh` the script itself is on stdin, so the answer is read from the terminal.
  { exec 3</dev/tty; } 2>/dev/null || fail "no terminal to ask in: run with MEOWNY_YES=1 to remove without asking"
  printf '        Type DELETE to remove it all: '
  read -r answer <&3 || answer=
  [ "$answer" = DELETE ] || fail "nothing was removed"
fi

step 3 "Removing"
# A running app would write its files again.
has pkill && pkill -x meowny-desktop 2>/dev/null && ok "closed the running app" || true
if [ -n "$deb" ]; then
  sudo=
  if [ "$(id -u)" != 0 ]; then
    has sudo || fail "removing the package needs root or sudo"
    sudo=sudo
    info "apt needs administrator rights, so sudo may ask for this computer's password."
  fi
  log=$(mktemp)
  $sudo apt-get purge -y -q meow-ny >"$log" 2>&1 || { cat "$log" >&2; rm -f "$log"; fail "apt could not remove the package"; }
  rm -f "$log"
  ok "the meow-ny package"
fi
for p in "$@"; do
  if [ -e "$p" ] || [ -L "$p" ]; then rm -rf "$p" && ok "$p"; fi
done
if [ -n "$keychain" ]; then
  secret-tool clear service org.meowny.app username database-key && ok "its key in the system keychain"
fi

printf '\n  %sDone.%s meowNY and all of its data are gone.\n' "$B$G" "$N"
info "To install it again: curl -fsSL $SITE/install.sh | sh"
printf '\n'
