#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
PLUGIN_PATH=${HOME:?}/.vim/plugin

if [ ! -d "$PLUGIN_PATH" ]
then
        echo "Creating directory..........$PLUGIN_PATH"
        mkdir -p "$PLUGIN_PATH"
else
        echo "Directory.................$PLUGIN_PATH exists"
fi

# Copy zxc.vim
dest="$PLUGIN_PATH/zxc.vim"
if [ -f "$dest" ]
then
        echo "Config File exists........zxc.vim"
elif [ -e "$dest" ] || [ -L "$dest" ]
then
        echo "Destination is not a regular file: $dest" >&2
        exit 1
else
        cp "$ROOT/config/example/zxc.vim" "$dest"
        echo "Copied zxc.vim"
fi
