# Efiles

**Efiles** es un explorador de archivos para Linux escrito en **Rust** (GTK4 + libadwaita) con un diseño inspirado en el **Finder de macOS**:
barra lateral translúcida con iconos azules, botones de ventana tipo semáforo a la izquierda, carpetas azules,
vista de iconos y de lista con filas alternas, barra de ruta y estado inferior, y tema claro/oscuro.

## Instalación

Requisitos: GTK 4.8+ y libadwaita 1.2+ (Debian 12 y 13, Ubuntu 23.04+, Fedora, Arch…).

Instalación rápida en una sola línea:

```bash
curl -fsSL https://raw.githubusercontent.com/arauz97/efiles/main/install.sh | bash
```

Solo para tu usuario (`~/.local`) o para desinstalar:

```bash
curl -fsSL https://raw.githubusercontent.com/arauz97/efiles/main/install.sh | bash -s -- --user
curl -fsSL https://raw.githubusercontent.com/arauz97/efiles/main/install.sh | bash -s -- --uninstall
```

Desde el código fuente local:

```bash
./install.sh            # instala dependencias, compila e instala en /usr/local (usa sudo)
./install.sh --user     # instala solo para tu usuario en ~/.local
./install.sh --uninstall
```

Con `make`:

```bash
make                      # compila (release)
sudo make install         # /usr/local
make install PREFIX=$HOME/.local
make deb                  # genera dist/efiles_<versión>_<arch>.deb
make set-default          # gestor de archivos predeterminado (inode/directory)
```

Dependencias de compilación en Debian/Ubuntu: `build-essential pkg-config libgtk-4-dev libadwaita-1-dev`.
Recomendadas en tiempo de ejecución: `gvfs gvfs-backends` (red, papelera, dispositivos), `ffmpegthumbnailer` (miniaturas de vídeo),
`poppler-utils` (miniaturas de PDF), `localsearch` o `tracker3` (búsqueda indexada).
La compresión y la extracción **no necesitan ningún programa externo**: el paquete incluye el motor 7-Zip (`/usr/lib/efiles/7zz`). Fuera de x86_64, `make` lo compila desde el código fuente incluido (`vendor/7zz`, requiere `g++`).

## Funciones (según la lista proporcionada)

