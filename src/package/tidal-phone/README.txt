TIDAL on the GTA VI phone (larp-more-better or VODKA)
=====================================================
Full guide, updates and help: https://github.com/Chrs2324/tidal-phone
Unofficial fan project, not affiliated with TIDAL, Rockstar Games or Take-Two Interactive.

A "TIDAL" app on the iFruit phone's home screen. Open the phone, pick the TIDAL tile:

  - Now Playing: cover, title, artist, progress, play/pause, previous, next, shuffle, repeat
  - Your library: Playlists, My Mixes, Albums, Artists, Tracks
  - Search: pick letters with the d-pad, or just type on the PC keyboard (Enter searches,
    Backspace deletes, Esc stops typing). While you type, your keys only go to the phone:
    not to the game, the port or overlay menus (the MFG unlocker's, ReShade's...), until the
    search is sent or you leave the Search page. Shortcuts with Ctrl, Alt or the Windows key,
    the lock keys, Print Screen and the volume/media keys still work. (The TIDAL bridge holds
    the keys: tidal-phone\bridge.log says "keys: typing a search..." when it does.)

Pad / keys while the app is open:
  D-pad or arrow keys   move          A / Enter          choose
  B / Backspace / Esc   back          X                  play / pause
  Y                     Now Playing

The music plays in the TIDAL desktop app on this PC, signed in to your own account (full
tracks, your quality setting). The phone starts albums, playlists, mixes and artists in it
through TIDAL's own "tidal://...?play=true" links, and runs the buttons through Windows'
media controls. Closing the phone does not stop the music.
A single song starts its track radio (it begins with that song), or its album if you pick
"Play the album".

TIDAL pauses by itself while the game is paused (or loading), while the game's radio plays
(a car radio or headphones), and during a story mission or a cutscene. It plays again when
that is over, if it was the mod that paused it; start it from the phone in between and the
mod leaves it alone until the next pause. In config.json:
  "pause_for": "pause radio missions"   any of the three words; "" turns this off
  "resume_after": true                  false = stay paused afterwards

TIDAL also pauses when you close the game (or it crashes), so the music doesn't play on
without it. In config.json: "pause_when_game_closes": false keeps it playing.


INSTALLING (with the game closed)
---------------------------------
You need the TIDAL desktop app for Windows, signed in to your TIDAL account (a subscription
plays full tracks).
  larp-more-better: extract the larp-more-better package into the LMB folder (the one with
      bin\larp.exe). Its bin\ folder merges with yours; tidal-phone\ lands next to it.
  VODKA: extract the VODKA package into the folder that holds your VODKA folder (normally
      %LOCALAPPDATA%: type it into Explorer's address bar). Its VODKA\ folder merges with
      yours (the one with vodka.exe); tidal-phone\ lands next to it. In the VODKA launcher,
      Mods -> VISE then lists VISE with the tidal-phone and phone-kit plugins.
Then start the game, take out the phone and pick the TIDAL tile. For your library and search,
do the one-time setup below.


ONE-TIME SETUP: connect your TIDAL account (needed for the library and search)
---------------------------------------------------------------------------------
Play/pause/skip and Now Playing work without this.

1. Go to https://developer.tidal.com and log in with your TIDAL account.
2. Open the Dashboard and create an app (any name, e.g. "GTA phone").
3. In the app's settings add this Redirect URI exactly, and save:
       http://localhost:47823/callback
   Also enable these scopes for the app, and save:
       user.read, collection.read, playlists.read, search.read, recommendations.read
   If TIDAL's login page later says "Something went wrong" with code 1002, one of these two
   is missing or not saved. If a scope can't be enabled for your app, remove it from
   "scopes" in config.json instead (without recommendations.read there are no My Mixes;
   without collection.read no library; search still works with the Client Secret set).
4. Copy its Client ID and Client Secret into config.json in this folder, e.g.
       "client_id": "abc123...",
       "client_secret": "xyz789...",
5. Double-click "Sign in to TIDAL.cmd". TIDAL's login page opens in your browser; sign in.
   The window says "Signed in" when it worked. This works while the game runs, too.

The sign-in is stored encrypted for your Windows user in
%LOCALAPPDATA%\tidal-phone\auth.bin. "Sign out of TIDAL.cmd" removes it.


Files
-----
  tidal-phone\                    this folder: the bridge, config.json, logs (bridge.log).
                                  It sits next to VISE's folder. (With VODKA it is
                                  %LOCALAPPDATA%\tidal-phone, where the sign-in is kept too.)
  In VISE's folder (bin\ in larp-more-better, the VODKA folder itself in VODKA):
  plugins\tidal-phone.asi         starts the bridge with the game; it pauses TIDAL and leaves
                                  when the game closes
  scripts\phone_kit\apps\tidal\   the phone app (HTML/JS)
  and the frameworks it runs on:
    VISE 0.9.5 (letilav0/VISE, MIT): xinput1_4.dll, vise_core.dll, vise.ini, profiles\,
        plugins\vise-luau.asi, scripts\lib\
        (vise.ini keeps VISE's overlay off: this mod doesn't need it)
    phone-kit 0.3.0 (dazacode/phone-kit, MIT OR Apache-2.0): plugins\phone-kit.asi,
        plugins\PhoneKit\, scripts\phone_kit_runtime.luau, scripts\phone_kit\sdk\
        (the runtime has a small tidal-phone patch: X and the bumpers are kept from the
        phone while an app is open, and it logs which screen the phone shows)
  To remove everything: run "Uninstall.cmd" in this folder (with the game closed).


If something does not work
--------------------------
  No TIDAL tile on the phone  -> vise.log (VISE) and phone_kit_host.log in VISE's folder;
      with VODKA, check that Mods -> VISE is switched on in the launcher
  Tile there, app says the helper is not running -> tidal-phone\bridge.log
  TIDAL window pops over the game when starting music -> config.json
      "keep_tidal_minimized": true (the default) pushes it back down
  Library says sign in again -> run "Sign in to TIDAL.cmd" again
  App says the TIDAL helper is not running, or your antivirus warns about
      tidal-phone-bridge.exe -> it uses a keyboard hook only while you type a search, so
      your keys reach the phone and not the game; nothing is recorded or sent anywhere.
      The source code is on GitHub. Restore the file / allow it in your antivirus.
  Licenses of everything in this package: the licenses\ folder.
