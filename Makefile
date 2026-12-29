# Efiles — instalación
#   make                      compila en modo release
#   sudo make install         instala en /usr/local
#   make install PREFIX=$HOME/.local   instala solo para tu usuario
#   sudo make uninstall       desinstala
#   make deb                  genera dist/efiles_<versión>_<arch>.deb
#   make set-default          usa Efiles como gestor de archivos predeterminado
#   make set-portal           usa Efiles como selector de archivos (abrir/guardar) de las demás aplicaciones

PREFIX  ?= /usr/local
DESTDIR ?=
APPID    = org.efiles.Efiles
PORTAL   = org.freedesktop.impl.portal.desktop.efiles
VERSION  = $(shell sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
ARCH    ?= $(shell dpkg --print-architecture 2>/dev/null || uname -m)
BIN      = target/release/efiles
# Motor de archivos 7-Zip: en x86_64 se usa el binario incluido; en otras arquitecturas se compila desde el código fuente incluido.
ifeq ($(shell uname -m),x86_64)
ENGINE   = vendor/7zz/7zz
else
ENGINE   = target/engine/7zz
endif

.PHONY: all build engine install install-files uninstall deb set-default set-portal clean test

all: build

build:
	cargo build --release --locked

# Solo hace falta fuera de x86_64 (requiere g++ y make).
target/engine/7zz:
	mkdir -p target/engine
	vendor/7zz/build.sh $(CURDIR)/target/engine/7zz

engine: $(ENGINE)

install: build install-files

install-files: engine
	install -Dm755 $(BIN) $(DESTDIR)$(PREFIX)/bin/efiles
	install -Dm755 $(ENGINE) $(DESTDIR)$(PREFIX)/lib/efiles/7zz
	install -Dm644 vendor/7zz/LICENSE-7zip.txt $(DESTDIR)$(PREFIX)/share/doc/efiles/7zip/LICENSE-7zip.txt
	install -Dm644 vendor/7zz/LICENSE-unrar.txt $(DESTDIR)$(PREFIX)/share/doc/efiles/7zip/LICENSE-unrar.txt
	install -Dm644 vendor/7zz/README.txt $(DESTDIR)$(PREFIX)/share/doc/efiles/7zip/README.txt
	install -Dm644 data/$(APPID).desktop $(DESTDIR)$(PREFIX)/share/applications/$(APPID).desktop
	install -Dm644 data/$(APPID).svg $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APPID).svg
	install -Dm644 data/$(APPID).metainfo.xml $(DESTDIR)$(PREFIX)/share/metainfo/$(APPID).metainfo.xml
	install -Dm644 data/efiles.portal $(DESTDIR)$(PREFIX)/share/xdg-desktop-portal/portals/efiles.portal
	install -d $(DESTDIR)$(PREFIX)/share/dbus-1/services
	sed 's#@BINDIR@#$(PREFIX)/bin#' data/$(PORTAL).service.in > $(DESTDIR)$(PREFIX)/share/dbus-1/services/$(PORTAL).service
	chmod 644 $(DESTDIR)$(PREFIX)/share/dbus-1/services/$(PORTAL).service
	install -d $(DESTDIR)$(PREFIX)/share/efiles/extensions $(DESTDIR)$(PREFIX)/share/doc/efiles/examples
	cp -r examples/. $(DESTDIR)$(PREFIX)/share/doc/efiles/examples/
	install -Dm644 README.md $(DESTDIR)$(PREFIX)/share/doc/efiles/README.md
	install -Dm644 CHANGELOG.md $(DESTDIR)$(PREFIX)/share/doc/efiles/CHANGELOG.md
	# Gestor de descargas: extensión del navegador y host de mensajería nativa
	install -d $(DESTDIR)$(PREFIX)/share/efiles/extension
	cp -r extension/firefox extension/chromium $(DESTDIR)$(PREFIX)/share/efiles/extension/
	cd extension/firefox && python3 -m zipfile -c $(CURDIR)/target/efiles-downloader.xpi . 2>/dev/null || true
	-install -Dm644 target/efiles-downloader.xpi $(DESTDIR)$(PREFIX)/share/efiles/extension/efiles-downloader.xpi
	printf '#!/bin/sh\nexec "$(PREFIX)/bin/efiles" --native-host "$$@"\n' > target/native-host
	install -Dm755 target/native-host $(DESTDIR)$(PREFIX)/lib/efiles/native-host
