//
// Copyright(C) 1993-1996 Id Software, Inc.
// Copyright(C) 2005-2014 Simon Howard
//
// This program is free software; you can redistribute it and/or
// modify it under the terms of the GNU General Public License
// as published by the Free Software Foundation; either version 2
// of the License, or (at your option) any later version.
//
// This program is distributed in the hope that it will be useful,
// but WITHOUT ANY WARRANTY; without even the implied warranty of
// MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the
// GNU General Public License for more details.
//
// DESCRIPTION:
//	DOOM graphics stuff for SDL.
//
// Crispy Doom'un i_video.c dosyasının Larp karşılığı: 8 bitlik oyun ekranını
// <larp/pencere.h> penceresine (masaüstünde) ya da ekrana (konsolda) büyütür.
//

#include "SDL.h"

#include <errno.h>
#include <limits.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "config.h"
#include "crispy.h"
#include "d_loop.h"
#include "deh_str.h"
#include "doomtype.h"
#include "i_input.h"
#include "i_joystick.h"
#include "i_system.h"
#include "i_timer.h"
#include "i_video.h"
#include "m_argv.h"
#include "m_config.h"
#include "m_misc.h"
#include "tables.h"
#include "v_diskicon.h"
#include "v_video.h"
#include "w_wad.h"
#include "z_zone.h"

int SCREENWIDTH, SCREENHEIGHT, SCREENHEIGHT_4_3;
int NONWIDEWIDTH;    // [crispy] non-widescreen SCREENWIDTH
int WIDESCREENDELTA; // [crispy] horizontal widescreen offset

static larp_window *screen;
static const char *window_title = "";

// Paletin 0x00RRGGBB karşılığı
static uint32_t lut[256];
static struct { byte r, g, b; } palette[256];

static boolean initialized = false;
static boolean nomouse = false;
int usemouse = 1;
int png_screenshots = 1; // [crispy]
char *video_driver = "";
char *window_position = "center";
int video_display = 0;

// 0: ilk açılışta ekrana göre seçilir
int window_width = 0;
int window_height = 0;
int fullscreen_width = 0, fullscreen_height = 0;
static int max_scaling_buffer_pixels = 16000000;

// Masaüstünde pencere varsayılandır; konsolda her zaman tüm ekran kullanılır.
int fullscreen = false;
int aspect_ratio_correct = true;
int smooth_pixel_scaling = true;
int integer_scaling = false;
int vga_porch_flash = false;
int force_software_renderer = false;
static int startup_delay = 0;
static int grabmouse = true;
static boolean nograbmouse_override = false;

pixel_t *I_VideoBuffer = NULL;
boolean screensaver_mode = false;
boolean screenvisible = true;
static boolean display_fps_dots;
static boolean noblit;
static grabmouse_callback_t grabmouse_callback = NULL;
static boolean window_focused = true;
int usegamma = 0;
unsigned int joywait = 0;

// [AM] Fractional part of the current tic, in the half-open
//      range of [0.0, 1.0).  Used for interpolation.
fixed_t fractionaltic;

// ---------------------------------------------------------------------------
// Büyütme
//
// "Yumuşak" ölçekleme, SDL sürümündeki gibi önce en yakın tam kata büyütüp
// sonra doğrusal süzer: pikseller keskin kalır, yalnızca kat tam olmadığında
// iki kaynak pikselin arasına düşen hedef pikseller karıştırılır. Bu yüzden
// karışım yapılacak sütunlar önceden listelenir, gerisi düz kopyadır.
// ---------------------------------------------------------------------------

typedef struct {
    int src0, src1;
    int w; // src1'in ağırlığı, 0..256
} step_t;

typedef struct {
    int x, y, w, h; // pencere içindeki yer
} rect_t;

static int win_w, win_h; // tabloların hesaplandığı pencere boyutu
static boolean rebuild = true;
static rect_t dest;
static step_t *map_x, *map_y;
static int *blend_x, n_blend_x;
static uint32_t *row[2];
static int row_src[2];