| Categoría | Implementación |
|---|---|
| 1. Navegación | Atrás/adelante/subir, historial (clic derecho en Atrás), campo de ruta (`Ctrl+L`, admite `~` y URIs), barra de ruta clicable, pestañas y ventanas, Recientes, Documentos/Descargas/Imágenes/Música/Vídeos/Escritorio, Papelera, marcadores (formato estándar de GTK), arrastrar y soltar |
| 2. Visualización | Iconos y lista, 5 tamaños de icono, miniaturas (imágenes; vídeo y PDF si hay herramientas), extensiones, ocultos, orden por nombre/tamaño/tipo/modificación/acceso/creación, columnas configurables, carpetas primero |
| 3. Creación | Carpetas, documentos vacíos y desde `~/Plantillas`, en ubicaciones remotas compatibles |
| 4. Archivos | Copiar/cortar/pegar (portapapeles compartido con otras apps), mover, duplicar, renombrar, mover/copiar a…, papelera, borrado permanente, deshacer/rehacer, progreso con cancelación, resolución de conflictos |
| 5. Renombrado | Renombrado en lote: plantilla (`{nombre}`, `{n}`, `{fecha}`), buscar/reemplazar, numeración, mayúsculas, normalizar, vista previa y detección de duplicados |
| 6. Búsqueda | Por nombre (parcial), recursiva o solo la carpeta, filtro por tipo, índice del sistema (LocalSearch/Tracker), resultados con «Mostrar en la carpeta contenedora» |
| 7. Compresión | **Comprimir** a ZIP, 7z, TAR, TAR+GZIP/XZ/BZIP2, WIM y (un solo archivo) GZIP, XZ, BZIP2, con nivel de compresión, progreso y cancelación. **Extraer** (aquí o en…) y ver el contenido de esos formatos y además RAR, ISO, CAB, DMG, VHD/VHDX, RPM, DEB, SquashFS, CPIO y más. Nunca sobrescribe; protección contra rutas maliciosas |
| 8. Propiedades | Tipo, MIME, tamaño (carpetas calculado en segundo plano), ubicación, fechas, propietario/grupo, metadatos de imagen (dimensiones y EXIF) |
| 9. Permisos | Ver y cambiar permisos por propietario/grupo/otros, ejecutable, aplicar recursivamente |
| 10. Papelera | Enviar, consultar, restaurar a su ubicación original, vaciar, eliminar permanentemente |
| 11. Dispositivos | Volúmenes y montajes de GVfs, montar, desmontar, expulsar |
| 12. Red | Conectar con servidor (sftp, smb, ftp, davs…), explorar red, guardar como marcador |
| 13. Apertura | Aplicación predeterminada, «Abrir con», cambiar aplicación predeterminada, ejecutar programas (preguntar/ejecutar/mostrar), abrir terminal aquí |
| 14. Preferencias | Uno o dos clics, vista, miniaturas, ocultos, comportamiento de ejecutables, búsqueda, tema |
| 16. Scripts | `~/.local/share/efiles/scripts` con las variables `EFILES_SELECTED_FILE_PATHS`, `EFILES_SELECTED_URIS` y `EFILES_CURRENT_URI` (también se lee `~/.local/share/nautilus/scripts` y se definen las variables `NAUTILUS_SCRIPT_*`, sin necesitar Nautilus) |
| 17. Extensiones | Ficheros `.ini` en `~/.config/efiles/extensions/`: acciones de menú contextual, información en Propiedades y columnas de la vista de lista (ver `examples/`) |
| 18. Atajos | Todos los de la lista (`Ctrl+?` los muestra) |

## Limitaciones conocidas

- Las miniaturas de vídeo, PDF y documentos usan los miniaturadores instalados (`/usr/share/thumbnailers/*.thumbnailer`, el estándar de freedesktop) y la caché de miniaturas de GNOME; como respaldo usan `ffmpegthumbnailer`/`pdftoppm`. Sin ninguno de ellos se muestra el icono genérico.
- Particionar, formatear, antivirus, sincronización en la nube y recuperación de archivos borrados quedan fuera (categoría 19: herramientas externas).
- Archivos comprimidos con contraseña: aún no se pueden abrir (se avisa con un mensaje claro). RAR solo se extrae (no se crea).
- DMG: se leen los de Apple con particiones HFS+/APFS/FAT/ext según lo que admita 7-Zip; las pruebas automáticas usan un DMG sintético (sin HFS+).
- Las miniaturas de vídeo y PDF siguen necesitando `ffmpegthumbnailer`/`pdftoppm` (o un miniaturador del sistema); son opcionales.

## Novedades de la versión 0.8.4

- Las ventanas del gestor de descargas ya no se congelan con descargas grandes en marcha: el guardado del estado y el borrado de parciales se hacen fuera del hilo de la interfaz.

## Novedades de la versión 0.8.3

- Tras actualizar, Efiles ya no sigue ejecutando el código viejo desde un proceso en segundo plano: se reinicia solo cuando está inactivo y avisa si tiene ventanas abiertas. Si vienes de una versión anterior, ciérralo una vez con `pkill -x efiles`.

## Novedades de la versión 0.8.2

- «Nueva descarga» se cierra al instante al pulsar «Descargar».

## Novedades de la versión 0.8.1

- Corrección de la ventana «Nueva descarga» (se abría duplicada y parecía congelada), del selector de carpeta y de los avisos de error, que ahora aparecen dentro del propio diálogo. Validación de enlaces antes de añadir.

## Novedades de la versión 0.8.0

