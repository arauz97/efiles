#!/usr/bin/env bash
# Instalador de Efiles: instala dependencias, compila e instala.
#   curl -fsSL https://raw.githubusercontent.com/arauz97/efiles/main/install.sh | bash
#   curl -fsSL https://raw.githubusercontent.com/arauz97/efiles/main/install.sh | bash -s -- --user
#   ./install.sh            instalación para todo el sistema (/usr/local, usa sudo)
#   ./install.sh --user     instalación solo para tu usuario (~/.local)
#   ./install.sh --uninstall [--user]
set -euo pipefail

REPO_URL="${EFILES_REPO_URL:-https://github.com/arauz97/efiles}"
BRANCH="${EFILES_BRANCH:-main}"
TMP_SRC=""
cleanup() { [ -n "$TMP_SRC" ] && rm -rf "$TMP_SRC"; }
trap cleanup EXIT

SCRIPT_DIR=""
if [ -n "${BASH_SOURCE[0]:-}" ] && [ -f "${BASH_SOURCE[0]}" ]; then
  SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
fi

if [ -n "$SCRIPT_DIR" ] && [ -f "$SCRIPT_DIR/Cargo.toml" ] && [ -f "$SCRIPT_DIR/Makefile" ]; then
  cd "$SCRIPT_DIR"
elif [ -f "./Cargo.toml" ] && [ -f "./Makefile" ]; then
  :
else
  TMP_SRC="$(mktemp -d)"
  echo "Descargando Efiles ($BRANCH)…"
  if command -v curl >/dev/null && command -v tar >/dev/null; then
    curl -fsSL "$REPO_URL/archive/refs/heads/$BRANCH.tar.gz" | tar -xz -C "$TMP_SRC"
    cd "$TMP_SRC"/efiles-*
  elif command -v git >/dev/null; then
    git clone --depth 1 --branch "$BRANCH" "$REPO_URL.git" "$TMP_SRC/efiles"
    cd "$TMP_SRC/efiles"
  else
    echo "Error: se necesita curl + tar (o git) para descargar Efiles." >&2
    exit 1
  fi
fi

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

rustc_ok() {
  command -v rustc >/dev/null 2>&1 || return 1
  local v major minor
  v="$(rustc --version | awk '{print $2}')"
  major="${v%%.*}"
  minor="${v#*.}"; minor="${minor%%.*}"
  [ "${major:-0}" -gt 1 ] || { [ "${major:-0}" -eq 1 ] && [ "${minor:-0}" -ge 88 ]; }
}

if ! command -v cargo >/dev/null || ! rustc_ok; then
  if command -v rustup >/dev/null; then
    echo "Actualizando Rust (rustup)…"
    rustup toolchain install stable
    rustup default stable
  else
    echo "Instalando Rust ≥ 1.88 (rustup)…"
    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal
    # shellcheck disable=SC1091
    [ -f "$HOME/.cargo/env" ] && . "$HOME/.cargo/env"
  fi
  export PATH="$HOME/.cargo/bin:$PATH"
fi

make build
$SUDO make install-files PREFIX="$PREFIX"
case ":$PATH:" in *":$PREFIX/bin:"*) ;; *) echo "Aviso: añade $PREFIX/bin a tu PATH." ;; esac
echo "Listo. Ejecuta «efiles» o búscalo en el menú de aplicaciones."
echo "Para usarlo como gestor de archivos predeterminado: make set-default"
