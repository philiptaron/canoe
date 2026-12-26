{
  lib,
  rustPlatform,
  pkg-config,
  installShellFiles,
  fontconfig,
  freetype,
  libdrm,
  libgbm,
  libGL,
  libinput,
  libxkbcommon,
  pixman,
  seatd,
  udev,
  wayland,
  libX11,
  libXcursor,
  libXi,
  libXrandr,
  xwayland,
  withXwayland ? true,
}:

let
  cargoToml = lib.importTOML ./Cargo.toml;

  # Loaded with dlopen rather than linked: EGL (for every backend), and
  # what the nested winit backend needs inside a Wayland or X11 session.
  runtimeLibraries = [
    libGL
    libxkbcommon
    wayland
    libX11
    libXcursor
    libXi
    libXrandr
  ];
in
rustPlatform.buildRustPackage {
  pname = "canoe";
  inherit (cargoToml.package) version;

  src = lib.cleanSource ./.;

  cargoLock.lockFile = ./Cargo.lock;

  # Canoe starts this Xwayland, with its directory leading the PATH Xwayland
  # starts with; the programs Canoe launches keep the PATH Canoe was given.
  env = lib.optionalAttrs withXwayland {
    CANOE_XWAYLAND_DIR = "${lib.getBin xwayland}/bin";
  };

  nativeBuildInputs = [
    pkg-config
    installShellFiles
  ];

  buildInputs = [
    fontconfig
    freetype
    libdrm
    libgbm
    libinput
    libxkbcommon
    pixman
    seatd
    udev
    wayland
  ];

  # Point the session file at this build of Canoe, so display managers can
  # start it without Canoe being on their PATH, and install the portal
  # routing for the "canoe" desktop next to it. The icons are ones GTK
  # programs look up in the icon theme.
  postInstall = ''
    install -Dm644 contrib/canoe.desktop $out/share/wayland-sessions/canoe.desktop
    substituteInPlace $out/share/wayland-sessions/canoe.desktop \
      --replace-fail "Exec=canoe-session" "Exec=$out/bin/canoe-session"
    install -Dm755 contrib/canoe-session $out/bin/canoe-session
    substituteInPlace $out/bin/canoe-session \
      --replace-fail "exec canoe" "exec $out/bin/canoe"
    install -Dm644 contrib/canoe.service $out/lib/systemd/user/canoe.service
    substituteInPlace $out/lib/systemd/user/canoe.service \
      --replace-fail "ExecStart=canoe" "ExecStart=$out/bin/canoe"
    install -Dm644 contrib/canoe-shutdown.target $out/lib/systemd/user/canoe-shutdown.target
    install -Dm644 contrib/canoe-portals.conf $out/share/xdg-desktop-portal/canoe-portals.conf
    cp -r contrib/icons $out/share/icons

    installManPage canoe.1
  '';

  postFixup = ''
    patchelf --add-rpath ${lib.makeLibraryPath runtimeLibraries} $out/bin/canoe
  '';

  passthru = {
    providedSessions = [ "canoe" ];
    inherit runtimeLibraries;
  };

  meta = {
    description = "Stacking Wayland compositor with Win 3.x looks";
    homepage = cargoToml.package.repository;
    changelog = "https://github.com/roblillack/canoe/blob/main/CHANGELOG.md";
    license = lib.licenses.mit;
    platforms = lib.platforms.linux;
    mainProgram = "canoe";
  };
}
