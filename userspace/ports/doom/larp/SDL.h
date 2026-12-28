/* Crispy Doom'un kullandığı SDL2, SDL_mixer ve SDL_net işlevlerinin Larp
 * karşılığı. SDL'nin kendisi değildir: yalnızca oyunun çağırdığı adları ve
 * türleri, <larp/pencere.h> üzerinde (larp_sdl.c) sağlar. */
#ifndef LARP_SDL_H
#define LARP_SDL_H

#include <larp/pencere.h>
#include <stdarg.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>

typedef uint8_t Uint8;
typedef uint16_t Uint16;
typedef int16_t Sint16;
typedef uint32_t Uint32;
typedef int32_t Sint32;
typedef uint64_t Uint64;

/* ───── Sürüm, başlatma ───── */

typedef struct {
    Uint8 major, minor, patch;
} SDL_version;

#define SDL_VERSION_ATLEAST(x, y, z) 1
void SDL_GetVersion(SDL_version *v);
const char *SDL_GetPlatform(void);

#define SDL_INIT_TIMER 0x01u
#define SDL_INIT_AUDIO 0x10u
#define SDL_INIT_VIDEO 0x20u

int SDL_Init(Uint32 flags);
void SDL_Quit(void);
void SDL_QuitSubSystem(Uint32 flags);
const char *SDL_GetError(void);

#define SDL_HINT_NO_SIGNAL_HANDLERS ""
#define SDL_HINT_WINDOWS_DISABLE_THREAD_NAMING ""
#define SDL_SetHint(name, value) ((void) 0)

#define SDL_MESSAGEBOX_ERROR 0x10
int SDL_ShowSimpleMessageBox(Uint32 flags, const char *title, const char *message, void *window);

/* "$HOME/.config/doom/"; SDL_free ile bırakılır */
char *SDL_GetPrefPath(const char *org, const char *app);
#define SDL_free free
#define SDL_qsort qsort

/* ───── Bayt sırası (Larp her zaman küçük sonlu) ───── */

#define SDL_LIL_ENDIAN 1234
#define SDL_BIG_ENDIAN 4321
#define SDL_BYTEORDER SDL_LIL_ENDIAN
#define SDL_SwapLE16(x) ((Uint16) (x))
#define SDL_SwapLE32(x) ((Uint32) (x))
#define SDL_SwapBE16(x) __builtin_bswap16(x)
#define SDL_SwapBE32(x) __builtin_bswap32(x)

/* ───── Zaman ───── */

Uint32 SDL_GetTicks(void);
Uint64 SDL_GetPerformanceCounter(void);
Uint64 SDL_GetPerformanceFrequency(void);
void SDL_Delay(Uint32 ms);

/* ───── Kilit ───── */

typedef larp_mutex SDL_mutex;
#define SDL_CreateMutex larp_mutex_new
#define SDL_DestroyMutex larp_mutex_free
#define SDL_LockMutex larp_mutex_lock
#define SDL_UnlockMutex larp_mutex_unlock

/* Tek kullanıcısı (OPL_Delay) koşulu döngüde sınar: kısa uyku yeterli. */
typedef char SDL_cond;
#define SDL_CreateCond() ((SDL_cond *) malloc(1))
#define SDL_DestroyCond free
#define SDL_CondSignal(c) ((void) (c))
static inline void SDL_CondWait(SDL_cond *c, SDL_mutex *m)
{
    (void) c;
    larp_mutex_unlock(m);
    larp_sleep_ns(500000);
    larp_mutex_lock(m);
}

/* ───── Tuşlar ───── */

