#!/usr/bin/env bash
# Instalador de Efiles: instala dependencias, compila e instala.
#   ./install.sh            instalación para todo el sistema (/usr/local, usa sudo)
#   ./install.sh --user     instalación solo para tu usuario (~/.local)
#   ./install.sh --uninstall [--user]
set -euo pipefail
cd "$(dirname "$0")"

USER_MODE=0; UNINSTALL=0
for a in "$@"; do
  case "$a" in
    --user) USER_MODE=1 ;;
    --uninstall) UNINSTALL=1 ;;
    -h|--help) sed -n '2,6p' "$0"; exit 0 ;;
  esac
done

SUDO=""
if [ "$USER_MODE" = 1 ]; then PREFIX="$HOME/.local"; else PREFIX="/usr/local"; [ "$(id -u)" = 0 ] || SUDO="sudo"; fi

if [ "$UNINSTALL" = 1 ]; then
  $SUDO make uninstall PREFIX="$PREFIX"; echo "Efiles desinstalado."; exit 0
fi

install_deps() {
  if command -v apt-get >/dev/null; then
    sudo apt-get update
    sudo apt-get install -y build-essential pkg-config libgtk-4-dev libadwaita-1-dev \
      gvfs gvfs-backends librsvg2-common adwaita-icon-theme shared-mime-info curl g++ make
    sudo apt-get install -y ffmpegthumbnailer poppler-utils || true
  elif command -v dnf >/dev/null; then
    sudo dnf install -y gcc make pkgconf-pkg-config gtk4-devel libadwaita-devel gvfs gvfs-smb gvfs-fuse librsvg2 curl
    sudo dnf install -y ffmpegthumbnailer poppler-utils || true
  elif command -v pacman >/dev/null; then
    sudo pacman -S --needed --noconfirm base-devel gtk4 libadwaita gvfs gvfs-smb librsvg curl
    sudo pacman -S --needed --noconfirm ffmpegthumbnailer poppler || true
  elif command -v zypper >/dev/null; then
    sudo zypper install -y gcc make pkg-config gtk4-devel libadwaita-devel gvfs librsvg curl
  else
    echo "Distribución no reconocida: instala manualmente GTK4 (>=4.8), libadwaita (>=1.2), gvfs y pkg-config." >&2
  fi
}

if ! pkg-config --exists gtk4 libadwaita-1 2>/dev/null; then
  echo "Instalando dependencias del sistema…"; install_deps
fi

if ! command -v cargo >/dev/null; then
  echo "Instalando Rust (rustup)…"
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
  # shellcheck disable=SC1091
  . "$HOME/.cargo/env"
fi

make build
$SUDO make install PREFIX="$PREFIX"
case ":$PATH:" in *":$PREFIX/bin:"*) ;; *) echo "Aviso: añade $PREFIX/bin a tu PATH." ;; esac
echo "Listo. Ejecuta «efiles» o búscalo en el menú de aplicaciones."
echo "Para usarlo como gestor de archivos predeterminado: make set-default"
