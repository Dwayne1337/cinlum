#!/usr/bin/env bash
# Keep the layout relative to __TESTROOT__, executable modes and symlinks.
set -euo pipefail
action=${1:?Use pack or unpack}
build=${2:?Missing Xcode build directory}
toolchain=${3:?Missing toolchain and source identity}
archive="${RUNNER_TEMP:?Missing runner temp directory}/ios-tests.tar"
case "$action" in
  pack)
    shopt -s nullglob
    specs=("$build"/Products/*.xctestrun)
    [[ ${#specs[@]} == 1 ]] || { echo "Expected exactly one iOS test specification" >&2; exit 1; }
    cp "$toolchain" "$build/identity.txt"
    tar -cf "$archive" -C "$build" identity.txt "Products/${specs[0]##*/}" Products/Release-iphonesimulator
    ;;
  unpack)
    mkdir -p "$build"
    tar -xf "$archive" -C "$build"
    cmp "$build/identity.txt" "$toolchain" || {
      echo "iOS test products do not match this source or toolchain" >&2
      exit 1
    }
    ;;
  *) echo "Use pack or unpack" >&2; exit 2 ;;
esac
