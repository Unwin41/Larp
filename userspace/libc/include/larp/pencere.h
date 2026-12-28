/* Larp: C programları için pencere, ses, iş parçacığı ve ağ arayüzü.
 *
 * Masaüstü (masa) açıksa program kendi penceresinde, değilse metin
 * konsolunda tüm ekranda çalışır; aynı kod ikisinde de geçerlidir.
 *
 *     larp_window *w = larp_window_open("Merhaba", 640, 400, 0);
 *     while (!bitti) {
 *         larp_event e;
 *         while (larp_window_poll(w, &e, 0)) { ... }
 *         larp_surface s;
 *         larp_window_surface(w, &s);
 *         s.pixels[y * s.stride + x] = 0xRRGGBB;
 *         larp_window_present(w);
 *     }
 *     larp_window_close(w);
 */
#ifndef _LARP_PENCERE_H
#define _LARP_PENCERE_H

#include <_larp.h>
#include <stddef.h>
#include <stdint.h>

__BEGIN_DECLS

/* ───────────── Pencere ───────────── */

typedef struct larp_window larp_window;

/* larp_window_open bayrakları */
#define LARP_WIN_FULLSCREEN 1 /* tam ekran başla */
#define LARP_WIN_SCREEN 2     /* masaüstü olsa da olmasa da ekranı doğrudan kullan */

/* Simge numaraları (Program: 4, Oyun: 18, DOOM: 23) */
#define LARP_ICON_PROGRAM 4
#define LARP_ICON_GAMES 18
#define LARP_ICON_DOOM 23

typedef struct {
    uint32_t *pixels; /* 0x00RRGGBB */
    int width, height;
    int stride; /* piksel cinsinden satır genişliği */
} larp_surface;

enum {
    LARP_EV_NONE = 0,
    LARP_EV_KEY,    /* code, ch, mods, pressed, repeat */
    LARP_EV_MOTION, /* x, y (pencere içi); fare yakalıyken dx, dy */
    LARP_EV_BUTTON, /* button (1 sol, 2 orta, 3 sağ), pressed, x, y */
    LARP_EV_WHEEL,  /* wheel: yukarı pozitif */
    LARP_EV_RESIZE, /* x, y: yeni boyut; yüzey yeniden alınmalı */
    LARP_EV_FOCUS,  /* pressed: odak geldi mi */
    LARP_EV_CLOSE,  /* kullanıcı pencereyi kapatmak istiyor */
};

/* larp_event.mods bitleri */
#define LARP_MOD_SHIFT 1
#define LARP_MOD_CTRL 2
#define LARP_MOD_ALT 4
#define LARP_MOD_ALTGR 8
#define LARP_MOD_CAPS 16
#define LARP_MOD_SUPER 32

typedef struct {
    int type;
    int pressed;
    int repeat;
    int code;    /* PS/2 set 1 tarama kodu; E0 öneklilerde 0x100 | kod */
    uint32_t ch; /* tuşun ürettiği Unicode karakteri ya da 0 */
    int mods;
    int x, y, dx, dy;
    int button;
    int wheel;
} larp_event;

/* Pencere açar; başarısızlıkta NULL ve errno. */
larp_window *larp_window_open(const char *title, int width, int height, int flags);
void larp_window_close(larp_window *w);
/* Çizim yüzeyi. RESIZE olayından ve larp_window_present'ten sonra yeniden alın. */
void larp_window_surface(larp_window *w, larp_surface *out);
/* Yüzeyi (ya da bir bölgesini) gösterir. Önceki kare ekrana yazılmadıysa bekler. */
void larp_window_present(larp_window *w);
void larp_window_present_rect(larp_window *w, int x, int y, int width, int height);
/* Sıradaki olay: 1 ve *e dolar; yoksa timeout_ms kadar bekler (-1: süresiz), 0 döner.
 * Masaüstü kapanırsa LARP_EV_CLOSE gelir. */
int larp_window_poll(larp_window *w, larp_event *e, int timeout_ms);
void larp_window_set_title(larp_window *w, const char *title);
void larp_window_set_icon(int icon); /* açmadan önce */
void larp_window_set_fullscreen(larp_window *w, int on);
int larp_window_is_fullscreen(larp_window *w);
/* Fareyi yakala: imleç gizlenir, MOTION olayları dx/dy ile gelir. */
void larp_window_grab_mouse(larp_window *w, int on);
void larp_window_screen_size(larp_window *w, int *width, int *height);
/* Pencere masaüstünde mi (1), yoksa doğrudan ekranda mı (0)? */
int larp_window_on_desktop(larp_window *w);
/* Masaüstü bildirimi */
void larp_notify(larp_window *w, const char *title, const char *body);

/* ───────────── Ses (48000 Hz, 16 bit, stereo) ───────────── */

#define LARP_AUDIO_RATE 48000

/* fill, ayrı bir iş parçacığında çağrılır ve frames örnek çifti yazar.
 * latency_ms: önden doldurulacak süre (ör. 40). 0 ya da -1 (errno). */
int larp_audio_open(void (*fill)(void *user, int16_t *out, int frames), void *user, int latency_ms);
void larp_audio_close(void);
void larp_audio_pause(int on);

/* ───────────── İş parçacığı ve kilit ───────────── */

typedef struct larp_mutex larp_mutex;
larp_mutex *larp_mutex_new(void); /* özyinelemeli */
void larp_mutex_free(larp_mutex *m);
void larp_mutex_lock(larp_mutex *m);
void larp_mutex_unlock(larp_mutex *m);

typedef struct larp_thread larp_thread;
larp_thread *larp_thread_start(int (*fn)(void *), void *arg);
int larp_thread_join(larp_thread *t);

uint64_t larp_time_ns(void); /* açılıştan beri */
void larp_sleep_ns(uint64_t ns);

/* ───────────── UDP ───────────── */

/* Adresler ana makine sırasındadır: 10.0.2.15 → 0x0A00020F */
int larp_udp_open(int port); /* tanımlayıcı ya da -1; port 0: geçici */
int larp_udp_send(int fd, uint32_t ip, int port, const void *data, size_t len);
/* Beklemeden okur: bayt sayısı, veri yoksa 0, hata -1 */
int larp_udp_recv(int fd, uint32_t *ip, int *port, void *buf, size_t len);
int larp_resolve(const char *host, uint32_t *ip); /* 0 ya da -1 */

/* ───────────── Sıkıştırma ve resim ───────────── */

/* gzip verisini açar; malloc ile ayrılmış bellek ya da NULL */
void *larp_gunzip(const void *data, size_t len, size_t *out_len);
/* 0x00RRGGBB pikselleri PNG dosyasına yazar: 0 ya da -1 (errno) */
int larp_png_write(const char *path, const uint32_t *pixels, int width, int height, int stride);

__END_DECLS

#endif
