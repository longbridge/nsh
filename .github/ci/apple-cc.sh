#!/bin/sh
# The C compiler of a clippy run for an Apple target on Linux (ios.yml), where
# there is no Apple SDK. Clippy links nothing, so the dependencies' C code need
# not be compiled: this only answers the preprocessor calls (`cc` asks which
# compiler this is, quickjs-jit-sys reads QuickJS's tables), with the host's
# clang and without the flags only Apple's targets take.
case " $* " in *" -E "*) ;; *) exit 0 ;; esac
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
