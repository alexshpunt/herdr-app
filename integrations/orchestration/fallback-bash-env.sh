# Sourced by the interactive login Bash process, not by the wrapper.
# Read the user's real startup files in the shell that will show the prompt,
# so aliases, functions, key bindings and job control survive.
{
  set +o posix
  if [ "$HERDR_FALLBACK_ENV_SET" = x ]; then
    ENV=$HERDR_FALLBACK_ENV
  else
    unset ENV
  fi
  __herdr_cwd=$HERDR_FALLBACK_CWD
  unset HERDR_FALLBACK_ENV_SET HERDR_FALLBACK_ENV HERDR_FALLBACK_CWD HERDR_FALLBACK_BOOTSTRAP

  if [ -r /etc/profile ]; then
    . /etc/profile
  fi
  for __herdr_profile in ~/.bash_profile ~/.bash_login ~/.profile; do
    if [ -r "$__herdr_profile" ]; then
      . "$__herdr_profile"
      break
    fi
  done

  builtin cd -- "$__herdr_cwd"
  unset __herdr_cwd __herdr_profile
}
