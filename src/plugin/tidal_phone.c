/* tidal-phone VISE plugin: starts the TIDAL bridge with the game and stops it with the game.
 *
 * The bridge (<game>\tidal-phone\tidal-phone-bridge.exe, <game> being the folder above VISE's)
 * runs with
 *   run --live <game>\tidal-phone\live --pid <game pid>
 * and leaves when the game's process ends (closed or crashed) or when this plugin stops (it sets
 * Local\tidal-phone-<game pid>-bye), pausing TIDAL first.
 * The phone app (phone-kit) and the bridge talk through files in that live folder.
 *
 * Holding the focus: TIDAL brings its window up and takes the focus for every tidal:// link,
 * which tabs out of the game. Before the bridge opens one it sets the event
 * Local\tidal-phone-<game pid>-hold; this plugin, running in the game (the foreground process,
 * the only one Windows lets do it), then calls LockSetForegroundWindow so no other process can
 * take the focus, and keeps the game window topmost so TIDAL's window comes up behind it. It
 * answers on ...-held, and lets go on ...-release, when the game leaves the front (Alt+Tab
 * unlocks by itself) or after HOLD_MAX_MS.
 *
 * Watching the game: on the script tick this plugin reads what the game is doing (its timer,
 * the player's radio, the story mission flag, cutscenes) and keeps it in the shared memory
 * Local\tidal-phone-<game pid>-game (tp_game_t below). The bridge reads it to pause TIDAL while
 * the game is paused, the radio plays or a mission runs. A paused game may stop the script tick
 * altogether: the bridge also takes a heartbeat that stops coming as a pause.
 *
 * Typing a search: the keyboard also drives the game (LMB's bindings), the port and overlays such
 * as the MFG unlocker's menu, which read it on their own (raw input, GetAsyncKeyState, hooks).
 * While the TIDAL app says a search is being typed (phone.emit("tidal.typing", true), every
 * second, arriving as the phone_kit.app event), the bridge's low-level keyboard hook takes the
 * typing keys before anything else in Windows sees them (src/bridge/src/keys.rs; the hook must
 * live outside the game: Windows does not call a low-level hook set by a process that registered
 * raw keyboard input, and the game has). This plugin and the hook share
 * Local\tidal-phone-<pid>-keys (tp_keys_t): we say whether to take keys and until when
 * (GetTickCount64: a stopped script tick lets go by itself), the hook hands back what it took and
 * we pass it to the page. Without the hook, the game's own controls are switched off on every
 * script tick instead, as VISE's console does. It stops when the app says so, when the app closes
 * (phone_kit.to_host {"t":"close"}), or TYPE_HOLD_MS after the app went quiet.
 *
 * Keys for the page: phone-kit's plugin gets keyboard keys from VISE, and VISE hands keys to
 * plugins only from its DX12 overlay's window hook. LMB ships VISE with enable_overlay=false, so
 * no key ever reaches phone-kit. While the TIDAL app is open and the game is in front, this plugin
 * reads the keyboard itself (GetAsyncKeyState on the script tick) and sends each press to
 * phone-kit's web host the way phone-kit's plugin would: phone_kit.to_host {"t":"key",...}. If
 * VISE ever delivers a key to plugins (overlay on), it stops, so keys never arrive twice.
 *
 * Built against the VISE SDK (ABI 1.x), like phone-kit's plugin, whose process start this
 * follows (MIT OR Apache-2.0). */
#define WIN32_LEAN_AND_MEAN
#include <windows.h>
#include <stdio.h>
#include <string.h>

#include <vise.h>

#define HOLD_MAX_MS 40000

/* ---- the game's state for the bridge (layout shared with src/bridge/src/game.rs) ---------- */
#define TP_GAME_MAGIC 0x31475054u /* "TPG1" */
#define TP_RADIO 0x01u            /* the player's own radio, or the radio of the car they are in, is on */
#define TP_MISSION 0x02u          /* the story mission flag (VISE::_IS_MISSION_ACTIVE) */
#define TP_CUTSCENE 0x04u         /* a cutscene plays */
#define TP_TIMER_STOPPED 0x08u    /* the game timer has not moved for a while: paused */
#define TP_MUSIC 0x10u            /* the game's score music (reported, not acted on) */

typedef struct tp_game {
    volatile uint32_t magic;
    volatile uint32_t seq;      /* bumped on every write */
    volatile uint64_t beat_ms;  /* GetTickCount64() at the last script tick */
    volatile uint32_t flags;    /* TP_* */
    volatile uint32_t known;    /* TP_* whose native answered */
    volatile int32_t station;   /* GET_PLAYER_RADIO_STATION_INDEX */
    volatile uint32_t reserved[9];
} tp_game_t;

