#!/bin/bash
# All mutable fixtures live under the new client. Never source a project's .env.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$(uname -sm)" != "Darwin arm64" ]]; then
  echo "This lab script targets Apple Silicon macOS" >&2
  exit 1
fi
mkdir -p .lab/sfu .lab/webapp
(cd ../server && go build -mod=readonly -o ../client-native/.lab/api .)
cp -R ../mediasoup-server/{package.json,package-lock.json,src} .lab/sfu/
(cd .lab/sfu && npm ci --no-audit --no-fund)
cp -R ../client-react/{src,public,index.html,vite.config.ts,package.json,package-lock.json,tsconfig*.json} .lab/webapp/
(
  cd .lab/webapp
  if [[ ! -e node_modules ]]; then npm ci --no-audit --no-fund; fi
  VITE_API_URL=http://127.0.0.1:18480 node_modules/.bin/vite build --configLoader runner
)
cd .lab
npm install --prefix . --no-audit --no-fund --save-exact @embedded-postgres/darwin-arm64@18.4.0-beta.17
if [[ ! -x redis-7.4.7/src/redis-server ]]; then
  curl -fsSL https://download.redis.io/releases/redis-7.4.7.tar.gz -o redis.tar.gz
  echo 'c97e57b0df330a9e091cacff012bebe763c275398cf36ff44cdba876814b595b  redis.tar.gz' | shasum -a 256 -c -
  tar xzf redis.tar.gz
  make -C redis-7.4.7 -j3 redis-server
fi
say -v Samantha -o web-source.aiff 'Hold the bridge. Team two, fall back now.'
say -v Daniel -o native-source.aiff 'One enemy on the left. Push forward, three, two, one.'
for source in native web; do
  ffmpeg -loglevel error -y -i "$source-source.aiff" -ar 48000 -ac 1 "$source.wav"
  ffmpeg -loglevel error -y -i "$source.wav" -f s16le "$source.pcm"
done
