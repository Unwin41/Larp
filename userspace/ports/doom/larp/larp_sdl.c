/* SDL.h'deki işlevlerin <larp/pencere.h> üzerindeki uygulaması. */

#include "SDL.h"

#include <errno.h>
#include <stdio.h>
#include <sys/stat.h>

static char error_text[160];

const char *SDL_GetError(void)
{
    return error_text;
}

static int fail(const char *what)
{
    snprintf(error_text, sizeof error_text, "%s: %s", what, strerror(errno));
    return -1;
}

void SDL_GetVersion(SDL_version *v)
{
    /* Oyun menüsündeki "SDL Version" satırı */
    v->major = 2;
    v->minor = 0;
    v->patch = 18;
}

const char *SDL_GetPlatform(void)
{
    return "Larp";
}

int SDL_Init(Uint32 flags)
{
    (void) flags;
    return 0;
}

void SDL_Quit(void)
{
    larp_audio_close();
}

void SDL_QuitSubSystem(Uint32 flags)
{
    (void) flags;
}

char *SDL_GetPrefPath(const char *org, const char *app)
{
    const char *home = getenv("HOME");
    char path[512];

    (void) org;
    if (home == NULL || home[0] == '\0')
        home = "/root";
    snprintf(path, sizeof path, "%s/.config", home);
    mkdir(path, 0755);
    snprintf(path, sizeof path, "%s/.config/%s", home, app);
    mkdir(path, 0755);
    snprintf(path, sizeof path, "%s/.config/%s/", home, app);
    return strdup(path);
}

/* ───────────────────────── Zaman ───────────────────────── */

Uint64 SDL_GetPerformanceCounter(void)
{
    return larp_time_ns();
}

Uint64 SDL_GetPerformanceFrequency(void)
{
    return 1000000000;
}

Uint32 SDL_GetTicks(void)
{
    static uint64_t base;

    if (base == 0)
        base = larp_time_ns();
    return (larp_time_ns() - base) / 1000000;
}

void SDL_Delay(Uint32 ms)
{
    larp_sleep_ns(ms * 1000000ull);
}

/* ───────────────────────── Olaylar ───────────────────────── */

#define QUEUE 256

static larp_window *window;
static SDL_Event queue[QUEUE];
static unsigned int q_head, q_tail;
static int mouse_x, mouse_y, rel_x, rel_y;
static Uint32 mouse_buttons;
static Uint16 mod_state;

/* PS/2 set 1 → USB HID; ikinci yarı E0 önekliler */
static const Uint8 scancodes[256] = {
    [0x01] = 41, [0x02] = 30, 31, 32, 33, 34, 35, 36, 37, 38, 39, 45, 46, 42, 43,
    [0x10] = 20, 26, 8, 21, 23, 28, 24, 12, 18, 19, 47, 48, 40, 224,
    [0x1e] = 4, 22, 7, 9, 10, 11, 13, 14, 15, 51, 52, 53, 225, 49,
    [0x2c] = 29, 27, 6, 25, 5, 17, 16, 54, 55, 56, 229, 85, 226, 44, 57,
    [0x3b] = 58, 59, 60, 61, 62, 63, 64, 65, 66, 67, 83, 71,
    [0x47] = 95, 96, 97, 86, 92, 93, 94, 87, 89, 90, 91, 98, 99,
    [0x56] = 100, 68, 69,
    [0x80 + 0x1c] = 88, 228,
    [0x80 + 0x35] = 84,
    [0x80 + 0x37] = 70, 230,
    [0x80 + 0x45] = 72, 72, 74, 82, 75,
    [0x80 + 0x4b] = 80,
    [0x80 + 0x4d] = 79,
    [0x80 + 0x4f] = 77, 81, 78, 73, 76,
    [0x80 + 0x5b] = 227, 231, 101,
};

/* Tuşun ABD düzenindeki, değiştiricisiz karakteri */
static const char us_chars[0x40] =
    "\0\33"
    "1234567890-=\b\tqwertyuiop[]\r\0asdfghjkl;'`\0\\zxcvbnm,./\0*\0 ";

/* Oyunun yazı tipinde yalnızca ASCII var */
static int fold(Uint32 c)
{
    switch (c)
    {
        case 0x131: return 'i';
        case 0x130: return 'I';
        case 0x15f: return 's';
        case 0x15e: return 'S';
        case 0x11f: return 'g';
        case 0x11e: return 'G';
        case 0xfc: case 0xfb: return 'u';
        case 0xdc: case 0xdb: return 'U';
        case 0xf6: return 'o';
        case 0xd6: return 'O';
        case 0xe7: return 'c';
        case 0xc7: return 'C';
        case 0xe2: return 'a';
        case 0xc2: return 'A';
        case 0xe9: return 'e';
        default: return c < 0x80 ? (int) c : 0;
    }
}

