# Core provides Pi's last working directory and the base terminal environment.
# Let the shell load its login files, then restore that directory before input.
shell=$1
revision=${0%/*}
# Keep any trailing newline in a directory name; strip pwd's newline and the sentinel.
cwd=$(pwd -P && printf '.') || exec "$shell" -i
cwd=${cwd%?.}

quote_word() {
  fragment=$1
  printf "'"
  while [ "${fragment#*\'}" != "$fragment" ]; do
    printf '%s%s' "${fragment%%\'*}" "'\\''"
    fragment=${fragment#*\'}
  done
  printf "%s'" "$fragment"
}

zsh_login() {
  # Only directory names travel in this private, unlinked file. If system
  # zshenv replaces ZDOTDIR the shell never reads the descriptor; it doesn't
  # inherit any bootstrap variables or arguments.
  state=$(mktemp "${TMPDIR:-/tmp}/herdr-zsh.XXXXXXXX") || return
  if printf '%s\0' herdr-zsh-v1 "$cwd" "${ZDOTDIR+x}" "${ZDOTDIR-}" > "$state"; then
    {
      if rm -f -- "$state"; then
        ZDOTDIR="$revision" exec "$shell" -li
      fi
    } 9< "$state"
  fi
  rm -f -- "$state"
}

flavor=${shell##*/}
if [ "$flavor" = sh ]; then
  target=$(readlink -f -- "$shell")
  flavor=${target##*/}
fi

case "$flavor" in
  bash)
    # Bash ignores --rcfile for login shells. POSIX mode exposes ENV before
    # input; the bootstrap restores Bash mode and reads the real login files.
    # ENV is expanded by the new shell. Pass a fixed expansion so characters
    # in the installed path remain filename data, not shell syntax.
    if [ "${shell##*/}" = sh ]; then exec "$shell" -li; fi
    HERDR_FALLBACK_CWD="$cwd" HERDR_FALLBACK_ENV_SET=${ENV+x} HERDR_FALLBACK_ENV=${ENV-} \
      HERDR_FALLBACK_BOOTSTRAP="$revision/fallback-bash-env.sh" \
      ENV='${HERDR_FALLBACK_BOOTSTRAP}' exec "$shell" --login --noprofile --posix -i
    ;;
  fish)
    HERDR_FALLBACK_CWD="$cwd" exec "$shell" -li -C 'set -l herdr_cwd "$HERDR_FALLBACK_CWD"
set -e HERDR_FALLBACK_CWD
builtin cd -- "$herdr_cwd"'
    ;;
  zsh)
    zsh_login
    exec "$shell" -li
    ;;
  dash)
    # With -s, Dash executes -c after its normal startup (including ENV), then
    # reads stdin. Quote the directory as one literal word in that command.
    exec "$shell" -l -i -s -c "\\command \\cd -- $(quote_word "$cwd")"
    ;;
  sh|ksh*)
    exec "$shell" -li
    ;;
  *)
    # Unknown shells have no portable post-profile hook. Do not drop their rc.
    if [ "${shell##*/}" = sh ]; then exec "$shell" -li; fi
    exec "$shell" -i
    ;;
esac