static void BuildMap(step_t *map, int n, int src, boolean smooth)
{
    int up = (n + src - 1) / src;
    int i;

    if (up < 1)
        up = 1;
    for (i = 0; i < n; ++i)
    {
        // Hedef pikselin ortasının, up kat büyütülmüş ara görüntüdeki yeri
        double p = (i + 0.5) * src * up / n - 0.5;
        int a, b;

        map[i].src0 = map[i].src1 = MIN((int) ((i + 0.5) * src / n), src - 1);
        map[i].w = 0;
        if (!smooth || p < 0)
            continue;
        a = (int) p / up;
        b = MIN(((int) p + 1) / up, src - 1);
        map[i].src0 = MIN(a, src - 1);
        map[i].src1 = b;
        if (map[i].src0 != b)
            map[i].w = (int) ((p - (int) p) * 256 + 0.5);
    }
}

static int ActualHeight(void)
{
    return aspect_ratio_correct == 1 ? 6 * SCREENHEIGHT / 5 : SCREENHEIGHT;
}

static void BuildScaler(int w, int h)
{
    int ah = ActualHeight();
    int i;

    win_w = w;
    win_h = h;
    dest.w = w;
    dest.h = h;
    if (integer_scaling && w >= SCREENWIDTH && h >= ah)
    {
        int k = MIN(w / SCREENWIDTH, h / ah);

        dest.w = SCREENWIDTH * k;
        dest.h = ah * k;
    }
    else if (aspect_ratio_correct || integer_scaling)
    {
        if (w * ah < h * SCREENWIDTH)
            dest.h = MAX(w * ah / SCREENWIDTH, 1);
        else
            dest.w = MAX(h * SCREENWIDTH / ah, 1);
    }
    dest.x = (w - dest.w) / 2;
    dest.y = (h - dest.h) / 2;

    map_x = I_Realloc(map_x, dest.w * sizeof(*map_x));
    map_y = I_Realloc(map_y, dest.h * sizeof(*map_y));
    blend_x = I_Realloc(blend_x, dest.w * sizeof(*blend_x));
    row[0] = I_Realloc(row[0], dest.w * sizeof(**row));
    row[1] = I_Realloc(row[1], dest.w * sizeof(**row));
    BuildMap(map_x, dest.w, SCREENWIDTH, smooth_pixel_scaling && !force_software_renderer);
    BuildMap(map_y, dest.h, SCREENHEIGHT, smooth_pixel_scaling && !force_software_renderer);
    for (i = n_blend_x = 0; i < dest.w; ++i)
    {
        if (map_x[i].w != 0)
            blend_x[n_blend_x++] = i;
    }
    rebuild = false;
}

static inline uint32_t Mix(uint32_t a, uint32_t b, uint32_t w)
{
    uint32_t rb = ((a & 0xff00ff) * (256 - w) + (b & 0xff00ff) * w) >> 8;
    uint32_t g = ((a & 0x00ff00) * (256 - w) + (b & 0x00ff00) * w) >> 8;

    return (rb & 0xff00ff) | (g & 0x00ff00);
}

// Kaynak satırı yatayda büyütülmüş hâliyle verir; son iki satır saklanır.
static const uint32_t *ExpandRow(int y, int keep)
{
    const pixel_t *src = I_VideoBuffer + y * SCREENWIDTH;
    uint32_t *out;
    int i, slot;

    if (row_src[0] == y)
        return row[0];
    if (row_src[1] == y)
        return row[1];
    slot = row_src[0] == keep ? 1 : 0;
    out = row[slot];
    row_src[slot] = y;

    if (dest.w == SCREENWIDTH)
    {
        for (i = 0; i < dest.w; ++i)
            out[i] = lut[src[i]];
        return out;
    }
    if (dest.w == 2 * SCREENWIDTH)
    {
        for (i = 0; i < SCREENWIDTH; ++i)
            out[2 * i] = out[2 * i + 1] = lut[src[i]];
        return out;
    }
    for (i = 0; i < dest.w; ++i)
        out[i] = lut[src[map_x[i].src0]];
    for (i = 0; i < n_blend_x; ++i)
    {
        const step_t *m = &map_x[blend_x[i]];

        out[blend_x[i]] = Mix(lut[src[m->src0]], lut[src[m->src1]], m->w);
    }
    return out;
}

