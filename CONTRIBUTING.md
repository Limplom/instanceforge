# Contributing

Bugs and ideas are welcome as issues, in English or German. For larger changes, please open a short issue first.

## Layout
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): decisions, security rules, modules
- [docs/API.md](docs/API.md): HTTP interface
- [docs/GAMES.md](docs/GAMES.md): describe a new game or extend an existing one
- [docs/LANGUAGES.md](docs/LANGUAGES.md): translations
- [docs/PODMAN.md](docs/PODMAN.md): research on Podman and Proxmox, not tried yet

## Checks
Build the images first ([images/README.md](images/README.md)), then:

```bash
cargo build
cargo test
python3 tests/sprache/texte.py
python3 tests/run.py
```

## Rules
- User-facing texts and code comments are in German, identifiers and documentation in English. New texts need all five translations. If you do not speak German, say so in the pull request and we will help with the wording.
- Back up behaviour with tests. Keep it simple, build nothing just in case.
- Do not commit credentials, real Steam IDs or paths from your own machine, not even in sample files.

## Publishing a version
Raise the version in `Cargo.toml`, then push a tag such as `v0.2.0`. The `release.yml` workflow builds the package and publishes it as a release together with `install.sh`. Try the installer beforehand, ideally in a fresh VM: `./paket.sh`, then run `sudo bash install.sh --file instanceforge-linux-x86_64.tar.gz` there.