- **Gestor de descargas** integrado (pestaña «Descargas», `Ctrl+J`; botón con contador en la barra): progreso, velocidad, tiempo restante, pausa, reanudar, cancelar, reintentar, cola y límite de velocidad.
- Motor propio: varias conexiones por descarga (rangos HTTP), reanudación incluso tras cerrar Efiles, reintentos, nombre de archivo según el servidor, nunca sobrescribe, suma de verificación opcional (MD5/SHA-1/SHA-256/SHA-512), HTTPS con los certificados del sistema, proxy por variables de entorno.
- Opciones avanzadas por descarga: carpeta, nombre, conexiones, límite, Referer, cookies, User-Agent. Ajustes: carpeta por defecto, descargas simultáneas, avisos y «preguntar dónde guardar».
- **Navegadores**: extensión para Firefox y Chrome/Chromium/Brave/Edge/Vivaldi/Opera que envía sus descargas a Efiles (más «Descargar con Efiles» en el menú de los enlaces). Se activa desde *Acción ▸ Integración con navegadores…* (instala la conexión sin root; la extensión se carga una vez en modo desarrollador, está en `/usr/share/efiles/extension`).
- Línea de órdenes: `efiles --download URL [--dir CARPETA] [--name NOMBRE] [--paused]`.
- Mientras haya descargas en marcha Efiles no se cierra al cerrar la última ventana.

Límites: las extensiones sin firmar no se pueden instalar de forma permanente en Firefox estable; los navegadores Snap/Flatpak no alcanzan la conexión; no hay FTP/BitTorrent ni captura de transmisiones en vivo (HLS/DASH); las descargas por formulario POST o enlaces `blob:` las sigue haciendo el navegador.

## Novedades de la versión 0.7.1

- **Los comprimidos se abren como una carpeta más**: al abrir un `.zip`, `.rar`, `.iso`, `.7z`, etc. se entra en un navegador completo (iconos, lista, columnas, galería, búsqueda, vista rápida, panel de información, copiar fuera…). Sustituye al visor reducido.
- Dentro del comprimido es de **solo lectura**: aviso superior con «Extraer todo…», acciones de edición desactivadas, y «Subir» sale a la carpeta del archivo.
- El contenido se extrae una vez a `~/.cache/efiles/archives` (se borra al cerrar y a las 24 h). Un ISO grande ocupa ese espacio mientras esté abierto.
- **Acerca de Efiles** muestra las novedades de cada versión (`CHANGELOG.md`, también instalado en `/usr/share/doc/efiles/`).

## Novedades de la versión 0.7.0

- **Autosuficiente:** Efiles ya no depende de Nautilus ni de programas externos para comprimir o extraer. Se eliminó el soporte de extensiones binarias de Nautilus (`libnautilus-extension`, `python3-nautilus`) y la preferencia correspondiente; las extensiones propias (`~/.config/efiles/extensions`) y los scripts de `~/.local/share/efiles/scripts` siguen funcionando. Ya no se exigen `tar`, `xz-utils` ni `p7zip`.
- **Motor 7-Zip incluido** (7-Zip 26.06, compilado desde el código oficial; ver `vendor/7zz/README.txt`): **crea** 7z, ZIP, TAR, TAR.GZ, TAR.XZ, TAR.BZ2, WIM y GZIP/XZ/BZIP2 de un archivo; **extrae y lista** además RAR, ISO, CAB, DMG, VHD/VHDX, RPM, DEB, SquashFS, CPIO, etc.
- Diálogo «Comprimir» con todos los formatos y nivel (rápida/normal/máxima); barra de progreso con porcentaje y botón Cancelar (aparece si tarda); los `.tar.gz`/`.tgz`/`.tar.xz`… se extraen en una sola operación y un RPM/`.gz` con un TAR dentro se abre hasta el contenido.
- La extracción se hace en una carpeta temporal y se coloca después: nunca sobrescribe archivos (los repetidos se renombran) y no deja restos si falla o se cancela.
- Más tipos reconocidos como archivos comprimidos al abrirlos: `.iso .cab .dmg .vhd .vhdx .wim .rpm .deb .cpio .gz .xz .bz2 .zst .lzma .squashfs .cbz .cbr .cb7`.
- 7 pruebas automáticas nuevas con archivos de muestra reales (`tests/fixtures`).

