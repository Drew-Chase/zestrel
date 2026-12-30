#!/bin/sh
# Installs, updates and removes Zestrel in a home folder of its own.
set -eu

fail() {
  echo "$*" >&2
  exit 1
}

archive="$(ls "$PWD"/dist/*-portable.tar.gz)"
HOME="$(mktemp -d)/a home"
mkdir -p "$HOME"
export HOME
tools="$(mktemp -d)"
calls="$tools/calls"
printf '#!/bin/sh\necho "$*" >>"%s"\n' "$calls" >"$tools/systemctl"
chmod +x "$tools/systemctl"
PATH="$tools:$PATH"
export PATH
# Neither the real settings nor the real systemd may notice.
unset XDG_DATA_HOME XDG_CONFIG_HOME XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS
program="$HOME/.local/lib/zestrel/zestrel"
desktop="$HOME/.local/share/applications/app.zestrel.desktop.desktop"

sh dist/installer.sh --file "$archive"
"$HOME/.local/bin/zestrel" --version
[ -s "$HOME/.local/share/icons/hicolor/scalable/apps/app.zestrel.desktop.svg" ] || fail "there is no icon"
if command -v desktop-file-validate >/dev/null; then desktop-file-validate "$desktop"; fi

grep -q "restart zestrel.service" "$calls" || fail "the service was not started"

: >"$calls"
echo broken >"$program"
sh "$HOME/.local/lib/zestrel/installer.sh" --file "$archive" --update
"$program" --version
if grep -q restart "$calls"; then fail "an update must leave the start to the app"; fi
[ -s "$HOME/.config/systemd/user/zestrel.service" ] || fail "there is no service"
if command -v systemd-analyze >/dev/null; then
  problems="$(XDG_RUNTIME_DIR="$tools" systemd-analyze --user verify "$HOME/.config/systemd/user/zestrel.service" 2>&1 | grep zestrel || true)"
  [ -z "$problems" ] || fail "$problems"
fi

sh "$HOME/.local/lib/zestrel/installer.sh" --uninstall
# The desktop tools make this list of all apps.
left="$(find "$HOME" ! -type d ! -name mimeinfo.cache)"
[ -z "$left" ] || fail "left behind: $left"
echo "installer.sh installs, updates and removes"