static SDL_Event *push(Uint32 type)
{
    SDL_Event *e = &queue[q_tail % QUEUE];

    if (q_tail - q_head == QUEUE)
        ++q_head;
    ++q_tail;
    memset(e, 0, sizeof *e);
    e->type = type;
    return e;
}

static void push_key(const larp_event *in)
{
    int code = in->code & 0x7f;
    int scan = scancodes[code | (in->code & 0x100 ? 0x80 : 0)];
    int ch = fold(in->ch);
    int sym = 0;
    Uint16 bit = 0;
    SDL_Event *e;

    switch (scan)
    {
        case SDL_SCANCODE_LSHIFT: bit = KMOD_LSHIFT; break;
        case SDL_SCANCODE_RSHIFT: bit = KMOD_RSHIFT; break;
        case SDL_SCANCODE_LCTRL: bit = KMOD_LCTRL; break;
        case SDL_SCANCODE_RCTRL: bit = KMOD_RCTRL; break;
        case SDL_SCANCODE_LALT: bit = KMOD_LALT; break;
        case SDL_SCANCODE_RALT: bit = KMOD_RALT; break;
    }
    if (in->pressed)
        mod_state |= bit;
    else
        mod_state &= ~bit;

    /* sym: klavye düzenine göre, değiştiricisiz karakter */
    if (ch >= 'A' && ch <= 'Z')
        sym = ch + 32;
    else if (ch > ' ' && ch < 0x7f && !(in->mods & (LARP_MOD_SHIFT | LARP_MOD_ALTGR)))
        sym = ch;
    else if (ch >= 'a' && ch <= 'z')
        sym = ch;
    else if (!(in->code & 0x100) && code < (int) sizeof us_chars)
        sym = (Uint8) us_chars[code];
    if (scan == SDL_SCANCODE_KP_ENTER)
        sym = SDLK_RETURN;
    if (sym == 0)
        sym = scan | SDLK_SCANCODE_MASK;

    e = push(in->pressed ? SDL_KEYDOWN : SDL_KEYUP);
    e->key.repeat = in->repeat;
    e->key.keysym.scancode = scan;
    e->key.keysym.sym = sym;
    e->key.keysym.mod = mod_state;

    if (in->pressed && ch >= ' ' && ch < 0x7f && !(in->mods & (LARP_MOD_CTRL | LARP_MOD_ALT)))
        push(SDL_TEXTINPUT)->text.text[0] = ch;
}

static void translate(const larp_event *in)
{
    SDL_Event *e;

    switch (in->type)
    {
        case LARP_EV_KEY:
            push_key(in);
            break;

        case LARP_EV_MOTION:
            mouse_x = in->x;
            mouse_y = in->y;
            rel_x += in->dx;
            rel_y += in->dy;
            if (q_tail == q_head || queue[(q_tail - 1) % QUEUE].type != SDL_MOUSEMOTION)
                push(SDL_MOUSEMOTION);
            break;

        case LARP_EV_BUTTON:
            mouse_x = in->x;
            mouse_y = in->y;
            if (in->pressed)
                mouse_buttons |= 1u << (in->button - 1);
            else
                mouse_buttons &= ~(1u << (in->button - 1));
            e = push(in->pressed ? SDL_MOUSEBUTTONDOWN : SDL_MOUSEBUTTONUP);
            e->button.button = in->button;
            e->button.x = in->x;
            e->button.y = in->y;
            break;

        case LARP_EV_WHEEL:
            push(SDL_MOUSEWHEEL)->wheel.y = in->wheel;
            break;

        case LARP_EV_RESIZE:
            e = push(SDL_WINDOWEVENT);
            e->window.event = SDL_WINDOWEVENT_RESIZED;
            e->window.data1 = in->x;
            e->window.data2 = in->y;
            break;

        case LARP_EV_FOCUS:
            push(SDL_WINDOWEVENT)->window.event =
                in->pressed ? SDL_WINDOWEVENT_FOCUS_GAINED : SDL_WINDOWEVENT_FOCUS_LOST;
            if (!in->pressed)
                mod_state = 0;
            break;

        case LARP_EV_CLOSE:
            push(SDL_QUIT);
            break;
    }
}

void LarpSDL_SetWindow(larp_window *w)
{
    window = w;
    q_head = q_tail = 0;
    rel_x = rel_y = 0;
    mouse_buttons = 0;
    mod_state = 0;
}

