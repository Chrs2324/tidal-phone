#!/bin/sh
# Builds the bridge and the plugin and assembles two packages with the same files:
#   dist/        larp-more-better: bin\ (VISE's folder) and tidal-phone\, extracted into the LMB folder
#   dist-vodka/  VODKA: VODKA\ (VISE's folder: the one with vodka.exe) and tidal-phone\, extracted
#                into the folder that holds VODKA's (normally %LOCALAPPDATA%)
# phone-kit looks for an app's files in the folder that holds VISE's folder ({mods}), and so does
# the plugin, so tidal-phone\ always sits next to VISE's folder.
#   sh package.sh                  build + assemble both
#   sh package.sh --install        also copy dist/ into the LMB folder (game closed)
#   sh package.sh --install-vodka  also copy dist-vodka/ next to VODKA's folder (VODKA closed)
# Installing replaces files that differ, except tidal-phone\config.json (the user's settings).
# Needs Git Bash, Rust (cargo) and Visual Studio's C++ tools. Where your LMB folder is goes in
# package.local.sh (not part of the repo), e.g.  LMB='/d/games/larp-more-better'
set -e
cd "$(dirname "$0")"
LMB=''
VODKA_PARENT="$(cygpath -u "$LOCALAPPDATA")"
[ -f package.local.sh ] && . ./package.local.sh
VISE=stage/vise-0.9.5/VISE-Runner-Bundle-0.9.5-windows-x64
PK=stage/pk/dazacode.phone-kit

# The bridge keeps no paths from this PC: the compiler writes source paths into panic messages,
# so the cargo folder (in the user's profile) and this folder get neutral names.
CARGO_DIR="$(cygpath -w "${CARGO_HOME:-$USERPROFILE/.cargo}")"
export RUSTFLAGS="--remap-path-prefix=$CARGO_DIR=cargo --remap-path-prefix=$(cygpath -w "$PWD")=tidal-phone"
( cd src/bridge && cargo build --release 2>&1 | tail -1 )
cmd //c "$(cygpath -w "$PWD/src/plugin/build.cmd")" >/dev/null

