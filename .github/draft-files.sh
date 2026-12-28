#!/usr/bin/env bash
# The files in the release $ID: id, name, state and size of each. An asset's bytes never change
# under one id, so the same list is the same files. release.yml's `verify` hands on the list's hash
# once it has checked them all; draft-check.sh compares it before publishing, which may be an
# attempt later. Needs GH_TOKEN, REPO and ID.
set -euo pipefail
gh api --paginate "repos/$REPO/releases/$ID/assets" -q '.[] | [.id, .name, .state, .size] | @tsv' | LC_ALL=C sort
