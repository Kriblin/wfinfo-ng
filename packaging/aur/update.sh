#!/usr/bin/env bash
# Bump the AUR packages to <version>, refresh checksums and .SRCINFO and push them to the AUR.
# Usage: packaging/aur/update.sh <version> [--no-push] [pkgname...]
# Needs: makepkg, updpkgsums (pacman-contrib), git, and an SSH key registered with the AUR.
set -euo pipefail

version=${1:?usage: update.sh <version> [--no-push] [pkg...]}
version=${version#v}
shift
push=1
if [[ "${1:-}" == "--no-push" ]]; then push=0; shift; fi

here=$(cd "$(dirname "$0")" && pwd)
pkgs=("$@")
[[ ${#pkgs[@]} -gt 0 ]] || pkgs=(wfinfo-rs wfinfo-rs-bin)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

for pkg in "${pkgs[@]}"; do
  echo "==> ${pkg} ${version}"
  dir="${work}/${pkg}"
  git clone "ssh://aur@aur.archlinux.org/${pkg}.git" "$dir" 2>/dev/null \
    || { [[ $push -eq 0 ]] && mkdir -p "$dir"; } \
    || { echo "error: cannot clone ${pkg} from the AUR" >&2; exit 1; }

  cp "${here}/${pkg}/PKGBUILD" "${dir}/PKGBUILD"
  (
    cd "$dir"
    sed -i -e "s/^pkgver=.*/pkgver=${version}/" -e "s/^pkgrel=.*/pkgrel=1/" \
      -e "/^# Placeholder: packaging\/aur\/update.sh /d" PKGBUILD
    updpkgsums
    makepkg --printsrcinfo > .SRCINFO
    rm -f ./*.tar.gz
  )
  # Keep the repository copy in sync with what was published.
  cp "${dir}/PKGBUILD" "${here}/${pkg}/PKGBUILD"

  if [[ $push -eq 1 ]]; then
    (
      cd "$dir"
      git add PKGBUILD .SRCINFO
      if git diff --cached --quiet; then
        echo "    ${pkg} already up to date"
      else
        git commit -qm "Update to ${version}"
        git push -q origin HEAD:master
        echo "    pushed ${pkg} ${version}"
      fi
    )
  else
    echo "    --no-push: generated files:"
    cat "${dir}/.SRCINFO"
  fi
done
