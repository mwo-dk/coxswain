#!/usr/bin/env bash
# Fails at once unless the draft this Release run made (id $ID, tag $TAG) is still there and is
# still this run's: its notes name this run (`<!-- release run N -->`, written by the draft job).
# Run by release.yml before each upload by tag and before publishing. Without it, `gh run rerun
# --failed` after another run had made a new draft for the same tag would upload this run's files,
# from its own commit, into that one; and a rehearsal's, whose draft `discard` deleted, would fail
# later and less clearly. The build jobs cannot run it: they have a read token only, which does
# not see drafts.
# With FILES (publish, rehearse) the draft must also hold exactly the files `verify` checked
# (draft-files.sh), so one emptied or changed since is never published.
# A release also stops when a newer Release run is to release this version (newer-run.sh).
# Needs GH_TOKEN (actions: read), REPO, TAG and ID; run from the root.
set -euo pipefail
again="go on from the newest Release run for $TAG; if this is it, start it again in full (gh run rerun $GITHUB_RUN_ID, without --failed)"
q="[.draft, .tag_name, (.body | tostring | contains(\"<!-- release run $GITHUB_RUN_ID -->\")), (.body | tostring | contains(\"<!-- rehearsal -->\"))] | @tsv"
if ! out=$(bash packaging/retry.sh gh api "repos/$REPO/releases/$ID" -q "$q"); then
  printf '%s\n' "$out"
  case "$out" in
    *"HTTP 404"*) echo "::error title=No draft::the draft $TAG (id $ID) this run made is gone (another Release run replaced it, it was deleted by hand, or this is a rehearsal): $again." ;;
    *) echo "::error title=Draft check failed::could not read release $ID of $TAG (above)." ;;
  esac
  exit 1
fi
line=$(tail -1 <<<"$out")
IFS=$'\t' read -r draft tag ours rehearsal <<<"$line"
# PUBLISHED=ok (the publish job): published already by this run, as when the edit went through
# but its answer was lost; publishing again is harmless, and the channels follow.
if [ "$draft" = false ] && [ "${PUBLISHED:-}" = ok ] && [ "$tag" = "$TAG" ] && [ "$ours" = true ]; then
  echo "$TAG (id $ID) is published already, by this run."; exit 0
fi
if [ "$draft" = false ] && [ "$tag" = "$TAG" ] && [ "$ours" = true ]; then
  echo "::error title=Published already::this run has published $TAG. Channels left to update: gh run rerun $GITHUB_RUN_ID --failed."; exit 1
fi
if [ "$draft" != true ] || [ "$tag" != "$TAG" ] || [ "$ours" != true ]; then
  echo "::error title=Not this run's draft::release $ID is draft=$draft, tag $tag, this run's: $ours. Expected this run's draft of $TAG: $again."
  exit 1
fi
REHEARSAL=$rehearsal bash .github/newer-run.sh
if [ -n "${FILES+set}" ]; then
  now=$(.github/draft-files.sh | sha256sum | cut -d' ' -f1)
  if [ -z "$FILES" ] || [ "$now" != "$FILES" ]; then
    echo "::error title=Not the files checked::the draft $TAG (id $ID) does not hold the files the verify job checked. Start this run again in full (gh run rerun $GITHUB_RUN_ID)."
    exit 1
  fi
fi
echo "The draft $TAG (id $ID) is this run's."
