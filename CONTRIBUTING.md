# Mitmachen

Fehler und Wünsche gern als Issue, auf Deutsch oder Englisch. Bei größeren Änderungen bitte vorher kurz ein Issue aufmachen.

## Aufbau
- [docs/ARCHITEKTUR.md](docs/ARCHITEKTUR.md): Entscheidungen, Sicherheitsregeln, Module
- [docs/SCHNITTSTELLE.md](docs/SCHNITTSTELLE.md): HTTP-Schnittstelle
- [docs/SPIELE.md](docs/SPIELE.md): ein Spiel beschreiben oder ergänzen
- [docs/SPRACHEN.md](docs/SPRACHEN.md): Übersetzungen

## Prüfen
Zuerst die Images bauen ([images/README.md](images/README.md)), dann:

```bash
cargo build
cargo test
python3 tests/sprache/texte.py
python3 tests/run.py
```

## Regeln
- Texte für Benutzer und Kommentare auf Deutsch, Bezeichner auf Englisch. Neue Texte brauchen alle fünf Übersetzungen.
- Verhalten durch Tests belegen. Einfach halten, nichts auf Vorrat.
- Keine Zugangsdaten, echten Steam-IDs oder Pfade vom eigenen Rechner einchecken, auch nicht in Beispieldateien.

## Version veröffentlichen
Version in `Cargo.toml` erhöhen, dann eine Marke wie `v0.2.0` hochladen. Der Ablauf `release.yml` baut das Paket und legt es samt `install.sh` als Release ab. Den Installer vorher ausprobieren, am besten in einer frischen VM: `./paket.sh`, dann dort `sudo bash install.sh --file instanceforge-linux-x86_64.tar.gz`.
