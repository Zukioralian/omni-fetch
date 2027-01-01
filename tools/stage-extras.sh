#!/bin/sh
# Copy the man page, shell completions, example presets and the
# license into a staging directory next to the binary, so release
# archives and packages carry them. Usage: stage-extras.sh DIR
set -eu
dest=${1:?usage: stage-extras.sh DIR}
mkdir -p "$dest/man" "$dest/completions" "$dest/examples"
cp docs/man/omni-fetch.1 "$dest/man/omni-fetch.1"
cp src/completion/bash.txt "$dest/completions/omni-fetch.bash"
cp src/completion/zsh.txt "$dest/completions/_omni-fetch"
cp src/completion/fish.txt "$dest/completions/omni-fetch.fish"
cp src/completion/powershell.txt "$dest/completions/omni-fetch.ps1"
cp examples/presets/*.toml "$dest/examples/"
cp LICENSE "$dest/LICENSE"
