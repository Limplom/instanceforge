# Languages and colours

Each profile picks its colour, brightness and language under “My account”. The panel stores this (`looks`); the browser only keeps a copy so that the sign-in page matches right away.

## How translation works
The code and the game descriptions contain German texts. These are also the keys in `web/lang-<language>.json`. Translation only happens in the browser (`web/i18n.js`), including messages from the server and entries in the activity log.

- `{0}`, `{1}` stand for inserted values. `{t0}` in a translation also translates the value itself.
- Texts from `games/*.json` are in `web/games-en.json`. Languages without their own version show them in English.
- Anything without a translation stays German.

## When programming
- `h()`, `toast()`, `ask()`, `say()` and `option()` translate on their own. Using `textContent` or `new Option` directly bypasses that.
- Names of servers, users, files, mods and anything else written by people belong in `raw(…)`.
- Write whole sentences instead of assembling them from words: ``n==1?'1 Eintrag':`${n} Einträge` ``.
- `python3 tests/sprache/texte.py` lists missing and unused texts and wrong placeholders. Game texts that stay the same in English (maps, names) are listed in `tests/sprache/gleich.txt`.

## Adding a language
Create `web/lang-xx.json` with all keys from `lang-en.json`, then add it to `LANGS` (`web/i18n.js`), `WEB` (`src/main.rs`) and `SPRACHEN` (`tests/sprache/texte.py`).

## Adding a colour theme
Add a line `[data-color=name]{--h:hue;--k:strength}` to `web/app.css` and the name to `COLORS` (`web/i18n.js`). All themes share the same lightness values, so contrast stays readable.
