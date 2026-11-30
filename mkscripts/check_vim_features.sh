#!/bin/sh
set -u

msg="Build Vim| https://github.com/vim/vim/blob/master/src/INSTALL"

VIM_FEATURES="+channel +terminal +timers +popupwin"
for feature in $VIM_FEATURES
do
	if vim --version | grep -q -- "$feature"
	then
		echo "vim $feature feature........found"
	else
		echo "vim $feature feature........not found"
		echo "$msg"
		exit 1
	fi
done

# Check whether unix socket feature present
# Ubuntu uses vim 8.x version
if ! vim --clean -es \
	-c 'if !has("patch-8.2.4684") | cquit | endif' \
	-c 'qall' </dev/null >/dev/null 2>&1
then
	echo "vim unix socket feature........not found"
	echo "$msg"
	exit 1
fi
