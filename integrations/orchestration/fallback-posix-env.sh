# Keep any ENV hook the shell already had. If a login profile sets ENV
# itself, the shell reads that instead of our hook; never replace the rc file.
{
  if [ "$HERDR_FALLBACK_ENV_SET" = x ]; then
    ENV=$HERDR_FALLBACK_ENV
  else
    unset ENV
  fi
  __herdr_cwd=$HERDR_FALLBACK_CWD
  unset HERDR_FALLBACK_ENV_SET HERDR_FALLBACK_ENV HERDR_FALLBACK_CWD HERDR_FALLBACK_BOOTSTRAP
  if [ -n "${ENV-}" ] && [ -r "$ENV" ]; then
    . "$ENV"
  fi
  command cd -- "$__herdr_cwd"
  unset __herdr_cwd
}