static void ScaleTo(uint32_t *out, int stride)
{
    int y, i;

    row_src[0] = row_src[1] = -1;
    for (y = 0; y < dest.h; ++y, out += stride)
    {
        const step_t *m = &map_y[y];
        const uint32_t *a, *b;

        // Aynı satırın kopyası: hedefe zaten yazılmış olandan alınır.
        if (y > 0 && m->w == 0 && m[-1].w == 0 && m->src0 == m[-1].src0)
        {
            memcpy(out, out - stride, dest.w * sizeof(*out));
            continue;
        }
        a = ExpandRow(m->src0, m->src0);
        if (m->w == 0)
        {
            memcpy(out, a, dest.w * sizeof(*out));
            continue;
        }
        b = ExpandRow(m->src1, m->src0);
        for (i = 0; i < dest.w; ++i)
            out[i] = Mix(a[i], b[i], m->w);
    }
}

// ---------------------------------------------------------------------------
// Fare
// ---------------------------------------------------------------------------

static boolean MouseShouldBeGrabbed(void)
{
    if (screensaver_mode || !window_focused)
        return false;

    // Tam ekranda imleç görünmesin
    if (fullscreen)
        return true;

    if (!usemouse || nomouse || nograbmouse_override || !grabmouse)
        return false;

    return grabmouse_callback == NULL || grabmouse_callback();
}

void I_SetGrabMouseCallback(grabmouse_callback_t func)
{
    grabmouse_callback = func;
}

static void UpdateGrab(void)
{
    static boolean grabbed = false;
    boolean grab = MouseShouldBeGrabbed();

    if (grab != grabbed)
    {
        larp_window_grab_mouse(screen, grab);
        SDL_GetRelativeMouseState(NULL, NULL);
        grabbed = grab;
    }
}

void I_DisplayFPSDots(boolean dots_on)
{
    display_fps_dots = dots_on;
}

// ---------------------------------------------------------------------------
// Olaylar
// ---------------------------------------------------------------------------

void I_ShutdownGraphics(void)
{
    if (initialized)
    {
        LarpSDL_SetWindow(NULL);
        larp_window_close(screen);
        screen = NULL;
        initialized = false;
    }
}

void I_StartFrame(void)
{
}

static void HandleWindowEvent(SDL_WindowEvent *event)
{
    switch (event->event)
    {
        case SDL_WINDOWEVENT_RESIZED:
            rebuild = true;
            // Tam ekran, masaüstünün kısayoluyla (Super+F) da değişebilir.
            fullscreen = larp_window_is_fullscreen(screen);
            if (!fullscreen)
            {
                window_width = event->data1;
                window_height = event->data2;
            }
            break;

        case SDL_WINDOWEVENT_FOCUS_GAINED:
            window_focused = true;
            break;

        case SDL_WINDOWEVENT_FOCUS_LOST:
            window_focused = false;
            break;
    }
}

static boolean ToggleFullScreenKeyShortcut(SDL_Keysym *sym)
{
    return (sym->scancode == SDL_SCANCODE_RETURN || sym->scancode == SDL_SCANCODE_KP_ENTER)
        && (sym->mod & KMOD_ALT) != 0;
}

void I_GetEvent(void)
{
    SDL_Event ev;

    while (SDL_PollEvent(&ev))
    {
        switch (ev.type)
        {
            case SDL_KEYDOWN:
                if (ToggleFullScreenKeyShortcut(&ev.key.keysym))
                {
                    if (!ev.key.repeat && larp_window_on_desktop(screen))
                        larp_window_set_fullscreen(screen, !fullscreen);
                    break;
                }
                // fall through

            case SDL_KEYUP:
                I_HandleKeyboardEvent(&ev);
                break;

            case SDL_MOUSEBUTTONDOWN:
            case SDL_MOUSEBUTTONUP:
            case SDL_MOUSEWHEEL:
                if (usemouse && !nomouse && window_focused)
                    I_HandleMouseEvent(&ev);
                break;

            case SDL_QUIT:
            {
                event_t event = {0};

                event.type = ev_quit;
                D_PostEvent(&event);
                break;
            }

            case SDL_WINDOWEVENT:
                HandleWindowEvent(&ev.window);
                break;
        }
    }
}

void I_StartTic(void)
{
    if (!initialized)
        return;

    I_GetEvent();

    if (usemouse && !nomouse && window_focused)
        I_ReadMouse();
}

void I_UpdateFracTic(void) // [crispy]
{
    // [AM] Figure out how far into the current tic we're in as a fixed_t.
    fractionaltic = I_GetFracRealTime();
}

void I_StartDisplay(void) // [crispy]
{
    SDL_PumpEvents();

    if (usemouse && !nomouse && window_focused)
        I_ReadMouseUncapped();
}

void I_UpdateNoBlit(void)
{
}

