# The command starts as a foreground job; exec restores a plain shell in the
# same PTY when it exits. Only the fixed strings below are evaluated as code.
shell=${SHELL:-/bin/sh}
# Only a saved Pi chat restores its chosen folder after loading the profile.
saved=
hosted=
for arg do
  case "$arg" in
    --session) saved=1 ;;
    --herdr-shell-hosted) hosted=1 ;;
  esac
done
chat_cwd=
if [ -n "$saved" ] && [ -n "$hosted" ]; then chat_cwd=$PWD; fi

case "${shell##*/}" in
  fish) exec "$shell" -lic 'if test -n "$argv[2]"; cd "$argv[2]"; or exit 125; end
command $argv[3..]; exec $argv[1] -li' "$shell" "$chat_cwd" "$@" ;;
  sh|bash|zsh|dash|ksh) exec "$shell" -lic 'if [ -n "$1" ]; then cd "$1" || exit 125; fi
shift; "$@"; exec "$0" -li' "$shell" "$chat_cwd" "$@" ;;
  *) exec sh -c '"$@"; exec "${SHELL:-sh}" -i' sh "$@" ;;
esac
