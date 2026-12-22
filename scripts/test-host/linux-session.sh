#!/usr/bin/env bash
# Runs a command inside a private PipeWire session that has no hardware, so
# audio tests control every sink and touch no existing session.
#
# usage: linux-session.sh COMMAND [ARG...]
#
# The command sees two null sinks, hear_test (the default) and hear_other,
# and the session's logs in $HEAR_SESSION_DIR. Everything is stopped and
# removed when it exits. Needs pipewire, wireplumber, pipewire-pulse, pactl
# and dbus-run-session.
set -euo pipefail

if [[ -z "${HEAR_SESSION_DIR:-}" ]]; then
  HEAR_SESSION_DIR="$(mktemp -d /tmp/hear-session.XXXXXX)"
  export HEAR_SESSION_DIR
  trap 'rm -rf "$HEAR_SESSION_DIR"' EXIT
  mkdir -m 700 "$HEAR_SESSION_DIR/run"
  export XDG_RUNTIME_DIR="$HEAR_SESSION_DIR/run"
  export XDG_CONFIG_HOME="$HEAR_SESSION_DIR/config" XDG_STATE_HOME="$HEAR_SESSION_DIR/state"
  export GIO_USE_VFS=local # keeps wireplumber from starting gvfs
  export PULSE_SERVER="unix:$XDG_RUNTIME_DIR/pulse/native" # over the host's client.conf
  unset PIPEWIRE_RUNTIME_DIR PIPEWIRE_REMOTE PULSE_RUNTIME_PATH
  status=0
  dbus-run-session -- "$0" "$@" || status=$?
  exit "$status"
fi

pids=()
stop() {
  kill "${pids[@]}" 2>/dev/null || true
  wait 2>/dev/null || true
}
trap stop EXIT
start() {
  "$1" >"$HEAR_SESSION_DIR/$1.log" 2>&1 &
  pids+=($!)
  echo $! >"$HEAR_SESSION_DIR/$1.pid"
}

start pipewire
for _ in {1..100}; do [[ -S "$XDG_RUNTIME_DIR/pipewire-0" ]] && break; sleep 0.05; done
start wireplumber
start pipewire-pulse
ready=0
for _ in {1..200}; do
  if pactl info >/dev/null 2>&1; then ready=1; break; fi
  sleep 0.05
done
if [[ "$ready" != 1 ]]; then
  echo "linux-session: PipeWire did not start" >&2
  tail -n 20 "$HEAR_SESSION_DIR"/*.log >&2
  exit 1
fi
for sink in hear_test hear_other; do
  pactl load-module module-null-sink "sink_name=$sink" "sink_properties=device.description=$sink" >/dev/null
done
# Fails until the session manager is ready.
for _ in {1..100}; do
  pactl set-default-sink hear_test 2>/dev/null || true
  [[ "$(pactl get-default-sink)" == hear_test ]] && break
  sleep 0.05
done

"$@"
