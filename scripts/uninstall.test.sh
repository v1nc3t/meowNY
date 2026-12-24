#!/bin/sh
# Checks scripts/uninstall.sh in a made-up home folder: it removes every meowNY file and the keychain key, leaves the rest
# alone, and says there is nothing to remove the second time. apt, the keychain and pkill are stand-ins. Run: sh scripts/uninstall.test.sh
set -eu
script="$(cd "$(dirname "$0")" && pwd)/uninstall.sh"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
# A space in the path, and a folder that is the part before it: that one is not meowNY's.
home="$root/jane doe"
mkdir -p "$home" "$root/jane"
touch "$root/jane/keep"
fail() { echo "uninstall.test: $*" >&2; exit 1; }

# Stand-ins: no meow-ny package, a keychain that has the key until it is cleared, no running app.
mkdir -p "$home/stubs"
printf '#!/bin/sh\nexit 1\n' > "$home/stubs/dpkg-query"
printf '#!/bin/sh\nexit 1\n' > "$home/stubs/pkill"
cat > "$home/stubs/secret-tool" <<EOF
#!/bin/sh
case "\$1" in lookup) [ ! -e "$home/cleared" ] ;; clear) touch "$home/cleared" ;; esac
EOF
chmod +x "$home/stubs/"*

for p in .local/share/org.meowny.app/documents .cache/org.meowny.app .config/meowny .local/share/meowny .local/bin .local/share/applications .config/other; do
  mkdir -p "$home/$p"
done
touch "$home/.local/share/org.meowny.app/meowny.db" "$home/.config/meowny/token" "$home/.local/bin/meowny" \
  "$home/.local/share/applications/meowNY.desktop" "$home/.local/bin/other" "$home/.config/other/keep"
ln -s "$home/.local/share/meowny/meowNY.AppImage" "$home/.local/bin/meowny-desktop" # dangling, as after a half removal

run() { env -i HOME="$home" PATH="$home/stubs:/usr/bin:/bin" MEOWNY_YES=1 sh "$script"; }
out=$(run) || fail "the first run failed: $out"
for p in .local/share/org.meowny.app .cache/org.meowny.app .config/meowny .local/share/meowny .local/bin/meowny .local/bin/meowny-desktop .local/share/applications/meowNY.desktop; do
  { [ -e "$home/$p" ] || [ -L "$home/$p" ]; } && fail "$p is still there"
done
[ -e "$home/cleared" ] || fail "the keychain key is still there"
[ -e "$home/.local/bin/other" ] && [ -e "$home/.config/other/keep" ] && [ -e "$root/jane/keep" ] || fail "it removed something that is not meowNY's"
out=$(run) || fail "the second run failed: $out"
case "$out" in *"nothing to remove"*) ;; *) fail "the second run did not say there was nothing to remove: $out" ;; esac
echo "uninstall.test: ok"
