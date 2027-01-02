# The terminal app, `coxswain`, built from this checkout. The flake at the repository root
# calls this; packaging/nix/SUBMIT.md has the nixpkgs version, which fetches a release instead.
# Built with crane in two steps: the dependencies alone (`cargoArtifacts`, which changes only
# with Cargo.lock, a Cargo.toml or nixpkgs), then the workspace's own crates on top, so CI keeps
# the first between runs (.github/workflows/nix.yml).
{
  lib,
  craneLib,
  installShellFiles,
  pkg-config,
  oniguruma,
  git,
  writableTmpDirAsHomeHook,
}:

let
  common = {
    pname = "coxswain";
    version = (lib.importTOML ../../Cargo.toml).workspace.package.version;
    src = lib.cleanSource ../..;
    strictDeps = true;
    cargoExtraArgs = "--locked -p coxswain --features coxswain/sql";
    # The tests in the test profile, not release: compiled without optimising, a third of the
    # time; the program itself is still built in release.
    cargoTestCommand = "cargo test --profile test";
    # No debug info in them, which a panic's file and line do not need: linking is where the
    # memory goes (`cargoTestExtraArgs` of the package, below).
    env.CARGO_PROFILE_TEST_DEBUG = "false";
    nativeBuildInputs = [ pkg-config ];
    # The tokenizer for search by meaning links oniguruma: the system's, not a copy built from C.
    buildInputs = [ oniguruma ];
    env.RUSTONIG_SYSTEM_LIBONIG = true;
    # Built from our tags: the update check asks GitHub, not nixpkgs (coxswain-core update.rs).
    env.COXSWAIN_FROM_FLAKE = "1";
  };
  # What the build and the tests compile of the dependencies, nothing checked.
  cargoArtifacts = craneLib.buildDepsOnly (
    removeAttrs common [ "src" ]
    // {
      # The workspace's crates stubbed out, but not vendor/ (candle-core, drag, libduckdb-sys): dependencies of
      # theirs (`[patch.crates-io]` in Cargo.toml), built for real.
      dummySrc = craneLib.mkDummySrc {
        inherit (common) src;
        extraDummyScript = ''
          rm -rf $out/vendor
          cp -r --no-preserve=mode ${../../vendor} $out/vendor
        '';
      };
      cargoCheckCommand = "true";
      cargoTestExtraArgs = "-p coxswain-core --no-run";
    }
  );
in
craneLib.buildPackage (
  common
  // {
    inherit cargoArtifacts;
    nativeBuildInputs = common.nativeBuildInputs ++ [ installShellFiles ];
    # Two at a time: GNU ld, nixpkgs' linker, holds all of DuckDB for each of the 21 test programs,
    # 2.7 GB (4 GB with debug info). Four at once took 14 GB, and CI's 16 GB runner lost contact
    # with GitHub now and then.
    cargoTestExtraArgs = "-p coxswain-core -j 2";

    # The history and branch tests make small repositories with git; the config tests want a home.
    nativeCheckInputs = [ git writableTmpDirAsHomeHook ];

    postInstall = ''
      installManPage crates/coxswain/coxswain.1
    '';

    passthru = { inherit cargoArtifacts; };

    meta = {
      description = "Two-panel file manager for the terminal, Norton Commander style, with git status and search";
      homepage = "https://github.com/mwo-dk/coxswain";
      changelog = "https://github.com/mwo-dk/coxswain/blob/master/README.md#changelog";
      license = lib.licenses.mit;
      mainProgram = "coxswain";
      platforms = lib.platforms.unix;
    };
  }
)
