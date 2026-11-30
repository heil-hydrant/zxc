#!/bin/sh
set -u

name=${1:?}
ans=${2-}
prompt=${3:?}

if [ "$ans" = "ask" ] || [ -z "$ans" ]
then
	if [ ! -t 0 ]
	then
		printf 'Non-interactive shell: set %s=y or %s=n.\n' "$name" "$name" >&2
		exit 2
	fi
	printf '%s' "$prompt"
	read -r ans || exit 2
	ans=${ans:-N}
fi

case "$ans" in
[yY]) exit 0 ;;
[nN]) exit 1 ;;
*) printf 'Invalid %s value: %s (use y or n).\n' "$name" "$ans" >&2; exit 2 ;;
esac
