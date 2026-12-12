#!/usr/bin/env bash
# Build the self-contained release binaries and pack them as
#   dist/wfinfo-ng-<version>-x86_64-linux.tar.gz (+ .sha256)
# Usage: packaging/make-release-tarball.sh [expected-version]
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(cargo pkgid | sed "s/.*[#@]//")
if [[ -n "${1:-}" && "${1#v}" != "$version" ]]; then
  echo "error: tag ${1} does not match Cargo.toml version ${version}" >&2
  exit 1
fi

bins=(wfinfo wfinfo-settings wfinfo-relics wfinfo-ability-timer)
cargo build --locked --release $(printf -- '--bin %s ' "${bins[@]}")

name="wfinfo-ng-${version}-x86_64-linux"
rm -rf "dist/${name}"
mkdir -p "dist/${name}"
for b in "${bins[@]}"; do
  install -m755 "target/release/${b}" "dist/${name}/${b}"
  strip "dist/${name}/${b}"
done
cp LICENSE README.md packaging/wfinfo-ng.desktop "dist/${name}/"
tar -C dist -czf "dist/${name}.tar.gz" "${name}"
(cd dist && sha256sum "${name}.tar.gz" > "${name}.tar.gz.sha256")
echo "dist/${name}.tar.gz"