/* Verified 1.0.2.1 natives (VISE docs/natives-verified-1.0.2.1.md, re-shards, story-flow.md). */
#define N_GET_GAME_TIMER 0x582C0998B0981713ull           /* ->i32 */
#define N_LOCAL_PLAYER_RADIO_IS_ON 0x5B3F2FC4B516FABCull /* ->b */
#define N_PLAYER_RADIO_STATION_INDEX 0x3F95236C1750883Bull /* ->i32 */
#define N_PLAYER_RADIO_IS_ON 0x53342055DCF38688ull       /* b->b */
/* What the radio natives read in 1.0.2.1 (disassembled from game_scarlett_master.exe):
 * - a radio emitter's byte +0x3D7 is its on switch: the game's own radio on/off code checks it;
 * - N_LOCAL_PLAYER_RADIO_IS_ON reads it on the player's own radio (audio manager +0xFA0), not
 *   on a car's: it stays 0 with the car radio playing;
 * - N_PLAYER_RADIO_IS_ON (named _GET_PLAYER_RADIO_STATION_HAS_STARTED in VISE's profile) with
 *   true reads it on the radio the player hears: their own radio when it is on, else the radio
 *   of the vehicle at audio manager +0xF90;
 * - N_PLAYER_RADIO_STATION_INDEX gives the station tuned whether the radio is on or off, and 255
 *   outside a car: it tells "in a car", not "radio on". */
#define N_IS_MISSION_ACTIVE 0x5649534553544F02ull        /* ->b (VISE built-in) */
#define N_IS_CUTSCENE_PLAYING 0x5729033625EDA6F2ull      /* ->b */
#define N_AUDIO_IS_MUSIC_PLAYING 0xB01105C17BA003C5ull   /* ->b */

#define WATCH_EVERY_MS 200u
#define TIMER_STILL_MS 400u

/* ---- typing a search --------------------------------------------------------------------- */
#define TYPE_HOLD_MS 2500u
#define N_DISABLE_CONTROL_ACTION 0xF863094301664992ull /* i32 group, u32 control, b -> */
/* VISE console's list (plugins/vise-console), plus what LMB's bindings.ini puts on letter keys. */
static const char *const TYPE_CONTROLS[] = {
    "INPUT_MOVE_LR", "INPUT_MOVE_UD", "INPUT_MOVE_UP_ONLY", "INPUT_MOVE_DOWN_ONLY",
    "INPUT_MOVE_LEFT_ONLY", "INPUT_MOVE_RIGHT_ONLY", "INPUT_SPRINT", "INPUT_JUMP",
    "INPUT_DUCK", "INPUT_ENTER", "INPUT_VEH_EXIT", "INPUT_VEH_ACCELERATE",
    "INPUT_VEH_BRAKE", "INPUT_VEH_MOVE_LR", "INPUT_VEH_MOVE_UD", "INPUT_VEH_HANDBRAKE",
    "INPUT_VEH_HORN", "INPUT_VEH_ATTACK", "INPUT_VEH_AIM", "INPUT_ATTACK", "INPUT_AIM",
    "INPUT_RELOAD", "INPUT_COVER", "INPUT_MELEE_ATTACK_LIGHT", "INPUT_MELEE_ATTACK_HEAVY",
    "INPUT_PHONE", "INPUT_CELLPHONE_CANCEL", "INPUT_OPEN_WHEEL_MENU", "INPUT_CHARACTER_WHEEL",
    "INPUT_SELECT_WEAPON", "INPUT_NEXT_CAMERA", "INPUT_LOOK_BEHIND", "INPUT_CONTEXT",
    "INPUT_CONTEXT_Y", "INPUT_HUD_SPECIAL", "INPUT_SPECIAL_ABILITY",
    "INPUT_FRONTEND_PAUSE", "INPUT_FRONTEND_PAUSE_ALTERNATE", "INPUT_FRONTEND_UP",
    "INPUT_FRONTEND_DOWN", "INPUT_FRONTEND_LEFT", "INPUT_FRONTEND_RIGHT",
    "INPUT_FRONTEND_ACCEPT", "INPUT_FRONTEND_CANCEL", "INPUT_FRONTEND_X", "INPUT_FRONTEND_Y",
    "INPUT_GAME_MENU_UP", "INPUT_GAME_MENU_DOWN", "INPUT_GAME_MENU_LEFT", "INPUT_GAME_MENU_RIGHT",
    "INPUT_GAME_MENU_ACCEPT", "INPUT_GAME_MENU_CANCEL", "INPUT_GAME_MENU_OPTION",
    "INPUT_GAME_MENU_TAB_LEFT", "INPUT_GAME_MENU_TAB_RIGHT",
    "INPUT_SWITCH_SHOULDER", "INPUT_QUICK_THROW_AIM", "INPUT_DETONATE", "INPUT_SWITCH_CAMERA",
    "INPUT_DIVE", "INPUT_VEH_CAR_ACCELERATE", "INPUT_VEH_CAR_BRAKE", "INPUT_VEH_BOAT_ACCELERATE",
    "INPUT_VEH_BOAT_BRAKE", "INPUT_FRONTEND_SELECT", "INPUT_MAP_POI",
};
#define N_TYPE_CONTROLS (sizeof TYPE_CONTROLS / sizeof TYPE_CONTROLS[0])
typedef void(VISE_CALL *set_capture_fn)(int active);

/* ---- keys for the page ------------------------------------------------------------------- */
#define KEY_REPEAT_DELAY_MS 450u
#define KEY_REPEAT_EVERY_MS 60u

