#!/usr/bin/env bash
# Fails, naming it, when a newer Release run of master is to release $TAG from another commit: an
# older run, started again, must not publish the commit without the newer one's fix. Run by
# release.yml's draft job and by draft-check.sh. A newer run counts while it is not completed, when
# it may release $TAG: one started by hand, or the push of its release pull request ("Release
# X.Y.Z"), as in unreleased.sh; and completed too when it is $HOLDER, whose draft is there (the
# draft job). So one that failed its tests stops nothing. Rehearsals (`run-name`) never count, and
# one that asks (REHEARSAL=true) goes on, which proves the question before a release needs it.
# Not readable, after retry.sh's tries, or without this run in it: fails too.
# Needs GH_TOKEN (actions: read), REPO and TAG; run from the root.
set -euo pipefail
q="if any(.[]; .number == $GITHUB_RUN_NUMBER) then
  [.[] | select(.number > $GITHUB_RUN_NUMBER and .headSha != \"$GITHUB_SHA\"
      and .event != \"schedule\" and (.displayTitle | startswith(\"Rehearsal\") | not)
      and (.databaseId == ${HOLDER:-0} or .status != \"completed\"
        and (.event == \"workflow_dispatch\" or (.displayTitle + \" \" | startswith(\"Release ${TAG#v} \")))))
    | .databaseId][0] // \"none\"
  else \"this run is not in the list\" end"
# Looked at twice: GitHub's list was seen to leave out, for a moment, a run that was there (29 Dec 2026).
for look in 1 2; do
  [ "$look" = 1 ] || sleep 15
  out=$(bash packaging/retry.sh gh run list -R "$REPO" --workflow release.yml --branch master --limit 300 \
    --json databaseId,number,status,event,displayTitle,headSha -q "$q") || true
  newer=$(tail -1 <<<"$out")
  if [[ ! "$newer" =~ ^(none|[0-9]+)$ ]]; then
    printf '%s\n' "$out"
    echo "::error title=Runs not read::could not read whether a newer Release run releases $TAG (above): not going on. Try again: gh run rerun $GITHUB_RUN_ID --failed (a rehearsal in full)."
    exit 1
  fi
  [ "$newer" = none ] || [ "${REHEARSAL:-}" = true ] || {
    echo "::error title=A newer Release run::run $newer is newer than this one and is to release $TAG from a later commit: this run stops. Go on from run $newer."
    exit 1
  }
done
echo "No newer Release run stops this one."
