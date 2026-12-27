# Sprachen und Farben

Jedes Profil wählt unter „Mein Konto“ Farbe, Helligkeit und Sprache. Gespeichert wird das im Panel (`looks`), im Browser liegt nur eine Kopie, damit die Anmeldeseite gleich passt.

## Wie die Übersetzung funktioniert
Im Code und in den Spielbeschreibungen stehen deutsche Texte. Sie sind zugleich die Schlüssel in `web/lang-<Sprache>.json`. Übersetzt wird erst im Browser (`web/i18n.js`), auch Meldungen vom Server und Einträge im Protokoll.

- `{0}`, `{1}` stehen für eingesetzte Werte. `{t0}` in der Übersetzung übersetzt auch den Wert selbst.
- Texte aus `games/*.json` stehen in `web/games-en.json`. Sprachen ohne eigene Fassung zeigen sie auf Englisch.
- Was keine Übersetzung hat, bleibt deutsch.

## Beim Programmieren
- `h()`, `toast()`, `ask()`, `say()` und `option()` übersetzen von selbst. Wer `textContent` oder `new Option` direkt benutzt, umgeht das.
- Namen von Servern, Benutzern, Dateien, Mods und alles andere, was von Menschen stammt, gehört in `raw(…)`.
- Ganze Sätze schreiben, nicht aus Wörtern zusammensetzen: `n==1?'1 Eintrag':`${n} Einträge``.
- `python3 tests/sprache/texte.py` zeigt fehlende und überflüssige Texte und falsche Platzhalter. Texte aus Spielen, die im Englischen gleich bleiben (Karten, Namen), stehen in `tests/sprache/gleich.txt`.

## Neue Sprache
`web/lang-xx.json` mit allen Schlüsseln aus `lang-en.json` anlegen, in `LANGS` (`web/i18n.js`), in `WEB` (`src/main.rs`) und in `SPRACHEN` (`tests/sprache/texte.py`) eintragen.

## Neues Farbthema
In `web/app.css` eine Zeile `[data-color=name]{--h:Farbton;--k:Stärke}` und in `COLORS` (`web/i18n.js`) den Namen dazu. Die Helligkeiten sind in allen Themen gleich, deshalb bleiben die Kontraste gut lesbar.
