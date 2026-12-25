#!/usr/bin/env bash
# Tests tools/notes-sync.sh with bare remotes in a temporary folder and a stand-in HOME.
set -u
here=$(cd "$(dirname "$0")" && pwd)
sync=$here/notes-sync.sh
t=$(mktemp -d)
trap 'rm -rf "$t"' EXIT
export HOME="$t/home"
mkdir -p "$HOME"
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
unset COXSWAIN_NOTES
fail=0
check() { # name, expected exit, command...
  local n=$1 want=$2
  shift 2
  "$@" >"$t/out" 2>&1
  local got=$?
  if [ "$got" != "$want" ]; then echo "FAIL $n: exit $got, want $want"; cat "$t/out"; fail=1; else echo "ok   $n"; fi
}

# A checkout whose path has a space, and its notes folder as Claude would name it.
co="$t/my clone"
git init -q "$co"
enc=$(printf %s "$co" | LC_ALL=C tr -c 'A-Za-z0-9' -)
notes="$HOME/.claude/projects/$enc/memory"

cd "$co" || exit 1
check "bad mode" 1 "$sync" frob
check "not set up" 1 "$sync" status

git init -q --bare -b main "$t/r.git"
mkdir -p "$notes"
git -C "$notes" init -q -b main
git -C "$notes" remote add origin "$t/r.git"
echo one >"$notes/a.md"
export COXSWAIN_NOTES_REMOTE_OK=1
check "no upstream status" 1 "$sync" status
check "first push" 0 "$sync" push
check "in sync" 0 "$sync" status
check "push refused without the override" 1 env -u COXSWAIN_NOTES_REMOTE_OK PATH="$t/nogh:$PATH" "$sync" push

# From a worktree path the same notes are found.
mkdir -p "$co/.worktrees"
git -C "$co" commit -q --allow-empty -m i
git -C "$co" worktree add -q "$co/.worktrees/w" -b w
cd "$co/.worktrees/w" || exit 1
check "worktree finds the notes" 0 "$sync" status
cd "$co" || exit 1

# A second machine: clone, change, push; then pull here.
git clone -q "$t/r.git" "$t/other"
echo two >"$t/other/b.md"
git -C "$t/other" add -A && git -C "$t/other" commit -qm two && git -C "$t/other" push -q
check "behind" 1 "$sync" status
check "clean pull" 0 "$sync" pull
check "pulled file" 0 test -f "$notes/b.md"
echo three >>"$notes/a.md"
check "push change" 0 "$sync" push

# A conflict: both change a.md.
git -C "$t/other" pull -q --rebase
echo other >>"$t/other/a.md"
git -C "$t/other" add -A && git -C "$t/other" commit -qm x && git -C "$t/other" push -q
echo mine >>"$notes/a.md"
git -C "$notes" add -A && git -C "$notes" commit -qm y
check "conflict" 1 "$sync" pull
check "rebase in progress refuses pull" 1 "$sync" pull
check "rebase in progress refuses push" 1 "$sync" push
git -C "$notes" rebase --abort

exit $fail
