## 0.8.4
- Corregido: las ventanas del gestor de descargas («Nueva descarga», «Elegir…», opciones y ajustes) se quedaban congeladas mientras había descargas grandes en marcha. La interfaz esperaba al disco: guardaba el estado de las descargas y borraba archivos parciales ella misma, y con el disco ocupado escribiendo eso podía tardar muchos segundos. Ahora el guardado y el borrado los hace otro hilo y la interfaz nunca espera.
- La lista de descargas solo actualiza un texto cuando cambia (menos repintados).

## 0.8.3
- Corregido el origen real de los fallos que seguían apareciendo tras actualizar: Efiles puede quedarse en segundo plano (servicio D-Bus) y, al instalar una versión nueva, las ventanas seguían siendo del proceso viejo, con sus errores. Ahora un Efiles inactivo se cierra solo cuando se actualiza el paquete o cuando se lanza una versión distinta, y si tiene ventanas abiertas avisa de que hay que reiniciarlo.
- Las descargas enviadas desde el navegador comprueban primero que la instancia abierta sea de la misma versión.

## 0.8.2
- La ventana «Nueva descarga» se oculta y destruye en cuanto se pulsa «Descargar» (antes cerraba después de abrir la pestaña de descargas); la pestaña se muestra ya sin el diálogo.

## 0.8.1
- Corregido: la ventana «Nueva descarga» se abría duplicada (la segunda quedaba debajo, vacía y bloqueando la ventana principal, y parecía congelada).
- Corregido: el selector de carpeta («Elegir…») y los avisos de error se abrían sobre la ventana principal y quedaban ocultos tras el diálogo; ahora el selector depende del diálogo y los errores se muestran dentro de él.
- «Descargar» solo se activa si hay un enlace; los enlaces no válidos (sin http/https, sin servidor, con espacios) se señalan antes de añadir nada, y no se duplican descargas al reintentar.
- Un solo diálogo «Nueva descarga» manual a la vez.
- El estado de las descargas se guarda también al cerrar Efiles.

## 0.8.0
- Gestor de descargas integrado: pestaña «Descargas» (Ctrl+J) con progreso, velocidad, tiempo restante, pausa, reanudar, cancelar y reintentar.
- Varias conexiones por descarga, reanudación incluso después de cerrar Efiles, cola con descargas simultáneas limitadas y límite de velocidad.
- Elegir carpeta y nombre, y opciones avanzadas: conexiones, límite, Referer, cookies, User-Agent y suma de verificación (MD5, SHA-1, SHA-256, SHA-512).
- Extensión para Firefox y navegadores basados en Chromium (Chrome, Chromium, Brave, Edge, Vivaldi, Opera): sus descargas pasan a Efiles; menú «Descargar con Efiles» en los enlaces.
- «Integración con navegadores…» instala la conexión sin permisos de administrador; también por línea de órdenes: efiles --download URL.
- Avisos de escritorio al terminar; Efiles sigue activo mientras haya descargas en curso.

## 0.7.1
- Al abrir un archivo comprimido se entra en un navegador completo: todas las vistas (lista, iconos, columnas, galería), búsqueda, vista rápida, panel de información y abrir/copiar archivos de dentro.
- Aviso superior «solo lectura» con el botón «Extraer todo…»; la barra de ruta muestra el archivo y «Subir» sale a su carpeta.
- Las acciones que modificarían el contenido (cortar, renombrar, mover, borrar…) se desactivan dentro del comprimido.
- El contenido se extrae una sola vez a una caché temporal que se limpia al cerrar (y a las 24 h).
- «Acerca de Efiles» muestra las novedades de cada versión.

## 0.7.0
- Autosuficiente: ya no depende de Nautilus; motor 7-Zip incluido.
- Comprimir en 7z, ZIP, TAR, TAR.GZ, TAR.XZ, TAR.BZ2 y WIM, y archivos sueltos en GZ, XZ y BZ2, con nivel de compresión.
- Extraer y listar RAR, ISO, CAB, DMG, VHD/VHDX, RPM, DEB y muchos más.
- Barra de progreso con cancelación; la extracción nunca sobrescribe.
- Scripts propios en ~/.local/share/efiles/scripts (los de Nautilus se siguen leyendo).

## 0.6.1
- Selección con el puntero (rectángulo) y deselección al hacer clic fuera.
- El selector de archivos permite copiar, cortar, pegar y crear carpetas.
- Más estabilidad y correcciones de incoherencias.

## 0.6.0
- Vistas de columnas y galería, vista rápida, panel de información y etiquetas de color.
- Mejoras del selector de archivos; interfaz en español e inglés.
- Código revisado con clippy.

## 0.5.1
- Corregido el selector de archivos del sistema (abría el explorador normal).
- Los USB y discos aparecen al conectarlos, sin reiniciar.

## 0.5.0
- Efiles puede ser el selector de archivos del sistema (portal): aparece cuando un programa o navegador pide abrir, guardar o elegir carpeta.

## 0.4.0
- Nuevo nombre: Efiles.
- Opción para fijarlo como explorador predeterminado.
- Revisión general de incoherencias en el código y el funcionamiento.

## 0.3.0
- Aspecto más cercano a Finder; botones de cerrar, minimizar y maximizar corregidos.
- Agrupar con encabezados de sección.
- Miniaturas de vídeo y PDF; compatible con Debian 12 (GTK 4.8 y libadwaita 1.2).
- Soporte de scripts y extensiones de Nautilus.

## 0.2.0
- Correcciones visuales y mayor robustez y estabilidad.

## 0.1.0
- Primera versión: explorador de archivos para Linux en Rust con GTK4 y libadwaita, de estilo macOS.
