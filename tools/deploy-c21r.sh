#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
STAGE="$ROOT/dist/site"

rm -rf "$STAGE"
mkdir -p "$STAGE/web" "$STAGE/docs/review" "$STAGE/assets/icon"

cp "$ROOT/index.html" "$ROOT/review.html" "$ROOT/web.html" "$STAGE/"
cp "$ROOT/web/meteor-blitz.wasm" "$ROOT/web/data.pack.gz" "$ROOT/web/mq_js_bundle.js" "$STAGE/web/"
cp "$ROOT/docs/review/"*.webp "$ROOT/docs/review/"*.jpg "$STAGE/docs/review/"
cp "$ROOT/assets/icon/icon-64.png" "$STAGE/assets/icon/"

# Empty .assetsignore replaces cf's default ignore list cleanly.
: > "$STAGE/.assetsignore"

echo "Staged $(find "$STAGE" -type f | wc -l | tr -d ' ') files ($(du -sh "$STAGE" | awk '{print $1}')) in $STAGE"

cd "$ROOT"
npx --yes cf@latest deploy "$STAGE" "$@"