void SDL_PumpEvents(void)
{
    larp_event e;

    while (window != NULL && q_tail - q_head < QUEUE - 8 && larp_window_poll(window, &e, 0))
        translate(&e);
}

int LarpSDL_WaitEvent(int timeout)
{
    larp_event e;

    SDL_PumpEvents();
    if (q_head != q_tail)
        return 1;
    if (window == NULL)
    {
        SDL_Delay(timeout < 0 ? 10 : timeout);
        return 0;
    }
    if (larp_window_poll(window, &e, timeout))
        translate(&e);
    return q_head != q_tail;
}

int SDL_PollEvent(SDL_Event *e)
{
    if (q_head == q_tail)
        SDL_PumpEvents();
    if (q_head == q_tail)
        return 0;
    if (e != NULL)
        *e = queue[q_head++ % QUEUE];
    return 1;
}

/* Yalnızca sıradaki olaya bakmak için kullanılıyor. */
int SDL_PeepEvents(SDL_Event *events, int n, SDL_eventaction action, Uint32 min, Uint32 max)
{
    const SDL_Event *e = &queue[q_head % QUEUE];

    if (n < 1 || q_head == q_tail || e->type < min || e->type > max)
        return 0;
    *events = *e;
    if (action == SDL_GETEVENT)
        ++q_head;
    return 1;
}

SDL_Keymod SDL_GetModState(void)
{
    return mod_state;
}

Uint32 SDL_GetMouseState(int *x, int *y)
{
    if (x != NULL)
        *x = mouse_x;
    if (y != NULL)
        *y = mouse_y;
    return mouse_buttons;
}

Uint32 SDL_GetRelativeMouseState(int *dx, int *dy)
{
    if (dx != NULL)
        *dx = rel_x;
    if (dy != NULL)
        *dy = rel_y;
    rel_x = rel_y = 0;
    return mouse_buttons;
}

/* ───────────────────────── Ses karıştırıcı ───────────────────────── */

#define CHANNELS 64

typedef struct {
    const int16_t *pos;
    Uint32 left_frames;
    int vol_l, vol_r; /* 0..256 */
} channel_t;

static larp_mutex *mix_lock;
static channel_t channels[CHANNELS];
static int open_count;
static Mix_EffectFunc_t post;
static void *post_data;

static int clamp16(int v)
{
    return v < -32768 ? -32768 : v > 32767 ? 32767 : v;
}

static void fill(void *user, int16_t *out, int frames)
{
    int mix[512];
    int i, c, n;

    (void) user;
    larp_mutex_lock(mix_lock);
    for (; frames > 0; frames -= n, out += n * 2)
    {
        n = frames < 256 ? frames : 256;
        memset(mix, 0, n * 2 * sizeof *mix);
        for (c = 0; c < CHANNELS; ++c)
        {
            channel_t *ch = &channels[c];
            int m = (int) ch->left_frames < n ? (int) ch->left_frames : n;

            for (i = 0; i < m; ++i)
            {
                mix[i * 2] += ch->pos[i * 2] * ch->vol_l >> 8;
                mix[i * 2 + 1] += ch->pos[i * 2 + 1] * ch->vol_r >> 8;
            }
            ch->pos += m * 2;
            ch->left_frames -= m;
        }
        for (i = 0; i < n * 2; ++i)
            out[i] = clamp16(mix[i]);
        if (post != NULL)
            post(MIX_CHANNEL_POST, out, n * 4, post_data);
    }
    larp_mutex_unlock(mix_lock);
}

int Mix_OpenAudioDevice(int freq, Uint16 format, int nch, int chunk, const char *dev, int changes)
{
    (void) freq, (void) format, (void) nch, (void) chunk, (void) dev, (void) changes;
    if (open_count == 0)
    {
        if (mix_lock == NULL)
            mix_lock = larp_mutex_new();
        memset(channels, 0, sizeof channels);
        post = NULL;
        if (larp_audio_open(fill, NULL, 40) < 0)
            return fail("/dev/dsp");
    }
    ++open_count;
    return 0;
}

void Mix_CloseAudio(void)
{
    if (open_count > 0 && --open_count == 0)
        larp_audio_close();
}

int Mix_QuerySpec(int *freq, Uint16 *format, int *nch)
{
    if (open_count == 0)
        return 0;
    *freq = LARP_AUDIO_RATE;
    *format = AUDIO_S16SYS;
    *nch = 2;
    return open_count;
}

int Mix_AllocateChannels(int n)
{
    return n < CHANNELS ? n : CHANNELS;
}

