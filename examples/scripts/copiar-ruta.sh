#!/bin/bash
# Script de ejemplo: copia al portapapeles las rutas seleccionadas.
# Cópialo a ~/.local/share/efiles/scripts/ y hazlo ejecutable.
printf '%s' "$EFILES_SELECTED_FILE_PATHS" | wl-copy 2>/dev/null || printf '%s' "$EFILES_SELECTED_FILE_PATHS" | xclip -selection clipboard
