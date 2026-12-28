/* Oyun seçme ekranı: DOOM bağımsız değişkensiz başlatıldığında (masaüstü
 * menüsünden) ve birden çok oyun dosyası varsa hangisinin açılacağını sorar.
 * Son seçim hatırlanır, Enter'a basmak yeter. */

#include <spawn.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "SDL.h"
#include "d_iwad.h"
#include "m_argv.h"
#include "m_misc.h"
#include "textscreen.h"

#define MAX_GAMES 10

extern char **environ;

static const iwad_t *chosen;
static int settings;

static void Use(const char *iwad)
{
    myargv = realloc(myargv, (myargc + 2) * sizeof(*myargv));
    myargv[myargc++] = "-iwad";
    myargv[myargc++] = M_StringDuplicate(iwad);
}

static void Pick(TXT_UNCAST_ARG(widget), void *iwad)
{
    chosen = iwad;
    TXT_ExitMainLoop();
}

static void Settings(TXT_UNCAST_ARG(widget), void *unused)
{
    settings = 1;
    TXT_ExitMainLoop();
}

static void Quit(TXT_UNCAST_ARG(widget), void *unused)
{
    TXT_ExitMainLoop();
}

static void Press(TXT_UNCAST_ARG(widget), void *window)
{
    TXT_WidgetKeyPress(window, KEY_ENTER);
}

/* Dosya yöneticisinden açılan bir harita paketi (PWAD) hangi oyun için?
 * ExMy haritaları Doom 1, MAPxx Doom 2 ister. */
static void MatchIWAD(void)
{
    int p = M_CheckParmWithArgs("-merge", 1);
    unsigned char header[12], entry[16];
    unsigned int count, offset;
    FILE *f;

    if (p == 0 || M_ParmExists("-iwad") || (f = fopen(myargv[p + 1], "rb")) == NULL)
        return;
    if (fread(header, 12, 1, f) == 1 && !memcmp(header, "PWAD", 4))
    {
        count = header[4] | header[5] << 8 | header[6] << 16;
        offset = header[8] | header[9] << 8 | header[10] << 16 | (unsigned) header[11] << 24;
        fseek(f, offset, SEEK_SET);
        while (count-- > 0 && fread(entry, 16, 1, f) == 1)
        {
            if (!memcmp(entry + 8, "MAP0", 4))
                break;
            if (entry[8] == 'E' && entry[10] == 'M' && entry[12] == 0)
            {
                char *iwad = D_FindWADByName("doom.wad");

                Use(iwad != NULL ? iwad : "freedoom1.wad");
                break;
            }
        }
    }
    fclose(f);
}

static const char *Label(const iwad_t *iwad)
{
    if (!strcmp(iwad->name, "freedoom1.wad"))
        return "Freedoom 1: dört bölüm, 36 harita";
    if (!strcmp(iwad->name, "freedoom2.wad"))
        return "Freedoom 2: 32 harita, çift namlulu tüfek";
    return iwad->description;
}

static int ByName(const void *a, const void *b)
{
    return strcmp((*(const iwad_t **) a)->name, (*(const iwad_t **) b)->name);
}

void Larp_ChooseIWAD(void)
{
    const iwad_t **games;
    txt_window_t *window;
    char *dir, *last_path, last[64] = "";
    FILE *f;
    txt_button_t *selected = NULL;
    txt_window_action_t *action;
    int n, i;

    if (myargc > 1)
    {
        MatchIWAD();
        return;
    }
    games = D_FindAllIWADs(IWAD_MASK_DOOM);
    for (n = 0; games[n] != NULL; ++n);
    if (n < 2 || !TXT_Init())
        return;
    qsort(games, n, sizeof(*games), ByName);

    dir = SDL_GetPrefPath("", "doom");
    last_path = M_StringJoin(dir, "son-oyun", NULL);
    f = fopen(last_path, "r");
    if (f != NULL)
    {
        last[fread(last, 1, sizeof(last) - 1, f)] = '\0';
        fclose(f);
    }

    TXT_SetWindowTitle("DOOM");
    TXT_SetDesktopTitle("DOOM");
    TXT_SetColor(TXT_COLOR_BLUE, 0x40, 0x08, 0x04);
    window = TXT_NewWindow("Hangi oyun?");
    TXT_AddWidget(window, TXT_NewStrut(0, 1));
    for (i = 0; i < n && i < MAX_GAMES; ++i)
    {
        txt_button_t *button = TXT_NewButton2(Label(games[i]), Pick, (void *) games[i]);

        TXT_AddWidget(window, button);
        if (i == 0 || !strcmp(last, games[i]->name))
            selected = button;
    }
    TXT_AddWidgets(window, TXT_NewStrut(0, 1),
                   TXT_NewButton2("Ayarlar ve ağ oyunu...", Settings, NULL),
                   TXT_NewStrut(0, 1), NULL);
    TXT_SelectWidget(window, selected);
    action = TXT_NewWindowAction(KEY_ESCAPE, "Çık");
    TXT_SignalConnect(action, "pressed", Quit, NULL);
    TXT_SetWindowAction(window, TXT_HORIZ_LEFT, action);
    TXT_SetWindowAction(window, TXT_HORIZ_CENTER, NULL);
    action = TXT_NewWindowAction(KEY_ENTER, "Seç");
    TXT_SignalConnect(action, "pressed", Press, window);
    TXT_SetWindowAction(window, TXT_HORIZ_RIGHT, action);

    TXT_GUIMainLoop();
    TXT_Shutdown();

    if (settings)
    {
        char *argv[] = { "/bin/doom-ayar", NULL };
        pid_t pid;

        posix_spawn(&pid, argv[0], NULL, NULL, argv, environ);
        exit(0);
    }
    if (chosen == NULL)
        exit(0);

    M_WriteFile(last_path, chosen->name, strlen(chosen->name));
    Use(chosen->name);
}