/* USB HID kullanım numaraları: SCANCODE_TO_KEYS_ARRAY bunlarla dizinlenir */
typedef enum {
    SDL_SCANCODE_UNKNOWN = 0,
    SDL_SCANCODE_RETURN = 40,
    SDL_SCANCODE_KP_ENTER = 88,
    SDL_SCANCODE_LCTRL = 224,
    SDL_SCANCODE_LSHIFT = 225,
    SDL_SCANCODE_LALT = 226,
    SDL_SCANCODE_RCTRL = 228,
    SDL_SCANCODE_RSHIFT = 229,
    SDL_SCANCODE_RALT = 230,
} SDL_Scancode;

enum {
    SDLK_BACKSPACE = 8,
    SDLK_TAB = 9,
    SDLK_RETURN = 13,
    SDLK_ESCAPE = 27,
    SDLK_SCANCODE_MASK = 1 << 30,
};

typedef enum {
    KMOD_NONE = 0,
    KMOD_LSHIFT = 0x0001,
    KMOD_RSHIFT = 0x0002,
    KMOD_LCTRL = 0x0040,
    KMOD_RCTRL = 0x0080,
    KMOD_LALT = 0x0100,
    KMOD_RALT = 0x0200,
    KMOD_CAPS = 0x2000,
} SDL_Keymod;
#define KMOD_SHIFT (KMOD_LSHIFT | KMOD_RSHIFT)
#define KMOD_CTRL (KMOD_LCTRL | KMOD_RCTRL)
#define KMOD_ALT (KMOD_LALT | KMOD_RALT)

typedef struct {
    SDL_Scancode scancode;
    Sint32 sym;
    Uint16 mod;
} SDL_Keysym;

SDL_Keymod SDL_GetModState(void);
#define SDL_StartTextInput() ((void) 0)
#define SDL_StopTextInput() ((void) 0)

/* ───── Olaylar ───── */

enum {
    SDL_FIRSTEVENT = 0,
    SDL_QUIT = 0x100,
    SDL_WINDOWEVENT = 0x200,
    SDL_KEYDOWN = 0x300,
    SDL_KEYUP,
    SDL_TEXTINPUT = 0x303,
    SDL_MOUSEMOTION = 0x400,
    SDL_MOUSEBUTTONDOWN,
    SDL_MOUSEBUTTONUP,
    SDL_MOUSEWHEEL,
    SDL_LASTEVENT = 0xFFFF,
};

enum {
    SDL_WINDOWEVENT_RESIZED = 5,
    SDL_WINDOWEVENT_FOCUS_GAINED = 12,
    SDL_WINDOWEVENT_FOCUS_LOST = 13,
};

#define SDL_BUTTON_LEFT 1
#define SDL_BUTTON_MIDDLE 2
#define SDL_BUTTON_RIGHT 3

typedef struct {
    Uint32 type;
    Uint8 repeat;
    SDL_Keysym keysym;
} SDL_KeyboardEvent;

typedef struct {
    Uint32 type;
    char text[8];
} SDL_TextInputEvent;

typedef struct {
    Uint32 type;
    Uint8 button;
    Sint32 x, y;
} SDL_MouseButtonEvent;

typedef struct {
    Uint32 type;
    Sint32 x, y;
} SDL_MouseWheelEvent;

typedef struct {
    Uint32 type;
    Uint8 event;
    Sint32 data1, data2;
} SDL_WindowEvent;

typedef union {
    Uint32 type;
    SDL_KeyboardEvent key;
    SDL_TextInputEvent text;
    SDL_MouseButtonEvent button;
    SDL_MouseWheelEvent wheel;
    SDL_WindowEvent window;
} SDL_Event;

typedef enum { SDL_ADDEVENT, SDL_PEEKEVENT, SDL_GETEVENT } SDL_eventaction;

void SDL_PumpEvents(void);
int SDL_PollEvent(SDL_Event *e);
/* En çok timeout ms bekler; olay kuyrukta kalır. */
int LarpSDL_WaitEvent(int timeout);
int SDL_PeepEvents(SDL_Event *events, int n, SDL_eventaction action, Uint32 min, Uint32 max);
Uint32 SDL_GetMouseState(int *x, int *y);
Uint32 SDL_GetRelativeMouseState(int *dx, int *dy);

