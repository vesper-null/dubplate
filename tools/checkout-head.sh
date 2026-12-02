# For the build scripts (sourced): checkout_head DIR puts a clean copy of the last commit in DIR, so
# a build is always of a commit, never of half-finished edits in the working tree.
checkout_head() {
    head=$(git rev-parse HEAD)
    if [ "$(cat "$1/.commit" 2>/dev/null)" != "$head" ]; then
        rm -rf "$1" && mkdir -p "$1"
        # -m: date the files now, so cargo rebuilds even when going back to an older commit
        git archive HEAD | tar -x -m -C "$1"
        echo "$head" > "$1/.commit"
    fi
    echo "Building commit $(git log -1 --format='%h %s' | cut -c1-72)"
    if [ -n "$(git status --porcelain -- src Cargo.toml Cargo.lock tests)" ]; then
        echo "  (uncommitted changes in src/, tests/ or Cargo.* are not in this build)"
    fi
}
