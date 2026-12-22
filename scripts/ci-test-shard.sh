#!/usr/bin/env bash
# Usage: bash scripts/ci-test-shard.sh <shard-index> <shard-count> <package>...
# Prints the `cargo test` target options (--lib, --bin NAME, --test NAME) of one shard.
# Every target belongs to exactly one shard. Prints nothing and fails when it cannot decide
# (docs/adr/0245-shard-slow-ci-test-jobs.md).
set -euo pipefail

fail() {
  printf 'ci-test-shard: %s\n' "$1" >&2
  exit 1
}

(( $# >= 3 )) || fail 'usage: ci-test-shard.sh <shard-index> <shard-count> <package>...'
index=$1
count=$2
shift 2
for number in "$index" "$count"; do
  [[ "$number" =~ ^(0|[1-9][0-9]{0,5})$ ]] || fail "not a number: '$number'"
done
(( index < count )) || fail "shard index $index is out of range for $count shards"

metadata=$(cargo metadata --no-deps --format-version 1)

# jq evaluates the whole list before it prints, so an error leaves stdout empty.
# jq on Windows may end lines with CRLF.
jq -r --argjson index "$index" --argjson count "$count" '
  .packages as $all
  | [ $ARGS.positional[] as $name
      | ([$all[] | select(.name == $name)] | first // error("no such package: \($name)"))
      | .targets[]
      | .name as $target
      | .kind as $kind
      | if ($kind - ["lib", "rlib", "dylib", "cdylib", "staticlib", "proc-macro"]) == [] then [0, "--lib"]
        elif $kind == ["bin"] then [1, "--bin \($target)"]
        elif $kind == ["test"] then [2, "--test \($target)"]
        else error("unknown kind of target: \($name) \($target) \($kind)")
        end
    ]
  | unique
  | if length < $count then error("\($count) shards for \(length) targets") else . end
  | to_entries[]
  | select(.key % $count == $index)
  | .value[1]
' --args "$@" <<< "$metadata" | tr -d '\r'
