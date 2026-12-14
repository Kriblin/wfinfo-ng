#!/usr/bin/env bash
# Environment for cross-compiling to x86_64-pc-windows-gnu from Linux with MinGW-w64.
#   source packaging/cross-env-windows-gnu.sh            # set up the current shell
#   packaging/cross-env-windows-gnu.sh cargo build ...   # or run one command in it
# Needs the MinGW-w64 GCC toolchain (Arch: mingw-w64-gcc, Debian/Ubuntu: g++-mingw-w64-x86-64
# plus mingw-w64), cmake, make and `rustup target add x86_64-pc-windows-gnu`.

_wfinfo_cross_main() {
  local prefix=x86_64-w64-mingw32 tool path
  local root
  root=$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)

  # xberg-tesseract takes CC/CXX only when they are absolute paths and falls back to the host
  # gcc/g++ otherwise. Prefer the posix thread model where Debian ships both variants.
  for tool in gcc g++ ar; do
    path=$(command -v "${prefix}-${tool}-posix" 2>/dev/null || command -v "${prefix}-${tool}" 2>/dev/null) || {
      echo "error: ${prefix}-${tool} not found; install the MinGW-w64 toolchain" >&2
      return 1
    }
    case $tool in
      gcc) export CC="$path" CC_x86_64_pc_windows_gnu="$path" CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER="$path" ;;
      g++) export CXX="$path" CXX_x86_64_pc_windows_gnu="$path" ;;
      ar) export AR_x86_64_pc_windows_gnu="$path" ;;
    esac
  done

  # The plain CC/CXX above would also reach the C code of host build scripts (aws-lc-sys, built
  # for the Tesseract source download); cc-rs reads HOST_CC/HOST_CXX first for those.
  for tool in cc c++ ar; do
    path=$(command -v "$tool" 2>/dev/null) || {
      echo "error: host $tool not found" >&2
      return 1
    }
    case $tool in
      cc) export HOST_CC="$path" ;;
      c++) export HOST_CXX="$path" ;;
      ar) export HOST_AR="$path" ;;
    esac
  done

  # Link the GCC runtime, libstdc++ (Tesseract) and winpthread statically so the .exe needs no
  # MinGW DLLs. xberg-tesseract asks for `stdc++` without `static=`, which rustc links with
  # -Bdynamic, where ld prefers the import library libstdc++.dll.a. A search directory placed
  # first, whose libstdc++.dll.a is the static archive, makes that lookup pick the static one.
  local static_dir="${CARGO_TARGET_DIR:-$root/target}/windows-gnu-static-libs" libstdcxx
  libstdcxx=$("$CXX" -print-file-name=libstdc++.a)
  [[ -f "$libstdcxx" ]] || {
    echo "error: static libstdc++.a not found for $CXX" >&2
    return 1
  }
  mkdir -p "$static_dir"
  ln -sf "$libstdcxx" "$static_dir/libstdc++.dll.a"
  export CARGO_TARGET_X86_64_PC_WINDOWS_GNU_RUSTFLAGS="-C target-feature=+crt-static -L native=$static_dir -C link-args=-static"

  case ":$PATH:" in
    *":$root/packaging/bin:"*) ;;
    *) export PATH="$root/packaging/bin:$PATH" ;;
  esac
}

if [[ "${BASH_SOURCE[0]}" != "$0" ]]; then
  _wfinfo_cross_main
  unset -f _wfinfo_cross_main
else
  set -euo pipefail
  _wfinfo_cross_main
  if [[ $# -gt 0 ]]; then exec "$@"; fi
  echo "usage: source $0, or $0 <command> [args...]" >&2
  exit 2
fi
