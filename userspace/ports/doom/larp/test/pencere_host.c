/* <larp/pencere.h>'nin Linux'ta penceresiz karşılığı: oyunu ana makinede,
 * adres ve tanımsız davranış denetleyicileriyle hızlıca sınamak içindir.
 *
 *   LARP_HOST_SIZE=960x600     pencere boyutu
 *   LARP_HOST_SCRIPT=dosya     satır başına: <kare> key <kod> <0|1> [ch] | size <w> <h> |
 *                              button <n> <0|1> | motion <dx> <dy> | png <dosya> | close
 *   LARP_HOST_WAV=dosya        üretilen ses (48 kHz, 16 bit, stereo ham PCM)
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <errno.h>
#include <netdb.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>
#include <zlib.h>

#include "larp/pencere.h"

struct larp_window {
    int w, h;
    uint32_t *px;
    int frame;
    int fullscreen;
};

static larp_event pending[256];
static unsigned head, tail;
static FILE *script;
static char line[256];
static int line_frame = -1;

static void push(larp_event e)
{
    pending[tail++ % 256] = e;
}

static void next_line(void)
{
    line_frame = -1;
    while (script != NULL && fgets(line, sizeof line, script) != NULL)
        if (sscanf(line, "%d", &line_frame) == 1)
            return;
}

static void resize(larp_window *w, int nw, int nh)
{
    w->w = nw;
    w->h = nh;
    free(w->px);
    w->px = calloc(nw * nh, 4);
    push((larp_event) { .type = LARP_EV_RESIZE, .x = nw, .y = nh });
}

static void run_script(larp_window *w)
{
    while (line_frame >= 0 && line_frame <= w->frame)
    {
        char what[32], arg[200];
        int a = 0, b = 0, c = 0;

        if (sscanf(line, "%*d %31s %199s", what, arg) < 1)
            what[0] = 0;
        sscanf(line, "%*d %*s %i %i %i", &a, &b, &c);
        if (!strcmp(what, "key"))
            push((larp_event) { .type = LARP_EV_KEY, .code = a, .pressed = b, .ch = c });
        else if (!strcmp(what, "size"))
            resize(w, a, b);
        else if (!strcmp(what, "button"))
            push((larp_event) { .type = LARP_EV_BUTTON, .button = a, .pressed = b });
        else if (!strcmp(what, "motion"))
            push((larp_event) { .type = LARP_EV_MOTION, .dx = a, .dy = b });
        else if (!strcmp(what, "close"))
            push((larp_event) { .type = LARP_EV_CLOSE });
        else if (!strcmp(what, "png"))
            larp_png_write(arg, w->px, w->w, w->h, w->w);
        next_line();
    }
}

larp_window *larp_window_open(const char *title, int width, int height, int flags)
{
    larp_window *w = calloc(1, sizeof *w);
    const char *size = getenv("LARP_HOST_SIZE");

    if (size != NULL)
        sscanf(size, "%dx%d", &width, &height);
    fprintf(stderr, "[pencere] \"%s\" %dx%d bayrak=%d\n", title, width, height, flags);
    resize(w, width, height);
    push((larp_event) { .type = LARP_EV_FOCUS, .pressed = 1 });
    if (script == NULL && getenv("LARP_HOST_SCRIPT") != NULL)
    {
        script = fopen(getenv("LARP_HOST_SCRIPT"), "r");
        next_line();
    }
    return w;
}

void larp_window_close(larp_window *w)
{
    free(w->px);
    free(w);
}

void larp_window_surface(larp_window *w, larp_surface *out)
{
    *out = (larp_surface) { w->px, w->w, w->h, w->w };
}

void larp_window_present(larp_window *w)
{
    w->frame++;
    run_script(w);
}

void larp_window_present_rect(larp_window *w, int x, int y, int width, int height)
{
    if (x < 0 || y < 0 || x + width > w->w || y + height > w->h)
        abort();
    larp_window_present(w);
}

int larp_window_poll(larp_window *w, larp_event *e, int timeout_ms)
{
    if (head == tail && timeout_ms != 0)
    {
        /* Metin ekranı kare çizmeden bekler: betik burada da ilerlesin */
        usleep((timeout_ms < 0 || timeout_ms > 20 ? 20 : timeout_ms) * 1000);
        w->frame++;
        run_script(w);
    }
    if (head == tail)
        return 0;
    *e = pending[head++ % 256];
    return 1;
}

void larp_window_set_title(larp_window *w, const char *title) {}
void larp_window_set_icon(int icon) {}
void larp_window_set_fullscreen(larp_window *w, int on)
{
    w->fullscreen = on;
    resize(w, on ? 1280 : 960, on ? 800 : 600);
}
int larp_window_is_fullscreen(larp_window *w) { return w->fullscreen; }
void larp_window_grab_mouse(larp_window *w, int on) {}
void larp_window_screen_size(larp_window *w, int *width, int *height)
{
    *width = 1280;
    *height = 800;
}
int larp_window_on_desktop(larp_window *w) { return 1; }
void larp_notify(larp_window *w, const char *title, const char *body) {}

/* ───── Ses: gerçek zamanlı ilerleyen iş parçacığı ───── */

static pthread_t audio;
static volatile int audio_run;
static void (*audio_fill)(void *, int16_t *, int);
static void *audio_user;

static void *audio_main(void *arg)
{
    const char *path = getenv("LARP_HOST_WAV");
    FILE *f = path ? fopen(path, "wb") : NULL;
    uint64_t next = larp_time_ns();
    int16_t buf[512];

    while (audio_run)
    {
        audio_fill(audio_user, buf, 256);
        if (f)
            fwrite(buf, 1, sizeof buf, f);
        next += 256 * 1000000000ull / 48000;
        if (next > larp_time_ns())
            larp_sleep_ns(next - larp_time_ns());
    }
    if (f)
        fclose(f);
    return arg;
}

