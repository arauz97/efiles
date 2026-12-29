#!/bin/bash
# Prueba de extremo a extremo del selector de archivos (xdg-desktop-portal → Efiles).
# Requisitos: xdg-desktop-portal, dbus-run-session, xvfb-run, xdotool y `cargo build --examples`.
# Uso: tests/portal_e2e.sh      (desde la raíz del proyecto, tras `cargo build`)
set -u
ROOT=$(cd "$(dirname "$0")/.." && pwd)
if [ -z "${EFILES_E2E_INNER:-}" ]; then
  T=$(mktemp -d)
  export HOME=$T XDG_DATA_HOME=$T/data XDG_CONFIG_HOME=$T/config XDG_CACHE_HOME=$T/cache XDG_RUNTIME_DIR=$T/run
  mkdir -p "$XDG_RUNTIME_DIR" && chmod 700 "$XDG_RUNTIME_DIR"
  export EFILES_E2E_INNER=1 EFILES_BIN=${EFILES_BIN:-$ROOT/target/debug/efiles}
  exec dbus-run-session -- xvfb-run -a -s "-screen 0 1280x800x24" bash "$0"
fi
export GSK_RENDERER=cairo GDK_BACKEND=x11 XDG_CURRENT_DESKTOP=efiles
dbus-update-activation-environment XAUTHORITY DISPLAY GDK_BACKEND GSK_RENDERER HOME XDG_DATA_HOME XDG_CONFIG_HOME XDG_CURRENT_DESKTOP
C=$ROOT/target/debug/examples/portal_client
mkdir -p "$XDG_DATA_HOME/dbus-1/services" "$HOME/Docs" && touch "$HOME/Docs/a.txt"
"$EFILES_BIN" --portal-enable | head -1
sed -i "s#^Exec=.*#Exec=$EFILES_BIN --portal-backend#" "$XDG_DATA_HOME/dbus-1/services/org.freedesktop.impl.portal.desktop.efiles.service"
fail=0
for mode in open folder save; do
  "$C" $mode "$HOME/Docs" > "$HOME/c_$mode.log" 2>&1 &
  CP=$!
  for i in $(seq 1 60); do W=$(xdotool search --name "Prueba" 2>/dev/null | head -1); [ -n "$W" ] && break; sleep 0.5; done
  if [ -z "${W:-}" ]; then echo "FALLO ($mode): el selector de Efiles no apareció"; fail=1; kill $CP 2>/dev/null; continue; fi
  echo "OK ($mode): ventana del selector abierta"
  # Cerrar el selector (cancelar) enviando Escape a la ventana.
  xdotool windowfocus "$W" 2>/dev/null; sleep 1; xdotool key Escape; sleep 1
  timeout 10 tail --pid=$CP -f /dev/null
  grep -q RESPUESTA "$HOME/c_$mode.log" && echo "OK ($mode): el portal devolvió respuesta" || { echo "FALLO ($mode): sin respuesta"; cat "$HOME/c_$mode.log"; fail=1; }
  W=
done
pkill -f portal-backend; pkill xdg-desktop
exit $fail
