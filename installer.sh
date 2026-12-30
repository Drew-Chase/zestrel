#!/bin/sh
# Installs Zestrel for one user on any Linux system, with a systemd service for that user.
set -eu

repository="Drew-Chase/zestrel"
name="Zestrel"
program="zestrel"
app_id="app.zestrel.desktop"
unit="zestrel.service"
files="zestrel installer.sh zestrel.svg THIRD-PARTY-LICENSES.txt Figtree-OFL.txt Unbounded-OFL.txt"

usage() {
  cat <<'USAGE'
Installs Zestrel for your user, or updates it.

Usage: installer.sh [options]

  --version VERSION  Install this version instead of the newest
  --file PATH        Install from a downloaded .tar.gz instead of GitHub
  --uninstall        Remove Zestrel and keep its settings
  --help             Show this help
USAGE
}

say() {
  printf '%s\n' "$*"
}

fail() {
  printf 'installer.sh: %s\n' "$*" >&2
  exit 1
}

has() {
  command -v "$1" >/dev/null 2>&1
}

download() {
  if has curl; then
    curl --fail --silent --show-error --location --proto '=https' --output "$2" "$1"
  elif has wget; then
    wget --quiet --https-only --output-document="$2" "$1"
  else
    fail "curl or wget is needed to download $name."
  fi
}

fetch_archive() {
  [ "$(uname -m)" = x86_64 ] || fail "there is no $name for $(uname -m) processors yet."
  address="https://github.com/$repository/releases/latest/download"
  if [ -n "$version" ]; then
    version="${version#v}"
    case "$version" in
      *[!0-9A-Za-z.+-]*) fail "\"$version\" is not a version." ;;
    esac
    address="https://github.com/$repository/releases/download/v$version"
  fi
  download "$address/SHA256SUMS.txt" "$work/SHA256SUMS.txt" ||
    fail "that release can't be found at https://github.com/$repository/releases"
  file="$(awk '$2 ~ /-linux-x86_64-portable\.tar\.gz$/ { print $2 }' "$work/SHA256SUMS.txt")"
  case "$file" in
    "" | *[!0-9A-Za-z._+-]*) fail "the release has no download for Linux." ;;
  esac
  say "Downloading $file"
  download "$address/$file" "$work/$file" || fail "$file could not be downloaded."
  expected="$(awk -v file="$file" '$2 == file { print $1 }' "$work/SHA256SUMS.txt")"
  actual="$(sha256sum "$work/$file" | cut -d ' ' -f 1)"
  [ "$expected" = "$actual" ] || fail "the download is damaged. Try again."
  archive="$work/$file"
}

