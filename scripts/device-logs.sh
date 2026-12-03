#!/usr/bin/env bash
# Read the FaveShare iPhone activity log from this Mac over USB or Wi-Fi, without exporting
# anything on the phone. For people and for agents (plain text out, no prompts).
#
#   scripts/device-logs.sh [pull]            copy the log to ./device-logs and merge it (default)
#   scripts/device-logs.sh tail [-n 200]     pull, then print the last N merged lines
#   scripts/device-logs.sh watch [-i 5]      pull every few seconds and print new lines (Ctrl-C stops)
#   scripts/device-logs.sh exports           fetch the newest file made by Settings > Share activity log
#   scripts/device-logs.sh devices           list iPhones and how they are connected
#   scripts/device-logs.sh received [-n 200] [--from <device>]
#                                            newest log my devices SENT to this Mac (any build, also
#                                            TestFlight/App Store): its path, or its last N lines
#
# Options (any command): --device <id|name> (or FAVESHARE_DEVICE), --out <dir> (default ./device-logs).
#
# How it works: development-signed builds copy <App Group>/logs (app + Share Extension) into the
# app's own Library/Caches/DeviceLogs every few seconds while FaveShare runs (DeviceLogMirror.swift);
# `devicectl` reads that folder. It cannot read the App Group container itself, and it can read
# app containers of development-signed builds only (not TestFlight / App Store).
#
# Wi-Fi: pair the iPhone once over USB, then in Xcode > Devices and Simulators tick
# "Connect via network". The iPhone and the Mac must be on the same network; devicectl picks USB or
# Wi-Fi by itself. See docs/activity-log.md "Reading the log from a Mac".
set -euo pipefail

BUNDLE_ID="com.localpocket.ios"
MIRROR_DIR="Library/Caches/DeviceLogs"
DEVICE="${FAVESHARE_DEVICE:-}"
OUT="./device-logs"
CMD="pull"
LINES=200
LINES_SET=0
FROM=""
INTERVAL=5

die() { echo "device-logs: $*" >&2; exit 1; }

if [[ $# -gt 0 && "$1" != -* ]]; then CMD="$1"; shift; fi
while [[ $# -gt 0 ]]; do
  case "$1" in
    --device|-d) DEVICE="${2:?}"; shift 2 ;;
    --out|-o) OUT="${2:?}"; shift 2 ;;
    -n) LINES="${2:?}"; LINES_SET=1; shift 2 ;;
    --from) FROM="${2:?}"; shift 2 ;;
    -i) INTERVAL="${2:?}"; shift 2 ;;
    -h|--help) sed -n '2,25p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) die "unknown option $1 (see --help)" ;;
  esac
done

