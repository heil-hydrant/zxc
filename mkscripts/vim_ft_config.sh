#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
FT_PLUGIN_PATH=${HOME:?}/.vim/ftplugin
FT_CONFIG_FILES="his.vim req.vim wreq.vim"

if [ ! -d "$FT_PLUGIN_PATH" ]
then
        echo "Creating directory..........$FT_PLUGIN_PATH"
        mkdir -p "$FT_PLUGIN_PATH"
else
        echo "Directory.................$FT_PLUGIN_PATH exists"
fi

# Check if config files exist
for f in $FT_CONFIG_FILES
do
        dest="$FT_PLUGIN_PATH/$f"
        if [ -f "$dest" ]
        then
                echo "Config File exists........$f"
        elif [ -e "$dest" ] || [ -L "$dest" ]
        then
                echo "Destination is not a regular file: $dest" >&2
                exit 1
        else
                echo "Missing Config file........$f"
                cp "$ROOT/config/example/ftplugin/$f" "$dest"
                echo "Copied default config file........$f"
        fi
done
