#!/bin/sh
# Prints the nginx Content-Security-Policy header for the web app. Inline scripts are allowed only
# by the hashes of those in the built index.html (Trunk's loader changes with every build).
set -eu
index="${1:-/var/www/html/index.html}"

tmp=$(mktemp -d)
awk -v dir="$tmp" 'BEGIN { RS = "\001"; n = 0 } {
    s = $0
    while ((i = index(s, "<script")) > 0) {
        s = substr(s, i)
        j = index(s, ">")
        tag = substr(s, 1, j)
        s = substr(s, j + 1)
        k = index(s, "</script>")
        if (tag !~ / src=/) { n++; f = dir "/" n; printf "%s", substr(s, 1, k - 1) > f; close(f) }
        s = substr(s, k + 9)
    }
}' "$index"

sources="'self' 'wasm-unsafe-eval'"
for f in "$tmp"/*; do
    [ -f "$f" ] || continue
    sources="$sources 'sha256-$(openssl dgst -sha256 -binary "$f" | openssl base64 -A)'"
done
rm -rf "$tmp"

echo "add_header Content-Security-Policy \"script-src $sources; worker-src 'self' blob:; object-src 'none'; base-uri 'self'\" always;"
