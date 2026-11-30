#!/bin/sh
set -eu

CONFIG_PATH=${HOME:?}/.config/zxc
SCRIPT_DIR=$(CDPATH= cd -- "$(dirname -- "$0")" && pwd)

command -v openssl >/dev/null 2>&1 || {
	echo "openssl is not installed" >&2
	exit 1
}

mkdir -p "$CONFIG_PATH"

if [ -f "$CONFIG_PATH/zxca.crt" ] && [ -f "$CONFIG_PATH/private.key" ]
then
	if grep -q -- '-----BEGIN PRIVATE KEY-----' "$CONFIG_PATH/private.key"
	then
		chmod 600 "$CONFIG_PATH/private.key"
		chmod 644 "$CONFIG_PATH/zxca.crt"
		echo "Certificates already exist"
		exit 0
	fi

	if grep -q -- '-----BEGIN RSA PRIVATE KEY-----' "$CONFIG_PATH/private.key"
	then
		if grep -q -- 'Proc-Type: 4,ENCRYPTED' "$CONFIG_PATH/private.key"
		then
			echo "Encrypted PKCS#1 private key is not supported: $CONFIG_PATH/private.key" >&2
			exit 1
		fi

		rc=0
		sh "$SCRIPT_DIR/confirm.sh" CONVERT_KEY "${CONVERT_KEY:-ask}" \
			"Existing private.key is PKCS#1; convert to PKCS#8 ? [y/N] " || rc=$?
		case "$rc" in
		0)
			echo "Converting private key to PKCS#8"
			umask 077
			tmp_key="$CONFIG_PATH/private.key.tmp.$$"
			trap 'rm -f "$tmp_key"' 0
			trap 'rm -f "$tmp_key"; exit 1' 1 2 15
			openssl pkcs8 -topk8 -nocrypt \
				-in "$CONFIG_PATH/private.key" -out "$tmp_key"
			chmod 600 "$tmp_key"
			mv -f "$tmp_key" "$CONFIG_PATH/private.key"
			trap - 0 1 2 15
			chmod 644 "$CONFIG_PATH/zxca.crt"
			echo "Certificates already exist"
			exit 0
			;;
		1)
			echo "Skipped private.key conversion (zxc requires PKCS#8)."
			exit 0
			;;
		*)
			exit "$rc"
			;;
		esac
	fi

	echo "Unsupported private key format: $CONFIG_PATH/private.key" >&2
	exit 1
fi

echo "Generating new pair"
umask 077
openssl genpkey -algorithm RSA -pkeyopt rsa_keygen_bits:2048 \
	-out "$CONFIG_PATH/private.key"
chmod 600 "$CONFIG_PATH/private.key"

openssl req -x509 -new -nodes -key "$CONFIG_PATH/private.key" -sha256 \
	-days 1024 -out "$CONFIG_PATH/zxca.crt" \
	-extensions v3_req -config "$SCRIPT_DIR/CA.cnf"

chmod 644 "$CONFIG_PATH/zxca.crt"