# Inside quotes, .desktop files want these letters escaped twice.
desktop_path() {
  printf '"%s"' "$(printf '%s' "$1" | sed -e 's/[\\"`$]/\\\\&/g' -e 's/%/%%/g')"
}

unit_path() {
  printf '"%s"' "$(printf '%s' "$1" | sed -e 's/[\\"]/\\&/g' -e 's/%/%%/g')"
}

write_desktop_file() {
  mkdir -p "$applications"
  cat >"$desktop_file" <<DESKTOP
[Desktop Entry]
Type=Application
Name=$name
GenericName=Remote desktop
Comment=Use your other computers from here
Exec=$(desktop_path "$home/$program")
Icon=$app_id
Terminal=false
Categories=Network;RemoteAccess;
Keywords=Remote;Desktop;Screen;Streaming;
StartupWMClass=$app_id
DESKTOP
}

# For one user, because only programs of the user's own desktop may see its screen.
write_unit() {
  mkdir -p "$units"
  cat >"$unit_file" <<UNIT
[Unit]
Description=$name, so this computer can be reached
Documentation=https://zestrel.app
After=graphical-session.target
PartOf=graphical-session.target
StartLimitIntervalSec=0

[Service]
ExecStart=:$(unit_path "$home/$program") --background
Restart=on-failure
# Not every desktop tells systemd when it is there, so the app looks for it again and again.
RestartSec=5

[Install]
WantedBy=default.target graphical-session.target
UNIT
}

refresh_launcher() {
  if has update-desktop-database; then
    update-desktop-database "$applications" >/dev/null 2>&1 || true
  fi
}

# Fails in containers and on systems without systemd.
control() {
  has systemctl && systemctl --user --quiet "$@" 2>/dev/null
}

report_missing_libraries() {
  has ldd || return 0
  missing="$(ldd "$home/$program" 2>/dev/null | awk '/not found/ { print $1 }' | sort -u | tr '\n' ' ')"
  [ -z "$missing" ] || say "$name needs these libraries, which your system's packages have: $missing"
}

install_app() {
  has tar || fail "tar is needed to unpack $name."
  if [ -n "$archive" ]; then
    [ -f "$archive" ] || fail "$archive does not exist."
  else
    fetch_archive
  fi
  mkdir "$work/unpacked"
  tar -xzf "$archive" -C "$work/unpacked" --strip-components=1 || fail "$archive could not be unpacked."
  for file in $files; do
    [ -f "$work/unpacked/$file" ] || fail "$archive lacks $file."
  done
  if [ -e "$command_path" ] && [ ! -L "$command_path" ]; then
    fail "$command_path already exists and was not made by this script. Move it away first."
  fi
  is_new=true
  [ ! -f "$unit_file" ] || is_new=false

  mkdir -p "$home" "$commands" "$icons"
  for file in $files; do
    # A running program can't be written to, but another one can take its place.
    cp "$work/unpacked/$file" "$home/$file.new"
    case "$file" in
      "$program" | installer.sh) chmod 755 "$home/$file.new" ;;
    esac
    mv -f "$home/$file.new" "$home/$file"
  done
  ln -sfn "$home/$program" "$command_path"
  cp "$home/zestrel.svg" "$icon_file"
  write_desktop_file
  write_unit
  refresh_launcher
  has_systemd=true
  if ! control daemon-reload; then
    has_systemd=false
    # The app then starts itself through the desktop.
    rm -f "${unit_file:?}"
  fi

  # The app calls this to update itself, and then starts the new version in its own way.
  [ "$is_update" = false ] || return 0
  report_missing_libraries
  if [ "$has_systemd" = true ]; then
    # Later the app decides, by its setting for starting when you sign in.
    [ "$is_new" = false ] || control enable "$unit" || true
    if [ "$is_new" = true ] || control is-active "$unit"; then
      control restart "$unit" || say "The service could not be started. See: systemctl --user status $unit"
    fi
  else
    say "Without systemd, $name starts itself when you sign in to your desktop."
  fi
  say "Installed $name. Open it from your launcher, or run $program."
  case ":$PATH:" in
    *":$commands:"*) ;;
    *) say "$commands is not in your PATH, so in a terminal it is: $command_path" ;;
  esac
  say "To remove it: $home/installer.sh --uninstall"
}

uninstall_app() {
  if [ ! -d "$home" ] && [ ! -e "$desktop_file" ]; then
    say "$name was not installed by this script."
    return 0
  fi
  control disable --now "$unit" || true
  rm -f "${unit_file:?}"
  control daemon-reload || true
  if [ "$(readlink "$command_path" 2>/dev/null)" = "$home/$program" ]; then
    rm -f "${command_path:?}"
  fi
  for file in $files; do
    rm -f "${home:?}/${file:?}"
  done
  rmdir "$home" 2>/dev/null || true
  rm -f "${desktop_file:?}" "${icon_file:?}" "${autostart_file:?}"
  refresh_launcher
  say "Removed $name. Its settings are still there."
}

main() {
  version=""
  archive=""
  action="install"
  is_update=false
  while [ $# -gt 0 ]; do
    case "$1" in
      --version | --file)
        [ $# -gt 1 ] || fail "$1 needs a value."
        if [ "$1" = --version ]; then version="$2"; else archive="$2"; fi
        shift
        ;;
      --update) is_update=true ;;
      --uninstall) action="uninstall" ;;
      --help | -h)
        usage
        return 0
        ;;
      *) fail "unknown option $1. Use --help to see them all." ;;
    esac
    shift
  done

  [ "$(uname -s)" = Linux ] || fail "this script is for Linux."
  [ "$(id -u)" -ne 0 ] || fail "run this as your own user, without sudo."
  [ -n "${HOME:-}" ] || fail "HOME is not set."

  data="${XDG_DATA_HOME:-$HOME/.local/share}"
  config="${XDG_CONFIG_HOME:-$HOME/.config}"
  home="$HOME/.local/lib/$program"
  commands="$HOME/.local/bin"
  command_path="$commands/$program"
  applications="$data/applications"
  desktop_file="$applications/$app_id.desktop"
  autostart_file="$config/autostart/$app_id.desktop"
  icons="$data/icons/hicolor/scalable/apps"
  icon_file="$icons/$app_id.svg"
  units="$config/systemd/user"
  unit_file="$units/$unit"

  if [ "$action" = uninstall ]; then
    uninstall_app
    return 0
  fi
  work="$(mktemp -d)"
  trap 'rm -rf "${work:?}"' EXIT
  trap 'exit 1' HUP INT TERM
  install_app
}

main "$@"