/* ---- keys the bridge's hook took (layout shared with src/bridge/src/keys.rs) -------------- */
#define TP_KEYS_MAGIC 0x314B5054u /* "TPK1" */
#define TP_RING 64u
typedef struct tp_keys {
    volatile uint32_t magic;
    volatile LONG take;         /* 1 while a search is typed */
    volatile LONG64 take_until; /* GetTickCount64() until which that holds */
    volatile LONG head;         /* the hook: keys written */
    volatile LONG tail;         /* we: keys read */
    volatile LONG hook_on;      /* the hook: it is set */
    volatile uint32_t pad;
    volatile uint32_t key[TP_RING]; /* vk | mods << 16 */
} tp_keys_t;

static struct {
    const vise_host_api_v1 *host;
    wchar_t root[MAX_PATH]; /* <game>\tidal-phone */
    HANDLE bye; /* Local\tidal-phone-<pid>-bye: set when we stop, the bridge pauses TIDAL and leaves */
    HANDLE process;
    HANDLE ev_hold, ev_held, ev_release, ev_quit, holder;
    BOOL locked;  /* we hold LockSetForegroundWindow */
    HWND topmost; /* the game window we made topmost */
    HANDLE game_map;
    tp_game_t *game;
    vise_handle_t tick;
    int ticking;
    uint64_t next_watch, timer_moved_at;
    int32_t timer;
    uint32_t logged_flags, logged_known;
    int32_t logged_station;
    int logged_parts;
    int fails_logged;
    vise_handle_t app_sub, to_host_sub;
    int subscribed_app, subscribed_to_host;
    volatile LONG app_open;      /* the TIDAL app is the one open on the phone */
    volatile LONG64 type_until;  /* GetTickCount64() until which the app is typing */
    int typing;                  /* the controls are held (tick thread only) */
    set_capture_fn set_capture;  /* vise_core_set_input_capture, if VISE has it */
    uint32_t type_hash[N_TYPE_CONTROLS];
    uint8_t keys[96];            /* the keys read for the page */
    size_t n_keys;
    uint8_t key_down[256];
    uint64_t key_next[256];      /* when a held key repeats */
    int keys_live, keys_logged, can_emit;
    volatile LONG vise_keys;     /* VISE delivered a key itself: phone-kit has them */
    vise_handle_t key_sub;
    int key_registered;
    HANDLE kb_map;
    tp_keys_t *kb;               /* shared with the bridge's keyboard hook */
} s;

static int game_in_front(HWND *out);

static vise_str_view_t view(const char *text, size_t len)
{
    vise_str_view_t v = {text, len};
    return v;
}

static void say(vise_log_level_t level, const char *fmt, ...)
{
    char buf[512];
    va_list ap;
    int n;
    if (!s.host || !s.host->log)
        return;
    va_start(ap, fmt);
    n = vsnprintf(buf, sizeof buf, fmt, ap);
    va_end(ap);
    if (n < 0)
        return;
    s.host->log(s.host->ctx, level, view(buf, strlen(buf)));
}

/* <this dll's folder>\..\..\tidal-phone: plugins\ -> VISE's folder -> the game folder. */
static int find_root(void)
{
    HMODULE self = NULL;
    wchar_t path[MAX_PATH];
    wchar_t *slash;
    int up;
    if (!GetModuleHandleExW(GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS | GET_MODULE_HANDLE_EX_FLAG_UNCHANGED_REFCOUNT,
                            (LPCWSTR)(void *)&find_root, &self))
        return 0;
    if (!GetModuleFileNameW(self, path, MAX_PATH) || GetLastError() == ERROR_INSUFFICIENT_BUFFER)
        return 0;
    for (up = 0; up < 3; up++) { /* file name, plugins, VISE's folder */
        slash = wcsrchr(path, L'\\');
        if (!slash)
            return 0;
        *slash = 0;
    }
    return swprintf(s.root, MAX_PATH, L"%ls\\tidal-phone", path) > 0;
}

static int start_bridge(void)
{
    wchar_t exe[MAX_PATH], cmd[3 * MAX_PATH + 64];
    STARTUPINFOW si;
    PROCESS_INFORMATION pi;
    wchar_t name[96];

    swprintf(exe, MAX_PATH, L"%ls\\tidal-phone-bridge.exe", s.root);
    if (GetFileAttributesW(exe) == INVALID_FILE_ATTRIBUTES) {
        say(VISE_LOG_ERROR, "[tidal-phone] the bridge is missing: %ls", exe);
        return 0;
    }
    swprintf(cmd, sizeof cmd / sizeof cmd[0], L"\"%ls\" run --live \"%ls\\live\" --pid %lu", exe, s.root,
             (unsigned long)GetCurrentProcessId());

    /* The bridge outlives the game by a moment, to pause TIDAL: it leaves when the game's process
     * ends (closed or crashed) or when we set this (shutdown, reload). */
    swprintf(name, 96, L"Local\\tidal-phone-%lu-bye", (unsigned long)GetCurrentProcessId());
    s.bye = CreateEventW(NULL, TRUE, FALSE, name);
    if (s.bye)
        ResetEvent(s.bye); /* one left set by a bridge still going after a reload */
    ZeroMemory(&si, sizeof si);
    si.cb = sizeof si;
    if (!CreateProcessW(exe, cmd, NULL, NULL, FALSE, CREATE_NO_WINDOW | CREATE_SUSPENDED, NULL, s.root, &si, &pi)) {
        say(VISE_LOG_ERROR, "[tidal-phone] could not start the bridge (error %lu)", GetLastError());
        return 0;
    }
    ResumeThread(pi.hThread);
    CloseHandle(pi.hThread);
    s.process = pi.hProcess;
    say(VISE_LOG_INFO, "[tidal-phone] bridge started (pid %lu)", (unsigned long)pi.dwProcessId);
    return 1;
}