ifeq ($(PREFIX),/usr)
	sed 's#@LIBDIR@#$(PREFIX)/lib#' data/native-host-firefox.json.in > target/nh-firefox.json
	sed 's#@LIBDIR@#$(PREFIX)/lib#' data/native-host-chromium.json.in > target/nh-chromium.json
	install -Dm644 target/nh-firefox.json $(DESTDIR)/usr/lib/mozilla/native-messaging-hosts/org.efiles.downloader.json
	install -Dm644 target/nh-chromium.json $(DESTDIR)/etc/opt/chrome/native-messaging-hosts/org.efiles.downloader.json
	install -Dm644 target/nh-chromium.json $(DESTDIR)/etc/chromium/native-messaging-hosts/org.efiles.downloader.json
	install -Dm644 target/nh-chromium.json $(DESTDIR)/etc/opt/edge/native-messaging-hosts/org.efiles.downloader.json
endif
ifeq ($(DESTDIR),)
	-gtk-update-icon-cache -q -t -f $(PREFIX)/share/icons/hicolor 2>/dev/null
	-update-desktop-database -q $(PREFIX)/share/applications 2>/dev/null
endif
	@echo "Instalado en $(PREFIX). Ejecuta: efiles"
	@echo "Nota: para usar Efiles como selector de archivos del sistema, el archivo efiles.portal debe estar en /usr/share (usa PREFIX=/usr)."

uninstall:
	rm -f $(DESTDIR)$(PREFIX)/bin/efiles
	rm -rf $(DESTDIR)$(PREFIX)/lib/efiles
	rm -f $(DESTDIR)$(PREFIX)/share/applications/$(APPID).desktop
	rm -f $(DESTDIR)$(PREFIX)/share/icons/hicolor/scalable/apps/$(APPID).svg
	rm -f $(DESTDIR)$(PREFIX)/share/metainfo/$(APPID).metainfo.xml
	rm -f $(DESTDIR)$(PREFIX)/share/xdg-desktop-portal/portals/efiles.portal $(DESTDIR)$(PREFIX)/share/dbus-1/services/$(PORTAL).service
	rm -rf $(DESTDIR)$(PREFIX)/share/efiles $(DESTDIR)$(PREFIX)/share/doc/efiles
	rm -f $(DESTDIR)/usr/lib/mozilla/native-messaging-hosts/org.efiles.downloader.json $(DESTDIR)/etc/opt/chrome/native-messaging-hosts/org.efiles.downloader.json $(DESTDIR)/etc/chromium/native-messaging-hosts/org.efiles.downloader.json $(DESTDIR)/etc/opt/edge/native-messaging-hosts/org.efiles.downloader.json
ifeq ($(DESTDIR),)
	-gtk-update-icon-cache -q -t -f $(PREFIX)/share/icons/hicolor 2>/dev/null
	-update-desktop-database -q $(PREFIX)/share/applications 2>/dev/null
endif

deb: build engine
	rm -rf dist/pkg && mkdir -p dist/pkg/DEBIAN
	$(MAKE) install PREFIX=/usr DESTDIR=$(CURDIR)/dist/pkg
	sed -e 's/@VERSION@/$(VERSION)/' -e 's/@ARCH@/$(ARCH)/' packaging/control.in > dist/pkg/DEBIAN/control
	install -m755 packaging/postinst dist/pkg/DEBIAN/postinst
	install -m755 packaging/postrm dist/pkg/DEBIAN/postrm
	dpkg-deb --root-owner-group --build dist/pkg dist/efiles_$(VERSION)_$(ARCH).deb
	@echo "Paquete: dist/efiles_$(VERSION)_$(ARCH).deb"

set-default:
	xdg-mime default $(APPID).desktop inode/directory
	@echo "Efiles es ahora el gestor de archivos predeterminado."

set-portal: build
	$(BIN) --portal-enable

test:
	cargo test

clean:
	cargo clean
	rm -rf dist
