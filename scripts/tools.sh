#!/usr/bin/env bash
# Check or install the command-line tools the scripts need (list, versions and checksums: scripts/tools.txt).
#
#   scripts/tools.sh check                  list the tools and whether they are installed
#   scripts/tools.sh install                install the missing ones: Homebrew on a Mac, otherwise as --pinned
#   scripts/tools.sh install --pinned [--dir DIR]
#                                           install the pinned versions and check their checksums (Linux; used
#                                           by the devcontainer and CI). DIR: default ~/.local/bin
#   scripts/tools.sh checksums              download every tool and write its checksums into tools.txt
# shellcheck source=lib.sh
. "$(dirname "$0")/lib.sh"

FILE=$ROOT/scripts/tools.txt

# expand <template> <version> <amd64|arm64>
expand() {
  local v x=aarch64 c=arm64
  v=$(printf '%s' "$2" | sed -E 's/^[^0-9]*//')
  [ "$3" = arm64 ] || { x=x86_64 c=x86_64; }
  printf '%s' "$1" | sed -e "s|{version}|$2|g" -e "s|{v}|$v|g" -e "s|{arch}|$3|g" -e "s|{xarch}|$x|g" -e "s|{carch}|$c|g" \
    -e "s|^https://github.com|${GITHUB_MIRROR%/}|" -e "s|^https://static.rust-lang.org|${RUSTUP_DIST_SERVER:-https://static.rust-lang.org}|" \
    -e "s|^https://get.helm.sh|${HELM_MIRROR:-https://get.helm.sh}|"
}

tools() { grep -vE '^(#|$)' "$FILE"; }

cmd_check() {
  local name version
  while read -r name version _; do
    if command -v "$name" >/dev/null; then printf '%-12s %sinstalled%s  pinned %s\n' "$name" "$C_GRN" "$C_OFF" "$version"
    else printf '%-12s %smissing%s    pinned %s\n' "$name" "$C_YEL" "$C_OFF" "$version"; fi
  done < <(tools)
}

install_pinned() {
  local dir=$1 arch tmp name version kind url sha_amd sha_arm sha file
  case $(uname -m) in x86_64) arch=amd64 ;; aarch64|arm64) arch=arm64 ;; *) die "unsupported CPU $(uname -m)" ;; esac
  mkdir -p "$dir"
  tmp=$(mktemp -d)
  while read -r name version kind _ url sha_amd sha_arm _; do
    url=$(expand "$url" "$version" "$arch")
    if [ "$kind" = pip ]; then
      python3 -m venv "$dir/.$name" && "$dir/.$name/bin/pip" install --quiet --disable-pip-version-check "$url"
      ln -sf "$dir/.$name/bin/$name" "$dir/$name"
    else
      curl -fsSL --retry 3 -o "$tmp/download" "$url" || die "$name: download failed: $url"
      sha=$sha_amd; [ "$arch" = amd64 ] || sha=$sha_arm
      [ "$(sha256 "$tmp/download" | cut -d' ' -f1)" = "$sha" ] || die "$name: checksum of $url is not the one in tools.txt"
      file=$tmp/download
      if [ "$kind" = archive ]; then
        mkdir "$tmp/$name"; tar -xf "$tmp/download" -C "$tmp/$name"
        file=$(find "$tmp/$name" -type f -name "$name" | head -1)
      fi
      install -m 0755 "$file" "$dir/$name"
    fi
    ok "$name $version"
  done < <(tools)
  rm -rf "$tmp"
}

cmd_checksums() {
  local tmp name version kind repo url brew arch
  tmp=$(mktemp -d)
  # all downloads at the same time
  while read -r name version kind repo url _; do
    [ "$kind" != pip ] || continue
    for arch in amd64 arm64; do
      { curl -fsSL --retry 3 "$(expand "$url" "$version" "$arch")" | sha256 - | cut -d' ' -f1 > "$tmp/$name.$arch"; } || touch "$tmp/failed" &
    done
  done < <(tools)
  wait
  [ ! -e "$tmp/failed" ] || die "a download failed; tools.txt is not changed"
  grep -E '^(#|$)' "$FILE" > "$tmp/new"
  while read -r name version kind repo url _ _ brew; do
    if [ "$kind" = pip ]; then echo "$name $version $kind $repo $url - - $brew"
    else echo "$name $version $kind $repo $url $(cat "$tmp/$name.amd64") $(cat "$tmp/$name.arm64") $brew"; fi
  done < <(tools) >> "$tmp/new"
  cat "$tmp/new" > "$FILE"
  rm -rf "$tmp"
  ok "checksums written to scripts/tools.txt"
}

cmd_install() {
  local pinned=0 dir=$HOME/.local/bin name brew missing=()
  while [ $# -gt 0 ]; do
    case $1 in --pinned) pinned=1; shift ;; --dir) dir=$2; shift 2 ;; *) usage ;; esac
  done
  if [ "$pinned" = 0 ] && [ "$(uname -s)" = Darwin ]; then
    require brew
    while read -r name _ _ _ _ _ _ brew; do command -v "$name" >/dev/null || missing+=("$brew"); done < <(tools)
    [ ${#missing[@]} -gt 0 ] || { ok "all tools are installed"; return; }
    brew install "${missing[@]}"
  else
    [ "$(uname -s)" = Linux ] || die "pinned installs are for Linux (devcontainer, CI)"
    install_pinned "$dir"
  fi
}

case ${1:-} in
  check) cmd_check ;;
  install) shift; cmd_install "$@" ;;
  checksums) cmd_checksums ;;
  *) usage ;;
esac