# assemble <out dir> <VISE's folder name> <game exe> <uninstall note>
assemble() {
  out=$1 v=$2 exe=$3 note=$4
  rm -rf "$out" && mkdir -p "$out/$v/plugins" "$out/$v/scripts/phone_kit/apps" "$out/tidal-phone"
  # VISE: the proxy, the core, its build profiles, the Luau runtime and the script library.
  cp "$VISE/xinput1_4.dll" "$VISE/vise_core.dll" "$out/$v/"
  cp -r "$VISE/profiles" "$out/$v/"
  cp "$VISE/plugins/vise-luau.asi" "$out/$v/plugins/"
  cp -r "$VISE/scripts/lib" "$out/$v/scripts/"
  # Overlay off: the plugin reads the keyboard itself, and VISE stays out of the game's Present.
  printf '[vise]\r\ntick_hz = 60\r\ngame_tick = frame\r\nlog_level = info\r\nenable_luau_watch = true\r\nenable_overlay = false\r\n' > "$out/$v/vise.ini"
  # phone-kit
  cp "$PK/plugins/phone-kit.asi" "$out/$v/plugins/"
  cp -r "$PK/plugins/PhoneKit" "$out/$v/plugins/"
  # phone-kit 0.3.0 runtime with the tidal-phone patch (X/bumpers blocked, overlay claim, phone-state log)
  cp src/patches/phone_kit_runtime.luau "$out/$v/scripts/"
  cp -r "$PK/scripts/phone_kit/sdk" "$out/$v/scripts/phone_kit/"
  # tidal-phone
  cp src/plugin/out/tidal-phone.asi "$out/$v/plugins/"
  cp -r src/app/tidal "$out/$v/scripts/phone_kit/apps/"
  cp src/bridge/target/release/tidal-phone-bridge.exe "$out/tidal-phone/"
  cp src/package/tidal-phone/* "$out/tidal-phone/"
  # Licenses: this mod's, the bundled frameworks' and the Rust crates built into the bridge.
  mkdir -p "$out/tidal-phone/licenses"
  cp LICENSE "$out/tidal-phone/licenses/tidal-phone-LICENSE.txt"
  cp "$VISE/licenses/VISE.txt" "$VISE/licenses/Luau.txt" "$VISE/licenses/vicehook.txt" "$out/tidal-phone/licenses/"
  cp "$PK/LICENSE-MIT" "$out/tidal-phone/licenses/phone-kit-LICENSE-MIT.txt"
  cp "$PK/NOTICE.md" "$out/tidal-phone/licenses/phone-kit-NOTICE.md"
  cp "$TPL" "$out/tidal-phone/licenses/THIRD-PARTY-LICENSES.txt"
  printf '%s\r\n' \
    'Licenses of everything in this package' \
    '' \
    '  tidal-phone-LICENSE.txt      tidal-phone itself (MIT)' \
    '  VISE.txt, vicehook.txt       VISE (letilav0/VISE), MIT: xinput1_4.dll, vise_core.dll, vise-luau.asi, profiles, scripts\lib' \
    '  Luau.txt                     Luau (Roblox), MIT: built into VISE' \
    '  phone-kit-LICENSE-MIT.txt    phone-kit (dazacode/phone-kit), MIT OR Apache-2.0, used here under MIT:' \
    '  phone-kit-NOTICE.md            phone-kit.asi, PhoneKit\phone-kit-host.exe, scripts\phone_kit\sdk and' \
    '                                 scripts\phone_kit_runtime.luau (changed by tidal-phone: X and the bumpers' \
    '                                 are kept from the game while an app is open, the d-pad is given back' \
    '                                 within a second of closing, and it logs which screen the phone shows)' \
    '  THIRD-PARTY-LICENSES.txt     the Rust crates built into tidal-phone-bridge.exe' \
    > "$out/tidal-phone/licenses/README.txt"

  # Uninstall.cmd: removes exactly what this package put in VISE's folder (files, then the
  # folders it made, when empty).
  {
    printf '@echo off\r\nrem Removes the TIDAL phone mod and the VISE / phone-kit files it installed. Game closed.\r\n'
    printf 'tasklist /fi "imagename eq %s" | find /i "%s" >nul && (echo Close the game first. & pause & exit /b 1)\r\n' "$exe" "$exe"
    printf 'cd /d "%%~dp0.."\r\n'
    printf 'if not exist "%s\\%s" (echo %s is not next to this folder: nothing removed. & pause & exit /b 1)\r\n' "$v" "$exe" "$v\\$exe"
    ( cd "$out" && find "$v" -type f | sort ) | sed 's#/#\\#g; s#^#del /q "#; s#$#" 2>nul#' | sed 's/$/\r/'
    printf 'del /q "%s\\vise.log" "%s\\phone_kit_host.log" 2>nul\r\n' "$v" "$v"
    printf 'rmdir /s /q "%s\\scripts\\phone_kit\\frames" 2>nul\r\n' "$v"
    ( cd "$out" && find "$v" -mindepth 1 -type d | sort -r ) | sed 's#/#\\#g; s#^#rmdir "#; s#$#" 2>nul#' | sed 's/$/\r/'
    printf 'echo Removed. You can now delete the tidal-phone folder.%s\r\npause\r\n' "$note"
  } > "$out/tidal-phone/Uninstall.cmd"

  ( cd "$out" && find . -type f | sort > tidal-phone/files.txt )
  echo "$out/ ready: $(find "$out" -type f | wc -l) files"
}

VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' src/bridge/Cargo.toml | head -1)"
TPL="$(mktemp)"
py -I src/tools/third_party_licenses.py src/bridge/Cargo.toml > "$TPL"
assemble dist bin larp.exe ""
assemble dist-vodka VODKA vodka.exe " It also holds your TIDAL sign-in."
rm -f "$TPL"

# The release zips: each extracts straight into the folder that holds VISE's folder.
rm -rf release && mkdir release
py -I - "$VERSION" <<'PY'
import os, sys, zipfile
v = sys.argv[1]
for src, name in (("dist", "larp-more-better"), ("dist-vodka", "vodka")):
    out = f"release/tidal-phone-v{v}-{name}.zip"
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
        for root, dirs, files in os.walk(src):
            dirs.sort()
            for f in sorted(files):
                p = os.path.join(root, f)
                z.write(p, os.path.relpath(p, src).replace(os.sep, "/"))
    print(f"{out}: {len(z.namelist())} files, {os.path.getsize(out) // 1024} KB")
PY

# install <package dir> <destination> <game exe>
install() {
  src=$1 dest=$2 exe=$3
  tasklist //fi "imagename eq $exe" | grep -qi "$exe" && { echo "close the game first ($exe is running)"; exit 1; }
  ( cd "$src" && find . -type f ) | while read -r f; do
    if [ -e "$dest/$f" ] && ! cmp -s "$src/$f" "$dest/$f"; then
      case "$f" in
        ./tidal-phone/config.json) continue ;;  # keep the user's settings
      esac
      echo "differs, updating: $f"
    fi
  done
  ( cd "$src" && tar cf - --exclude=./tidal-phone/config.json . ) | ( cd "$dest" && tar xf - )
  [ -e "$dest/tidal-phone/config.json" ] || cp "$src/tidal-phone/config.json" "$dest/tidal-phone/"
  echo "installed into $dest"
}

case "$1" in
  --install)
    [ -n "$LMB" ] && [ -f "$LMB/bin/larp.exe" ] || { echo "set LMB in package.local.sh (the folder with bin\\larp.exe)"; exit 1; }
    install dist "$LMB" larp.exe ;;
  --install-vodka)
    [ -f "$VODKA_PARENT/VODKA/vodka.exe" ] || { echo "no VODKA\\vodka.exe in $VODKA_PARENT"; exit 1; }
    install dist-vodka "$VODKA_PARENT" vodka.exe ;;
esac
