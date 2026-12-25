#!/usr/bin/env bash
# Keeps a Claude session's private notes in sync between machines (CLAUDE.md, *The session's
# notes*). The notes are a private git repository, never this one.
#   tools/notes-sync.sh pull    at session start: fetch and fast-forward or rebase
#   tools/notes-sync.sh push    after each change: commit what changed, pull, push
#   tools/notes-sync.sh status  where the notes are, and whether they are in sync (default)
# COXSWAIN_NOTES names the notes folder; default is Claude's memory folder for this checkout.
# Exit 0: in sync (or nothing to do). 1: not set up or a conflict. Changes nothing but the notes.
set -u
mode=${1:-status}
root=$(git rev-parse --show-toplevel 2>/dev/null) || { echo "not in a clone" >&2; exit 1; }
# The main checkout is the folder above .worktrees/ when run from a worktree.
root=${root%/.worktrees/*}
dir=${COXSWAIN_NOTES:-$HOME/.claude/projects/$(printf %s "$root" | tr / -)/memory}

if [ ! -d "$dir/.git" ]; then
  echo "notes not set up: $dir is not a git repository (see CLAUDE.md, The session's notes)" >&2
  exit 1
fi
cd "$dir" || exit 1
if ! git remote | grep -q .; then
  echo "notes have no remote: add the private repository with git remote add origin" >&2
  exit 1
fi

case $mode in
  pull)
    git pull --rebase --autostash -q || { echo "notes: pull failed, resolve in $dir" >&2; exit 1; }
    echo "notes: up to date"
    ;;
  push)
    git add -A
    git diff --cached --quiet || git commit -q -m "notes"
    git pull --rebase --autostash -q || { echo "notes: pull failed, resolve in $dir" >&2; exit 1; }
    git push -q || { echo "notes: push failed" >&2; exit 1; }
    echo "notes: pushed"
    ;;
  status)
    git fetch -q || { echo "notes: fetch failed" >&2; exit 1; }
    dirty=$(git status --porcelain | wc -l)
    read -r behind ahead < <(git rev-list --left-right --count '@{upstream}...HEAD' 2>/dev/null || echo "0 0")
    echo "notes: $dir: $dirty changed, $ahead to push, $behind to pull"
    [ "$dirty" = 0 ] && [ "$ahead" = 0 ] && [ "$behind" = 0 ]
    ;;
  *) echo "usage: $0 [pull|push|status]" >&2; exit 1 ;;
esac
