#!/bin/bash
# Compila el motor de archivos 7-Zip (7zz) que Efiles incluye en su paquete.
# Fuente: vendor/7zz/7zip-26.06-src.tar.xz (copia exacta de https://github.com/ip7z/7zip, versión 26.06,
# commit d3296e3). Requiere g++ y make. Uso: build.sh [salida]  (por defecto vendor/7zz/7zz; estático).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
tar -xJf "$here/7zip-26.06-src.tar.xz" -C "$tmp"
cd "$tmp/7zip-26.06/CPP/7zip/Bundles/Alone2"
make -f makefile.gcc -j"$(nproc)" USE_ASM= LDFLAGS_STATIC_3="-static"
out=${1:-$here/7zz}
install -m755 _o/7zz "$out"
echo "Listo: $out"
