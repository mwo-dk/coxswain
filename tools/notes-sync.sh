#!/usr/bin/env bash
# Keeps a Claude session's private notes in sync between machines (CLAUDE.md, *Any session can
# carry on from GitHub alone*). The notes are a private git repository, never this one.
#   tools/notes-sync.sh pull    at session start: fetch and rebase onto the remote
#   tools/notes-sync.sh push    after each change: commit what changed, pull, push
#   tools/notes-sync.sh status  where the notes are, and whether they are in sync (default)
# COXSWAIN_NOTES names the notes folder; default is Claude's memory folder for this checkout
# (every character of its path that is not a letter or digit becomes -).
# push refuses a remote that is not private (gh repo view); COXSWAIN_NOTES_REMOTE_OK=1 skips
# that check, for a remote that is not on GitHub.
# Exit 0: in sync or done. 1: not set up, no upstream, a rebase or conflict, a remote not
# private. Changes nothing but the notes.
set -u
mode=${1:-status}
case $mode in pull | push | status) ;; *) echo "usage: $0 [pull|push|status]" >&2; exit 1 ;; esac

if [ -n "${COXSWAIN_NOTES:-}" ]; then
  dir=$COXSWAIN_NOTES
else
  root=$(git rev-parse --show-toplevel 2>/dev/null) || { echo "not in a clone" >&2; exit 1; }
  root=${root%/.worktrees/*} # a worktree uses the main checkout's notes
  dir=$HOME/.claude/projects/$(printf %s "$root" | LC_ALL=C tr -c 'A-Za-z0-9' -)/memory
fi

if [ ! -d "$dir/.git" ]; then
  echo "notes not set up: $dir is not a git repository (see CLAUDE.md)" >&2
  exit 1
fi
cd "$dir" || exit 1
if ! git remote | grep -q .; then
  echo "notes have no remote: add the private repository with git remote add origin" >&2
  exit 1
fi
for r in rebase-merge rebase-apply; do
  if [ -e "$(git rev-parse --git-path $r)" ]; then
    echo "notes: a rebase is in progress in $dir; finish or abort it first" >&2
    exit 1
  fi
done
has_upstream() { git rev-parse --abbrev-ref '@{upstream}' >/dev/null 2>&1; }

pull() {
  has_upstream || { echo "notes: no upstream (git push -u origin HEAD in $dir)" >&2; return 1; }
  git pull --rebase --autostash -q || { echo "notes: pull failed or conflict, resolve in $dir" >&2; return 1; }
}

case $mode in
  pull)
    pull || exit 1
    echo "notes: up to date"
    ;;
  push)
    if [ -z "${COXSWAIN_NOTES_REMOTE_OK:-}" ]; then
      url=$(git remote get-url "$(git remote | head -n1)")
      priv=$(gh repo view "$url" --json isPrivate -q .isPrivate 2>/dev/null)
      if [ "$priv" != true ]; then
        echo "notes: refusing to push: the remote is not confirmed private (set COXSWAIN_NOTES_REMOTE_OK=1 only for a private remote that is not on GitHub)" >&2
        exit 1
      fi
    fi
    git add -A
    git diff --cached --quiet || git commit -q -m "notes"
    if has_upstream; then
      pull || exit 1
      git push -q || { echo "notes: push failed" >&2; exit 1; }
    else
      git push -q -u "$(git remote | head -n1)" HEAD || { echo "notes: push failed" >&2; exit 1; }
    fi
    echo "notes: pushed"
    ;;
  status)
    has_upstream || { echo "notes: $dir: no upstream" >&2; exit 1; }
    git fetch -q || { echo "notes: fetch failed" >&2; exit 1; }
    dirty=$(git status --porcelain | wc -l)
    read -r behind ahead < <(git rev-list --left-right --count '@{upstream}...HEAD')
    echo "notes: $dir: $dirty changed, $ahead to push, $behind to pull"
    [ "$dirty" = 0 ] && [ "$ahead" = 0 ] && [ "$behind" = 0 ]
    ;;
esac