// ---------------------------------------------------------------------------
// Kareyi göster
// ---------------------------------------------------------------------------

static void Present(void)
{
    larp_surface s;

    larp_window_surface(screen, &s);
    if (s.pixels == NULL)
        return;

    if (rebuild || s.width != win_w || s.height != win_h)
    {
        BuildScaler(s.width, s.height);
        memset(s.pixels, 0, (size_t) s.stride * s.height * sizeof(*s.pixels));
        ScaleTo(s.pixels + dest.y * s.stride + dest.x, s.stride);
        larp_window_present(screen);
        return;
    }
    ScaleTo(s.pixels + dest.y * s.stride + dest.x, s.stride);
    larp_window_present_rect(screen, dest.x, dest.y, dest.w, dest.h);
}

static void LimitFrameRate(void)
{
    static uint64_t next;
    uint64_t now, step;
    int limit = 0;

    if (singletics || !crispy->uncapped)
        return;
    if (crispy->vsync)
        limit = 60;
    if (crispy->fpslimit >= TICRATE && (limit == 0 || crispy->fpslimit < limit))
        limit = crispy->fpslimit;
    if (limit == 0)
        return;

    step = 1000000000ull / limit;
    now = larp_time_ns();
    // Sabit aralıklarla ilerler: uyku gecikmeleri birikmez.
    if (next + step < now || next > now + step)
        next = now;
    if (next > now)
        larp_sleep_ns(next - now);
    next += step;
}

void I_FinishUpdate(void)
{
    static int lasttic;
    int tics;
    int i;

    if (!initialized || noblit)
        return;

    UpdateGrab();

    // draws little dots on the bottom of the screen

    if (display_fps_dots)
    {
        i = I_GetTime();
        tics = i - lasttic;
        lasttic = i;
        if (tics > 20)
            tics = 20;

        for (i = 0; i < tics * 4; i += 4)
            I_VideoBuffer[(SCREENHEIGHT - 1) * SCREENWIDTH + i] = 0xff;
        for (; i < 20 * 4; i += 4)
            I_VideoBuffer[(SCREENHEIGHT - 1) * SCREENWIDTH + i] = 0x0;
    }

    // [crispy] [AM] Real FPS counter
    {
        static int lastmili;
        static int fpscount;
        int mili;

        fpscount++;
        i = SDL_GetTicks();
        mili = i - lastmili;
        if (mili >= 1000)
        {
            crispy->fps = (fpscount * 1000) / mili;
            fpscount = 0;
            lastmili = i;
        }
    }

    // Draw disk icon before blit, if necessary.
    V_DrawDiskIcon();

    Present();
    LimitFrameRate();

    // Restore background and undo the disk indicator, if it was drawn.
    V_RestoreDiskBackground();
}

void I_ReadScreen(pixel_t *scr)
{
    memcpy(scr, I_VideoBuffer, SCREENWIDTH * SCREENHEIGHT * sizeof(*scr));
}

// ---------------------------------------------------------------------------
// Palet
// ---------------------------------------------------------------------------

// [crispy] intermediate gamma levels
byte gamma2table[18][256];

static const float gammalevels[9] =
{
    // Darker
    0.50f, 0.55f, 0.60f, 0.65f, 0.70f, 0.75f, 0.80f, 0.85f, 0.90f,
};

void I_SetGammaTable (void)
{
	int i, j, k;

	for (i = 0; i < 9; ++i)
	{
		for (j = 0; j < 256; ++j)
		{
			gamma2table[i][j] = (byte)(pow(j / 255.0, 1.0 / gammalevels[i]) * 255.0 + 0.5);
		}
	}

	// [crispy] 5 original gamma levels
	for (i = 9, k = 0; i < 18 && k < 5; i += 2, k++)
	{
		memcpy(gamma2table[i], gammatable[k], 256);
	}

	// [crispy] 4 intermediate gamma levels
	for (i = 10, k = 0; i < 18 && k < 4; i += 2, k++)
	{
		for (j = 0; j < 256; j++)
		{
			gamma2table[i][j] = (gammatable[k][j] + gammatable[k + 1][j]) / 2;
		}
	}
}

