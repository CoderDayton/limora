{
  lib,
  fetchurl,
  linkFarm,
  rustPackages_1_100,

  makeWrapper,
  pkg-config,
  zig_0_17,

  curl,
  fontconfig,
  git,
  libGL,
  libxcb,
  libxkbcommon,
  vulkan-loader,
  wayland,
  xdg-utils,

  # Only `lc`, without the window.
  coreOnly ? false,
}:

let
  manifest = lib.importTOML ../../Cargo.toml;

  # The release files ghostty-vt-sys pins in its GHOSTTY.lock; update both together.
  ghostty =
    let
      release = "https://release.files.ghostty.org/libghostty-vt/1.0.1";
    in
    linkFarm "libghostty-vt-1.0.1" {
      "libghostty-vt-1.0.1.tar.gz" = fetchurl {
        url = "${release}/libghostty-vt-1.0.1.tar.gz";
        hash = "sha256-Mz386XZB75tTa7ngiQethquqraUOj3QXtw2ShK3vN6o=";
      };
      "libghostty-vt-1.0.1-deps.tar.gz" = fetchurl {
        url = "${release}/libghostty-vt-1.0.1-deps.tar.gz";
        hash = "sha256-kaThCWClK/W/SxWqKizdr/ionWzZA9MFW9pP0X3jNW0=";
      };
    };
in
# GPUI does not compile with nixpkgs' default, 1.99.
rustPackages_1_100.rustPlatform.buildRustPackage {
  pname = if coreOnly then "limora-core" else "limora";
  inherit (manifest.package) version;

  src = lib.fileset.toSource {
    root = ../..;
    fileset = lib.fileset.unions [
      ../../Cargo.toml
      ../../Cargo.lock
      ../../LICENSE
      ../../assets
      ../../crates
      ../../src
    ];
  };
  cargoLock.lockFile = ../../Cargo.lock;
  cargoBuildFlags = if coreOnly then [ "--package=limora-core" ] else [ "--workspace" ];

  nativeBuildInputs = [
    pkg-config
    zig_0_17
  ]
  ++ lib.optional (!coreOnly) makeWrapper;
  buildInputs = lib.optionals (!coreOnly) [
    fontconfig
    libxcb
    libxkbcommon
    wayland
  ];

  # Cargo runs Zig itself.
  dontUseZigConfigure = true;
  dontUseZigBuild = true;
  dontUseZigCheck = true;
  dontUseZigInstall = true;

  env.GHOSTTY_RELEASE_DIR = ghostty;
  # nixpkgs asks these crates for system libraries; build the ones they ship.
  preBuild = ''
    unset AWS_LC_SYS_USE_SYSTEM LIBSQLITE3_SYS_USE_PKG_CONFIG
    export ZIG_GLOBAL_CACHE_DIR=$(mktemp -d)
  '';

  # The tests start terminals and D-Bus services, which the sandbox lacks.
  doCheck = false;

  postInstall = ''
    install -Dm644 assets/limora-core.service -t $out/share/systemd/user
    substituteInPlace $out/share/systemd/user/limora-core.service \
      --replace-fail "exec lc serve" "exec $out/bin/lc serve"
    install -Dm644 LICENSE assets/licenses.txt -t $out/share/licenses/limora
  ''
  + lib.optionalString (!coreOnly) ''
    install -Dm644 assets/limora.desktop -t $out/share/applications
    mkdir -p $out/share/icons
    cp -r assets/icons/hicolor $out/share/icons/
  '';

  # Vulkan, EGL and Wayland are opened at run time, so nothing links them.
  postFixup = lib.optionalString (!coreOnly) ''
    patchelf --add-rpath ${
      lib.makeLibraryPath [
        libGL
        libxkbcommon
        vulkan-loader
        wayland
      ]
    } $out/bin/limora
    wrapProgram $out/bin/limora --suffix PATH : ${
      lib.makeBinPath [
        curl
        git
        xdg-utils
      ]
    }
  '';

  meta = {
    description =
      if coreOnly then
        "Terminal sessions that keep running, without the Limora window"
      else
        "Terminal workspace for coding agents";
    homepage = "https://github.com/CoderDayton/limora";
    license = lib.licenses.asl20;
    mainProgram = if coreOnly then "lc" else "limora";
    platforms = [ "x86_64-linux" ];
  };
}
