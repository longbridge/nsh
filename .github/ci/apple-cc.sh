#!/bin/sh
# The C compiler and `ar` of a clippy run for an Apple target on Linux
# (ios.yml), where there is no Apple SDK. Clippy links nothing, so C code is
# not compiled: rustc only wants the archives to exist, and they are empty.
# The preprocessor calls (`cc` asks which compiler this is, quickjs-jit-sys
# reads QuickJS's tables) get the host's clang, without the flags only Apple's
# targets take.
case " $* " in
  *" -E "*) ;;
  *)
    for arg; do
      case $arg in *.a) printf '!<arch>\n' > "$arg" ;; esac
    done
    exit 0
    ;;
esac
n=$#
while [ "$n" -gt 0 ]; do
  arg=$1
  shift
  n=$((n - 1))
  case $arg in
    -arch | -isysroot | -target)
      shift
      n=$((n - 1))
      ;;
    --target=* | -m*) ;;
    *) set -- "$@" "$arg" ;;
  esac
done
exec clang "$@"