void I_SetPalette(byte *doompalette)
{
    int i;

    for (i = 0; i < 256; ++i)
    {
        // Zero out the bottom two bits of each channel - the PC VGA
        // controller only supports 6 bits of accuracy.

        // [crispy] intermediate gamma levels
        palette[i].r = gamma2table[crispy->gamma][*doompalette++] & ~3;
        palette[i].g = gamma2table[crispy->gamma][*doompalette++] & ~3;
        palette[i].b = gamma2table[crispy->gamma][*doompalette++] & ~3;
        lut[i] = palette[i].r << 16 | palette[i].g << 8 | palette[i].b;
    }
}

// Given an RGB value, find the closest matching palette index.

int I_GetPaletteIndex(int r, int g, int b)
{
    int best, best_diff, diff;
    int i;

    best = 0; best_diff = INT_MAX;

    for (i = 0; i < 256; ++i)
    {
        diff = (r - palette[i].r) * (r - palette[i].r)
             + (g - palette[i].g) * (g - palette[i].g)
             + (b - palette[i].b) * (b - palette[i].b);

        if (diff < best_diff)
        {
            best = i;
            best_diff = diff;
        }

        if (diff == 0)
        {
            break;
        }
    }

    return best;
}

// ---------------------------------------------------------------------------
// Pencere
// ---------------------------------------------------------------------------

void I_SetWindowTitle(const char *title)
{
    window_title = title;
}

void I_InitWindowTitle(void)
{
    larp_window_set_title(screen, window_title);
}

void I_RegisterWindowIcon(const unsigned int *icon, int width, int height)
{
}

void I_InitWindowIcon(void)
{
}

void I_CheckIsScreensaver(void)
{
}

void I_GetWindowPosition(int *x, int *y, int w, int h)
{
    *x = *y = 0;
}

static void SetScaleFactor(int factor)
{
    window_width = factor * ORIGWIDTH;
    window_height = factor * (aspect_ratio_correct ? ORIGHEIGHT_4_3 : ORIGHEIGHT);
    fullscreen = false;
}

void I_GraphicsCheckCommandLine(void)
{
    int i;

    noblit = M_CheckParm("-noblit");
    nograbmouse_override = M_ParmExists("-nograbmouse");
    nomouse = M_CheckParm("-nomouse") > 0;

    if (M_CheckParm("-window") || M_CheckParm("-nofullscreen"))
        fullscreen = false;
    if (M_CheckParm("-fullscreen"))
        fullscreen = true;

    i = M_CheckParmWithArgs("-width", 1);
    if (i > 0)
    {
        window_width = atoi(myargv[i + 1]);
        fullscreen = false;
    }

    i = M_CheckParmWithArgs("-height", 1);
    if (i > 0)
    {
        window_height = atoi(myargv[i + 1]);
        fullscreen = false;
    }

    i = M_CheckParmWithArgs("-geometry", 1);
    if (i > 0)
    {
        int w, h;

        if (sscanf(myargv[i + 1], "%ix%i", &w, &h) == 2)
        {
            window_width = w;
            window_height = h;
            fullscreen = false;
        }
    }

    if (M_CheckParm("-1"))
        SetScaleFactor(1);
    if (M_CheckParm("-2"))
        SetScaleFactor(2);
    if (M_CheckParm("-3"))
        SetScaleFactor(3);
}

// [crispy] re-calculate SCREENWIDTH, SCREENHEIGHT, NONWIDEWIDTH and WIDESCREENDELTA
void I_GetScreenDimensions(void)
{
    int w = 16, h = 10;
    int ah;

    SCREENWIDTH = ORIGWIDTH << crispy->hires;
    SCREENHEIGHT = ORIGHEIGHT << crispy->hires;
    NONWIDEWIDTH = SCREENWIDTH;

    ah = (aspect_ratio_correct == 1) ? (6 * SCREENHEIGHT / 5) : SCREENHEIGHT;

    if (screen != NULL)
    {
        int sw, sh;

        larp_window_screen_size(screen, &sw, &sh);
        // [crispy] sanity check: really widescreen display?
        if (sw * ah >= sh * SCREENWIDTH)
        {
            w = sw;
            h = sh;
        }
    }

    // [crispy] widescreen rendering makes no sense without aspect ratio correction
    if (crispy->widescreen && aspect_ratio_correct == 1)
    {
        switch (crispy->widescreen)
        {
            case RATIO_16_10:
                w = 16;
                h = 10;
                break;
            case RATIO_16_9:
                w = 16;
                h = 9;
                break;
            case RATIO_21_9:
                w = 21;
                h = 9;
                break;
            default:
                break;
        }

        SCREENWIDTH = w * ah / h;
        // [crispy] make sure SCREENWIDTH is an integer multiple of 4 ...
        SCREENWIDTH = (SCREENWIDTH + (crispy->hires ? 0 : 3)) & (int) ~3;
        // [crispy] ... but never exceeds MAXWIDTH (array size!)
        SCREENWIDTH = MIN(SCREENWIDTH, MAXWIDTH);
    }

    WIDESCREENDELTA = ((SCREENWIDTH - NONWIDEWIDTH) >> crispy->hires) / 2;
}