## Novedades de la versión 0.6.1

- **Selección con el puntero:** arrastrar desde un espacio vacío dibuja un rectángulo de selección (iconos y lista, también en el selector de archivos cuando admite varios). Un clic en un espacio vacío quita la selección (Ctrl o Mayús lo evitan). El clic derecho selecciona el elemento que hay bajo el puntero.
- **Selector de archivos:** ahora se puede **copiar, cortar y pegar** (Ctrl+C/X/V, menú con clic derecho; compatible con el portapapeles de las demás aplicaciones, con progreso, cancelación y aviso de conflictos) y **crear carpetas** (botón de la cabecera, menú, Ctrl+Mayús+N). En los campos de texto, Ctrl+C/X/V siguen copiando texto.
- **Estabilidad:** el programa ya no puede cerrarse al comprimir, renombrar en lote o copiar rutas sin nombre (como `/`) y tolera un reloj del sistema no disponible.
- Aviso: copiar/pegar con el teclado en el selector funciona cuando la lista tiene el foco (al hacer clic en ella lo toma).

## Novedades de la versión 0.6.0

- **Selector de archivos (portal):** opciones adicionales de la aplicación (`choices`: casillas y listas), vista previa de imágenes, búsqueda (Ctrl+F), sección «Recientes», carpeta recordada por aplicación y ventana vinculada a la de la aplicación que lo pide (X11 y Wayland; *sin probar en un gestor de ventanas real*). Se incluye `tests/portal_e2e.sh`, prueba automática de extremo a extremo con `xdg-desktop-portal`.
- **Dispositivos:** el espacio libre aparece al pasar el ratón sobre unidades y «Equipo».
- **Papelera:** columna «Fecha de eliminación» y «Vaciar papelera» desactivado cuando está vacía.
- **Vistas de Finder:** «en columnas» (Ctrl+3) y «galería» (Ctrl+4).
- **Vista rápida** (barra espaciadora), **panel de información** (Ctrl+Alt+I) y **etiquetas de color** (guardadas en el atributo extendido `user.xdg.tags`; requieren un sistema de archivos con xattr de usuario).
- **Idioma:** Preferencias → Idioma (español, English o automático). La traducción al inglés es de *mejor esfuerzo*: lo que no está en el diccionario (`src/en.tsv`) se muestra en español. Se aplica al reiniciar.
- Ya existían y no cambian: barra de progreso con cancelar, diálogo de conflictos con «Aplicar a todos», deshacer/rehacer de varias operaciones, expulsar/desmontar con aviso.
- Código: sin avisos de `clippy`, 16 pruebas unitarias.
- No se generan paquetes Flatpak ni AppImage; solo `.deb`.

## Novedades de la versión 0.5.1

- **Selector de archivos:** si ya había una ventana de Efiles abierta, la petición de una aplicación abría el explorador normal en lugar del selector. Ahora el selector corre siempre en su propio proceso.
- **Dispositivos USB:** la barra lateral (y la del selector) no mostraba los dispositivos recién conectados hasta reiniciar Efiles. Corregido: ahora se actualiza al conectar y al quitar unidades.

## Novedades de la versión 0.5.0

- **Efiles como selector de archivos del sistema.** Cuando un navegador u otra aplicación pide abrir un archivo, guardar o elegir una carpeta (por ejemplo, al descargar), aparece Efiles. Funciona como backend de `xdg-desktop-portal` (`org.freedesktop.impl.portal.FileChooser`): abrir uno o varios archivos, elegir carpeta, guardar con nombre (con aviso al reemplazar), filtros de la aplicación, archivos ocultos (Ctrl+H), ruta editable (Ctrl+L) y barra lateral.
- **Activarlo:** *Preferencias → Selector de archivos del sistema*, o `efiles --portal-enable` (`--portal-disable` para revertir; `make set-portal`). Hay un botón «Probar el selector». Después, cierra y abre las aplicaciones (o la sesión).
- Requiere que `efiles.portal` esté en `/usr/share/xdg-desktop-portal/portals` (lo instala el `.deb`; con `make install` usa `PREFIX=/usr`).
- Limitaciones: no se muestran las «opciones» extra (`choices`) que algunas apps añaden, y la ventana no se adjunta a la de la aplicación que la pide.
- Probado con xdg-desktop-portal 1.18 real y un cliente de prueba (`cargo run --example portal_client`).

