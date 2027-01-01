set -euo pipefail

fail() {
    echo "$1" >&2
    exit 1
}

commit=$(git rev-parse --verify 'HEAD^{commit}') || fail 'Expected an exact release commit'
git rev-parse --verify 'origin/main^{commit}' >/dev/null || fail 'Expected origin/main to be present; fetch the full history before publishing'
if ! git merge-base --is-ancestor "$commit" origin/main; then
    fail 'Only a revision from main can be published'
fi
repo="repos/${GITHUB_REPOSITORY:?}"

head=$(gh api "$repo/commits/$commit/pulls" \
    --jq ".[] | select(.base.ref == \"main\" and .merged_at != null and .merge_commit_sha == \"$commit\") | .head.sha") \
    || fail 'Could not read the pull request merged as the release commit'
if [[ ! $head =~ ^[0-9a-f]+$ || ${#head} != "${#commit}" ]]; then
    fail 'Expected the release commit to be a pull request merged into main'
fi

reviewed=$(gh api "$repo/commits/$head" --jq '.commit.tree.sha') \
    || fail 'Could not read the tree of the reviewed pull request head'
tree=$(git rev-parse 'HEAD^{tree}')
if [[ ! $reviewed =~ ^[0-9a-f]+$ || ${#reviewed} != "${#commit}" ]]; then
    fail 'The reviewed pull request head has no valid tree'
fi
if [[ $reviewed != "$tree" ]]; then
    fail 'The release differs from the reviewed tree; update the release branch and run CI again'
fi

run=$(gh api "$repo/actions/workflows/ci.yml/runs?head_sha=$head&event=pull_request&per_page=1" \
    --jq "if (.workflow_runs | type) == \"array\" then .workflow_runs[0] | select(.head_sha == \"$head\" and .event == \"pull_request\" and .conclusion == \"success\") | .id else error(\"workflow runs must be a list\") end") \
    || fail 'Could not read the pull request CI run'
if [[ ! $run =~ ^[0-9]+$ ]]; then
    fail 'The latest pull request CI run must have succeeded'
fi

jobs=$(gh api "$repo/actions/runs/$run/jobs?per_page=100" \
    --jq '.jobs | if type == "array" then map(select(.conclusion == "success") | .name) else error("jobs must be a list") end') \
    || fail 'Could not read the jobs of the pull request CI run'
if ! jq -e 'type == "array" and (["check", "audit", "images"] - .) == []' <<< "$jobs" >/dev/null; then
    fail 'The pull request CI run must pass check, audit and images'
fi
echo "Release tree verified against CI run $run"