void I_ToggleVsync(void)
{
}

static void AllocBuffer(void)
{
    // Ekran boyutu çalışırken değişebilir; en büyüğü baştan ayrılır.
    if (I_VideoBuffer == NULL)
        I_VideoBuffer = I_Realloc(NULL, MAXWIDTH * MAXHEIGHT * sizeof(*I_VideoBuffer));
    memset(I_VideoBuffer, 0, MAXWIDTH * MAXHEIGHT * sizeof(*I_VideoBuffer));
    V_RestoreBuffer();
    rebuild = true;
}

void I_InitGraphics(void)
{
    byte *doompal;
    int w = window_width, h = window_height;

    larp_window_set_icon(LARP_ICON_DOOM);
    if (w < 160 || h < 100)
    {
        w = 960;
        h = 600;
    }
    screen = larp_window_open(window_title, w, h, fullscreen ? LARP_WIN_FULLSCREEN : 0);
    if (screen == NULL)
        I_Error("Failed to initialize video: %s", strerror(errno));
    LarpSDL_SetWindow(screen);
    if (!larp_window_on_desktop(screen))
        fullscreen = true;

    // [crispy] run-time variable high-resolution rendering
    I_GetScreenDimensions();
    // [crispy] (re-)initialize resolution-agnostic patch drawing
    V_Init();

    doompal = W_CacheLumpName(DEH_String("PLAYPAL"), PU_CACHE);
    I_SetPalette(doompal);
    AllocBuffer();
    initialized = true;
    UpdateGrab();

    // Call I_ShutdownGraphics on quit
    I_AtExit(I_ShutdownGraphics, true);
}

// [crispy] re-initialize only the parts of the rendering stack that are really necessary
void I_ReInitGraphics(int reinit)
{
    if (reinit & REINIT_FRAMEBUFFERS)
    {
        I_GetScreenDimensions();
        V_Init();
        AllocBuffer();
    }
    rebuild = true;
}

// Ekran görüntüsü: pencerede göründüğü gibi, kenar boşlukları olmadan
void WritePNGfile(char *filename, pixel_t *data, int width, int height, byte *pal)
{
    uint32_t *px;

    if (win_w == 0)
        return;
    px = malloc((size_t) dest.w * dest.h * sizeof(*px));
    if (px == NULL)
        return;
    ScaleTo(px, dest.w);
    larp_png_write(filename, px, dest.w, dest.h, dest.w);
    free(px);
}

void I_BindVideoVariables(void)
{
    M_BindIntVariable("use_mouse",                 &usemouse);
    M_BindIntVariable("fullscreen",                &fullscreen);
    M_BindIntVariable("video_display",             &video_display);
    M_BindIntVariable("aspect_ratio_correct",      &aspect_ratio_correct);
    M_BindIntVariable("integer_scaling",           &integer_scaling);
    M_BindIntVariable("smooth_pixel_scaling",      &smooth_pixel_scaling);
    M_BindIntVariable("vga_porch_flash",           &vga_porch_flash);
    M_BindIntVariable("startup_delay",             &startup_delay);
    M_BindIntVariable("fullscreen_width",          &fullscreen_width);
    M_BindIntVariable("fullscreen_height",         &fullscreen_height);
    M_BindIntVariable("force_software_renderer",   &force_software_renderer);
    M_BindIntVariable("max_scaling_buffer_pixels", &max_scaling_buffer_pixels);
    M_BindIntVariable("window_width",              &window_width);
    M_BindIntVariable("window_height",             &window_height);
    M_BindIntVariable("grabmouse",                 &grabmouse);
    M_BindStringVariable("video_driver",           &video_driver);
    M_BindStringVariable("window_position",        &window_position);
    M_BindIntVariable("usegamma",                  &usegamma);
    M_BindIntVariable("png_screenshots",           &png_screenshots);
}

