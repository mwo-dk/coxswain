#!/usr/bin/env bash
# Fails, naming it, when a newer Release run of master may still release $TAG from another commit:
# that one holds a fix this run's commit lacks, so an older run started again must not publish
# over it. Run by release.yml's draft job and by draft-check.sh. May release $TAG: a run by hand,
# and the push of its release pull request ("Release X.Y.Z"), as in unreleased.sh; the other pushes'
# runs only test, and the Saturday rehearsal publishes nothing. A cancelled one does not count; a
# failed one does, since it is the one to go on from. A rehearsal by hand looks like a release here.
# Not readable, after retry.sh's tries: fails too. A rehearsal (REHEARSAL=true) publishes nothing,
# so it only asks, which proves the question before a release needs it.
# Needs GH_TOKEN (actions: read), REPO and TAG; run from the root.
set -euo pipefail
unread() { printf '%s\n' "$out"; echo "::error title=Runs not read::could not read whether a newer Release run releases $TAG (above): not going on. Try again: gh run rerun $GITHUB_RUN_ID --failed (a rehearsal in full)."; exit 1; }
q="[([.workflow_runs[].run_number] | min // 0),
  ([.workflow_runs[] | select(.run_number > $GITHUB_RUN_NUMBER and .conclusion != \"cancelled\" and .head_sha != \"$GITHUB_SHA\"
    and (.event == \"workflow_dispatch\" or (.event == \"push\" and (.display_title + \" \" | startswith(\"Release ${TAG#v} \")))))
    | (.id | tostring)][0] // \"none\")] | @tsv"
# Newest first: page by page until this run's own number is reached. Looked at twice: GitHub's
# list was seen to leave out, for a moment, a run that was there (29 Dec 2026).
look=1
for ((page = 1; ; page++)); do
  out=$(bash packaging/retry.sh gh api "repos/$REPO/actions/workflows/release.yml/runs?branch=master&per_page=100&page=$page" -q "$q") || unread
  IFS=$'\t' read -r oldest newer <<<"$(tail -1 <<<"$out")"
  [[ "$oldest" =~ ^[1-9][0-9]*$ && "$newer" =~ ^(none|[0-9]+)$ ]] || unread # an empty page too: this run is in the list
  if [ "$newer" != none ]; then
    if [ "${REHEARSAL:-}" = true ]; then echo "Run $newer is newer; a rehearsal goes on."; exit 0; fi
    echo "::error title=A newer Release run::run $newer is newer than this one and may release $TAG from a later commit: this run stops. Go on from run $newer; if it was only a rehearsal or is given up, start Release by hand on master (gh workflow run release.yml)."
    exit 1
  fi
  [ "$oldest" -gt "$GITHUB_RUN_NUMBER" ] && continue
  [ "$look" = 1 ] || break
  look=2 page=0
  sleep 15
done
echo "No newer Release run may release $TAG."