## Novedades de la versión 0.4.0

- **Nuevo nombre: Efiles.** El paquete, el binario (`efiles`), el identificador (`org.efiles.Efiles`) y las carpetas de configuración cambian de nombre. Al primer arranque se migran solos `~/.config/explorador` y `~/.local/share/explorador`, y el `.deb` reemplaza al paquete `explorador` anterior.
- **Explorador predeterminado.** En *Preferencias → Explorador de archivos predeterminado* hay un botón **Establecer / Restablecer**. Además, la primera vez se ofrece con un aviso. Al activarlo, Efiles queda como manejador de `inode/directory` y atiende `org.freedesktop.FileManager1` (por ejemplo, «Mostrar en la carpeta» desde navegadores y otras apps). También: `make set-default`.
- **Auditoría de coherencia**: deshacer tras mover a la papelera no funcionaba (ahora restaura; también hay respaldo según la especificación Trash de freedesktop); el estado de «Deshacer» quedaba desactualizado; Ctrl+F ahora enfoca la búsqueda en vez de alternarla; atajos del cuadro de ayuda corregidos; editor de permisos simplificado; mensajes unificados; código muerto eliminado.

## Novedades de la versión 0.3.0

- **Compatibilidad con Debian 12**: ahora basta GTK 4.8 y libadwaita 1.2 (antes 4.12 y 1.4).
- **Encabezados de sección** reales al agrupar por tipo o fecha, en lista y en iconos.
- **Botones de ventana** (cerrar, minimizar, maximizar) dibujados por la aplicación con tamaño fijo: siempre redondos, con independencia del tema.
- **Diseño más cercano a Finder**: título a la izquierda junto a los botones de navegación, selector de vista segmentado, botones de ordenar y acción con flecha, campo de búsqueda siempre visible en la barra, barra lateral con el semáforo arriba.
- **Miniaturas** de vídeo, PDF y documentos mediante miniaturadores del sistema y caché de GNOME.
- **Extensiones binarias de Nautilus** (elementos de menú contextual), probadas con `python3-nautilus`.

## Novedades de la versión 0.2.0

**Correcciones visuales**
- Cabeceras de la vista de lista alineadas con sus columnas.
- Título de la barra superior centrado y botones de ventana estilo macOS sin solapes.
- Icono de carpeta más grande y sin hueco sobre la etiqueta; etiquetas de la cuadrícula con mejor ajuste.
- Estados vacíos más discretos; enlaces simbólicos rotos atenuados.
- Ventana estrecha: la barra lateral se pliega sola (se abre con el botón de barra lateral).
- Se recuerda el tamaño de la ventana y si estaba maximizada.

**Robustez y estabilidad**
- Ordenación con orden total (sin pánicos) y claves precalculadas: mucho más rápida con miles de archivos.
- Recarga incremental: al cambiar el contenido se conserva el scroll y la selección.
- Si se borra la carpeta abierta, se vuelve automáticamente a la carpeta superior existente.
- Copiar/mover continúa tras errores individuales, informa de ellos, borra copias parciales y omite archivos especiales (FIFO, sockets, dispositivos).
- Validación de nombres (vacíos, «/», demasiado largos) y avisos con el texto escapado.
- Escritura atómica de marcadores; registro de fallos en `~/.cache/efiles/crash.log`.
- F2 con varios elementos seleccionados abre el renombrado por lotes.
- 14 pruebas automáticas (copia, conflictos, archivos, zip-slip, nombres, errores, archivos especiales).
