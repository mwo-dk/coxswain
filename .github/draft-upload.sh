#!/usr/bin/env bash
# Uploads one file to the release $ID, by its id: `gh release upload` goes by the tag, which by then
# may name another run's draft. release.yml runs it through packaging/retry.sh. When the upload
# fails, a file of that name goes first (a failed try can leave one half uploaded), then once more.
#   .github/draft-upload.sh FILE
# Needs GH_TOKEN, REPO and ID.
set -euo pipefail
name=$(basename "$1")
send() {
  gh api -X POST "https://uploads.github.com/repos/$REPO/releases/$ID/assets?name=$name" \
    -H "Content-Type: application/octet-stream" --input "$1" --silent
}
if ! send "$1"; then
  old=$(gh api --paginate "repos/$REPO/releases/$ID/assets" -q ".[] | select(.name == \"$name\") | .id")
  for a in $old; do gh api -X DELETE "repos/$REPO/releases/assets/$a"; done
  send "$1"
fi
echo "Uploaded $name"
