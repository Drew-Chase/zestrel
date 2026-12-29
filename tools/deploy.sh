#!/usr/bin/env bash
# Uploads a build over FTP with TLS.
#   deploy.sh website <folder>        into the FTP root, which is the web root
#   deploy.sh programs <program>...   into apps/
# Needs FTP_HOST, FTP_USERNAME and LFTP_PASSWORD. FTP_PORT defaults to 21.
# FTP_CERT_FINGERPRINT (SHA-1, separated by colons) trusts one self-signed certificate. Any other is refused.
set -euo pipefail

target=$1
shift
: "${FTP_HOST:?}" "${FTP_USERNAME:?}" "${LFTP_PASSWORD:?}"

settings='
set cmd:fail-exit true
set net:timeout 30
set net:max-retries 3
set ftp:ssl-force true
set ftp:ssl-protect-data true
set ssl:verify-certificate true
'
if [[ -n ${FTP_CERT_FINGERPRINT:-} ]]; then
  settings+="set ssl:verify-certificate/$FTP_CERT_FINGERPRINT false"
fi

run() {
  lftp --norc -c "$settings
open --env-password -u \"$FTP_USERNAME\" -p \"${FTP_PORT:-21}\" \"$FTP_HOST\"
$1"
}

case $target in
  website)
    source=$1
    test -s "$source/index.html"
    # Pages go last, so a visitor never gets one whose files are missing. Nothing on the server is deleted.
    run "mirror --reverse --verbose --exclude-glob *.html --exclude-glob apps/ \"$source\" .
mirror --reverse --verbose --ignore-time --transfer-all --include-glob *.html \"$source\" ."
    ;;
  programs)
    commands='mkdir -p -f apps'
    sums=$(mktemp -d)
    trap 'rm -rf "$sums"' EXIT
    for program in "$@"; do
      test -s "$program"
      name=$(basename "$program")
      sha256sum "$program" | cut -d' ' -f1 > "$sums/$name"
      # Uploaded beside the old file, then swapped. The checksum goes last, because the running program restarts
      # once it changes (crates/hosting).
      commands+="
put -O apps \"$program\" -o \"$name.new\"
chmod 700 \"apps/$name.new\"
mv \"apps/$name.new\" \"apps/$name\"
put -O apps \"$sums/$name\" -o \"$name.sha256.new\"
chmod 600 \"apps/$name.sha256.new\"
mv \"apps/$name.sha256.new\" \"apps/$name.sha256\""
    done
    run "$commands"
    ;;
  *)
    echo "unknown target: $target" >&2
    exit 2
    ;;
esac
