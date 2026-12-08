# Installed as each Zsh startup filename in the immutable revision.
# Native Zsh controls startup order and the RCS/GLOBAL_RCS options. Restore
# the user's own ZDOTDIR while their rc runs, including any change it makes.
{
  __herdr_stage=${${(%):-%N}:t}
  if [[ ! -v __herdr_revision ]]; then
    __herdr_revision=$ZDOTDIR
    # The launcher created a 0700 directory under a parent writable only
    # by this user. Do not follow links or give any startup script an fd.
    __herdr_startup="${__herdr_revision:h}/.zsh-startup.$$"
    if [[ -d $__herdr_startup && ! -L $__herdr_startup && -f $__herdr_startup/state && ! -L $__herdr_startup/state ]]; then
      if ! {
        builtin read -r -d '' __herdr_marker && [[ $__herdr_marker == herdr-zsh-v1 ]] &&
          builtin read -r -d '' __herdr_cwd &&
          builtin read -r -d '' __herdr_zdotdir_set &&
          builtin read -r -d '' __herdr_zdotdir
      } < "$__herdr_startup/state"; then
        unset __herdr_cwd __herdr_zdotdir_set __herdr_zdotdir
      fi
      command rm -f -- "$__herdr_startup/state"
      command rmdir -- "$__herdr_startup"
    fi
    unset __herdr_marker __herdr_startup
  fi
  if [[ ${__herdr_zdotdir_set-} == x ]]; then
    ZDOTDIR=$__herdr_zdotdir
  else
    unset ZDOTDIR
  fi
  __herdr_profile="${ZDOTDIR-$HOME}/$__herdr_stage"
  if [[ -r $__herdr_profile && ! $__herdr_profile -ef $__herdr_revision/$__herdr_stage ]]; then
    builtin source "$__herdr_profile"
  fi
  if [[ $__herdr_stage == .zlogin || ! -o rcs ]]; then
    if [[ -n ${__herdr_cwd-} ]]; then builtin cd -- "$__herdr_cwd"; fi
    unset __herdr_cwd __herdr_zdotdir __herdr_zdotdir_set __herdr_revision
  else
    __herdr_zdotdir_set=${ZDOTDIR+x}
    __herdr_zdotdir=${ZDOTDIR-}
    ZDOTDIR=$__herdr_revision
  fi
  unset __herdr_stage __herdr_profile
}
