#!/bin/sh
# Runs dubplate.exe under Wine the way a Windows PC would: Linux paths in the arguments and in
# LOCALAPPDATA become Windows ones (Z:\ is Wine's view of /). Used by build-windows.sh --test, which
# points tests/smoke_exe.py at this script instead of at the exe.
win() { case "$1" in /*) printf 'Z:%s' "$1" | tr / '\\' ;; *) printf '%s' "$1" ;; esac; }
[ -n "${LOCALAPPDATA:-}" ] && export LOCALAPPDATA="$(win "$LOCALAPPDATA")"
n=$#
while [ $n -gt 0 ]; do set -- "$@" "$(win "$1")"; shift; n=$((n - 1)); done
exec wine "$DUBPLATE_EXE" "$@"