/* ---- watching the game ------------------------------------------------------------------- */

/* Calls a native with n argument cells; 1 with its first return cell, 0 when it did not answer. */
static int call_native(uint64_t hash, const uint64_t *args, uint32_t n, uint64_t *out)
{
    vise_native_ctx_v1 c;
    vise_status_t st;
    uint32_t i;
    ZeroMemory(&c, sizeof c);
    c.size = sizeof c;
    c.arg_count = n;
    for (i = 0; i < n; i++)
        c.args[i] = args[i];
    st = s.host->invoke_native(s.host->ctx, hash, &c);
    if (st != VISE_OK || c.return_count < 1)
        return 0;
    *out = c.returns[0];
    return 1;
}

static int call0(uint64_t hash, uint64_t *out)
{
    return call_native(hash, NULL, 0, out);
}

/* ---- typing a search --------------------------------------------------------------------- */

/* The game's control hashes: joaat of the lower-cased name. */
static uint32_t joaat_lower(const char *text)
{
    uint32_t h = 0;
    for (; *text; text++) {
        unsigned char c = (unsigned char)*text;
        if (c >= 'A' && c <= 'Z')
            c = (unsigned char)(c + 32);
        h += c;
        h += h << 10;
        h ^= h >> 6;
    }
    h += h << 3;
    h ^= h >> 11;
    h += h << 15;
    return h;
}

static int has(vise_str_view_t text, const char *needle)
{
    size_t n = strlen(needle), i;
    if (!text.data || text.len < n)
        return 0;
    for (i = 0; i + n <= text.len; i++)
        if (memcmp(text.data + i, needle, n) == 0)
            return 1;
    return 0;
}

/* phone_kit.app {app, name, v}: what an open phone-kit page sent with phone.emit. */
static void VISE_CALL on_app_event(void *user, vise_str_view_t name, vise_str_view_t payload)
{
    (void)user;
    (void)name;
    if (!has(payload, "\"app\":\"tidal\"") || !has(payload, "\"name\":\"tidal.typing\""))
        return;
    if (has(payload, "\"v\":true") && InterlockedCompareExchange(&s.app_open, 0, 0))
        InterlockedExchange64(&s.type_until, (LONG64)(GetTickCount64() + TYPE_HOLD_MS));
    else
        InterlockedExchange64(&s.type_until, 0);
    if (s.kb && !InterlockedCompareExchange64(&s.type_until, 0, 0))
        InterlockedExchange64(&s.kb->take_until, 0); /* let go at once; taking starts on the tick */
}

/* phone_kit.to_host: what phone-kit's runtime tells its web host; we only look at open and close. */
static void VISE_CALL on_to_host(void *user, vise_str_view_t name, vise_str_view_t payload)
{
    (void)user;
    (void)name;
    if (has(payload, "\"t\":\"open\"")) {
        InterlockedExchange(&s.app_open, has(payload, "\"app\":\"tidal\"") ? 1 : 0);
        InterlockedExchange64(&s.type_until, 0);
    } else if (has(payload, "\"t\":\"close\"")) {
        InterlockedExchange(&s.app_open, 0);
        InterlockedExchange64(&s.type_until, 0);
    }
    if (s.kb && !InterlockedCompareExchange64(&s.type_until, 0, 0)) {
        InterlockedExchange64(&s.kb->take_until, 0);
        InterlockedExchange(&s.kb->take, 0);
    }
}

static void type_tick(void)
{
    uint64_t now = GetTickCount64(), v, args[3];
    uint64_t until = (uint64_t)InterlockedCompareExchange64(&s.type_until, 0, 0);
    size_t i;
    int g, want = InterlockedCompareExchange(&s.app_open, 0, 0) && now < until;
    if (s.kb) {
        InterlockedExchange64(&s.kb->take_until, want ? (LONG64)until : 0);
        InterlockedExchange(&s.kb->take, want);
    }
    if (want != s.typing) {
        s.typing = want;
        if (s.set_capture)
            s.set_capture(want);
        say(VISE_LOG_INFO, want ? "[tidal-phone] typing a search: the keyboard goes to the phone only"
                                : "[tidal-phone] done typing: the keyboard plays the game again");
    }
    if (!want || (s.kb && InterlockedCompareExchange(&s.kb->hook_on, 0, 0)))
        return; /* with the hook, the keys never reach the game: its controls stay free (the pad) */
    for (g = 0; g <= 2; g += 2) {
        for (i = 0; i < N_TYPE_CONTROLS; i++) {
            args[0] = (uint64_t)(uint32_t)g;
            args[1] = s.type_hash[i];
            args[2] = 1;
            call_native(N_DISABLE_CONTROL_ACTION, args, 3, &v);
        }
    }
}

/* ---- keys for the page ------------------------------------------------------------------- */

static void VISE_CALL on_vise_key(void *user, uint32_t vk, int32_t down, uint32_t mods)
{
    (void)user;
    (void)vk;
    (void)down;
    (void)mods;
    InterlockedExchange(&s.vise_keys, 1);
}

