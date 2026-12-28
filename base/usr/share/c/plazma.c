/* plazma — <larp/pencere.h> ile küçük bir C pencere programı.
 *
 *     tcc -run /usr/share/c/plazma.c
 *
 * Masaüstünde pencerede, konsolda tam ekranda çalışır. Renkler fareyi izler,
 * tıklama bir nota çalar; F tam ekran, Esc ya da kapat düğmesi çıkış. */

#include <math.h>
#include <stdio.h>
#include <larp/pencere.h>

static volatile int note, note_left;

/* Ayrı iş parçacığında çağrılır */
static void sound(void *user, int16_t *out, int frames)
{
    static double phase;
    int i;

    for (i = 0; i < frames; ++i) {
        int left = note_left;
        int v = 0;

        if (left > 0) {
            v = (int) (sin(phase) * 9000 * left / LARP_AUDIO_RATE);
            phase += 6.2831853 * note / LARP_AUDIO_RATE;
            note_left = left - 2;
        }
        out[2 * i] = out[2 * i + 1] = (int16_t) v;
    }
}

int main(void)
{
    larp_window *w = larp_window_open("Plazma", 480, 320, 0);
    unsigned char wave[256];
    int i, x, y, mx = 0, my = 0, full = 0;

    if (w == NULL) {
        perror("plazma: pencere");
        return 1;
    }
    for (i = 0; i < 256; ++i)
        wave[i] = (unsigned char) (127.5 + 127.5 * sin(i * 6.2831853 / 256));
    larp_audio_open(sound, NULL, 40);

    for (;;) {
        unsigned t = (unsigned) (larp_time_ns() / 16000000);
        larp_surface s;
        larp_event e;

        while (larp_window_poll(w, &e, 0)) {
            if (e.type == LARP_EV_CLOSE || (e.type == LARP_EV_KEY && e.code == 1)) {
                larp_audio_close();
                larp_window_close(w);
                return 0;
            }
            if (e.type == LARP_EV_KEY && e.pressed && !e.repeat && (e.ch == 'f' || e.ch == 'F'))
                larp_window_set_fullscreen(w, full = !full);
            if (e.type == LARP_EV_MOTION)
                mx = e.x, my = e.y;
            if (e.type == LARP_EV_BUTTON && e.pressed)
                note = 200 + e.x, note_left = LARP_AUDIO_RATE;
        }

        larp_window_surface(w, &s);
        for (y = 0; y < s.height; ++y) {
            uint32_t *row = s.pixels + y * s.stride;
            int a = wave[(y + t) & 255] + my;

            for (x = 0; x < s.width; ++x) {
                int v = wave[(x + 2 * t) & 255] + a + wave[(x + y + mx) >> 1 & 255];

                row[x] = (uint32_t) (wave[v & 255] << 16 | wave[(v + 85) & 255] << 8 | wave[(v + 170) & 255]);
            }
        }
        larp_window_present(w);
    }
}