int larp_audio_open(void (*fill)(void *, int16_t *, int), void *user, int latency_ms)
{
    if (getenv("LARP_HOST_NOSOUND"))
    {
        errno = ENODEV;
        return -1;
    }
    audio_fill = fill;
    audio_user = user;
    audio_run = 1;
    return pthread_create(&audio, NULL, audio_main, NULL) ? -1 : 0;
}

void larp_audio_close(void)
{
    if (audio_run)
    {
        audio_run = 0;
        pthread_join(audio, NULL);
    }
}

void larp_audio_pause(int on) {}

/* ───── İş parçacığı, zaman ───── */

struct larp_mutex {
    pthread_mutex_t m;
};

larp_mutex *larp_mutex_new(void)
{
    larp_mutex *m = malloc(sizeof *m);
    pthread_mutexattr_t a;

    pthread_mutexattr_init(&a);
    pthread_mutexattr_settype(&a, PTHREAD_MUTEX_RECURSIVE);
    pthread_mutex_init(&m->m, &a);
    return m;
}

void larp_mutex_free(larp_mutex *m)
{
    pthread_mutex_destroy(&m->m);
    free(m);
}

void larp_mutex_lock(larp_mutex *m) { pthread_mutex_lock(&m->m); }
void larp_mutex_unlock(larp_mutex *m) { pthread_mutex_unlock(&m->m); }

uint64_t larp_time_ns(void)
{
    struct timespec t;

    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000000000ull + t.tv_nsec;
}

void larp_sleep_ns(uint64_t ns)
{
    nanosleep(&(struct timespec) { ns / 1000000000, ns % 1000000000 }, NULL);
}

/* ───── UDP ───── */

int larp_udp_open(int port)
{
    int fd = socket(AF_INET, SOCK_DGRAM, 0);
    struct sockaddr_in a = { .sin_family = AF_INET, .sin_port = htons(port) };
    int on = 1;

    setsockopt(fd, SOL_SOCKET, SO_BROADCAST, &on, sizeof on);
    if (bind(fd, (struct sockaddr *) &a, sizeof a) < 0)
    {
        close(fd);
        return -1;
    }
    return fd;
}

int larp_udp_send(int fd, uint32_t ip, int port, const void *data, size_t len)
{
    struct sockaddr_in a = { .sin_family = AF_INET, .sin_port = htons(port), .sin_addr.s_addr = htonl(ip) };

    return sendto(fd, data, len, 0, (struct sockaddr *) &a, sizeof a);
}

int larp_udp_recv(int fd, uint32_t *ip, int *port, void *buf, size_t len)
{
    struct sockaddr_in a;
    socklen_t al = sizeof a;
    int n = recvfrom(fd, buf, len, MSG_DONTWAIT, (struct sockaddr *) &a, &al);

    if (n < 0)
        return errno == EAGAIN || errno == ECONNREFUSED ? 0 : -1;
    *ip = ntohl(a.sin_addr.s_addr);
    *port = ntohs(a.sin_port);
    return n;
}

int larp_resolve(const char *host, uint32_t *ip)
{
    struct hostent *h = gethostbyname(host);

    if (h == NULL)
        return -1;
    *ip = ntohl(*(uint32_t *) h->h_addr_list[0]);
    return 0;
}

/* ───── Sıkıştırma ───── */

void *larp_gunzip(const void *data, size_t len, size_t *out_len)
{
    z_stream z = { .next_in = (void *) data, .avail_in = len };
    size_t cap = 64 << 20;
    char *out = malloc(cap);

    inflateInit2(&z, 31);
    z.next_out = (void *) out;
    z.avail_out = cap;
    if (inflate(&z, Z_FINISH) != Z_STREAM_END)
    {
        inflateEnd(&z);
        free(out);
        return NULL;
    }
    *out_len = z.total_out;
    inflateEnd(&z);
    return out;
}

static void chunk(FILE *f, const char *type, const Bytef *data, uint32_t len)
{
    uint32_t v = htonl(len);
    uLong crc = crc32(crc32(0, (const Bytef *) type, 4), data, len);

    fwrite(&v, 4, 1, f);
    fwrite(type, 4, 1, f);
    fwrite(data, 1, len, f);
    v = htonl(crc);
    fwrite(&v, 4, 1, f);
}

int larp_png_write(const char *path, const uint32_t *px, int w, int h, int stride)
{
    FILE *f = fopen(path, "wb");
    size_t raw = (size_t) (w * 3 + 1) * h;
    uLongf zl = compressBound(raw);
    Bytef *a = malloc(raw), *z = malloc(zl), *o = a;
    uint32_t hdr[4] = { htonl(w), htonl(h), 0, 0 };

    if (f == NULL)
        return -1;
    memcpy(hdr + 2, "\10\2\0\0\0", 5);
    for (int y = 0; y < h; ++y)
    {
        *o++ = 0;
        for (int x = 0; x < w; ++x)
        {
            uint32_t p = px[y * stride + x];
            *o++ = p >> 16, *o++ = p >> 8, *o++ = p;
        }
    }
    compress2(z, &zl, a, raw, 1);
    fwrite("\x89PNG\r\n\x1a\n", 1, 8, f);
    chunk(f, "IHDR", (Bytef *) hdr, 13);
    chunk(f, "IDAT", z, zl);
    chunk(f, "IEND", z, 0);
    fclose(f);
    free(a);
    free(z);
    return 0;
}