static void add_keys(int from, int to)
{
    int vk;
    for (vk = from; vk <= to && s.n_keys < sizeof s.keys; vk++)
        s.keys[s.n_keys++] = (uint8_t)vk;
}

static int key_repeats(uint32_t vk)
{
    return vk == VK_BACK || (vk >= VK_LEFT && vk <= VK_DOWN);
}

/* One press as phone-kit's plugin sends it: {"t":"key","vk":..,"ch":"..","mods":..}. */
static void send_key(uint32_t vk, uint32_t mods)
{
    char msg[160], ch[16] = {0};
    BYTE state[256] = {0};
    WCHAR wide[4] = {0};
    int n;
    if (!(mods & (VISE_KEY_MOD_CTRL | VISE_KEY_MOD_ALT))) {
        if (mods & VISE_KEY_MOD_SHIFT)
            state[VK_SHIFT] = 0x80;
        if (GetKeyState(VK_CAPITAL) & 1)
            state[VK_CAPITAL] = 1;
        n = ToUnicode(vk, MapVirtualKeyW(vk, MAPVK_VK_TO_VSC), state, wide, 3, 0x4 /* keep the keyboard state */);
        if (n == 1 && (wide[0] == '"' || wide[0] == '\\')) {
            ch[0] = '\\';
            ch[1] = (char)wide[0];
        } else if (n == 1 && wide[0] >= 0x20 && wide[0] != 0x7F) {
            WideCharToMultiByte(CP_UTF8, 0, wide, 1, ch, sizeof ch - 1, NULL, NULL);
        }
    }
    snprintf(msg, sizeof msg, "{\"t\":\"key\",\"vk\":%u,\"ch\":\"%s\",\"mods\":%u}", vk, ch, mods);
    s.host->emit_event(s.host->ctx, view("phone_kit.to_host", 17), view(msg, strlen(msg)), VISE_EVENT_EMIT_EXCLUDE_SELF);
}

static void key_tick(void)
{
    uint64_t now;
    uint32_t mods = 0, vk;
    size_t i;
    int down;
    LONG head, tail;
    if (s.kb) {
        /* What the bridge's hook took (it never reaches GetAsyncKeyState below). */
        head = InterlockedCompareExchange(&s.kb->head, 0, 0);
        tail = s.kb->tail;
        while (tail != head) {
            vk = s.kb->key[(uint32_t)tail % TP_RING];
            tail++;
            if (s.can_emit && InterlockedCompareExchange(&s.app_open, 0, 0))
                send_key(vk & 0xFFFFu, vk >> 16);
        }
        InterlockedExchange(&s.kb->tail, tail);
    }
    if (!s.can_emit || !InterlockedCompareExchange(&s.app_open, 0, 0) ||
        InterlockedCompareExchange(&s.vise_keys, 0, 0) || !game_in_front(NULL)) {
        s.keys_live = 0;
        return;
    }
    if (!s.keys_live) {
        /* Keys already down when the app opened (the Enter that opened it) are not presses. */
        for (i = 0; i < s.n_keys; i++)
            s.key_down[s.keys[i]] = (GetAsyncKeyState(s.keys[i]) & 0x8000) != 0;
        s.keys_live = 1;
        if (!s.keys_logged) {
            s.keys_logged = 1;
            say(VISE_LOG_INFO, "[tidal-phone] VISE hands no keys to plugins here (its overlay is off): "
                               "tidal-phone reads the keyboard for the TIDAL app");
        }
        return;
    }
    now = GetTickCount64();
    if (GetAsyncKeyState(VK_SHIFT) & 0x8000)
        mods |= VISE_KEY_MOD_SHIFT;
    if (GetAsyncKeyState(VK_CONTROL) & 0x8000)
        mods |= VISE_KEY_MOD_CTRL;
    if (GetAsyncKeyState(VK_MENU) & 0x8000)
        mods |= VISE_KEY_MOD_ALT;
    for (i = 0; i < s.n_keys; i++) {
        vk = s.keys[i];
        down = (GetAsyncKeyState((int)vk) & 0x8000) != 0;
        if (down && !s.key_down[vk]) {
            send_key(vk, mods);
            s.key_next[vk] = now + KEY_REPEAT_DELAY_MS;
        } else if (down && key_repeats(vk) && now >= s.key_next[vk]) {
            send_key(vk, mods | VISE_KEY_MOD_REPEAT);
            s.key_next[vk] = now + KEY_REPEAT_EVERY_MS;
        }
        s.key_down[vk] = (uint8_t)down;
    }
}

