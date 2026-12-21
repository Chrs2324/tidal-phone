# TIDAL on the GTA VI phone

A **TIDAL app for the in-game iFruit phone** in GTA VI on PC, for the **larp-more-better** and **VODKA** ports.
Browse your TIDAL library, search, and control your music without leaving the game.

- **Now Playing:** cover, title, artist, progress, play/pause, previous/next, shuffle and repeat.
- **Your library:** playlists, My Mixes, albums, artists and tracks.
- **Search:** with the d-pad, or type on your PC keyboard.
- **Pauses by itself** when you pause the game, turn on the car radio, during story missions and cutscenes, and when you close the game. It plays again afterwards.

The music plays in the **TIDAL desktop app** on your PC, signed in to your own account (full tracks, your quality settings). The phone is a remote for it.

> Unofficial fan project. Not affiliated with TIDAL, Rockstar Games or Take-Two Interactive. No game files are included.

---

## What you need

Check these before you start:

- [ ] **GTA VI running on PC** through [larp-more-better](https://github.com/larp-more-better/larp-more-better) or [VODKA](https://github.com/skuza-oss/vodka). Tested with larp-more-better 0.6.3 and VODKA 0.7.3 (game version 1.0.2.1).
- [ ] **A TIDAL subscription.**
- [ ] **The TIDAL desktop app for Windows**, installed from [tidal.com/download](https://tidal.com/download) and signed in. Start it once to make sure it plays.
- [ ] **Windows 10 or 11 (64-bit).** The phone screen uses Microsoft Edge WebView2, which Windows already has. If the TIDAL tile stays blank, install it from [Microsoft](https://developer.microsoft.com/microsoft-edge/webview2/).

---

## Install

Close the game first. Then follow the steps for **your** port.

### larp-more-better

1. Download **`tidal-phone-vX.Y.Z-larp-more-better.zip`** from [Releases](../../releases/latest).
2. Right-click the zip → **Properties** → tick **Unblock** (bottom right) → **OK**. This stops Windows security pop-ups later. If there is no Unblock box, skip this.
3. Open your **larp-more-better folder**: the one with `larp-launcher.exe` and a `bin` folder in it.
4. Extract the zip **into that folder**. If Windows asks about files that already exist, choose **Replace**.
5. Check: you now have a **`tidal-phone`** folder next to `bin`, and **`bin\plugins\tidal-phone.asi`**.

### VODKA

1. Download **`tidal-phone-vX.Y.Z-vodka.zip`** from [Releases](../../releases/latest).
2. Right-click the zip → **Properties** → tick **Unblock** (bottom right) → **OK**. If there is no Unblock box, skip this.
3. Press **Win + R**, type **`%LOCALAPPDATA%`** and press **Enter**. A folder opens that contains your **`VODKA`** folder (the one with `vodka.exe`).
   *Installed VODKA somewhere else? Use the folder that contains your VODKA folder instead.*
4. Extract the zip **into that folder**. Its `VODKA` folder merges with yours. If Windows asks about files that already exist, choose **Replace**.
5. Check: you now have **`%LOCALAPPDATA%\tidal-phone`** and **`%LOCALAPPDATA%\VODKA\plugins\tidal-phone.asi`**.
6. Open the VODKA launcher → **Mods** → **VISE** and make sure **VISE is switched on**. It should list `tidal-phone.asi` and `phone-kit.asi`.

### Try it

Start the game, take out the phone and open the **TIDAL** tile on the home screen.
**Play/pause, skip and Now Playing work right away.** For your library and search, do the one-time setup below.

> **Already use VISE?** The zip includes VISE 0.9.5 and phone-kit 0.3.0, plus a `vise.ini` that turns VISE's on-screen overlay off (this mod doesn't need it). If you use VISE Menu or another overlay mod, keep your own `vise.ini` when Windows asks (choose **Skip** for that file). The mod hasn't been tested with the overlay on.

---

## One-time setup: connect your TIDAL account

TIDAL only lets apps read your library through an "app" you register on its developer site. It's free and takes about five minutes. You only do this once.

1. Go to **[developer.tidal.com](https://developer.tidal.com)** and log in with your normal TIDAL account.
2. Open the **Dashboard** and **create a new app**. Any name works, for example `GTA phone`.
3. Open your new app's **settings** and do both of these, then **save**:
   - Under **Redirect URIs**, add exactly:
     ```
     http://localhost:47823/callback
     ```
   - Under **Scopes**, turn on all five:
     `user.read` `collection.read` `playlists.read` `search.read` `recommendations.read`
4. Copy your app's **Client ID** and **Client Secret**.
5. Open the **`tidal-phone`** folder:
   - larp-more-better: inside your larp-more-better folder
   - VODKA: `%LOCALAPPDATA%\tidal-phone`
6. Open **`config.json`** with Notepad and paste the two values between the quotes:
   ```json
   "client_id": "paste your Client ID here",
   "client_secret": "paste your Client Secret here",
   ```
   Save the file.
7. Double-click **`Sign in to TIDAL.cmd`** in the same folder. Your browser opens TIDAL's login page. Sign in and allow access.
   The window says **Signed in** when it worked. (This also works while the game is running.)

That's it. Open the TIDAL app on the phone and your library is there.

> **Keep your Client Secret private.** Don't post your `config.json` anywhere.
> **"Something went wrong" (error 1002) on TIDAL's login page?** The redirect URI or the scopes from step 3 weren't saved. Check them, save again and retry.

---

## Using it

| Controller | Keyboard | Does |
|---|---|---|
| D-pad | Arrow keys | Move |
| A | Enter | Choose |
| B | Backspace / Esc | Back |
| X | | Play / pause |
| Y | | Now Playing |

- **Search with the keyboard:** on the Search page, just start typing. Enter searches, Backspace deletes, Esc stops typing. While you type, your keys go **only** to the phone, not to the game or overlay menus. Shortcuts with Ctrl, Alt or the Windows key still work.
- **Playing a song** starts its track radio, or its album if you choose **Play the album**. Albums, playlists, mixes and artists play from the start.
- **Closing the phone doesn't stop the music.** Closing the game does.

### Settings

All in `config.json` in the `tidal-phone` folder. Save the file and restart the game after a change.

| Setting | Default | What it does |
|---|---|---|
| `pause_for` | `"pause radio missions"` | When TIDAL pauses by itself: `pause` (game paused or loading), `radio` (car radio or headphones), `missions` (story missions and cutscenes). `""` turns it off. |
| `resume_after` | `true` | Play again when the pause is over. `false` stays paused. |
| `pause_when_game_closes` | `true` | Pause TIDAL when the game closes or crashes. |
| `keep_tidal_minimized` | `true` | Keep the TIDAL window from popping over the game when music starts. |
| `scopes` | all five | Remove a scope here if TIDAL won't let you turn it on for your app. |

---

## Troubleshooting

| Problem | Fix |
|---|---|
| **No TIDAL tile on the phone** | Check the files from install step 5. VODKA: check **Mods → VISE** is on. Look in `vise.log` in VISE's folder (`bin` for larp-more-better, `VODKA` for VODKA). |
| **The app says "The TIDAL helper is not running"** | Your antivirus may have blocked `tidal-phone-bridge.exe` (see below). Also check `tidal-phone\bridge.log`. |
| **Music doesn't start** | Open the TIDAL desktop app and make sure it's signed in and can play. |
| **"Connect your TIDAL account" / no library** | Do the [one-time setup](#one-time-setup-connect-your-tidal-account). If you did, run `Sign in to TIDAL.cmd` again. |
| **Error 1002 when signing in** | The redirect URI or scopes weren't saved on developer.tidal.com. |
| **The TIDAL window pops over the game** | Make sure `keep_tidal_minimized` is `true` in `config.json`. |

### Antivirus warnings

The mod's own programs (`tidal-phone-bridge.exe` and `tidal-phone.asi`) are open source and built from the code in this repository. The zip also includes VISE and phone-kit, unchanged from their official releases. None of these files is signed with a paid certificate, so Windows SmartScreen may warn about them. Unblocking the zip before extracting avoids most of that.

When 0.1.0 was released, 4 of the 67 antivirus programs on VirusTotal flagged the zip. All four are automatic "this looks unusual" guesses (generic or AI-based detections), not matches for a known virus:

| Antivirus | What it reacts to |
|---|---|
| ESET-NOD32, DeepInstinct | VISE's files (`xinput1_4.dll`, `vise_core.dll`), exactly as VISE ships them |
| Tamiza | phone-kit's plugin (`phone-kit.asi`), exactly as phone-kit ships it |
| SentinelOne | the zip as a whole (its AI scanner) |

Two parts of the mod are unusual for normal reasons:

- **`tidal-phone-bridge.exe` uses a keyboard hook while you type a search.** That's how your keys reach only the phone and not the game. It's switched on only while the Search page is typing, only while the game is in front, and the keys go straight to the phone. Nothing is recorded or sent anywhere.
- **`xinput1_4.dll` is VISE's loader.** It's how VISE (and with it this mod) starts inside the game, the way many game mod loaders do. Windows has a file with the same name. VISE's copy only goes in the game's folder and doesn't replace the Windows one.

If your antivirus removes one of these files, the mod won't load. The release notes link to the VirusTotal scan of each zip, so you can check them yourself first.

---

## Uninstall

1. Close the game.
2. Double-click **`Uninstall.cmd`** in the `tidal-phone` folder. It removes the mod, VISE and phone-kit files this package installed.
3. Delete the `tidal-phone` folder. Run **`Sign out of TIDAL.cmd`** first if you want to remove your sign-in too.

---

## Privacy

- Your sign-in is stored encrypted for your Windows user in `%LOCALAPPDATA%\tidal-phone\auth.bin` (Windows DPAPI). `Sign out of TIDAL.cmd` deletes it.
- The mod only talks to TIDAL: its login and API servers, and the cover images they point to. No analytics, no telemetry.
- It reads your library, playlists, mixes and search results. It doesn't change anything in your account.

---

## How it works

- **`tidal-phone.asi`** is a [VISE](https://github.com/letilav0/VISE) plugin. It starts the helper with the game, reads the game's state (paused, radio, missions), and passes keyboard input to the phone while you type.
- **The phone app** (`scripts\phone_kit\apps\tidal\`) is a web page drawn on the iFruit phone by [phone-kit](https://github.com/dazacode/phone-kit).
- **`tidal-phone-bridge.exe`** connects the two to TIDAL. It plays through the TIDAL desktop app's own `tidal://` links, controls playback through Windows' media controls, and gets your library and search from the [official TIDAL API](https://developer.tidal.com).

No game files are changed.

---

## Known issues

- Only tested on one PC (NVIDIA, Windows 10) with larp-more-better 0.6.3 and VODKA 0.7.3.
- Pausing for **story missions** isn't confirmed yet (cutscenes are). Pausing for the **headphones** radio is untested.
- Now and then the phone shows **Contacts** instead of the home screen after you close the app.
- A single song plays as its track radio (TIDAL's links can't start just one song).

Please report problems in [Issues](../../issues) with your `bridge.log` and `vise.log`.

---

## Building from source

You need Git Bash, [Rust](https://rustup.rs), Visual Studio 2022 with the C++ tools, and Python 3 (with the `py` launcher).

1. Download the [VISE 0.9.5](https://github.com/letilav0/VISE/releases) Windows runner bundle and extract it to `stage/vise-0.9.5/VISE-Runner-Bundle-0.9.5-windows-x64/`.
2. Download [phone-kit 0.3.0](https://github.com/dazacode/phone-kit/releases) and put its `dazacode.phone-kit` folder in `stage/pk/`.
3. Run `sh package.sh`. It builds `tidal-phone-bridge.exe` and `tidal-phone.asi`, assembles `dist/` (larp-more-better) and `dist-vodka/` (VODKA), and writes both release zips to `release/`.

`sh package.sh --install` copies the build into your larp-more-better folder. Set `LMB='/path/to/your/larp-more-better'` in a `package.local.sh` next to `package.sh` first. `sh package.sh --install-vodka` installs into `%LOCALAPPDATA%`.

| Folder | What's in it |
|---|---|
| `src/bridge/` | The helper (Rust) |
| `src/plugin/` | The VISE plugin (C) |
| `src/app/tidal/` | The phone app (HTML/JS) |
| `src/patches/` | phone-kit's runtime with this mod's small changes |
| `src/package/` | Files that go into the `tidal-phone` folder |

---

## Credits

This mod is built on, and wouldn't exist without:

- **[VISE](https://github.com/letilav0/VISE)** by letilav0: the script extender that loads the mod into the game and lets it read the game's state (MIT, included in the release).
- **[phone-kit](https://github.com/dazacode/phone-kit)** by dazacode: the framework that draws web apps on the in-game phone (MIT OR Apache-2.0, included in the release; its runtime script is changed slightly here).
- **[Luau](https://github.com/luau-lang/luau)** by Roblox: the scripting language inside VISE (MIT, included in the release).
- **[larp-more-better](https://github.com/larp-more-better/larp-more-better)** and **[VODKA](https://github.com/skuza-oss/vodka)** (by skuza): the ports this mod runs on. Both build on **[larp](https://github.com/larpcity/larp)** by LarpCity, the Xbox Series compatibility layer, and its many contributors.
- **[Palmshift](https://github.com/Piixell/Palmshift)** by Piixell: its research into putting screens on the phone and which controls to block, used through phone-kit, and a reference for how the phone should behave when an app closes.
- **[TIDAL Developer Platform](https://developer.tidal.com)** and the [TIDAL API](https://github.com/tidal-music/tidal-sdk-web): the official API for your library and search.
- **Rust crates** in the helper, including [windows-rs](https://github.com/microsoft/windows-rs) (Microsoft), [serde](https://github.com/serde-rs/serde), [ureq](https://github.com/algesten/ureq), [rustls](https://github.com/rustls/rustls), [ring](https://github.com/briansmith/ring), [RustCrypto](https://github.com/RustCrypto) and [base64](https://github.com/marshallpierce/rust-base64). The full list and their licenses are in `tidal-phone\licenses\THIRD-PARTY-LICENSES.txt` in each release.
- **Microsoft Edge WebView2**, which phone-kit uses to draw the phone screen.

---

## License

The code in this repository is [MIT](LICENSE). VISE, phone-kit, Luau and the Rust crates keep their own licenses; all license texts are in each release's `tidal-phone\licenses\` folder.

TIDAL is a trademark of its owner, used here only to say what this mod works with. Grand Theft Auto and GTA VI are trademarks of Take-Two Interactive. This project isn't affiliated with or endorsed by either.
