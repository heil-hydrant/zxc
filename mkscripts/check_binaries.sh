#!/bin/sh
set -u

warnings=0
os=$(uname -s)
case "$os" in
Darwin)
	XATTR_BIN="xattr"
	;;
Linux)
	XATTR_BIN="getfattr"
	;;
*)
	XATTR_BIN=""
	echo "Warning: xattr tool check skipped on $os."
	warnings=$((warnings + 1))
	;;
esac

BINARIES="openssl tmux vim"
for binary in $BINARIES
do
	if command -v "$binary" > /dev/null 2>&1
	then
		echo "$binary........installed"
	else
		echo "Error: $binary is not installed. Please install it before proceeding."
		exit 1
	fi
done

if [ -n "$XATTR_BIN" ]
then
	if command -v "$XATTR_BIN" > /dev/null 2>&1
	then
		echo "$XATTR_BIN........installed"
	else
		echo "Warning: $XATTR_BIN is not installed. Request metadata will not display in Vim."
		warnings=$((warnings + 1))
	fi
fi

for binary in ffuf sqlmap
do
	if command -v "$binary" > /dev/null 2>&1
	then
		echo "$binary........installed"
	else
		echo "$binary........not installed (optional addon)"
	fi
done

if [ "$warnings" -eq 0 ]
then
	echo "All required binaries are present"
else
	echo "Required binaries checked with warnings"
fi