static void start_keys(void)
{
    wchar_t name[96];
    s.n_keys = 0;
    add_keys(VK_BACK, VK_TAB);
    add_keys(VK_RETURN, VK_RETURN);
    add_keys(VK_ESCAPE, VK_ESCAPE);
    add_keys(VK_SPACE, VK_SPACE);
    add_keys(VK_LEFT, VK_DOWN);
    add_keys('0', '9');
    add_keys('A', 'Z');
    add_keys(VK_NUMPAD0, VK_DIVIDE);
    add_keys(VK_OEM_1, VK_OEM_3);
    add_keys(VK_OEM_4, VK_OEM_7);
    add_keys(VK_OEM_102, VK_OEM_102);
    s.can_emit = s.host->emit_event != NULL;
    swprintf(name, 96, L"Local\\tidal-phone-%lu-keys", (unsigned long)GetCurrentProcessId());
    s.kb_map = CreateFileMappingW(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, sizeof(tp_keys_t), name);
    if (s.kb_map)
        s.kb = (tp_keys_t *)MapViewOfFile(s.kb_map, FILE_MAP_WRITE, 0, 0, sizeof(tp_keys_t));
    if (s.kb) {
        ZeroMemory((void *)s.kb, sizeof(tp_keys_t));
        s.kb->magic = TP_KEYS_MAGIC;
    } else {
        say(VISE_LOG_WARN, "[tidal-phone] no keyboard sharing with the bridge (error %lu): typing a search holds "
                           "the game's controls instead", GetLastError());
    }
    if (s.host->register_key && s.host->register_key(s.host->ctx, on_vise_key, NULL, &s.key_sub) == VISE_OK)
        s.key_registered = 1;
}

static void stop_keys(void)
{
    if (s.key_registered && s.host->unregister_key)
        s.host->unregister_key(s.host->ctx, s.key_sub);
    s.key_registered = 0;
    s.can_emit = 0;
    if (s.kb) {
        InterlockedExchange(&s.kb->take, 0);
        InterlockedExchange64(&s.kb->take_until, 0);
        s.kb->magic = 0;
        UnmapViewOfFile((void *)s.kb);
        s.kb = NULL;
    }
    if (s.kb_map) {
        CloseHandle(s.kb_map);
        s.kb_map = NULL;
    }
}

static void start_typing(void)
{
    HMODULE core = GetModuleHandleW(L"vise_core.dll");
    size_t i;
    for (i = 0; i < N_TYPE_CONTROLS; i++)
        s.type_hash[i] = joaat_lower(TYPE_CONTROLS[i]);
    if (core)
        s.set_capture = (set_capture_fn)(void (*)(void))GetProcAddress(core, "vise_core_set_input_capture");
    if (!s.host->subscribe_event) {
        say(VISE_LOG_WARN, "[tidal-phone] VISE has no events: typing a search leaves the game's controls on");
        return;
    }
    s.subscribed_app =
        s.host->subscribe_event(s.host->ctx, view("phone_kit.app", 13), on_app_event, NULL, &s.app_sub) == VISE_OK;
    s.subscribed_to_host = s.host->subscribe_event(s.host->ctx, view("phone_kit.to_host", 17), on_to_host, NULL,
                                                   &s.to_host_sub) == VISE_OK;
    say(VISE_LOG_INFO, "[tidal-phone] typing a search holds the game's controls (events %s, input capture %s)",
        s.subscribed_app && s.subscribed_to_host ? "on" : "off", s.set_capture ? "on" : "off");
}

static void stop_typing(void)
{
    if (s.subscribed_app && s.host->unsubscribe_event)
        s.host->unsubscribe_event(s.host->ctx, s.app_sub);
    if (s.subscribed_to_host && s.host->unsubscribe_event)
        s.host->unsubscribe_event(s.host->ctx, s.to_host_sub);
    s.subscribed_app = s.subscribed_to_host = 0;
    InterlockedExchange(&s.app_open, 0);
    InterlockedExchange64(&s.type_until, 0);
    if (s.typing && s.set_capture)
        s.set_capture(0);
    s.typing = 0;
}

static void VISE_CALL watch_tick(void *user, double dt)
{
    uint64_t now = GetTickCount64(), v, yes = 1;
    uint32_t flags, known;
    int32_t station;
    int own = -1, heard = -1, parts; /* -1: did not answer */
    (void)user;
    (void)dt;
    key_tick();  /* every tick, so short presses are not missed */
    type_tick(); /* every tick: the game reads its controls every frame */
    if (!s.game)
        return;
    s.game->beat_ms = now;
    if (now < s.next_watch)
        return;
    s.next_watch = now + WATCH_EVERY_MS;

    flags = 0;
    known = 0;
    station = -1;
    if (call0(N_GET_GAME_TIMER, &v)) {
        int32_t t = (int32_t)(uint32_t)v;
        known |= TP_TIMER_STOPPED;
        if (t != s.timer || !s.timer_moved_at) {
            s.timer = t;
            s.timer_moved_at = now;
        } else if (now - s.timer_moved_at >= TIMER_STILL_MS) {
            flags |= TP_TIMER_STOPPED;
        }
    }
    /* The radio: the player's own radio is on, or they sit in a car whose radio is on (the radio
     * of a car they left can play on, out of earshot; the station index says 255 then). */
    if (call0(N_LOCAL_PLAYER_RADIO_IS_ON, &v))
        own = (v & 0xFF) != 0;
    if (call_native(N_PLAYER_RADIO_IS_ON, &yes, 1, &v))
        heard = (v & 0xFF) != 0;
    if (call0(N_PLAYER_RADIO_STATION_INDEX, &v))
        station = (int32_t)(uint32_t)v;
    if (own >= 0 || heard >= 0)
        known |= TP_RADIO;
    if (own == 1 || (heard == 1 && (station == -1 || (station >= 0 && station < 255))))
        flags |= TP_RADIO;
    parts = (own + 1) * 3 + (heard + 1);
    if (call0(N_IS_MISSION_ACTIVE, &v)) {
        known |= TP_MISSION;
        if (v & 0xFF)
            flags |= TP_MISSION;
    }
    if (call0(N_IS_CUTSCENE_PLAYING, &v)) {
        known |= TP_CUTSCENE;
        if (v & 0xFF)
            flags |= TP_CUTSCENE;
    }
    if (call0(N_AUDIO_IS_MUSIC_PLAYING, &v)) {
        known |= TP_MUSIC;
        if (v & 0xFF)
            flags |= TP_MUSIC;
    }
    s.game->flags = flags;
    s.game->known = known;
    s.game->station = station;
    s.game->seq = s.game->seq + 1;

    /* What the game reports, in vise.log, whenever it changes. */
    if (flags != s.logged_flags || known != s.logged_known || station != s.logged_station ||
        parts != s.logged_parts) {
        say(VISE_LOG_INFO,
            "[tidal-phone] game: radio=%d (own radio %d, heard radio on %d, station %d) mission=%d cutscene=%d "
            "score music=%d timer stopped=%d (answered 0x%02X)",
            (flags & TP_RADIO) != 0, own, heard, station, (flags & TP_MISSION) != 0, (flags & TP_CUTSCENE) != 0,
            (flags & TP_MUSIC) != 0, (flags & TP_TIMER_STOPPED) != 0, known);
        s.logged_flags = flags;
        s.logged_known = known;
        s.logged_station = station;
        s.logged_parts = parts;
    }
}