# Logs my devices sent to this Mac (Settings > Send activity log to … on the iPhone, or a shared
# FaveShare-log-*.txt sent with Send to …): the Mac app keeps them in <data dir>/received-logs/<device>/.
# Direct-download and App Store editions keep their data in different places; both are searched.
if [[ "$CMD" == received ]]; then
  roots=()
  for d in "$HOME/Library/Application Support/LocalPocket" \
           "$HOME/Library/Containers/com.localpocket.ios/Data/Library/Application Support/LocalPocket" \
           "$HOME/Library/Containers/com.localpocket.mac/Data/Library/Application Support/LocalPocket"; do
    [[ -d "$d/received-logs" ]] && roots+=("$d/received-logs")
  done
  [[ ${#roots[@]} -gt 0 ]] || die "no logs received yet: on the iPhone, Settings > Activity log > Send activity log to <this Mac>"
  newest="$(find "${roots[@]}" -mindepth 2 -maxdepth 2 -name '*.txt' -path "*/received-logs/${FROM:-*}/*" -print0 2>/dev/null \
            | xargs -0 stat -f '%m%t%N' 2>/dev/null | sort -rn | head -1 | cut -f2-)"
  [[ -n "$newest" ]] || die "no logs received${FROM:+ from $FROM} yet"
  if [[ $LINES_SET == 1 ]]; then
    echo "device-logs: $newest" >&2
    tail -n "$LINES" "$newest"
  else
    echo "$newest"
  fi
  exit 0
fi

command -v xcrun >/dev/null || die "needs Xcode (xcrun devicectl)"
TMP="$(mktemp -d "${TMPDIR:-/tmp}/device-logs.XXXXXX")"
trap 'rm -rf "$TMP"' EXIT

# Runs devicectl quietly; on failure prints its output and the reason.
dctl() {
  if ! xcrun devicectl "$@" >"$TMP/devicectl.out" 2>&1; then
    grep -vE "provisioning paramter|manage create|^[0-9:]{8}  " "$TMP/devicectl.out" >&2 || true
    return 1
  fi
}

# iPhones known to this Mac, best first (connected, then paired), as "id<TAB>name<TAB>model<TAB>state<TAB>transport".
list_devices() {
  dctl list devices --json-output "$TMP/devices.json" || die "devicectl list devices failed"
  /usr/bin/python3 - "$TMP/devices.json" <<'PY'
import json, sys
devs = json.load(open(sys.argv[1]))["result"]["devices"]
rows = []
for d in devs:
    hw, cp, dp = d.get("hardwareProperties", {}), d.get("connectionProperties", {}), d.get("deviceProperties", {})
    if hw.get("platform") != "iOS" or cp.get("pairingState") != "paired":
        continue
    connected = cp.get("tunnelState") == "connected"
    transport = cp.get("transportType") or "-"
    state = "connected" if connected else "available" if transport != "-" else "unavailable"
    rank = {"connected": 0, "available": 1}.get(state, 2)
    rows.append((rank, d["identifier"], dp.get("name", "?"), hw.get("marketingName", hw.get("deviceType", "?")), state,
                 {"wired": "USB", "localNetwork": "Wi-Fi"}.get(transport, transport)))
for r in sorted(rows, key=lambda r: r[0]):
    print("\t".join(r[1:]))
PY
}

pick_device() {
  [[ -n "$DEVICE" ]] && return
  local first
  first="$(list_devices | awk -F'\t' '$4 != "unavailable"' | head -1)"
  [[ -n "$first" ]] || die "no paired iPhone is reachable over USB or Wi-Fi (run: $0 devices)"
  DEVICE="$(cut -f1 <<<"$first")"
  echo "device-logs: $(cut -f3 <<<"$first") $(cut -f2 <<<"$first") via $(cut -f5 <<<"$first") ($DEVICE)" >&2
}

# Merges every process's .log in $1 by time (header first) into $2. Lines without a time stamp keep
# the time of the line before them.
merge() {
  local src="$1" dst="$2"
  {
    [[ -f "$src/header.txt" ]] && { cat "$src/header.txt"; echo; }
    find "$src" -maxdepth 1 -name '*.log' -print0 | sort -z | xargs -0 awk '
      FNR == 1 { ts = "0000" }
      /^[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}:[0-9]{2}/ { ts = substr($0, 1, 23) }
      { print ts "\t" $0 }' | sort -s -t $'\t' -k1,1 | cut -f2-
  } >"$dst"
}

pull() {
  pick_device
  mkdir -p "$OUT"
  rm -rf "$TMP/pull"; mkdir -p "$TMP/pull"
  if ! dctl device copy from --device "$DEVICE" --domain-type appDataContainer --domain-identifier "$BUNDLE_ID" \
        --source "$MIRROR_DIR" --destination "$TMP/pull/DeviceLogs"; then
    echo "device-logs: could not read $MIRROR_DIR. Is FaveShare a development build from Xcode, with DeviceLogMirror," >&2
    echo "  opened at least once since install? Older builds: '$0 exports' after Settings > Share activity log." >&2
    return 1
  fi
  local got="$TMP/pull/DeviceLogs"
  [[ -d "$got/DeviceLogs" ]] && got="$got/DeviceLogs"   # devicectl may nest the folder
  rm -rf "$OUT/raw"; mkdir -p "$OUT/raw"
  cp -p "$got"/*.log "$got"/header.txt "$OUT/raw/" 2>/dev/null || true
  merge "$OUT/raw" "$OUT/merged.log"
}

case "$CMD" in
  devices)
    printf 'ID\tNAME\tMODEL\tSTATE\tVIA\n'; list_devices ;;
  pull)
    pull
    echo "$OUT/merged.log ($(grep -c '' "$OUT/merged.log") lines; per-process files in $OUT/raw)" ;;
  tail)
    pull
    tail -n "$LINES" "$OUT/merged.log" ;;
  watch)
    pull
    tail -n 20 "$OUT/merged.log"
    while sleep "$INTERVAL"; do
      cp "$OUT/merged.log" "$TMP/before.log"
      pull || continue
      # Lines not seen before (a Share Extension line can land between older app lines).
      awk 'NR == FNR { seen[$0]++; next } !(seen[$0]-- > 0)' "$TMP/before.log" "$OUT/merged.log"
    done ;;
  exports)
    pick_device
    dctl device info files --device "$DEVICE" --domain-type appDataContainer --domain-identifier "$BUNDLE_ID" \
      --subdirectory tmp --json-output "$TMP/files.json" || die "could not list the app's tmp folder"
    newest="$(/usr/bin/python3 - "$TMP/files.json" <<'PY'
import json, sys
files = json.load(open(sys.argv[1]))["result"]["files"]
logs = [f for f in files if not f["resources"]["isDirectory"] and f["name"].split("/")[-1].startswith("FaveShare-log-")]
logs.sort(key=lambda f: f["metadata"]["lastModDate"])
print(logs[-1]["relativePath"] if logs else "")
PY
)"
    [[ -n "$newest" ]] || die "no shared log yet: tap Settings > Share activity log on the iPhone first"
    mkdir -p "$OUT/exports"
    dest="$OUT/exports/$(basename "$newest")"
    dctl device copy from --device "$DEVICE" --domain-type appDataContainer --domain-identifier "$BUNDLE_ID" \
      --source "tmp/$newest" --destination "$dest" || die "copy failed"
    echo "$dest" ;;
  *) die "unknown command $CMD (see --help)" ;;
esac
