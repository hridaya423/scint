#!/usr/bin/env bash
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
compiler=$1 work=$2 stock=$3 jobs=$4
source "$here/training-more.sh"
projects=$(mktemp -d "$work/projects.XXXXXXXX")
trap 'rm -rf "$projects"' EXIT
python3 "$here/workloads.py" "$compiler" "$stock/bin/cargo" "$TRAINING_DIR" "$projects" "$jobs"
while read -r name repository commit edit extra <&3; do
    [[ $name == \#* || -z $name ]] && continue
    cp -a "$TRAINING_DIR/$name" "$projects/$name"
    more_commands "$projects/$name"
done 3<"$here/training.txt"
more_doctests