static void start_watch(void)
{
    wchar_t name[96];
    int32_t have_tick = 0, have_natives = 0;
    if (s.host->query_capability) {
        s.host->query_capability(s.host->ctx, view("script_tick", 11), &have_tick);
        s.host->query_capability(s.host->ctx, view("natives", 7), &have_natives);
    }
    swprintf(name, 96, L"Local\\tidal-phone-%lu-game", (unsigned long)GetCurrentProcessId());
    s.game_map = CreateFileMappingW(INVALID_HANDLE_VALUE, NULL, PAGE_READWRITE, 0, sizeof(tp_game_t), name);
    if (s.game_map)
        s.game = (tp_game_t *)MapViewOfFile(s.game_map, FILE_MAP_WRITE, 0, 0, sizeof(tp_game_t));
    if (!s.game) {
        say(VISE_LOG_WARN, "[tidal-phone] game watching is off (error %lu)", GetLastError());
        return;
    }
    ZeroMemory((void *)s.game, sizeof(tp_game_t));
    s.game->magic = TP_GAME_MAGIC;
    s.logged_station = -2;
    s.logged_parts = -1;
    s.logged_known = 0xFFFFFFFFu;
    if (s.host->register_tick && s.host->invoke_native &&
        s.host->register_tick(s.host->ctx, watch_tick, NULL, &s.tick) == VISE_OK) {
        s.ticking = 1;
        say(VISE_LOG_INFO, "[tidal-phone] watching the game (script tick %s, natives %s)", have_tick ? "live" : "not yet",
            have_natives ? "live" : "not yet");
    } else {
        say(VISE_LOG_WARN, "[tidal-phone] game watching is off: no script tick");
    }
}

static void stop_watch(void)
{
    if (s.ticking) {
        s.host->unregister_tick(s.host->ctx, s.tick);
        s.ticking = 0;
    }
    if (s.game) {
        s.game->magic = 0; /* the bridge stops acting on it */
        UnmapViewOfFile((void *)s.game);
        s.game = NULL;
    }
    if (s.game_map) {
        CloseHandle(s.game_map);
        s.game_map = NULL;
    }
}

/* ---- holding the focus while TIDAL takes a link ---------------------------------------- */

static int game_in_front(HWND *out)
{
    HWND fg = GetForegroundWindow();
    DWORD pid = 0;
    if (!fg)
        return 0;
    GetWindowThreadProcessId(fg, &pid);
    if (pid != GetCurrentProcessId())
        return 0;
    if (out)
        *out = fg;
    return 1;
}

static void hold_focus(void)
{
    HWND game;
    if (!game_in_front(&game)) {
        say(VISE_LOG_INFO, "[tidal-phone] the game is not in front; not holding the focus");
        return;
    }
    /* Asked again on every hold: Windows drops the lock by itself when Alt is pressed. Fails while
     * we still hold it, so a failure only counts when we had none. */
    if (LockSetForegroundWindow(LSFW_LOCK))
        s.locked = TRUE;
    else if (!s.locked)
        say(VISE_LOG_WARN, "[tidal-phone] could not lock the focus (error %lu)", GetLastError());
    if (!s.topmost && !(GetWindowLongW(game, GWL_EXSTYLE) & WS_EX_TOPMOST)) {
        if (SetWindowPos(game, HWND_TOPMOST, 0, 0, 0, 0,
                         SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS))
            s.topmost = game;
    }
    say(VISE_LOG_INFO, "[tidal-phone] holding the focus for TIDAL (locked=%d, on top=%d)", s.locked ? 1 : 0,
        s.topmost ? 1 : 0);
}

static void let_go(const char *why)
{
    if (!s.locked && !s.topmost)
        return;
    if (s.locked) {
        LockSetForegroundWindow(LSFW_UNLOCK); /* fails harmlessly if Windows already unlocked it */
        s.locked = FALSE;
    }
    if (s.topmost) {
        if (IsWindow(s.topmost))
            SetWindowPos(s.topmost, HWND_NOTOPMOST, 0, 0, 0, 0,
                         SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS);
        s.topmost = NULL;
    }
    say(VISE_LOG_INFO, "[tidal-phone] let go of the focus (%s)", why);
}

