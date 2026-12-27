# Fremde Bestandteile

## LinuxGSM
Startbefehle und App-IDs in `web/games.js` sind aus [LinuxGSM](https://linuxgsm.com) abgeleitet.

```
The MIT License (MIT)

Copyright (c) 2012-2026 Daniel Gibbs

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## Beispieldateien
`games/samples/` enthält Standard-Einstellungen, wie die Spielserver sie mitbringen oder selbst anlegen. Sie dienen nur dazu, die Spielbeschreibungen zu prüfen, und kommen nicht ins fertige Programm. Sie gehören den jeweiligen Herstellern und fallen nicht unter die Lizenz dieses Projekts. Rechteinhaber, die das nicht möchten, melden sich bitte per Issue.

## Bibliotheken
Die Rust-Bibliotheken stehen mit genauer Version in `Cargo.lock`, ihre Lizenzen zeigt `cargo metadata`. Wer fertige Programme weitergibt, muss deren Lizenztexte beilegen.

## Dienste
Spielbilder lädt der Browser von Steam. Mods und Serverdateien kommen zur Laufzeit von den jeweiligen Anbietern (u. a. Steam, Modrinth, CurseForge, Thunderstore, uMod, PaperMC, Mojang), nichts davon liegt hier.