/* Olayların okunacağı pencere (NULL: yok). Kuyruğu boşaltır. */
typedef larp_window SDL_Window;
void LarpSDL_SetWindow(larp_window *w);

/* ───── Ses (SDL_mixer) ───── */

#define AUDIO_S16SYS 0x8010
#define SDL_AUDIO_ALLOW_FREQUENCY_CHANGE 1
#define SDL_MIX_MAXVOLUME 128
#define MIX_MAX_VOLUME 128
#define MIX_CHANNEL_POST (-2)
#define AUDIO_U8 0x0008
#define AUDIO_S16 0x8010

typedef struct {
    int allocated;
    Uint8 *abuf;
    Uint32 alen;
    Uint8 volume;
} Mix_Chunk;

typedef struct {
    Uint8 *buf;
    int len, len_mult, len_cvt;
} SDL_AudioCVT;

typedef void (*Mix_EffectFunc_t)(int chan, void *stream, int len, void *udata);

int Mix_OpenAudioDevice(int freq, Uint16 format, int channels, int chunk, const char *dev, int changes);
void Mix_CloseAudio(void);
int Mix_QuerySpec(int *freq, Uint16 *format, int *channels);
int Mix_AllocateChannels(int n);
int Mix_PlayChannel(int channel, Mix_Chunk *chunk, int loops);
int Mix_Playing(int channel);
int Mix_HaltChannel(int channel);
int Mix_SetPanning(int channel, Uint8 left, Uint8 right);
int Mix_RegisterEffect(int channel, Mix_EffectFunc_t f, void *done, void *udata);
void Mix_HookMusic(void *f, void *udata);
#define Mix_GetError SDL_GetError
void SDL_MixAudioFormat(Uint8 *dst, const Uint8 *src, Uint16 format, Uint32 len, int volume);
#define SDL_PauseAudio(on) larp_audio_pause(on)
const char *SDL_GetCurrentAudioDriver(void);
/* Dönüştürücü yok: oyunun kendi örnekleme kodu kullanılır. */
#define SDL_BuildAudioCVT(cvt, sf, sc, sr, df, dc, dr) ((void) (cvt), 0)
#define SDL_ConvertAudio(cvt) ((void) (cvt))

/* ───── Ağ (SDL_net) ───── */

typedef struct {
    Uint32 host; /* ağ sırasında */
    Uint16 port;
} IPaddress;

typedef struct {
    int channel;
    Uint8 *data;
    int len, maxlen, status;
    IPaddress address;
} UDPpacket;

typedef struct larp_udpsocket *UDPsocket;

#define INADDR_ANY 0u
#define INADDR_BROADCAST 0xFFFFFFFFu
#define SDLNet_Init() 0
#define SDLNet_GetError SDL_GetError
UDPpacket *SDLNet_AllocPacket(int size);
int SDLNet_ResolveHost(IPaddress *address, const char *host, Uint16 port);
UDPsocket SDLNet_UDP_Open(Uint16 port);
int SDLNet_UDP_Send(UDPsocket s, int channel, UDPpacket *p);
int SDLNet_UDP_Recv(UDPsocket s, UDPpacket *p);
#define SDLNet_Read16(p) __builtin_bswap16(*(const Uint16 *) (p))
#define SDLNet_Read32(p) __builtin_bswap32(*(const Uint32 *) (p))

/* ───── Oyun kolu: Larp'ta sürücüsü yok ───── */

typedef enum { SDL_CONTROLLER_TYPE_UNKNOWN } SDL_GameControllerType;
enum {
    SDL_CONTROLLER_BUTTON_INVALID = -1,
    SDL_CONTROLLER_BUTTON_MAX = 21,
    SDL_CONTROLLER_AXIS_INVALID = -1,
    SDL_CONTROLLER_AXIS_MAX = 6,
};

#endif