static DWORD WINAPI holder(LPVOID unused)
{
    HANDLE idle[2];
    HANDLE busy[3];
    DWORD w, started;
    (void)unused;
    idle[0] = s.ev_quit;
    idle[1] = s.ev_hold;
    busy[0] = s.ev_quit;
    busy[1] = s.ev_hold;
    busy[2] = s.ev_release;
    for (;;) {
        if (WaitForMultipleObjects(2, idle, FALSE, INFINITE) != WAIT_OBJECT_0 + 1)
            break;
        hold_focus();
        SetEvent(s.ev_held);
        started = GetTickCount();
        for (;;) {
            w = WaitForMultipleObjects(3, busy, FALSE, 100);
            if (w == WAIT_OBJECT_0 + 1) { /* another link: hold on longer */
                hold_focus();
                SetEvent(s.ev_held);
                started = GetTickCount();
                continue;
            }
            if (w == WAIT_OBJECT_0) {
                let_go("plugin stopping");
                return 0;
            }
            if (w == WAIT_OBJECT_0 + 2) {
                let_go("TIDAL is down");
                break;
            }
            if (!game_in_front(NULL)) {
                let_go("the game left the front");
                break;
            }
            if (GetTickCount() - started > HOLD_MAX_MS) {
                let_go("time limit");
                break;
            }
        }
    }
    let_go("plugin stopping");
    return 0;
}

static void start_holder(void)
{
    wchar_t name[96];
    DWORD pid = GetCurrentProcessId();
    swprintf(name, 96, L"Local\\tidal-phone-%lu-hold", (unsigned long)pid);
    s.ev_hold = CreateEventW(NULL, FALSE, FALSE, name);
    swprintf(name, 96, L"Local\\tidal-phone-%lu-held", (unsigned long)pid);
    s.ev_held = CreateEventW(NULL, FALSE, FALSE, name);
    swprintf(name, 96, L"Local\\tidal-phone-%lu-release", (unsigned long)pid);
    s.ev_release = CreateEventW(NULL, FALSE, FALSE, name);
    s.ev_quit = CreateEventW(NULL, TRUE, FALSE, NULL);
    if (!s.ev_hold || !s.ev_held || !s.ev_release || !s.ev_quit) {
        say(VISE_LOG_WARN, "[tidal-phone] focus holding is off (error %lu)", GetLastError());
        return;
    }
    s.holder = CreateThread(NULL, 0, holder, NULL, 0, NULL);
    if (!s.holder)
        say(VISE_LOG_WARN, "[tidal-phone] focus holding is off (error %lu)", GetLastError());
}

static void stop_holder(void)
{
    if (s.holder) {
        SetEvent(s.ev_quit);
        if (WaitForSingleObject(s.holder, 2000) != WAIT_OBJECT_0)
            say(VISE_LOG_WARN, "[tidal-phone] the focus holder did not stop");
        CloseHandle(s.holder);
        s.holder = NULL;
    }
    if (s.ev_hold) CloseHandle(s.ev_hold);
    if (s.ev_held) CloseHandle(s.ev_held);
    if (s.ev_release) CloseHandle(s.ev_release);
    if (s.ev_quit) CloseHandle(s.ev_quit);
    s.ev_hold = s.ev_held = s.ev_release = s.ev_quit = NULL;
}

VISE_PLUGIN_ENTRY(const vise_host_api_v1 *host, vise_plugin_info_v1 *info)
{
    if (!vise_host_compatible(host) || !info)
        return VISE_ERR_ABI_MISMATCH;
    if (s.host)
        return VISE_ERR_ALREADY_REGISTERED;
    s.host = host;
    if (!find_root()) {
        say(VISE_LOG_ERROR, "[tidal-phone] cannot find its own folder");
        s.host = NULL;
        return VISE_ERR_INVALID_ARG;
    }
    start_holder(); /* before the bridge, so its events exist when the bridge looks for them */
    start_typing(); /* before the tick that uses it */
    start_keys();
    start_watch();
    start_bridge();
    *info = (vise_plugin_info_v1){
        sizeof(*info), VISE_ABI_MAJOR, VISE_ABI_MINOR,
        view("tidal-phone", 11), view("0.1.0", 5), view("tidal-phone", 11)
    };
    return VISE_OK;
}

VISE_PLUGIN_SHUTDOWN(const vise_host_api_v1 *host)
{
    if (!s.host || host != s.host)
        return;
    stop_watch();
    stop_keys();
    stop_typing();
    stop_holder();
    if (s.process) {
        /* The bridge pauses TIDAL and leaves (it would also when the game's process ends); only one
         * that does not is ended here. */
        if (s.bye)
            SetEvent(s.bye);
        if (WaitForSingleObject(s.process, 3000) != WAIT_OBJECT_0)
            TerminateProcess(s.process, 0);
        CloseHandle(s.process);
        s.process = NULL;
    }
    if (s.bye) {
        CloseHandle(s.bye);
        s.bye = NULL;
    }
    say(VISE_LOG_INFO, "[tidal-phone] stopped");
    s.host = NULL;
}
