#!/usr/bin/env bash
# Build the self-contained release binaries and pack them as
#   dist/wfinfo-rs-<version>-x86_64-linux.tar.gz (+ .sha256), or with
#   --target x86_64-pc-windows-gnu (cross-compiled with MinGW-w64, see cross-env-windows-gnu.sh)
#   dist/wfinfo-rs-<version>-x86_64-windows.zip (+ .sha256)
# Usage: packaging/make-release-tarball.sh [--target <triple>] [expected-version]
set -euo pipefail
cd "$(dirname "$0")/.."

target=""
if [[ "${1:-}" == "--target" ]]; then
  target="${2:?--target needs a target triple}"
  shift 2
fi

version=$(cargo pkgid | sed "s/.*[#@]//")
if [[ -n "${1:-}" && "${1#v}" != "$version" ]]; then
  echo "error: tag ${1} does not match Cargo.toml version ${version}" >&2
  exit 1
fi

bins=(wfinfo-rs)
build_args=(--locked --release $(printf -- '--bin %s ' "${bins[@]}"))

case "$target" in
  "")
    cargo build "${build_args[@]}"
    name="wfinfo-rs-${version}-x86_64-linux"
    out_dir="${CARGO_TARGET_DIR:-target}/release"
    exe_suffix=""
    strip_cmd=(strip)
    ;;
  x86_64-pc-windows-gnu)
    packaging/cross-env-windows-gnu.sh cargo build "${build_args[@]}" --target "$target"
    name="wfinfo-rs-${version}-x86_64-windows"
    out_dir="${CARGO_TARGET_DIR:-target}/${target}/release"
    exe_suffix=".exe"
    strip_cmd=(x86_64-w64-mingw32-strip)
    ;;
  *)
    echo "error: unsupported target ${target}" >&2
    exit 1
    ;;
esac

rm -rf "dist/${name}"
mkdir -p "dist/${name}"
for b in "${bins[@]}"; do
  install -m755 "${out_dir}/${b}${exe_suffix}" "dist/${name}/${b}${exe_suffix}"
  "${strip_cmd[@]}" "dist/${name}/${b}${exe_suffix}"
done
cp LICENSE README.md "dist/${name}/"
if [[ -z "$target" ]]; then
  cp packaging/wfinfo-rs.desktop "dist/${name}/"
else
  # Downloads the OCR language data into tessdata/ next to the .exe, where it is looked up.
  cp update.bat "dist/${name}/"
fi
# The embedded fonts are under the SIL Open Font License, which asks for its text to ship along.
mkdir -p "dist/${name}/fonts"
cp assets/fonts/*.txt "dist/${name}/fonts/"

if [[ -z "$target" ]]; then
  archive="${name}.tar.gz"
  tar -C dist -czf "dist/${archive}" "${name}"
else
  archive="${name}.zip"
  rm -f "dist/${archive}"
  (cd dist && zip -qr "${archive}" "${name}")
fi
(cd dist && sha256sum "${archive}" > "${archive}.sha256")
echo "dist/${archive}"
