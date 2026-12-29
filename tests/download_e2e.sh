#!/bin/bash
# Prueba de punta a punta del gestor de descargas con un navegador simulado:
#   servidor local con rangos → host de mensajería nativa → Efiles (GUI) → archivo descargado.
# Uso: xvfb-run -a dbus-run-session bash tests/download_e2e.sh   (EFILES_BIN=ruta del binario)
set -u
HERE=$(cd "$(dirname "$0")" && pwd)
BIN=${EFILES_BIN:-/usr/bin/efiles}
T=$(mktemp -d)
export HOME=$T/home XDG_CONFIG_HOME=$T/home/.config XDG_DATA_HOME=$T/home/.local/share XDG_CACHE_HOME=$T/home/.cache
export GSK_RENDERER=cairo GDK_BACKEND=x11 NO_PROXY=127.0.0.1 EFILES_DOWNLOADS_FILE=$T/dl.json
mkdir -p "$HOME/Downloads"
ok=0; fail=0
check() { if eval "$2"; then echo "OK ($1)"; ok=$((ok+1)); else echo "FALLO ($1)"; fail=$((fail+1)); fi; }
SIZE=6291456 PORT=8799 python3 "$HERE/range_server.py" & SRV=$!
sleep 1
"$BIN" > "$T/efiles.log" 2>&1 & APP=$!
sleep 4
R=$(python3 "$HERE/native_host.py" "$BIN" '{"ping":1}' '{"url":"file:///etc/passwd"}' \
    '{"url":"http://127.0.0.1:8799/x","referrer":"http://127.0.0.1:8799/","cookie":"a=b","userAgent":"Test/1.0"}')
echo "respuesta del host: $R"
check "host responde al ping" 'echo "$R" | grep -q "\"version\""'
check "host rechaza esquemas no http" 'echo "$R" | grep -q "Solo se admiten"'
for i in $(seq 1 30); do [ -f "$HOME/Downloads/ubuntu-demo.iso" ] && break; sleep 1; done
check "archivo descargado con el nombre del servidor" '[ -f "$HOME/Downloads/ubuntu-demo.iso" ]'
check "tamaño correcto" '[ "$(stat -c %s "$HOME/Downloads/ubuntu-demo.iso" 2>/dev/null)" = 6291456 ]'
check "sin restos .efdl" '! ls "$HOME"/Downloads/*.efdl >/dev/null 2>&1'
check "una sola instancia de Efiles (la petición se reenvió)" '[ "$(pgrep -fc "^$BIN\$")" -le 1 ]'
check "Efiles sigue vivo" 'kill -0 $APP 2>/dev/null'
check "estado guardado" 'grep -q "\"Done\"" "$T/dl.json"'
kill $APP $SRV 2>/dev/null; wait 2>/dev/null
rm -rf "$T"
echo "resultado: $ok correctas, $fail con fallo"
[ $fail = 0 ]
