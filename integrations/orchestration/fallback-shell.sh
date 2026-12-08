# Core provides Pi's last working directory and the base terminal environment.
# Let the shell load its login files, then restore that directory before input.
shell=$1
revision=${0%/*}
HERDR_FALLBACK_CWD=$(pwd -P) || exec "$shell" -i
export HERDR_FALLBACK_CWD

case "${shell##*/}" in
  bash)
    # Bash ignores --rcfile for login shells. POSIX mode exposes ENV before
    # input; the bootstrap restores Bash mode and reads the real login files.
    # ENV is expanded by the new shell. Pass a fixed expansion so characters
    # in the installed path remain filename data, not shell syntax.
    HERDR_FALLBACK_ENV_SET=${ENV+x} HERDR_FALLBACK_ENV=${ENV-} \
      HERDR_FALLBACK_BOOTSTRAP="$revision/fallback-bash-env.sh" \
      ENV='${HERDR_FALLBACK_BOOTSTRAP}' exec "$shell" --login --noprofile --posix -i
    ;;
  fish)
    exec "$shell" -li -C 'set -l herdr_cwd "$HERDR_FALLBACK_CWD"
set -e HERDR_FALLBACK_CWD
builtin cd -- "$herdr_cwd"'
    ;;
  zsh)
    HERDR_FALLBACK_ZDOTDIR_SET=${ZDOTDIR+x} HERDR_FALLBACK_ZDOTDIR=${ZDOTDIR-} \
      HERDR_FALLBACK_BOOTSTRAP="$revision" ZDOTDIR="$revision" exec "$shell" -li
    ;;
  sh|dash|ksh)
    # These shells read ENV after the login profile. A profile that sets its
    # own ENV takes precedence, just as on a regular interactive launch.
    HERDR_FALLBACK_ENV_SET=${ENV+x} HERDR_FALLBACK_ENV=${ENV-} \
      HERDR_FALLBACK_BOOTSTRAP="$revision/fallback-posix-env.sh" \
      ENV='${HERDR_FALLBACK_BOOTSTRAP}' exec "$shell" -li
    ;;
  *)
    # Unknown shells have no portable post-profile hook. Do not drop their rc.
    unset HERDR_FALLBACK_CWD
    exec "$shell" -i
    ;;
esac
