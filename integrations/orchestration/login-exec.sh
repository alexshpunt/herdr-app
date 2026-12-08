# Cold launch only: load the same interactive login profile as launch-shell.sh,
# then replace the root of the pane. Core holds the shell fallback separately.
launcher=$0
shell=$1
shift

# A profile can change directory on a new chat, as it did under the old shell.
# Reopening a saved session must instead start in its chosen folder after loading the profile.
recovery_cwd=
for arg do
  case "$arg" in
    --session|--herdr-workflow-recovery) recovery_cwd=$PWD; break ;;
  esac
done

case "${shell##*/}" in
  fish)
    exec "$shell" -lic 'set -gx HERDR_PI_LOGIN_EXEC $argv[1]
set -gx HERDR_PI_LOGIN_SHELL $argv[2]
if test -n "$argv[3]"
  cd "$argv[3]"; or exit 125
end
exec $argv[4..]' "$launcher" "$shell" "$recovery_cwd" "$@"
    ;;
  sh|bash|zsh|dash|ksh)
    exec "$shell" -lic 'export HERDR_PI_LOGIN_EXEC="$0" HERDR_PI_LOGIN_SHELL="$1"
if [ -n "$2" ]; then cd "$2" || exit 125; fi
shift 2
exec "$@"' "$launcher" "$shell" "$recovery_cwd" "$@"
    ;;
  *)
    export HERDR_PI_LOGIN_EXEC="$launcher" HERDR_PI_LOGIN_SHELL="$shell"
    exec "$@"
    ;;
esac
