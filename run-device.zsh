#!/bin/zsh
set -e
unsetopt BG_NICE
cd -- "${0:A:h}"

bridge_mode=live
bridge_args=()
if (( $# == 1 )) && [[ "$1" == --demo ]]; then
  bridge_mode=demo
  bridge_args=(--demo)
elif (( $# != 0 )); then
  print -u2 'Usage: zsh run-device.zsh [--demo]'
  exit 2
fi

serial_port="${VISACLI_SERIAL_PORT:-/dev/cu.usbserial-10}"
export VISACLI_BRIDGE_PORT="${VISACLI_BRIDGE_PORT:-8001}"

if lsof -t "$serial_port" >/dev/null 2>&1; then
  print -u2 "Serial monitor is open on $serial_port. Exit it with Ctrl+C first."
  exit 1
fi
if lsof -t -iTCP:"$VISACLI_BRIDGE_PORT" -sTCP:LISTEN >/dev/null 2>&1; then
  print -u2 "Port $VISACLI_BRIDGE_PORT is in use. Set VISACLI_BRIDGE_PORT to a free port."
  exit 1
fi

if [[ "$bridge_mode" == live ]]; then
  if [[ -z "${VISACLI_MCP_ENTRY:-}" ]]; then
    visa_install="$(npm root -g)/@visa/cli"
    if [[ ! -r "$visa_install/dist/mcp-server/index.js" ]]; then
      visa_install="$PWD/.visa-cli-tools/node_modules/@visa/cli"
      if [[ ! -r "$visa_install/dist/mcp-server/index.js" ]]; then
        npm install --prefix "$PWD/.visa-cli-tools" --no-audit --no-fund @visa/cli
      fi
    fi
    export VISACLI_MCP_ENTRY="$visa_install/dist/mcp-server/index.js"
    export PATH="${visa_install:h:h}/.bin:$PATH"
  fi

  if ! node bridge.mjs --check; then
    if ! command -v visa >/dev/null; then
      print -u2 'Connect the official Visa CLI on this Mac, then rerun this script.'
      exit 1
    fi
    visa connect --no-hud
    node bridge.mjs --check
  fi
fi

if [[ -z "${VISACLI_WIFI_SSID:-}" ]]; then
  read -r 'VISACLI_WIFI_SSID?Wi-Fi SSID: '
fi
if [[ -z "${VISACLI_WIFI_PASSWORD+x}" ]]; then
  read -rs 'VISACLI_WIFI_PASSWORD?Wi-Fi password: '
  print
fi
export VISACLI_WIFI_SSID VISACLI_WIFI_PASSWORD
mac_ip="${VISACLI_BRIDGE_HOST:-$(ifconfig en0 | awk '/inet / {print $2; exit}')}"
if [[ -z "$mac_ip" ]]; then
  print -u2 'Set VISACLI_BRIDGE_HOST to the Mac LAN address.'
  exit 1
fi
export VISACLI_BACKEND_URL="http://$mac_ip:$VISACLI_BRIDGE_PORT"
export VISACLI_DEVICE_TOKEN="${VISACLI_DEVICE_TOKEN:-$(openssl rand -hex 32)}"

if [[ -r /private/tmp/visacli-std-idf-env.zsh ]]; then
  source /private/tmp/visacli-std-idf-env.zsh
else
  source /Users/kotra/export-esp.sh
fi
VISACLI_VOICE="${VISACLI_VOICE:-1}" cargo +esp build -Zbuild-std=std,panic_abort --locked

node bridge.mjs "${bridge_args[@]}" &
bridge_pid=$!
trap 'kill "$bridge_pid" 2>/dev/null || true' EXIT
node --input-type=module - "$bridge_mode" <<'JS'
const url = 'http://127.0.0.1:' + process.env.VISACLI_BRIDGE_PORT + '/health';
const headers = { 'X-Device-Token': process.env.VISACLI_DEVICE_TOKEN };
let response;
for (let attempt = 0; attempt < 20 && !response; attempt++) {
  try {
    response = await fetch(url, { headers, signal: AbortSignal.timeout(10000) });
  } catch {
    await new Promise((resolve) => setTimeout(resolve, 150));
  }
}
const health = response?.ok ? await response.json() : null;
const mode = process.argv[2];
if (health?.service !== 'visacli-device-bridge' || health.mode !== mode) {
  throw new Error('Bridge did not pass the ' + mode + ' health check.');
}
console.log('Visa CLI bridge passed health check (' + mode + ').');
JS
espflash flash --port "$serial_port" --monitor \
  target/xtensa-esp32s3-espidf/debug/visacli-device-firmware-std
