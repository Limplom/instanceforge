# Third-party parts

## LinuxGSM
The start commands and app IDs in `web/games.js` are derived from [LinuxGSM](https://linuxgsm.com).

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

## DepotDownloader
The Steam image contains the unmodified program [DepotDownloader](https://github.com/SteamRE/DepotDownloader) (GPL-2.0). It is downloaded from its makers when the image is built and is not part of this repository or the package.

## Sample files
`games/samples/` contains default settings as the game servers ship or create them. They are only used to check the game descriptions and do not end up in the finished program. They belong to their respective makers and are not covered by this project's license. Rights holders who do not want this are asked to open an issue.

## Libraries
The Rust libraries are listed with their exact versions in `Cargo.lock`; `cargo metadata` shows their licenses. Anyone who passes on built programs must include those license texts.

## Services
The browser loads game images from Steam. Mods and server files come from their providers at runtime (among them Steam, Modrinth, CurseForge, Thunderstore, uMod, PaperMC, Mojang and the Pumpkin project); none of it is stored here.
