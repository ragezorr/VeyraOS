# Releases and safe updates

Veyra currently is a **native nested desktop preview**, not a bootable ISO. It does not install or update your host Arch distribution, change partitions, bootloader, or system authentication.

## Developer flow

Every push to main and pull request builds/checks the code in GitHub Actions on Arch Linux. A signed build-provenance release is created when a version tag (e.g. `v0.1.0-preview.1` or `v0.1.0`) is pushed. Tags deliberately identify reviewed releases instead of installing arbitrary unreviewed commits from main. The build uses Cargo.lock and Rust 1.100.1, runs workspace tests and the updater tests, then produces an x86_64 archive. GitHub release attestation binds the archive and manifest to ragezorr/VeyraOS, the release workflow, and the tag.

## User flow

On an up-to-date Arch x86_64 desktop, install runtime dependencies with your normal package manager as needed: libxkbcommon, dbus, systemd, openssl, mesa/libglvnd, python, github-cli (for verification). File previews optionally use ffmpeg/poppler; installer rehearsal needs util-linux, dosfstools, e2fsprogs. Authentication for GitHub CLI may be needed to retrieve attestations; use `gh auth login` if not already configured.

From the source checkout:

```sh
python scripts/veyra-update.py check
python scripts/veyra-update.py install
"${XDG_DATA_HOME:-$HOME/.local/share}/veyra/updates/current/veyra-run" --installer
```

The default channel includes preview and stable tags. Use `--channel stable` to exclude previews. `check` only reports the version; `install` is an explicit action. After updating, close the existing Veyra preview normally and launch the new version. Running processes are not replaced or killed.

The updater refuses root and does not use sudo. It verifies both artifacts' GitHub attestations, manifest identity, archive SHA256 and size, bounds/allowlists extraction, and atomically switches a user-owned symlink after verification. Old versions are kept; rollback:

```sh
python scripts/veyra-update.py rollback
```

No silent fallback to unsigned or source-only builds. If a release is not available yet, or verification fails, the existing version remains installed. This preview updater will not serve as an Arch base system package updater; the future ISO must use its own signed package/OS release process and recovery policy.
