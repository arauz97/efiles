#!/usr/bin/env python3
# Script de ejemplo: convierte las imágenes seleccionadas a PNG con ImageMagick.
import subprocess, sys, os
for p in sys.argv[1:]:
    base, _ = os.path.splitext(p)
    subprocess.run(["convert", p, base + ".png"], check=False)
