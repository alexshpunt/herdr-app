# Installed as each Zsh startup filename in the immutable revision.
# Native Zsh controls startup order and the RCS/GLOBAL_RCS options. Restore
# the user's own ZDOTDIR while their rc runs, including any change it makes.
{
  __herdr_stage=${${(%):-%N}:t}
  if [[ $HERDR_FALLBACK_ZDOTDIR_SET == x ]]; then
    ZDOTDIR=$HERDR_FALLBACK_ZDOTDIR
  else
    unset ZDOTDIR
  fi
  __herdr_profile="${ZDOTDIR-$HOME}/$__herdr_stage"
  if [[ -r $__herdr_profile && ! $__herdr_profile -ef $HERDR_FALLBACK_BOOTSTRAP/$__herdr_stage ]]; then
    builtin source "$__herdr_profile"
  fi
  if [[ $__herdr_stage == .zlogin || ! -o rcs ]]; then
    builtin cd -- "$HERDR_FALLBACK_CWD"
    unset HERDR_FALLBACK_CWD HERDR_FALLBACK_ZDOTDIR HERDR_FALLBACK_ZDOTDIR_SET HERDR_FALLBACK_BOOTSTRAP
  else
    HERDR_FALLBACK_ZDOTDIR_SET=${ZDOTDIR+x}
    HERDR_FALLBACK_ZDOTDIR=${ZDOTDIR-}
    ZDOTDIR=$HERDR_FALLBACK_BOOTSTRAP
  fi
  unset __herdr_stage __herdr_profile
}
