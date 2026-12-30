#!/bin/sh
# Install r3cui on an Unfolded Circle Remote 3, from a computer on the same network.
#
#   ./install.sh                         asks for everything
#   ./install.sh <IP> [PIN] [file.tar.gz] uses a local archive instead of the latest release
#
# It first offers to save a backup of the remote's settings, in a folder where it is run from.
#
# Installing a custom UI voids the remote's warranty (the remote keeps a permanent record of it).
set -eu

REPO=LukeSkywalker68/r3ME
# The archive is named for its version, which the address of the latest release leads to. (GitHub's API says it too, but
# answers only 60 questions an hour from one home network.)
RELEASES="https://github.com/$REPO/releases"
ip=${1:-${R3_IP:-}}
pin=${2:-${R3_PIN:-}}
file=${3:-}

command -v curl >/dev/null 2>&1 || { echo "This needs curl. Install it and run this again." >&2; exit 1; }

[ -n "$ip" ] || { printf "Remote's IP address: "; read -r ip; }
if [ -z "$pin" ]; then
  printf "Web configurator PIN: "
  stty -echo 2>/dev/null || true
  read -r pin
  stty echo 2>/dev/null || true
  echo
fi

# The PIN goes to curl on stdin, so it never shows up in the process list.
# curl prints 000 as the code when it can't connect; its own error text is left out for the messages below.
remote() {
  printf 'user = "web-configurator:%s"\n' "$pin" | curl -s -K - "$@" || true
}

# Saves the remote's own backup, under the name the remote gives it, in a folder named for the moment. The backup holds
# access keys, so only this user can read it. Fails, with the reason in $why, when there is no whole backup.
save_backup() {
  folder="r3-backup-$(date +%Y%m%d-%H%M%S)"
  (umask 077 && mkdir "$folder") || { why="Couldn't make the folder $folder here."; return 1; }
  if answer=$(cd "$folder" && umask 077 && printf 'user = "web-configurator:%s"\n' "$pin" |
    curl -s -f -K - -O -J -w '%{http_code} %{filename_effective}' --connect-timeout 8 --max-time 600 "http://$ip/api/system/backup/export"); then
    whole=yes
  else
    whole=no
  fi
  code=${answer%% *}
  backup=${answer#* }
  if [ "$whole" = yes ] && [ "$code" = 200 ] && [ -n "$backup" ] && [ -s "$folder/$backup" ]; then
    # A remote that names no file leaves the address's own last word, which the web configurator may not take back.
    case $backup in
      *.*) ;;
      *) case $(od -An -tx1 -N2 "$folder/$backup" | tr -d ' \n') in
        1f8b) mv "$folder/$backup" "$folder/$backup.tar.gz"; backup=$backup.tar.gz ;;
        504b) mv "$folder/$backup" "$folder/$backup.zip"; backup=$backup.zip ;;
      esac ;;
    esac
    return 0
  fi
  rm -rf "$folder"
  case $code in
    200 | 000) why="The connection to the remote broke off." ;;
    401 | 403) why="The remote doesn't allow a backup with this PIN." ;;
    404) why="This remote's firmware can't make a backup this way." ;;
    409) why="The remote is already making or restoring a backup. Try again in a minute." ;;
    503 | 507) why="The remote is falling asleep, or has less than 100 MB free. Put it in its dock and try again." ;;
    *) why="The remote answered with HTTP $code." ;;
  esac
  return 1
}

echo "Checking the remote at $ip..."
code=$(remote -o /dev/null -w '%{http_code}' --connect-timeout 8 "http://$ip/api/system/install/ui")
case $code in
  000) echo "Can't reach a remote at $ip. Check the address and that this computer is on the same network." >&2; exit 1 ;;
  401) echo "The remote rejected the PIN. Check the web configurator PIN in the remote's settings." >&2; exit 1 ;;
esac

echo
printf "Save a backup of the remote's settings first? (Y/n): "
read -r answer
case $answer in
  [nN]*) echo "No backup is saved." ;;
  *)
    echo "Saving the backup. The remote pauses its integrations for it, so this can take a minute..."
    if save_backup; then
      echo "Saved in $PWD/$folder"
      echo "  as $backup"
      echo "It holds access keys, such as Home Assistant's: keep it to yourself. Wi-Fi, PINs and"
      echo "custom integrations are not in it. The remote's web configurator can restore it."
      # The remote is starting its integrations again: installing waits until it answers.
      tries=0
      while [ "$(remote -o /dev/null -w '%{http_code}' --connect-timeout 4 "http://$ip/api/system/install/ui")" = 000 ] && [ "$tries" -lt 15 ]; do
        tries=$((tries + 1))
        sleep 2
      done
    else
      echo "There is no backup. $why" >&2
      printf 'Type "yes" to go on without one: '
      read -r answer
      [ "$answer" = yes ] || { echo "Nothing was installed."; exit 1; }
    fi
    ;;
esac

cat <<'EOF'

  Installing r3cui voids your Remote 3 warranty. The remote keeps a
  permanent record that a custom UI was installed. That record stays
  even if you go back to the original UI later.

EOF
printf 'Type "yes" to install r3cui: '
read -r answer
[ "$answer" = yes ] || { echo "Nothing was installed."; exit 1; }

if [ -z "$file" ]; then
  tmp=$(mktemp -d)
  trap 'rm -rf "$tmp"' EXIT
  echo "Finding the latest r3cui release..."
  tag=$(curl -fsS -o /dev/null -w '%{redirect_url}' "$RELEASES/latest" || true)
  case $tag in
    "$RELEASES"/tag/v[0-9]*) version=${tag##*/v} ;;
    *) echo "Couldn't find the latest r3cui release. Try again, or pass an r3cui-<version>.tar.gz you downloaded." >&2; exit 1 ;;
  esac
  url="$RELEASES/download/v$version/r3cui-$version.tar.gz"
  file="$tmp/${url##*/}"
  echo "Downloading ${url##*/}..."
  curl -fL --progress-bar -o "$file" "$url" || { echo "The download failed. Try again, or pass an r3cui-<version>.tar.gz you downloaded." >&2; exit 1; }
fi
[ -f "$file" ] || { echo "No file at $file." >&2; exit 1; }

echo "Installing. This can take a minute..."
# The remote keeps an upload under its name and refuses one that is there already, as after a try that broke off.
code=$(remote -o /dev/null -w '%{http_code}' "http://$ip/api/system/install/ui?void_warranty=yes" --form "file=@$file;filename=r3me-$(date +%s).tar.gz")
case $code in
  2??) echo "Installed. The remote switches to r3cui on its own; if it doesn't, restart the remote." ;;
  400) echo "The remote says the file is not a valid r3cui package." >&2; exit 1 ;;
  401) echo "The remote rejected the PIN." >&2; exit 1 ;;
  403) echo "The remote refused the install (it needs the warranty acknowledgement and an admin PIN)." >&2; exit 1 ;;
  409) echo "This r3cui needs newer remote firmware. Update the remote and try again." >&2; exit 1 ;;
  507) echo "The remote is out of storage." >&2; exit 1 ;;
  000) echo "Lost the connection to the remote during the install." >&2; exit 1 ;;
  *) echo "The remote answered with HTTP $code; nothing may have been installed." >&2; exit 1 ;;
esac
echo "To go back to the original UI, run ./uninstall.sh."
