#!/bin/sh
# Checks scripts/install.sh as the app's update button runs it, in a made-up home folder: the password is asked for with pkexec, a
# download that does not match its checksum is not installed, and the lines the app reads are there. curl, apt's database and pkexec
# are stand-ins, so nothing is downloaded or installed. Run: sh scripts/install.test.sh
set -eu
script="$(cd "$(dirname "$0")" && pwd)/install.sh"
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
fail() { echo "install.test: $*" >&2; exit 1; }

mkdir -p "$root/stubs" "$root/home"
# A release 9.9.9 whose every file holds "good", or "bad" while $root/bad exists.
cat > "$root/stubs/curl" <<EOF
#!/bin/sh
out= last=
while [ \$# -gt 0 ]; do case "\$1" in -o) out=\$2; shift ;; -w) shift ;; *) last=\$1 ;; esac; shift; done
case "\$last" in
  */releases/latest) printf 'https://github.com/v1nc3t/meowNY/releases/tag/v9.9.9' ;;
  */SHA256SUMS) sum=\$(printf good | sha256sum | cut -d' ' -f1); for f in meowNY_9.9.9_amd64.deb meowNY_9.9.9_amd64.AppImage meowny-9.9.9-linux-x86_64; do echo "\$sum  \$f"; done > "\$out" ;;
  *) if [ -e "$root/bad" ]; then printf bad; else printf good; fi > "\$out" ;;
esac
EOF
printf '#!/bin/sh\nprintf "install ok installed|%%s" "$(cat "%s/installed")"\n' "$root" > "$root/stubs/dpkg-query"
printf '#!/bin/sh\nexit 1\n' > "$root/stubs/apt-get"
printf '#!/bin/sh\necho "$*" >> "%s/asked"\n' "$root" > "$root/stubs/pkexec"
printf '#!/bin/sh\necho 1000\n' > "$root/stubs/id"
printf '#!/bin/sh\necho "sudo was used" >&2; exit 1\n' > "$root/stubs/sudo"
chmod +x "$root/stubs/"*
echo 1.0.0 > "$root/installed"

# the script on stdin, as the app gives it
run() { env -i HOME="$root/home" PATH="$root/stubs:/usr/bin:/bin" MEOWNY_GUI=1 "$@" sh -s < "$script" 2>&1; }

touch "$root/bad"
if out=$(run); then fail "a damaged download was installed: $out"; fi
[ ! -e "$root/asked" ] || fail "a damaged download reached apt"
rm "$root/bad"

out=$(run) || fail "the update failed: $out"
grep -q '^apt-get install .*meowNY_9.9.9_amd64.deb$' "$root/asked" || fail "pkexec was not asked to install the package"
for line in '[1/4]' '[2/4]' '[3/4]' '[4/4]' '  Done. meowNY 9.9.9 is installed.'; do
  case "$out" in *"$line"*) ;; *) fail "no line \"$line\": $out" ;; esac
done

echo 9.9.9 > "$root/installed"
out=$(run) || fail "it failed when up to date: $out"
case "$out" in *'  Done. meowNY 9.9.9 is already installed'*) ;; *) fail "it did not say it is up to date: $out" ;; esac

out=$(run MEOWNY_APPIMAGE=1) || fail "the AppImage update failed: $out"
[ "$(cat "$root/home/.local/share/meowny/meowNY.AppImage")" = good ] || fail "the AppImage is not where the app opens it"
[ "$(wc -l < "$root/asked")" = 1 ] || fail "the AppImage asked for a password"
echo "install.test: ok"
