#!/bin/bash
# Comprueba que un Efiles viejo en segundo plano no sobrevive a una actualización:
#  A) un servicio de otra versión, inactivo, cede el sitio al lanzar `efiles`;
#  B) una descarga enviada desde el navegador la atiende el Efiles nuevo;
#  C) un proceso cuyo binario fue reemplazado se cierra solo.
# Uso: xvfb-run -a dbus-run-session bash tests/update_e2e.sh   (EFILES_BIN=ruta)
HERE=$(cd "$(dirname "$0")" && pwd)
BIN=${EFILES_BIN:-/usr/bin/efiles}
T=$(mktemp -d)
export HOME=$T/home XDG_CONFIG_HOME=$T/home/.config XDG_DATA_HOME=$T/home/.local/share XDG_CACHE_HOME=$T/home/.cache
export GSK_RENDERER=cairo GDK_BACKEND=x11 NO_PROXY=127.0.0.1 EFILES_DOWNLOADS_FILE=$T/dl.json
mkdir -p "$HOME/Downloads"
ok=0; fail=0
check() { if eval "$2"; then echo "OK ($1)"; ok=$((ok+1)); else echo "FALLO ($1)"; fail=$((fail+1)); fi; }
EFILES_VERSION_OVERRIDE=0.0.1 "$BIN" --dbus-service >/dev/null 2>&1 &
sleep 3
"$BIN" >/dev/null 2>&1 &
sleep 5
check "el servicio viejo cedió y queda una sola instancia" '[ "$(pgrep -xc efiles)" = 1 ]'
check "la ventana nueva se abrió" 'xdotool search --onlyvisible --name Efiles | grep -q .'
pkill -x efiles; sleep 1
SIZE=2000000 PORT=8771 python3 "$HERE/range_server.py" & SRV=$!
sleep 1
EFILES_VERSION_OVERRIDE=0.0.1 "$BIN" --dbus-service >/dev/null 2>&1 &
sleep 3
"$BIN" --download http://127.0.0.1:8771/x >/dev/null 2>&1
for i in $(seq 1 20); do [ -f "$HOME/Downloads/ubuntu-demo.iso" ] && break; sleep 1; done
check "descarga atendida por la versión nueva" '[ -f "$HOME/Downloads/ubuntu-demo.iso" ]'
pkill -x efiles; kill $SRV 2>/dev/null; sleep 1
cp "$BIN" "$T/efiles-copy"
EFILES_STALE_CHECK_SECS=2 "$T/efiles-copy" --dbus-service >/dev/null 2>&1 &
sleep 3
mv "$T/efiles-copy" "$T/old" && cp "$BIN" "$T/efiles-copy" && rm "$T/old"
sleep 5
check "el proceso con binario reemplazado se cierra" '[ "$(pgrep -xc efiles-copy)" = 0 ]'
pkill -x efiles; pkill -x efiles-copy; rm -rf "$T"
echo "resultado: $ok correctas, $fail con fallo"
[ $fail = 0 ]
