/* Hata iletisi: masaüstünden başlatılan oyunun konsolu yoktur, "WAD
 * bulunamadı" gibi iletiler metin ekranı penceresinde gösterilir. */

#include "SDL.h"

#include <ctype.h>

#include "txt_main.h"

#define MARGIN 4
#define WIDTH (TXT_SCREEN_W - 2 * MARGIN)

static void put(int x, int y, int color, int c)
{
    unsigned char *p = TXT_GetScreenData() + (y * TXT_SCREEN_W + x) * 2;

    p[0] = c;
    p[1] = color;
}

static void put_text(int x, int y, int color, const char *s)
{
    while (*s != '\0' && x < TXT_SCREEN_W)
        put(x++, y, color, *s++);
}

int SDL_ShowSimpleMessageBox(Uint32 flags, const char *title, const char *message, void *parent)
{
    const int frame = TXT_COLOR_BRIGHT_WHITE | TXT_COLOR_RED << 4;
    int x, y = 5;

    (void) flags, (void) parent;
    if (!TXT_Init())
        return -1;
    TXT_SetWindowTitle(title);
    for (x = 0; x < TXT_SCREEN_W; ++x)
        put(x, 0, frame, ' ');
    put_text((TXT_SCREEN_W - (int) strlen(title)) / 2, 0, frame, title);

    while (*message != '\0' && y < TXT_SCREEN_H - 3)
    {
        /* Satır sonu ya da sığan son boşluk */
        int n = strcspn(message, "\n"), i;

        if (n > WIDTH)
        {
            n = WIDTH;
            while (n > 0 && !isspace((unsigned char) message[n]))
                --n;
            if (n == 0)
                n = WIDTH;
        }
        for (i = 0; i < n; ++i)
            put(MARGIN + i, y, TXT_COLOR_BRIGHT_WHITE, message[i]);
        message += n;
        if (*message == '\n' || *message == ' ')
            ++message;
        ++y;
    }
    put_text(MARGIN, TXT_SCREEN_H - 2, TXT_COLOR_GREY, "Kapatmak i\x87" "in bir tu\x9f" "a bas\x8d" "n.");

    do
    {
        TXT_UpdateScreen();
        TXT_Sleep(0);
    } while (TXT_GetChar() <= 0);
    TXT_Shutdown();
    return 0;
}