int Mix_PlayChannel(int c, Mix_Chunk *chunk, int loops)
{
    (void) loops;
    if (c < 0 || c >= CHANNELS || mix_lock == NULL)
        return -1;
    larp_mutex_lock(mix_lock);
    channels[c].pos = (const int16_t *) chunk->abuf;
    channels[c].left_frames = chunk->alen / 4;
    /* Yerini Mix_SetPanning belirleyene dek sessiz */
    channels[c].vol_l = channels[c].vol_r = 0;
    larp_mutex_unlock(mix_lock);
    return c;
}

int Mix_SetPanning(int c, Uint8 left, Uint8 right)
{
    if (c < 0 || c >= CHANNELS || mix_lock == NULL)
        return 0;
    larp_mutex_lock(mix_lock);
    channels[c].vol_l = left * 256 / 255;
    channels[c].vol_r = right * 256 / 255;
    larp_mutex_unlock(mix_lock);
    return 1;
}

int Mix_Playing(int c)
{
    int r = 0;

    if (c >= 0 && c < CHANNELS && mix_lock != NULL)
    {
        larp_mutex_lock(mix_lock);
        r = channels[c].left_frames > 0;
        larp_mutex_unlock(mix_lock);
    }
    return r;
}

int Mix_HaltChannel(int c)
{
    if (c >= 0 && c < CHANNELS && mix_lock != NULL)
    {
        larp_mutex_lock(mix_lock);
        channels[c].left_frames = 0;
        larp_mutex_unlock(mix_lock);
    }
    return 0;
}

int Mix_RegisterEffect(int c, Mix_EffectFunc_t f, void *done, void *udata)
{
    (void) done;
    if (c != MIX_CHANNEL_POST || mix_lock == NULL)
        return 0;
    larp_mutex_lock(mix_lock);
    post = f;
    post_data = udata;
    larp_mutex_unlock(mix_lock);
    return 1;
}

/* Yalnızca OPL sürücüsü kapanırken, NULL ile çağrılır: müziği de durdurur ki
 * kilitleri yok edildikten sonra ses iş parçacığı onlara dokunmasın. */
void Mix_HookMusic(void *f, void *udata)
{
    (void) f, (void) udata;
    if (mix_lock != NULL)
        Mix_RegisterEffect(MIX_CHANNEL_POST, NULL, NULL, NULL);
}

void SDL_MixAudioFormat(Uint8 *dst, const Uint8 *src, Uint16 format, Uint32 len, int volume)
{
    int16_t *d = (int16_t *) dst;
    const int16_t *s = (const int16_t *) src;
    Uint32 i;

    (void) format;
    for (i = 0; i < len / 2; ++i)
        d[i] = clamp16(d[i] + s[i] * volume / SDL_MIX_MAXVOLUME);
}

const char *SDL_GetCurrentAudioDriver(void)
{
    return "dsp";
}

/* ───────────────────────── Ağ ───────────────────────── */

struct larp_udpsocket {
    int fd;
};

UDPpacket *SDLNet_AllocPacket(int size)
{
    UDPpacket *p = calloc(1, sizeof *p + size);

    if (p != NULL)
    {
        p->data = (Uint8 *) (p + 1);
        p->maxlen = size;
    }
    return p;
}

int SDLNet_ResolveHost(IPaddress *a, const char *host, Uint16 port)
{
    uint32_t ip = INADDR_ANY;

    a->port = __builtin_bswap16(port);
    a->host = INADDR_ANY;
    if (host != NULL && larp_resolve(host, &ip) < 0)
        return fail(host);
    a->host = __builtin_bswap32(ip);
    return 0;
}

UDPsocket SDLNet_UDP_Open(Uint16 port)
{
    int fd = larp_udp_open(port);
    UDPsocket s;

    if (fd < 0)
    {
        fail("udp");
        return NULL;
    }
    s = malloc(sizeof *s);
    s->fd = fd;
    return s;
}

int SDLNet_UDP_Send(UDPsocket s, int channel, UDPpacket *p)
{
    (void) channel;
    /* Ulaşılamayan adres (ör. ağ kartı yokken yayın) oyunu düşürmesin:
     * UDP'de paket zaten kaybolabilir, üst katman yeniden gönderir. */
    if (larp_udp_send(s->fd, __builtin_bswap32(p->address.host), __builtin_bswap16(p->address.port), p->data,
                      p->len) < 0)
        fail("sendto");
    return 1;
}

int SDLNet_UDP_Recv(UDPsocket s, UDPpacket *p)
{
    uint32_t ip;
    int port;
    int n = larp_udp_recv(s->fd, &ip, &port, p->data, p->maxlen);

    if (n <= 0)
        return n < 0 ? fail("recvfrom") : 0;
    p->len = n;
    p->address.host = __builtin_bswap32(ip);
    p->address.port = __builtin_bswap16(port);
    return 1;
}
