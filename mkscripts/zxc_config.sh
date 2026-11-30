#!/bin/sh
set -eu

SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)
ROOT=$(CDPATH= cd -- "$SCRIPT_DIR/.." && pwd)
CONFIG_PATH=${HOME:?}/.config/zxc
CONFIG_FILES="config.toml alias tmux.conf"

if [ ! -d "$CONFIG_PATH" ]
then
        echo "Creating config directory........$CONFIG_PATH"
        mkdir -p "$CONFIG_PATH"
else
        echo "Config directory exists........$CONFIG_PATH"
fi

# Check if config files exist
for f in $CONFIG_FILES
do
        dest="$CONFIG_PATH/$f"
        if [ -f "$dest" ]
        then
                echo "Config File exists........$f"
        elif [ -e "$dest" ] || [ -L "$dest" ]
        then
                echo "Destination is not a regular file: $dest" >&2
                exit 1
        else
                echo "Missing Config file........$f"
                cp "$ROOT/config/$f" "$dest"
                echo "Copied default config file........$f"
        fi
done
