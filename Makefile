# Build and install Canoe system-wide:
#
#     make
#     sudo make install
#
# PREFIX defaults to /usr/local; DESTDIR is honored for staged installs.
# SYSCONFDIR stays /etc whatever PREFIX is: xdg-desktop-portal-wlr reads its
# system-wide configuration from /etc/xdg only.

PREFIX ?= /usr/local
BINDIR ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
MANDIR ?= $(DATADIR)/man
SYSCONFDIR ?= /etc
XDPWDIR = $(SYSCONFDIR)/xdg/xdg-desktop-portal-wlr
ICONS = $(shell cd contrib && find icons -type f)
SYSTEMDUSERUNITDIR ?= $(PREFIX)/lib/systemd/user

CARGO ?= cargo
INSTALL ?= install

BIN = target/release/canoe

all:
	$(CARGO) build --release --locked

# Only built if missing, so `sudo make install` doesn't run cargo as root.
$(BIN):
	$(CARGO) build --release --locked

# canoe.1 is checked in; regenerate it after editing canoe.1.md (needs pandoc).
man:
	pandoc canoe.1.md -s -t man -o canoe.1

# The session file, canoe-session, the service and the screen-sharing chooser
# name canoe by its full path: display managers, systemd and the portal don't
# necessarily have $(BINDIR) on their PATH.
install: $(BIN)
	mkdir -p $(DESTDIR)$(BINDIR) $(DESTDIR)$(MANDIR)/man1 \
		$(DESTDIR)$(DATADIR)/wayland-sessions \
		$(DESTDIR)$(DATADIR)/xdg-desktop-portal \
		$(DESTDIR)$(XDPWDIR) \
		$(DESTDIR)$(SYSTEMDUSERUNITDIR)
	$(INSTALL) -m 755 $(BIN) $(DESTDIR)$(BINDIR)/canoe
	sed 's|exec canoe$$|exec $(BINDIR)/canoe|' contrib/canoe-session \
		> $(DESTDIR)$(BINDIR)/canoe-session
	chmod 755 $(DESTDIR)$(BINDIR)/canoe-session
	sed 's|^ExecStart=canoe$$|ExecStart=$(BINDIR)/canoe|' contrib/canoe.service \
		> $(DESTDIR)$(SYSTEMDUSERUNITDIR)/canoe.service
	chmod 644 $(DESTDIR)$(SYSTEMDUSERUNITDIR)/canoe.service
	$(INSTALL) -m 644 contrib/canoe-shutdown.target \
		$(DESTDIR)$(SYSTEMDUSERUNITDIR)/canoe-shutdown.target
	$(INSTALL) -m 644 canoe.1 $(DESTDIR)$(MANDIR)/man1/canoe.1
	sed 's|^Exec=canoe|Exec=$(BINDIR)/canoe|' contrib/canoe.desktop \
		> $(DESTDIR)$(DATADIR)/wayland-sessions/canoe.desktop
	chmod 644 $(DESTDIR)$(DATADIR)/wayland-sessions/canoe.desktop
	$(INSTALL) -m 644 contrib/canoe-portals.conf \
		$(DESTDIR)$(DATADIR)/xdg-desktop-portal/canoe-portals.conf
	sed 's|^chooser_cmd=canoe |chooser_cmd=$(BINDIR)/canoe |' \
		contrib/xdg-desktop-portal-wlr/canoe > $(DESTDIR)$(XDPWDIR)/canoe
	chmod 644 $(DESTDIR)$(XDPWDIR)/canoe
	for icon in $(ICONS); do \
		$(INSTALL) -Dm 644 contrib/$$icon $(DESTDIR)$(DATADIR)/$$icon || exit 1; \
	done

uninstall:
	rm -f $(DESTDIR)$(BINDIR)/canoe \
		$(DESTDIR)$(BINDIR)/canoe-session \
		$(DESTDIR)$(SYSTEMDUSERUNITDIR)/canoe.service \
		$(DESTDIR)$(SYSTEMDUSERUNITDIR)/canoe-shutdown.target \
		$(DESTDIR)$(MANDIR)/man1/canoe.1 \
		$(DESTDIR)$(DATADIR)/wayland-sessions/canoe.desktop \
		$(DESTDIR)$(DATADIR)/xdg-desktop-portal/canoe-portals.conf \
		$(DESTDIR)$(XDPWDIR)/canoe \
		$(addprefix $(DESTDIR)$(DATADIR)/,$(ICONS))

clean:
	$(CARGO) clean

.PHONY: all man install uninstall clean
