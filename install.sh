#!/usr/bin/env sh
set -e

# Everything lives in main() and main is called on the last line, so a
# truncated `curl … | sh` cannot execute a half-downloaded prefix.
main() {
  REPO="h5i-dev/h5i"

  # ── where it goes ──────────────────────────────────────────────────────────
  # The user's own bin directory, with no sudo and no prompt, as the Claude
  # Code and Codex installers do. A root-owned binary was once the default on
  # the theory that an agent sharing this uid could not rewrite it, but the
  # tier that shares the uid unconfined (`isolation=workspace`) can as easily
  # edit the shell profile or shadow `h5i` earlier on the PATH, and the tiers
  # that confine the filesystem keep ~/.local/bin out of reach either way.
  # Asking for a password to protect against neither was all cost: on a host
  # where sudo refuses this user it meant three failed prompts before anything
  # was installed.
  # H5I_INSTALL_DIR always wins: naming a directory is already the decision,
  # and naming one this user cannot write is how to ask for a root-owned
  # install (see the install step below).
  INSTALL_DIR="${H5I_INSTALL_DIR:-${XDG_BIN_HOME:-$HOME/.local/bin}}"

  # ── what to install ────────────────────────────────────────────────────────
  # One binary by default. `h5i browser` drives Chromium through agent-browser,
  # which is installed on its own (`npm install -g agent-browser`); h5i's half,
  # the capture proxy, is inside this binary.
  # `h5i` first, always: `--websec` registers its plugin by running the h5i
  # this loop has just installed, so the order is a dependency, not a
  # preference.
  BINARIES="h5i"
  # NoCompiler (the `nocompiler` command: Lean-proved checks of RISC-V machine
  # code) comes from its own installer; a failure there is skipped, not fatal.
  NOCOMPILER="${H5I_NOCOMPILER:-1}"
  for arg in "$@"; do
    case "$arg" in
      # `websec` is the HTTP workbench: read, edit, resend and compare what a
      # browser session sent. It is a separate executable rather than a build
      # flag, so h5i can be given a capability without that capability being
      # linked into the process that enforces policy. Off by default because an
      # install should not quietly include everything that could be built on a
      # browser.
      --websec | --with-websec) BINARIES="${BINARIES} h5i-websec" ;;
      # `recon` is the endpoint ledger: what a target exposes, where each
      # candidate came from, and which message confirmed it. Same posture as
      # websec, and the same reason to be off by default.
      --recon | --with-recon) BINARIES="${BINARIES} h5i-recon" ;;
      # `test` is the CI harness: portable attack flows, repository-owned
      # external oracles, JUnit and optional OpenAPI coverage gating.
      --test | --with-test) BINARIES="${BINARIES} h5i-test" ;;
      --no-nocompiler) NOCOMPILER=0 ;;
      # Both accepted and both no-ops: there is one binary now, and quietly
      # rejecting a flag that used to work breaks scripts for no gain.
      --with-browser | --no-browser | --browser-only) ;;
      -h | --help)
        echo "Usage: install.sh [--websec] [--recon] [--test] [--no-nocompiler]"
        echo
        echo "  Installs h5i, which includes the browser engine."
        echo
        echo "  --websec        also install the websec plugin (the HTTP"
        echo "                  workbench), then register it as \`h5i websec\`."
        echo "  --recon         also install the recon plugin (the endpoint"
        echo "                  ledger), then register it as \`h5i recon\`."
        echo "  --test          also install the security regression test"
        echo "                  runner, then register it as \`h5i test\`."
        echo "  --no-nocompiler skip nocompiler (https://nocompiler.dev/install.sh),"
        echo "                  which is otherwise installed by default."
        echo "  --with-browser, --no-browser and --browser-only are accepted"
        echo "  and do nothing: the engine is part of the binary now."
        echo
        echo "Piped into a shell, options go after \`sh -s --\`:"
        echo "  curl -fsSL https://h5i.dev/install.sh | sh -s -- --websec --recon --test"
        echo
        echo "Environment: H5I_INSTALL_DIR, H5I_VERSION, H5I_SKIP_CHECKSUM,"
        echo "             H5I_NOCOMPILER=0 (same as --no-nocompiler)"
        echo
        echo "Installs into \${XDG_BIN_HOME:-~/.local/bin} without sudo. For a"
        echo "root-owned install, name a root-owned directory:"
        echo "  curl -fsSL https://h5i.dev/install.sh | H5I_INSTALL_DIR=/opt/h5i/bin sh"
        exit 0
        ;;
      *)
        echo "Unknown option: $arg" >&2
        echo "Try: install.sh --help" >&2
        exit 1
        ;;
    esac
  done

  # ── detect OS ──────────────────────────────────────────────────────────────
  OS="$(uname -s)"
  case "$OS" in
    Linux)  os="linux" ;;
    Darwin) os="macos" ;;
    *)
      echo "Unsupported OS: $OS" >&2
      exit 1
      ;;
  esac

  # ── detect arch ────────────────────────────────────────────────────────────
  ARCH="$(uname -m)"
  case "$ARCH" in
    x86_64 | amd64)  arch="x86_64" ;;
    arm64 | aarch64) arch="aarch64" ;;
    *)
      echo "Unsupported architecture: $ARCH" >&2
      exit 1
      ;;
  esac

  # ── map to release target triple ───────────────────────────────────────────
  case "${os}-${arch}" in
    linux-x86_64)  target="x86_64-unknown-linux-musl" ;;
    linux-aarch64) target="aarch64-unknown-linux-musl" ;;
    macos-aarch64) target="aarch64-apple-darwin" ;;
    # Rosetta 2 translates x86_64 to arm64, not the reverse, so the published
    # Apple Silicon archive cannot run here. Fail before the download rather
    # than install a binary that will not execute.
    macos-x86_64)
      echo "Unsupported platform: macos-x86_64." >&2
      echo "Only Apple Silicon macOS builds are published; Rosetta 2 cannot run a native arm64 binary on an Intel Mac." >&2
      echo "Build from source instead: cargo install --git https://github.com/${REPO}" >&2
      exit 1
      ;;
    # Unreachable while the two cases above cover every os/arch pair, but an
    # unmatched pair would otherwise leave `target` empty and request a
    # nonsense archive URL.
    *)
      echo "Unsupported platform: ${os}-${arch}" >&2
      exit 1
      ;;
  esac

  # ── resolve latest version ─────────────────────────────────────────────────
  VERSION="${H5I_VERSION:-}"
  if [ -z "$VERSION" ]; then
    VERSION="$(curl -fsSL "https://api.github.com/repos/${REPO}/releases/latest" \
      | grep '"tag_name"' | sed 's/.*"tag_name": *"\([^"]*\)".*/\1/')"
  fi

  if [ -z "$VERSION" ]; then
    echo "Could not determine latest version. Set H5I_VERSION=vX.Y.Z to override." >&2
    exit 1
  fi

  TMP="$(mktemp -d)"
  trap 'rm -rf "$TMP"' EXIT

  # ── the checksum helper, resolved once ─────────────────────────────────────
  # Hoisted out of the per-binary loop: whether this machine has a sha256 tool
  # is a property of the machine, and asking twice would let a two-binary
  # install fail halfway with the first already on the PATH.
  if [ "${H5I_SKIP_CHECKSUM:-0}" = "1" ]; then
    echo "!  checksum verification skipped (H5I_SKIP_CHECKSUM=1)" >&2
  elif command -v sha256sum >/dev/null 2>&1; then
    sha256_of() { sha256sum "$1" | cut -d' ' -f1; }
  elif command -v shasum >/dev/null 2>&1; then
    sha256_of() { shasum -a 256 "$1" | cut -d' ' -f1; }
  else
    echo "Neither sha256sum nor shasum found; cannot verify the download." >&2
    echo "Install one, or re-run with H5I_SKIP_CHECKSUM=1 to accept the risk." >&2
    exit 1
  fi

  # A directory that does not exist yet is the common case for a fresh
  # ~/.local/bin. Create it as this user where that works, and only reach for
  # sudo for an H5I_INSTALL_DIR under a root-owned parent.
  if [ ! -d "$INSTALL_DIR" ]; then
    mkdir -p "$INSTALL_DIR" 2>/dev/null \
      || { command -v sudo >/dev/null 2>&1 && sudo mkdir -p "$INSTALL_DIR"; } \
      || { echo "Could not create ${INSTALL_DIR}." >&2; exit 1; }
  fi

  for BINARY in $BINARIES; do
    # ── download ───────────────────────────────────────────────────────────────
    ARCHIVE="${BINARY}-${VERSION}-${target}.tar.gz"
    URL="https://github.com/${REPO}/releases/download/${VERSION}/${ARCHIVE}"

    case "$BINARY" in
    h5i-websec | h5i-recon | h5i-test)
      echo "Installing ${BINARY} ${VERSION} (${target}) → h5i's plugin directory" ;;
    *)
      echo "Installing ${BINARY} ${VERSION} (${target}) → ${INSTALL_DIR}/${BINARY}" ;;
    esac

    if ! curl -fsSL "$URL" -o "${TMP}/${ARCHIVE}"; then
      echo "Could not download ${ARCHIVE}." >&2
      echo "  ${URL}" >&2
      echo "Releases before the one that added ${BINARY} do not carry it; pick a newer" >&2
      echo "H5I_VERSION, or check the asset list on the releases page." >&2
      exit 1
    fi

    # ── verify against the checksum the release publishes ──────────────────────
    # Not a substitute for signing — same origin as the archive — but it does
    # catch a truncated or corrupted download, and it makes tampering with the
    # asset alone insufficient. H5I_SKIP_CHECKSUM=1 is an explicit, visible
    # escape hatch rather than a silent skip.
    if [ "${H5I_SKIP_CHECKSUM:-0}" != "1" ]; then
      if ! curl -fsSL "${URL}.sha256" -o "${TMP}/${ARCHIVE}.sha256"; then
        echo "Could not fetch ${ARCHIVE}.sha256 — refusing to install unverified." >&2
        echo "Re-run with H5I_SKIP_CHECKSUM=1 to accept the risk." >&2
        exit 1
      fi

      # Both fields. `sha256sum` writes "<hash>  <name>", and reading only the
      # hash meant the file the hash was *for* went unchecked: a release that
      # shipped the wrong `.sha256` beside an archive would verify against
      # another asset's digest and pass.
      expected="$(cut -d' ' -f1 < "${TMP}/${ARCHIVE}.sha256")"
      named="$(awk '{print $NF}' < "${TMP}/${ARCHIVE}.sha256")"
      actual="$(sha256_of "${TMP}/${ARCHIVE}")"
      if [ "${named#\*}" != "$ARCHIVE" ]; then
        echo "Checksum file names ${named:-<empty>}, not ${ARCHIVE} — refusing." >&2
        exit 1
      fi
      if [ -z "$expected" ] || [ "$expected" != "$actual" ]; then
        echo "Checksum mismatch for ${ARCHIVE}" >&2
        echo "  expected: ${expected:-<empty>}" >&2
        echo "  actual:   ${actual}" >&2
        exit 1
      fi
    fi

    # `--no-same-owner`: extraction is into `$TMP` and only `$TMP/h5i` is
    # installed, with an explicit mode, so this changes nothing today. It is
    # here so a future archive with more than one member cannot carry
    # ownership in from a tarball the operator did not build.
    tar -xzf "${TMP}/${ARCHIVE}" -C "$TMP" --no-same-owner

    # ── install ────────────────────────────────────────────────────────────────
    # The plugin does not go on `$PATH`. h5i resolves `h5i websec` to a file in
    # its own state directory, not by searching a path, so that `h5i plugin
    # list` is the whole truth about what is installed and so a stray
    # `h5i-something` on `$PATH` can never become an `h5i something` verb.
    # Registering it is therefore h5i's job, not this script's: hand the
    # verified file to the h5i installed one iteration ago and let it place the
    # file itself.
    #
    # `--force` because an installer that is re-run should converge rather than
    # fail on the copy it put there last time.
    case "$BINARY" in
    h5i-websec | h5i-recon | h5i-test)
      NAME="${BINARY#h5i-}"
      "${INSTALL_DIR}/h5i" plugin install "$NAME" --from "${TMP}/${BINARY}" --force
      echo "✔  ${NAME} ${VERSION} installed: run h5i ${NAME} --help"
      continue ;;
    esac

    # `install` rather than `mv`: `mv` preserves the *invoking user's* ownership,
    # which under sudo would leave a user-writable h5i in a root-owned
    # directory, undoing the one thing the root-owned install was asked for.
    #
    # sudo is reached only through H5I_INSTALL_DIR: the default directory is
    # the user's own, so a prompt here is one the operator asked for.
    if [ -w "$INSTALL_DIR" ]; then
      install -m 755 "${TMP}/${BINARY}" "${INSTALL_DIR}/${BINARY}"
    elif command -v sudo >/dev/null 2>&1; then
      if ! sudo install -o root -g 0 -m 755 "${TMP}/${BINARY}" "${INSTALL_DIR}/${BINARY}"; then
        echo "Could not install into ${INSTALL_DIR} with sudo." >&2
        echo "Leave H5I_INSTALL_DIR unset to install into ~/.local/bin." >&2
        exit 1
      fi
    else
      echo "Cannot write to ${INSTALL_DIR}, and sudo is not available." >&2
      echo "Leave H5I_INSTALL_DIR unset to install into ~/.local/bin." >&2
      exit 1
    fi

    echo "✔  ${BINARY} ${VERSION} installed: run ${BINARY} --help"
  done

  # After h5i, so a failed nocompiler install never costs the h5i install.
  # Saved to a file first: piped straight into sh, a failed download would
  # run an empty script and report success.
  if [ "$NOCOMPILER" = "1" ]; then
    echo
    echo "Installing nocompiler (https://nocompiler.dev/install.sh)"
    if curl -fsSL https://nocompiler.dev/install.sh -o "${TMP}/nocompiler-install.sh" \
      && sh "${TMP}/nocompiler-install.sh"; then
      :
    else
      echo "!  nocompiler install failed; skipping it (h5i is installed). To retry:" >&2
      echo "     curl -fsSL https://nocompiler.dev/install.sh | sh" >&2
    fi
  fi

  # `h5i --help` is the line printed above, and it is a lie if the shell cannot
  # find it — which is the normal state of a fresh ~/.local/bin.
  case ":${PATH}:" in
    *":${INSTALL_DIR}:"*) ;;
    *)
      echo
      echo "!  ${INSTALL_DIR} is not on your PATH. Add it:" >&2
      echo "     export PATH=\"${INSTALL_DIR}:\$PATH\"" >&2
      ;;
  esac

  # Installs before this one went to /usr/local/bin. Whichever of the two the
  # PATH reaches first is the h5i that runs, so an old one left there can
  # silently stay the one in use, or outlive this one unnoticed.
  found="$(command -v h5i 2>/dev/null || true)"
  if [ -n "$found" ] && [ "$found" != "${INSTALL_DIR}/h5i" ]; then
    echo
    echo "!  \`h5i\` on your PATH is ${found}, not ${INSTALL_DIR}/h5i." >&2
    echo "   Remove the older one, or put ${INSTALL_DIR} first on your PATH." >&2
  fi

  # A browser session is Chromium driven by agent-browser, which h5i does not
  # ship. Said here, once, rather than discovered at the first `browser open`.
  if ! command -v agent-browser >/dev/null 2>&1; then
    echo
    echo "!  \`h5i browser\` drives Chromium through agent-browser, which is not installed:" >&2
    echo "     npm install -g agent-browser && agent-browser install" >&2
  fi
}

main "$@"
